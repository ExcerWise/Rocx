use super::*;

impl Render for AppWorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.dialog_host.workspace_window_handle = Some(window.window_handle());
        self.dialog_host.workspace_window_bounds = Some(window.bounds());
        self.ensure_close_guard(window, cx);
        self.maybe_schedule_smoke_exit(cx);
        self.maybe_start_background_tasks(window, cx);
        self.sync_window_fullscreen_edge(window);
        if self.external_drag_active && !cx.has_active_drag() {
            self.external_drag_active = false;
        }
        let theme_pref = self.state.session.ui_theme_preference();
        if self.last_applied_theme != Some(theme_pref) {
            self.last_applied_theme = Some(theme_pref);
            self.last_applied_ui_scale = None;
            crate::ui::theme::apply_ui_theme_preference(theme_pref, cx);
        }
        self.sync_ui_scale(window, cx);
        if !self.initial_focus_set {
            self.initial_focus_set = true;
            if self.state.chrome.start_screen.visible || self.state.chrome.document_library.visible
            {
                window.focus(&self.focus_handle, cx);
            } else {
                let canvas_focus = self.canvas_view.read(cx).focus_handle(cx);
                window.focus(&canvas_focus, cx);
            }
        }

        let workspace_props = self.sync_document_pipeline(window, cx);
        self.maybe_evaluate_master_conversion_offer(window, cx);
        self.sync_mini_toolbar_after_pipeline(window, cx);
        self.sync_task5_caches(window, cx);
        if self.state.chrome.is_panel_open(ActivePanel::Redaction)
            && !self.dialog_host.inputs.contains_key("redact.search")
        {
            crate::ui::redaction_pane::ensure_redaction_pane_inputs(self, window, cx);
        }
        let caret_formatting: CaretResolvedFormatting =
            self.caret_cache.formatting().cloned().unwrap_or_default();
        let banners = collect_document_banners(&self.state, &self.missing_fonts);
        self.sync_a11y_live_announcements(&banners);
        let chrome_tokens = ChromeUiTokens::for_theme(
            cx.theme().is_dark(),
            theme_pref == UiThemePreference::HighContrastDark,
        );
        let dispatch_slot = self.make_slot_dispatcher(cx);
        let weak = cx.entity().downgrade();
        // Keep one history snapshot per opening, not one disk read per frame.
        if !self.state.chrome.backstage_open {
            self.backstage_workspace_menu = None;
        } else if self.backstage_workspace_menu.is_none() {
            self.backstage_workspace_menu = self.workspace_submenu(weak.clone());
        }
        let is_full_screen = self.state.chrome.full_screen && !self.state.chrome.backstage_open;
        let is_print_preview = self.state.session.view_mode() == DocumentViewMode::PrintPreview
            && !self.state.chrome.backstage_open;
        let is_read_mode = self.state.session.view_mode() == DocumentViewMode::ReadMode
            && !self.state.chrome.backstage_open;
        let current_page = workspace_props
            .as_ref()
            .map_or(1, |p| p.active_page_index + 1);
        let total_pages = workspace_props
            .as_ref()
            .map_or(1, |p| p.geometry.pages.len().max(1));

        let title = self.state.window_title();
        if window.window_title() != title {
            window.set_window_title(&title);
        }
        let mut root = v_flex()
            .id("rocx-root")
            .relative()
            .role(Role::Application)
            .aria_label(title)
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .capture_key_down(cx.listener(Self::handle_root_capture_key_down))
            .on_key_down(cx.listener(Self::handle_root_key_down))
            .on_key_up(cx.listener(Self::handle_root_key_up))
            .on_modifiers_changed(cx.listener(Self::handle_root_modifiers_changed))
            .capture_any_mouse_down(cx.listener(|view, _, _, cx| {
                let prev_held = view.alt_tracker.is_clean_alt_held();
                view.alt_tracker.on_pointer_down();
                let mut changed = prev_held != view.alt_tracker.is_clean_alt_held();
                if view.keytips.reset() {
                    changed = true;
                }
                if changed {
                    cx.notify();
                }
            }))
            .when(self.state.chrome.ribbon_flyout_tab.is_some(), |root| {
                root.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|view, _, _, cx| {
                        if view.state.chrome.ribbon_flyout_tab.take().is_some() {
                            cx.notify();
                        }
                    }),
                )
            })
            .when(self.ruler_drag.is_some(), |root| {
                let cursor = if self.ruler_drag.is_some_and(|d| d.handle.is_vertical()) {
                    CursorStyle::ResizeUpDown
                } else {
                    CursorStyle::ResizeLeftRight
                };
                root.cursor(cursor)
                    .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _window, cx| {
                        view.update_ruler_drag(event.position, event.modifiers.alt, cx);
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|view, event: &MouseUpEvent, _window, cx| {
                            view.finish_ruler_drag(event.position, event.modifiers.alt, cx);
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|view, event: &MouseUpEvent, _window, cx| {
                            view.finish_ruler_drag(event.position, event.modifiers.alt, cx);
                        }),
                    )
            })
            .when(self.split_drag_active, |root| {
                let cursor = if self.state.chrome.split_view_mode.is_side_by_side() {
                    CursorStyle::ResizeLeftRight
                } else {
                    CursorStyle::ResizeUpDown
                };
                root.cursor(cursor)
                    .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _window, cx| {
                        view.update_split_drag(event.position, cx);
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|view, _event: &MouseUpEvent, _window, cx| {
                            view.finish_split_drag(cx);
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|view, _event: &MouseUpEvent, _window, cx| {
                            view.finish_split_drag(cx);
                        }),
                    )
            })
            .when(self.dock_resize_drag.is_some(), |root| {
                root.cursor(CursorStyle::ResizeColumn)
                    .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, window, cx| {
                        view.update_dock_resize_drag(event.position.x, window, cx);
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|view, _event: &MouseUpEvent, _window, cx| {
                            view.finish_dock_resize_drag(cx);
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|view, _event: &MouseUpEvent, _window, cx| {
                            view.finish_dock_resize_drag(cx);
                        }),
                    )
            })
            .when_some(self.detached_pane_drag, |root, drag| {
                let cursor = match drag.kind {
                    DetachedDragKind::Move => CursorStyle::ClosedHand,
                    DetachedDragKind::Resize => {
                        if LayoutDirection::global(cx).is_rtl() {
                            CursorStyle::ResizeUpLeftDownRight
                        } else {
                            CursorStyle::ResizeUpRightDownLeft
                        }
                    }
                };
                root.cursor(cursor)
                    .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, window, cx| {
                        view.update_detached_pane_drag(event.position, window, cx);
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|view, _event: &MouseUpEvent, _window, cx| {
                            view.finish_detached_pane_drag(cx);
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|view, _event: &MouseUpEvent, _window, cx| {
                            view.finish_detached_pane_drag(cx);
                        }),
                    )
            })
            .when(self.toolbar_drag.is_some(), |root| {
                root.cursor(CursorStyle::ClosedHand)
                    .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _window, cx| {
                        view.update_toolbar_drag(event.position, cx);
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|view, _event: &MouseUpEvent, _window, cx| {
                            view.finish_toolbar_drag(cx);
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|view, _event: &MouseUpEvent, _window, cx| {
                            view.finish_toolbar_drag(cx);
                        }),
                    )
            })
            .when(self.classic_toolbar_drag.is_some(), |root| {
                let active = self.classic_toolbar_drag.as_ref().is_some_and(|d| d.active);
                root.when(active, |r| r.cursor(CursorStyle::ClosedHand))
                    .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _window, cx| {
                        view.update_classic_toolbar_drag(event.position, cx);
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|view, _event: &MouseUpEvent, _window, cx| {
                            view.finish_classic_toolbar_drag(cx);
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|view, _event: &MouseUpEvent, _window, cx| {
                            view.finish_classic_toolbar_drag(cx);
                        }),
                    )
            });

        self.help_hit_registry.clear();
        let help_reg = self.help_registry_if_active();
        let cat = catalog(self.state.session.locale());
        if self.state.chrome.document_library.visible {
            let search_input = self.ensure_document_library_search_input(window, cx);
            self.library_preview_cache.drain_gpu_drops(window);
            let model = self.build_projected_library_model();
            let layout = LibraryLayout::resolve(
                &mut self.library_layout,
                model,
                self.state.settings.document_library.preview_size,
                f32::from(window.viewport_size().width),
            );
            let library_view = wrap_help_flex_region(
                self.build_document_library_element(
                    chrome_tokens,
                    &layout,
                    &weak,
                    &search_input,
                    cx,
                ),
                help_reg.as_ref(),
                HelpTarget::Workspace(WorkspaceHelpRegion::DocumentLibrary),
                HELP_PRIORITY_REGION,
                cat.translate("file.documentLibrary"),
            );
            root = root
                .child(library_view)
                .children(self.maybe_help_pick_overlay(window, cx));
            self.drain_dialog_gpu_drops(window);
            return append_live_regions(root, &self.a11y_announcer);
        } else {
            self.library_preview_cache.drain_gpu_drops(window);
        }
        if self.state.chrome.start_screen.visible {
            let sandbox_banners: Vec<DocumentBanner> = banners
                .into_iter()
                .filter(|b| b.kind == BannerKind::SandboxLoadFailed)
                .collect();
            if !sandbox_banners.is_empty() {
                root = root.child(wrap_help_target(
                    render_document_banners(sandbox_banners, self.state.session.locale(), cx)
                        .into_any_element(),
                    help_reg.as_ref(),
                    HelpTarget::Workspace(WorkspaceHelpRegion::Banners),
                    HELP_PRIORITY_CONTAINER,
                    cat.translate("banners.importWarningSingle"),
                ));
            }
            let search_input = self.ensure_start_screen_search_input(window, cx);
            let language_search = self
                .language_search_input
                .get_or_insert_with(|| {
                    let input = cx.new(|cx| InputState::new(window, cx));
                    self._chrome_subscriptions.push(cx.subscribe_in(
                        &input,
                        window,
                        |_, _, event: &InputEvent, _, cx| {
                            if matches!(event, InputEvent::Change) {
                                cx.notify();
                            }
                        },
                    ));
                    input
                })
                .clone();
            let start_hub = wrap_help_flex_region(
                self.build_start_screen_element(
                    chrome_tokens,
                    dispatch_slot,
                    &weak,
                    &search_input,
                    &language_search,
                    cx,
                ),
                help_reg.as_ref(),
                HelpTarget::Workspace(WorkspaceHelpRegion::StartScreen),
                HELP_PRIORITY_REGION,
                cat.translate("file.startScreen"),
            );
            root = root
                .child(start_hub)
                .children(self.maybe_help_pick_overlay(window, cx));
            self.drain_dialog_gpu_drops(window);
            return append_live_regions(root, &self.a11y_announcer);
        }

        if !is_full_screen {
            let top_args = TopChromeRenderArgs {
                is_print_preview,
                is_read_mode,
                current_page,
                total_pages,
                caret_formatting: &caret_formatting,
                chrome_tokens,
                dispatch_slot: &dispatch_slot,
                weak: &weak,
            };
            root = self.append_top_chrome(root, &top_args, window, cx);
        }

        if self.state.chrome.backstage_open {
            let sandbox_banners: Vec<DocumentBanner> = banners
                .into_iter()
                .filter(|b| b.kind == BannerKind::SandboxLoadFailed)
                .collect();
            if !sandbox_banners.is_empty() {
                root = root.child(wrap_help_target(
                    render_document_banners(sandbox_banners, self.state.session.locale(), cx)
                        .into_any_element(),
                    help_reg.as_ref(),
                    HelpTarget::Workspace(WorkspaceHelpRegion::Banners),
                    HELP_PRIORITY_CONTAINER,
                    cat.translate("banners.importWarningSingle"),
                ));
            }
            root = root.child(wrap_help_flex_region(
                self.build_backstage_element(chrome_tokens, Rc::clone(&dispatch_slot), &weak, cx),
                help_reg.as_ref(),
                HelpTarget::Workspace(WorkspaceHelpRegion::FileBackstage),
                HELP_PRIORITY_REGION,
                cat.translate("ribbon.file"),
            ));
        } else {
            if !banners.is_empty() {
                root = root.child(wrap_help_target(
                    render_document_banners(banners, self.state.session.locale(), cx)
                        .into_any_element(),
                    help_reg.as_ref(),
                    HelpTarget::Workspace(WorkspaceHelpRegion::Banners),
                    HELP_PRIORITY_CONTAINER,
                    cat.translate("banners.importWarningSingle"),
                ));
            }
            let side_panes = self.prepare_and_build_side_panes(
                &caret_formatting,
                chrome_tokens,
                Rc::clone(&dispatch_slot),
                &weak,
                window,
                cx,
            );
            let overlay_args = CanvasAreaOverlayArgs {
                caret_formatting: &caret_formatting,
                chrome_tokens,
                dispatch_slot: Rc::clone(&dispatch_slot),
                weak: weak.clone(),
            };
            let canvas_area = self.render_workspace_canvas_area(
                workspace_props.as_ref(),
                &overlay_args,
                window,
                cx,
            );
            root = root.child(self.compose_workspace_split(side_panes, canvas_area, cx));
        }

        if !is_full_screen {
            let mut status_model = StatusBarModel::from_state(
                &self.state,
                &self.word_count,
                &caret_formatting,
                current_page,
                total_pages,
            );
            if self.word_count_key.is_none() {
                status_model.word_count_label = format!("{}…", cat.translate("desktop.wordCount"));
            } else if self.state.session.is_master_expanded() {
                status_model
                    .word_count_label
                    .push_str(&format!(" · + {}", cat.translate("navigator.subdocuments")));
            }
            let w_open_pages = weak.clone();
            let w_edition_sb = weak;
            root = root.child(render_status_bar(
                &StatusBarRenderProps {
                    state: &self.state,
                    enlarged: status_bar::enlarge_for_display(window, cx),
                    model: &status_model,
                    zoom_slider: &self.zoom_slider,
                    focus_handle: Some(&self.status_bar_focus_handle),
                    tokens: chrome_tokens,
                    on_slot: dispatch_slot,
                    on_click_page: Rc::new(move |_, app| {
                        let _ = w_open_pages.update(app, |view, cx| {
                            view.open_workspace_panel_preserving_slot(ActivePanel::Navigation);
                            view.nav_tab = NavigationTabKind::Pages;
                            cx.notify();
                        });
                    }),
                    on_edition_action: Rc::new(move |action_id, window, app| {
                        let _ = w_edition_sb.update(app, |view, cx| {
                            view.open_edition_action(&action_id, window, cx);
                        });
                    }),
                    help_registry: help_reg.as_ref(),
                },
                cx,
            ));
        } else {
            root = root.child(render_full_screen_exit_pill(
                self.state.session.locale(),
                dispatch_slot,
                cx,
            ));
        }

        if let Some(ref drag) = self.toolbar_drag {
            root = root.child(render_toolbar_drag_badge(
                drag,
                self.state.session.locale(),
                cx,
            ));
        }

        if let Some(ref drag) = self.classic_toolbar_drag
            && drag.active
        {
            root = root.child(render_classic_toolbar_drag_badge(
                drag,
                self.state.session.locale(),
                cx,
            ));
        }

        root = root.children(self.maybe_help_pick_overlay(window, cx));
        self.drain_dialog_gpu_drops(window);
        append_live_regions(root, &self.a11y_announcer)
    }
}
