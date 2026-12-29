use super::*;

impl DocumentCanvasView {
    pub(super) fn apply_text_or_drawing_click(
        &mut self,
        page_idx: usize,
        page_pt: (f64, f64),
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.click_count == 1
            && self.try_handle_interactive_form_click(page_idx, page_pt, window, cx)
        {
            self.notify_ime_and_selection(window, cx);
            cx.notify();
            return;
        }
        let drag_started = self
            .workspace
            .update(cx, |ws, ws_cx| {
                if ws.state.session.ime().is_active() {
                    let _ = DocumentImeController::unmark_text(&mut ws.state.session);
                    ws.invalidate_document_caches();
                }
                let drawing_hit = ws.state.session.ensure_layout().ok().and_then(|layout| {
                    let hit = hit_test_drawing_at_page_point(layout, page_idx, page_pt)?;
                    let unrotated_rect =
                        selected_drawing_unrotated_rect(layout, hit.drawing_id).unwrap_or(hit.rect);
                    let base_rotation_deg = selected_drawing_rotation_deg(layout, hit.drawing_id);
                    Some((hit, unrotated_rect, base_rotation_deg))
                });
                if let Some((hit, unrotated_rect, base_rotation_deg)) = drawing_hit {
                    if is_canvas_read_only(&ws.state.session) {
                        ws.state.chrome.image_crop_mode = false;
                        return None;
                    }
                    let prev_drawing = ws.state.session.selection().selected_drawing();
                    if prev_drawing != Some(hit.drawing_id) {
                        ws.state.chrome.image_crop_mode = false;
                    }
                    let _ = select_drawing_at_hit(&mut ws.state.session, &hit);
                    ws.open_image_sidebar_for_selection();
                    ws_cx.notify();
                    if hit.is_floating {
                        return Some(CanvasPointerDrag::Drawing {
                            drawing_id: hit.drawing_id,
                            page_index: page_idx,
                            handle: DrawingHandleKind::Anchor,
                            initial_rect: unrotated_rect,
                            unrotated_rect,
                            base_rotation_deg,
                            start_page_pt: page_pt,
                            raw_delta_pt: (0.0, 0.0),
                            current_delta_pt: (0.0, 0.0),
                            is_floating: hit.is_floating,
                            constrain_proportions: false,
                        });
                    }
                    return None;
                }
                if ws.state.chrome.image_crop_mode {
                    ws.state.chrome.image_crop_mode = false;
                    ws_cx.notify();
                }
                if event.click_count == 1 && !event.modifiers.shift {
                    let wpt = (
                        f64::from(f32::from(event.position.x)),
                        f64::from(f32::from(event.position.y)),
                    );
                    if let Some(text_move) = try_arm_text_move_drag(
                        &mut ws.state.session,
                        page_idx,
                        page_pt,
                        wpt,
                        is_drag_copy_modifier(&event.modifiers),
                    ) {
                        return Some(CanvasPointerDrag::TextMove(Box::new(text_move)));
                    }
                }
                if event.click_count == 2
                    && handle_header_footer_double_click(&mut ws.state.session, page_idx, page_pt)
                {
                    ws.state.sync_chrome_from_session();
                    ws.invalidate_document_caches();
                    ws_cx.notify();
                    return None;
                }
                let ok = if event.click_count >= 3 {
                    select_paragraph_at_page_point(&mut ws.state.session, page_idx, page_pt)
                } else if event.click_count == 2 {
                    select_word_at_page_point(&mut ws.state.session, page_idx, page_pt)
                } else {
                    hit_test_and_select_at_page_point(
                        &mut ws.state.session,
                        page_idx,
                        page_pt,
                        event.modifiers.shift,
                    )
                };
                if ok {
                    if let Some(layout) = ws.state.session.cached_layout()
                        && let Some(sdt_ctl) =
                            hit_test_sdt_control_at_page_point(layout, page_idx, page_pt)
                        && should_select_sdt_control_on_canvas_click(&sdt_ctl.control_kind)
                    {
                        let mut next_sel = ws.state.session.selection().clone();
                        next_sel.set_selected_sdt(Some(sdt_ctl.node_id));
                        let _ = ws.state.session.set_selection(next_sel);
                        ws.state.sync_chrome_from_session();
                    }
                    ws_cx.notify();
                    if event.click_count == 1 {
                        return Some(CanvasPointerDrag::TextSelect {
                            anchor: ws.state.session.selection().anchor(),
                        });
                    }
                }
                None
            })
            .ok()
            .flatten();

        if matches!(drag_started, Some(CanvasPointerDrag::TextMove(_))) {
            self.hover_cursor = CursorStyle::Arrow;
        }
        let toggled_hf = self.workspace.upgrade().is_some_and(|ws| {
            let story = ws.read(cx).state.session.selection().story();
            event.click_count == 2
                && matches!(story, StoryScope::HeaderFooter { .. } | StoryScope::Body)
        }) && drag_started.is_none()
            && self
                .frame
                .as_ref()
                .and_then(|f| {
                    f.header_footer_overlays
                        .iter()
                        .find(|o| o.page_index == page_idx)
                })
                .is_some_and(|o| {
                    page_pt.1 < o.content_rect_pt.y0 || page_pt.1 > o.content_rect_pt.y1
                });
        self.pending_mini_toolbar_on_mouse_up = drag_started.is_none()
            && event.click_count >= 2
            && !toggled_hf
            && !self.is_read_only_workspace(cx);
        self.pointer_drag = drag_started;
        self.notify_ime_and_selection(window, cx);
        self.maybe_open_smartart_on_double_click(event, page_idx, page_pt, toggled_hf, window, cx);
        cx.notify();
    }

    pub(super) fn maybe_open_smartart_on_double_click(
        &mut self,
        event: &MouseDownEvent,
        page_idx: usize,
        page_pt: (f64, f64),
        toggled_hf: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.click_count != 2 || toggled_hf || self.is_read_only_workspace(cx) {
            return;
        }
        let Some(ws) = self.workspace.upgrade() else {
            return;
        };
        let (hit_smartart, hit_barcode, hit_media_ole) = {
            let session = &ws.read(cx).state.session;
            let hit = session.cached_layout().is_some_and(|layout| {
                hit_test_drawing_at_page_point(layout, page_idx, page_pt).is_some()
            });
            (
                hit && rocx_commands::selected_drawing_is_smartart(session),
                hit && rocx_commands::selected_drawing_is_barcode(session),
                hit && rocx_commands::selected_drawing_is_media_or_ole(session),
            )
        };
        if hit_smartart || hit_barcode || hit_media_ole {
            self.pointer_drag = None;
            self.pending_mini_toolbar_on_mouse_up = false;
            let target_dialog = if hit_smartart {
                crate::state::ActiveDialog::SmartArt
            } else if hit_barcode {
                crate::state::ActiveDialog::InsertBarcode
            } else {
                crate::state::ActiveDialog::InsertMediaOle
            };
            ws.update(cx, |ws, ws_cx| {
                ws.open_dialog_for_kind(target_dialog, window, ws_cx);
            });
            cx.stop_propagation();
            return;
        }
        let hit_equation_id = {
            let session = &ws.read(cx).state.session;
            let active_story = session.selection().story().clone();
            session.cached_layout().and_then(|layout| {
                hit_test_equation_at_page_point(layout, page_idx, page_pt).and_then(|hit| {
                    let hit_story = part_id_to_story_scope(session.package(), &hit.part_id)?;
                    (hit_story == active_story).then_some(hit.equation_id.0)
                })
            })
        };
        if let Some(eq_id) = hit_equation_id {
            self.pointer_drag = None;
            self.pending_mini_toolbar_on_mouse_up = false;
            ws.update(cx, |ws, ws_cx| {
                ws.dialog_host.pending_equation_id = Some(eq_id);
                ws.dialog_host.pending_equation_slot = Some("equation.edit");
                ws.open_dialog_for_kind(crate::state::ActiveDialog::Equation, window, ws_cx);
            });
            cx.stop_propagation();
        }
    }

    pub(super) fn on_right_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_split_pane(cx);
        window.focus(&self.focus_handle, cx);
        let page_hit = self.window_point_to_page(event.position);
        let _ = self.workspace.update(cx, |ws, ws_cx| {
            ws.state.chrome.ribbon_flyout_tab = None;
            ws.mini_toolbar.dismiss();
            ws.pending_mini_toolbar_show = false;
            if ws.state.session.ime().is_active() {
                let _ = DocumentImeController::unmark_text(&mut ws.state.session);
                ws.invalidate_document_caches();
            }
            if let Some((page_idx, page_pt)) = page_hit {
                apply_right_click_hit(&mut ws.state.session, page_idx, page_pt);
            }
            *self.context_menu_snapshot.borrow_mut() =
                build_context_menu_snapshot(&mut ws.state.session);
            ws_cx.notify();
        });
        self.notify_ime_and_selection(window, cx);
        cx.notify();
    }

    pub(super) fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.pressed_button == Some(MouseButton::Left)
            && let Some(drag) = self.pointer_drag.clone()
        {
            self.continue_pointer_drag(drag, event.position, &event.modifiers, window, cx);
            return;
        }
        if let Some((page_idx, page_pt)) = self.window_point_to_page(event.position) {
            self.update_table_hover_state(page_idx, page_pt, cx);
            self.update_hf_hover_state(page_idx, page_pt, cx);
            self.update_hover_cursor(page_idx, page_pt, event, cx);
        } else {
            if self.hovered_hf_target.is_some() {
                self.hovered_hf_target = None;
                cx.notify();
            }
            self.update_overhang_hover_cursor(event.position, cx);
        }
    }

    pub(super) fn on_modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &mut self.pointer_drag {
            Some(CanvasPointerDrag::TextMove(drag)) => {
                let next_copy = is_drag_copy_modifier(&event.modifiers);
                if drag.copy_mode == next_copy {
                    return;
                }
                drag.copy_mode = next_copy;
                let drag_snapshot = drag.clone();
                self.hover_cursor = self.text_move_cursor_style(&drag_snapshot, cx);
                cx.notify();
            }
            Some(CanvasPointerDrag::Drawing {
                page_index,
                handle,
                initial_rect,
                base_rotation_deg,
                raw_delta_pt,
                current_delta_pt,
                is_floating,
                constrain_proportions,
                ..
            }) => {
                let next_constrain = if *handle == DrawingHandleKind::Rotate {
                    is_drawing_rotation_snap_modifier(&event.modifiers)
                } else {
                    is_drawing_resize_constrain_modifier(&event.modifiers)
                };
                let p_idx = *page_index;
                let h = *handle;
                let init_r = *initial_rect;
                let base_rot = *base_rotation_deg;
                let raw_d = *raw_delta_pt;
                let floating = *is_floating;
                let prev_delta = *current_delta_pt;
                let prev_constrain = *constrain_proportions;
                let next_delta =
                    if !is_non_zero_rotation(base_rot) || h == DrawingHandleKind::Anchor {
                        let (snap_enabled, grid_spacing_pt) = self.snap_settings(cx);
                        let origin_pt = self.page_content_origin(p_idx, cx);
                        snap_drawing_drag_delta_with_origin(
                            init_r,
                            h,
                            raw_d,
                            floating,
                            DrawingSnapGrid {
                                origin_pt,
                                spacing_pt: grid_spacing_pt,
                                enabled: snap_enabled,
                                alt_bypass: event.modifiers.alt,
                            },
                        )
                    } else {
                        raw_d
                    };
                if prev_constrain == next_constrain && prev_delta == next_delta {
                    return;
                }
                if let Some(CanvasPointerDrag::Drawing {
                    current_delta_pt,
                    constrain_proportions,
                    ..
                }) = &mut self.pointer_drag
                {
                    *current_delta_pt = next_delta;
                    *constrain_proportions = next_constrain;
                }
                cx.notify();
            }
            _ => {}
        }
    }

    pub(super) fn update_table_hover_state(
        &mut self,
        page_idx: usize,
        page_pt: (f64, f64),
        cx: &mut Context<Self>,
    ) {
        let Some(frame) = self.frame.as_ref() else {
            return;
        };
        let next = hovered_table_and_inserter(
            &frame.table_handles,
            page_idx,
            page_pt,
            frame.geometry.zoom,
        );
        let (next_tbl, next_ins) = match next {
            Some((id, ins)) => (Some((page_idx, id)), ins.map(|kind| (page_idx, kind))),
            None => (None, None),
        };
        if next_tbl != self.hovered_table || next_ins != self.hovered_table_inserter {
            self.hovered_table = next_tbl;
            self.hovered_table_inserter = next_ins;
            cx.notify();
        }
    }

    pub(super) fn update_hf_hover_state(
        &mut self,
        page_idx: usize,
        page_pt: (f64, f64),
        cx: &mut Context<Self>,
    ) {
        let next = self.frame.as_ref().and_then(|frame| {
            if frame.geometry.view_mode != DocumentViewMode::PrintLayout {
                return None;
            }
            let page = frame.geometry.page_screen_rect(page_idx)?;
            let overlay = frame
                .header_footer_overlays
                .iter()
                .find(|o| o.page_index == page_idx)?;
            let pt = kurbo::Point::new(page_pt.0, page_pt.1);
            let in_hdr_pill = overlay.header_pill.as_ref().is_some_and(|p| {
                hf_pill_intersects_visible_band(page, p) && p.pill_rect_pt.contains(pt)
            });
            let in_ftr_pill = overlay.footer_pill.as_ref().is_some_and(|p| {
                hf_pill_intersects_visible_band(page, p) && p.pill_rect_pt.contains(pt)
            });
            if (page_pt.1 < overlay.content_rect_pt.y0 && page_pt.1 >= page.visible_y_min_pt)
                || in_hdr_pill
            {
                Some((page_idx, HeaderFooterKind::Header))
            } else if (page_pt.1 > overlay.content_rect_pt.y1 && page_pt.1 <= page.visible_y_max_pt)
                || in_ftr_pill
            {
                Some((page_idx, HeaderFooterKind::Footer))
            } else {
                None
            }
        });
        if next != self.hovered_hf_target {
            self.hovered_hf_target = next;
            cx.notify();
        }
    }

    pub(super) fn update_overhang_hover_cursor(
        &mut self,
        pos: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if let Some((page_idx, page_pt)) = self.project_overhang_table_point(pos) {
            self.update_table_hover_state(page_idx, page_pt, cx);
            if let Some(frame) = self.frame.as_ref()
                && let Some(hit) = hit_test_table_handle(
                    &frame.table_handles,
                    page_idx,
                    page_pt,
                    frame.geometry.zoom,
                    false,
                )
            {
                let next = hit.cursor_style();
                if next != self.hover_cursor {
                    self.hover_cursor = next;
                    cx.notify();
                }
                return;
            }
        } else if self.hovered_table.is_some() || self.hovered_table_inserter.is_some() {
            self.hovered_table = None;
            self.hovered_table_inserter = None;
            cx.notify();
        }
        let Some(frame) = self.frame.as_ref() else {
            return;
        };
        if let Some(frame) = self.frame.as_ref()
            && frame.redaction_area_draw_mode
        {
            if self.hover_cursor != CursorStyle::Crosshair {
                self.hover_cursor = CursorStyle::Crosshair;
                cx.notify();
            }
            return;
        }
        let Some((_, d_page, _, _)) = frame.selected_drawing else {
            return;
        };
        let origin = self.last_canvas_origin_px.get();
        let wpt = (f64::from(f32::from(pos.x)), f64::from(f32::from(pos.y)));
        let Some(page_pt) =
            frame
                .geometry
                .project_window_point_to_page(origin, (0.0, 0.0), d_page, wpt, false)
        else {
            return;
        };
        if let Some(handle) = frame.hit_test_selected_drawing_handle(d_page, page_pt) {
            let next = handle.cursor_style_rotated(frame.selected_drawing_rotation_deg);
            if next != self.hover_cursor {
                self.hover_cursor = next;
                cx.notify();
            }
        }
    }

    pub(super) fn continue_pointer_drag(
        &mut self,
        drag: CanvasPointerDrag,
        pos: Point<Pixels>,
        modifiers: &Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(geometry) = self.frame.as_ref().map(|f| f.geometry.clone()) else {
            return;
        };
        let origin = self.last_canvas_origin_px.get();
        let wpt = (f64::from(f32::from(pos.x)), f64::from(f32::from(pos.y)));
        let alt_bypass = modifiers.alt;
        if let CanvasPointerDrag::TextMove(mut text_drag) = drag {
            let copy_mode = is_drag_copy_modifier(modifiers);
            let _ = self.workspace.update(cx, |ws, _| {
                update_text_move_drag(
                    &mut text_drag,
                    &mut ws.state.session,
                    &geometry,
                    origin,
                    wpt,
                    copy_mode,
                );
            });
            self.hover_cursor = self.text_move_cursor_style(&text_drag, cx);
            self.pointer_drag = Some(CanvasPointerDrag::TextMove(text_drag));
            cx.notify();
            return;
        }
        let Some((page_idx, page_pt)) = project_drag_target_point(&geometry, origin, &drag, wpt)
        else {
            return;
        };
        match drag {
            CanvasPointerDrag::TextSelect { anchor } => {
                let changed = self
                    .workspace
                    .update(cx, |ws, ws_cx| {
                        let ok = extend_selection_during_drag(
                            &mut ws.state.session,
                            &anchor,
                            page_idx,
                            page_pt,
                        );
                        if ok {
                            ws_cx.notify();
                        }
                        ok
                    })
                    .unwrap_or(false);
                if changed {
                    self.notify_ime_and_selection(window, cx);
                    cx.notify();
                }
            }
            CanvasPointerDrag::TextMove(_) => {}
            CanvasPointerDrag::RedactionArea {
                page_index,
                start_page_pt,
                ..
            } => {
                if let Some(page) = geometry.page_screen_rect(page_index) {
                    let clamped = (
                        page_pt.0.clamp(0.0, page.width_pt),
                        page_pt.1.clamp(0.0, page.height_pt),
                    );
                    self.pointer_drag = Some(CanvasPointerDrag::RedactionArea {
                        page_index,
                        start_page_pt,
                        current_page_pt: clamped,
                    });
                    self.hover_cursor = CursorStyle::Crosshair;
                    cx.notify();
                }
            }
            CanvasPointerDrag::Drawing {
                drawing_id,
                page_index,
                handle,
                initial_rect,
                unrotated_rect,
                base_rotation_deg,
                start_page_pt,
                is_floating,
                ..
            } => {
                let raw_delta = compute_drawing_drag_delta(start_page_pt, page_pt);
                let delta = if !is_non_zero_rotation(base_rotation_deg)
                    || handle == DrawingHandleKind::Anchor
                {
                    let (snap_enabled, grid_spacing_pt) = self.snap_settings(cx);
                    let origin_pt = self.page_content_origin(page_index, cx);
                    snap_drawing_drag_delta_with_origin(
                        initial_rect,
                        handle,
                        raw_delta,
                        is_floating,
                        DrawingSnapGrid {
                            origin_pt,
                            spacing_pt: grid_spacing_pt,
                            enabled: snap_enabled,
                            alt_bypass,
                        },
                    )
                } else {
                    raw_delta
                };
                let constrain = if handle == DrawingHandleKind::Rotate {
                    is_drawing_rotation_snap_modifier(modifiers)
                } else {
                    is_drawing_resize_constrain_modifier(modifiers)
                };
                self.pointer_drag = Some(CanvasPointerDrag::Drawing {
                    drawing_id,
                    page_index,
                    handle,
                    initial_rect,
                    unrotated_rect,
                    base_rotation_deg,
                    start_page_pt,
                    raw_delta_pt: raw_delta,
                    current_delta_pt: delta,
                    is_floating,
                    constrain_proportions: constrain,
                });
                cx.notify();
            }
            CanvasPointerDrag::TableResize {
                table_id,
                page_index,
                handle,
                handles,
                preview: prev_preview,
                start_page_pt,
                ..
            } => {
                let (snap_enabled, grid_spacing_pt) = self.snap_settings(cx);
                let next_preview = preview_table_resize(
                    &handles,
                    handle,
                    page_pt,
                    snap_enabled,
                    grid_spacing_pt,
                    alt_bypass,
                )
                .map(Box::new)
                .unwrap_or(prev_preview);
                self.pointer_drag = Some(CanvasPointerDrag::TableResize {
                    table_id,
                    page_index,
                    handle,
                    handles,
                    preview: next_preview,
                    start_page_pt,
                    current_page_pt: page_pt,
                });
                cx.notify();
            }
        }
    }

    pub(super) fn page_content_origin(&self, page_index: usize, cx: &App) -> (f64, f64) {
        self.workspace
            .upgrade()
            .and_then(|ws| {
                ws.read(cx)
                    .state
                    .session
                    .cached_layout()
                    .and_then(|layout| layout.pages.get(page_index))
                    .map(|page| (page.content_rect.x0, page.content_rect.y0))
            })
            .unwrap_or((0.0, 0.0))
    }

    pub(super) fn snap_settings(&self, cx: &App) -> (bool, f64) {
        self.workspace
            .upgrade()
            .map(|ws| {
                let session = &ws.read(cx).state.session;
                (
                    session.snap_to_grid(),
                    f64::from(session.grid_config().sanitized().grid_spacing_pt),
                )
            })
            .unwrap_or((false, 18.0))
    }

    pub(super) fn update_hover_cursor(
        &mut self,
        page_idx: usize,
        page_pt: (f64, f64),
        event: &MouseMoveEvent,
        cx: &mut Context<Self>,
    ) {
        let next = self.compute_hover_cursor(page_idx, page_pt, event, cx);
        if next != self.hover_cursor {
            self.hover_cursor = next;
            cx.notify();
        }
    }

    pub(super) fn compute_hover_cursor(
        &self,
        page_idx: usize,
        page_pt: (f64, f64),
        event: &MouseMoveEvent,
        cx: &App,
    ) -> CursorStyle {
        if self
            .frame
            .as_ref()
            .is_some_and(|f| f.redaction_area_draw_mode)
        {
            return CursorStyle::Crosshair;
        }
        if let Some(frame) = self.frame.as_ref()
            && let Some(handle) = frame.hit_test_selected_drawing_handle(page_idx, page_pt)
        {
            return handle.cursor_style_rotated(frame.selected_drawing_rotation_deg);
        }
        if let Some(frame) = self.frame.as_ref()
            && let Some(handle) = hit_test_table_handle(
                &frame.table_handles,
                page_idx,
                page_pt,
                frame.geometry.zoom,
                false,
            )
        {
            return handle.cursor_style();
        }
        if let Some(frame) = self.frame.as_ref()
            && let Some(page) = frame.geometry.page_screen_rect(page_idx)
            && let Some(overlay) = frame
                .header_footer_overlays
                .iter()
                .find(|o| o.page_index == page_idx)
            && let Some(action) = hit_test_header_footer_pill(overlay, page_pt)
            && visible_header_footer_pills_for_page(frame, page, overlay, self.hovered_hf_target)
                .iter()
                .any(|p| {
                    p.primary_action == action
                        || p.secondary_action.as_ref() == Some(&action)
                        || matches!(
                            (&action, p.has_own_part),
                            (HeaderFooterPillAction::Remove { .. }, true)
                        )
                })
        {
            return CursorStyle::PointingHand;
        }
        let primary_mod = if cfg!(target_os = "macos") {
            event.modifiers.platform
        } else {
            event.modifiers.control
        };
        if let Some(ws_ent) = self.workspace.upgrade() {
            let session = &ws_ent.read(cx).state.session;
            if let Some(layout) = session.cached_layout() {
                if primary_mod && hyperlink_at_page_point(layout, page_idx, page_pt).is_some() {
                    return CursorStyle::PointingHand;
                }
                if hit_test_sdt_control_at_page_point(layout, page_idx, page_pt)
                    .is_some_and(|c| is_interactive_form_control_kind(&c.control_kind))
                {
                    return CursorStyle::PointingHand;
                }
                if hit_test_drawing_at_page_point(layout, page_idx, page_pt).is_some() {
                    return CursorStyle::PointingHand;
                }
            }
            if is_page_point_inside_cached_selection(session, page_idx, page_pt) {
                return CursorStyle::Arrow;
            }
        }
        CursorStyle::IBeam
    }

    pub(super) fn text_move_cursor_style(&self, drag: &TextMoveDragState, cx: &App) -> CursorStyle {
        if !drag.activated {
            return CursorStyle::Arrow;
        }
        if drag.copy_mode {
            return CursorStyle::DragCopy;
        }
        let is_self_drop = self.workspace.upgrade().is_some_and(|ws_ent| {
            let session = &ws_ent.read(cx).state.session;
            drag.target_caret.as_ref().is_some_and(|(target_pos, _)| {
                is_text_move_self_drop(
                    session,
                    &drag.source_story,
                    &drag.source_selection,
                    target_pos,
                    false,
                )
            })
        });
        if is_self_drop {
            CursorStyle::OperationNotAllowed
        } else {
            CursorStyle::Arrow
        }
    }

    pub(super) fn finish_text_move_on_workspace(
        &mut self,
        drag: TextMoveDragState,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(geometry) = self.frame.as_ref().map(|f| f.geometry.clone()) else {
            return;
        };
        let origin = self.last_canvas_origin_px.get();
        let wpt = (
            f64::from(f32::from(event.position.x)),
            f64::from(f32::from(event.position.y)),
        );
        let copy_mode = is_drag_copy_modifier(&event.modifiers);
        let mut changed_or_collapsed = false;
        let _ = self.workspace.update(cx, |ws, ws_cx| {
            match finish_text_move_drag(
                drag,
                &mut ws.state.session,
                &geometry,
                origin,
                Some(wpt),
                copy_mode,
            ) {
                Ok(TextMoveOutcome::Moved | TextMoveOutcome::Copied) => {
                    ws.state.sync_chrome_from_session();
                    ws.invalidate_document_caches();
                    ws.ensure_caret_visible();
                    ws_cx.notify();
                    changed_or_collapsed = true;
                }
                Ok(TextMoveOutcome::CollapsedClick) => {
                    ws_cx.notify();
                    changed_or_collapsed = true;
                }
                Ok(TextMoveOutcome::NoOp) => {}
                Err(err) => {
                    ws.state
                        .chrome
                        .set_status_banner(crate::state::StatusBannerKind::Error, err.to_string());
                    ws_cx.notify();
                }
            }
        });
        self.hover_cursor = CursorStyle::IBeam;
        if changed_or_collapsed {
            self.notify_ime_and_selection(window, cx);
        }
    }

    pub(super) fn maybe_apply_format_painter_on_workspace(&mut self, cx: &mut Context<Self>) {
        let _ = self.workspace.update(cx, |ws, ws_cx| {
            if ws.state.session.format_painter().active
                && !is_canvas_read_only(&ws.state.session)
                && let Ok(cmd_id) = CommandId::new("edit.formatPainterApply")
                && let Ok(outcome) = ws
                    .state
                    .session
                    .execute_command(CommandRequest::new(cmd_id, serde_json::json!({})))
            {
                if outcome.changed {
                    ws.invalidate_document_caches();
                }
                ws.state.sync_chrome_from_session();
                ws_cx.notify();
            }
        });
    }

    pub(super) fn on_mouse_up(
        &mut self,
        event: &MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let show_on_click = self.pending_mini_toolbar_on_mouse_up;
        self.pending_mini_toolbar_on_mouse_up = false;
        let Some(drag) = self.pointer_drag.take() else {
            if show_on_click {
                self.maybe_apply_format_painter_on_workspace(cx);
                let _ = self.workspace.update(cx, |ws, ws_cx| {
                    ws.pending_mini_toolbar_show = true;
                    ws_cx.notify();
                });
            }
            return;
        };
        match drag {
            CanvasPointerDrag::TextSelect { .. } => {
                self.maybe_apply_format_painter_on_workspace(cx);
                let _ = self.workspace.update(cx, |ws, ws_cx| {
                    ws.pending_mini_toolbar_show = true;
                    ws_cx.notify();
                });
            }
            CanvasPointerDrag::TextMove(text_drag) => {
                self.finish_text_move_on_workspace(*text_drag, event, window, cx);
            }
            CanvasPointerDrag::RedactionArea {
                page_index,
                start_page_pt,
                current_page_pt,
            } => {
                let page_size = self
                    .frame
                    .as_ref()
                    .and_then(|f| f.geometry.page_screen_rect(page_index))
                    .map_or((612.0, 792.0), |p| (p.width_pt, p.height_pt));
                let rect =
                    normalized_redaction_area_rect(start_page_pt, current_page_pt, page_size);
                if rect.width() >= 4.0 && rect.height() >= 4.0 {
                    let _ = self.workspace.update(cx, |ws, ws_cx| {
                        let cat = catalog(ws.state.session.locale());
                        let cmd = ws.dialog_host.redaction.build_add_rect_command_for_bounds(
                            page_index,
                            rect.x0,
                            rect.y0,
                            rect.width(),
                            rect.height(),
                            cat,
                        );
                        ws.state.chrome.show_redaction_preview = true;
                        ws.dialog_host.redaction.show_preview = true;
                        ws.state.chrome.redaction_area_draw_mode = false;
                        crate::ui::dialogs::privacy_dialogs::execute_redact_command(
                            ws, cmd, None, ws_cx,
                        );
                    });
                    self.hover_cursor = CursorStyle::IBeam;
                } else {
                    self.hover_cursor = CursorStyle::Crosshair;
                }
                cx.notify();
            }
            CanvasPointerDrag::Drawing {
                drawing_id,
                page_index,
                handle,
                initial_rect,
                unrotated_rect,
                base_rotation_deg,
                start_page_pt,
                raw_delta_pt,
                is_floating,
                ..
            } => {
                let delta = if !is_non_zero_rotation(base_rotation_deg)
                    || handle == DrawingHandleKind::Anchor
                {
                    let (snap_enabled, grid_spacing_pt) = self.snap_settings(cx);
                    let origin_pt = self.page_content_origin(page_index, cx);
                    snap_drawing_drag_delta_with_origin(
                        initial_rect,
                        handle,
                        raw_delta_pt,
                        is_floating,
                        DrawingSnapGrid {
                            origin_pt,
                            spacing_pt: grid_spacing_pt,
                            enabled: snap_enabled,
                            alt_bypass: event.modifiers.alt,
                        },
                    )
                } else {
                    raw_delta_pt
                };
                let constrain = if handle == DrawingHandleKind::Rotate {
                    is_drawing_rotation_snap_modifier(&event.modifiers)
                } else {
                    is_drawing_resize_constrain_modifier(&event.modifiers)
                };
                let moved = if handle == DrawingHandleKind::Rotate {
                    let current_pt = (
                        start_page_pt.0 + raw_delta_pt.0,
                        start_page_pt.1 + raw_delta_pt.1,
                    );
                    let target_deg = preview_drawing_rotation_deg(
                        unrotated_rect,
                        base_rotation_deg,
                        start_page_pt,
                        current_pt,
                        constrain,
                    );
                    raw_delta_pt.0.hypot(raw_delta_pt.1) > 1.5
                        || (target_deg - normalize_rotation_deg(base_rotation_deg)).abs() > 0.05
                } else {
                    delta.0.hypot(delta.1) > 1.5
                };
                if moved {
                    let args = DrawingDragCommitArgs {
                        drawing_id,
                        kind: handle,
                        unrotated_rect,
                        rotation_deg: base_rotation_deg,
                        start_page_pt,
                        page_delta_pt: if handle == DrawingHandleKind::Rotate {
                            raw_delta_pt
                        } else {
                            delta
                        },
                        constrain,
                    };
                    let _ = self.workspace.update(cx, |ws, ws_cx| {
                        if !is_canvas_read_only(&ws.state.session)
                            && commit_drawing_drag_rotated(&mut ws.state.session, args)
                                .unwrap_or(false)
                        {
                            ws.invalidate_document_caches();
                        }
                        ws_cx.notify();
                    });
                    self.notify_ime_and_selection(window, cx);
                }
            }
            CanvasPointerDrag::TableResize {
                handle,
                handles,
                preview,
                start_page_pt,
                current_page_pt,
                ..
            } => {
                let moved = match handle {
                    TableHandleKind::ColumnBorder { .. } => {
                        (current_page_pt.0 - start_page_pt.0).abs() > 0.5
                    }
                    TableHandleKind::RowBorder { .. } => {
                        (current_page_pt.1 - start_page_pt.1).abs() > 0.5
                    }
                    _ => false,
                };
                if moved {
                    let _ = self.workspace.update(cx, |ws, ws_cx| {
                        if !is_canvas_read_only(&ws.state.session)
                            && commit_table_resize(&mut ws.state.session, &handles, &preview)
                                .unwrap_or(false)
                        {
                            ws.state.sync_chrome_from_session();
                            ws.invalidate_document_caches();
                        }
                        ws_cx.notify();
                    });
                    self.notify_ime_and_selection(window, cx);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn on_scroll(
        &mut self,
        event: &ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !(event.modifiers.control || event.modifiers.platform) {
            return;
        }
        cx.stop_propagation();
        window.prevent_default();
        let delta_y = scroll_delta_y(event.delta);
        if !delta_y.is_finite() || delta_y == 0.0 {
            return;
        }
        if let Some(ws) = self.workspace.upgrade() {
            ws.update(cx, |ws, ws_cx| {
                let next_zoom = compute_wheel_zoom(ws.state.session.zoom(), delta_y);
                ws.activate_chrome_slot("view.zoom", Some(json!(next_zoom)), window, ws_cx);
            });
        }
    }
}
