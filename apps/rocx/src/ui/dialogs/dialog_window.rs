use super::*;

pub(super) struct DialogWindowView {
    pub(super) workspace: Entity<AppWorkspaceView>,
    pub(super) dialog: ActiveDialog,
    pub(super) is_modeless_edition: bool,
    pub(super) focus_handle: FocusHandle,
    pub(super) show_mnemonics: bool,
    pub(super) last_recorded_origin: Option<(f32, f32)>,
    pub(super) _workspace_obs: Subscription,
}

impl DialogWindowView {
    pub(super) fn new(
        workspace: Entity<AppWorkspaceView>,
        dialog: ActiveDialog,
        cx: &mut Context<Self>,
    ) -> Self {
        let _workspace_obs = cx.observe(&workspace, |_, _, cx| cx.notify());
        Self {
            workspace,
            dialog,
            is_modeless_edition: false,
            focus_handle: cx.focus_handle(),
            show_mnemonics: false,
            last_recorded_origin: None,
            _workspace_obs,
        }
    }

    pub(super) fn new_modeless_edition(
        workspace: Entity<AppWorkspaceView>,
        cx: &mut Context<Self>,
    ) -> Self {
        let _workspace_obs = cx.observe(&workspace, |_, _, cx| cx.notify());
        Self {
            workspace,
            dialog: ActiveDialog::EditionAction,
            is_modeless_edition: true,
            focus_handle: cx.focus_handle(),
            show_mnemonics: false,
            last_recorded_origin: None,
            _workspace_obs,
        }
    }

    pub(super) fn shortcuts_bypassed(&self, cx: &App) -> bool {
        let host = &self.workspace.read(cx).dialog_host;
        let capturing = host.settings.capturing_shortcut
            || (host.new_style.active_sub_editor
                == Some(style_format_editors::StyleSubEditor::ShortcutKey)
                && host.new_style.format.shortcut.capturing)
            || (host.modify_style.active_sub_editor
                == Some(style_format_editors::StyleSubEditor::ShortcutKey)
                && host.modify_style.format.shortcut.capturing);
        should_bypass_dialog_shortcuts(self.dialog, capturing)
    }

    pub(super) fn handle_escape_in_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = self.dialog;
        let is_modeless = self.is_modeless_edition;
        self.workspace.update(cx, |ws, ws_cx| {
            if is_modeless {
                close_modeless_edition_dialog(ws, window, ws_cx);
                return;
            }
            if dialog == ActiveDialog::NewStyle
                && style_format_editors::cancel_style_sub_editor(
                    ws,
                    style_format_editors::StyleEditorHostKind::New,
                    window,
                    ws_cx,
                )
            {
                return;
            }
            if dialog == ActiveDialog::ModifyStyle
                && style_format_editors::cancel_style_sub_editor(
                    ws,
                    style_format_editors::StyleEditorHostKind::Modify,
                    window,
                    ws_cx,
                )
            {
                return;
            }
            if dialog == ActiveDialog::ColorPicker {
                color_picker::cancel_color_picker_dialog(ws, window, ws_cx);
            } else if dialog == ActiveDialog::ConvertToMasterDocument
                && ws.dialog_host.convert_master.is_converting
            {
                // Ignore Escape while background conversion is actively writing files.
            } else {
                cancel_pending_prompt_state_for_dialog(ws, dialog, ws_cx);
                close_active_modal(ws, window, ws_cx);
            }
        });
    }

    pub(super) fn handle_modifiers_changed(
        &mut self,
        ev: &gpui_kit::ModifiersChangedEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = mnemonics::next_alt_mnemonic_reveal(&ev.modifiers, self.shortcuts_bypassed(cx));
        if self.show_mnemonics != next {
            self.show_mnemonics = next;
            cx.notify();
        }
    }

    pub(super) fn handle_capture_key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let bypassed = self.shortcuts_bypassed(cx);
        if bypassed {
            if self.show_mnemonics {
                self.show_mnemonics = false;
                cx.notify();
            }
            return;
        }
        if is_bare_f1_keystroke(&ev.keystroke) {
            let locale = self.workspace.read(cx).state.session.locale();
            if let Some(url) = crate::ui::help::dialog_help_url(self.dialog, locale) {
                cx.open_url(&url);
                cx.stop_propagation();
                window.prevent_default();
            }
            return;
        }
        let dialog = self.dialog;
        if let Some(reverse) = mnemonics::is_dialog_ctrl_tab(&ev.keystroke, bypassed) {
            let handled = self.workspace.update(cx, |ws, ws_cx| {
                mnemonics::handle_dialog_ctrl_tab(ws, dialog, reverse, ws_cx)
            });
            if handled {
                cx.stop_propagation();
                window.prevent_default();
            }
            return;
        }
        let replace_mode = self
            .workspace
            .read(cx)
            .dialog_host
            .find_replace
            .replace_mode;
        if let Some(action) = mnemonics::resolve_mnemonic_action(
            dialog,
            replace_mode,
            &ev.keystroke,
            bypassed,
            mnemonics::current_key_platform(),
        ) {
            self.show_mnemonics = false;
            let is_modeless = self.is_modeless_edition;
            self.workspace.update(cx, |ws, ws_cx| {
                if is_modeless {
                    match action {
                        mnemonics::DialogMnemonicAction::Cancel => {
                            close_modeless_edition_dialog(ws, window, ws_cx);
                        }
                        mnemonics::DialogMnemonicAction::Confirm => {
                            ws.execute_edition_action_for_slot(
                                EditionActionSlot::Modeless,
                                window,
                                ws_cx,
                            );
                        }
                        _ => {
                            mnemonics::dispatch_dialog_mnemonic(ws, dialog, action, window, ws_cx);
                        }
                    }
                } else {
                    mnemonics::dispatch_dialog_mnemonic(ws, dialog, action, window, ws_cx);
                }
            });
            cx.stop_propagation();
            window.prevent_default();
        }
    }

    pub(super) fn handle_input_escape_action(
        &mut self,
        _: &InputEscape,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.shortcuts_bypassed(cx) {
            return;
        }
        self.handle_escape_in_dialog(window, cx);
        cx.stop_propagation();
        window.prevent_default();
    }

    pub(super) fn handle_key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.shortcuts_bypassed(cx) {
            return;
        }
        if crate::keymap_bridge::is_escape_key(&ev.keystroke.key)
            && !ev.keystroke.modifiers.control
            && !ev.keystroke.modifiers.alt
            && !ev.keystroke.modifiers.platform
        {
            self.handle_escape_in_dialog(window, cx);
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        let key = ev.keystroke.key.as_str();
        if (key.eq_ignore_ascii_case("enter") || key.eq_ignore_ascii_case("return"))
            && !ev.keystroke.modifiers.shift
            && !ev.keystroke.modifiers.control
            && !ev.keystroke.modifiers.alt
        {
            let dialog = self.dialog;
            if !allows_background_enter(dialog) {
                return;
            }
            let is_modeless = self.is_modeless_edition;
            self.workspace.update(cx, |ws, ws_cx| {
                if is_modeless {
                    ws.execute_edition_action_for_slot(EditionActionSlot::Modeless, window, ws_cx);
                } else {
                    confirm_and_close_dialog(ws, dialog, window, ws_cx);
                }
            });
        }
    }
}

impl gpui_kit::Focusable for DialogWindowView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for DialogWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wb = window.bounds();
        let cur_origin = (f32::from(wb.origin.x), f32::from(wb.origin.y));
        if self.last_recorded_origin != Some(cur_origin) {
            self.last_recorded_origin = Some(cur_origin);
            let dialog = self.dialog;
            let is_modeless = self.is_modeless_edition;
            self.workspace.update(cx, |ws, ws_cx| {
                if is_modeless {
                    capture_modeless_edition_placement_from_window(ws, window, ws_cx);
                } else {
                    capture_dialog_placement_from_window(ws, &dialog, window, ws_cx);
                }
            });
        }

        let has_drops = !self
            .workspace
            .read(cx)
            .dialog_host
            .pending_gpu_drops
            .is_empty();
        if has_drops {
            self.workspace.update(cx, |ws, _| {
                ws.drain_dialog_gpu_drops(window);
            });
        }

        let show_mnemonics = self.show_mnemonics && !self.shortcuts_bypassed(cx);
        let weak_ws = self.workspace.downgrade();
        let ws = self.workspace.read(cx);
        let locale = ws.state.session.locale();
        let cat = catalog(locale);
        let (body_items, footer) = mnemonics::with_dialog_mnemonics_scope(show_mnemonics, || {
            if self.is_modeless_edition {
                edition_action_dialog::build_edition_action_dialog_for_slot(
                    ws,
                    EditionActionSlot::Modeless,
                    weak_ws,
                    cat,
                    cx,
                )
            } else {
                build_dialog_content_and_footer(ws, self.dialog, weak_ws, cat, cx)
            }
        });
        let help_url = crate::ui::help::dialog_help_url(self.dialog, locale);
        let help_btn = help_url.map(|url| {
            mnemonics::button_with_mnemonic(
                "dlg-help",
                Some('H'),
                &cat.translate("help.dialogButton"),
                show_mnemonics,
                cx,
            )
            .outline()
            .icon(lucide_15_icon(IconName::CircleQuestionMark))
            .tooltip(cat.translate("help.dialogTooltip"))
            .on_click(move |_, _, app| app.open_url(&url))
        });

        let body_container = v_flex()
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden()
            .w_full()
            .min_w_0()
            .px_5()
            .pt_4()
            .pb_2()
            .gap_3()
            .children(body_items)
            .into_any_element();

        let footer_row = h_flex()
            .flex_wrap()
            .flex_row_dir(cx)
            .items_center()
            .justify_between()
            .gap_3()
            .pt_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .w_full()
            .children(help_btn)
            .child(div().flex_1().min_w_0().child(footer));

        if window.focused(cx).is_none() {
            window.focus(&self.focus_handle, cx);
        }

        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .track_focus(&self.focus_handle)
            .on_modifiers_changed(cx.listener(Self::handle_modifiers_changed))
            .capture_key_down(cx.listener(Self::handle_capture_key_down))
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_action(cx.listener(Self::handle_input_escape_action))
            .child(body_container)
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .px_5()
                    .pb_4()
                    .pt_1()
                    .child(footer_row),
            )
    }
}

pub(super) fn allows_background_enter(dialog: ActiveDialog) -> bool {
    !matches!(
        dialog,
        ActiveDialog::MailMerge
            | ActiveDialog::ZoteroCitation
            | ActiveDialog::ZoteroPrefs
            | ActiveDialog::ZoteroUnlinkConfirm
            | ActiveDialog::PrivacyInspector
            | ActiveDialog::ExportRedactedPdf
            | ActiveDialog::RecoveryPrompt
            | ActiveDialog::BatchExport
            | ActiveDialog::UnsavedChangesPrompt
            | ActiveDialog::MarkdownSaveLossPrompt
            | ActiveDialog::OdtSaveLossPrompt
            | ActiveDialog::ExportLossPrompt
            | ActiveDialog::ConvertToMasterPrompt
            | ActiveDialog::ConvertToMasterDocument
            | ActiveDialog::LibraryBatchRename
            | ActiveDialog::MultiOpenPrompt
    )
}
