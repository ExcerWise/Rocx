use super::*;

impl AppWorkspaceView {
    /// Constructs a workspace view wrapping initial document state and optional smoke exit delay.
    #[must_use]
    pub fn new(
        state: DocumentWindowState,
        smoke_exit_ms: Option<u64>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_runtime(state, WorkspaceRuntime::default(), smoke_exit_ms, cx)
    }

    /// Constructs a workspace view with active AutoRecover and loopback TCP control runtime.
    #[must_use]
    pub fn new_with_runtime(
        mut state: DocumentWindowState,
        runtime: WorkspaceRuntime,
        smoke_exit_ms: Option<u64>,
        cx: &mut Context<Self>,
    ) -> Self {
        state.chrome.control_badge = runtime
            .control
            .as_ref()
            .map(ControlBridge::control_badge_text);
        let initial_words = compute_word_count(&state.session);
        let initial_zoom_pct = (state.session.zoom() * 100.0).round().clamp(20.0, 600.0) as f32;
        let zoom_slider = cx.new(|_| {
            SliderState::new()
                .min(20.0)
                .max(600.0)
                .step(5.0)
                .default_value(initial_zoom_pct)
        });
        let zoom_sub = cx.subscribe(&zoom_slider, |view, _, event: &SliderEvent, cx| {
            if view.syncing_zoom_slider {
                return;
            }
            let raw_pct = match event {
                SliderEvent::Change(val) | SliderEvent::Release(val) => val.end(),
            };
            let target_zoom = f64::from(raw_pct.clamp(20.0, 600.0)) / 100.0;
            if (view.state.session.zoom() - target_zoom).abs() >= 0.005 {
                let zoom_before = view.state.session.zoom();
                let anchors = view.capture_zoom_anchors();
                let mut cb = WindowChromeCallbacks::default();
                let _ = HostChromeRouter::activate_slot(
                    &mut view.state,
                    "view.zoom",
                    Some(json!(target_zoom)),
                    &mut cb,
                );
                if (view.state.session.zoom() - zoom_before).abs() > f64::EPSILON {
                    view.restore_zoom_anchors(anchors);
                }
                cx.notify();
            }
        });
        let image_opacity_slider = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(100.0)
                .step(1.0)
                .default_value(100.0)
        });
        let image_opacity_sub =
            cx.subscribe(&image_opacity_slider, |view, _, event: &SliderEvent, cx| {
                if view.syncing_image_controls {
                    return;
                }
                let (raw_pct, is_release) = match event {
                    SliderEvent::Change(val) => (val.end(), false),
                    SliderEvent::Release(val) => (val.end(), true),
                };
                let target_pct = raw_pct.round().clamp(0.0, 100.0) as i32;
                let group = *view
                    .opacity_drag_history_group
                    .get_or_insert_with(|| HistoryGroup::fresh().0);
                if let Some(ref model) = view.image_pane_model {
                    let cmd = model.opacity_command(target_pct, Some(group));
                    if view.state.session.execute_command(cmd).is_ok() {
                        view.invalidate_document_caches();
                    }
                }
                if is_release {
                    view.opacity_drag_history_group = None;
                }
                cx.notify();
            });
        let image_rotation_slider = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(360.0)
                .step(1.0)
                .default_value(0.0)
        });
        let image_rotation_sub = cx.subscribe(
            &image_rotation_slider,
            |view, _, event: &SliderEvent, cx| {
                if view.syncing_image_controls {
                    return;
                }
                let (raw_deg, is_release) = match event {
                    SliderEvent::Change(val) => (val.end(), false),
                    SliderEvent::Release(val) => (val.end(), true),
                };
                let target_deg = f64::from(raw_deg.round().clamp(0.0, 360.0));
                let group = *view
                    .rotation_drag_history_group
                    .get_or_insert_with(|| HistoryGroup::fresh().0);
                if let Some(ref model) = view.image_pane_model {
                    let cmd = model.rotation_command(target_deg, Some(group));
                    if view.state.session.execute_command(cmd).is_ok() {
                        view.invalidate_document_caches();
                    }
                }
                if is_release {
                    view.rotation_drag_history_group = None;
                }
                cx.notify();
            },
        );
        let ImageEffectSliders {
            brightness: image_brightness_slider,
            contrast: image_contrast_slider,
            saturation: image_saturation_slider,
            gamma: image_gamma_slider,
            subs: effect_subs,
        } = Self::create_image_effect_sliders(cx);
        let workspace_weak = cx.entity().downgrade();
        let canvas_view = cx.new(|cx| {
            DocumentCanvasView::new_for_pane(workspace_weak.clone(), SplitPaneFocus::Top, cx)
        });
        let split_canvas_view = cx
            .new(|cx| DocumentCanvasView::new_for_pane(workspace_weak, SplitPaneFocus::Bottom, cx));
        let classic_menu = ClassicMenuHostState::new(cx);
        let has_version_store = state.session.version_store().is_some();
        let last_synced_full_screen = state.session.full_screen();
        Self {
            state,
            runtime,
            focus_handle: cx.focus_handle(),
            chrome_focus_handle: cx.focus_handle(),
            left_pane_focus_handle: cx.focus_handle(),
            right_pane_focus_handle: cx.focus_handle(),
            status_bar_focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            split_scroll_handle: ScrollHandle::new(),
            canvas_view,
            split_canvas_view,
            split_container_bounds: Rc::new(Cell::new(Bounds::default())),
            split_drag_active: false,
            workspace_split_bounds: Rc::new(Cell::new(Bounds::default())),
            dock_resize_drag: None,
            detached_pane_drag: None,
            toolbar_drag: None,
            toolbar_item_bounds: Rc::new(RefCell::new(BTreeMap::new())),
            classic_toolbar_drag: None,
            classic_toolbar_row_bounds: Rc::new(RefCell::new(Vec::new())),
            classic_toolbar_bar_bounds: Rc::new(RefCell::new(Vec::new())),
            external_drag_active: false,
            last_synced_full_screen,
            last_applied_theme: None,
            last_applied_ui_scale: None,
            keytips: KeyTipState::default(),
            alt_tracker: AltPressTracker::default(),
            classic_menu,
            tile_cache: TileCache::default(),
            paint_cache: PagePaintCache::default(),
            geometry_cache: None,
            ruler_drag: None,
            ruler_context_menu: None,
            last_ruler_key: None,
            last_ruler: None,
            last_split_ruler: None,
            horizontal_ruler_bounds: Rc::new(Cell::new(Bounds::default())),
            vertical_ruler_bounds: Rc::new(Cell::new(Bounds::default())),
            split_horizontal_ruler_bounds: Rc::new(Cell::new(Bounds::default())),
            split_vertical_ruler_bounds: Rc::new(Cell::new(Bounds::default())),
            ruler_tab_alignment: RulerTabAlignment::Left,
            last_os_scale: 1.0,
            missing_fonts_key: None,
            missing_fonts: Vec::new(),
            smoke_exit_ms,
            smoke_scheduled: false,
            close_guard_registered: false,
            help_pick: HelpPickState::default(),
            help_hit_registry: HelpHitRegistry::default(),
            help_activation_sub: None,
            regex_help_window: None,
            initial_focus_set: false,
            recovery_scan_started: false,
            startup_update_check_started: false,
            control_poller_started: false,
            async_file_dialog_active: false,
            pending_edition_panel_callback: None,
            pending_docprops_external_path: None,
            zoom_slider,
            font_size_input: None,
            mini_font_size_input: None,
            syncing_font_size_input: false,
            last_font_size_input_pt: None,
            dialog_host: dialogs::DialogHost::default(),
            find_input: None,
            start_screen_search_input: None,
            language_search_input: None,
            backstage_workspace_menu: None,
            library_due_picker: None,
            document_library_search_input: None,
            nav_tab: NavigationTabKind::Headings,
            find_query: String::new(),
            find_match_case: false,
            find_whole_word: false,
            find_match_mode: FindMatchMode::Literal,
            find_search_comments: false,
            find_error: None,
            find_key: None,
            find_matches: Vec::new(),
            active_find_index: 0,
            system_fonts_cache: None,
            font_catalog_key: None,
            font_catalog: Arc::from(Vec::new()),
            package_chrome_meta_key: None,
            package_chrome_meta: CachedPackageChromeMeta::default(),
            filtered_recent_key: None,
            recent_list_visible: false,
            filtered_recent_files: Vec::new(),
            last_canvas_pipeline_key: None,
            last_workspace_props: None,
            inspector_highlights: Vec::new(),
            inspector_highlights_revision: None,
            inspector_highlights_doc_id: None,
            inspector_highlights_generation: 0,
            style_catalog_key: None,
            style_catalog: Vec::new(),
            nav_outline_key: None,
            nav_outline: NavigationOutlineModel::default(),
            object_navigator: ObjectNavigatorModel::default(),
            collapsed_object_kinds: BTreeSet::new(),
            word_count_key: None,
            word_count_doc_cache: None,
            word_count: initial_words,
            caret_cache: CaretFormattingCache::default(),
            review_ui_cache: ReviewUiCache::default(),
            version_pane_key: None,
            version_pane_model: VersionHistoryPaneModel {
                items: Vec::new(),
                has_version_store,
                can_save_named: false,
                can_restore_into_current: false,
                disabled_reason_key: None,
                disabled_reason: None,
            },
            version_refresh_epoch: 0,
            version_rename_input: None,
            renaming_version_id: None,
            version_status_notice: None,
            version_focus_rename: false,
            comment_composer_input: None,
            comment_reply_input: None,
            comment_edit_input: None,
            active_reply_comment_id: None,
            editing_comment_id: None,
            focus_comment_composer: false,
            focus_comment_thread: false,
            inspector_key: None,
            inspector_summary: StyleInspectorSummary::default(),
            styles_pane_filter: ribbon::StylesPaneFilter::All,
            styles_pane_hierarchical: false,
            pending_dialog_style_id: None,
            image_pane_key: None,
            image_pane_model: None,
            image_width_input: None,
            image_height_input: None,
            image_opacity_input: None,
            image_rotation_input: None,
            image_alt_text_input: None,
            image_opacity_slider,
            image_rotation_slider,
            image_brightness_slider,
            image_contrast_slider,
            image_saturation_slider,
            image_gamma_slider,
            image_lock_aspect: true,
            syncing_image_controls: false,
            opacity_drag_history_group: None,
            rotation_drag_history_group: None,
            effects_drag_history_group: None,
            last_selected_drawing: None,
            panel_before_image_selection: None,
            replace_image_preserve_size: false,
            table_pane_key: None,
            table_pane_model: None,
            table_caret_tracker: TableCaretPanelTracker::default(),
            a11y_announcer: A11yLiveAnnouncer::new(),
            a11y_tracker: WorkspaceA11yAnnouncementTracker::new(),
            backstage_templates_loaded: false,
            home_template_language: None,
            backstage_templates_lang: None,
            backstage_templates: Vec::new(),
            backstage_template_keys: BTreeMap::new(),
            template_preview_cache: TemplatePreviewCache::default(),
            recent_preview_keys_source: None,
            recent_preview_keys: BTreeMap::new(),
            recent_preview_cache: TemplatePreviewCache::default(),
            library_scanned_roots: Vec::new(),
            library_search_paths: None,
            library_scan_generation: 0,
            library_search_debounce_task: None,
            library_search_generation: 0,
            library_content_matches: None,
            library_text_cache: Arc::new(std::sync::Mutex::new(LibraryTextCache::default())),
            library_preview_keys: BTreeMap::new(),
            library_preview_cache: TemplatePreviewCache::with_capacity(MAX_LIBRARY_PREVIEWS),
            library_preview_in_flight: BTreeSet::new(),
            library_model: None,
            library_layout: None,
            library_scroll: gpui_kit::base::VirtualListScrollHandle::new(),
            library_scan_progress: Arc::default(),
            library_task_progress: None,
            library_task_generation: 0,
            library_settings_dirty: false,
            library_settings_persist_task: None,
            library_undo: Vec::new(),
            live_preview_ctrl: LivePreviewController::default(),
            live_preview_debounce_task: None,
            auto_save_interval_active: None,
            auto_save_task: None,
            edition_scheduler_task: None,
            edition_background_in_flight: false,
            edition_background_lifetime: None,
            preview_paint_cache: PagePaintCache::default(),
            preview_tile_cache: TileCache::with_budget(32 * 1024 * 1024),
            thumb_cache: ThumbnailCache::default(),
            thumb_scroll_handle: ScrollHandle::new(),
            thumb_doc_id: None,
            thumb_debounce_task: None,
            thumb_debounce_generation: 0,
            syncing_zoom_slider: false,
            outline_inline_input: None,
            outline_editing_node_id: None,
            outline_inline_last_synced_revision: None,
            outline_focus_inline: false,
            syncing_outline_input: false,
            outline_edit_history_group: None,
            mini_toolbar: FloatingMiniToolbarState::default(),
            pending_mini_toolbar_show: false,
            last_mini_scroll_offset: (0.0, 0.0),
            canvas_area_bounds: Rc::new(Cell::new(Bounds::default())),
            ribbon_tab_bar_bounds: Rc::new(Cell::new(Bounds::default())),
            _chrome_subscriptions: {
                let mut subs = vec![zoom_sub, image_opacity_sub, image_rotation_sub];
                subs.extend(effect_subs);
                subs
            },
        }
    }

    /// Returns a clone of the active AutoRecover handle when crash recovery is enabled.
    #[must_use]
    pub fn recovery_handle(&self) -> Option<RecoveryHandle> {
        self.runtime
            .recovery
            .as_ref()
            .map(RecoveryCoordinator::handle)
    }

    /// Invalidates cached display lists and missing-font scan after structural or style changes.
    pub(crate) fn invalidate_document_caches(&mut self) {
        self.paint_cache.invalidate_for_edit();
        self.geometry_cache = None;
        self.last_ruler_key = None;
        self.last_ruler = None;
        self.missing_fonts_key = None;
        self.font_catalog_key = None;
        self.package_chrome_meta_key = None;
        self.last_canvas_pipeline_key = None;
        self.last_workspace_props = None;
        self.style_catalog_key = None;
        self.nav_outline_key = None;
        self.word_count_key = None;
        self.word_count_doc_cache = None;
        self.caret_cache.invalidate();
        self.review_ui_cache.invalidate();
        self.inspector_key = None;
        self.image_pane_key = None;
        self.find_key = None;
        self.backstage_templates_loaded = false;
        self.backstage_templates_lang = None;
        self.backstage_template_keys.clear();
        self.recent_preview_keys_source = None;
        self.recent_preview_keys.clear();
        let _ = self.live_preview_ctrl.clear_all();
        self.live_preview_debounce_task = None;
        self.preview_paint_cache.clear();
        self.preview_tile_cache.clear();
    }

    /// Invalidates cached word-count and outline heading-stat projections when the active
    /// word counting method changes.
    pub(crate) fn invalidate_word_count_caches(&mut self) {
        self.nav_outline_key = None;
        self.word_count_key = None;
        self.word_count_doc_cache = None;
    }

    /// Invalidates only visual/viewport caches when committing Settings changes (avoids expensive font/template rescans).
    pub(crate) fn invalidate_visual_settings_caches(&mut self) {
        self.paint_cache.clear();
        self.preview_paint_cache.clear();
        self.geometry_cache = None;
        self.last_ruler_key = None;
        self.last_ruler = None;
        self.last_canvas_pipeline_key = None;
        self.last_workspace_props = None;
        self.thumb_cache.clear();
        self.caret_cache.invalidate();
        self.invalidate_word_count_caches();
        self.backstage_templates_loaded = false;
        self.backstage_templates_lang = None;
    }

    pub(super) fn resolve_package_chrome_meta(&mut self) -> CachedPackageChromeMeta {
        let doc_id = self.state.session.document_id().clone();
        let rev = self.state.session.store().revision();
        let hf_sec = rocx_commands::active_header_footer_section_index(&self.state.session);
        let key = (doc_id, rev, hf_sec);
        if self.package_chrome_meta_key.as_ref() != Some(&key) {
            let pkg = self.state.session.package();
            let (active_color_scheme, active_font_scheme) = active_theme_preset_ids(pkg);
            let citation_style = rocx_store::read_bibliography_from_package(pkg).selected_style;
            let hf_summary = rocx_store::read_section_hf_state(pkg, hf_sec);
            self.package_chrome_meta = CachedPackageChromeMeta {
                active_color_scheme,
                active_font_scheme,
                citation_style,
                hf_header_distance_twips: hf_summary.header_distance_twips,
                hf_footer_distance_twips: hf_summary.footer_distance_twips,
            };
            self.package_chrome_meta_key = Some(key);
        }
        self.package_chrome_meta
    }

    pub(super) fn prune_missing_recents(&mut self) {
        let sandbox = self.state.session.sandbox();
        let settings = &mut self.state.settings;
        let missing: BTreeSet<_> = settings
            .recent_files
            .iter()
            .chain(&settings.pinned_recent_files)
            .filter(|path| confirmed_missing(path, sandbox))
            .cloned()
            .collect();
        if !missing.is_empty() {
            for path in missing {
                settings.remove_recent_file(&path);
                self.recent_preview_keys.remove(&path);
            }
            self.filtered_recent_key = None;
            self.recent_preview_keys_source = None;
            let _ = self.state.sync_and_persist_settings();
        }
    }

    pub(super) fn resolve_filtered_recent_files(&mut self) -> Vec<PathBuf> {
        let confined = self.state.session.sandbox().is_confined();
        let key = (self.state.settings.recent_files.clone(), confined);
        if self.filtered_recent_key.as_ref() != Some(&key) {
            self.filtered_recent_files = filter_recent_files_for_sandbox(
                &self.state.settings.recent_files,
                self.state.session.sandbox(),
            );
            self.filtered_recent_key = Some(key);
        }
        self.filtered_recent_files.clone()
    }

    /// Dispatches a host-level action (`NewWindow`, `OpenFile`, `SaveAs`, `Export*`, `InsertImage`).
    pub(crate) fn trigger_host_action(
        &mut self,
        action: HostRequestedAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            HostRequestedAction::NewWindow => {
                let spec = sdi_spec_from_state(&self.state);
                match spawn_sdi_window(&spec) {
                    Ok(_) => {
                        self.state.chrome.clear_status_banner();
                    }
                    Err(err) => {
                        self.state.chrome.set_status_banner(
                            crate::state::StatusBannerKind::Error,
                            err.to_string(),
                        );
                    }
                }
                cx.notify();
            }
            HostRequestedAction::OpenFile => {
                if self
                    .state
                    .request_dirty_guard(PendingLifecycleAction::OpenDocument { path: None })
                {
                    self.open_native_multi_file_dialog(FileDialogKind::Open, window, cx);
                } else {
                    self.sync_active_dialog_to_window(window, cx);
                    cx.notify();
                }
            }
            HostRequestedAction::NewFromTemplate => {
                if self
                    .state
                    .request_dirty_guard(PendingLifecycleAction::NewFromTemplate { path: None })
                {
                    self.open_native_file_dialog(FileDialogKind::NewFromTemplate, window, cx);
                } else {
                    self.sync_active_dialog_to_window(window, cx);
                    cx.notify();
                }
            }
            HostRequestedAction::SaveAs => self.open_native_save_dialog(false, window, cx),
            HostRequestedAction::ExportMarkdown => self.open_native_export_dialog("md", window, cx),
            HostRequestedAction::ExportOdt => self.open_native_export_dialog("odt", window, cx),
            HostRequestedAction::ExportFodt => self.open_native_export_dialog("fodt", window, cx),
            HostRequestedAction::ExportHwpx => self.open_native_export_dialog("hwpx", window, cx),
            HostRequestedAction::ExportRtf => self.open_native_export_dialog("rtf", window, cx),
            HostRequestedAction::ExportTxt => self.open_native_export_dialog("txt", window, cx),
            HostRequestedAction::ExportHtml => self.open_native_export_dialog("html", window, cx),
            HostRequestedAction::ExportEpub => self.open_native_export_dialog("epub", window, cx),
            HostRequestedAction::ExportPdf => self.open_native_export_dialog("pdf", window, cx),
            HostRequestedAction::InsertImage => {
                self.open_native_file_dialog(FileDialogKind::InsertImage, window, cx);
            }
            HostRequestedAction::ApplyConcordance => {
                self.open_native_file_dialog(FileDialogKind::Concordance, window, cx);
            }
            HostRequestedAction::InsertMasterSubDocument => {
                self.open_native_multi_file_dialog(FileDialogKind::MasterSubDoc, window, cx);
            }
            HostRequestedAction::StartScreen => {
                self.trigger_open_start_screen(window, cx);
            }
            HostRequestedAction::DocumentLibrary => {
                self.open_document_library(window, cx);
            }
            HostRequestedAction::Exit => {
                self.trigger_exit_window(window, cx);
            }
            HostRequestedAction::OpenOnlineHelp => {
                cx.open_url(&crate::ui::help::online_help_url(
                    self.state.session.locale(),
                ));
            }
            HostRequestedAction::OpenHowToHelp => {
                cx.open_url(&crate::ui::help::how_to_help_url(
                    self.state.session.locale(),
                ));
            }
            HostRequestedAction::CheckForUpdates => {
                self.start_manual_update_check(window, cx);
            }
        }
    }

    /// Closes the current document and window, prompting to save first when the document is dirty.
    pub(crate) fn trigger_exit_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.chrome.backstage_open = false;
        if self.state.request_window_close() {
            crate::ui::dialogs::persist_and_close_all_dialog_windows(self, window, cx);
            self.state.close_confirmed = true;
            window.remove_window();
        } else {
            self.sync_active_dialog_to_window(window, cx);
            cx.notify();
        }
    }

    /// Creates a new document in the current SDI window, guarding dirty edits first.
    pub(crate) fn trigger_new_blank(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self
            .state
            .request_dirty_guard(PendingLifecycleAction::NewBlankDocument)
        {
            self.sync_active_dialog_to_window(window, cx);
            cx.notify();
            return;
        }
        self.apply_new_blank_now(window, cx);
    }

    /// Persists changes to the bound path, or prompts for `Save As` on untitled/lossy documents.
    pub(crate) fn trigger_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.session.requires_save_as() {
            self.open_native_save_dialog(false, window, cx);
            return;
        }
        let staged = match &self.state.session.lifecycle().opened_format {
            FormatId::Markdown => self
                .state
                .stage_markdown_save_if_lossy(MarkdownSaveMode::DirectSave),
            FormatId::Odt | FormatId::Fodt => {
                self.state.stage_odt_save_if_lossy(OdtSaveMode::DirectSave)
            }
            FormatId::Hwpx => {
                self.state
                    .stage_lossy_export_with_mode(None, "hwpx", ExportLossMode::DirectSave)
            }
            _ => false,
        };
        if staged {
            self.schedule_dialog_sync(window, cx);
            return;
        }
        if self
            .state
            .stage_languages_overview_if_multilingual(crate::state::LanguageSaveMode::DirectSave)
        {
            self.schedule_dialog_sync(window, cx);
            return;
        }
        self.commit_direct_save(window, cx);
    }

    pub(super) fn schedule_dialog_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.defer_in(window, |view, win, cx| {
            view.sync_active_dialog_to_window(win, cx);
        });
        cx.notify();
    }

    pub(super) fn finish_committed_save(
        &mut self,
        outcome: &SaveOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let synced_hwpx = !outcome.stripped_categories.is_empty() && is_hwpx_path(&outcome.path);
        if let Some(banner_key) = post_save_status_banner_key(outcome) {
            self.reset_document_switch_caches();
            self.canvas_view
                .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
            self.state.chrome.set_status_banner(
                crate::state::StatusBannerKind::Warning,
                catalog(self.state.session.locale()).translate(banner_key),
            );
        } else if synced_hwpx {
            self.reset_document_switch_caches();
            self.canvas_view
                .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
            self.state.chrome.clear_status_banner();
        } else {
            self.state.chrome.clear_status_banner();
        }
        self.bump_version_history_epoch();
        self.finish_pending_after_save(window, cx);
    }

    pub(super) fn commit_direct_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match execute_save_direct_detailed(&mut self.state) {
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

    pub(crate) fn confirm_pending_markdown_save(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.chrome.active_dialog = ActiveDialog::None;
        let dispatch = self
            .state
            .pending_markdown_save
            .take()
            .map(|p| match p.mode {
                MarkdownSaveMode::DirectSave => LossySaveDispatch::DirectSave,
                MarkdownSaveMode::SaveAs { path } => LossySaveDispatch::SaveAs(path),
                MarkdownSaveMode::Export { path } => {
                    LossySaveDispatch::Export { path, format: "md" }
                }
            });
        self.commit_lossy_save_dispatch(dispatch, window, cx);
    }

    pub(crate) fn confirm_pending_odt_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.chrome.active_dialog = ActiveDialog::None;
        let dispatch = self.state.pending_odt_save.take().map(|p| match p.mode {
            OdtSaveMode::DirectSave => LossySaveDispatch::DirectSave,
            OdtSaveMode::SaveAs { path } => LossySaveDispatch::SaveAs(path),
            OdtSaveMode::Export { path } => LossySaveDispatch::Export {
                path,
                format: "odt",
            },
        });
        self.commit_lossy_save_dispatch(dispatch, window, cx);
    }

    pub(super) fn commit_lossy_save_dispatch(
        &mut self,
        dispatch: Option<LossySaveDispatch>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dispatch) = dispatch else {
            cx.notify();
            return;
        };
        match dispatch {
            LossySaveDispatch::DirectSave => self.commit_direct_save(window, cx),
            LossySaveDispatch::SaveAs(path) => self.commit_save_as_file(&path, false, window, cx),
            LossySaveDispatch::Export { path, format } => {
                self.commit_exported_file(&path, format, cx);
            }
        }
    }

    pub(crate) fn redirect_pending_markdown_save_to_docx(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.cancel_pending_markdown_save();
        self.open_native_save_dialog_with_mode(SaveDialogMode::ForceDocx, window, cx);
        cx.notify();
    }

    pub(crate) fn redirect_pending_odt_save_to_docx(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.cancel_pending_odt_save();
        self.open_native_save_dialog_with_mode(SaveDialogMode::ForceDocx, window, cx);
        cx.notify();
    }

    pub(crate) fn cancel_pending_markdown_save(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.cancel_pending_markdown_save();
        self.state.pending_lifecycle_action = None;
        cx.notify();
    }

    pub(crate) fn cancel_pending_odt_save(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.state.cancel_pending_odt_save();
        self.state.pending_lifecycle_action = None;
        cx.notify();
    }

    pub(crate) fn cancel_pending_language_save(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.cancel_pending_language_save();
        self.state.pending_lifecycle_action = None;
        cx.notify();
    }

    pub(crate) fn resume_save_after_languages_overview(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.chrome.active_dialog = ActiveDialog::None;
        if let Some(pending) = self.state.pending_language_save.take() {
            match pending.mode {
                crate::state::LanguageSaveMode::DirectSave => self.commit_direct_save(window, cx),
                crate::state::LanguageSaveMode::SaveAs { path, as_template } => {
                    self.commit_save_as_file(&path, as_template, window, cx);
                }
            }
        } else {
            cx.notify();
        }
    }
}
