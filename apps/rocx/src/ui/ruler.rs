use super::*;

impl AppWorkspaceView {
    pub(crate) fn cycle_ruler_tab_alignment(&mut self, cx: &mut Context<Self>) {
        if is_ruler_read_only(&self.state.session) {
            return;
        }
        self.ruler_tab_alignment = next_ruler_tab_alignment(self.ruler_tab_alignment);
        if let Some(ruler) = self.last_ruler.as_mut() {
            ruler.active_tab_alignment = self.ruler_tab_alignment;
        }
        self.last_ruler_key = None;
        cx.notify();
    }

    pub(super) fn horizontal_ruler_origin_x(&self, pane: SplitPaneFocus) -> Pixels {
        let recorded = if pane.is_secondary() {
            self.split_horizontal_ruler_bounds.get()
        } else {
            self.horizontal_ruler_bounds.get()
        };
        if f32::from(recorded.size.width) > 1.0 {
            recorded.origin.x
        } else if pane.is_secondary() {
            self.split_scroll_handle.bounds().origin.x
        } else {
            self.scroll_handle.bounds().origin.x
        }
    }

    pub(super) fn vertical_ruler_origin_y(&self, pane: SplitPaneFocus) -> Pixels {
        let recorded = if pane.is_secondary() {
            self.split_vertical_ruler_bounds.get()
        } else {
            self.vertical_ruler_bounds.get()
        };
        if f32::from(recorded.size.height) > 1.0 {
            recorded.origin.y
        } else if pane.is_secondary() {
            self.split_scroll_handle.bounds().origin.y
        } else {
            self.scroll_handle.bounds().origin.y
        }
    }

    pub(super) fn ruler_drag_pointer_x_pt(&self, window_x: Pixels, drag: RulerDragState) -> f64 {
        let local_x = f64::from(f32::from(
            window_x - self.horizontal_ruler_origin_x(drag.pane),
        ));
        (local_x - drag.page_screen_left_px) / drag.zoom
    }

    pub(super) fn ruler_drag_pointer_y_pt(&self, window_y: Pixels, drag: RulerDragState) -> f64 {
        let local_y = f64::from(f32::from(
            window_y - self.vertical_ruler_origin_y(drag.pane),
        ));
        (local_y - drag.page_screen_top_px) / drag.zoom
    }

    pub(super) fn active_drag_ruler(&self, pane: SplitPaneFocus) -> Option<&RulerState> {
        if pane.is_secondary() {
            self.last_split_ruler.as_ref().or(self.last_ruler.as_ref())
        } else {
            self.last_workspace_props
                .as_ref()
                .and_then(|p| p.ruler.as_ref())
                .or(self.last_ruler.as_ref())
        }
    }

    pub(super) fn update_ruler_drag(
        &mut self,
        window_pos: Point<Pixels>,
        alt_bypass: bool,
        cx: &mut Context<Self>,
    ) {
        if is_ruler_read_only(&self.state.session) {
            self.ruler_drag = None;
            cx.notify();
            return;
        }
        let Some(mut drag) = self.ruler_drag else {
            return;
        };
        let Some(ruler) = self.active_drag_ruler(drag.pane) else {
            return;
        };
        let grid_spacing = f64::from(self.state.session.grid_config().sanitized().grid_spacing_pt);
        let snap = self.state.session.snap_to_grid();
        if drag.handle.is_vertical() {
            let raw_y_pt = self.ruler_drag_pointer_y_pt(window_pos.y, drag);
            let y_pt = ruler.snap_pointer_y_for_handle(
                drag.handle,
                raw_y_pt,
                grid_spacing,
                snap,
                alt_bypass,
            );
            drag.current_offset_pt = ruler.drag_offset_for_vertical_pointer(drag.handle, y_pt);
            drag.current_page_pos_pt = ruler.drag_page_pos_for_vertical_pointer(drag.handle, y_pt);
        } else {
            let raw_x_pt = self.ruler_drag_pointer_x_pt(window_pos.x, drag);
            let x_pt = ruler.snap_pointer_x_for_handle(
                drag.handle,
                raw_x_pt,
                grid_spacing,
                snap,
                alt_bypass,
            );
            drag.delta_y_px = f64::from(f32::from(window_pos.y)) - drag.start_window_y_px;
            drag.current_offset_pt = ruler.drag_offset_for_pointer(drag.handle, x_pt);
            drag.current_page_pos_pt = ruler.drag_page_pos_for_pointer(drag.handle, x_pt);
        }
        self.ruler_drag = Some(drag);
        cx.notify();
    }

    pub(super) fn finish_ruler_drag(
        &mut self,
        window_pos: Point<Pixels>,
        alt_bypass: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(mut drag) = self.ruler_drag.take() else {
            return;
        };
        if is_ruler_read_only(&self.state.session) {
            cx.notify();
            return;
        }
        let move_dx = (f64::from(f32::from(window_pos.x)) - drag.start_window_x_px).abs();
        let move_dy = (f64::from(f32::from(window_pos.y)) - drag.start_window_y_px).abs();
        if move_dx < 2.0 && move_dy < 2.0 {
            cx.notify();
            return;
        }
        if let Some(ruler) = self.active_drag_ruler(drag.pane) {
            let grid_spacing =
                f64::from(self.state.session.grid_config().sanitized().grid_spacing_pt);
            let snap = self.state.session.snap_to_grid();
            let coord_pt = if drag.handle.is_vertical() {
                let raw_y_pt = self.ruler_drag_pointer_y_pt(window_pos.y, drag);
                ruler.snap_pointer_y_for_handle(
                    drag.handle,
                    raw_y_pt,
                    grid_spacing,
                    snap,
                    alt_bypass,
                )
            } else {
                drag.delta_y_px = f64::from(f32::from(window_pos.y)) - drag.start_window_y_px;
                let raw_x_pt = self.ruler_drag_pointer_x_pt(window_pos.x, drag);
                ruler.snap_pointer_x_for_handle(
                    drag.handle,
                    raw_x_pt,
                    grid_spacing,
                    snap,
                    alt_bypass,
                )
            };
            if let Some((cmd_name, params)) = ruler.command_for_drag(&drag, coord_pt)
                && let Ok(cmd) = CommandId::new(cmd_name)
            {
                let _ = self
                    .state
                    .session
                    .execute_command(CommandRequest::new(cmd, params));
                self.invalidate_document_caches();
            }
        }
        cx.notify();
    }

    pub(super) fn ensure_close_guard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_guard_registered {
            return;
        }
        self.close_guard_registered = true;
        self.help_activation_sub =
            Some(cx.observe_window_activation(window, move |view, win, cx| {
                if !win.is_window_active() {
                    let mut changed = view.help_pick.cancel();
                    if view.alt_tracker.is_clean_alt_held() {
                        changed = true;
                    }
                    view.alt_tracker.on_window_deactivated();
                    if view.keytips.reset() {
                        changed = true;
                    }
                    if view.classic_menu.open_popup.is_some()
                        || view.classic_menu.bar.focused_or_active_index().is_some()
                        || view.classic_menu.live_focused_trigger(win).is_some()
                    {
                        let had_trigger_focus =
                            view.classic_menu.live_focused_trigger(win).is_some();
                        view.classic_menu.clear_popup();
                        if had_trigger_focus {
                            let target = if dialogs::dialog_close_returns_to_workspace_root(
                                &view.state.chrome,
                            ) {
                                view.focus_handle.clone()
                            } else {
                                view.canvas_view.read(cx).focus_handle(cx)
                            };
                            win.focus(&target, cx);
                        }
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                } else {
                    let prev_held = view.alt_tracker.is_clean_alt_held();
                    view.alt_tracker
                        .on_window_activated(&win.modifiers(), current_key_platform());
                    if prev_held != view.alt_tracker.is_clean_alt_held() {
                        cx.notify();
                    }
                }
            }));
        if self.state.chrome.active_dialog != self.dialog_host.mounted_dialog {
            let weak_init = cx.entity().downgrade();
            window.defer(cx, move |win, app| {
                let _ =
                    weak_init.update(app, |view, cx| view.sync_active_dialog_to_window(win, cx));
            });
        }
        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |win, cx| {
            let weak_dlg = weak.clone();
            weak.update(cx, |view, cx| {
                let allow = view.state.request_window_close();
                if allow {
                    view.flush_library_settings_persist();
                    crate::ui::dialogs::persist_and_close_all_dialog_windows(view, win, cx);
                    if let Some(handle) = view.regex_help_window.take() {
                        let _ = handle.window.update(cx, |_, w, _| w.remove_window());
                    }
                } else {
                    win.defer(cx, move |win, app| {
                        let _ = weak_dlg.update(app, |view, cx| {
                            view.sync_active_dialog_to_window(win, cx);
                        });
                    });
                    cx.notify();
                }
                allow
            })
            .unwrap_or(true)
        });
    }

    pub(super) fn maybe_schedule_smoke_exit(&mut self, cx: &mut Context<Self>) {
        let Some(exit_ms) = self.smoke_exit_ms else {
            return;
        };
        if self.smoke_scheduled {
            return;
        }
        self.smoke_scheduled = true;
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(exit_ms))
                .await;
            cx.update(|app| {
                let _ = weak.update(app, |view, _| {
                    view.state.confirm_discard_and_close();
                });
                app.quit();
            });
        })
        .detach();
    }

    pub(super) fn effective_show_ruler(&self) -> bool {
        self.state.chrome.show_ruler
            && !matches!(
                self.state.session.view_mode(),
                DocumentViewMode::ReadMode
                    | DocumentViewMode::PrintPreview
                    | DocumentViewMode::Outline
            )
    }

    pub(super) fn drain_pipeline_gpu_drops(&mut self, window: &mut Window) {
        self.tile_cache.drain_gpu_drops(window);
        self.preview_tile_cache.drain_gpu_drops(window);
    }

    pub(super) fn active_preview_generation(&self) -> Option<u64> {
        self.live_preview_ctrl
            .active_preview_generation(self.state.session.view_mode())
    }

    pub(super) fn visible_pages_for_scroll(
        planner: &[PlannerPageBounds],
        scroll: &ScrollHandle,
        viewport: (f64, f64, f64),
        os_scale: f32,
    ) -> Vec<usize> {
        let offset = scroll.offset();
        let content_vx = (-f64::from(f32::from(offset.x))).max(0.0);
        let content_vy = (-f64::from(f32::from(offset.y))).max(0.0);
        visible_page_indices_for_viewport(
            planner,
            (content_vx, content_vy, viewport.0, viewport.1),
            viewport.2,
            os_scale,
        )
    }

    pub(super) fn resolve_cached_geometry(
        &mut self,
        layout: &Arc<DocumentLayout>,
        revision: RevisionId,
        preview_gen: Option<u64>,
        viewport: (f64, f64, f32),
    ) -> (DocumentViewportGeometry, Arc<[PlannerPageBounds]>) {
        let (vp_w, zoom, os_scale) = viewport;
        let config = self.viewport_layout_config();
        let key = GeometryCacheKey {
            layout_ptr: Arc::as_ptr(layout) as usize,
            revision,
            preview_gen,
            page_count: layout.pages.len(),
            viewport_width_bits: vp_w.to_bits(),
            zoom_bits: zoom.to_bits(),
            os_scale_bits: os_scale.to_bits(),
            config,
        };
        if let Some((cached_key, cached_geom, cached_planner)) = self.geometry_cache.as_ref()
            && *cached_key == key
        {
            return (cached_geom.clone(), Arc::clone(cached_planner));
        }
        let geom =
            DocumentViewportGeometry::from_layout_with_config(layout, vp_w, zoom, os_scale, config);
        let planner: Arc<[PlannerPageBounds]> = Arc::from(geom.planner_pages());
        self.geometry_cache = Some((key, geom.clone(), Arc::clone(&planner)));
        (geom, planner)
    }

    pub(super) fn plan_pane_tiles(
        &mut self,
        planner_pages: &[PlannerPageBounds],
        scroll: &ScrollHandle,
        viewport: (f64, f64, f64),
        os_scale: f32,
        cx: &mut Context<Self>,
    ) -> (Vec<usize>, Vec<PaintTileSlice>) {
        let (vp_w, vp_h, zoom) = viewport;
        let offset = scroll.offset();
        let content_vx = (-f64::from(f32::from(offset.x))).max(0.0);
        let content_vy = (-f64::from(f32::from(offset.y))).max(0.0);
        let preview_gen = self.active_preview_generation();
        let scheduled = if preview_gen.is_some() {
            let s = plan_visible_tiles_with_paint_cache(
                planner_pages,
                &self.preview_paint_cache,
                (content_vx, content_vy, vp_w, vp_h),
                zoom,
                os_scale,
            );
            self.preview_tile_cache.record_expected_slots(&s);
            s
        } else {
            let s = plan_visible_tiles_with_paint_cache(
                planner_pages,
                &self.paint_cache,
                (content_vx, content_vy, vp_w, vp_h),
                zoom,
                os_scale,
            );
            self.tile_cache.record_expected_slots(&s);
            s
        };
        let visible_pages: Vec<usize> = scheduled
            .iter()
            .map(|t| t.key.page_index)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let tiles = self.resolve_or_schedule_tiles(scheduled, preview_gen, cx);
        (visible_pages, tiles)
    }

    pub(super) fn resolve_committed_layout_and_overlays(
        &mut self,
        window: &mut Window,
        is_print_preview: bool,
    ) -> Option<(
        Arc<DocumentLayout>,
        Vec<rocx_layout::SelectionRect>,
        Option<rocx_layout::CaretRect>,
    )> {
        let (selection_rects, caret_rect) = if is_print_preview {
            if self.state.session.ensure_layout().is_err() {
                self.drain_pipeline_gpu_drops(window);
                return None;
            }
            (Vec::new(), None)
        } else {
            let Ok(rects) = self.state.session.selection_rects() else {
                self.drain_pipeline_gpu_drops(window);
                return None;
            };
            let caret = self.state.session.caret_rect().ok().flatten();
            (rects, caret)
        };
        let Some(layout) = self.state.session.cached_layout().cloned() else {
            self.drain_pipeline_gpu_drops(window);
            return None;
        };
        Some((layout, selection_rects, caret_rect))
    }

    pub(super) fn resolve_preview_selection_and_caret(
        &self,
        layout: &DocumentLayout,
    ) -> (
        Vec<rocx_layout::SelectionRect>,
        Option<rocx_layout::CaretRect>,
    ) {
        let sel = self.state.session.selection();
        let rects = if sel.is_collapsed() {
            Vec::new()
        } else {
            rocx_layout::selection_rects(layout, &sel.anchor(), &sel.focus())
        };
        let caret = rocx_layout::caret_at(layout, &sel.focus());
        (rects, caret)
    }

    fn clear_stale_inspector_highlights(&mut self, revision: RevisionId) {
        let current_doc_id = self.state.session.document_id();
        if !self.inspector_highlights.is_empty()
            && (self.inspector_highlights_revision != Some(revision)
                || self.inspector_highlights_doc_id.as_ref() != Some(current_doc_id))
        {
            self.clear_inspector_highlights();
        }
    }

    fn reconcile_canvas_draw_modes(&mut self) -> bool {
        if should_exit_image_crop_mode(&self.state.session) {
            self.state.chrome.image_crop_mode = false;
        }
        if is_canvas_read_only(&self.state.session)
            || self.state.chrome.backstage_open
            || matches!(
                self.state.session.view_mode(),
                DocumentViewMode::Outline
                    | DocumentViewMode::PrintPreview
                    | DocumentViewMode::ReadMode
            )
        {
            self.state.chrome.redaction_area_draw_mode = false;
        }
        self.state.chrome.redaction_area_draw_mode
    }

    pub(super) fn sync_document_pipeline(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<DocumentWorkspaceProps> {
        let zoom = self.state.session.zoom();
        let os_scale = window.scale_factor();
        self.last_os_scale = os_scale;
        let show_ruler = self.effective_show_ruler();
        let split_mode = rendered_split_view_mode(&self.state.session);
        let split_ratio = self.state.chrome.split_ratio;
        let container_bounds = self.split_container_bounds.get();
        let (vp_w, vp_h) = resolve_primary_viewport_dimensions(
            window,
            &self.scroll_handle,
            show_ruler,
            split_mode,
            split_ratio,
            container_bounds,
        );
        let viewport_width_pt = (vp_w / zoom.max(0.1)).floor();
        self.state
            .session
            .set_viewport_width_pt(Some(viewport_width_pt));
        if self.state.session.cached_layout().is_none() {
            self.invalidate_document_caches();
        }
        let revision = self.state.session.store().revision();
        self.clear_stale_inspector_highlights(revision);
        let preview_gen = self.active_preview_generation();
        let split_view_active = split_mode.is_active();
        let scroll_off = self.scroll_handle.offset();
        let split_off = self.split_scroll_handle.offset();
        let split_bounds_size = self.split_scroll_handle.bounds().size;
        let sel = self.state.session.selection();
        let ime_preedit = self
            .state
            .session
            .ime()
            .active()
            .map(|a| (a.paragraph_id, a.start_utf16, a.preedit_utf16_len));
        let grid_cfg = self.state.session.grid_config().sanitized();
        let pipeline_key = CanvasPipelineKey {
            doc_id: self.state.session.document_id().clone(),
            revision,
            preview_gen,
            story: sel.story().clone(),
            sel_anchor: sel.anchor(),
            sel_focus: sel.focus(),
            sel_drawing: sel.selected_drawing(),
            sel_table_cells: sel.table_cells().to_vec(),
            sel_sdt: sel.selected_sdt(),
            ime_preedit,
            scroll_bits: (
                f32::from(scroll_off.x).to_bits(),
                f32::from(scroll_off.y).to_bits(),
            ),
            split_scroll_bits: (
                f32::from(split_off.x).to_bits(),
                f32::from(split_off.y).to_bits(),
            ),
            vp_bits: (
                vp_w.to_bits(),
                vp_h.to_bits(),
                zoom.to_bits(),
                os_scale.to_bits(),
            ),
            split_vp_bits: (
                f64::from(f32::from(split_bounds_size.width)).to_bits(),
                f64::from(f32::from(split_bounds_size.height)).to_bits(),
            ),
            show_ruler,
            dark_canvas: self.state.session.dark_canvas(),
            ui_is_dark: cx.theme().is_dark(),
            view_mode: self.state.session.view_mode(),
            page_spread_mode: self.state.session.page_spread_mode(),
            hide_whitespace: self.state.session.hide_whitespace(),
            direction: self.state.session.direction(),
            locale: self.state.session.locale(),
            image_crop_mode: self.state.chrome.image_crop_mode,
            redaction_area_draw_mode: self.state.chrome.redaction_area_draw_mode,
            ruler_drag: self.ruler_drag,
            ruler_tab_alignment: self.ruler_tab_alignment,
            active_comment_id: self.state.session.active_comment_id().map(str::to_owned),
            markup_mode: self.state.session.markup_mode(),
            markup_filter_hash: self.state.session.markup_filter().fingerprint(),
            show_paragraph_marks: self.state.chrome.show_paragraph_marks,
            show_gridlines: self.state.session.show_gridlines(),
            show_baseline_grid: self.state.session.show_baseline_grid(),
            show_boundaries: self.state.session.show_boundaries(),
            show_style_spotlight: self.state.session.show_style_spotlight(),
            show_language_tags: self.state.session.show_language_tags(),
            form_design_mode: self.state.session.form_design_mode(),
            grid_config: grid_cfg,
            show_redaction_preview: self.state.chrome.show_redaction_preview,
            redaction_fingerprint: self.state.session.redaction_state_fingerprint(),
            print_preview_page: self.state.chrome.print_preview.current_page_index,
            print_preview_grid: self.state.chrome.print_preview.grid,
            active_split_pane: self.state.chrome.active_split_pane,
            split_view_active,
            split_view_mode: split_mode,
            split_ratio_bits: split_ratio.to_bits(),
            inspector_highlights_gen: self.inspector_highlights_generation,
        };
        if self.last_canvas_pipeline_key.as_ref() == Some(&pipeline_key)
            && let Some(cached_props) = self.last_workspace_props.clone()
        {
            self.drain_pipeline_gpu_drops(window);
            return Some(cached_props);
        }
        let is_print_preview = self.state.session.view_mode() == DocumentViewMode::PrintPreview;

        let (committed_layout, committed_sel, committed_caret) =
            self.resolve_committed_layout_and_overlays(window, is_print_preview)?;
        let (layout, selection_rects, caret_rect) = if preview_gen.is_some()
            && let Some(prev_layout) = self
                .live_preview_ctrl
                .state
                .preview_layout
                .as_ref()
                .cloned()
        {
            let (rects, caret) = self.resolve_preview_selection_and_caret(&prev_layout);
            (prev_layout, rects, caret)
        } else {
            (committed_layout, committed_sel, committed_caret)
        };

        let doc_id = self.state.session.document_id().clone();
        let rev_key = (doc_id.clone(), revision);
        if preview_gen.is_none() && self.missing_fonts_key.as_ref() != Some(&rev_key) {
            self.missing_fonts = detect_missing_fonts(
                self.state.session.package(),
                &layout,
                self.state.session.fonts(),
            );
            self.missing_fonts_key = Some(rev_key);
        }

        let (geometry, planner_pages) =
            self.resolve_cached_geometry(&layout, revision, preview_gen, (vp_w, zoom, os_scale));
        let split_bot = if split_mode.is_active() {
            let bot_scroll = self.split_scroll_handle.clone();
            let (bot_w, bot_h) = match split_mode {
                SplitViewMode::SideBySide => resolve_split_side_by_side_dimensions(
                    &bot_scroll,
                    SideBySideFallbackDims {
                        container_w_px: f32::from(container_bounds.size.width),
                        split_ratio,
                        splitter_px: 6.0,
                        primary_vp_w: vp_w,
                        primary_vp_h: vp_h,
                        show_ruler,
                    },
                ),
                SplitViewMode::TopBottom | SplitViewMode::None => {
                    resolve_split_bottom_dimensions(&bot_scroll, vp_w, vp_h, show_ruler)
                }
            };
            let (bot_geometry, bot_planner) = if (bot_w - vp_w).abs() < 0.5 {
                (geometry.clone(), Arc::clone(&planner_pages))
            } else {
                let g = DocumentViewportGeometry::from_layout_with_config(
                    &layout,
                    bot_w,
                    zoom,
                    os_scale,
                    self.viewport_layout_config(),
                );
                let p: Arc<[PlannerPageBounds]> = Arc::from(g.planner_pages());
                (g, p)
            };
            Some((bot_geometry, bot_planner, bot_scroll, bot_w, bot_h))
        } else {
            None
        };

        let mut visible_indices = Self::visible_pages_for_scroll(
            &planner_pages,
            &self.scroll_handle,
            (vp_w, vp_h, zoom),
            os_scale,
        );
        if let Some((_, ref bot_planner, ref bot_scroll, bot_w, bot_h)) = split_bot {
            visible_indices.extend(Self::visible_pages_for_scroll(
                bot_planner,
                bot_scroll,
                (bot_w, bot_h, zoom),
                os_scale,
            ));
            visible_indices.sort_unstable();
            visible_indices.dedup();
        }

        // Keep selection highlights out of PagePaintCache so 120 FPS overlay quads paint
        // caret blinks and drag selections without forcing vello_cpu tile re-rasterization.
        let active_pkg: &OoxmlPackage = if preview_gen.is_some()
            && let Some(prev_pkg) = self.live_preview_ctrl.state.preview_package.as_ref()
        {
            prev_pkg.as_ref()
        } else {
            self.state.session.package()
        };
        let mut paint_options = canvas_paint_options_for_package(&self.state, active_pkg);
        apply_redaction_preview_to_paint_options(
            &mut paint_options,
            &self.state,
            &layout,
            active_pkg,
        );
        let paint_res = if let Some(preview_id) = preview_gen {
            self.preview_paint_cache.sync_revision_arc(
                RevisionId(preview_id),
                &layout,
                &paint_options,
            );
            let res = self.preview_paint_cache.ensure_pages_painted(
                &visible_indices,
                &layout,
                active_pkg,
                self.state.session.fonts(),
                &paint_options,
            );
            if res.is_ok() {
                self.preview_tile_cache
                    .prune_deleted_pages(layout.pages.len());
            }
            res
        } else {
            self.paint_cache
                .sync_revision_arc(revision, &layout, &paint_options);
            let res = self.paint_cache.ensure_pages_painted(
                &visible_indices,
                &layout,
                active_pkg,
                self.state.session.fonts(),
                &paint_options,
            );
            if res.is_ok() {
                self.tile_cache.prune_deleted_pages(layout.pages.len());
            }
            res
        };
        if paint_res.is_err() {
            self.drain_pipeline_gpu_drops(window);
            return None;
        }
        if preview_gen.is_none() {
            let ruler_key = (
                doc_id,
                revision,
                self.state.session.ordered_selection().start.paragraph_id,
                self.state.session.locale(),
                Arc::as_ptr(&layout) as usize,
                self.ruler_tab_alignment,
            );
            if self.last_ruler_key.as_ref() != Some(&ruler_key) {
                let (cascade, _) = self.caret_cache.sync(&self.state.session);
                let mut built = RulerState::from_state_with_cascade(&self.state, &layout, cascade);
                if let Some(r) = built.as_mut() {
                    r.active_tab_alignment = self.ruler_tab_alignment;
                }
                self.last_ruler = built;
                self.last_ruler_key = Some(ruler_key);
            }
        }
        let base_ruler = self.last_ruler.clone();
        let caret_page_index =
            self.resolve_pipeline_active_page_index(is_print_preview, &layout, base_ruler.as_ref());
        let (active_page_index, primary_ruler, split_secondary_page_index, split_secondary_ruler) =
            self.resolve_split_pane_rulers(
                split_mode,
                base_ruler,
                &layout,
                &geometry,
                split_bot.as_ref().map(|(g, _, _, _, h)| (g, *h)),
                (
                    f64::from(f32::from(scroll_off.y)),
                    vp_h,
                    f64::from(f32::from(split_off.y)),
                    caret_page_index,
                ),
            );
        self.last_split_ruler = split_secondary_ruler.clone();
        let (top_drag_guide, bot_drag_guide) = resolve_split_drag_guides(
            self.ruler_drag,
            primary_ruler.as_ref(),
            split_secondary_ruler.as_ref(),
        );
        let (ime_rects, selected_drawing) = if is_print_preview {
            (Vec::new(), None)
        } else {
            let ime = self
                .state
                .session
                .ime()
                .active()
                .map(|active| {
                    let start = CaretPosition {
                        part_id: active.part_id.clone(),
                        paragraph_id: active.paragraph_id,
                        utf16_offset: active.start_utf16,
                    };
                    let end = CaretPosition {
                        part_id: active.part_id.clone(),
                        paragraph_id: active.paragraph_id,
                        utf16_offset: active.start_utf16.saturating_add(active.preedit_utf16_len),
                    };
                    rocx_layout::selection_rects(&layout, &start, &end)
                })
                .unwrap_or_default();
            let drawing = if is_canvas_read_only(&self.state.session) {
                None
            } else {
                self.state
                    .session
                    .selection()
                    .selected_drawing()
                    .and_then(|id| {
                        selected_drawing_rect(&layout, id).map(|(p, r, f)| (id, p, r, f))
                    })
            };
            (ime, drawing)
        };
        let redaction_area_draw_mode = self.reconcile_canvas_draw_modes();
        let selected_drawing_is_shape = selected_drawing.is_some()
            && rocx_commands::selected_drawing_is_shape(&self.state.session);
        let selected_drawing_is_embedded_object = selected_drawing.is_some()
            && rocx_commands::selected_drawing_is_embedded_object(&self.state.session);
        let selected_drawing_crop = selected_drawing
            .map(|(id, _, _, _)| selected_drawing_crop_fraction(&self.state.session, id))
            .unwrap_or_default();
        let selected_drawing_rotation_deg = selected_drawing
            .map(|(id, _, _, _)| selected_drawing_rotation_deg(&layout, id))
            .unwrap_or(0.0);
        let selected_drawing_unrotated_rect =
            selected_drawing.and_then(|(id, _, _, _)| selected_drawing_unrotated_rect(&layout, id));
        let image_crop_mode = self.state.chrome.image_crop_mode
            && selected_drawing.is_some()
            && !selected_drawing_is_shape
            && !rocx_commands::selected_drawing_is_smartart(&self.state.session)
            && !rocx_commands::selected_drawing_is_media_or_ole(&self.state.session);
        let comment_icons = if preview_gen.is_some() {
            Vec::new()
        } else {
            self.review_ui_cache
                .sync_comment_icons(&self.state.session, &layout, &geometry)
        };
        let mut tokens =
            DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), paint_options.dark_canvas);
        if paint_options.paper_color != Rgba8::WHITE {
            let eff_bg = rocx_paint_ir::adapt_paper_color_for_dark_canvas(
                paint_options.paper_color,
                paint_options.dark_canvas,
            );
            let bg_rgb =
                (u32::from(eff_bg.r) << 16) | (u32::from(eff_bg.g) << 8) | u32::from(eff_bg.b);
            tokens.paper_bg = gpui_kit::rgb(bg_rgb).into();
        }

        let top_scroll = self.scroll_handle.clone();
        let (visible_pages, tiles) = self.plan_pane_tiles(
            &planner_pages,
            &top_scroll,
            (vp_w, vp_h, zoom),
            os_scale,
            cx,
        );
        let ruler_unit = primary_ruler.as_ref().map_or_else(
            || RulerUnit::for_locale(self.state.session.locale()),
            |r| r.unit,
        );
        let suppressed_crop_rect = if image_crop_mode {
            selected_drawing.map(|(_, d_page, d_rect, _)| {
                (
                    d_page,
                    expanded_uncropped_drawing_rect(d_rect, selected_drawing_crop),
                )
            })
        } else {
            None
        };
        let active_table_id = if preview_gen.is_some()
            || is_print_preview
            || is_table_handles_suppressed(&self.state.session)
        {
            None
        } else {
            active_table_id_in_layout(
                &layout,
                self.state.session.ordered_selection().start.paragraph_id,
            )
        };
        let suppress_table_handles = preview_gen.is_some() || is_print_preview;
        let suppress_textbox_badges =
            preview_gen.is_some() || is_print_preview || is_canvas_read_only(&self.state.session);
        let inspector_highlights = if preview_gen.is_some() || is_print_preview {
            Vec::new()
        } else {
            resolve_inspector_highlights(&layout, &self.inspector_highlights)
        };
        let shared = SharedPaneFrameInputs {
            layout: &layout,
            active_page_index,
            selection_rects,
            caret_rect,
            ime_rects,
            selected_drawing,
            selected_drawing_is_shape,
            selected_drawing_is_embedded_object,
            selected_drawing_crop,
            selected_drawing_rotation_deg,
            selected_drawing_unrotated_rect,
            image_crop_mode,
            redaction_area_draw_mode,
            active_table_id,
            ruler_unit,
            comment_icons,
            suppressed_crop_rect,
            suppress_table_handles,
            suppress_textbox_badges,
            inspector_highlights,
            tokens,
            os_scale,
        };
        let top_frame = self.build_pane_canvas_frame(
            geometry.clone(),
            visible_pages,
            tiles,
            top_drag_guide,
            &shared,
        );
        self.canvas_view
            .update(cx, |cv, _| cv.sync_frame(top_frame));

        let split_bottom_geometry =
            split_bot.map(|(bot_geometry, bot_planner, bot_scroll, bot_w, bot_h)| {
                self.sync_secondary_split_frame(
                    SplitSecondaryPaneSync {
                        geometry: bot_geometry,
                        planner: bot_planner,
                        scroll: bot_scroll,
                        vp_w: bot_w,
                        vp_h: bot_h,
                        zoom,
                        os_scale,
                        is_preview: preview_gen.is_some(),
                        drag_guide: bot_drag_guide,
                        active_page_index: split_secondary_page_index,
                    },
                    &shared,
                    cx,
                )
            });

        let props = DocumentWorkspaceProps {
            geometry,
            canvas_view: self.canvas_view.clone(),
            ruler: primary_ruler,
            drag_state: self.ruler_drag,
            horizontal_ruler_bounds: Rc::clone(&self.horizontal_ruler_bounds),
            vertical_ruler_bounds: Rc::clone(&self.vertical_ruler_bounds),
            active_tab_alignment: self.ruler_tab_alignment,
            locale: self.state.session.locale(),
            read_only: is_ruler_read_only(&self.state.session),
            show_ruler,
            active_page_index,
            pane: SplitPaneFocus::Top,
            tokens,
            split_bottom_geometry,
            split_secondary_ruler,
            split_secondary_page_index,
            split_secondary_show_ruler: split_mode.is_side_by_side() && show_ruler,
            help_registry: None,
        };
        self.last_canvas_pipeline_key = Some(pipeline_key);
        self.last_workspace_props = Some(props.clone());
        self.drain_pipeline_gpu_drops(window);
        Some(props)
    }

    pub(super) fn resolve_pipeline_active_page_index(
        &mut self,
        is_print_preview: bool,
        layout: &DocumentLayout,
        base_ruler: Option<&RulerState>,
    ) -> usize {
        if is_print_preview {
            let total_pages = layout.pages.len().max(1);
            let clamped = self
                .state
                .chrome
                .print_preview
                .current_page_index
                .min(total_pages - 1);
            self.state.chrome.print_preview.current_page_index = clamped;
            clamped
        } else {
            base_ruler.map_or(0, |r| r.page_index)
        }
    }

    /// Replaces the transient canvas highlights and tooltips for the active document revision.
    pub(crate) fn set_inspector_highlights(
        &mut self,
        highlights: Vec<crate::launcher::EditionHighlightRange>,
    ) {
        self.inspector_highlights = highlights;
        self.inspector_highlights_doc_id = Some(self.state.session.document_id().clone());
        self.inspector_highlights_revision = Some(self.state.session.store().revision());
        self.inspector_highlights_generation = self.inspector_highlights_generation.wrapping_add(1);
        self.last_canvas_pipeline_key = None;
    }

    /// Clears any transient canvas highlights and invalidates the cached canvas frame.
    pub(crate) fn clear_inspector_highlights(&mut self) {
        if self.inspector_highlights.is_empty() {
            return;
        }
        self.inspector_highlights.clear();
        self.inspector_highlights_doc_id = None;
        self.inspector_highlights_revision = None;
        self.inspector_highlights_generation = self.inspector_highlights_generation.wrapping_add(1);
        self.last_canvas_pipeline_key = None;
    }
}

fn find_paragraph_box_in_blocks(
    blocks: &[rocx_layout::BlockBox],
    part_id: &str,
    paragraph_id: NodeId,
) -> Option<kurbo::Rect> {
    for block in blocks {
        match block {
            rocx_layout::BlockBox::Paragraph(p) => {
                if p.part_id.as_str() == part_id && p.paragraph_id == paragraph_id {
                    let r = p.content_rect;
                    let w = r.width().max(28.0);
                    let h = r.height().max(p.empty_line_height_pt.max(14.0));
                    return Some(kurbo::Rect::new(r.x0, r.y0, r.x0 + w, r.y0 + h));
                }
            }
            rocx_layout::BlockBox::Table(tbl) => {
                for row in tbl.rows.iter() {
                    for cell in row.cells.iter() {
                        if let Some(found) =
                            find_paragraph_box_in_blocks(&cell.blocks, part_id, paragraph_id)
                        {
                            return Some(found);
                        }
                    }
                }
            }
            rocx_layout::BlockBox::SubDocument(_) => {}
        }
    }
    None
}

fn find_paragraph_rect_on_layout(
    layout: &DocumentLayout,
    part_id: &str,
    paragraph_id: NodeId,
) -> Option<(usize, kurbo::Rect)> {
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            if let Some(rect) = find_paragraph_box_in_blocks(&col.blocks, part_id, paragraph_id) {
                return Some((page.page_index, rect));
            }
        }
        for hf in page.headers.iter().chain(page.footers.iter()) {
            if let Some(rect) = find_paragraph_box_in_blocks(&hf.blocks, part_id, paragraph_id) {
                return Some((page.page_index, rect));
            }
        }
        if let Some(rect) = find_paragraph_box_in_blocks(&page.footnotes, part_id, paragraph_id) {
            return Some((page.page_index, rect));
        }
        if let Some(rect) = find_paragraph_box_in_blocks(&page.endnotes, part_id, paragraph_id) {
            return Some((page.page_index, rect));
        }
    }
    None
}

fn push_grouped_selection_highlights(
    rects: Vec<rocx_layout::SelectionRect>,
    item: &crate::launcher::EditionHighlightRange,
    out: &mut Vec<canvas::CanvasInspectorHighlight>,
) {
    let mut grouped: BTreeMap<usize, Vec<kurbo::Rect>> = BTreeMap::new();
    for sel in rects {
        grouped.entry(sel.page_index).or_default().push(sel.rect);
    }
    let mut first = true;
    for (page_index, rects_pt) in grouped {
        out.push(canvas::CanvasInspectorHighlight {
            page_index,
            rects_pt,
            tone: item.tone.clone(),
            tooltip: item.tooltip.clone(),
            primary: item.primary && first,
        });
        first = false;
    }
}

fn fallback_page_highlight_rect(page: &rocx_layout::PageLayout) -> kurbo::Rect {
    let r = page.content_rect;
    if r.width() > 1.0 && r.height() > 1.0 && r.x0 >= 0.0 && r.y0 >= 0.0 {
        r
    } else {
        let w = page.width_pt.max(72.0);
        let h = page.height_pt.max(72.0);
        kurbo::Rect::new(8.0, 8.0, w - 8.0, h - 8.0)
    }
}

/// Resolves edition inspector highlight descriptors against the settled [`DocumentLayout`].
pub(super) fn resolve_inspector_highlights(
    layout: &DocumentLayout,
    items: &[crate::launcher::EditionHighlightRange],
) -> Vec<canvas::CanvasInspectorHighlight> {
    let mut out = Vec::new();
    for item in items {
        if let (Some(page_index), Some([x0, y0, x1, y1])) = (item.page_index, item.rect_pt()) {
            if page_index < layout.pages.len() {
                out.push(canvas::CanvasInspectorHighlight {
                    page_index,
                    rects_pt: vec![kurbo::Rect::new(x0, y0, x1.max(x0 + 6.0), y1.max(y0 + 6.0))],
                    tone: item.tone.clone(),
                    tooltip: item.tooltip.clone(),
                    primary: item.primary,
                });
            }
            continue;
        }
        if let (Some(part_str), Some(raw_node)) = (item.part_id.as_deref(), item.paragraph_id)
            && let Ok(part_id) = rocx_contracts::PartId::new(part_str)
        {
            let paragraph_id = NodeId(raw_node);
            if item.start_utf16 < item.end_utf16 {
                let start = CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id,
                    utf16_offset: item.start_utf16 as u32,
                };
                let end = CaretPosition {
                    part_id,
                    paragraph_id,
                    utf16_offset: item.end_utf16 as u32,
                };
                let rects = rocx_layout::selection_rects(layout, &start, &end);
                if !rects.is_empty() {
                    push_grouped_selection_highlights(rects, item, &mut out);
                    continue;
                }
            }
            if let Some((page_index, rect)) =
                find_paragraph_rect_on_layout(layout, part_str, paragraph_id)
            {
                out.push(canvas::CanvasInspectorHighlight {
                    page_index,
                    rects_pt: vec![rect],
                    tone: item.tone.clone(),
                    tooltip: item.tooltip.clone(),
                    primary: item.primary,
                });
                continue;
            }
        }
        if let Some(page_index) = item.page_index
            && let Some(page) = layout.pages.get(page_index)
        {
            out.push(canvas::CanvasInspectorHighlight {
                page_index,
                rects_pt: vec![fallback_page_highlight_rect(page)],
                tone: item.tone.clone(),
                tooltip: item.tooltip.clone(),
                primary: item.primary,
            });
        }
    }
    out
}
