use super::*;

pub(super) fn handle_style_shortcut_recorder_key_down(
    view: &mut AppWorkspaceView,
    target: StyleEditorHostKind,
    ev: &KeyDownEvent,
    window: &mut Window,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    let plat = current_key_platform();
    let capturing = match target {
        StyleEditorHostKind::New => view.dialog_host.new_style.format.shortcut.capturing,
        StyleEditorHostKind::Modify => view.dialog_host.modify_style.format.shortcut.capturing,
    };
    if !capturing {
        let mods = &ev.keystroke.modifiers;
        let key_lower = ev.keystroke.key.trim().to_ascii_lowercase();
        if !mods.control
            && !mods.alt
            && !mods.platform
            && !mods.shift
            && matches!(key_lower.as_str(), "enter" | "return" | "space" | " ")
        {
            mutate_host_target(view, target, |t| t.format.shortcut.capturing = true);
            cx.stop_propagation();
            window.prevent_default();
            cx.notify();
        }
        return;
    }
    if crate::keymap_bridge::is_escape_key(&ev.keystroke.key) {
        mutate_host_target(view, target, |t| t.format.shortcut.capturing = false);
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
        return;
    }
    if crate::keymap_bridge::is_windows_alt_gr_text(&ev.keystroke, plat) {
        cx.stop_propagation();
        window.prevent_default();
        return;
    }
    if let Some(chord) = crate::keymap_bridge::gpui_keystroke_to_chord(&ev.keystroke, plat) {
        mutate_host_target(view, target, |t| {
            t.format.shortcut.pending_chord = Some(chord);
            t.format.shortcut.capturing = false;
        });
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
    }
}

pub(super) fn build_shortcut_sub_editor(
    ws: &AppWorkspaceView,
    target: StyleEditorHostKind,
    style_id: &str,
    sc: &StyleShortcutDraft,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let mut items = Vec::new();
    let plat = current_key_platform();
    items.extend(info_banner(
        Some(
            cat.translate("stylesDialog.fmtShortcut.docScopeNote")
                .as_str(),
        ),
        cx,
    ));

    let current_txt = sc
        .shortcut
        .map(|c| format_chord(plat, c))
        .unwrap_or_else(|| cat.translate("dialogs.paragraph.specialNone"));
    items.push(form_row(
        cat.translate("stylesDialog.fmtShortcut.currentKeys"),
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .line_height(gpui_kit::relative(1.4))
            .text_color(cx.theme().foreground)
            .child(current_txt)
            .into_any_element(),
        cx,
    ));

    let prompt = if sc.capturing {
        cat.translate("dialogs.settings.keyboardCapturing")
    } else if let Some(pending) = sc.pending_chord {
        format!(
            "{} — {}",
            format_chord(plat, pending),
            cat.translate("dialogs.settings.keyboardCapturePrompt")
        )
    } else {
        cat.translate("dialogs.settings.keyboardCapturePrompt")
    };
    let w_click = weak.clone();
    let w_key = weak.clone();
    let mut recorder = h_flex()
        .id("style-kbd-recorder")
        .tab_index(0)
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .w_full()
        .px_3()
        .py_2()
        .rounded_md()
        .border_1()
        .border_color(if sc.capturing {
            cx.theme().primary
        } else {
            cx.theme().border
        })
        .bg(if sc.capturing {
            cx.theme().primary.opacity(0.08)
        } else {
            cx.theme().secondary
        })
        .cursor_pointer()
        .text_xs()
        .line_height(gpui_kit::relative(1.4))
        .text_color(cx.theme().foreground)
        .child(prompt)
        .on_mouse_down(MouseButton::Left, move |_, window, app| {
            let _ = w_click.update(app, |view, cx| {
                mutate_host_target(view, target, |t| t.format.shortcut.capturing = true);
                if let Some(focus) = view.dialog_host.keyboard_recorder_focus.clone() {
                    window.focus(&focus, cx);
                }
                cx.notify();
            });
        })
        .on_key_down(move |ev: &KeyDownEvent, window, app| {
            let _ = w_key.update(app, |view, cx| {
                handle_style_shortcut_recorder_key_down(view, target, ev, window, cx);
            });
        });
    if let Some(focus) = &ws.dialog_host.keyboard_recorder_focus {
        recorder = recorder.track_focus(focus);
    }
    items.push(form_row(
        cat.translate("dialogs.settings.keyboardShortcutCol"),
        recorder.into_any_element(),
        cx,
    ));

    if let Some(conflict) = sc.conflict(style_id, plat, &ws.state.settings.custom_shortcuts) {
        let chord_str = format_chord(plat, conflict.chord);
        let warn = fmt_key(
            cat,
            "stylesDialog.fmtShortcut.conflict",
            &[("chord", &chord_str), ("target", &conflict.description)],
        );
        items.extend(info_banner(Some(warn.as_str()), cx));
    }

    let w_assign = weak.clone();
    let w_rm = weak.clone();
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .gap_2()
            .child(
                Button::new("sfmt-kbd-assign")
                    .small()
                    .primary()
                    .disabled(sc.pending_chord.is_none())
                    .label(cat.translate("dialogs.settings.keyboardReassign"))
                    .on_click(move |_, _, app| {
                        let _ = w_assign.update(app, |v, cx| {
                            mutate_host_target(v, target, |t| {
                                if let Some(chord) = t.format.shortcut.pending_chord {
                                    t.format.shortcut.shortcut = Some(chord);
                                    t.format.shortcut.dirty = true;
                                    t.format.shortcut.capturing = false;
                                }
                            });
                            cx.notify();
                        });
                    }),
            )
            .child(
                Button::new("sfmt-kbd-remove")
                    .small()
                    .outline()
                    .disabled(sc.shortcut.is_none())
                    .label(cat.translate("dialogs.settings.keyboardResetSelected"))
                    .on_click(move |_, _, app| {
                        let _ = w_rm.update(app, |v, cx| {
                            mutate_host_target(v, target, |t| {
                                t.format.shortcut.shortcut = None;
                                t.format.shortcut.pending_chord = None;
                                t.format.shortcut.dirty = true;
                                t.format.shortcut.capturing = false;
                            });
                            cx.notify();
                        });
                    }),
            )
            .into_any_element(),
    );

    let _ = BTreeSet::<String>::new();
    items
}
