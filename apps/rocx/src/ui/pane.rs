use super::*;

impl AppWorkspaceView {
    pub(super) fn prune_stale_inline_comment_ids(&mut self) {
        let threads = self.review_ui_cache.comment_threads();
        if let Some(ref reply_cid) = self.active_reply_comment_id
            && !threads.iter().any(|t| t.root.id == *reply_cid)
        {
            self.active_reply_comment_id = None;
        }
        if let Some(ref edit_cid) = self.editing_comment_id
            && !threads
                .iter()
                .any(|t| t.root.id == *edit_cid || t.replies.iter().any(|r| r.id == *edit_cid))
        {
            self.editing_comment_id = None;
        }
    }

    pub(super) fn execute_pane_command(
        &mut self,
        cmd_str: &'static str,
        params: serde_json::Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(cmd_id) = CommandId::new(cmd_str) else {
            return;
        };
        if let Ok(outcome) = self
            .state
            .session
            .execute_command(CommandRequest::new(cmd_id, params))
        {
            self.state.sync_chrome_from_session();
            if outcome.changed {
                self.invalidate_document_caches();
            }
            if matches!(cmd_str, "style.selectAllInstances" | "section.applyPreset") {
                self.scroll_to_caret_after_navigation();
                self.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
            }
            cx.notify();
        }
    }

    pub(super) fn build_workspace_side_panes(
        &self,
        inputs: &SidePaneRenderInputs<'_>,
        weak: &gpui_kit::WeakEntity<Self>,
        window: &Window,
        cx: &App,
    ) -> WorkspaceSidePanes {
        let on_close = Self::make_pane_close_cb(weak);
        let comments_props = self.build_comments_pane_props(inputs, Rc::clone(&on_close), weak);
        let reviewing_props = self.build_reviewing_pane_props(inputs, Rc::clone(&on_close), weak);
        let version_props = self.build_version_pane_props(inputs, Rc::clone(&on_close), weak);
        let image_props = self.build_image_pane_props(inputs, Rc::clone(&on_close), weak);
        let table_props = self.build_table_pane_props(inputs, Rc::clone(&on_close), weak);
        let w_nav_tab = weak.clone();
        let w_jump_h = weak.clone();
        let w_jump_p = weak.clone();
        let w_jump_obj = weak.clone();
        let w_toggle_obj = weak.clone();
        let w_jump_f = weak.clone();
        let w_f_prev = weak.clone();
        let w_f_next = weak.clone();
        let w_case = weak.clone();
        let w_word = weak.clone();
        let w_mode = weak.clone();
        let w_find_hist = weak.clone();
        let w_regex_help = weak.clone();
        let w_comments = weak.clone();
        let w_imp = weak.clone();
        let w_clr = weak.clone();
        let w_pane_cmd = weak.clone();
        let w_st_filter = weak.clone();
        let w_st_hier = weak.clone();

        let edition_panel_desc = self
            .state
            .edition_hooks
            .side_panel_descriptor(&self.state.session, &self.state.profile);
        let w_ed_panel = weak.clone();
        let zotero_pane_props = crate::ui::zotero_pane::ZoteroPaneProps {
            zotero: &self.dialog_host.zotero,
            weak: weak.clone(),
        };
        let redaction_pane_props = {
            let can_mark_selection = rocx_contracts::CommandId::new("redact.addSelection")
                .ok()
                .is_some_and(|cmd| self.state.session.can_execute(&cmd).enabled);
            let (can_apply, excluded_rects, excluded_nodes) = self
                .state
                .session
                .redaction_eligibility()
                .unwrap_or((false, 0, 0));
            let cat = catalog(self.state.session.locale());
            crate::ui::redaction_pane::RedactionPaneProps {
                dialog_host: &self.dialog_host,
                style_redacted: self.state.session.style_redacted_paragraphs(),
                mark_summaries: crate::ui::redaction_pane::build_mark_summaries(
                    self.state.session.package(),
                    self.state.session.redaction_marks(),
                    cat,
                ),
                can_mark_selection,
                redaction_area_draw_mode: self.state.chrome.redaction_area_draw_mode,
                show_preview: self.state.chrome.show_redaction_preview,
                can_apply,
                excluded_rects: excluded_rects as u64,
                excluded_nodes: excluded_nodes as u64,
                weak: weak.clone(),
            }
        };
        let edition_side_pane_props = crate::ui::edition_side_pane::EditionSidePaneProps {
            descriptor: edition_panel_desc.as_ref(),
            on_command: Rc::new(move |panel_id, cmd_id, values, window, app| {
                let _ = w_ed_panel.update(app, |view, cx| {
                    view.run_edition_side_panel_command(&panel_id, &cmd_id, values, window, cx);
                });
            }),
        };

        let help_reg = self.help_registry_if_active();
        let side_props = SidePaneProps {
            state: &self.state,
            nav_tab: self.nav_tab,
            nav_outline: &self.nav_outline,
            object_nav: &self.object_navigator,
            collapsed_object_kinds: &self.collapsed_object_kinds,
            thumbnails: PageThumbnailViewport {
                total_pages: inputs.thumb_total_pages,
                visible_range: inputs.thumb_range.clone(),
                columns: inputs.thumb_columns,
                tile_width_px: THUMBNAIL_TILE_WIDTH_PX,
                item_height_px: THUMBNAIL_ITEM_HEIGHT_PX,
                column_gap_px: THUMBNAIL_COL_GAP_PX,
                row_gap_px: THUMBNAIL_ROW_GAP_PX,
                items: inputs.thumbs,
                scroll_handle: &self.thumb_scroll_handle,
            },
            find_input: inputs.find_input,
            find_matches: &self.find_matches,
            active_find_index: self.active_find_index,
            find_match_case: self.find_match_case,
            find_whole_word: self.find_whole_word,
            find_match_mode: self.find_match_mode,
            find_search_comments: self.find_search_comments,
            find_error: self.find_error.as_deref(),
            styles: &self.style_catalog,
            styles_filter: self.styles_pane_filter,
            styles_hierarchical: self.styles_pane_hierarchical,
            caret_formatting: inputs.caret_formatting,
            inspector: &self.inspector_summary,
            tokens: inputs.tokens,
            comments_pane: &comments_props,
            reviewing_pane: &reviewing_props,
            version_pane: &version_props,
            image_pane: &image_props,
            table_pane: &table_props,
            edition_side_pane: &edition_side_pane_props,
            zotero_pane: &zotero_pane_props,
            redaction_pane: &redaction_pane_props,
            on_slot: Rc::clone(&inputs.on_slot),
            on_pane_command: Rc::new(move |cmd_str, params, window, app| {
                let _ = w_pane_cmd.update(app, |view, cx| {
                    view.execute_pane_command(cmd_str, params, window, cx);
                });
            }),
            on_select_styles_filter: Rc::new(move |filter, _, app| {
                let _ = w_st_filter.update(app, |view, cx| {
                    view.styles_pane_filter = filter;
                    cx.notify();
                });
            }),
            on_toggle_styles_hierarchical: Rc::new(move |_, app| {
                let _ = w_st_hier.update(app, |view, cx| {
                    view.styles_pane_hierarchical = !view.styles_pane_hierarchical;
                    cx.notify();
                });
            }),
            on_close,
            on_select_nav_tab: Rc::new(move |tab, _, app| {
                let _ = w_nav_tab.update(app, |view, cx| {
                    view.nav_tab = tab;
                    cx.notify();
                });
            }),
            on_jump_heading: Rc::new(move |pid, window, app| {
                let _ = w_jump_h.update(app, |view, cx| {
                    view.jump_to_heading_id(pid, window, cx);
                });
            }),
            on_jump_page: Rc::new(move |pidx, window, app| {
                let _ = w_jump_p.update(app, |view, cx| {
                    view.jump_to_page_index(pidx, window, cx);
                });
            }),
            on_jump_object: Rc::new(move |item, window, app| {
                let _ = w_jump_obj.update(app, |view, cx| {
                    view.jump_to_object_item(item.clone(), window, cx);
                });
            }),
            on_toggle_object_category: Rc::new(move |kind, _, app| {
                let _ = w_toggle_obj.update(app, |view, cx| {
                    if !view.collapsed_object_kinds.remove(&kind) {
                        view.collapsed_object_kinds.insert(kind);
                    }
                    cx.notify();
                });
            }),
            on_jump_find_match: Rc::new(move |fidx, _, app| {
                let _ = w_jump_f.update(app, |view, cx| {
                    view.jump_to_find_index(fidx, cx);
                });
            }),
            on_find_prev: Rc::new(move |_, app| {
                let _ = w_f_prev.update(app, |view, cx| view.step_find_match(-1, cx));
            }),
            on_find_next: Rc::new(move |_, app| {
                let _ = w_f_next.update(app, |view, cx| view.step_find_match(1, cx));
            }),
            on_toggle_match_case: Rc::new(move |_, app| {
                let _ = w_case.update(app, |view, cx| {
                    view.find_match_case = !view.find_match_case;
                    view.find_key = None;
                    cx.notify();
                });
            }),
            on_toggle_whole_word: Rc::new(move |_, app| {
                let _ = w_word.update(app, |view, cx| {
                    view.find_whole_word = !view.find_whole_word;
                    view.find_key = None;
                    cx.notify();
                });
            }),
            on_select_find_match_mode: Rc::new(move |mode, _, app| {
                let _ = w_mode.update(app, |view, cx| {
                    view.find_match_mode = mode;
                    view.find_key = None;
                    cx.notify();
                });
            }),
            on_select_find_history: Rc::new(move |query, window, app| {
                let _ = w_find_hist.update(app, |view, cx| {
                    view.select_nav_find_history_query(query, window, cx);
                });
            }),
            on_open_regex_help: Rc::new(move |window, app| {
                let _ = w_regex_help.update(app, |view, cx| {
                    view.open_regex_help_window(
                        regex_help::RegexHelpContext::QuickFind,
                        window,
                        cx,
                    );
                });
            }),
            on_toggle_find_search_comments: Rc::new(move |_, app| {
                let _ = w_comments.update(app, |view, cx| {
                    view.find_search_comments = !view.find_search_comments;
                    view.find_key = None;
                    cx.notify();
                });
            }),
            on_import_styles: Rc::new(move |window, app| {
                let _ = w_imp.update(app, |view, cx| {
                    view.trigger_import_styles_dialog(window, cx);
                });
            }),
            on_clear_direct_formatting: Rc::new(move |window, app| {
                let _ = w_clr.update(app, |view, cx| {
                    view.activate_chrome_slot("text.clearFormatting", None, window, cx);
                });
            }),
            on_live_preview: Some(Self::live_preview_dispatcher_for_weak(weak)),
            help_registry: help_reg.as_ref(),
        };

        let actions = Self::build_pane_slot_actions(weak);
        let viewport_size = self.current_workspace_split_size(Some(window));
        let is_rtl = LayoutDirection::global(cx).is_rtl();
        let layout = &self.state.chrome.pane_layout;
        let (left_w_px, right_w_px) = layout.effective_widths(viewport_size.0);

        let left_dock = render_docked_pane(
            &DockPaneFrameProps {
                panel: layout.left,
                dock: PaneDockSide::Left,
                width_px: left_w_px,
                is_rtl,
                focus_handle: Some(&self.left_pane_focus_handle),
                pane_props: &side_props,
                actions: &actions,
            },
            cx,
        );
        let right_dock = render_docked_pane(
            &DockPaneFrameProps {
                panel: layout.right,
                dock: PaneDockSide::Right,
                width_px: right_w_px,
                is_rtl,
                focus_handle: Some(&self.right_pane_focus_handle),
                pane_props: &side_props,
                actions: &actions,
            },
            cx,
        );
        let left_splitter = left_dock
            .as_ref()
            .map(|_| self.build_dock_splitter_elem(PaneDockSide::Left, inputs.tokens, weak, cx));
        let right_splitter = right_dock
            .as_ref()
            .map(|_| self.build_dock_splitter_elem(PaneDockSide::Right, inputs.tokens, weak, cx));
        let detached = layout.detached.and_then(|det| {
            render_detached_pane(
                &DetachedPaneProps {
                    detached: det,
                    viewport_size,
                    is_rtl,
                    pane_props: &side_props,
                    actions: &actions,
                },
                cx,
            )
        });

        WorkspaceSidePanes {
            left_dock,
            left_splitter,
            right_splitter,
            right_dock,
            detached,
        }
    }

    pub(super) fn build_dock_splitter_elem(
        &self,
        dock: PaneDockSide,
        tokens: ChromeUiTokens,
        weak: &gpui_kit::WeakEntity<Self>,
        cx: &App,
    ) -> AnyElement {
        let w_drag = weak.clone();
        let w_reset = weak.clone();
        let tooltip = catalog(self.state.session.locale()).translate("paneDock.splitterTooltip");
        render_dock_splitter(
            DockSplitterProps {
                dock,
                border_color: tokens.ribbon_border,
                hover_color: cx.theme().primary,
                tooltip,
                on_drag_start: Rc::new(move |dock, pointer_x, window, app| {
                    let _ = w_drag.update(app, |view, cx| {
                        view.start_dock_resize_drag(dock, pointer_x, window);
                        cx.notify();
                    });
                }),
                on_reset: Rc::new(move |dock, _, app| {
                    let _ = w_reset.update(app, |view, cx| {
                        view.reset_workspace_dock_width(dock, cx);
                    });
                }),
            },
            cx,
        )
    }

    pub(super) fn build_pane_slot_actions(
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> PaneSlotActionCallbacks {
        let w_dock = weak.clone();
        let w_detach = weak.clone();
        let w_redock = weak.clone();
        let w_close_dock = weak.clone();
        let w_close_det = weak.clone();
        let w_drag = weak.clone();
        let w_resize = weak.clone();
        PaneSlotActionCallbacks {
            on_dock_at: Rc::new(move |panel, target, _, app| {
                let _ = w_dock.update(app, |view, cx| {
                    view.move_workspace_panel_to_dock(panel, target, cx);
                });
            }),
            on_detach: Rc::new(move |dock, window, app| {
                let _ = w_detach.update(app, |view, cx| {
                    view.detach_workspace_dock(dock, window, cx);
                });
            }),
            on_redock: Rc::new(move |_, app| {
                let _ = w_redock.update(app, |view, cx| {
                    view.redock_workspace_detached(cx);
                });
            }),
            on_close_dock: Rc::new(move |dock, _, app| {
                let _ = w_close_dock.update(app, |view, cx| {
                    view.close_workspace_dock(dock, cx);
                });
            }),
            on_close_detached: Rc::new(move |_, app| {
                let _ = w_close_det.update(app, |view, cx| {
                    view.close_workspace_detached(cx);
                });
            }),
            on_start_detached_drag: Rc::new(move |pos, _, app| {
                let _ = w_drag.update(app, |view, cx| {
                    view.start_detached_pane_drag(DetachedDragKind::Move, pos, cx);
                });
            }),
            on_start_detached_resize: Rc::new(move |pos, _, app| {
                let _ = w_resize.update(app, |view, cx| {
                    view.start_detached_pane_drag(DetachedDragKind::Resize, pos, cx);
                });
            }),
        }
    }

    pub(super) fn make_pane_close_cb(
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> crate::ui::slot_widgets::CustomUiDispatcher {
        let w_close = weak.clone();
        Rc::new(move |_, app| {
            let _ = w_close.update(app, |view, cx| {
                let was_version = view.state.chrome.is_panel_open(ActivePanel::VersionHistory);
                view.state.set_active_panel(ActivePanel::None);
                view.reconcile_pane_ephemeral_ui_state(was_version);
                let _ = view.state.sync_and_persist_settings();
                cx.notify();
            });
        })
    }

    pub(super) fn build_comments_pane_props<'a>(
        &'a self,
        inputs: &'a SidePaneRenderInputs<'a>,
        on_close: crate::ui::slot_widgets::CustomUiDispatcher,
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> CommentsPaneProps<'a> {
        let w_create = weak.clone();
        let w_start_reply = weak.clone();
        let w_submit_reply = weak.clone();
        let w_start_edit = weak.clone();
        let w_submit_edit = weak.clone();
        let w_cancel = weak.clone();
        let w_resolve = weak.clone();
        let w_delete = weak.clone();
        let w_jump = weak.clone();

        CommentsPaneProps {
            state: &self.state,
            model: self.review_ui_cache.comments_model(),
            composer_input: inputs.comment_composer,
            reply_input: inputs.comment_reply,
            edit_input: inputs.comment_edit,
            active_reply_comment_id: self.active_reply_comment_id.as_deref(),
            editing_comment_id: self.editing_comment_id.as_deref(),
            tokens: inputs.tokens,
            on_slot: Rc::clone(&inputs.on_slot),
            on_close,
            on_create_comment: Rc::new(move |_, text, window, app| {
                let _ = w_create.update(app, |view, cx| {
                    view.submit_new_comment_from_pane(text, window, cx);
                });
            }),
            on_start_reply: Rc::new(move |cid, window, app| {
                let _ = w_start_reply.update(app, |view, cx| {
                    view.start_reply_from_pane(cid, window, cx);
                });
            }),
            on_submit_reply: Rc::new(move |pid, text, window, app| {
                if let Some(parent_id) = pid {
                    let _ = w_submit_reply.update(app, |view, cx| {
                        view.submit_reply_from_pane(parent_id, text, window, cx);
                    });
                }
            }),
            on_start_edit: Rc::new(move |cid, window, app| {
                let _ = w_start_edit.update(app, |view, cx| {
                    view.start_edit_from_pane(cid, window, cx);
                });
            }),
            on_submit_edit: Rc::new(move |cid, text, window, app| {
                if let Some(comment_id) = cid {
                    let _ = w_submit_edit.update(app, |view, cx| {
                        view.submit_edit_from_pane(comment_id, text, window, cx);
                    });
                }
            }),
            on_cancel_inline: Rc::new(move |_, app| {
                let _ = w_cancel.update(app, |view, cx| view.cancel_inline_comment_from_pane(cx));
            }),
            on_toggle_resolve: Rc::new(move |cid, window, app| {
                let _ = w_resolve.update(app, |view, cx| {
                    view.toggle_resolve_comment_from_pane(cid, window, cx);
                });
            }),
            on_delete_comment: Rc::new(move |cid, window, app| {
                let _ = w_delete.update(app, |view, cx| {
                    view.delete_comment_from_pane(cid, window, cx);
                });
            }),
            on_jump_comment: Rc::new(move |cid, window, app| {
                let _ = w_jump.update(app, |view, cx| {
                    view.jump_to_comment_from_pane(cid, window, cx);
                });
            }),
        }
    }

    pub(super) fn build_reviewing_pane_props<'a>(
        &'a self,
        inputs: &'a SidePaneRenderInputs<'a>,
        on_close: crate::ui::slot_widgets::CustomUiDispatcher,
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> ReviewingPaneProps<'a> {
        let w_jump = weak.clone();
        ReviewingPaneProps {
            state: &self.state,
            model: self.review_ui_cache.reviewing_model(),
            tokens: inputs.tokens,
            on_slot: Rc::clone(&inputs.on_slot),
            on_close,
            on_jump_change: Rc::new(move |gid, window, app| {
                let _ = w_jump.update(app, |view, cx| {
                    view.jump_to_change_from_pane(gid, window, cx);
                });
            }),
        }
    }

    pub(super) fn build_table_pane_props<'a>(
        &'a self,
        inputs: &'a SidePaneRenderInputs<'a>,
        on_close: crate::ui::slot_widgets::CustomUiDispatcher,
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> TablePaneProps<'a> {
        let w_cmd = weak.clone();
        let w_style = weak.clone();
        let w_dlg = weak.clone();
        let border_style = if self.dialog_host.table_pane_border_style.is_empty() {
            "single"
        } else {
            self.dialog_host.table_pane_border_style.as_str()
        };
        let border_color_hex = if self.dialog_host.table_pane_border_color_hex.is_empty() {
            "000000"
        } else {
            self.dialog_host.table_pane_border_color_hex.as_str()
        };
        let cell_fill_hex = if self.dialog_host.table_pane_cell_fill_hex.is_empty() {
            "clear"
        } else {
            self.dialog_host.table_pane_cell_fill_hex.as_str()
        };
        TablePaneProps {
            locale: self.state.session.locale(),
            measurement_system: self.state.measurement_system,
            model: self.table_pane_model.as_ref(),
            border_style,
            border_color_hex,
            cell_fill_hex,
            show_advanced_tables: self
                .state
                .chrome
                .feature_visibility
                .is_enabled(FeatureGroup::AdvancedTables),
            tokens: inputs.tokens,
            on_slot: Rc::clone(&inputs.on_slot),
            on_pane_command: Rc::new(move |cmd_str, params, window, app| {
                let _ = w_cmd.update(app, |view, cx| {
                    view.execute_pane_command(cmd_str, params, window, cx);
                });
            }),
            on_open_color_picker: Some(Self::color_picker_dispatcher_for_weak(weak)),
            on_set_border_style: Rc::new(move |style, _, app| {
                let _ = w_style.update(app, |view, cx| {
                    view.dialog_host.table_pane_border_style = style;
                    cx.notify();
                });
            }),
            on_open_dialog: Rc::new(move |dlg, window, app| {
                let _ = w_dlg.update(app, |view, cx| {
                    view.open_dialog_for_kind(dlg, window, cx);
                });
            }),
            on_close,
        }
    }

    pub(super) fn build_image_pane_props<'a>(
        &'a self,
        inputs: &'a SidePaneRenderInputs<'a>,
        on_close: crate::ui::slot_widgets::CustomUiDispatcher,
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> ImagePaneProps<'a> {
        let w_lock = weak.clone();
        let w_actual = weak.clone();
        let w_fit = weak.clone();
        let w_crop_toggle = weak.clone();
        let w_crop_apply = weak.clone();
        let w_crop_cancel = weak.clone();
        let w_crop_dlg = weak.clone();
        let w_crop_ratio = weak.clone();
        let w_crop_reset = weak.clone();
        let w_step_op = weak.clone();
        let w_step_rot = weak.clone();
        let w_color_mode = weak.clone();
        let w_reset_fx = weak.clone();
        let w_rot = weak.clone();
        let w_flip = weak.clone();
        let w_wrap = weak.clone();
        let w_deco = weak.clone();
        let w_replace = weak.clone();
        let w_adv = weak.clone();

        ImagePaneProps {
            locale: self.state.session.locale(),
            tokens: inputs.tokens,
            model: self.image_pane_model.as_ref(),
            width_input: inputs.image_width,
            height_input: inputs.image_height,
            opacity_input: inputs.image_opacity,
            rotation_input: inputs.image_rotation,
            alt_text_input: inputs.image_alt_text,
            opacity_slider: &self.image_opacity_slider,
            rotation_slider: &self.image_rotation_slider,
            brightness_slider: &self.image_brightness_slider,
            contrast_slider: &self.image_contrast_slider,
            saturation_slider: &self.image_saturation_slider,
            gamma_slider: &self.image_gamma_slider,
            lock_aspect: self.image_lock_aspect,
            crop_mode: self.state.chrome.image_crop_mode,
            on_close,
            on_toggle_lock_aspect: Rc::new(move |_, app| {
                let _ = w_lock.update(app, |view, cx| {
                    view.image_lock_aspect = !view.image_lock_aspect;
                    cx.notify();
                });
            }),
            on_actual_size: Rc::new(move |_, app| {
                let _ = w_actual.update(app, |view, cx| {
                    if let Some(cmd) = view
                        .image_pane_model
                        .as_ref()
                        .and_then(ImageSidebarModel::actual_size_command)
                    {
                        view.execute_image_sidebar_commands([cmd], cx);
                    }
                });
            }),
            on_fit_to_margin: Rc::new(move |_, app| {
                let _ = w_fit.update(app, |view, cx| {
                    if let Some(cmd) = view
                        .image_pane_model
                        .as_ref()
                        .map(ImageSidebarModel::fit_to_margin_command)
                    {
                        view.execute_image_sidebar_commands([cmd], cx);
                    }
                });
            }),
            on_toggle_crop_mode: Rc::new(move |window, app| {
                let _ = w_crop_toggle.update(app, |view, cx| {
                    view.activate_chrome_slot("image.crop", None, window, cx);
                });
            }),
            on_apply_crop: Rc::new(move |window, app| {
                let _ = w_crop_apply.update(app, |view, cx| {
                    view.activate_chrome_slot("image.cropApply", None, window, cx);
                });
            }),
            on_cancel_crop: Rc::new(move |window, app| {
                let _ = w_crop_cancel.update(app, |view, cx| {
                    view.activate_chrome_slot("image.cropCancel", None, window, cx);
                });
            }),
            on_open_crop_dialog: Rc::new(move |window, app| {
                let _ = w_crop_dlg.update(app, |view, cx| {
                    view.state.chrome.image_crop_mode = false;
                    view.open_dialog_for_kind(ActiveDialog::ImageCrop, window, cx);
                });
            }),
            on_crop_aspect: Rc::new(move |rw, rh, _, app| {
                let _ = w_crop_ratio.update(app, |view, cx| {
                    if let Some(cmds) = view
                        .image_pane_model
                        .as_ref()
                        .map(|m| m.crop_aspect_commands(rw, rh))
                    {
                        view.execute_image_sidebar_commands(cmds, cx);
                    }
                });
            }),
            on_reset_crop: Rc::new(move |_, app| {
                let _ = w_crop_reset.update(app, |view, cx| {
                    if let Some(cmds) = view
                        .image_pane_model
                        .as_ref()
                        .map(ImageSidebarModel::reset_crop_commands)
                    {
                        view.execute_image_sidebar_commands(cmds, cx);
                    }
                });
            }),
            on_step_opacity: Rc::new(move |delta, _, app| {
                let _ = w_step_op.update(app, |view, cx| {
                    if let Some(cmd) = view
                        .image_pane_model
                        .as_ref()
                        .map(|m| m.opacity_command(m.opacity_pct + delta, None))
                    {
                        view.execute_image_sidebar_commands([cmd], cx);
                    }
                });
            }),
            on_step_rotation: Rc::new(move |delta, snap_5, _, app| {
                let _ = w_step_rot.update(app, |view, cx| {
                    if let Some(cmd) = view
                        .image_pane_model
                        .as_ref()
                        .map(|m| m.step_rotation_command(delta, snap_5))
                    {
                        view.execute_image_sidebar_commands([cmd], cx);
                    }
                });
            }),
            on_select_color_mode: Rc::new(move |mode: ImageColorMode, _, app| {
                let _ = w_color_mode.update(app, |view, cx| {
                    if let Some(cmd) = view
                        .image_pane_model
                        .as_ref()
                        .map(|m| m.color_mode_command(mode))
                    {
                        view.execute_image_sidebar_commands([cmd], cx);
                    }
                });
            }),
            on_reset_effects: Rc::new(move |_, app| {
                let _ = w_reset_fx.update(app, |view, cx| {
                    if let Some(cmd) = view
                        .image_pane_model
                        .as_ref()
                        .map(ImageSidebarModel::reset_effects_command)
                    {
                        view.execute_image_sidebar_commands([cmd], cx);
                    }
                });
            }),
            on_rotate_90: Rc::new(move |clockwise, _, app| {
                let _ = w_rot.update(app, |view, cx| {
                    if let Some(cmd) = view
                        .image_pane_model
                        .as_ref()
                        .map(|m| m.rotate_90_command(clockwise))
                    {
                        view.execute_image_sidebar_commands([cmd], cx);
                    }
                });
            }),
            on_flip: Rc::new(move |horizontal, _, app| {
                let _ = w_flip.update(app, |view, cx| {
                    if let Some(cmd) = view
                        .image_pane_model
                        .as_ref()
                        .map(|m| m.flip_command(horizontal))
                    {
                        view.execute_image_sidebar_commands([cmd], cx);
                    }
                });
            }),
            on_select_wrap: Rc::new(move |style: ImageWrapStyle, _, app| {
                let _ = w_wrap.update(app, |view, cx| {
                    if let Some(cmd) = view
                        .image_pane_model
                        .as_ref()
                        .map(|m| m.wrap_command(style))
                    {
                        view.execute_image_sidebar_commands([cmd], cx);
                    }
                });
            }),
            on_toggle_decorative: Rc::new(move |decorative: bool, _, app| {
                let _ = w_deco.update(app, |view, cx| {
                    if let Some(cmd) = view
                        .image_pane_model
                        .as_ref()
                        .map(|m| m.decorative_command(decorative))
                    {
                        view.execute_image_sidebar_commands([cmd], cx);
                    }
                });
            }),
            on_replace_image: Rc::new(move |preserve_size, window, app| {
                let _ = w_replace.update(app, |view, cx| {
                    view.replace_image_preserve_size = preserve_size;
                    view.open_native_file_dialog(FileDialogKind::ReplaceImage, window, cx);
                });
            }),
            on_show_advanced: Rc::new(move |window, app| {
                let _ = w_adv.update(app, |view, cx| {
                    view.open_dialog_for_kind(ActiveDialog::ImageProperties, window, cx);
                });
            }),
        }
    }
}
