use super::*;

impl AppWorkspaceView {
    pub(super) fn append_top_chrome(
        &mut self,
        mut root: Stateful<gpui_kit::Div>,
        args: &TopChromeRenderArgs<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui_kit::Div> {
        if args.is_print_preview {
            let help_reg = self.help_registry_if_active();
            let pp_label = catalog(self.state.session.locale()).translate("view.printPreview");
            return root.child(
                div()
                    .id("workspace-chrome-landmark")
                    .flex_none()
                    .w_full()
                    .track_focus(&self.chrome_focus_handle)
                    .child(wrap_help_target(
                        self.build_print_preview_toolbar(args, cx),
                        help_reg.as_ref(),
                        HelpTarget::Workspace(WorkspaceHelpRegion::PrintPreview),
                        HELP_PRIORITY_CONTAINER,
                        pp_label,
                    )),
            );
        }
        if args.is_read_mode {
            let w_prev = args.weak.clone();
            let w_next = args.weak.clone();
            let w_edit = args.weak.clone();
            return root.child(
                div()
                    .id("workspace-chrome-landmark")
                    .flex_none()
                    .w_full()
                    .track_focus(&self.chrome_focus_handle)
                    .child(render_read_mode_top_bar(
                        &ReadModeBarProps {
                            state: &self.state,
                            current_page: args.current_page,
                            total_pages: args.total_pages,
                            tokens: args.chrome_tokens,
                            on_slot: Rc::clone(args.dispatch_slot),
                            on_prev_page: Rc::new(move |window, app| {
                                let _ = w_prev.update(app, |view, cx| {
                                    view.step_read_mode_page(-1, window, cx);
                                });
                            }),
                            on_next_page: Rc::new(move |window, app| {
                                let _ = w_next.update(app, |view, cx| {
                                    view.step_read_mode_page(1, window, cx);
                                });
                            }),
                            on_edit_document: Rc::new(move |window, app| {
                                let _ = w_edit.update(app, |view, cx| {
                                    view.exit_read_mode(window, cx);
                                });
                            }),
                        },
                        cx,
                    )),
            );
        }

        let w_qat_toggle = args.weak.clone();
        let w_qat_reset = args.weak.clone();
        let toolbar_custom = self.build_toolbar_customize_callbacks(args.weak);
        let help_reg = self.help_registry_if_active();
        root = root.child(render_qat_title_header(
            &QatHeaderProps {
                state: &self.state,
                keytips: &self.keytips,
                tokens: args.chrome_tokens,
                on_slot: Rc::clone(args.dispatch_slot),
                on_toggle_qat_slot: Rc::new(move |slot_id, _, app| {
                    let _ = w_qat_toggle.update(app, |view, cx| {
                        if view.state.toggle_qat_slot(slot_id) {
                            cx.notify();
                        }
                    });
                }),
                on_reset_qat_slots: Rc::new(move |_, app| {
                    let _ = w_qat_reset.update(app, |view, cx| {
                        view.state.reset_qat_slots();
                        cx.notify();
                    });
                }),
                toolbar_custom: Some(&toolbar_custom),
                help_registry: help_reg.as_ref(),
            },
            cx,
        ));
        let package_meta = self.resolve_package_chrome_meta();
        let w_master = args.weak.clone();
        let on_open_master_subdoc: crate::ui::slot_widgets::MasterSubDocOpenCallback =
            Rc::new(move |target_path, _, app| {
                let _ = w_master.update(app, |view, cx| {
                    let _ = launch_master_subdoc_sdi_with(
                        &mut view.state,
                        &target_path,
                        spawn_sdi_window,
                    );
                    cx.notify();
                });
            });
        let font_size_input = self.ensure_and_sync_font_size_input(
            false,
            args.caret_formatting.font_size_pt,
            window,
            cx,
        );
        let on_set_border_style = Self::make_border_style_setter(args.weak);
        if self.state.chrome.chrome_mode == ChromeMode::ModernRibbon
            || self.state.chrome.backstage_open
        {
            let w_tab = args.weak.clone();
            let w_styles = args.weak.clone();
            let w_edition_ribbon = args.weak.clone();
            let live_preview_cb = Self::live_preview_dispatcher_for_weak(args.weak);
            root.child(
                div()
                    .id("workspace-chrome-landmark")
                    .flex_none()
                    .w_full()
                    .track_focus(&self.chrome_focus_handle)
                    .child(render_ribbon_tabs_and_strip(
                        &RibbonRenderProps {
                            state: &self.state,
                            keytips: &self.keytips,
                            fonts: &self.font_catalog,
                            styles: &self.style_catalog,
                            caret_formatting: args.caret_formatting,
                            font_size_input: Some(&font_size_input),
                            on_set_border_style: Some(on_set_border_style),
                            reviewers: self.review_ui_cache.reviewers(),
                            author_colors: self.review_ui_cache.author_colors(),
                            package_meta,
                            tokens: args.chrome_tokens,
                            tab_bar_bounds: Rc::clone(&self.ribbon_tab_bar_bounds),
                            on_slot: Rc::clone(args.dispatch_slot),
                            on_select_tab: Rc::new(move |tab_id, window, app| {
                                let _ = w_tab.update(app, |view, cx| {
                                    view.select_ribbon_tab(tab_id, window, cx);
                                });
                            }),
                            on_open_styles_pane: Rc::new(move |_, app| {
                                let _ =
                                    w_styles.update(app, |view, cx| view.toggle_styles_pane(cx));
                            }),
                            on_live_preview: Some(live_preview_cb),
                            on_open_color_picker: Some(Self::color_picker_dispatcher_for_weak(
                                args.weak,
                            )),
                            help_registry: help_reg.as_ref(),
                            on_open_master_subdoc: Rc::clone(&on_open_master_subdoc),
                            on_edition_action: Rc::new(move |action_id, window, app| {
                                let _ = w_edition_ribbon.update(app, |view, cx| {
                                    view.open_edition_action(&action_id, window, cx);
                                });
                            }),
                        },
                        cx,
                    )),
            )
        } else {
            self.sync_classic_menu_count();
            self.ensure_classic_menu_focus_subscription(window, cx);
            self.classic_menu.sync_live_focus_in_window(window);
            let show_mnemonics = self.alt_tracker.is_clean_alt_held()
                || self.classic_menu.bar.focused_or_active_index().is_some();
            let w_styles = args.weak.clone();
            let live_preview_cb = Self::live_preview_dispatcher_for_weak(args.weak);
            let classic_slot_ctx = SlotRenderContext {
                id_prefix: "classic",
                locale: self.state.session.locale(),
                compact: true,
                fonts: &self.font_catalog,
                styles: &self.style_catalog,
                active_style_id: args.caret_formatting.paragraph_style.style_id.as_deref(),
                citation_style: package_meta.citation_style,
                active_color_scheme: package_meta.active_color_scheme,
                active_font_scheme: package_meta.active_font_scheme,
                current_font_family: &args.caret_formatting.font_family,
                current_font_size_pt: args.caret_formatting.font_size_pt,
                font_size_input: Some(&font_size_input),
                active_slot_colors: Some(&self.state.chrome.toolbar_color_feedback),
                in_table: crate::chrome_router::selection_in_table(&self.state.session),
                active_border_style: self.state.chrome.active_border_style,
                on_set_border_style: Some(on_set_border_style),
                current_line_spacing_multiple:
                    crate::ui::slot_widgets::line_spacing_multiple_from_style(
                        args.caret_formatting.paragraph_style.line_spacing,
                    ),
                current_zoom: self.state.session.zoom(),
                markup_mode: self.state.session.markup_mode(),
                markup_filter: self.state.session.markup_filter(),
                ui_theme_preference: self.state.session.ui_theme_preference(),
                ui_scale: self.state.session.ui_scale(),
                grid_config: self.state.session.grid_config().sanitized(),
                reviewers: self.review_ui_cache.reviewers(),
                author_colors: self.review_ui_cache.author_colors(),
                image_crop_mode: self.state.chrome.image_crop_mode,
                hf_header_distance_twips: package_meta.hf_header_distance_twips,
                hf_footer_distance_twips: package_meta.hf_footer_distance_twips,
                tokens: args.chrome_tokens,
                on_slot: Rc::clone(args.dispatch_slot),
                on_open_styles_pane: Some(Rc::new(move |_, app| {
                    let _ = w_styles.update(app, |view, cx| view.toggle_styles_pane(cx));
                })),
                on_live_preview: Some(live_preview_cb),
                on_open_color_picker: Some(Self::color_picker_dispatcher_for_weak(args.weak)),
                help_registry: help_reg.as_ref(),
            };
            let toolbar_rows_cb = self.build_classic_toolbar_row_callbacks(args.weak);
            root.child(render_classic_chrome(
                &ClassicChromeProps {
                    state: &self.state,
                    menu_host: &self.classic_menu,
                    slot_ctx: &classic_slot_ctx,
                    tokens: args.chrome_tokens,
                    show_mnemonics,
                    toolbar_custom: Some(&toolbar_custom),
                    toolbar_rows: Some(&toolbar_rows_cb),
                    help_registry: help_reg.as_ref(),
                    on_open_master_subdoc,
                },
                cx,
            ))
        }
    }

    pub(super) fn build_backstage_element(
        &self,
        chrome_tokens: ChromeUiTokens,
        dispatch_slot: SlotDispatcher,
        weak: &gpui_kit::WeakEntity<Self>,
        cx: &App,
    ) -> AnyElement {
        let w_close = weak.clone();
        let w_start = weak.clone();
        let w_new = weak.clone();
        let w_tpl = weak.clone();
        let w_win = weak.clone();
        let w_abt = weak.clone();
        let w_rec = weak.clone();
        let w_tpl_path = weak.clone();
        let w_tpl_size = weak.clone();
        let w_tpl_collapse = weak.clone();
        let w_rec_collapse = weak.clone();
        let w_bs_section = weak.clone();
        let w_edition_bs = weak.clone();
        let template_cards = self.build_backstage_template_cards();
        let help_reg = self.help_registry_if_active();
        render_file_backstage(
            &BackstageProps {
                workspace_menu: self.backstage_workspace_menu.clone(),
                state: &self.state,
                personal_templates: &self.backstage_templates,
                template_cards: &template_cards,
                tokens: chrome_tokens,
                on_slot: dispatch_slot,
                on_close: Rc::new(move |window, app| {
                    let _ = w_close.update(app, |view, cx| {
                        view.close_backstage(window, cx);
                        cx.notify();
                    });
                }),
                on_open_start_screen: Rc::new(move |window, app| {
                    let _ = w_start.update(app, |view, cx| {
                        view.trigger_open_start_screen(window, cx);
                    });
                }),
                on_new_blank: Rc::new(move |window, app| {
                    let _ = w_new.update(app, |view, cx| {
                        view.close_backstage(window, cx);
                        view.trigger_new_blank(window, cx);
                    });
                }),
                on_save_as_template: Rc::new(move |window, app| {
                    let _ = w_tpl.update(app, |view, cx| {
                        view.close_backstage(window, cx);
                        view.trigger_save_as_template(window, cx);
                    });
                }),
                on_new_window: Rc::new(move |window, app| {
                    let _ = w_win.update(app, |view, cx| {
                        view.close_backstage(window, cx);
                        view.trigger_host_action(HostRequestedAction::NewWindow, window, cx);
                    });
                }),
                on_about: Rc::new(move |window, app| {
                    let _ = w_abt.update(app, |view, cx| {
                        view.close_backstage(window, cx);
                        view.open_dialog_for_kind(ActiveDialog::About, window, cx);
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
                on_set_templates_preview_size: Rc::new(move |size, _, app| {
                    let _ = w_tpl_size.update(app, |view, cx| {
                        view.set_templates_preview_size(size, cx);
                    });
                }),
                on_toggle_templates_collapsed: Rc::new(move |_, app| {
                    let _ = w_tpl_collapse.update(app, |view, cx| {
                        view.toggle_templates_section_collapsed(cx);
                    });
                }),
                on_toggle_recent_collapsed: Rc::new(move |_, app| {
                    let _ = w_rec_collapse.update(app, |view, cx| {
                        view.toggle_recent_section_collapsed(cx);
                    });
                }),
                on_select_section: Rc::new(move |section, _, app| {
                    let _ = w_bs_section.update(app, |view, cx| {
                        view.state.chrome.backstage_section = section;
                        cx.notify();
                    });
                }),
                on_edition_action: Rc::new(move |action_id, window, app| {
                    let _ = w_edition_bs.update(app, |view, cx| {
                        view.open_edition_action(&action_id, window, cx);
                    });
                }),
                help_registry: help_reg.as_ref(),
            },
            cx,
        )
    }

    pub(super) fn build_start_screen_element(
        &self,
        chrome_tokens: ChromeUiTokens,
        dispatch_slot: SlotDispatcher,
        weak: &gpui_kit::WeakEntity<Self>,
        search_input: &Entity<InputState>,
        language_search: &Entity<InputState>,
        cx: &App,
    ) -> AnyElement {
        let template_cards = self.build_backstage_template_cards();
        let recent_previews = self.build_start_screen_recent_previews();
        let model = build_start_screen_model_with_previews(
            &self.state.settings.recent_files,
            &self.state.settings.pinned_recent_files,
            &recent_previews,
            &template_cards,
            self.state.session.sandbox(),
            &self.state.chrome.start_screen.search_query,
        );
        let w_new = weak.clone();
        let w_open = weak.clone();
        let w_tpl = weak.clone();
        let w_doc_lib = weak.clone();
        let w_settings = weak.clone();
        let w_save_settings = weak.clone();
        let w_cat = weak.clone();
        let w_startup = weak.clone();
        let w_rec = weak.clone();
        let w_pin = weak.clone();
        let w_rem = weak.clone();
        let w_tpl_path = weak.clone();
        let w_close = weak.clone();

        let w_qat_toggle = weak.clone();
        let w_qat_reset = weak.clone();
        let w_classic_tb = weak.clone();
        let w_feat_settings = weak.clone();
        let w_wizard = weak.clone();
        let w_rec_size = weak.clone();
        let w_tpl_size = weak.clone();
        let w_rec_collapse = weak.clone();
        let w_tpl_collapse = weak.clone();
        let w_lang = weak.clone();
        render_start_screen(
            &StartScreenProps {
                state: &self.state,
                model: &model,
                template_language: self.gallery_language(),
                on_template_language: Rc::new(move |tag, _, app| {
                    let _ = w_lang.update(app, |view, cx| {
                        view.home_template_language = Some(tag);
                        cx.notify();
                    });
                }),
                search_input,
                language_search,
                tokens: chrome_tokens,
                on_new_blank: Rc::new(move |window, app| {
                    let _ = w_new.update(app, |view, cx| {
                        view.trigger_new_blank(window, cx);
                    });
                }),
                on_open_document: Rc::new(move |window, app| {
                    let _ = w_open.update(app, |view, cx| {
                        view.trigger_host_action(HostRequestedAction::OpenFile, window, cx);
                    });
                }),
                on_new_from_template: Rc::new(move |window, app| {
                    let _ = w_tpl.update(app, |view, cx| {
                        view.trigger_host_action(HostRequestedAction::NewFromTemplate, window, cx);
                    });
                }),
                on_open_settings: Rc::new(move |_, app| {
                    let _ = w_settings.update(app, |view, cx| {
                        let next = if view.state.chrome.start_screen.selected_category
                            == StartScreenCategory::Settings
                        {
                            StartScreenCategory::All
                        } else {
                            StartScreenCategory::Settings
                        };
                        view.state.chrome.start_screen.selected_category = next;
                        cx.notify();
                    });
                }),
                on_open_document_library: Rc::new(move |window, app| {
                    let _ = w_doc_lib.update(app, |view, cx| {
                        view.open_document_library(window, cx);
                    });
                }),
                on_save_settings: Rc::new(move |_, app| {
                    let _ = w_save_settings.update(app, |view, cx| {
                        view.save_start_screen_settings(cx);
                    });
                }),
                on_select_category: Rc::new(move |category, _, app| {
                    let _ = w_cat.update(app, |view, cx| {
                        view.state.chrome.start_screen.selected_category = category;
                        cx.notify();
                    });
                }),
                on_toggle_show_on_startup: Rc::new(move |_, app| {
                    let _ = w_startup.update(app, |view, cx| {
                        view.toggle_start_screen_on_startup(cx);
                    });
                }),
                on_open_recent: Rc::new(move |path, window, app| {
                    let _ = w_rec.update(app, |view, cx| {
                        view.open_recent_path(path, window, cx);
                    });
                }),
                on_toggle_pin_recent: Rc::new(move |path, _, app| {
                    let _ = w_pin.update(app, |view, cx| {
                        view.toggle_pin_recent_file(&path, cx);
                    });
                }),
                on_remove_recent: Rc::new(move |path, _, app| {
                    let _ = w_rem.update(app, |view, cx| {
                        view.remove_recent_file(&path, cx);
                    });
                }),
                on_new_from_template_path: Rc::new(move |path, window, app| {
                    let _ = w_tpl_path.update(app, |view, cx| {
                        view.new_from_template_path(path, window, cx);
                    });
                }),
                on_slot: dispatch_slot,
                on_toggle_qat_slot: Rc::new(move |slot_id, _, app| {
                    let _ = w_qat_toggle.update(app, |view, cx| {
                        if view.state.toggle_qat_slot(slot_id) {
                            cx.notify();
                        }
                    });
                }),
                on_reset_qat_slots: Rc::new(move |_, app| {
                    let _ = w_qat_reset.update(app, |view, cx| {
                        view.state.reset_qat_slots();
                        cx.notify();
                    });
                }),
                on_toggle_classic_toolbar: Rc::new(move |kind, _, app| {
                    let _ = w_classic_tb.update(app, |view, cx| {
                        toggle_classic_toolbar_visibility(&mut view.state, kind);
                        cx.notify();
                    });
                }),
                on_open_features_settings: Rc::new(move |window, app| {
                    let _ = w_feat_settings.update(app, |view, cx| {
                        view.dialog_host.pending_settings_tab =
                            Some(crate::ui::dialogs::shell_dialogs::SettingsTab::Features);
                        view.open_dialog_for_kind(ActiveDialog::Settings, window, cx);
                    });
                }),
                on_run_setup_wizard: Rc::new(move |window, app| {
                    let _ = w_wizard.update(app, |view, cx| {
                        view.dialog_host.onboarding = crate::ui::dialogs::onboarding_dialog::OnboardingWizardDialogState::from_visibility(
                            view.state.chrome.feature_visibility,
                            view.state.session.locale(),
                            false,
                        );
                        view.dialog_host.pending_preserve_dialog =
                            Some(ActiveDialog::OnboardingWizard);
                        view.open_dialog_for_kind(ActiveDialog::OnboardingWizard, window, cx);
                    });
                }),
                on_set_recent_preview_size: Rc::new(move |size, _, app| {
                    let _ = w_rec_size.update(app, |view, cx| {
                        view.set_recent_preview_size(size, cx);
                    });
                }),
                on_set_templates_preview_size: Rc::new(move |size, _, app| {
                    let _ = w_tpl_size.update(app, |view, cx| {
                        view.set_templates_preview_size(size, cx);
                    });
                }),
                on_toggle_recent_collapsed: Rc::new(move |_, app| {
                    let _ = w_rec_collapse.update(app, |view, cx| {
                        view.toggle_recent_section_collapsed(cx);
                    });
                }),
                on_toggle_templates_collapsed: Rc::new(move |_, app| {
                    let _ = w_tpl_collapse.update(app, |view, cx| {
                        view.toggle_templates_section_collapsed(cx);
                    });
                }),
                on_close: Rc::new(move |window, app| {
                    let _ = w_close.update(app, |view, cx| {
                        view.close_start_screen(window, cx);
                    });
                }),
            },
            cx,
        )
    }

    pub(super) fn build_document_library_element(
        &self,
        chrome_tokens: ChromeUiTokens,
        layout: &Rc<LibraryLayout>,
        weak: &gpui_kit::WeakEntity<Self>,
        search_input: &Entity<InputState>,
        cx: &App,
    ) -> AnyElement {
        let w_close = weak.clone();
        let w_add = weak.clone();
        let w_refresh = weak.clone();
        let w_remove = weak.clone();
        let w_hidden = weak.clone();
        let w_lib_collapse = weak.clone();
        let w_clear = weak.clone();
        let w_scope = weak.clone();
        let w_regex = weak.clone();
        let w_click = weak.clone();
        let w_right = weak.clone();
        let w_open = weak.clone();
        let w_copy = weak.clone();
        let w_master = weak.clone();
        let w_hide = weak.clone();
        let w_show = weak.clone();
        let w_lib_size = weak.clone();
        let w_sort_field = weak.clone();
        let w_sort_dir = weak.clone();
        let search_ent = search_input.clone();

        render_document_library(
            &DocumentLibraryProps {
                state: &self.state,
                layout,
                scroll: &self.library_scroll,
                search_input,
                due_picker: self.library_due_picker.as_ref().map(|(picker, _)| picker),
                workspace_weak: weak,
                tokens: chrome_tokens,
                callbacks: DocumentLibraryCallbacks {
                    on_close: Rc::new(move |window, app| {
                        let _ = w_close.update(app, |view, cx| {
                            view.close_document_library(window, cx);
                        });
                    }),
                    on_add_folder: Rc::new(move |window, app| {
                        let _ = w_add.update(app, |view, cx| {
                            view.pick_and_add_library_folder(window, cx);
                        });
                    }),
                    on_refresh: Rc::new(move |_, app| {
                        let _ = w_refresh.update(app, |view, cx| {
                            view.trigger_library_folder_scan(cx);
                            cx.notify();
                        });
                    }),
                    on_remove_folder: Rc::new(move |root, folder, _, app| {
                        let _ = w_remove.update(app, |view, cx| {
                            view.remove_library_folder_path(&root, &folder, cx);
                        });
                    }),
                    on_toggle_show_hidden: Rc::new(move |folder, _, app| {
                        let _ = w_hidden.update(app, |view, cx| {
                            view.toggle_library_show_hidden(&folder, cx);
                        });
                    }),
                    on_toggle_collapsed: Rc::new(move |folder, _, app| {
                        let _ = w_lib_collapse.update(app, |view, cx| {
                            view.toggle_library_section_collapsed(&folder, cx);
                        });
                    }),
                    on_clear_search: Rc::new(move |window, app| {
                        let _ = w_clear.update(app, |view, cx| {
                            search_ent.update(cx, |inp, inp_cx| {
                                inp.set_value(String::new(), window, inp_cx);
                            });
                            view.schedule_library_search(String::new(), cx);
                        });
                    }),
                    on_set_search_scope: Rc::new(move |scope, window, app| {
                        let _ = w_scope.update(app, |view, cx| {
                            if view.state.chrome.document_library.search_scope != scope {
                                use crate::document_library::DocumentLibrarySearchScope as Scope;
                                let lib = &mut view.state.chrome.document_library;
                                let structured = |s| matches!(s, Scope::Status | Scope::DueBy);
                                let reset = structured(scope) || structured(lib.search_scope);
                                lib.search_scope = scope;
                                view.library_due_picker = (scope == Scope::DueBy).then(|| {
                                    super::dialogs::edition_action_dialog::new_date_picker(
                                        window,
                                        cx,
                                        |view, value, cx| {
                                            if view.state.chrome.document_library.search_scope
                                                == Scope::DueBy
                                            {
                                                view.schedule_library_search(value, cx);
                                            }
                                        },
                                    )
                                });
                                if reset {
                                    lib.use_regex = false;
                                    if let Some(input) = &view.document_library_search_input {
                                        input.update(cx, |input, cx| {
                                            input.set_value(String::new(), window, cx)
                                        });
                                    }
                                    view.schedule_library_search(String::new(), cx);
                                }
                                view.update_library_search_filter(cx);
                                cx.notify();
                            }
                        });
                    }),
                    on_toggle_regex: Rc::new(move |_, app| {
                        let _ = w_regex.update(app, |view, cx| {
                            view.state.chrome.document_library.use_regex =
                                !view.state.chrome.document_library.use_regex;
                            view.update_library_search_filter(cx);
                            cx.notify();
                        });
                    }),
                    on_card_click: Rc::new(move |path, modifiers, click_count, window, app| {
                        let _ = w_click.update(app, |view, cx| {
                            view.handle_library_card_click(
                                path,
                                modifiers,
                                click_count,
                                window,
                                cx,
                            );
                        });
                    }),
                    on_card_right_click: Rc::new(move |path, _, app| {
                        let _ = w_right.update(app, |view, cx| {
                            view.state
                                .chrome
                                .document_library
                                .prepare_context_menu_selection(&path);
                            cx.notify();
                        });
                    }),
                    on_context_open: Rc::new(move |paths, window, app| {
                        let _ = w_open.update(app, |view, cx| {
                            view.document_library_open_paths(paths, window, cx);
                        });
                    }),
                    on_context_open_as_copy: Rc::new(move |paths, window, app| {
                        let _ = w_copy.update(app, |view, cx| {
                            view.document_library_open_as_copy_paths(paths, window, cx);
                        });
                    }),
                    on_context_create_master: Rc::new(move |paths, window, app| {
                        let _ = w_master.update(app, |view, cx| {
                            view.document_library_create_master_paths(paths, window, cx);
                        });
                    }),
                    on_context_hide: Rc::new(move |paths, _, app| {
                        let _ = w_hide.update(app, |view, cx| {
                            view.document_library_hide_paths(paths, cx);
                        });
                    }),
                    on_context_show: Rc::new(move |paths, _, app| {
                        let _ = w_show.update(app, |view, cx| {
                            view.document_library_show_paths(paths, cx);
                        });
                    }),
                    on_set_preview_size: Rc::new(move |size, _, app| {
                        let _ = w_lib_size.update(app, |view, cx| {
                            view.set_document_library_preview_size(size, cx);
                        });
                    }),
                    on_set_sort_field: Rc::new(move |field, _, app| {
                        let _ = w_sort_field.update(app, |view, cx| {
                            view.set_document_library_sort_field(field, cx);
                        });
                    }),
                    on_toggle_sort_direction: Rc::new(move |_, app| {
                        let _ = w_sort_dir.update(app, |view, cx| {
                            view.toggle_document_library_sort_direction(cx);
                        });
                    }),
                },
            },
            cx,
        )
    }

    pub(super) fn run_library_transfer(
        &mut self,
        action: transfers::Action,
        cx: &mut Context<Self>,
    ) {
        if self.state.chrome.document_library.transferring {
            return;
        }
        self.state.chrome.document_library.transferring = true;
        self.state.chrome.clear_status_banner();
        let sandbox = self.state.session.sandbox().clone();
        let open = self.state.session.lifecycle().source_path.clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { transfers::perform(action, &sandbox, open.as_deref()) })
                .await;
            cx.update(|app| {
                let _ = weak.update(app, |view, cx| {
                    view.state.chrome.document_library.transferring = false;
                    if !outcome.history.is_empty() {
                        if view.library_undo.len() >= 32 {
                            view.library_undo.remove(0);
                        }
                        view.library_undo.push(outcome.history);
                    }
                    if !outcome.changes.is_empty() {
                        let settings = &mut view.state.settings;
                        transfers::update_paths(&mut settings.recent_files, &outcome.changes);
                        transfers::update_paths(
                            &mut settings.pinned_recent_files,
                            &outcome.changes,
                        );
                        transfers::update_paths(
                            &mut settings.document_library.hidden_documents,
                            &outcome.changes,
                        );
                        let _ = view.state.sync_and_persist_settings();
                    }
                    let lib = &mut view.state.chrome.document_library;
                    lib.selected_paths.clear();
                    lib.anchor_path = None;
                    if let Some(error) = outcome.first_error {
                        let kind = if outcome.changes.is_empty() {
                            crate::state::StatusBannerKind::Error
                        } else {
                            crate::state::StatusBannerKind::Warning
                        };
                        view.state
                            .chrome
                            .set_status_banner(kind, format!("⚠ {} · {error}", outcome.failures));
                    } else {
                        view.state.chrome.clear_status_banner();
                    }
                    view.trigger_library_folder_scan(cx);
                    cx.notify();
                });
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn try_handle_document_library_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.state.chrome.document_library.visible
            || self.state.chrome.active_dialog != ActiveDialog::None
        {
            return false;
        }
        let search_focused = self
            .document_library_search_input
            .as_ref()
            .is_some_and(|inp| inp.read(cx).focus_handle(cx).is_focused(window));
        if search_focused {
            return false;
        }
        let mods = event.keystroke.modifiers;
        if event.keystroke.key.eq_ignore_ascii_case("z")
            && (mods.secondary(cx) || mods.control)
            && !mods.alt
            && !mods.shift
        {
            if !self.state.chrome.document_library.transferring
                && let Some(batch) = self.library_undo.pop()
            {
                self.run_library_transfer(transfers::Action::Undo(batch), cx);
            }
            cx.stop_propagation();
            window.prevent_default();
            return true;
        }
        let is_select_all = event.keystroke.key.eq_ignore_ascii_case("a")
            && (mods.secondary(cx) || mods.control)
            && !mods.alt
            && !mods.shift;
        if is_select_all {
            let model = self.build_projected_library_model();
            self.state
                .chrome
                .document_library
                .select_all_visible(&model.visible_paths_order);
            cx.stop_propagation();
            window.prevent_default();
            cx.notify();
            return true;
        }
        if event.keystroke.key.eq_ignore_ascii_case("enter")
            && !self.state.chrome.document_library.selected_paths.is_empty()
        {
            let selected = self.state.chrome.document_library.selected_paths.clone();
            self.document_library_open_paths(selected, window, cx);
            cx.stop_propagation();
            window.prevent_default();
            return true;
        }
        false
    }

    pub(super) fn make_border_style_setter(
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> Rc<dyn Fn(&'static str, &mut Window, &mut App)> {
        let w = weak.clone();
        Rc::new(move |style, _, app| {
            let _ = w.update(app, |view, cx| {
                view.state.chrome.active_border_style =
                    crate::ui::slot_widgets::normalize_border_style(style);
                cx.notify();
            });
        })
    }

    pub(super) fn ensure_and_sync_font_size_input(
        &mut self,
        is_mini: bool,
        current_pt: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let slot = if is_mini {
            &mut self.mini_font_size_input
        } else {
            &mut self.font_size_input
        };
        let input = if let Some(existing) = slot.clone() {
            existing
        } else {
            let created = cx.new(|cx| InputState::new(window, cx));
            let sub = cx.subscribe_in(
                &created,
                window,
                |view, entity, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => {
                        if view.syncing_font_size_input {
                            return;
                        }
                        let raw = entity.read(cx).value().to_string();
                        view.commit_font_size_input(entity, &raw, true, window, cx);
                    }
                    InputEvent::Blur => {
                        if view.syncing_font_size_input {
                            return;
                        }
                        let raw = entity.read(cx).value().to_string();
                        view.commit_font_size_input(entity, &raw, false, window, cx);
                    }
                    _ => {}
                },
            );
            self._chrome_subscriptions.push(sub);
            *slot = Some(created.clone());
            created
        };

        if !input.read(cx).focus_handle(cx).is_focused(window) {
            let formatted = crate::ui::slot_widgets::format_font_size_value(current_pt);
            if input.read(cx).value().as_ref() != formatted.as_str() {
                self.syncing_font_size_input = true;
                input.update(cx, |state, cx| state.set_value(formatted, window, cx));
                self.syncing_font_size_input = false;
            }
            self.last_font_size_input_pt = Some(current_pt);
        }
        input
    }

    fn commit_font_size_input(
        &mut self,
        entity: &Entity<InputState>,
        raw: &str,
        return_focus_to_canvas: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current_pt = self
            .caret_cache
            .formatting()
            .map_or(11.0, |f| f.font_size_pt);
        match rocx_app_core::measurement::parse_font_size_pt(raw) {
            Ok(pt) => {
                let formatted = crate::ui::slot_widgets::format_font_size_value(pt as f32);
                self.syncing_font_size_input = true;
                entity.update(cx, |state, cx| state.set_value(formatted, window, cx));
                self.syncing_font_size_input = false;
                self.last_font_size_input_pt = Some(pt as f32);
                self.activate_chrome_slot("font.size", Some(json!(pt)), window, cx);
                if return_focus_to_canvas {
                    let canvas_focus = self.canvas_view.read(cx).focus_handle(cx);
                    window.focus(&canvas_focus, cx);
                }
            }
            Err(_) => {
                let reverted = crate::ui::slot_widgets::format_font_size_value(current_pt);
                self.syncing_font_size_input = true;
                entity.update(cx, |state, cx| state.set_value(reverted, window, cx));
                self.syncing_font_size_input = false;
                self.state.chrome.set_status_banner(
                    crate::state::StatusBannerKind::Error,
                    catalog(self.state.session.locale())
                        .translate("dialogs.validation.invalidNumber"),
                );
                if return_focus_to_canvas {
                    let canvas_focus = self.canvas_view.read(cx).focus_handle(cx);
                    window.focus(&canvas_focus, cx);
                }
                cx.notify();
            }
        }
    }
}
