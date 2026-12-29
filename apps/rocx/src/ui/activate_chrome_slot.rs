use super::*;

impl AppWorkspaceView {
    pub(super) fn current_workspace_split_size(&self, window: Option<&Window>) -> (f32, f32) {
        let bounds = self.workspace_split_bounds.get();
        let bw = f32::from(bounds.size.width);
        let bh = f32::from(bounds.size.height);
        if bw > 1.0 && bh > 1.0 {
            return (bw, bh);
        }
        if let Some(win) = window {
            let vp = win.viewport_size();
            return (
                f32::from(vp.width),
                (f32::from(vp.height) - 180.0).max(240.0),
            );
        }
        (DEFAULT_WINDOW_WIDTH_PX, DEFAULT_WINDOW_HEIGHT_PX - 180.0)
    }

    pub(super) fn open_workspace_panel_in_dock(&mut self, panel: ActivePanel, dock: PaneDockSide) {
        let was_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        self.state.open_panel_in_dock(panel, dock);
        self.reconcile_pane_ephemeral_ui_state(was_version);
    }

    pub(super) fn open_workspace_panel_preserving_slot(&mut self, panel: ActivePanel) {
        let was_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        self.state.open_panel_preserving_existing_slot(panel);
        self.reconcile_pane_ephemeral_ui_state(was_version);
    }

    pub(super) fn toggle_workspace_panel_in_default_dock(&mut self, panel: ActivePanel) {
        let was_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        let _ = self.state.toggle_panel_in_dock(panel, None);
        self.reconcile_pane_ephemeral_ui_state(was_version);
        let _ = self.state.sync_and_persist_settings();
    }

    pub(super) fn close_workspace_dock(&mut self, dock: PaneDockSide, cx: &mut Context<Self>) {
        let was_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        let was_table = self.state.chrome.is_panel_open(ActivePanel::TableSettings);
        let _ = self.state.close_dock(dock);
        if was_table && !self.state.chrome.is_panel_open(ActivePanel::TableSettings) {
            self.table_caret_tracker.dismissed_table_id = active_table_node_id(&self.state.session);
            self.table_caret_tracker.panel_before = None;
        }
        self.reconcile_pane_ephemeral_ui_state(was_version);
        let _ = self.state.sync_and_persist_settings();
        cx.notify();
    }

    pub(super) fn close_workspace_detached(&mut self, cx: &mut Context<Self>) {
        let was_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        let was_table = self.state.chrome.is_panel_open(ActivePanel::TableSettings);
        let _ = self.state.close_detached_pane();
        self.detached_pane_drag = None;
        if was_table && !self.state.chrome.is_panel_open(ActivePanel::TableSettings) {
            self.table_caret_tracker.dismissed_table_id = active_table_node_id(&self.state.session);
            self.table_caret_tracker.panel_before = None;
        }
        self.reconcile_pane_ephemeral_ui_state(was_version);
        let _ = self.state.sync_and_persist_settings();
        cx.notify();
    }

    pub(super) fn move_workspace_panel_to_dock(
        &mut self,
        panel: ActivePanel,
        target_dock: PaneDockSide,
        cx: &mut Context<Self>,
    ) {
        let was_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        if self.state.move_panel_to_dock(panel, target_dock) {
            self.detached_pane_drag = None;
            self.reconcile_pane_ephemeral_ui_state(was_version);
            let _ = self.state.sync_and_persist_settings();
            cx.notify();
        }
    }

    pub(super) fn detach_workspace_dock(
        &mut self,
        dock: PaneDockSide,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let was_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        let vp_size = self.current_workspace_split_size(Some(window));
        if self.state.detach_dock_panel(dock, vp_size) {
            self.dock_resize_drag = None;
            self.reconcile_pane_ephemeral_ui_state(was_version);
            let _ = self.state.sync_and_persist_settings();
            cx.notify();
        }
    }

    pub(super) fn redock_workspace_detached(&mut self, cx: &mut Context<Self>) {
        let was_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        if self.state.redock_detached_pane(None) {
            self.detached_pane_drag = None;
            self.reconcile_pane_ephemeral_ui_state(was_version);
            let _ = self.state.sync_and_persist_settings();
            cx.notify();
        }
    }

    pub(super) fn reset_workspace_dock_width(
        &mut self,
        dock: PaneDockSide,
        cx: &mut Context<Self>,
    ) {
        self.state.chrome.pane_layout.reset_dock_width(dock);
        let _ = self.state.sync_and_persist_settings();
        cx.notify();
    }

    pub(super) fn start_dock_resize_drag(
        &mut self,
        dock: PaneDockSide,
        pointer_x_px: f32,
        window: &Window,
    ) {
        let (vp_w, _) = self.current_workspace_split_size(Some(window));
        let (eff_l, eff_r) = self.state.chrome.pane_layout.effective_widths(vp_w);
        let start_width_px = match dock {
            PaneDockSide::Left => eff_l,
            PaneDockSide::Right => eff_r,
        };
        self.dock_resize_drag = Some(DockResizeDragState {
            dock,
            start_pointer_x_px: pointer_x_px,
            start_width_px,
        });
    }

    pub(super) fn update_dock_resize_drag(
        &mut self,
        pointer_x: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.dock_resize_drag else {
            return;
        };
        let is_rtl = LayoutDirection::global(cx).is_rtl();
        let delta = splitter_width_delta(
            drag.dock,
            f32::from(pointer_x) - drag.start_pointer_x_px,
            is_rtl,
        );
        let (vp_w, _) = self.current_workspace_split_size(Some(window));
        self.state
            .chrome
            .pane_layout
            .resize_dock(drag.dock, drag.start_width_px + delta, vp_w);
        cx.notify();
    }

    pub(super) fn finish_dock_resize_drag(&mut self, cx: &mut Context<Self>) {
        if self.dock_resize_drag.take().is_some() {
            let _ = self.state.sync_and_persist_settings();
            cx.notify();
        }
    }

    pub(super) fn start_detached_pane_drag(
        &mut self,
        kind: DetachedDragKind,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(detached) = self.state.chrome.pane_layout.detached else {
            return;
        };
        self.detached_pane_drag = Some(DetachedPaneDragState {
            kind,
            start_pointer_px: (f32::from(pointer.x), f32::from(pointer.y)),
            start_bounds: detached.bounds,
        });
        cx.notify();
    }

    pub(super) fn update_detached_pane_drag(
        &mut self,
        pointer: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.detached_pane_drag else {
            return;
        };
        let vp_size = self.current_workspace_split_size(Some(window));
        let Some(detached) = self.state.chrome.pane_layout.detached.as_mut() else {
            self.detached_pane_drag = None;
            return;
        };
        let dx = f32::from(pointer.x) - drag.start_pointer_px.0;
        let dy = f32::from(pointer.y) - drag.start_pointer_px.1;
        match drag.kind {
            DetachedDragKind::Move => {
                detached.bounds = DetachedWindowBounds::new(
                    drag.start_bounds.x_px + dx,
                    drag.start_bounds.y_px + dy,
                    drag.start_bounds.width_px,
                    drag.start_bounds.height_px,
                )
                .clamp_to_viewport(vp_size);
            }
            DetachedDragKind::Resize => {
                let is_rtl = LayoutDirection::global(cx).is_rtl();
                if is_rtl {
                    let next_w = (drag.start_bounds.width_px - dx).clamp(
                        crate::ui::side_panes::MIN_PANE_WIDTH_PX,
                        crate::ui::side_panes::MAX_PANE_WIDTH_PX,
                    );
                    let width_delta = next_w - drag.start_bounds.width_px;
                    detached.bounds = DetachedWindowBounds::new(
                        drag.start_bounds.x_px - width_delta,
                        drag.start_bounds.y_px,
                        next_w,
                        drag.start_bounds.height_px + dy,
                    )
                    .clamp_to_viewport(vp_size);
                } else {
                    detached.bounds = DetachedWindowBounds::new(
                        drag.start_bounds.x_px,
                        drag.start_bounds.y_px,
                        drag.start_bounds.width_px + dx,
                        drag.start_bounds.height_px + dy,
                    )
                    .clamp_to_viewport(vp_size);
                }
            }
        }
        self.state.chrome.last_detached_bounds = Some(detached.bounds);
        cx.notify();
    }

    pub(super) fn finish_detached_pane_drag(&mut self, cx: &mut Context<Self>) {
        if self.detached_pane_drag.take().is_some() {
            if let Some(det) = self.state.chrome.pane_layout.detached {
                self.state.chrome.last_detached_bounds = Some(det.bounds);
            }
            let _ = self.state.sync_and_persist_settings();
            cx.notify();
        }
    }

    pub(super) fn consume_comment_focus_requests(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.state.chrome.is_panel_open(ActivePanel::Comments) {
            self.clear_comment_focus_and_inline_state();
            return;
        }
        if self.focus_comment_composer {
            self.focus_comment_composer = false;
            self.focus_comment_thread = false;
            if let Some(ref composer) = self.comment_composer_input {
                composer.update(cx, |input, cx| input.focus(window, cx));
            }
        } else if self.focus_comment_thread {
            self.focus_comment_thread = false;
            if self.editing_comment_id.is_some()
                && let Some(ref edit_input) = self.comment_edit_input
            {
                edit_input.update(cx, |input, cx| input.focus(window, cx));
            } else if self.active_reply_comment_id.is_some()
                && let Some(ref reply_input) = self.comment_reply_input
            {
                reply_input.update(cx, |input, cx| input.focus(window, cx));
            }
        }
    }

    pub(super) fn apply_backstage_focus(
        &self,
        target: Option<BackstageFocusTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            Some(BackstageFocusTarget::WorkspaceRoot) => window.focus(&self.focus_handle, cx),
            Some(BackstageFocusTarget::Canvas) => {
                let canvas_focus = self.canvas_view.read(cx).focus_handle(cx);
                window.focus(&canvas_focus, cx);
            }
            None => {}
        }
    }

    pub(super) fn close_backstage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = set_backstage_open_state(
            &mut self.state.chrome,
            false,
            &mut self.backstage_templates_loaded,
        );
        self.apply_backstage_focus(target, window, cx);
    }

    /// Opens `ActivePanel::Comments` and requests composer input focus when comment creation is enabled.
    pub(crate) fn trigger_new_comment_composer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_chrome_slot("comment.new", None, window, cx);
    }

    /// Selects `comment_id`, opens `ActivePanel::Comments`, scrolls to its anchor, and requests thread focus.
    pub(crate) fn select_comment_and_open_pane(
        &mut self,
        comment_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.open_workspace_panel_preserving_slot(ActivePanel::Comments);
        if let Some((page_index, y_pt)) = jump_to_comment(&mut self.state.session, comment_id)
            && let Some(layout) = self.state.session.cached_layout().cloned()
        {
            self.scroll_to_page_anchor_y(&layout, page_index, y_pt);
        }
        self.focus_comment_composer = false;
        self.focus_comment_thread = self.state.chrome.active_dialog == ActiveDialog::None;
        cx.notify();
    }

    pub(super) fn execute_comment_pane_command(
        &mut self,
        req: CommandRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.state.session.execute_command(req) {
            Ok(_) => {
                self.state.chrome.clear_status_banner();
                self.invalidate_document_caches();
                window.refresh();
                cx.notify();
                true
            }
            Err(err) => {
                self.state.chrome.set_status_banner(
                    crate::state::StatusBannerKind::Error,
                    localized_command_error(self.state.session.locale(), &err),
                );
                cx.notify();
                false
            }
        }
    }

    pub(super) fn submit_new_comment_from_pane(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if text.trim().is_empty() {
            self.state.chrome.set_status_banner(
                crate::state::StatusBannerKind::Error,
                catalog(self.state.session.locale()).translate("comments.editEmpty"),
            );
            cx.notify();
            return;
        }
        let Ok(req) = create_comment_command(&text) else {
            return;
        };
        if self.execute_comment_pane_command(req, window, cx) {
            if let Some(ref input) = self.comment_composer_input {
                input.update(cx, |inp, cx| inp.set_value(String::new(), window, cx));
            }
            self.scroll_to_caret_after_navigation();
        }
    }

    pub(super) fn start_reply_from_pane(
        &mut self,
        comment_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing_comment_id = None;
        self.active_reply_comment_id = Some(comment_id);
        let (_, reply_input, _) = self.ensure_comment_inputs(window, cx);
        reply_input.update(cx, |inp, cx| {
            inp.set_value(String::new(), window, cx);
            inp.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn submit_reply_from_pane(
        &mut self,
        parent_comment_id: String,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if text.trim().is_empty() {
            self.state.chrome.set_status_banner(
                crate::state::StatusBannerKind::Error,
                catalog(self.state.session.locale()).translate("comments.editEmpty"),
            );
            cx.notify();
            return;
        }
        let Ok(req) = reply_comment_command(&parent_comment_id, &text) else {
            return;
        };
        if self.execute_comment_pane_command(req, window, cx) {
            self.active_reply_comment_id = None;
            if let Some(ref input) = self.comment_reply_input {
                input.update(cx, |inp, cx| inp.set_value(String::new(), window, cx));
            }
        }
    }

    pub(super) fn start_edit_from_pane(
        &mut self,
        comment_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial_text =
            find_cached_comment_text(self.review_ui_cache.comment_threads(), &comment_id);
        self.active_reply_comment_id = None;
        self.editing_comment_id = Some(comment_id);
        let (_, _, edit_input) = self.ensure_comment_inputs(window, cx);
        edit_input.update(cx, |inp, cx| {
            inp.set_value(initial_text, window, cx);
            inp.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn submit_edit_from_pane(
        &mut self,
        comment_id: String,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if text.trim().is_empty() {
            self.state.chrome.set_status_banner(
                crate::state::StatusBannerKind::Error,
                catalog(self.state.session.locale()).translate("comments.editEmpty"),
            );
            cx.notify();
            return;
        }
        let Ok(req) = edit_comment_command(&comment_id, &text) else {
            return;
        };
        if self.execute_comment_pane_command(req, window, cx) {
            self.editing_comment_id = None;
            if let Some(ref input) = self.comment_edit_input {
                input.update(cx, |inp, cx| inp.set_value(String::new(), window, cx));
            }
        }
    }

    pub(super) fn cancel_inline_comment_from_pane(&mut self, cx: &mut Context<Self>) {
        self.active_reply_comment_id = None;
        self.editing_comment_id = None;
        cx.notify();
    }

    pub(super) fn toggle_resolve_comment_from_pane(
        &mut self,
        comment_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_done = self
            .review_ui_cache
            .comments_model()
            .threads
            .iter()
            .find(|t| t.comment_id == comment_id)
            .is_some_and(|t| t.done);
        let Ok(req) = resolve_comment_command(&comment_id, !is_done) else {
            return;
        };
        let _ = self.execute_comment_pane_command(req, window, cx);
    }

    /// Selects `comment_id`, opens the Comments side pane, and switches its card into inline edit mode.
    pub(crate) fn open_and_edit_comment(
        &mut self,
        comment_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_comment_and_open_pane(comment_id, cx);
        let layout = self.state.session.cached_layout().cloned();
        let _ = self
            .review_ui_cache
            .sync_with_layout(&self.state.session, layout.as_ref());
        self.start_edit_from_pane(comment_id.to_owned(), window, cx);
    }

    pub(crate) fn delete_comment_from_pane(
        &mut self,
        comment_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(req) = delete_comment_command(&comment_id) else {
            return;
        };
        if self.execute_comment_pane_command(req, window, cx) {
            if self.active_reply_comment_id.as_deref() == Some(comment_id.as_str()) {
                self.active_reply_comment_id = None;
            }
            if self.editing_comment_id.as_deref() == Some(comment_id.as_str()) {
                self.editing_comment_id = None;
            }
        }
    }

    pub(super) fn jump_to_comment_from_pane(
        &mut self,
        comment_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((page_index, y_pt)) = jump_to_comment(&mut self.state.session, &comment_id)
            && let Some(layout) = self.state.session.cached_layout().cloned()
        {
            self.scroll_to_page_anchor_y(&layout, page_index, y_pt);
        }
        window.refresh();
        cx.notify();
    }

    pub(super) fn jump_to_change_from_pane(
        &mut self,
        group_id: RevisionChangeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((page_index, y_pt)) = jump_to_change_group(&mut self.state.session, group_id)
            && let Some(layout) = self.state.session.cached_layout().cloned()
        {
            self.scroll_to_page_anchor_y(&layout, page_index, y_pt);
        }
        window.refresh();
        cx.notify();
    }

    /// Dispatches a Ribbon/StatusBar/Classic/Pane slot through `HostChromeRouter` with host callbacks.
    pub(crate) fn activate_chrome_slot(
        &mut self,
        slot_id: &'static str,
        value: Option<Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_live_preview(cx);
        self.dismiss_keyboard_chrome_mode(window, cx);
        self.state.chrome.ribbon_flyout_tab = None;
        if self.try_handle_immediate_chrome_slot(slot_id, &value, window, cx) {
            return;
        }
        let Ok(prepared_value) = self.prepare_slot_value(slot_id, value, window, cx) else {
            cx.notify();
            return;
        };
        if slot_id == "master.insertSubDocument"
            && prepared_value
                .as_ref()
                .is_none_or(|v| v.get("targetPath").is_none())
        {
            if let Some(after_id) = prepared_value
                .as_ref()
                .and_then(|v| v.get("insertAfterBlockId"))
                .and_then(Value::as_u64)
                .map(NodeId)
            {
                self.dialog_host.master_document.insert_after_block_id = Some(after_id);
            } else {
                self.dialog_host
                    .master_document
                    .capture_insert_anchor_from_session(&self.state.session);
            }
        }

        let is_zoom = crate::ui::canvas::is_zoom_chrome_slot(slot_id);
        let zoom_before = self.state.session.zoom();
        let zoom_anchors = if is_zoom {
            self.capture_zoom_anchors()
        } else {
            (None, None)
        };
        let prepared_for_feedback = prepared_value.clone();
        let preload_style_id = Self::extract_preload_style_id(slot_id, prepared_value.as_ref());
        let mut callbacks = WindowChromeCallbacks::default();
        let res = HostChromeRouter::activate_slot(
            &mut self.state,
            slot_id,
            prepared_value,
            &mut callbacks,
        );
        self.state.chrome.chrome_mode = self.state.session.chrome_mode();
        if matches!(res, ChromeActivationResult::Executed { .. })
            && crate::state::ToolbarColorFeedback::is_color_slot(slot_id)
            && let Some(ref val) = prepared_for_feedback
        {
            self.state
                .chrome
                .toolbar_color_feedback
                .record_user_pick(slot_id, val);
        }

        let should_invalidate = apply_comment_slot_activation(
            &mut self.state,
            slot_id,
            &res,
            &mut self.focus_comment_composer,
            &mut self.focus_comment_thread,
        );
        self.sync_panels_after_chrome_slot(slot_id, callbacks.host_actions, window, cx);
        if self.state.close_confirmed {
            return;
        }
        self.open_dialog_from_chrome_result(&res, preload_style_id, window, cx);
        self.finalize_chrome_activation(slot_id, &res, should_invalidate, window, cx);
        if is_zoom && (self.state.session.zoom() - zoom_before).abs() > f64::EPSILON {
            self.restore_zoom_anchors(zoom_anchors);
        }
        cx.notify();
    }

    fn resolve_scroll_viewport_metrics(
        handle: &ScrollHandle,
    ) -> Option<((f64, f64), (f64, f64), (f64, f64))> {
        let bounds = handle.bounds();
        let raw_w = f64::from(f32::from(bounds.size.width));
        let raw_h = f64::from(f32::from(bounds.size.height));
        if !raw_w.is_finite() || !raw_h.is_finite() || raw_w <= 1.0 || raw_h <= 1.0 {
            return None;
        }
        let origin = (
            f64::from(f32::from(bounds.origin.x)),
            f64::from(f32::from(bounds.origin.y)),
        );
        let vp_size = external_drop_overlay::subtract_scrollbar_dimensions(raw_w, raw_h);
        let offset = handle.offset();
        let scroll_offset = (
            f64::from(f32::from(offset.x)),
            f64::from(f32::from(offset.y)),
        );
        Some((origin, scroll_offset, vp_size))
    }

    /// Captures viewport-center zoom anchors for the primary pane (and split pane if active).
    pub(crate) fn capture_zoom_anchors(
        &mut self,
    ) -> (
        Option<crate::ui::canvas::ZoomCenterAnchor>,
        Option<crate::ui::canvas::ZoomCenterAnchor>,
    ) {
        let _ = self.state.session.ensure_layout();
        let Some(layout) = self.state.session.cached_layout().cloned() else {
            return (None, None);
        };
        let zoom = self.state.session.zoom();
        let scale = self.last_os_scale;
        let config = self.viewport_layout_config();
        let primary = Self::resolve_scroll_viewport_metrics(&self.scroll_handle).and_then(
            |(origin, scroll_offset, vp_size)| {
                let geom = DocumentViewportGeometry::from_layout_with_config(
                    &layout, vp_size.0, zoom, scale, config,
                );
                crate::ui::canvas::capture_viewport_center_anchor(
                    &geom,
                    origin,
                    scroll_offset,
                    vp_size,
                )
            },
        );
        let secondary = if is_split_view_rendered(&self.state.session) {
            Self::resolve_scroll_viewport_metrics(&self.split_scroll_handle).and_then(
                |(origin, scroll_offset, vp_size)| {
                    let geom = DocumentViewportGeometry::from_layout_with_config(
                        &layout, vp_size.0, zoom, scale, config,
                    );
                    crate::ui::canvas::capture_viewport_center_anchor(
                        &geom,
                        origin,
                        scroll_offset,
                        vp_size,
                    )
                },
            )
        } else {
            None
        };
        (primary, secondary)
    }

    /// Restores scroll offsets after a zoom change so captured viewport centers stay stationary.
    pub(crate) fn restore_zoom_anchors(
        &mut self,
        anchors: (
            Option<crate::ui::canvas::ZoomCenterAnchor>,
            Option<crate::ui::canvas::ZoomCenterAnchor>,
        ),
    ) {
        if anchors.0.is_none() && anchors.1.is_none() {
            return;
        }
        let _ = self.state.session.ensure_layout();
        let Some(layout) = self.state.session.cached_layout().cloned() else {
            return;
        };
        let zoom = self.state.session.zoom();
        let scale = self.last_os_scale;
        let config = self.viewport_layout_config();
        if let Some(anchor) = anchors.0
            && let Some((_, _, vp_size)) =
                Self::resolve_scroll_viewport_metrics(&self.scroll_handle)
        {
            let geom = DocumentViewportGeometry::from_layout_with_config(
                &layout, vp_size.0, zoom, scale, config,
            );
            let (sx, sy) = crate::ui::canvas::solve_centered_scroll_offset(&geom, &anchor, vp_size);
            self.scroll_handle
                .set_offset(point(px(-(sx as f32)), px(-(sy as f32))));
        }
        if let Some(anchor) = anchors.1
            && is_split_view_rendered(&self.state.session)
            && let Some((_, _, vp_size)) =
                Self::resolve_scroll_viewport_metrics(&self.split_scroll_handle)
        {
            let geom = DocumentViewportGeometry::from_layout_with_config(
                &layout, vp_size.0, zoom, scale, config,
            );
            let (sx, sy) = crate::ui::canvas::solve_centered_scroll_offset(&geom, &anchor, vp_size);
            self.split_scroll_handle
                .set_offset(point(px(-(sx as f32)), px(-(sy as f32))));
        }
    }

    pub(super) fn try_handle_immediate_chrome_slot(
        &mut self,
        slot_id: &'static str,
        value: &Option<Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match slot_id {
            "file.new" => {
                self.close_backstage(window, cx);
                self.trigger_new_blank(window, cx);
                true
            }
            "file.save" => {
                self.close_backstage(window, cx);
                self.trigger_save(window, cx);
                true
            }
            "review.redact" => {
                self.toggle_workspace_panel_in_default_dock(ActivePanel::Redaction);
                let is_open = self.state.chrome.is_panel_open(ActivePanel::Redaction);
                self.state.session.set_redaction_pane_open(is_open);
                if is_open {
                    crate::ui::redaction_pane::ensure_redaction_pane_inputs(self, window, cx);
                }
                cx.notify();
                true
            }
            "review.redactArea" => {
                let can_draw = !is_canvas_read_only(&self.state.session)
                    && !matches!(
                        self.state.session.view_mode(),
                        DocumentViewMode::Outline | DocumentViewMode::PrintPreview
                    );
                if can_draw {
                    let next = !self.state.chrome.redaction_area_draw_mode;
                    self.state.chrome.redaction_area_draw_mode = next;
                    if next {
                        self.state.chrome.image_crop_mode = false;
                    }
                    cx.notify();
                }
                true
            }
            "review.redactPreview" => {
                let next = !self.state.chrome.show_redaction_preview;
                self.state.chrome.show_redaction_preview = next;
                self.dialog_host.redaction.show_preview = next;
                cx.notify();
                true
            }
            "review.redactExportPdf" => {
                self.open_native_redacted_pdf_dialog(window, cx);
                true
            }
            "review.redactSelection" => {
                let cmd = self.dialog_host.redaction.build_mark_selection_command();
                self.state.chrome.show_redaction_preview = true;
                self.dialog_host.redaction.show_preview = true;
                crate::ui::dialogs::privacy_dialogs::execute_redact_command(self, cmd, None, cx);
                true
            }
            "zotero.togglePane" => {
                self.toggle_workspace_panel_in_default_dock(ActivePanel::Zotero);
                if self.state.chrome.is_panel_open(ActivePanel::Zotero) {
                    crate::zotero_bridge::sync_zotero_document_state(self);
                    let q = self.dialog_host.zotero.search_query.clone();
                    let grp = self.dialog_host.zotero.selected_group_id.clone();
                    let col = self.dialog_host.zotero.selected_collection_key.clone();
                    crate::zotero_bridge::trigger_zotero_connection_probe(self, None, cx);
                    crate::zotero_bridge::trigger_zotero_collections_and_groups_load(
                        self,
                        grp.clone(),
                        cx,
                    );
                    crate::zotero_bridge::trigger_zotero_search(self, q, col, grp, cx);
                }
                cx.notify();
                true
            }
            "zotero.refresh" => {
                crate::zotero_bridge::trigger_zotero_document_refresh(self, false, cx);
                true
            }
            "zotero.addEditCitation" => {
                self.dialog_host.zotero.reset_citation_draft();
                let ordered = self.state.session.ordered_selection();
                let pkg = self.state.session.package();
                let found = match self.state.session.selection().story() {
                    rocx_store::StoryScope::Body => rocx_store::find_zotero_citation_at_cursor(
                        pkg.main_part(),
                        self.state.session.store().body().index(),
                        ordered.start.paragraph_id,
                        usize::try_from(ordered.start.utf16_offset).unwrap_or(0),
                    ),
                    _ => None,
                };
                if let Some((bid, cluster)) = found {
                    self.dialog_host.zotero.editing_begin_fld_char_id = Some(bid);
                    self.dialog_host.zotero.cluster_items = cluster.citation_items;
                    self.dialog_host.zotero.selected_chip_index =
                        (!self.dialog_host.zotero.cluster_items.is_empty()).then_some(0);
                }
                self.open_dialog_for_kind(ActiveDialog::ZoteroCitation, window, cx);
                cx.notify();
                true
            }
            "image.cropApply" | "image.cropCancel" => {
                self.state.chrome.image_crop_mode = false;
                cx.notify();
                true
            }
            "image.crop" => {
                let open_dialog = value
                    .as_ref()
                    .and_then(|v| v.get("dialog").and_then(Value::as_bool))
                    == Some(true);
                if open_dialog && can_toggle_image_crop_mode(&self.state.session) {
                    self.state.chrome.image_crop_mode = false;
                    self.open_dialog_for_kind(ActiveDialog::ImageCrop, window, cx);
                    cx.notify();
                    return true;
                }
                if value.is_none() && can_toggle_image_crop_mode(&self.state.session) {
                    self.state.chrome.image_crop_mode = !self.state.chrome.image_crop_mode;
                    cx.notify();
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    pub(super) fn sync_panels_after_chrome_slot(
        &mut self,
        slot_id: &'static str,
        host_actions: Vec<HostRequestedAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.state.chrome.is_panel_open(ActivePanel::Comments) {
            self.active_reply_comment_id = None;
            self.editing_comment_id = None;
        }
        if slot_id == "version.history"
            && self.state.chrome.is_panel_open(ActivePanel::VersionHistory)
        {
            self.bump_version_history_epoch();
        } else if !self.state.chrome.is_panel_open(ActivePanel::VersionHistory) {
            self.clear_version_pane_inline_state();
        }
        for action in host_actions {
            self.trigger_host_action(action, window, cx);
        }
    }

    pub(super) fn open_dialog_from_chrome_result(
        &mut self,
        res: &ChromeActivationResult,
        preload_style_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let ChromeActivationResult::DialogOpened {
            slot_id: opened_slot,
            dialog,
        } = *res
        {
            self.pending_dialog_style_id = preload_style_id;
            if dialog == ActiveDialog::Equation {
                self.dialog_host.pending_equation_id = None;
                self.dialog_host.pending_equation_slot = Some(opened_slot);
            }
            if dialog == ActiveDialog::InsertMediaOle {
                self.dialog_host.pending_media_ole_tab = match opened_slot {
                    "insert.media" => Some(dialogs::formatting_dialogs::MediaOleTab::Media),
                    _ => Some(dialogs::formatting_dialogs::MediaOleTab::Ole),
                };
            }
            if dialog == ActiveDialog::ContentControl {
                self.dialog_host.pending_content_control_insert =
                    opened_slot == "insert.contentControl";
            }
            if dialog == ActiveDialog::Settings {
                self.dialog_host.pending_settings_tab = (opened_slot == "tools.dictionaries")
                    .then_some(dialogs::shell_dialogs::SettingsTab::Proofing);
                if opened_slot == "tools.dictionaries"
                    && self.dialog_host.mounted_dialog == ActiveDialog::Settings
                {
                    self.dialog_host.mounted_dialog = ActiveDialog::None;
                }
            }
            self.open_dialog_for_kind(dialog, window, cx);
        }
    }

    pub(super) fn finalize_chrome_activation(
        &mut self,
        slot_id: &'static str,
        res: &ChromeActivationResult,
        should_invalidate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if (slot_id.starts_with("file.")
            && !matches!(slot_id, "file.updateAttachedTemplate" | "file.exit"))
            || slot_id == "app.settings"
        {
            self.close_backstage(window, cx);
        }
        self.finalize_slot_side_effects(slot_id, res, window, cx);
        if matches!(
            res,
            ChromeActivationResult::Executed { .. }
                | ChromeActivationResult::HostViewToggled { .. }
        ) {
            self.announce_toggle_slot_state(slot_id);
        }
        if should_invalidate || self.state.session.cached_layout().is_none() {
            self.invalidate_document_caches();
        }
        if should_scroll_after_navigation_slot(slot_id)
            && matches!(res, ChromeActivationResult::Executed { .. })
        {
            self.scroll_to_caret_after_navigation();
        } else if matches!(
            slot_id,
            "view.singlePage"
                | "view.multiPage"
                | "view.bookView"
                | "view.hideWhitespace"
                | "view.printLayout"
                | "view.webLayout"
                | "view.draftView"
        ) && matches!(res, ChromeActivationResult::Executed { .. })
        {
            self.ensure_caret_visible();
        }
    }
}
