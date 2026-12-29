use super::*;

impl DocumentCanvasView {
    /// Creates an interactive canvas view bound back to `workspace` for the primary/top pane.
    #[must_use]
    pub fn new(workspace: WeakEntity<AppWorkspaceView>, cx: &mut Context<Self>) -> Self {
        Self::new_for_pane(workspace, SplitPaneFocus::Top, cx)
    }

    /// Creates an interactive canvas view bound back to `workspace` for a specific split pane.
    #[must_use]
    pub fn new_for_pane(
        workspace: WeakEntity<AppWorkspaceView>,
        pane: SplitPaneFocus,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            workspace,
            pane,
            focus_handle: cx.focus_handle(),
            frame: None,
            last_canvas_origin_px: Rc::new(Cell::new((0.0, 0.0))),
            caret_visible: true,
            blink_epoch: 0,
            blink_task: None,
            focus_subs: Vec::new(),
            pointer_drag: None,
            pending_mini_toolbar_on_mouse_up: false,
            hover_cursor: CursorStyle::IBeam,
            hovered_table: None,
            hovered_table_inserter: None,
            hovered_hf_target: None,
            inline_form_picker: None,
            inline_form_picker_input: None,
            context_menu_snapshot: Rc::new(RefCell::new(CanvasContextMenuSnapshot::default())),
            cached_a11y: Rc::new(RefCell::new(None)),
        }
    }

    /// Returns the window-space bounding box of the first visible selection rectangle, if any.
    #[must_use]
    pub(crate) fn selection_window_bounds(&self) -> Option<Bounds<Pixels>> {
        let frame = self.frame.as_ref()?;
        let origin = self.last_canvas_origin_px.get();
        let canvas_bounds = Bounds {
            origin: point(px(origin.0 as f32), px(origin.1 as f32)),
            size: size(
                px(frame.geometry.total_width_px.max(1.0) as f32),
                px(frame.geometry.total_height_px.max(1.0) as f32),
            ),
        };
        for sel in &frame.selection_rects {
            if let Some(page) = frame.geometry.page_screen_rect(sel.page_index)
                && let Some(clipped) = clip_rect_to_visible_band(page, sel.rect)
                && let Some(win_bounds) = page_rect_to_window_bounds(
                    &frame.geometry,
                    canvas_bounds,
                    sel.page_index,
                    clipped,
                )
            {
                return Some(win_bounds);
            }
        }
        None
    }

    /// Updates cached page geometry, tile slices, and overlay primitives from [`AppWorkspaceView`].
    pub fn sync_frame(&mut self, frame: CanvasRenderFrame) {
        if let Some((p_idx, hovered_id)) = self.hovered_table
            && !frame
                .table_handles
                .iter()
                .any(|h| h.page_index == p_idx && h.table_id == hovered_id)
        {
            self.hovered_table = None;
            self.hovered_table_inserter = None;
        }
        self.frame = Some(frame);
    }

    /// Patches one newly rasterized tile image directly into the active frame when `key` matches.
    pub fn update_tile_image(
        &mut self,
        key: crate::tile_cache::TileKey,
        image: Arc<RenderImage>,
    ) -> bool {
        let Some(frame) = self.frame.as_mut() else {
            return false;
        };
        patch_tile_image_in_slices(&mut frame.tiles, key, &image)
    }

    pub(super) fn activate_split_pane(&self, cx: &mut Context<Self>) {
        let pane = self.pane;
        let _ = self.workspace.update(cx, |ws, _| {
            if ws.state.chrome.active_split_pane != pane {
                ws.state.chrome.active_split_pane = pane;
            }
        });
    }

    pub(super) fn is_read_only_workspace(&self, cx: &App) -> bool {
        self.workspace
            .upgrade()
            .is_some_and(|ws| is_canvas_read_only(&ws.read(cx).state.session))
    }

    pub(super) fn ensure_focus_subscriptions(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.focus_subs.is_empty() {
            return;
        }
        let on_in = cx.on_focus(&self.focus_handle, window, |view, _window, cx| {
            view.activate_split_pane(cx);
            view.reset_caret_blink(true, cx);
            cx.notify();
        });
        let on_out = cx.on_focus_out(
            &self.focus_handle,
            window,
            |view, _event: FocusOutEvent, window, cx| {
                view.on_canvas_blur(window, cx);
            },
        );
        self.focus_subs.push(on_in);
        self.focus_subs.push(on_out);
    }

    pub(super) fn on_canvas_blur(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.blink_task = None;
        self.caret_visible = false;
        self.pointer_drag = None;
        self.hovered_table = None;
        self.hovered_table_inserter = None;
        self.hovered_hf_target = None;
        let canceled = self
            .workspace
            .update(cx, |ws, ws_cx| {
                let changed =
                    DocumentImeController::unmark_text(&mut ws.state.session).unwrap_or(false);
                if changed {
                    ws.invalidate_document_caches();
                    ws_cx.notify();
                }
                changed
            })
            .unwrap_or(false);
        if canceled {
            window.notify_text_input_changed(&self.focus_handle);
        }
        cx.notify();
    }

    pub(super) fn reset_caret_blink(&mut self, focused: bool, cx: &mut Context<Self>) {
        self.caret_visible = focused;
        self.blink_epoch = self.blink_epoch.wrapping_add(1);
        if !focused {
            self.blink_task = None;
            return;
        }
        let epoch = self.blink_epoch;
        let weak = cx.entity().downgrade();
        self.blink_task = Some(cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(530))
                    .await;
                let keep_going = cx.update(|app| {
                    weak.update(app, |view, cx| {
                        if view.blink_epoch != epoch {
                            return false;
                        }
                        view.caret_visible = !view.caret_visible;
                        cx.notify();
                        true
                    })
                    .unwrap_or(false)
                });
                if !keep_going {
                    break;
                }
            }
        }));
    }

    pub(crate) fn notify_ime_and_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reset_caret_blink(self.focus_handle.is_focused(window), cx);
        window.invalidate_character_coordinates();
        window.notify_text_input_changed(&self.focus_handle);
        window.notify_text_selection_changed(&self.focus_handle);
    }

    pub(crate) fn window_point_to_page(&self, pos: Point<Pixels>) -> Option<(usize, (f64, f64))> {
        let frame = self.frame.as_ref()?;
        let origin = self.last_canvas_origin_px.get();
        let wpt = (f64::from(f32::from(pos.x)), f64::from(f32::from(pos.y)));
        frame.geometry.window_to_page_point(origin, (0.0, 0.0), wpt)
    }

    pub(super) fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_split_pane(cx);
        let ime_active = self
            .workspace
            .upgrade()
            .is_some_and(|ws| ws.read(cx).state.session.ime().is_active());
        if !ime_active && self.try_handle_inline_form_key_or_escape(event, window, cx) {
            return;
        }
        if !ime_active && is_escape_key(&event.keystroke.key) {
            if matches!(
                self.pointer_drag,
                Some(
                    CanvasPointerDrag::TableResize { .. }
                        | CanvasPointerDrag::TextMove(_)
                        | CanvasPointerDrag::RedactionArea { .. }
                )
            ) {
                let was_redact = matches!(
                    self.pointer_drag,
                    Some(CanvasPointerDrag::RedactionArea { .. })
                );
                self.pointer_drag = None;
                self.hover_cursor = CursorStyle::IBeam;
                if was_redact {
                    let _ = self.workspace.update(cx, |ws, ws_cx| {
                        ws.state.chrome.redaction_area_draw_mode = false;
                        ws_cx.notify();
                    });
                }
                cx.stop_propagation();
                window.prevent_default();
                cx.notify();
                return;
            }
            let exited_redact_mode = self
                .workspace
                .update(cx, |ws, ws_cx| {
                    if ws.state.chrome.redaction_area_draw_mode {
                        ws.state.chrome.redaction_area_draw_mode = false;
                        ws_cx.notify();
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
            if exited_redact_mode {
                self.hover_cursor = CursorStyle::IBeam;
                cx.stop_propagation();
                window.prevent_default();
                cx.notify();
                return;
            }
            let exited_crop = self
                .workspace
                .update(cx, |ws, ws_cx| {
                    if ws.state.chrome.image_crop_mode {
                        ws.state.chrome.image_crop_mode = false;
                        ws_cx.notify();
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
            if exited_crop {
                self.pointer_drag = None;
                cx.stop_propagation();
                window.prevent_default();
                cx.notify();
                return;
            }
            let dismissed_mini = self
                .workspace
                .update(cx, |ws, ws_cx| {
                    if ws.mini_toolbar.on_escape() {
                        ws_cx.notify();
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
            if dismissed_mini {
                cx.stop_propagation();
                window.prevent_default();
                cx.notify();
                return;
            }
        }
        if !ime_active && let Some((dir, extend)) = page_navigation_key(&event.keystroke) {
            let moved = self
                .workspace
                .update(cx, |ws, ws_cx| {
                    let moved = ws.page_scroll_and_move_caret(dir, extend);
                    if moved {
                        ws_cx.notify();
                    }
                    moved
                })
                .unwrap_or(false);
            if moved {
                self.notify_ime_and_selection(window, cx);
                cx.stop_propagation();
                window.prevent_default();
                cx.notify();
            }
            return;
        }
        let handling = self
            .workspace
            .upgrade()
            .map(|ws| {
                let state = &ws.read(cx).state;
                dispatch_to_canvas_handling(translate_keystroke_with_keymap_and_styles(
                    &event.keystroke,
                    current_key_platform(),
                    ime_active,
                    &state.settings.custom_shortcuts,
                    |chord, plat| state.session.lookup_style_shortcut(chord, plat),
                ))
            })
            .unwrap_or_else(|| {
                classify_canvas_keydown_with_keymap(
                    &event.keystroke,
                    current_key_platform(),
                    ime_active,
                    &rocx_commands::CustomKeymap::default(),
                )
            });
        let CanvasKeyDownHandling::Handle(dispatch) = handling else {
            return;
        };
        if self.is_read_only_workspace(cx) && !is_allowed_read_only_dispatch(&dispatch) {
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        self.dispatch_canvas_key_action(dispatch, window, cx);
    }

    pub(super) fn dispatch_canvas_key_action(
        &mut self,
        dispatch: KeyDispatch,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let vis = self
            .workspace
            .upgrade()
            .map(|ent| ent.read(cx).state.chrome.feature_visibility)
            .unwrap_or_default();
        if !is_canvas_dispatch_allowed(&dispatch, &vis) {
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        match dispatch {
            KeyDispatch::CancelIme => self.handle_cancel_ime(window, cx),
            KeyDispatch::Shortcut(req) => match classify_canvas_shortcut_route(&req) {
                CanvasShortcutRoute::NewBlank => {
                    let _ = self.workspace.update(cx, |ws, ws_cx| {
                        ws.trigger_new_blank(window, ws_cx);
                    });
                    cx.stop_propagation();
                    window.prevent_default();
                }
                CanvasShortcutRoute::Save => {
                    let _ = self.workspace.update(cx, |ws, ws_cx| {
                        ws.trigger_save(window, ws_cx);
                    });
                    cx.stop_propagation();
                    window.prevent_default();
                }
                CanvasShortcutRoute::NewCommentComposer => {
                    let _ = self.workspace.update(cx, |ws, ws_cx| {
                        ws.trigger_new_comment_composer(window, ws_cx);
                    });
                    cx.stop_propagation();
                    window.prevent_default();
                }
                CanvasShortcutRoute::ActivateSlot(slot_id) => {
                    let _ = self.workspace.update(cx, |ws, ws_cx| {
                        ws.activate_chrome_slot(slot_id, None, window, ws_cx);
                    });
                    cx.stop_propagation();
                    window.prevent_default();
                }
                CanvasShortcutRoute::RunCommand => self.run_canvas_command(req, window, cx),
            },
            KeyDispatch::HostDialog { dialog, .. } => {
                let _ = self.workspace.update(cx, |ws, ws_cx| {
                    ws.open_dialog_for_kind(dialog, window, ws_cx);
                });
                cx.stop_propagation();
                window.prevent_default();
            }
            KeyDispatch::HostAction { action, .. } => {
                let _ = self.workspace.update(cx, |ws, ws_cx| {
                    ws.trigger_host_action(action, window, ws_cx);
                });
                cx.stop_propagation();
                window.prevent_default();
            }
            KeyDispatch::InsertText(_) | KeyDispatch::Ignored => {}
        }
    }

    pub(super) fn handle_cancel_ime(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.workspace.update(cx, |ws, ws_cx| {
            if DocumentImeController::unmark_text(&mut ws.state.session).unwrap_or(false) {
                ws.invalidate_document_caches();
            }
            ws_cx.notify();
        });
        self.notify_ime_and_selection(window, cx);
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
    }

    pub(super) fn run_canvas_command(
        &mut self,
        mut req: CommandRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = self.workspace.update(cx, |ws, ws_cx| {
            let dismiss_mini = !matches!(
                req.command.as_str(),
                "edit.copy" | "edit.selectAll" | "view.zoom_in" | "view.zoom_out" | "view.set_zoom"
            );
            if dismiss_mini {
                ws.mini_toolbar.on_typing();
            }
            resolve_default_paste_shortcut_request(&mut req, ws.state.settings.default_paste_mode);
            let _ = execute_canvas_command_on_workspace(ws, req, ws_cx);
            ws_cx.notify();
        });
        self.notify_ime_and_selection(window, cx);
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
    }

    pub(super) fn cancel_active_ime_if_needed(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let canceled = self
            .workspace
            .update(cx, |ws, ws_cx| {
                let ok = cancel_ime_for_gutter_click(&mut ws.state.session);
                if ok {
                    ws_cx.notify();
                }
                ok
            })
            .unwrap_or(false);
        if canceled {
            self.notify_ime_and_selection(window, cx);
            cx.notify();
        }
    }

    pub(super) fn try_start_overhang_drawing_handle_drag(
        &mut self,
        pos: Point<Pixels>,
        modifiers: &Modifiers,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(frame) = self.frame.as_ref() else {
            return false;
        };
        let Some((_, d_page, _, _)) = frame.selected_drawing else {
            return false;
        };
        let origin = self.last_canvas_origin_px.get();
        let wpt = (f64::from(f32::from(pos.x)), f64::from(f32::from(pos.y)));
        let Some(page_pt) =
            frame
                .geometry
                .project_window_point_to_page(origin, (0.0, 0.0), d_page, wpt, false)
        else {
            return false;
        };
        self.try_start_drawing_handle_drag(d_page, page_pt, modifiers, cx)
    }

    pub(super) fn on_left_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_split_pane(cx);
        window.focus(&self.focus_handle, cx);
        self.pointer_drag = None;
        self.pending_mini_toolbar_on_mouse_up = false;
        self.inline_form_picker = None;
        let _ = self.workspace.update(cx, |ws, _| {
            ws.state.chrome.ribbon_flyout_tab = None;
            ws.mini_toolbar.dismiss();
            ws.pending_mini_toolbar_show = false;
        });
        if let Some((page_idx, page_pt)) = self.window_point_to_page(event.position) {
            if !self.is_read_only_workspace(cx)
                && let Some(frame) = self.frame.as_ref()
                && frame.redaction_area_draw_mode
                && let Some(page) = frame.geometry.page_screen_rect(page_idx)
            {
                let clamped = (
                    page_pt.0.clamp(0.0, page.width_pt),
                    page_pt.1.clamp(0.0, page.height_pt),
                );
                self.pointer_drag = Some(CanvasPointerDrag::RedactionArea {
                    page_index: page_idx,
                    start_page_pt: clamped,
                    current_page_pt: clamped,
                });
                self.hover_cursor = CursorStyle::Crosshair;
                self.cancel_active_ime_if_needed(window, cx);
                cx.notify();
                return;
            }
            if !self.is_read_only_workspace(cx)
                && self.try_start_drawing_handle_drag(page_idx, page_pt, &event.modifiers, cx)
            {
                self.cancel_active_ime_if_needed(window, cx);
                return;
            }
            if !self.is_read_only_workspace(cx)
                && self.try_handle_table_mouse_down(page_idx, page_pt, window, cx)
            {
                self.cancel_active_ime_if_needed(window, cx);
                return;
            }
            let primary_mod = if cfg!(target_os = "macos") {
                event.modifiers.platform
            } else {
                event.modifiers.control
            };
            if primary_mod && self.try_follow_hyperlink(page_idx, page_pt, window, cx) {
                return;
            }
            self.apply_text_or_drawing_click(page_idx, page_pt, event, window, cx);
            return;
        }
        self.cancel_active_ime_if_needed(window, cx);
        if !self.is_read_only_workspace(cx)
            && self.try_start_overhang_drawing_handle_drag(event.position, &event.modifiers, cx)
        {
            return;
        }
        if !self.is_read_only_workspace(cx)
            && self.try_overhang_table_mouse_down(event.position, window, cx)
        {
            return;
        }
        let _ = self.workspace.update(cx, |ws, ws_cx| {
            if ws.state.chrome.image_crop_mode {
                ws.state.chrome.image_crop_mode = false;
                ws_cx.notify();
            }
        });
        self.reset_caret_blink(true, cx);
    }

    pub(super) fn try_start_drawing_handle_drag(
        &mut self,
        page_idx: usize,
        page_pt: (f64, f64),
        modifiers: &Modifiers,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(frame) = self.frame.as_ref() else {
            return false;
        };
        let Some((drawing_id, _, frame_rect, is_floating)) = frame.selected_drawing_frame_rect()
        else {
            return false;
        };
        let Some(handle) = frame.hit_test_selected_drawing_handle(page_idx, page_pt) else {
            return false;
        };
        let rot_deg = frame.selected_drawing_rotation_deg;
        let constrain_proportions = if handle == DrawingHandleKind::Rotate {
            is_drawing_rotation_snap_modifier(modifiers)
        } else {
            is_drawing_resize_constrain_modifier(modifiers)
        };
        self.pointer_drag = Some(CanvasPointerDrag::Drawing {
            drawing_id,
            page_index: page_idx,
            handle,
            initial_rect: frame_rect,
            unrotated_rect: frame_rect,
            base_rotation_deg: rot_deg,
            start_page_pt: page_pt,
            raw_delta_pt: (0.0, 0.0),
            current_delta_pt: (0.0, 0.0),
            is_floating,
            constrain_proportions,
        });
        self.hover_cursor = handle.cursor_style_rotated(rot_deg);
        cx.notify();
        true
    }

    pub(super) fn try_handle_table_mouse_down(
        &mut self,
        page_idx: usize,
        page_pt: (f64, f64),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(frame) = self.frame.as_ref() else {
            return false;
        };
        let Some(hit) = hit_test_table_handle(
            &frame.table_handles,
            page_idx,
            page_pt,
            frame.geometry.zoom,
            false,
        ) else {
            return false;
        };
        let Some(handles) = frame
            .table_handles
            .iter()
            .find(|h| h.page_index == page_idx && h.table_id == hit.table_id())
            .cloned()
        else {
            return false;
        };
        match hit {
            TableHandleKind::ColumnBorder { .. } | TableHandleKind::RowBorder { .. } => {
                let Some(preview) =
                    preview_table_resize(&handles, hit, page_pt, false, 18.0, false)
                else {
                    return false;
                };
                self.pointer_drag = Some(CanvasPointerDrag::TableResize {
                    table_id: handles.table_id,
                    page_index: page_idx,
                    handle: hit,
                    handles: Box::new(handles),
                    preview: Box::new(preview),
                    start_page_pt: page_pt,
                    current_page_pt: page_pt,
                });
                self.hover_cursor = hit.cursor_style();
                cx.notify();
                true
            }
            TableHandleKind::SelectAll { .. } => {
                self.activate_table_select_all(&handles, window, cx);
                true
            }
            TableHandleKind::InsertRow { .. } | TableHandleKind::InsertColumn { .. } => {
                self.activate_table_insert(&handles, hit, window, cx);
                true
            }
        }
    }

    pub(super) fn try_overhang_table_mouse_down(
        &mut self,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((page_idx, page_pt)) = self.project_overhang_table_point(pos) else {
            return false;
        };
        self.try_handle_table_mouse_down(page_idx, page_pt, window, cx)
    }

    pub(super) fn project_overhang_table_point(
        &self,
        pos: Point<Pixels>,
    ) -> Option<(usize, (f64, f64))> {
        let frame = self.frame.as_ref()?;
        if frame.table_handles.is_empty() {
            return None;
        }
        let origin = self.last_canvas_origin_px.get();
        let wpt = (f64::from(f32::from(pos.x)), f64::from(f32::from(pos.y)));
        let margin_pt = 32.0 / frame.geometry.zoom.max(0.1);
        for &p_idx in &frame.visible_pages {
            let Some(page) = frame.geometry.page_screen_rect(p_idx) else {
                continue;
            };
            let Some(pt) =
                frame
                    .geometry
                    .project_window_point_to_page(origin, (0.0, 0.0), p_idx, wpt, false)
            else {
                continue;
            };
            if pt.0 >= -margin_pt
                && pt.0 <= page.width_pt + margin_pt
                && pt.1 >= page.visible_y_min_pt - margin_pt
                && pt.1 <= page.visible_y_max_pt + margin_pt
                && (hovered_table_and_inserter(
                    &frame.table_handles,
                    p_idx,
                    pt,
                    frame.geometry.zoom,
                )
                .is_some()
                    || hit_test_table_handle(
                        &frame.table_handles,
                        p_idx,
                        pt,
                        frame.geometry.zoom,
                        false,
                    )
                    .is_some())
            {
                return Some((p_idx, pt));
            }
        }
        None
    }

    pub(super) fn activate_table_select_all(
        &mut self,
        handles: &TableOverlayHandles,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_split_pane(cx);
        window.focus(&self.focus_handle, cx);
        let ok = self
            .workspace
            .update(cx, |ws, ws_cx| {
                let changed = !is_canvas_read_only(&ws.state.session)
                    && commit_table_select_all(&mut ws.state.session, handles).unwrap_or(false);
                if changed {
                    ws.state.sync_chrome_from_session();
                    ws_cx.notify();
                }
                changed
            })
            .unwrap_or(false);
        if ok {
            self.notify_ime_and_selection(window, cx);
            cx.notify();
        }
    }

    pub(super) fn activate_table_insert(
        &mut self,
        handles: &TableOverlayHandles,
        kind: TableHandleKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_split_pane(cx);
        window.focus(&self.focus_handle, cx);
        let ok = self
            .workspace
            .update(cx, |ws, ws_cx| {
                let changed = !is_canvas_read_only(&ws.state.session)
                    && commit_table_insert(&mut ws.state.session, handles, kind).unwrap_or(false);
                if changed {
                    ws.state.sync_chrome_from_session();
                    ws.invalidate_document_caches();
                    ws_cx.notify();
                }
                changed
            })
            .unwrap_or(false);
        if ok {
            self.hovered_table_inserter = None;
            self.notify_ime_and_selection(window, cx);
            cx.notify();
        }
    }

    pub(super) fn try_follow_hyperlink(
        &mut self,
        page_idx: usize,
        page_pt: (f64, f64),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let link = self
            .workspace
            .update(cx, |ws, ws_cx| {
                let res = click_link_at_page_point(&mut ws.state.session, page_idx, page_pt);
                if matches!(res, Some(SafeClickLink::InternalBookmark(_))) {
                    ws_cx.notify();
                }
                res
            })
            .ok()
            .flatten();
        match link {
            Some(SafeClickLink::ExternalUrl(url)) => {
                cx.open_url(&url);
                true
            }
            Some(SafeClickLink::InternalBookmark(_)) => {
                self.notify_ime_and_selection(window, cx);
                cx.notify();
                true
            }
            None => false,
        }
    }
}
