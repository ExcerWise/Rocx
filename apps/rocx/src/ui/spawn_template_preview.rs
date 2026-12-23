use super::*;

impl AppWorkspaceView {
    pub(super) fn extract_preload_style_id(
        slot_id: &str,
        prepared_value: Option<&Value>,
    ) -> Option<String> {
        if matches!(
            slot_id,
            "styles.modify" | "table.editTableStyle" | "table.style"
        ) {
            prepared_value
                .and_then(|v| v.get("styleId"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        } else {
            None
        }
    }

    pub(super) fn prepare_slot_value(
        &mut self,
        slot_id: &str,
        value: Option<Value>,
        window: &Window,
        cx: &App,
    ) -> Result<Option<Value>, ()> {
        if value.is_some() {
            return Ok(value);
        }
        match slot_id {
            "view.zoom_fit_width" | "view.zoom_fit_page" | "view.zoom_optimal" => {
                let (vp_w, vp_h) = resolve_viewport_dimensions(
                    window,
                    self.active_scroll_handle(),
                    self.effective_show_ruler(),
                );
                Ok(Some(json!({
                    "viewportWidthPt": vp_w,
                    "viewportHeightPt": vp_h,
                })))
            }
            "file.updateAttachedTemplate" => Ok(Some(backstage_update_template_payload(
                &self.state.profile,
                self.state.session.sandbox(),
            ))),
            "edit.paste" | "edit.pastePlain" => {
                let Some(cmd_id) = CommandId::new("edit.paste").ok() else {
                    return Ok(None);
                };
                let mode = if slot_id == "edit.pastePlain" {
                    "keepTextOnly"
                } else {
                    self.state.settings.default_paste_mode.as_command_mode()
                };
                let mut req = CommandRequest::new(cmd_id, json!({ "mode": mode }));
                if !inject_os_clipboard_if_needed(self, &mut req, cx) {
                    return Err(());
                }
                if req
                    .params
                    .as_object()
                    .is_some_and(serde_json::Map::is_empty)
                {
                    Ok(None)
                } else {
                    Ok(Some(req.params))
                }
            }
            _ => Ok(None),
        }
    }

    pub(super) fn finalize_slot_side_effects(
        &mut self,
        slot_id: &str,
        res: &ChromeActivationResult,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(slot_id, "edit.cut" | "edit.copy")
            && matches!(res, ChromeActivationResult::Executed { .. })
        {
            sync_os_clipboard_after_copy(self, cx);
        }
        self.sync_layout_direction(cx);
        if self.state.chrome.chrome_mode != ChromeMode::ClassicMenus
            || self.state.chrome.backstage_open
        {
            self.classic_menu.clear_popup();
        }
        let was_preview = self.state.chrome.view_mode == DocumentViewMode::PrintPreview;
        self.state.sync_chrome_from_session();
        if self.state.chrome.chrome_mode != ChromeMode::ModernRibbon {
            self.keytips.reset();
        }
        if should_exit_image_crop_mode(&self.state.session) {
            self.state.chrome.image_crop_mode = false;
        }
        if !was_preview && self.state.session.view_mode() == DocumentViewMode::PrintPreview {
            self.state.chrome.print_preview.current_page_index =
                self.last_ruler.as_ref().map_or(0, |r| r.page_index);
        }
        if matches!(
            slot_id,
            "view.chrome_mode"
                | "view.setLocale"
                | "view.theme"
                | "view.darkCanvas"
                | "view.gridlines"
                | "view.snapToGrid"
                | "view.baselineGrid"
                | "view.boundaries"
                | "view.gridConfig"
                | "view.printLayout"
                | "view.webLayout"
                | "view.draftView"
                | "view.outlineView"
                | "view.readMode"
                | "view.singlePage"
                | "view.multiPage"
                | "view.bookView"
                | "view.hideWhitespace"
                | "view.ruler"
                | "view.paragraphMarks"
                | "view.navigationPane"
                | "view.uiScale"
                | "view.styleSpotlight"
                | "view.languageTags"
                | "view.ribbonCollapsed"
                | "styles.manage"
                | "styles.inspector"
                | "comment.show_pane"
                | "review.reviewing_pane"
                | "version.history"
        ) {
            let _ = self.state.sync_and_persist_settings();
        }
        if slot_id == "view.theme" {
            let pref = self.state.session.ui_theme_preference();
            if self.last_applied_theme != Some(pref) {
                self.last_applied_theme = Some(pref);
                self.last_applied_ui_scale = None;
                crate::ui::theme::apply_ui_theme_preference(pref, cx);
            }
        }
        self.sync_ui_scale(window, cx);
    }

    pub(crate) fn sync_ui_scale(&mut self, window: &mut Window, cx: &mut App) {
        let scale = self.state.session.ui_scale().sanitized();
        if self.last_applied_ui_scale != Some(scale) {
            self.last_applied_ui_scale = Some(scale);
            crate::ui::theme::apply_ui_scale(scale, window, cx);
        }
    }

    pub(crate) fn sync_layout_direction(&self, cx: &mut App) {
        let target_dir = match self.state.session.direction() {
            TextDirection::Rtl => LayoutDirection::Rtl,
            TextDirection::Ltr => LayoutDirection::Ltr,
        };
        if LayoutDirection::global(cx) != target_dir {
            target_dir.set_global(cx);
        }
    }

    pub(super) fn gallery_language(&self) -> &'static str {
        if self.state.chrome.start_screen.visible
            && self
                .state
                .chrome
                .feature_visibility
                .is_enabled(FeatureGroup::MultiLanguage)
            && let Some(tag) = self.home_template_language
        {
            return tag;
        }
        self.state.effective_template_lang_tag()
    }

    pub(super) fn ensure_personal_templates_loaded(&mut self) {
        let lang_tag = self.gallery_language();
        if !self.backstage_templates_loaded || self.backstage_templates_lang != Some(lang_tag) {
            self.backstage_templates = load_backstage_personal_templates_for_language(
                &self.state.profile,
                self.state.session.sandbox(),
                lang_tag,
            );
            self.backstage_template_keys.clear();
            let sandbox = self.state.session.sandbox();
            for path in &self.backstage_templates {
                self.backstage_template_keys
                    .insert(path.clone(), probe_template_preview_key(path, sandbox));
            }
            self.backstage_templates_loaded = true;
            self.backstage_templates_lang = Some(lang_tag);
        }
    }

    pub(super) fn embedded_normal_preview_key(lang_tag: &str) -> TemplatePreviewKey {
        TemplatePreviewKey::new(
            PathBuf::from(format!("<embedded:{lang_tag}:Normal.dotx>")),
            0,
            0,
        )
    }

    pub(super) fn ordered_backstage_template_paths(&self) -> Vec<Option<PathBuf>> {
        order_backstage_template_paths(&self.backstage_templates)
    }

    pub(super) fn sync_backstage_template_previews(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.template_preview_cache.drain_gpu_drops(window);
        if !self.state.chrome.backstage_open && !self.state.chrome.start_screen.visible {
            return;
        }
        let lang_tag = self.gallery_language();
        for path_opt in self.ordered_backstage_template_paths() {
            match path_opt {
                Some(path) => {
                    let key_res = self
                        .backstage_template_keys
                        .get(&path)
                        .cloned()
                        .unwrap_or_else(|| {
                            probe_template_preview_key(&path, self.state.session.sandbox())
                        });
                    let Ok(key) = key_res else {
                        continue;
                    };
                    if self.template_preview_cache.get_and_touch(&key).is_none()
                        && !self.template_preview_cache.is_in_flight(&key)
                    {
                        self.spawn_template_preview_load(key, Some(path), lang_tag, cx);
                    }
                }
                None => {
                    let key = Self::embedded_normal_preview_key(lang_tag);
                    if self.template_preview_cache.get_and_touch(&key).is_none()
                        && !self.template_preview_cache.is_in_flight(&key)
                    {
                        self.spawn_template_preview_load(key, None, lang_tag, cx);
                    }
                }
            }
        }
    }

    pub(super) fn spawn_template_preview_load(
        &mut self,
        key: TemplatePreviewKey,
        disk_path: Option<PathBuf>,
        lang_tag: &'static str,
        cx: &mut Context<Self>,
    ) {
        if !self.template_preview_cache.mark_in_flight(key.clone()) {
            return;
        }
        let sandbox = self.state.session.sandbox().clone();
        let fonts = self.state.session.fonts_arc().clone();
        let cache_dir = self.state.profile.recent_thumbnails_dir();
        let weak = cx.entity().downgrade();
        let bg_key = key.clone();
        let bg_disk_path = disk_path.clone();

        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match bg_disk_path {
                        Some(path) => {
                            let (fresh_key, rgba) = load_or_render_template_thumbnail(
                                &path, &bg_key, &cache_dir, &sandbox, &fonts,
                            )?;
                            let img = template_thumbnail_into_render_image(rgba)?;
                            Ok::<_, String>((fresh_key, img))
                        }
                        None => {
                            let bytes = embedded_default_normal_dotx_for_lang(lang_tag)
                                .to_bytes()
                                .map_err(|e| e.to_string())?;
                            let rgba = render_template_first_page_rgba(
                                &bytes,
                                &fonts,
                                TEMPLATE_THUMBNAIL_WIDTH_PX,
                                TEMPLATE_THUMBNAIL_HEIGHT_PX,
                            )?;
                            let img = template_thumbnail_into_render_image(rgba)?;
                            Ok::<_, String>((bg_key, img))
                        }
                    }
                })
                .await;

            cx.update(|app| {
                let _ = weak.update(app, |view, cx| {
                    match result {
                        Ok((fresh_key, img)) => {
                            if fresh_key != key {
                                view.template_preview_cache.clear_in_flight(&key);
                                if let Some(ref path) = disk_path
                                    && matches!(
                                        view.backstage_template_keys.get(path),
                                        Some(Ok(cur)) if cur == &key
                                    )
                                {
                                    view.backstage_template_keys
                                        .insert(path.clone(), Ok(fresh_key.clone()));
                                }
                            }
                            view.template_preview_cache
                                .insert(fresh_key, TemplatePreviewEntry::Ready(img));
                        }
                        Err(_) => {
                            view.template_preview_cache
                                .insert(key, TemplatePreviewEntry::Failed);
                        }
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    pub(super) fn sync_start_screen_recent_previews(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let visible = self.state.chrome.start_screen.visible || self.state.chrome.backstage_open;
        if visible && !self.recent_list_visible {
            self.prune_missing_recents();
        }
        self.recent_list_visible = visible;
        self.recent_preview_cache.drain_gpu_drops(window);
        if !self.state.chrome.start_screen.visible {
            return;
        }
        let recent_paths = self.resolve_filtered_recent_files();
        let source_key = (
            recent_paths.clone(),
            self.state.session.sandbox().is_confined(),
        );
        if self.recent_preview_keys_source.as_ref() != Some(&source_key) {
            self.recent_preview_keys.clear();
            let sandbox = self.state.session.sandbox();
            for path in &recent_paths {
                self.recent_preview_keys
                    .insert(path.clone(), probe_template_preview_key(path, sandbox));
            }
            self.recent_preview_keys_source = Some(source_key);
        }

        for path in recent_paths {
            let Some(Ok(key)) = self.recent_preview_keys.get(&path).cloned() else {
                continue;
            };
            if self.recent_preview_cache.get_and_touch(&key).is_none()
                && !self.recent_preview_cache.is_in_flight(&key)
            {
                self.spawn_recent_preview_load(key, path, cx);
            }
        }
    }

    pub(super) fn spawn_recent_preview_load(
        &mut self,
        key: TemplatePreviewKey,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if !self.recent_preview_cache.mark_in_flight(key.clone()) {
            return;
        }
        let sandbox = self.state.session.sandbox().clone();
        let fonts = self.state.session.fonts_arc().clone();
        let cache_dir = self.state.profile.recent_thumbnails_dir();
        let weak = cx.entity().downgrade();

        let bg_key = key.clone();
        let bg_path = path.clone();

        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let (fresh_key, rgba) = load_or_render_recent_thumbnail(
                        &bg_path, &bg_key, &cache_dir, &sandbox, &fonts,
                    )?;
                    let img = template_thumbnail_into_render_image(rgba)?;
                    Ok::<_, String>((fresh_key, img))
                })
                .await;

            cx.update(|app| {
                let _ = weak.update(app, |view, cx| {
                    match result {
                        Ok((fresh_key, img)) => {
                            if fresh_key != key {
                                view.recent_preview_cache.clear_in_flight(&key);
                                if matches!(
                                    view.recent_preview_keys.get(&path),
                                    Some(Ok(cur)) if cur == &key
                                ) {
                                    view.recent_preview_keys.insert(path, Ok(fresh_key.clone()));
                                }
                            }
                            view.recent_preview_cache
                                .insert(fresh_key, TemplatePreviewEntry::Ready(img));
                        }
                        Err(_) => {
                            view.recent_preview_cache
                                .insert(key, TemplatePreviewEntry::Failed);
                        }
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    pub(super) fn build_start_screen_recent_previews(
        &self,
    ) -> BTreeMap<PathBuf, TemplatePreviewEntry> {
        let mut previews = BTreeMap::new();
        for (path, key_res) in &self.recent_preview_keys {
            let entry = match key_res {
                Ok(key) => self.recent_preview_cache.peek(key),
                Err(_) => Some(TemplatePreviewEntry::Failed),
            };
            if let Some(preview) = entry {
                previews.insert(path.clone(), preview);
            }
        }
        previews
    }

    pub(super) fn build_backstage_template_cards(&self) -> Vec<BackstageTemplateCard> {
        let lang_tag = self.gallery_language();
        let normal_subtitle = catalog(self.state.session.locale()).translate("desktop.fileNew");
        self.ordered_backstage_template_paths()
            .into_iter()
            .map(|path_opt| match path_opt {
                Some(path) => {
                    let title = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Template")
                        .to_owned();
                    let subtitle = backstage_template_card_subtitle(&path, lang_tag);
                    let preview = match self.backstage_template_keys.get(&path) {
                        Some(Ok(key)) => self.template_preview_cache.peek(key),
                        Some(Err(_)) => Some(TemplatePreviewEntry::Failed),
                        None => None,
                    };
                    BackstageTemplateCard {
                        title,
                        subtitle,
                        path: Some(path),
                        preview,
                    }
                }
                None => BackstageTemplateCard {
                    title: "Normal".to_owned(),
                    subtitle: normal_subtitle.clone(),
                    path: None,
                    preview: self
                        .template_preview_cache
                        .peek(&Self::embedded_normal_preview_key(self.gallery_language())),
                },
            })
            .collect()
    }

    /// Arms or clears the debounced (~40 ms) non-destructive live hover preview.
    pub(crate) fn set_live_preview(
        &mut self,
        target: Option<LivePreviewTarget>,
        cx: &mut Context<Self>,
    ) {
        let Some(next_target) = target else {
            self.clear_live_preview(cx);
            return;
        };
        let view_mode = self.state.session.view_mode();
        if !supports_live_preview_view_mode(view_mode) {
            self.clear_live_preview(cx);
            return;
        }
        let Some(seq) = self
            .live_preview_ctrl
            .arm_hover(next_target.clone(), view_mode)
        else {
            return;
        };
        self.live_preview_debounce_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(LIVE_PREVIEW_DEBOUNCE_MS))
                .await;
            cx.update(|app| {
                let _ = weak.update(app, |view, cx| {
                    let was_active = view.live_preview_ctrl.state.is_active();
                    let committed = view.live_preview_ctrl.commit_debounced(
                        seq,
                        &view.state.session,
                        next_target,
                    );
                    if view.live_preview_ctrl.pending_target.is_none() {
                        view.live_preview_debounce_task = None;
                    }
                    if committed || (was_active && !view.live_preview_ctrl.state.is_active()) {
                        view.preview_paint_cache.clear();
                        view.preview_tile_cache.clear();
                        cx.notify();
                    }
                });
            });
        }));
    }

    /// Cancels any pending hover preview and restores the committed document canvas immediately.
    pub(crate) fn clear_live_preview(&mut self, cx: &mut Context<Self>) {
        let (_, cleared_active) = self.live_preview_ctrl.clear_all();
        self.live_preview_debounce_task = None;
        if cleared_active {
            self.preview_paint_cache.clear();
            self.preview_tile_cache.clear();
            cx.notify();
        }
    }

    pub(crate) fn clear_live_preview_if_target(
        &mut self,
        target: &LivePreviewTarget,
        cx: &mut Context<Self>,
    ) {
        let (cancelled_pending, cleared_active) = self.live_preview_ctrl.clear_if_target(target);
        if cancelled_pending {
            self.live_preview_debounce_task = None;
        }
        if cleared_active {
            self.preview_paint_cache.clear();
            self.preview_tile_cache.clear();
            cx.notify();
        }
    }

    pub(super) fn handle_live_preview_action(
        &mut self,
        action: LivePreviewAction,
        cx: &mut Context<Self>,
    ) {
        match action {
            LivePreviewAction::HoverEnter(target) => self.set_live_preview(Some(target), cx),
            LivePreviewAction::HoverLeave(target) => {
                self.clear_live_preview_if_target(&target, cx);
            }
            LivePreviewAction::Clear => self.clear_live_preview(cx),
        }
    }

    pub(super) fn live_preview_dispatcher_for_weak(
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> LivePreviewDispatcher {
        let w_preview = weak.clone();
        Rc::new(move |action, _, app| {
            let _ = w_preview.update(app, |view, cx| {
                view.handle_live_preview_action(action, cx);
            });
        })
    }

    pub(super) fn color_picker_dispatcher_for_weak(
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> crate::ui::dialogs::color_picker::ColorPickerDispatcher {
        let w_picker = weak.clone();
        Rc::new(move |target, initial_color, window, app| {
            let _ = w_picker.update(app, |view, cx| {
                view.open_color_picker_dialog(target, initial_color, window, cx);
            });
        })
    }

    pub(crate) fn close_classic_menu_to_canvas(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.classic_menu.clear_popup();
        if self.state.chrome.active_dialog == ActiveDialog::None
            && !self.state.chrome.backstage_open
        {
            let canvas_focus = self.canvas_view.read(cx).focus_handle(cx);
            window.focus(&canvas_focus, cx);
        }
        cx.notify();
    }

    pub(crate) fn toggle_classic_menu_at(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.classic_menu.suppressed_reopen_menu.take() == Some(idx) {
            self.classic_menu.clear_popup();
            cx.notify();
            return;
        }
        match self.classic_menu.bar.toggle_at(idx) {
            MenuBarNavOutcome::OpenMenu(target) => self.open_classic_menu_at(target, window, cx),
            MenuBarNavOutcome::RestoreCanvasFocus => self.close_classic_menu_to_canvas(window, cx),
            MenuBarNavOutcome::FocusMenu(_) | MenuBarNavOutcome::Noop => {}
        }
    }

    pub(crate) fn hover_classic_menu_at(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.classic_menu.bar.hover_at(idx) {
            self.open_classic_menu_at(target, window, cx);
        }
    }

    pub(super) fn sync_classic_menu_count(&mut self) {
        let count = HostChromeRouter::visible_classic_menu_headers_for_chrome(
            &self.state.session,
            &self.state.chrome,
        )
        .len();
        self.classic_menu.bar.set_menu_count(count);
    }

    pub(crate) fn handle_classic_menu_action(
        &mut self,
        visual_delta_ltr: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_classic_menu_count();
        let rtl = LayoutDirection::global(cx).is_rtl();
        let outcome = self.classic_menu.bar.move_horizontal(visual_delta_ltr, rtl);
        self.apply_menu_bar_nav(outcome, window, cx);
    }

    pub(crate) fn handle_classic_menu_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_classic_menu_count();
        self.classic_menu.sync_live_focus_in_window(window);
        let rtl = LayoutDirection::global(cx).is_rtl();
        let outcome = self
            .classic_menu
            .bar
            .handle_key(event.keystroke.key.as_str(), rtl);
        if outcome != MenuBarNavOutcome::Noop {
            cx.stop_propagation();
            self.apply_menu_bar_nav(outcome, window, cx);
        }
    }

    pub(super) fn apply_menu_bar_nav(
        &mut self,
        outcome: MenuBarNavOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            MenuBarNavOutcome::OpenMenu(idx) => self.open_classic_menu_at(idx, window, cx),
            MenuBarNavOutcome::FocusMenu(idx) => {
                if let Some(handle) = self.classic_menu.trigger_focus_handles.get(idx) {
                    window.focus(handle, cx);
                    cx.notify();
                }
            }
            MenuBarNavOutcome::RestoreCanvasFocus => self.close_classic_menu_to_canvas(window, cx),
            MenuBarNavOutcome::Noop => {}
        }
    }

    pub(super) fn open_classic_menu_at(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if idx == 0 {
            self.ensure_personal_templates_loaded();
        }
        let menu_count = HostChromeRouter::visible_classic_menu_headers_for_chrome(
            &self.state.session,
            &self.state.chrome,
        )
        .len();
        self.classic_menu.bar.set_menu_count(menu_count);
        let Some(menu) =
            HostChromeRouter::project_classic_menu_at(&self.state.session, &self.state.chrome, idx)
        else {
            return;
        };
        let active_style_id = self
            .caret_cache
            .formatting()
            .and_then(|fmt| fmt.paragraph_style.style_id.as_deref())
            .map(str::to_owned);
        let callbacks = self.build_classic_menu_callbacks(cx);
        self.prune_missing_recents();
        let filtered_recent = self.resolve_filtered_recent_files();
        let (reviewers, author_colors) = self.review_ui_cache.sync(&self.state.session);
        let mut build_data = ClassicMenuBuildData::from_workspace(
            ClassicMenuWorkspaceInputs {
                state: &self.state,
                styles: &self.style_catalog,
                active_style_id: active_style_id.as_deref(),
                recent_files: Some(&filtered_recent),
                personal_templates: &self.backstage_templates,
                reviewers,
                author_colors,
            },
            callbacks,
        );
        if menu.id == "file" {
            build_data.workspace_menu = self.workspace_submenu(cx.weak_entity());
            for action in self
                .state
                .edition_hooks
                .file_menu_actions(&self.state.session)
            {
                let weak = cx.weak_entity();
                build_data.edition_file_actions.push((
                    action.label,
                    Rc::new(move |window, app| {
                        let _ = weak.update(app, |view, cx| {
                            view.open_edition_action(&action.id, window, cx);
                        });
                    }),
                ));
            }
        }
        if menu.id == "tools" {
            for action in self
                .state
                .edition_hooks
                .tools_menu_actions(&self.state.session)
            {
                let weak = cx.weak_entity();
                build_data.edition_tools.push((
                    action.label,
                    Rc::new(move |window, app| {
                        let _ = weak.update(app, |view, cx| {
                            view.open_edition_action(&action.id, window, cx);
                        });
                    }),
                ));
            }
        }
        let canvas_focus = self.canvas_view.read(cx).focus_handle(cx);
        let trigger_bottom_px = self.classic_menu.trigger_bottom_px(idx);
        self.classic_menu.clear_popup();
        let popup = build_classic_popup_menu(
            menu,
            build_data,
            canvas_focus,
            trigger_bottom_px,
            window,
            cx,
        );
        let popup_focus = popup.read(cx).focus_handle(cx);
        let sub = cx.subscribe_in(&popup, window, |view, _, _: &DismissEvent, window, cx| {
            view.handle_classic_menu_dismissed(window, cx);
        });
        self.classic_menu.bar.open_menu(idx);
        self.classic_menu.open_popup = Some(popup);
        self.classic_menu.popup_subscription = Some(sub);
        window.focus(&popup_focus, cx);
        cx.notify();
    }

    pub(super) fn build_classic_menu_callbacks(&self, cx: &Context<Self>) -> ClassicMenuCallbacks {
        let w_slot = cx.weak_entity();
        let w_tpl = cx.weak_entity();
        let w_rec = cx.weak_entity();
        let w_tpl_path = cx.weak_entity();
        let w_tb = cx.weak_entity();
        let w_tb_reset = cx.weak_entity();
        let color_picker_cb = Self::color_picker_dispatcher_for_weak(&cx.weak_entity());
        ClassicMenuCallbacks {
            on_slot: Rc::new(move |slot_id, value, window, app| {
                let _ = w_slot.update(app, |view, cx| {
                    view.activate_chrome_slot(slot_id, value, window, cx);
                });
            }),
            on_save_as_template: Rc::new(move |window, app| {
                let _ = w_tpl.update(app, |view, cx| {
                    view.trigger_save_as_template(window, cx);
                });
            }),
            on_open_recent: Rc::new(move |path, window, app| {
                let _ = w_rec.update(app, |view, cx| {
                    view.open_recent_path(path, window, cx);
                });
            }),
            on_new_from_template_path: Rc::new(move |path, window, app| {
                let _ = w_tpl_path.update(app, |view, cx| {
                    view.new_from_template_path(path, window, cx);
                });
            }),
            on_toggle_toolbar: Rc::new(move |kind, _window, app| {
                let _ = w_tb.update(app, |view, cx| {
                    toggle_classic_toolbar_visibility(&mut view.state, kind);
                    cx.notify();
                });
            }),
            on_reset_toolbar_rows: Rc::new(move |_window, app| {
                let _ = w_tb_reset.update(app, |view, cx| {
                    view.state.chrome.classic_toolbar_rows = default_classic_toolbar_rows();
                    let _ = view.state.sync_and_persist_settings();
                    cx.notify();
                });
            }),
            on_open_color_picker: Some(color_picker_cb),
        }
    }

    pub(super) fn handle_classic_menu_dismissed(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(open_idx) = self.classic_menu.bar.active_menu
            && self.classic_menu.trigger_contains_mouse(open_idx, window)
        {
            self.classic_menu.suppressed_reopen_menu = Some(open_idx);
            let weak = cx.weak_entity();
            window.defer(cx, move |_, app| {
                let _ = weak.update(app, |view, _| {
                    view.classic_menu.suppressed_reopen_menu = None;
                });
            });
        }
        self.classic_menu.clear_popup();
        let find_has_focus = self
            .find_input
            .as_ref()
            .is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window));
        let target = classic_menu_dismiss_focus_target(
            &self.state.chrome,
            find_has_focus,
            window.focused(cx).is_some(),
        );
        self.apply_backstage_focus(target, window, cx);
        cx.notify();
    }

    pub(super) fn ensure_classic_menu_focus_subscription(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.classic_menu.bar_focus_subscription.is_some() {
            return;
        }
        let bar_focus = self.classic_menu.bar_focus_handle.clone();
        let sub = cx.on_focus_out(
            &bar_focus,
            window,
            |view, _event: FocusOutEvent, window, cx| {
                view.handle_classic_menu_bar_focus_out(window, cx);
            },
        );
        self.classic_menu.bar_focus_subscription = Some(sub);
    }

    pub(super) fn handle_classic_menu_bar_focus_out(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.classic_menu.clear_stale_focus_on_blur(window) {
            cx.notify();
        }
    }
}
