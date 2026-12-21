use super::*;

pub(super) fn handle_recorder_key_down(
    view: &mut AppWorkspaceView,
    ev: &KeyDownEvent,
    window: &mut Window,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    if !view.dialog_host.settings.capturing_shortcut {
        let mods = &ev.keystroke.modifiers;
        let key_lower = ev.keystroke.key.trim().to_ascii_lowercase();
        if !mods.control
            && !mods.alt
            && !mods.platform
            && !mods.shift
            && matches!(key_lower.as_str(), "enter" | "return" | "space" | " ")
        {
            view.dialog_host.settings.capturing_shortcut = true;
            view.dialog_host.settings.pending_conflict = None;
            view.dialog_host.settings.validation_error = None;
            cx.stop_propagation();
            window.prevent_default();
            cx.notify();
        }
        return;
    }
    if crate::keymap_bridge::is_escape_key(&ev.keystroke.key) {
        view.dialog_host.settings.capturing_shortcut = false;
        view.dialog_host.settings.pending_conflict = None;
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
        return;
    }
    let plat = crate::keymap_bridge::current_key_platform();
    if crate::keymap_bridge::is_windows_alt_gr_text(&ev.keystroke, plat) {
        cx.stop_propagation();
        window.prevent_default();
        return;
    }
    if let Some(chord) = crate::keymap_bridge::gpui_keystroke_to_chord(&ev.keystroke, plat) {
        let c = catalog(view.state.session.locale());
        view.dialog_host
            .settings
            .handle_captured_chord(plat, chord, c);
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
    }
}

pub(super) fn build_keyboard_recorder_box(
    ws: &AppWorkspaceView,
    selected: Option<&EffectiveShortcutEntry>,
    platform: KeyPlatform,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let st = &ws.dialog_host.settings;
    let Some(entry) = selected else {
        return div()
            .w_full()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("dialogs.settings.keyboardNoSelection"))
            .into_any_element();
    };

    let prompt = if st.capturing_shortcut {
        cat.translate("dialogs.settings.keyboardCapturing")
    } else if let Some(chord) = entry.effective_chord {
        format!(
            "{} — {}",
            format_chord(platform, chord),
            cat.translate("dialogs.settings.keyboardCapturePrompt")
        )
    } else {
        cat.translate("dialogs.settings.keyboardCapturePrompt")
    };

    let w_click = weak.clone();
    let w_key = weak.clone();
    let mut box_el = h_flex()
        .id("settings-kbd-recorder")
        .tab_index(0)
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .w_full()
        .px_3()
        .py_2()
        .rounded_md()
        .border_1()
        .border_color(if st.capturing_shortcut {
            cx.theme().primary
        } else {
            cx.theme().border
        })
        .bg(if st.capturing_shortcut {
            cx.theme().primary.opacity(0.08)
        } else {
            cx.theme().secondary
        })
        .cursor_pointer()
        .text_xs()
        .text_color(cx.theme().foreground)
        .child(prompt)
        .on_mouse_down(MouseButton::Left, move |_, window, app| {
            let _ = w_click.update(app, |view, cx| {
                view.dialog_host.settings.capturing_shortcut = true;
                view.dialog_host.settings.pending_conflict = None;
                view.dialog_host.settings.validation_error = None;
                if let Some(focus) = view.dialog_host.keyboard_recorder_focus.clone() {
                    window.focus(&focus, cx);
                }
                cx.notify();
            });
        })
        .on_key_down(move |ev: &KeyDownEvent, window, app| {
            let _ = w_key.update(app, |view, cx| {
                handle_recorder_key_down(view, ev, window, cx);
            });
        });
    if let Some(focus) = &ws.dialog_host.keyboard_recorder_focus {
        box_el = box_el.track_focus(focus);
    }
    box_el.into_any_element()
}

pub(super) fn build_keyboard_conflict_banner(
    conflict: &ShortcutConflict,
    platform: KeyPlatform,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let chord_str = format_chord(platform, conflict.chord);
    let cmd_label = shortcut_command_label(
        &conflict.existing_command,
        &conflict.existing_params_json,
        cat,
    );
    let msg = fmt_key(
        cat,
        "dialogs.settings.keyboardConflictWarn",
        &[("chord", &chord_str), ("command", &cmd_label)],
    );
    let w_reassign = weak.clone();
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_2()
        .w_full()
        .px_3()
        .py_1p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().danger)
        .bg(cx.theme().danger.opacity(0.12))
        .child(
            div()
                .flex_1()
                .text_xs()
                .text_color(cx.theme().foreground)
                .child(msg),
        )
        .child(
            Button::new("settings-kbd-reassign")
                .icon(lucide_15_icon(IconName::Check))
                .label(cat.translate("dialogs.settings.keyboardReassign"))
                .small()
                .primary()
                .on_click(move |_, _, app| {
                    let _ = w_reassign.update(app, |view, cx| {
                        let plat = crate::keymap_bridge::current_key_platform();
                        view.dialog_host.settings.confirm_reassign_conflict(plat);
                        cx.notify();
                    });
                }),
        )
        .into_any_element()
}

pub(super) fn build_keyboard_action_row(
    st: &SettingsDialogState,
    selected: Option<&EffectiveShortcutEntry>,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let can_unbind = selected.is_some_and(|e| e.effective_chord.is_some());
    let can_reset_selected = selected.is_some_and(|e| e.is_customized);
    let can_reset_all = !st.custom_shortcuts.overrides.is_empty();
    let w_unbind = weak.clone();
    let w_reset_sel = weak.clone();
    let w_reset_all = weak.clone();

    h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .child(
            Button::new("settings-kbd-unbind")
                .icon(lucide_15_icon(IconName::X))
                .label(cat.translate("dialogs.settings.keyboardUnbind"))
                .small()
                .outline()
                .disabled(!can_unbind)
                .on_click(move |_, _, app| {
                    let _ = w_unbind.update(app, |view, cx| {
                        let plat = crate::keymap_bridge::current_key_platform();
                        view.dialog_host.settings.unbind_selected_shortcut(plat);
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("settings-kbd-reset-selected")
                .icon(lucide_15_icon(IconName::RotateCcw))
                .label(cat.translate("dialogs.settings.keyboardResetSelected"))
                .small()
                .outline()
                .disabled(!can_reset_selected)
                .on_click(move |_, _, app| {
                    let _ = w_reset_sel.update(app, |view, cx| {
                        view.dialog_host.settings.reset_selected_shortcut();
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("settings-kbd-reset-all")
                .icon(lucide_15_icon(IconName::RotateCcw))
                .label(cat.translate("dialogs.settings.keyboardResetAll"))
                .small()
                .outline()
                .disabled(!can_reset_all)
                .on_click(move |_, _, app| {
                    let _ = w_reset_all.update(app, |view, cx| {
                        view.dialog_host.settings.reset_all_shortcuts();
                        cx.notify();
                    });
                }),
        )
        .into_any_element()
}

pub(super) fn build_settings_keyboard_tab(
    ws: &AppWorkspaceView,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let st = &ws.dialog_host.settings;
    let platform = crate::keymap_bridge::current_key_platform();
    let filtered = st.filtered_shortcuts(platform, cat);
    let selected = st.selected_shortcut_entry(platform);

    let search_row = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_2()
        .child(lucide_15_icon(IconName::Search).text_color(cx.theme().muted_foreground))
        .child(div().flex_1().min_w_0().child(input_control_full_width(
            &ws.dialog_host,
            "settings.keyboard_search",
        )));

    let mut rows = vec![section_heading(
        cat.translate("dialogs.settings.keyboardTab"),
        cx,
    )];
    rows.extend(info_banner(
        Some(&cat.translate("dialogs.settings.keyboardHookHint")),
        cx,
    ));
    rows.push(search_row.into_any_element());
    rows.push(build_keyboard_command_table(
        st, &filtered, platform, weak, cat, cx,
    ));
    rows.push(build_keyboard_recorder_box(
        ws,
        selected.as_ref(),
        platform,
        weak,
        cat,
        cx,
    ));
    if let Some(conflict) = &st.pending_conflict {
        rows.push(build_keyboard_conflict_banner(
            conflict, platform, weak, cat, cx,
        ));
    }
    rows.push(build_keyboard_action_row(
        st,
        selected.as_ref(),
        weak,
        cat,
        cx,
    ));
    rows
}

pub(super) fn install_identity_for_edition(
    edition: rocx_contracts::EditionInfo,
) -> InstallIdentity {
    let mut id = InstallIdentity::community(env!("CARGO_PKG_VERSION"));
    id.edition = edition;
    if edition.id != rocx_contracts::EditionInfo::COMMUNITY.id {
        let slug = edition.display_name.to_ascii_lowercase().replace(' ', "-");
        id.bundle_id = format!("dev.hefaistos68.{slug}");
        id.prog_id_prefix = edition.display_name.replace(' ', "");
        id.app_folder_name = edition.display_name.to_owned();
        id.registered_app_name = edition.display_name.to_owned();
    }
    id
}

#[allow(dead_code)]
pub(super) fn install_identity_for_display_name(display_name: &str) -> InstallIdentity {
    let mut id = InstallIdentity::community(env!("CARGO_PKG_VERSION"));
    if display_name != rocx_contracts::EditionInfo::COMMUNITY.display_name {
        let slug = display_name.to_ascii_lowercase().replace(' ', "-");
        id.bundle_id = format!("dev.hefaistos68.{slug}");
        id.prog_id_prefix = display_name.replace(' ', "");
        id.app_folder_name = display_name.to_owned();
        id.registered_app_name = display_name.to_owned();
    }
    id
}

pub(super) fn build_assoc_preset_row(
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let active = st.file_associations.matching_preset();
    let presets = [
        (
            Some(AssociationPreset::Recommended),
            cat.translate("dialogs.settings.assocPresetRecommended"),
        ),
        (
            Some(AssociationPreset::Office),
            cat.translate("dialogs.settings.assocPresetOffice"),
        ),
        (
            Some(AssociationPreset::All),
            cat.translate("dialogs.settings.assocPresetAll"),
        ),
        (
            Some(AssociationPreset::None),
            cat.translate("dialogs.settings.assocPresetNone"),
        ),
    ];
    let w = weak.clone();
    h_flex()
        .flex_row_dir(cx)
        .child(render_dropdown_selector(
            "settings-assoc-dd",
            &presets,
            active,
            220.0,
            move |preset_opt, _, app| {
                if let Some(preset) = preset_opt {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.settings.apply_association_preset(preset);
                        cx.notify();
                    });
                }
            },
            cx,
        ))
        .into_any_element()
}

pub(super) fn build_assoc_format_groups(
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut container = v_flex().gap_2();
    for group in AssociationGroup::ALL {
        let mut group_box = v_flex().gap_1().child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate(group.label_key())),
        );
        for spec in ASSOCIATION_CATALOG.iter().filter(|s| s.group == group) {
            let exts = spec
                .extensions
                .iter()
                .map(|e| format!(".{e}"))
                .collect::<Vec<_>>()
                .join(", ");
            let label = format!("{} ({exts})", spec.display_name);
            let checked = st.file_associations.contains(&spec.format);
            let fmt = spec.format.clone();
            let w = weak.clone();
            group_box = group_box.child(super::super::render_checkbox_line(
                SharedString::from(format!("settings-assoc-{}", spec.id)),
                label,
                checked,
                move |_, _, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host
                            .settings
                            .toggle_association_format(fmt.clone());
                        cx.notify();
                    });
                },
            ));
        }
        container = container.child(group_box);
    }
    div()
        .w_full()
        .min_w_0()
        .max_h(px(260.0))
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .overflow_hidden()
        .child(
            div()
                .w_full()
                .max_h(px(260.0))
                .overflow_y_scrollbar()
                .p_2()
                .pr(px(super::super::DIALOG_SCROLLBAR_GUTTER_PX))
                .pb_2()
                .child(container),
        )
        .into_any_element()
}

pub(super) fn build_assoc_action_row(
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_apply = weak.clone();
    let mut row = h_flex().flex_row_dir(cx).gap_2().pt_2().child(
        Button::new("settings-assoc-apply")
            .outline()
            .small()
            .label(cat.translate("dialogs.settings.assocApply"))
            .on_click(move |_, _, app| {
                let _ = w_apply.update(app, |view, cx| {
                    let edition = view.state.edition_hooks.edition();
                    let c = catalog(view.state.session.locale());
                    view.dialog_host
                        .settings
                        .apply_file_associations_for_edition(edition, c);
                    cx.notify();
                });
            }),
    );

    if PlatformKind::current() == PlatformKind::Windows {
        let w_win = weak.clone();
        row = row.child(
            Button::new("settings-assoc-win-defaults")
                .outline()
                .small()
                .label(cat.translate("dialogs.settings.assocOpenOsDefaults"))
                .on_click(move |_, _, app| {
                    let _ = w_win.update(app, |view, _| {
                        let identity =
                            install_identity_for_edition(view.state.edition_hooks.edition());
                        let _ = open_current_user_default_apps_settings(identity);
                    });
                }),
        );
    }
    row.into_any_element()
}

pub(super) fn build_settings_file_associations_tab(
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let mut rows = vec![
        section_heading(
            cat.translate("dialogs.settings.fileAssociationsHeading"),
            cx,
        ),
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("dialogs.settings.fileAssociationsSubtitle"))
            .into_any_element(),
    ];
    rows.extend(error_banner(st.file_associations_error.as_deref(), cx));
    rows.extend(info_banner(st.file_associations_status.as_deref(), cx));
    rows.push(build_assoc_preset_row(st, weak, cat, cx));
    rows.push(build_assoc_format_groups(st, weak, cat, cx));
    rows.push(build_assoc_action_row(weak, cat, cx));
    rows
}

pub(super) fn build_settings_features_tab(
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let theme = cx.theme();
    let w_all = weak.clone();
    let w_min = weak.clone();
    let w_wiz = weak.clone();

    let actions = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(
            Button::new("settings-features-enable-all")
                .small()
                .outline()
                .label(cat.translate("dialogs.settings.featuresEnableAll"))
                .on_click(move |_, _, app| {
                    let _ = w_all.update(app, |v, cx| {
                        let completed = v
                            .dialog_host
                            .settings
                            .feature_visibility
                            .onboarding_completed;
                        v.dialog_host.settings.feature_visibility = FeatureVisibility {
                            onboarding_completed: completed,
                            ..FeatureVisibility::all_enabled()
                        };
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("settings-features-minimal")
                .small()
                .outline()
                .label(cat.translate("dialogs.settings.featuresMinimal"))
                .on_click(move |_, _, app| {
                    let _ = w_min.update(app, |v, cx| {
                        let completed = v
                            .dialog_host
                            .settings
                            .feature_visibility
                            .onboarding_completed;
                        v.dialog_host.settings.feature_visibility = FeatureVisibility {
                            onboarding_completed: completed,
                            ..FeatureVisibility::minimal()
                        };
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("settings-features-run-wizard")
                .small()
                .primary()
                .icon(lucide_15_icon(IconName::Sparkles))
                .label(cat.translate("dialogs.settings.featuresRunWizard"))
                .on_click(move |_, window, app| {
                    let _ = w_wiz.update(app, |v, cx| {
                        let vis = v.dialog_host.settings.feature_visibility;
                        v.dialog_host.onboarding =
                            super::super::onboarding_dialog::OnboardingWizardDialogState::from_visibility(
                                vis,
                                v.state.session.locale(),
                                false,
                            );
                        v.dialog_host.pending_preserve_dialog =
                            Some(ActiveDialog::OnboardingWizard);
                        v.open_dialog_for_kind(ActiveDialog::OnboardingWizard, window, cx);
                    });
                }),
        );

    let mut group_list = v_flex().w_full().gap_1p5();
    for group in FeatureGroup::ALL {
        let enabled = st.feature_visibility.is_enabled(group);
        let w_row = weak.clone();
        let w_cb = weak.clone();
        group_list = group_list.child(
            div()
                .id(("settings-feature-row", group as usize))
                .w_full()
                .cursor_pointer()
                .rounded_md()
                .border_1()
                .border_color(if enabled { theme.ring } else { theme.border })
                .bg(if enabled {
                    theme.accent
                } else {
                    theme.secondary
                })
                .px_2p5()
                .py_2()
                .on_click(move |_, _, app| {
                    let _ = w_row.update(app, |v, cx| {
                        let next = !v.dialog_host.settings.feature_visibility.is_enabled(group);
                        v.dialog_host
                            .settings
                            .feature_visibility
                            .set_enabled(group, next);
                        cx.notify();
                    });
                })
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .w_full()
                        .items_start()
                        .justify_between()
                        .gap_3()
                        .child(
                            h_flex()
                                .flex_row_dir(cx)
                                .flex_1()
                                .min_w_0()
                                .items_start()
                                .gap_2p5()
                                .child(
                                    div()
                                        .pt(px(2.0))
                                        .text_color(if enabled {
                                            theme.primary
                                        } else {
                                            theme.muted_foreground
                                        })
                                        .child(lucide_15_icon(group.icon())),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .line_height(gpui_kit::relative(1.4))
                                                .text_color(theme.foreground)
                                                .child(cat.translate(group.label_key())),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .line_height(gpui_kit::relative(1.4))
                                                .text_color(theme.muted_foreground)
                                                .child(cat.translate(group.description_key())),
                                        ),
                                ),
                        )
                        .child(
                            div().flex_shrink_0().pt(px(2.0)).child(
                                Checkbox::new(("settings-feature-cb", group as usize))
                                    .checked(enabled)
                                    .accessibility_label(cat.translate(group.label_key()))
                                    .on_click(move |_, _, app| {
                                        let _ = w_cb.update(app, |v, cx| {
                                            let next = !v
                                                .dialog_host
                                                .settings
                                                .feature_visibility
                                                .is_enabled(group);
                                            v.dialog_host
                                                .settings
                                                .feature_visibility
                                                .set_enabled(group, next);
                                            cx.notify();
                                        });
                                    }),
                            ),
                        ),
                ),
        );
    }

    vec![
        section_heading(cat.translate("dialogs.settings.featuresTab"), cx),
        div()
            .text_xs()
            .line_height(gpui_kit::relative(1.45))
            .text_color(theme.muted_foreground)
            .child(cat.translate("dialogs.settings.featuresSubtitle"))
            .into_any_element(),
        actions.into_any_element(),
        div()
            .w_full()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .p_2()
            .child(group_list)
            .into_any_element(),
    ]
}
