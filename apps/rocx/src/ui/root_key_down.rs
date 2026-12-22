use super::*;

impl AppWorkspaceView {
    pub(super) fn current_canvas_scroll_pair(&self) -> (f32, f32) {
        let active_scroll = if is_split_view_rendered(&self.state.session)
            && self.state.chrome.active_split_pane == SplitPaneFocus::Bottom
        {
            self.split_scroll_handle.offset()
        } else {
            self.scroll_handle.offset()
        };
        (f32::from(active_scroll.x), f32::from(active_scroll.y))
    }

    pub(super) fn sync_mini_toolbar_after_pipeline(&mut self, window: &Window, cx: &App) {
        let cur_scroll = self.current_canvas_scroll_pair();
        if (cur_scroll.0 - self.last_mini_scroll_offset.0).abs() > 0.5
            || (cur_scroll.1 - self.last_mini_scroll_offset.1).abs() > 0.5
        {
            self.last_mini_scroll_offset = cur_scroll;
            self.mini_toolbar.on_scroll();
            self.pending_mini_toolbar_show = false;
        }
        self.mini_toolbar
            .sync_context(&self.state.session, &self.state.chrome);
        if !self.pending_mini_toolbar_show {
            return;
        }
        self.pending_mini_toolbar_show = false;
        let area = self.canvas_area_bounds.get();
        let vp_size = if area.size.width > px(0.0) && area.size.height > px(0.0) {
            size(f32::from(area.size.width), f32::from(area.size.height))
        } else {
            let win_vp = window.viewport_size();
            size(f32::from(win_vp.width), f32::from(win_vp.height))
        };
        let active_canvas = if is_split_view_rendered(&self.state.session)
            && self.state.chrome.active_split_pane == SplitPaneFocus::Bottom
        {
            &self.split_canvas_view
        } else {
            &self.canvas_view
        };
        let sel_rect = if let Some(win_bounds) = active_canvas.read(cx).selection_window_bounds() {
            Bounds {
                origin: point(
                    f32::from(win_bounds.origin.x - area.origin.x),
                    f32::from(win_bounds.origin.y - area.origin.y),
                ),
                size: size(
                    f32::from(win_bounds.size.width),
                    f32::from(win_bounds.size.height),
                ),
            }
        } else {
            Bounds {
                origin: point(vp_size.width * 0.5, vp_size.height * 0.4),
                size: size(80.0, 18.0),
            }
        };
        self.mini_toolbar.show_for_selection(
            &self.state.session,
            &self.state.chrome,
            sel_rect,
            vp_size,
            MINI_TOOLBAR_SIZE_PX,
        );
    }

    pub(super) fn sync_window_fullscreen_edge(&mut self, window: &mut Window) {
        let desired = self.state.session.full_screen();
        if self.last_synced_full_screen != desired {
            self.last_synced_full_screen = desired;
            if window.is_fullscreen() != desired {
                window.toggle_fullscreen();
            }
        }
    }

    pub(super) fn is_keyboard_chrome_overlay_suppressed(&self) -> bool {
        self.state.session.ime().is_active()
            || self.state.chrome.start_screen.visible
            || self.state.chrome.document_library.visible
            || self.state.chrome.active_dialog != ActiveDialog::None
            || self.async_file_dialog_active
            || self.state.chrome.backstage_open
            || matches!(
                self.state.session.view_mode(),
                DocumentViewMode::PrintPreview | DocumentViewMode::ReadMode
            )
    }

    pub(crate) fn dismiss_keyboard_chrome_mode(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mut changed = self.alt_tracker.is_clean_alt_held();
        self.alt_tracker.on_pointer_down();
        if self.keytips.reset() {
            changed = true;
        }
        if self.classic_menu.open_popup.is_none()
            && (self.classic_menu.bar.focused_menu.is_some()
                || self.classic_menu.live_focused_trigger(window).is_some())
        {
            let had_trigger_focus = self.classic_menu.live_focused_trigger(window).is_some();
            self.classic_menu.clear_popup();
            if had_trigger_focus
                && self.dialog_host.workspace_window_handle == Some(window.window_handle())
            {
                let target = if dialogs::dialog_close_returns_to_workspace_root(&self.state.chrome)
                {
                    self.focus_handle.clone()
                } else {
                    self.canvas_view.read(cx).focus_handle(cx)
                };
                window.focus(&target, cx);
            }
            changed = true;
        }
        changed
    }

    pub(super) fn handle_root_modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let suppressed = !window.is_window_active()
            || self.is_keyboard_chrome_overlay_suppressed()
            || self.classic_menu.bar.active_menu.is_some();
        let prev_held = self.alt_tracker.is_clean_alt_held();
        let tr = self.alt_tracker.on_modifiers_changed(
            &event.modifiers,
            current_key_platform(),
            suppressed,
        );
        if tr.lone_alt_released {
            self.handle_lone_alt_release(window, cx);
        } else if prev_held != tr.alt_held {
            cx.notify();
        }
    }

    pub(super) fn handle_root_key_up(
        &mut self,
        event: &KeyUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let suppressed = !window.is_window_active()
            || self.is_keyboard_chrome_overlay_suppressed()
            || self.classic_menu.bar.active_menu.is_some();
        if self.alt_tracker.on_key_up(&event.keystroke.key, suppressed) {
            self.handle_lone_alt_release(window, cx);
        }
    }

    pub(super) fn handle_lone_alt_release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_keyboard_chrome_overlay_suppressed() {
            return;
        }
        if self.state.chrome.chrome_mode == ChromeMode::ModernRibbon {
            let active = self.keytips.toggle_top_bar();
            if !active && self.state.chrome.ribbon_collapsed {
                self.state.chrome.ribbon_flyout_tab = None;
            }
            cx.notify();
            return;
        }
        self.sync_classic_menu_count();
        self.classic_menu.sync_live_focus_in_window(window);
        let rtl = LayoutDirection::global(cx).is_rtl();
        let outcome = self.classic_menu.bar.handle_key("f10", rtl);
        self.apply_menu_bar_nav(outcome, window, cx);
        cx.notify();
    }

    pub(super) fn try_handle_active_keytips_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.keytips.active {
            return false;
        }
        let mods = &event.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform {
            return false;
        }
        let visible_tab_ids = HostChromeRouter::visible_ribbon_tab_ids_for_chrome(
            &self.state.session,
            &self.state.chrome,
        );
        let outcome = keytips::resolve_keytip_step_for_visibility(
            &mut self.keytips,
            &event.keystroke.key,
            &self.state.chrome.qat_slots,
            &visible_tab_ids,
            &self.state.chrome.feature_visibility,
        );
        self.apply_keytip_outcome(outcome, &event.keystroke.key, window, cx)
    }

    pub(super) fn apply_keytip_outcome(
        &mut self,
        outcome: KeyTipStepOutcome,
        raw_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match outcome {
            KeyTipStepOutcome::SelectTab(tab_id) => {
                self.select_ribbon_tab(tab_id, window, cx);
                update_collapsed_flyout_after_keytip(
                    &mut self.state.chrome,
                    &self.keytips,
                    &outcome,
                );
            }
            KeyTipStepOutcome::ActivateSlot(slot_id) => {
                update_collapsed_flyout_after_keytip(
                    &mut self.state.chrome,
                    &self.keytips,
                    &outcome,
                );
                self.activate_chrome_slot(slot_id, None, window, cx);
            }
            KeyTipStepOutcome::SteppedBack
            | KeyTipStepOutcome::Buffering
            | KeyTipStepOutcome::Exited => {
                update_collapsed_flyout_after_keytip(
                    &mut self.state.chrome,
                    &self.keytips,
                    &outcome,
                );
                cx.notify();
            }
            KeyTipStepOutcome::NoMatch => {
                if raw_key.trim().len() != 1 {
                    return false;
                }
            }
        }
        cx.stop_propagation();
        window.prevent_default();
        true
    }

    pub(super) fn try_handle_classic_mnemonic_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.state.chrome.chrome_mode != ChromeMode::ClassicMenus
            || self.is_keyboard_chrome_overlay_suppressed()
        {
            return false;
        }
        let mods = &event.keystroke.modifiers;
        let alt_combo = mods.alt && !mods.control && !mods.platform;
        let focused_bar_plain = self.classic_menu.bar.focused_menu.is_some()
            && self.classic_menu.bar.active_menu.is_none()
            && !mods.control
            && !mods.alt
            && !mods.platform;
        if !alt_combo && !focused_bar_plain {
            return false;
        }
        if alt_combo
            && resolve_root_workspace_shortcut_slot_with_keymap(
                &self.state.chrome,
                &event.keystroke,
                current_key_platform(),
                &self.state.settings.custom_shortcuts,
            )
            .is_some()
        {
            return false;
        }
        let Some(ch) = single_ascii_letter(&event.keystroke.key) else {
            return false;
        };
        let menus = HostChromeRouter::visible_classic_menu_headers_for_chrome(
            &self.state.session,
            &self.state.chrome,
        );
        let menu_ids: Vec<&str> = menus.iter().map(|m| m.id).collect();
        let Some(idx) = classic_menu_index_for_mnemonic(&menu_ids, ch) else {
            return false;
        };
        self.alt_tracker.cancel();
        self.open_classic_menu_at(idx, window, cx);
        cx.stop_propagation();
        window.prevent_default();
        true
    }

    pub(super) fn current_focus_region(&self, window: &Window, cx: &App) -> WorkspaceFocusRegion {
        if self.chrome_focus_handle.contains_focused(window, cx)
            || self
                .classic_menu
                .bar_focus_handle
                .contains_focused(window, cx)
            || self.classic_menu.live_focused_trigger(window).is_some()
        {
            return WorkspaceFocusRegion::Chrome;
        }
        if self.left_pane_focus_handle.contains_focused(window, cx) {
            return WorkspaceFocusRegion::LeftPane;
        }
        if self.right_pane_focus_handle.contains_focused(window, cx) {
            return WorkspaceFocusRegion::RightPane;
        }
        if self.status_bar_focus_handle.contains_focused(window, cx) {
            return WorkspaceFocusRegion::StatusBar;
        }
        WorkspaceFocusRegion::Canvas
    }

    pub(super) fn focus_workspace_region(
        &mut self,
        region: WorkspaceFocusRegion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match region {
            WorkspaceFocusRegion::Chrome => {
                let is_classic = self.state.chrome.chrome_mode == ChromeMode::ClassicMenus
                    && !self.state.chrome.backstage_open
                    && !matches!(
                        self.state.session.view_mode(),
                        DocumentViewMode::PrintPreview | DocumentViewMode::ReadMode
                    );
                if is_classic && let Some(first) = self.classic_menu.trigger_focus_handles.first() {
                    window.focus(first, cx);
                    self.classic_menu.sync_live_focus_in_window(window);
                } else {
                    window.focus(&self.chrome_focus_handle, cx);
                }
            }
            WorkspaceFocusRegion::LeftPane => window.focus(&self.left_pane_focus_handle, cx),
            WorkspaceFocusRegion::Canvas => {
                let canvas_focus = if is_split_view_rendered(&self.state.session)
                    && self.state.chrome.active_split_pane == SplitPaneFocus::Bottom
                {
                    self.split_canvas_view.read(cx).focus_handle(cx)
                } else {
                    self.canvas_view.read(cx).focus_handle(cx)
                };
                window.focus(&canvas_focus, cx);
            }
            WorkspaceFocusRegion::RightPane => window.focus(&self.right_pane_focus_handle, cx),
            WorkspaceFocusRegion::StatusBar => window.focus(&self.status_bar_focus_handle, cx),
        }
        let msg = workspace_landmark_announcement(self.state.session.locale(), region);
        self.a11y_announcer.announce(A11yLivePriority::Polite, msg);
    }

    pub(super) fn try_handle_f6_landmark_traversal(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mods = &event.keystroke.modifiers;
        if !event.keystroke.key.eq_ignore_ascii_case("f6")
            || mods.control
            || mods.alt
            || mods.platform
        {
            return false;
        }
        let avail = WorkspaceRegionAvailability::from_chrome(&self.state.chrome);
        let cur = self.current_focus_region(window, cx);
        let next = cycle_workspace_region(cur, mods.shift, avail);
        if !avail.is_available(next) {
            return false;
        }
        self.classic_menu.clear_popup();
        self.keytips.reset();
        self.focus_workspace_region(next, window, cx);
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
        true
    }

    pub(super) fn help_registry_if_active(&self) -> Option<HelpHitRegistry> {
        self.help_pick
            .active
            .then(|| self.help_hit_registry.clone())
    }

    pub(super) fn maybe_help_pick_overlay(
        &self,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if !self.help_pick.active {
            return None;
        }
        let weak_move = cx.entity().downgrade();
        let weak_down = cx.entity().downgrade();
        Some(render_help_pick_overlay(
            &HelpPickOverlayProps {
                state: &self.help_pick,
                locale: self.state.session.locale(),
                viewport_size: window.viewport_size(),
                on_mouse_move: Rc::new(move |pos, app| {
                    let _ = weak_move.update(app, |view, cx| {
                        view.help_pick.update_pointer(pos, &view.help_hit_registry);
                        cx.notify();
                    });
                }),
                on_mouse_down: Rc::new(move |button, pos, app| {
                    let _ = weak_down.update(app, |view, cx| {
                        let locale = view.state.session.locale();
                        match view.help_pick.handle_mouse_down(
                            button,
                            pos,
                            &view.help_hit_registry,
                            locale,
                        ) {
                            HelpPickClickOutcome::OpenUrl(url) => cx.open_url(&url),
                            HelpPickClickOutcome::Cancelled => {}
                        }
                        cx.notify();
                    });
                }),
            },
            cx,
        ))
    }

    pub(super) fn handle_root_capture_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.alt_tracker.on_key_down(&event.keystroke.key);
        if self.state.session.ime().is_active()
            || self.state.chrome.active_dialog != ActiveDialog::None
        {
            return;
        }
        let bare_f1 = event.keystroke.key.eq_ignore_ascii_case("f1")
            && !event.keystroke.modifiers.shift
            && !event.keystroke.modifiers.control
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.platform;
        if self.help_pick.active {
            if is_escape_key(&event.keystroke.key) || bare_f1 {
                self.help_pick.cancel();
                cx.stop_propagation();
                window.prevent_default();
                cx.notify();
            }
            return;
        }
        if bare_f1 {
            self.classic_menu.clear_popup();
            self.keytips.reset();
            self.help_pick.enter(window.mouse_position());
            let hint = catalog(self.state.session.locale()).translate("help.pickModeHint");
            self.a11y_announcer.announce(A11yLivePriority::Polite, hint);
            cx.stop_propagation();
            window.prevent_default();
            cx.notify();
            return;
        }
        if self.state.chrome.start_screen.visible || self.state.chrome.document_library.visible {
            return;
        }
        if self.try_handle_active_keytips_key(event, window, cx) {
            return;
        }
        if self.try_handle_f6_landmark_traversal(event, window, cx) {
            return;
        }
        let _ = self.try_handle_classic_mnemonic_key(event, window, cx);
    }

    pub(super) fn handle_root_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if is_escape_key(&event.keystroke.key) {
            if self.toolbar_drag.take().is_some()
                || self.classic_toolbar_drag.take().is_some()
            {
                cx.stop_propagation();
                window.prevent_default();
                cx.notify();
                return;
            }
            if self.external_drag_active {
                self.external_drag_active = false;
                let _ = cx.stop_active_drag(window);
                cx.stop_propagation();
                window.prevent_default();
                cx.notify();
                return;
            }
            if self.live_preview_ctrl.state.is_active()
                || self.live_preview_ctrl.pending_target.is_some()
            {
                self.clear_live_preview(cx);
                cx.stop_propagation();
                return;
            }
            if self.mini_toolbar.on_escape() {
                cx.stop_propagation();
                window.prevent_default();
                cx.notify();
                return;
            }
            self.classic_menu.sync_live_focus_in_window(window);
            if self.classic_menu.bar.focused_or_active_index().is_some() {
                self.close_classic_menu_to_canvas(window, cx);
                return;
            }
            if self.state.chrome.active_dialog == ActiveDialog::None
                && !self.inspector_highlights.is_empty()
            {
                self.clear_inspector_highlights();
                cx.stop_propagation();
                window.prevent_default();
                cx.notify();
                return;
            }
            let (changed, focus_target) =
                handle_workspace_escape_with_focus(&mut self.state, &mut self.nav_tab);
            if changed {
                self.sync_active_dialog_to_window(window, cx);
                self.apply_backstage_focus(focus_target, window, cx);
                self.sync_window_fullscreen_edge(window);
                let _ = self.state.sync_and_persist_settings();
                cx.notify();
            }
            return;
        }
        if self.try_handle_document_library_key_down(event, window, cx) {
            return;
        }
        if let Some(slot_id) = resolve_root_workspace_shortcut_slot_with_keymap(
            &self.state.chrome,
            &event.keystroke,
            current_key_platform(),
            &self.state.settings.custom_shortcuts,
        ) {
            self.activate_chrome_slot(slot_id, None, window, cx);
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        if event.keystroke.key.eq_ignore_ascii_case("f10")
            && should_activate_classic_f10(&self.state.chrome)
        {
            self.sync_classic_menu_count();
            self.classic_menu.sync_live_focus_in_window(window);
            let rtl = LayoutDirection::global(cx).is_rtl();
            let outcome = self.classic_menu.bar.handle_key("f10", rtl);
            self.apply_menu_bar_nav(outcome, window, cx);
        }
    }

    pub(super) fn update_split_drag(&mut self, pointer_pos: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.split_drag_active {
            return;
        }
        let bounds = self.split_container_bounds.get();
        let ratio = if rendered_split_view_mode(&self.state.session).is_side_by_side() {
            compute_split_ratio_from_pointer(
                f32::from(bounds.origin.x),
                f32::from(bounds.size.width),
                f32::from(pointer_pos.x),
            )
        } else {
            compute_split_ratio_from_pointer(
                f32::from(bounds.origin.y),
                f32::from(bounds.size.height),
                f32::from(pointer_pos.y),
            )
        };
        if let Ok(cmd) = CommandId::new("view.setSplitRatio") {
            let _ = self.state.session.execute_command(CommandRequest::new(
                cmd,
                json!({ "ratio": f64::from(ratio) }),
            ));
            self.state.sync_chrome_from_session();
            cx.notify();
        }
    }

    pub(super) fn finish_split_drag(&mut self, cx: &mut Context<Self>) {
        if self.split_drag_active {
            self.split_drag_active = false;
            cx.notify();
        }
    }

    pub(super) fn build_toolbar_customize_callbacks(
        &self,
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> ToolbarCustomizeCallbacks {
        let w_start = weak.clone();
        let w_toggle = weak.clone();
        let w_reset = weak.clone();
        ToolbarCustomizeCallbacks {
            alt_held: self.alt_tracker.is_clean_alt_held(),
            drag_state: self.toolbar_drag.clone(),
            item_bounds: Rc::clone(&self.toolbar_item_bounds),
            on_start_drag: Rc::new(move |tb_id, slot_id, idx, pos, _, app| {
                let _ = w_start.update(app, |view, cx| {
                    view.start_toolbar_drag(tb_id, slot_id, idx, pos, cx);
                });
            }),
            on_toggle_slot: Rc::new(move |tb_id, slot_id, _, app| {
                let _ = w_toggle.update(app, |view, cx| {
                    if view.state.toggle_toolbar_slot(tb_id, slot_id) {
                        cx.notify();
                    }
                });
            }),
            on_reset_toolbar: Rc::new(move |tb_id, _, app| {
                let _ = w_reset.update(app, |view, cx| {
                    view.state.reset_toolbar_layout(tb_id);
                    cx.notify();
                });
            }),
        }
    }

    pub(super) fn start_toolbar_drag(
        &mut self,
        toolbar_id: &'static str,
        source_slot_id: &'static str,
        source_index: usize,
        pointer_pos: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.alt_tracker.cancel();
        self.toolbar_drag = Some(ToolbarDragState {
            toolbar_id,
            source_slot_id,
            source_index,
            hover_index: source_index,
            pointer_pos,
        });
        cx.notify();
    }

    pub(super) fn update_toolbar_drag(
        &mut self,
        pointer_pos: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(ref mut drag) = self.toolbar_drag else {
            return;
        };
        drag.pointer_pos = pointer_pos;
        let rtl = LayoutDirection::global(cx).is_rtl();
        if let Ok(guard) = self.toolbar_item_bounds.try_borrow()
            && let Some(bounds) = guard.get(drag.toolbar_id)
        {
            drag.hover_index = compute_drop_index(bounds, pointer_pos.x, rtl);
        }
        cx.notify();
    }

    pub(super) fn finish_toolbar_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.toolbar_drag.take() else {
            return;
        };
        let _ = self.state.reorder_visible_toolbar_slot(
            drag.toolbar_id,
            drag.source_index,
            drag.hover_index,
        );
        cx.notify();
    }

    pub(super) fn build_classic_toolbar_row_callbacks(
        &self,
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> ClassicToolbarRowCallbacks {
        let w_start = weak.clone();
        ClassicToolbarRowCallbacks {
            drag_state: self.classic_toolbar_drag.clone(),
            row_bounds: Rc::clone(&self.classic_toolbar_row_bounds),
            bar_bounds: Rc::clone(&self.classic_toolbar_bar_bounds),
            on_start_drag: Rc::new(move |tb_id, pos, _, app| {
                let _ = w_start.update(app, |view, cx| {
                    view.start_classic_toolbar_drag(tb_id, pos, cx);
                });
            }),
        }
    }

    pub(super) fn start_classic_toolbar_drag(
        &mut self,
        toolbar_id: &'static str,
        pointer_pos: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.alt_tracker.is_clean_alt_held() {
            return;
        }
        self.classic_toolbar_drag = Some(ClassicToolbarDragState::pending(toolbar_id, pointer_pos));
        cx.notify();
    }

    pub(super) fn update_classic_toolbar_drag(
        &mut self,
        pointer_pos: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(ref mut drag) = self.classic_toolbar_drag else {
            return;
        };
        let was_active = drag.active;
        let is_active = drag.update_pointer(pointer_pos);
        if is_active {
            if let (Ok(rows), Ok(bars)) = (
                self.classic_toolbar_row_bounds.try_borrow(),
                self.classic_toolbar_bar_bounds.try_borrow(),
            ) {
                drag.target =
                    compute_toolbar_drop_target(&rows, &bars, pointer_pos, drag.toolbar_id);
            }
            cx.notify();
        } else if was_active {
            cx.notify();
        }
    }

    pub(super) fn finish_classic_toolbar_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.classic_toolbar_drag.take() else {
            return;
        };
        if drag.active
            && let Some(target) = drag.target
        {
            let next_rows = apply_toolbar_move(
                &self.state.chrome.classic_toolbar_rows,
                drag.toolbar_id,
                target,
            );
            if next_rows != self.state.chrome.classic_toolbar_rows {
                self.state.chrome.classic_toolbar_rows = next_rows;
                let _ = self.state.sync_and_persist_settings();
            }
        }
        cx.notify();
    }

    pub(super) fn exit_read_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let slot_id = view_mode_slot_id(self.state.chrome.pre_read_view_mode);
        self.activate_chrome_slot(slot_id, None, window, cx);
        let canvas_focus = self.canvas_view.read(cx).focus_handle(cx);
        window.focus(&canvas_focus, cx);
    }

    pub(super) fn step_read_mode_page(
        &mut self,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let total = self
            .state
            .session
            .cached_layout()
            .map_or(1, |l| l.pages.len().max(1));
        let current = self.last_ruler.as_ref().map_or(0, |r| r.page_index);
        let next = if delta < 0 {
            current.saturating_sub(delta.unsigned_abs())
        } else {
            current.saturating_add(delta as usize).min(total - 1)
        };
        self.jump_to_page_index(next, window, cx);
    }

    pub(super) fn exit_print_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let slot_id = view_mode_slot_id(self.state.chrome.print_preview.close_target_view_mode());
        self.activate_chrome_slot(slot_id, None, window, cx);
        let canvas_focus = self.canvas_view.read(cx).focus_handle(cx);
        window.focus(&canvas_focus, cx);
    }

    pub(super) fn go_print_preview_page(
        &mut self,
        target: Option<usize>,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(layout) = self.state.session.cached_layout().cloned() else {
            return;
        };
        let total = layout.pages.len().max(1);
        let next = match target {
            Some(idx) => idx.min(total - 1),
            None => step_preview_page(
                self.state.chrome.print_preview.current_page_index,
                delta,
                total,
            ),
        };
        self.state.chrome.print_preview.current_page_index = next;
        self.scroll_to_page_index(&layout, next);
        window.refresh();
        cx.notify();
    }

    pub(super) fn select_print_preview_grid(
        &mut self,
        grid: PrintPreviewGrid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let grid_str = match grid {
            PrintPreviewGrid::Single => "single",
            PrintPreviewGrid::TwoUp => "twoUp",
            PrintPreviewGrid::FourUp => "fourUp",
            PrintPreviewGrid::SixUp => "sixUp",
            PrintPreviewGrid::BookSpread => "bookSpread",
        };
        if let Ok(cmd) = CommandId::new("view.setPrintPreviewGrid") {
            let _ = self
                .state
                .session
                .execute_command(CommandRequest::new(cmd, json!({ "grid": grid_str })));
            self.state.sync_chrome_from_session();
            if let Some(layout) = self.state.session.cached_layout().cloned() {
                let page_idx = self
                    .state
                    .chrome
                    .print_preview
                    .current_page_index
                    .min(layout.pages.len().saturating_sub(1));
                self.scroll_to_page_index(&layout, page_idx);
            }
            window.refresh();
            cx.notify();
        }
    }

    pub(super) fn build_print_preview_toolbar(
        &self,
        args: &TopChromeRenderArgs<'_>,
        cx: &App,
    ) -> AnyElement {
        let w_first = args.weak.clone();
        let w_prev = args.weak.clone();
        let w_next = args.weak.clone();
        let w_last = args.weak.clone();
        let w_grid = args.weak.clone();
        let w_close = args.weak.clone();
        render_print_preview_workspace(
            &PrintPreviewToolbarProps {
                state: &self.state,
                current_page: args.current_page,
                total_pages: args.total_pages,
                tokens: args.chrome_tokens,
                on_slot: Rc::clone(args.dispatch_slot),
                on_first_page: Rc::new(move |window, app| {
                    let _ = w_first.update(app, |view, cx| {
                        view.go_print_preview_page(Some(0), 0, window, cx);
                    });
                }),
                on_prev_page: Rc::new(move |window, app| {
                    let _ = w_prev.update(app, |view, cx| {
                        view.go_print_preview_page(None, -1, window, cx);
                    });
                }),
                on_next_page: Rc::new(move |window, app| {
                    let _ = w_next.update(app, |view, cx| {
                        view.go_print_preview_page(None, 1, window, cx);
                    });
                }),
                on_last_page: Rc::new(move |window, app| {
                    let _ = w_last.update(app, |view, cx| {
                        view.go_print_preview_page(Some(usize::MAX), 0, window, cx);
                    });
                }),
                on_select_grid: Rc::new(move |grid, window, app| {
                    let _ = w_grid.update(app, |view, cx| {
                        view.select_print_preview_grid(grid, window, cx);
                    });
                }),
                on_close_preview: Rc::new(move |window, app| {
                    let _ = w_close.update(app, |view, cx| {
                        view.exit_print_preview(window, cx);
                    });
                }),
            },
            cx,
        )
    }
}
