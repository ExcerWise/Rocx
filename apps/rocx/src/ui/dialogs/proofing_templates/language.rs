use super::*;

pub(in super::super) fn build_hyphenation_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.hyphenation;
    let host = &ws.dialog_host;
    let sys = ws.state.measurement_system;
    let mut body = Vec::new();
    let summary_or_err = st.live_summary_or_error(cat);
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    if let Err(err) = &summary_or_err {
        body.extend(error_banner(Some(err.as_str()), cx));
    }

    let mut form_items = Vec::new();
    let w_auto = weak.clone();
    form_items.push(render_checkbox_line(
        "hyph-auto",
        cat.translate("dialogs.hyphenation.autoHyphenate"),
        st.auto_hyphenation,
        move |checked, _, app| {
            let _ = w_auto.update(app, |view, cx| {
                view.dialog_host.hyphenation.auto_hyphenation = *checked;
                view.dialog_host.hyphenation.validation_error = None;
                cx.notify();
            });
        },
    ));
    let w_caps = weak.clone();
    form_items.push(render_checkbox_line(
        "hyph-caps",
        cat.translate("dialogs.hyphenation.hyphenateCaps"),
        st.hyphenate_caps,
        move |checked, _, app| {
            let _ = w_caps.update(app, |view, cx| {
                view.dialog_host.hyphenation.hyphenate_caps = *checked;
                view.dialog_host.hyphenation.validation_error = None;
                cx.notify();
            });
        },
    ));

    form_items.push(form_row(
        cat.translate("dialogs.hyphenation.zone"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "hyph.zone",
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 2.0,
                    min_pt: 0.0,
                    max_pt: 720.0,
                },
                system: sys,
                cat,
                width_px: 144.0,
            },
            cx,
        ),
        cx,
    ));
    form_items.push(form_row(
        cat.translate("dialogs.hyphenation.consecutiveLimit"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "hyph.consecutive",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: 0,
                    max: i32::from(HyphenationSettings::MAX_CONSECUTIVE_LIMIT),
                },
                system: sys,
                cat,
                width_px: 144.0,
            },
            cx,
        ),
        cx,
    ));
    form_items.push(form_row(
        cat.translate("dialogs.hyphenation.minWordLength"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "hyph.min_word",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: i32::from(HyphenationSettings::MIN_WORD_LENGTH),
                    max: i32::from(HyphenationSettings::MAX_WORD_LENGTH),
                },
                system: sys,
                cat,
                width_px: 144.0,
            },
            cx,
        ),
        cx,
    ));

    form_items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.hyphenation.minLeadingChars"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "hyph.min_leading",
                    kind: StepperValueKind::Integer {
                        step: 1,
                        min: i32::from(HyphenationSettings::MIN_EDGE_CHARS),
                        max: i32::from(HyphenationSettings::MAX_EDGE_CHARS),
                    },
                    system: sys,
                    cat,
                    width_px: 132.0,
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.hyphenation.minTrailingChars"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "hyph.min_trailing",
                    kind: StepperValueKind::Integer {
                        step: 1,
                        min: i32::from(HyphenationSettings::MIN_EDGE_CHARS),
                        max: i32::from(HyphenationSettings::MAX_EDGE_CHARS),
                    },
                    system: sys,
                    cat,
                    width_px: 132.0,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    form_items.push(form_row(
        cat.translate("dialogs.hyphenation.acrossPageRule"),
        build_hyphenation_across_page_pills(st, weak.clone(), cat, cx),
        cx,
    ));

    build_hyphenation_word_spacing_section(&mut form_items, st, host, weak.clone(), sys, cat, cx);

    if let Ok(summary) = &summary_or_err {
        form_items.extend(info_banner(Some(summary.as_str()), cx));
    }
    body.push(scrollable_dialog_body(
        "hyphenation-body-scroll",
        form_items,
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                confirm_and_close_dialog(view, ActiveDialog::Hyphenation, window, cx);
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

pub(super) fn build_hyphenation_across_page_pills(
    st: &HyphenationDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let options = [
        (
            HyphenationAcrossPageRule::Allow,
            cat.translate("dialogs.hyphenation.acrossPageAllow"),
        ),
        (
            HyphenationAcrossPageRule::MoveWord,
            cat.translate("dialogs.hyphenation.acrossPageMoveWord"),
        ),
        (
            HyphenationAcrossPageRule::MoveLine,
            cat.translate("dialogs.hyphenation.acrossPageMoveLine"),
        ),
    ];
    render_radio_selector(
        "hyph-across-page-radio",
        &options,
        st.across_page_rule,
        true,
        move |rule, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.hyphenation.across_page_rule = rule;
                view.dialog_host.hyphenation.validation_error = None;
                cx.notify();
            });
        },
        cx,
    )
}

pub(super) fn build_hyphenation_word_spacing_section(
    body: &mut Vec<AnyElement>,
    st: &HyphenationDialogState,
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    sys: MeasurementSystem,
    cat: &Catalog,
    cx: &App,
) {
    body.push(section_heading(
        cat.translate("dialogs.hyphenation.wordSpacingHeading"),
        cx,
    ));
    let w_ws = weak.clone();
    body.push(render_checkbox_line(
        "hyph-ws-enabled",
        cat.translate("dialogs.hyphenation.wordSpacingEnabled"),
        st.word_spacing_enabled,
        move |checked, _, app| {
            let _ = w_ws.update(app, |view, cx| {
                view.dialog_host.hyphenation.word_spacing_enabled = *checked;
                view.dialog_host.hyphenation.validation_error = None;
                cx.notify();
            });
        },
    ));
    body.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.hyphenation.wordSpacingMin"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "hyph.ws_min",
                    kind: StepperValueKind::Percent {
                        step: 5.0,
                        min: f64::from(WordSpacingControl::MIN_PCT_LOWER),
                        max: f64::from(WordSpacingControl::MIN_PCT_UPPER),
                    },
                    system: sys,
                    cat,
                    width_px: 145.0,
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.hyphenation.wordSpacingDesired"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "hyph.ws_desired",
                    kind: StepperValueKind::Percent {
                        step: 5.0,
                        min: f64::from(WordSpacingControl::MIN_PCT_LOWER),
                        max: f64::from(WordSpacingControl::DESIRED_PCT_UPPER),
                    },
                    system: sys,
                    cat,
                    width_px: 145.0,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));
    body.push(form_row(
        cat.translate("dialogs.hyphenation.wordSpacingMax"),
        render_numeric_stepper(
            host,
            weak,
            NumericStepperConfig {
                key: "hyph.ws_max",
                kind: StepperValueKind::Percent {
                    step: 5.0,
                    min: f64::from(WordSpacingControl::MAX_PCT_LOWER),
                    max: f64::from(WordSpacingControl::MAX_PCT_UPPER),
                },
                system: sys,
                cat,
                width_px: 150.0,
            },
            cx,
        ),
        cx,
    ));
}

#[must_use]
pub(in super::super) fn language_preset_dropdown_options_with_installed(
    current_lang: &str,
    installed_languages: &[String],
    cat: &Catalog,
) -> (Vec<(String, String)>, Vec<String>, usize) {
    let mut presets: Vec<(String, String)> = [
        ("en-US", "English (US)"),
        ("en-GB", "English (UK)"),
        ("fr-FR", "Français"),
        ("de-DE", "Deutsch"),
        ("es-ES", "Español"),
        ("ar-SA", "العربية"),
        ("he-IL", "עברית"),
        ("ja-JP", "日本語"),
        ("ko-KR", "한국어"),
        ("zh-CN", "中文"),
        ("uk-UA", "Українська"),
    ]
    .into_iter()
    .map(|(tag, label)| (tag.to_owned(), label.to_owned()))
    .collect();
    for tag in installed_languages {
        if !presets.iter().any(|(existing, _)| existing == tag) {
            let label = rocx_proof::catalog_language_display_name(tag)
                .map_or_else(|| tag.clone(), |name| format!("{name} ({tag})"));
            presets.push((tag.clone(), label));
        }
    }
    let current = current_lang.trim().to_owned();
    let (labels, selected_idx) = dropdown_presets_with_custom(
        &presets,
        &current,
        &cat.translate("dialogs.caption.labelOther"),
    );
    (presets, labels, selected_idx)
}

pub(in super::super) fn build_language_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.language;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let scope_options = [
        (
            LanguageApplyScope::SelectedText,
            cat.translate("proofing.languageScopeSel"),
        ),
        (
            LanguageApplyScope::WholeDocument,
            cat.translate("proofing.languageScopeDoc"),
        ),
    ];
    let w_scope = weak.clone();
    let scope_radio = render_radio_selector(
        "lang-scope-radio",
        &scope_options,
        st.scope,
        true,
        move |scope, _, app| {
            let _ = w_scope.update(app, |view, cx| {
                view.dialog_host.language.scope = scope;
                view.dialog_host.language.pending_template_switch = None;
                view.dialog_host.language.validation_error = None;
                cx.notify();
            });
        },
        cx,
    );
    body.push(form_row(
        cat.translate("proofing.languageScope"),
        scope_radio,
        cx,
    ));

    let (presets, preset_labels, selected_idx) =
        language_preset_dropdown_options_with_installed(&st.lang, &st.installed_languages, cat);
    let w_preset = weak.clone();
    let preset_dd = render_dropdown_index_selector(
        "lang-preset-dd",
        &preset_labels,
        Some(selected_idx),
        180.0,
        move |idx, window, app| {
            if let Some((tag, _)) = presets.get(idx) {
                let next_tag = tag.clone();
                let _ = w_preset.update(app, |view, cx| {
                    view.dialog_host.language.lang = next_tag.clone();
                    view.dialog_host.language.pending_template_switch = None;
                    view.dialog_host.language.validation_error = None;
                    view.dialog_host
                        .set_input_text("lang.primary", &next_tag, window, cx);
                    cx.notify();
                });
            }
        },
        cx,
    );
    body.push(form_row(
        cat.translate("proofing.languagePrimary"),
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .items_center()
            .gap_2()
            .w_full()
            .min_w_0()
            .child(preset_dd)
            .child(
                div()
                    .flex_1()
                    .min_w(px(120.0))
                    .child(input_control_full_width(host, "lang.primary")),
            ),
        cx,
    ));
    body.push(form_row(
        cat.translate("proofing.eastAsiaLanguage"),
        input_control_full_width(host, "lang.east_asia"),
        cx,
    ));
    body.push(form_row(
        cat.translate("proofing.languageBidi"),
        input_control_full_width(host, "lang.bidi"),
        cx,
    ));

    let w_np = weak.clone();
    body.push(render_checkbox_line(
        "lang-no-proof",
        cat.translate("proofing.doNotCheck"),
        st.no_proof,
        move |v, _, app| {
            let _ = w_np.update(app, |view, cx| {
                view.dialog_host.language.no_proof = *v;
                cx.notify();
            });
        },
    ));

    let footer = if let Some(ref pending) = st.pending_template_switch {
        body.push(
            v_flex()
                .gap_1()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().warning)
                .bg(cx.theme().secondary)
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(gpui_kit::relative(1.4))
                        .child(cat.translate("proofing.switchTemplatePromptTitle")),
                )
                .child(
                    div()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.4))
                        .text_color(cx.theme().muted_foreground)
                        .child(format_language_template_prompt_body(cat, pending)),
                )
                .into_any_element(),
        );
        let pending_switch = pending.clone();
        let pending_keep = pending.clone();
        let w_yes = weak.clone();
        let w_no = weak.clone();
        let w_cancel = weak;
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .justify_end()
            .gap_2()
            .w_full()
            .child(
                option_pill("lang-tpl-cancel", cat.translate("common.cancel"), false, cx).on_click(
                    move |_, window, app| {
                        let _ =
                            w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
                    },
                ),
            )
            .child(
                option_pill(
                    "lang-tpl-keep",
                    cat.translate("proofing.switchTemplateNo"),
                    false,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let switch = pending_keep.clone();
                    let _ = w_no.update(app, |view, cx| {
                        if apply_language_prompt_choice(view, &switch, false, window, cx) {
                            close_active_modal(view, window, cx);
                        }
                    });
                }),
            )
            .child(
                option_pill(
                    "lang-tpl-switch",
                    cat.translate("proofing.switchTemplateYes"),
                    true,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let switch = pending_switch.clone();
                    let _ = w_yes.update(app, |view, cx| {
                        if apply_language_prompt_choice(view, &switch, true, window, cx) {
                            close_active_modal(view, window, cx);
                        }
                    });
                }),
            )
            .into_any_element()
    } else {
        let w_ok = weak.clone();
        let w_cancel = weak;
        dialog_footer_ok_cancel(
            cat,
            cx,
            move |window, app| {
                let _ = w_ok.update(app, |view, cx| {
                    confirm_and_close_dialog(view, ActiveDialog::Language, window, cx);
                });
            },
            move |window, app| {
                let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
            },
        )
    };
    (body, footer)
}

pub(super) fn apply_language_prompt_choice(
    ws: &mut AppWorkspaceView,
    pending: &PendingLanguageTemplateSwitch,
    switch_template: bool,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> bool {
    let cat = catalog(ws.state.session.locale());
    let lang_cmd = match ws.dialog_host.language.to_command(cat) {
        Ok(cmd) => cmd,
        Err(err) => {
            ws.dialog_host.language.validation_error = Some(err);
            cx.notify();
            return false;
        }
    };
    match apply_language_template_decision(
        &mut ws.state.session,
        pending,
        switch_template,
        &lang_cmd,
    ) {
        Ok(()) => {
            super::super::notify_workspace_document_mutated(ws, window, cx);
            ws.dialog_host.language.validation_error = None;
            ws.dialog_host.language.pending_template_switch = None;
            ws.state.chrome.active_dialog = ActiveDialog::None;
            ws.dialog_host.mounted_dialog = ActiveDialog::None;
            cx.notify();
            true
        }
        Err(err) => {
            ws.dialog_host.language.validation_error = Some(err);
            cx.notify();
            false
        }
    }
}

/// Confirms the Language dialog, entering the inline linked-template switch prompt when applicable.
pub(in super::super) fn confirm_language_dialog(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> bool {
    if let Some(pending) = ws.dialog_host.language.pending_template_switch.clone() {
        return apply_language_prompt_choice(ws, &pending, true, window, cx);
    }
    let cat = catalog(ws.state.session.locale());
    let outcome = ws.dialog_host.language.evaluate_confirm(
        &ws.state.profile,
        ws.state.session.sandbox(),
        cat,
    );
    match outcome {
        Ok(LanguageConfirmOutcome::PromptTemplateSwitch(pending)) => {
            ws.dialog_host.language.validation_error = None;
            ws.dialog_host.language.pending_template_switch = Some(pending);
            cx.notify();
            false
        }
        Ok(LanguageConfirmOutcome::ApplyCommands(cmds)) => {
            match super::super::apply_dialog_commands(ws, &cmds, window, cx) {
                Ok(()) => {
                    ws.dialog_host.language.validation_error = None;
                    ws.dialog_host.language.pending_template_switch = None;
                    ws.state.chrome.active_dialog = ActiveDialog::None;
                    ws.dialog_host.mounted_dialog = ActiveDialog::None;
                    cx.notify();
                    true
                }
                Err(err) => {
                    ws.dialog_host.language.validation_error = Some(err);
                    cx.notify();
                    false
                }
            }
        }
        Err(err) => {
            ws.dialog_host.language.validation_error = Some(err);
            cx.notify();
            false
        }
    }
}

pub(in super::super) fn render_attached_template_section(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let tpl = &ws.dialog_host.templates;
    let target_label = tpl.attached.as_ref().map_or_else(
        || cat.translate("templates.noneAttached"),
        |st| st.raw_target.clone(),
    );
    let policy_note = tpl.attached.as_ref().map(|st| match st.policy {
        TemplateTargetPolicy::AllowAutoUpdate => cat.translate("templates.trustedAuto"),
        TemplateTargetPolicy::PromptUserLocal => cat.translate("templates.requiresConfirmation"),
        TemplateTargetPolicy::BlockUnc
        | TemplateTargetPolicy::BlockRemote
        | TemplateTargetPolicy::Invalid => fmt_key(
            cat,
            "templates.blockedWarning",
            &[("reason", &st.raw_target)],
        ),
    });

    let w_upd = weak.clone();
    let w_imp = weak;
    v_flex()
        .gap_2()
        .child(form_row(
            cat.translate("templates.attachedLabel"),
            div().text_xs().child(target_label).into_any_element(),
            cx,
        ))
        .when_some_note(policy_note, cx)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_wrap()
                .gap_2()
                .child(
                    option_pill_with_icon(
                        "tpl-upd",
                        IconName::RotateCw,
                        cat.translate("templates.updateConfirmLabel"),
                        false,
                        cx,
                    )
                    .on_click(move |_, window, app| {
                        let _ = w_upd.update(app, |view, cx| {
                            let c = catalog(view.state.session.locale());
                            let profile = view.state.profile.clone();
                            match view.dialog_host.templates.build_update_command(
                                &profile,
                                view.state.session.sandbox(),
                                true,
                                c,
                            ) {
                                Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                                Err(err) => {
                                    view.dialog_host.templates.validation_error = Some(err);
                                    cx.notify();
                                }
                            }
                        });
                    }),
                )
                .child(
                    option_pill_with_icon(
                        "tpl-browse",
                        IconName::FolderOpen,
                        cat.translate("templates.attachBrowse"),
                        false,
                        cx,
                    )
                    .on_click(move |_, window, app| {
                        let _ = w_imp.update(app, |view, cx| {
                            open_templates_import_picker(view, window, cx);
                        });
                    }),
                ),
        )
        .into_any_element()
}
