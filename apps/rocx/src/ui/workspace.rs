use super::*;

impl AppWorkspaceView {
    pub(super) fn prepare_and_build_side_panes(
        &mut self,
        caret_formatting: &CaretResolvedFormatting,
        chrome_tokens: ChromeUiTokens,
        dispatch_slot: SlotDispatcher,
        weak: &gpui_kit::WeakEntity<Self>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> WorkspaceSidePanes {
        let layout_opt = self.state.session.cached_layout().cloned();
        let thumb_total_pages = layout_opt.as_ref().map_or(0, |l| l.pages.len());
        let (thumb_columns, thumb_range, thumbs) =
            if self.state.chrome.is_panel_open(ActivePanel::Navigation)
                && self.nav_tab == NavigationTabKind::Pages
            {
                let (columns, range) = self.visible_thumbnail_window(thumb_total_pages, window);
                let items = self.build_thumbnail_items(layout_opt.as_deref(), range.clone());
                (columns, range, items)
            } else {
                (1, 0..0, Vec::new())
            };
        let find_entity = self.ensure_find_input(window, cx);
        let (comment_composer_entity, comment_reply_entity, comment_edit_entity) =
            self.ensure_comment_inputs(window, cx);
        let version_rename_entity = self.ensure_version_rename_input(window, cx);
        let img_inputs = self.ensure_image_pane_inputs(window, cx);
        self.consume_comment_focus_requests(window, cx);
        self.consume_version_rename_focus_request(window, cx);
        let side_pane_inputs = SidePaneRenderInputs {
            find_input: &find_entity,
            thumbs: &thumbs,
            thumb_total_pages,
            thumb_range,
            thumb_columns,
            caret_formatting,
            tokens: chrome_tokens,
            on_slot: dispatch_slot,
            comment_composer: &comment_composer_entity,
            comment_reply: &comment_reply_entity,
            comment_edit: &comment_edit_entity,
            version_rename: &version_rename_entity,
            image_width: &img_inputs.width,
            image_height: &img_inputs.height,
            image_opacity: &img_inputs.opacity,
            image_rotation: &img_inputs.rotation,
            image_alt_text: &img_inputs.alt_text,
        };
        self.build_workspace_side_panes(&side_pane_inputs, weak, window, cx)
    }

    pub(super) fn render_workspace_canvas_area(
        &mut self,
        workspace_props: Option<&DocumentWorkspaceProps>,
        overlay_args: &CanvasAreaOverlayArgs<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let content = self.render_workspace_canvas_content(workspace_props, window, cx);
        let read_only_images = check_image_drop_permitted(&self.state).is_err();
        let drop_overlay = self.external_drag_active.then(|| {
            render_external_drop_overlay(self.state.session.locale(), read_only_images, cx)
        });
        let help_reg = self.help_registry_if_active();
        let mini_overlay = if self.mini_toolbar.visible {
            let mini_font_size_input = self.ensure_and_sync_font_size_input(
                true,
                overlay_args.caret_formatting.font_size_pt,
                window,
                cx,
            );
            let on_set_border_style = Self::make_border_style_setter(&overlay_args.weak);
            let w_styles = overlay_args.weak.clone();
            let live_preview_cb = Self::live_preview_dispatcher_for_weak(&overlay_args.weak);
            Some(render_floating_mini_toolbar(
                &MiniToolbarProps {
                    state: &self.state,
                    mini: &self.mini_toolbar,
                    fonts: &self.font_catalog,
                    styles: &self.style_catalog,
                    caret_formatting: overlay_args.caret_formatting,
                    font_size_input: Some(&mini_font_size_input),
                    on_set_border_style: Some(on_set_border_style),
                    reviewers: self.review_ui_cache.reviewers(),
                    author_colors: self.review_ui_cache.author_colors(),
                    tokens: overlay_args.chrome_tokens,
                    on_slot: Rc::clone(&overlay_args.dispatch_slot),
                    on_open_styles_pane: Rc::new(move |_, app| {
                        let _ = w_styles.update(app, |view, cx| view.toggle_styles_pane(cx));
                    }),
                    on_live_preview: Some(live_preview_cb),
                    on_open_color_picker: Some(Self::color_picker_dispatcher_for_weak(
                        &overlay_args.weak,
                    )),
                    help_registry: help_reg.as_ref(),
                },
                cx,
            ))
        } else {
            None
        };
        let area_bounds_cell = Rc::clone(&self.canvas_area_bounds);
        div()
            .id("workspace-canvas-drop-zone")
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .on_drag_move::<ExternalPaths>(cx.listener(
                |view, event: &DragMoveEvent<ExternalPaths>, _window, cx| {
                    let inside = event.bounds.contains(&event.event.position);
                    if view.external_drag_active != inside {
                        view.external_drag_active = inside;
                        cx.notify();
                    }
                },
            ))
            .on_file_drop_exit(cx.listener(|view, _event, _window, cx| {
                if view.external_drag_active {
                    view.external_drag_active = false;
                    cx.notify();
                }
            }))
            .on_drop::<ExternalPaths>(cx.listener(|view, paths: &ExternalPaths, window, cx| {
                view.external_drag_active = false;
                let drop_pos = window.mouse_position();
                view.handle_external_paths_drop(paths.paths(), drop_pos, window, cx);
            }))
            .on_drop::<crate::launcher::EditionFieldDragPayload>(cx.listener(
                |view, payload: &crate::launcher::EditionFieldDragPayload, window, cx| {
                    let drop_pos = window.mouse_position();
                    if let Some((page_idx, page_pt)) = view.project_drop_point_to_page(drop_pos, cx)
                    {
                        let _ = crate::ui::canvas_interaction::hit_test_and_select_at_page_point(
                            &mut view.state.session,
                            page_idx,
                            page_pt,
                            false,
                        );
                    }
                    let _ = view
                        .state
                        .session
                        .execute_command(rocx_commands::CommandRequest::new(
                            rocx_contracts::CommandId::new("edit.insertText").unwrap(),
                            serde_json::json!({ "text": payload.insert_text }),
                        ));
                    view.state.sync_chrome_from_session();
                    view.canvas_view
                        .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                    cx.notify();
                },
            ))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &MouseDownEvent, _window, cx| {
                    if event.click_count == 2
                        && view.state.session.view_mode() != DocumentViewMode::Outline
                        && let Some((page_idx, page_pt)) =
                            view.project_drop_point_to_page(event.position, cx)
                        && let Some(hit) = view.state.session.cached_layout().and_then(|layout| {
                            hit_test_subdocument_at_page_point(layout, page_idx, page_pt)
                        })
                    {
                        let _ = launch_master_subdoc_sdi_with(
                            &mut view.state,
                            &hit.target_path,
                            spawn_sdi_window,
                        );
                        cx.notify();
                        cx.stop_propagation();
                    }
                }),
            )
            .child(content)
            .child(
                canvas(
                    move |bounds, _, _| area_bounds_cell.set(bounds),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            .children(mini_overlay)
            .children(drop_overlay)
            .into_any_element()
    }

    pub(super) fn render_workspace_canvas_content(
        &mut self,
        workspace_props: Option<&DocumentWorkspaceProps>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.state.session.view_mode() == DocumentViewMode::Outline {
            return self.render_outline_view_area(window, cx);
        }
        let Some(props) = workspace_props else {
            return div()
                .flex_1()
                .p_4()
                .text_sm()
                .child(catalog(self.state.session.locale()).translate("desktop.layoutUnavailable"))
                .into_any_element();
        };
        if is_split_view_rendered(&self.state.session) {
            return self.render_split_document_workspace(props, window, cx);
        }
        let props_cloned = DocumentWorkspaceProps {
            geometry: props.geometry.clone(),
            canvas_view: props.canvas_view.clone(),
            ruler: props.ruler.clone(),
            drag_state: props.drag_state,
            horizontal_ruler_bounds: Rc::clone(&props.horizontal_ruler_bounds),
            vertical_ruler_bounds: Rc::clone(&props.vertical_ruler_bounds),
            active_tab_alignment: props.active_tab_alignment,
            locale: props.locale,
            read_only: props.read_only,
            show_ruler: props.show_ruler,
            active_page_index: props.active_page_index,
            pane: SplitPaneFocus::Top,
            tokens: props.tokens,
            split_bottom_geometry: None,
            split_secondary_ruler: None,
            split_secondary_page_index: props.active_page_index,
            split_secondary_show_ruler: false,
            help_registry: self.help_registry_if_active(),
        };
        render_document_workspace(props_cloned, &self.scroll_handle, cx).into_any_element()
    }

    pub(super) fn project_drop_point_to_page(
        &self,
        drop_pos: Point<Pixels>,
        cx: &App,
    ) -> Option<(usize, (f64, f64))> {
        if self.state.session.view_mode() == DocumentViewMode::Outline {
            return None;
        }
        if is_split_view_rendered(&self.state.session)
            && self.split_scroll_handle.bounds().contains(&drop_pos)
        {
            return self
                .split_canvas_view
                .read(cx)
                .window_point_to_page(drop_pos);
        }
        self.canvas_view.read(cx).window_point_to_page(drop_pos)
    }

    pub(super) fn handle_external_paths_drop(
        &mut self,
        paths: &[PathBuf],
        drop_pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let drop_hit = self.project_drop_point_to_page(drop_pos, cx);
        match execute_dropped_paths_on_state(&mut self.state, paths, drop_hit) {
            DroppedPathsExecOutcome::OpenDocument {
                path: doc_path,
                rejected_banner,
            } => {
                self.open_document_path(doc_path, window, cx);
                if self.state.chrome.last_status_banner.is_none() {
                    self.state.chrome.set_status_banner_opt(
                        crate::state::StatusBannerKind::Warning,
                        rejected_banner,
                    );
                }
            }
            DroppedPathsExecOutcome::InsertedImages => {
                self.invalidate_document_caches();
                self.state.sync_chrome_from_session();
                self.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                if is_split_view_rendered(&self.state.session) {
                    self.split_canvas_view
                        .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                }
                self.ensure_caret_visible();
                cx.notify();
            }
            DroppedPathsExecOutcome::NoOp => {
                cx.notify();
            }
        }
    }

    pub(super) fn build_split_divider(
        &self,
        is_side_by_side: bool,
        tokens: DocumentSurfaceTokens,
        help_reg: Option<&HelpHitRegistry>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const SPLITTER_PX: f32 = 6.0;
        let tip = catalog(self.state.session.locale()).translate("view.splitDividerTooltip");
        let slot_id = if is_side_by_side {
            "view.splitSideBySide"
        } else {
            "view.splitView"
        };
        let mut bar = div()
            .id("split-view-divider")
            .flex_none()
            .bg(tokens.workspace_bg)
            .border_color(cx.theme().border)
            .flex()
            .items_center()
            .justify_center()
            .aria_label(tip.clone())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                    if event.click_count >= 2 {
                        view.split_drag_active = false;
                        view.activate_chrome_slot(slot_id, Some(json!(false)), window, cx);
                    } else {
                        view.split_drag_active = true;
                        cx.notify();
                    }
                }),
            );
        bar = if is_side_by_side {
            bar.h_full()
                .w(px(SPLITTER_PX))
                .cursor(CursorStyle::ResizeLeftRight)
                .border_l_1()
                .border_r_1()
                .child(
                    div()
                        .w(px(2.0))
                        .h(px(36.0))
                        .rounded_full()
                        .bg(cx.theme().muted_foreground),
                )
        } else {
            bar.w_full()
                .h(px(SPLITTER_PX))
                .cursor(CursorStyle::ResizeUpDown)
                .border_t_1()
                .border_b_1()
                .child(
                    div()
                        .w(px(36.0))
                        .h(px(2.0))
                        .rounded_full()
                        .bg(cx.theme().muted_foreground),
                )
        };
        wrap_help_target(
            bar.into_any_element(),
            help_reg,
            HelpTarget::Workspace(WorkspaceHelpRegion::SplitView),
            HELP_PRIORITY_CONTAINER,
            tip,
        )
    }

    pub(super) fn render_split_document_workspace(
        &mut self,
        props: &DocumentWorkspaceProps,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const SPLITTER_PX: f32 = 6.0;
        let split_mode = rendered_split_view_mode(&self.state.session);
        let is_side_by_side = split_mode.is_side_by_side();
        let recorded = self.split_container_bounds.get().size;
        let total_axis_px = if is_side_by_side {
            let w = f32::from(recorded.width);
            if w > 1.0 {
                w
            } else {
                f32::from(window.viewport_size().width).max(320.0)
            }
        } else {
            let h = f32::from(recorded.height);
            if h > 1.0 {
                h
            } else {
                (f32::from(window.viewport_size().height) - 180.0).max(200.0)
            }
        };
        let (primary_extent, _) =
            compute_split_heights(total_axis_px, self.state.chrome.split_ratio, SPLITTER_PX);
        let help_reg = self.help_registry_if_active();
        let primary_props = DocumentWorkspaceProps {
            geometry: props.geometry.clone(),
            canvas_view: self.canvas_view.clone(),
            ruler: props.ruler.clone(),
            drag_state: props.drag_state.filter(|d| !d.pane.is_secondary()),
            horizontal_ruler_bounds: Rc::clone(&self.horizontal_ruler_bounds),
            vertical_ruler_bounds: Rc::clone(&self.vertical_ruler_bounds),
            active_tab_alignment: props.active_tab_alignment,
            locale: props.locale,
            read_only: props.read_only,
            show_ruler: props.show_ruler,
            active_page_index: props.active_page_index,
            pane: SplitPaneFocus::Top,
            tokens: props.tokens,
            split_bottom_geometry: None,
            split_secondary_ruler: None,
            split_secondary_page_index: props.active_page_index,
            split_secondary_show_ruler: false,
            help_registry: help_reg.clone(),
        };
        let secondary_props = DocumentWorkspaceProps {
            geometry: props
                .split_bottom_geometry
                .clone()
                .unwrap_or_else(|| props.geometry.clone()),
            canvas_view: self.split_canvas_view.clone(),
            ruler: if is_side_by_side {
                props.split_secondary_ruler.clone()
            } else {
                None
            },
            drag_state: if is_side_by_side {
                props.drag_state.filter(|d| d.pane.is_secondary())
            } else {
                None
            },
            horizontal_ruler_bounds: if is_side_by_side {
                Rc::clone(&self.split_horizontal_ruler_bounds)
            } else {
                Rc::clone(&props.horizontal_ruler_bounds)
            },
            vertical_ruler_bounds: if is_side_by_side {
                Rc::clone(&self.split_vertical_ruler_bounds)
            } else {
                Rc::clone(&props.vertical_ruler_bounds)
            },
            active_tab_alignment: props.active_tab_alignment,
            locale: props.locale,
            read_only: props.read_only,
            show_ruler: is_side_by_side && props.split_secondary_show_ruler,
            active_page_index: if is_side_by_side {
                props.split_secondary_page_index
            } else {
                props.active_page_index
            },
            pane: SplitPaneFocus::Bottom,
            tokens: props.tokens,
            split_bottom_geometry: None,
            split_secondary_ruler: None,
            split_secondary_page_index: props.split_secondary_page_index,
            split_secondary_show_ruler: false,
            help_registry: help_reg.clone(),
        };
        let bounds_cell = Rc::clone(&self.split_container_bounds);
        let splitter =
            self.build_split_divider(is_side_by_side, props.tokens, help_reg.as_ref(), cx);
        let bounds_recorder = div().absolute().inset_0().child(canvas(
            move |bounds, _window, _cx| {
                bounds_cell.set(bounds);
            },
            |_, (), _window, _cx| {},
        ));
        if is_side_by_side {
            return h_flex()
                .id("split-document-workspace")
                .relative()
                .flex_1()
                .w_full()
                .min_w_0()
                .min_h_0()
                .items_stretch()
                .child(bounds_recorder)
                .child(
                    div()
                        .id("split-pane-left")
                        .flex_none()
                        .h_full()
                        .w(px(primary_extent))
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .child(render_document_workspace(
                            primary_props,
                            &self.scroll_handle,
                            cx,
                        )),
                )
                .child(splitter)
                .child(
                    div()
                        .id("split-pane-right")
                        .flex_1()
                        .h_full()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .child(render_document_workspace(
                            secondary_props,
                            &self.split_scroll_handle,
                            cx,
                        )),
                )
                .into_any_element();
        }
        v_flex()
            .id("split-document-workspace")
            .relative()
            .flex_1()
            .w_full()
            .min_w_0()
            .min_h_0()
            .child(bounds_recorder)
            .child(
                div()
                    .id("split-pane-top")
                    .flex_none()
                    .w_full()
                    .h(px(primary_extent))
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(render_document_workspace(
                        primary_props,
                        &self.scroll_handle,
                        cx,
                    )),
            )
            .child(splitter)
            .child(
                div()
                    .id("split-pane-bottom")
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(render_document_workspace(
                        secondary_props,
                        &self.split_scroll_handle,
                        cx,
                    )),
            )
            .into_any_element()
    }

    pub(super) fn compose_workspace_split(
        &self,
        panes: WorkspaceSidePanes,
        canvas_area: AnyElement,
        cx: &App,
    ) -> AnyElement {
        // h_flex centers on the cross axis; the canvas column must stretch to the
        // available height so the scroll viewport is bounded and never overlaps the chrome.
        let split_bounds_cell = Rc::clone(&self.workspace_split_bounds);
        let workspace_split = h_flex()
            .flex_row_dir(cx)
            .flex_1()
            .w_full()
            .min_h_0()
            .items_stretch()
            .children(panes.left_dock)
            .children(panes.left_splitter)
            .child(canvas_area)
            .children(panes.right_splitter)
            .children(panes.right_dock);

        div()
            .id("workspace-dock-split-container")
            .relative()
            .flex_1()
            .w_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(div().absolute().inset_0().child(canvas(
                move |bounds, _window, _cx| {
                    split_bounds_cell.set(bounds);
                },
                |_, (), _window, _cx| {},
            )))
            .child(workspace_split)
            .children(panes.detached)
            .into_any_element()
    }
}
