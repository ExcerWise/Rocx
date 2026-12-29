use super::*;

impl DocumentCanvasView {
    pub(super) fn try_handle_inline_form_key_or_escape(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if is_escape_key(&event.keystroke.key) && self.inline_form_picker.is_some() {
            self.inline_form_picker = None;
            cx.stop_propagation();
            window.prevent_default();
            cx.notify();
            return true;
        }
        let Some(forward) = form_tab_key_direction(&event.keystroke) else {
            return false;
        };
        let handled = self
            .workspace
            .update(cx, |ws, ws_cx| {
                match try_handle_form_tab_key(&mut ws.state.session, forward) {
                    Ok(true) => {
                        ws.state.sync_chrome_from_session();
                        ws.invalidate_document_caches();
                        ws.ensure_caret_visible();
                        ws_cx.notify();
                        true
                    }
                    Ok(false) => false,
                    Err(err) => {
                        let msg = localized_command_error(ws.state.session.locale(), &err);
                        ws.announce_command_error(msg);
                        true
                    }
                }
            })
            .unwrap_or(false);
        if handled {
            self.inline_form_picker = None;
            self.notify_ime_and_selection(window, cx);
            cx.stop_propagation();
            window.prevent_default();
            cx.notify();
        }
        handled
    }

    pub(super) fn try_handle_interactive_form_click(
        &mut self,
        page_idx: usize,
        page_pt: (f64, f64),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let outcome = self
            .workspace
            .update(cx, |ws, ws_cx| {
                let layout = ws.state.session.ensure_layout().ok()?;
                let ctl = hit_test_sdt_control_at_page_point(layout, page_idx, page_pt)?;
                if !is_interactive_form_control_kind(&ctl.control_kind) {
                    return None;
                }
                let out = apply_canvas_form_click(&mut ws.state.session, page_idx, page_pt)?;
                match &out {
                    CanvasFormClickOutcome::CheckboxToggled { .. } => {
                        ws.state.sync_chrome_from_session();
                        ws.invalidate_document_caches();
                        ws_cx.notify();
                    }
                    CanvasFormClickOutcome::Blocked { reason_key, .. } => {
                        ws.state.chrome.set_status_banner(
                            crate::state::StatusBannerKind::Warning,
                            catalog(ws.state.session.locale()).translate(reason_key),
                        );
                        ws_cx.notify();
                    }
                    CanvasFormClickOutcome::OpenPicker(_)
                    | CanvasFormClickOutcome::Focused { .. } => {
                        ws.state.sync_chrome_from_session();
                        ws_cx.notify();
                    }
                }
                Some(out)
            })
            .ok()
            .flatten();
        match outcome {
            Some(CanvasFormClickOutcome::OpenPicker(picker)) => {
                self.sync_inline_form_picker_input(&picker, window, cx);
                self.inline_form_picker = Some(picker);
                true
            }
            Some(
                CanvasFormClickOutcome::CheckboxToggled { .. }
                | CanvasFormClickOutcome::Blocked { .. },
            ) => {
                self.inline_form_picker = None;
                true
            }
            Some(CanvasFormClickOutcome::Focused { .. }) | None => {
                self.inline_form_picker = None;
                false
            }
        }
    }

    pub(super) fn sync_inline_form_picker_input(
        &mut self,
        picker: &InlineFormPickerState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if picker.kind == InlineFormPickerKind::DropDownList {
            return;
        }
        let ph_key = if picker.kind == InlineFormPickerKind::Date {
            "formPicker.dateInput"
        } else {
            "formPicker.customValue"
        };
        let ph = self
            .workspace
            .upgrade()
            .map(|ws| catalog(ws.read(cx).state.session.locale()).translate(ph_key))
            .unwrap_or_else(|| "Enter value…".to_owned());
        let entity = match &self.inline_form_picker_input {
            Some(existing) => existing.clone(),
            None => {
                let ent = cx.new(|cx| InputState::new(window, cx));
                self.inline_form_picker_input = Some(ent.clone());
                ent
            }
        };
        let text = picker.input_text.clone();
        entity.update(cx, |input, cx| {
            input.set_placeholder(ph, window, cx);
            input.set_value(text, window, cx);
        });
    }

    pub(super) fn commit_inline_form_picker_choice(
        &mut self,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = self.inline_form_picker.clone() else {
            return;
        };
        let res = self.workspace.update(cx, |ws, ws_cx| {
            let out = apply_inline_form_picker_choice(&mut ws.state.session, &picker, &value);
            match out {
                Ok(()) => {
                    ws.state.sync_chrome_from_session();
                    ws.invalidate_document_caches();
                    ws_cx.notify();
                    Ok(())
                }
                Err(err) => {
                    let msg = localized_command_error(ws.state.session.locale(), &err);
                    ws.announce_command_error(msg.clone());
                    Err(msg)
                }
            }
        });
        match res {
            Ok(Ok(())) => {
                self.inline_form_picker = None;
                self.notify_ime_and_selection(window, cx);
                cx.notify();
            }
            Ok(Err(msg)) => {
                if let Some(p) = &mut self.inline_form_picker {
                    p.validation_error = Some(msg);
                }
                cx.notify();
            }
            Err(_) => {}
        }
    }

    pub(super) fn commit_inline_form_picker_date(
        &mut self,
        raw_date: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = self.inline_form_picker.clone() else {
            return;
        };
        let res = self.workspace.update(cx, |ws, ws_cx| {
            let out = apply_inline_form_picker_date(&mut ws.state.session, &picker, &raw_date);
            match out {
                Ok(()) => {
                    ws.state.sync_chrome_from_session();
                    ws.invalidate_document_caches();
                    ws_cx.notify();
                    Ok(())
                }
                Err(err) => {
                    let msg = localized_command_error(ws.state.session.locale(), &err);
                    ws.announce_command_error(msg.clone());
                    Err(msg)
                }
            }
        });
        match res {
            Ok(Ok(())) => {
                self.inline_form_picker = None;
                self.notify_ime_and_selection(window, cx);
                cx.notify();
            }
            Ok(Err(msg)) => {
                if let Some(p) = &mut self.inline_form_picker {
                    p.validation_error = Some(msg);
                }
                cx.notify();
            }
            Err(_) => {}
        }
    }

    pub(super) fn render_inline_form_picker_overlay(
        &self,
        frame: &CanvasRenderFrame,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let picker = self.inline_form_picker.as_ref()?;
        let page = frame.geometry.page_screen_rect(picker.page_index)?;
        let ws_ent = self.workspace.upgrade()?;
        let cat = catalog(ws_ent.read(cx).state.session.locale());
        let z = frame.geometry.zoom.max(0.1);
        let origin = self.last_canvas_origin_px.get();
        let left_px = (origin.0 + page.screen_x_px + picker.anchor_rect_pt.x0 * z) as f32;
        let top_px = (origin.1
            + page.screen_y_px
            + (picker.anchor_rect_pt.y1 - page.visible_y_min_pt) * z
            + 4.0) as f32;

        let mut card = v_flex()
            .id("inline-form-picker-popover")
            .w(px(260.0))
            .gap_1p5()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .shadow_md()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            });
        if let Some(err) = &picker.validation_error {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .child(err.clone()),
            );
        }
        card = match picker.kind {
            InlineFormPickerKind::DropDownList => self.fill_dropdown_picker(card, picker, cat, cx),
            InlineFormPickerKind::ComboBox => self.fill_combobox_picker(card, picker, cat, cx),
            InlineFormPickerKind::Date => self.fill_date_picker(card, cat, cx),
        };
        let placed = anchored()
            .anchor(Anchor::TopLeft)
            .snap_to_window_with_margin(px(8.0))
            .position(point(px(left_px), px(top_px)))
            .child(card);
        Some(
            deferred(placed)
                .with_priority(POPUP_PRIORITY)
                .into_any_element(),
        )
    }

    pub(super) fn fill_dropdown_picker(
        &self,
        card: gpui_kit::Stateful<gpui_kit::Div>,
        picker: &InlineFormPickerState,
        cat: &Catalog,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        if picker.items.is_empty() {
            return card.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("formPicker.noItems")),
            );
        }
        let mut list = v_flex().max_h(px(200.0)).overflow_y_scrollbar().gap_0p5();
        for (idx, (disp, val)) in picker.items.iter().enumerate() {
            let active = picker.current_value == *val || picker.current_value == *disp;
            let choice = val.clone();
            let row = div()
                .id(SharedString::from(format!("form-picker-opt-{idx}")))
                .px_2()
                .py_1()
                .rounded_sm()
                .cursor_pointer()
                .text_xs()
                .when(active, |d| d.bg(cx.theme().accent))
                .hover(|d| d.bg(cx.theme().accent))
                .child(disp.clone())
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.commit_inline_form_picker_choice(choice.clone(), window, cx);
                }));
            list = list.child(row);
        }
        card.child(list)
    }

    pub(super) fn fill_combobox_picker(
        &self,
        mut card: gpui_kit::Stateful<gpui_kit::Div>,
        picker: &InlineFormPickerState,
        cat: &Catalog,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        if let Some(input) = self.inline_form_picker_input.clone() {
            let inp_apply = input.clone();
            card = card.child(
                h_flex()
                    .flex_row_dir(cx)
                    .gap_1()
                    .child(div().flex_1().child(Input::new(&input).xsmall()))
                    .child(
                        Button::new("form-picker-combo-apply")
                            .primary()
                            .xsmall()
                            .label(cat.translate("formPicker.apply"))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                let text = inp_apply.read(cx).value().to_string();
                                view.commit_inline_form_picker_choice(text, window, cx);
                            })),
                    ),
            );
        }
        self.fill_dropdown_picker(card, picker, cat, cx)
    }

    pub(super) fn fill_date_picker(
        &self,
        mut card: gpui_kit::Stateful<gpui_kit::Div>,
        cat: &Catalog,
        cx: &mut Context<Self>,
    ) -> gpui_kit::Stateful<gpui_kit::Div> {
        if let Some(input) = self.inline_form_picker_input.clone() {
            let inp_apply = input.clone();
            card = card.child(
                h_flex()
                    .flex_row_dir(cx)
                    .gap_1()
                    .child(div().flex_1().child(Input::new(&input).xsmall()))
                    .child(
                        Button::new("form-picker-date-apply")
                            .primary()
                            .xsmall()
                            .label(cat.translate("formPicker.apply"))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                let text = inp_apply.read(cx).value().to_string();
                                view.commit_inline_form_picker_date(text, window, cx);
                            })),
                    ),
            );
        }
        card.child(
            Button::new("form-picker-date-today")
                .outline()
                .xsmall()
                .label(cat.translate("formPicker.today"))
                .on_click(cx.listener(|view, _, window, cx| {
                    let today = today_iso_date();
                    view.commit_inline_form_picker_date(today, window, cx);
                })),
        )
    }
}
