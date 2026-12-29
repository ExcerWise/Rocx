use super::*;

pub(super) fn build_settings_custom_dict_section(
    items: &mut Vec<AnyElement>,
    st: &SettingsDialogState,
    host: &super::super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) {
    let w_add = weak.clone();
    let count_str = st.custom_dict_words.len().to_string();
    let count_label = fmt_key(
        cat,
        "dialogs.settings.customDictCount",
        &[("count", &count_str)],
    );

    let add_row = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(input_control_full_width(host, "settings.dict_word")),
        )
        .child(
            Button::new("settings-add-dict-word")
                .icon(lucide_15_icon(IconName::Plus))
                .label(cat.translate("dialogs.settings.addDictionaryWord"))
                .small()
                .outline()
                .on_click(move |_, window, app| {
                    let _ = w_add.update(app, |view, cx| {
                        let c = catalog(view.state.session.locale());
                        let profile = view.state.profile.clone();
                        let res = view.dialog_host.settings.add_dictionary_word(
                            &profile,
                            &mut view.state.session,
                            c,
                        );
                        if res.is_ok() {
                            view.dialog_host
                                .set_input_text("settings.dict_word", "", window, cx);
                            view.invalidate_document_caches();
                        }
                        cx.notify();
                    });
                }),
        );

    let word_list = v_flex()
        .w_full()
        .max_h(px(110.0))
        .overflow_y_scrollbar()
        .p_2()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1()
        .children(
            st.custom_dict_words
                .iter()
                .take(100)
                .enumerate()
                .map(|(idx, word)| {
                    let w_del = weak.clone();
                    let word_owned = word.clone();
                    h_flex()
                        .flex_row_dir(cx)
                        .justify_between()
                        .items_center()
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().foreground)
                                .child(word.clone()),
                        )
                        .child(
                            Button::new(SharedString::from(format!("settings-rm-word-{idx}")))
                                .xsmall()
                                .ghost()
                                .icon(lucide_15_icon(IconName::X))
                                .tooltip(cat.translate("dialogs.settings.proofingRemoveDict"))
                                .on_click(move |_, _, app| {
                                    let _ = w_del.update(app, |view, cx| {
                                        let profile = view.state.profile.clone();
                                        match view.dialog_host.settings.remove_dictionary_word(
                                            &profile,
                                            &word_owned,
                                            &mut view.state.session,
                                        ) {
                                            Ok(_) => view.invalidate_document_caches(),
                                            Err(err) => {
                                                view.dialog_host.settings.validation_error =
                                                    Some(err);
                                            }
                                        }
                                        cx.notify();
                                    });
                                }),
                        )
                }),
        );

    items.push(
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(count_label)
            .into_any_element(),
    );
    items.push(add_row.into_any_element());
    items.push(
        div()
            .w_full()
            .min_w_0()
            .max_h(px(110.0))
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .overflow_hidden()
            .child(word_list)
            .into_any_element(),
    );
}

pub(super) fn build_settings_grammar_rules_section(
    items: &mut Vec<AnyElement>,
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) {
    items.push(section_heading(
        cat.translate("dialogs.settings.proofingGrammarHeading"),
        cx,
    ));
    let w_sp = weak.clone();
    items.push(render_checkbox_line(
        "settings-proof-spelling",
        cat.translate("dialogs.settings.proofingCheckSpelling"),
        st.proofing_rules.check_spelling,
        move |checked, _, app| {
            let _ = w_sp.update(app, |v, cx| {
                v.dialog_host.settings.proofing_rules.check_spelling = *checked;
                cx.notify();
            });
        },
    ));
    let w_gr = weak.clone();
    items.push(render_checkbox_line(
        "settings-proof-grammar",
        cat.translate("dialogs.settings.proofingCheckGrammar"),
        st.proofing_rules.check_grammar,
        move |checked, _, app| {
            let _ = w_gr.update(app, |v, cx| {
                v.dialog_host.settings.proofing_rules.check_grammar = *checked;
                cx.notify();
            });
        },
    ));
    let w_st = weak.clone();
    items.push(render_checkbox_line(
        "settings-proof-style",
        cat.translate("dialogs.settings.proofingCheckStyle"),
        st.proofing_rules.check_style,
        move |checked, _, app| {
            let _ = w_st.update(app, |v, cx| {
                v.dialog_host.settings.proofing_rules.check_style = *checked;
                cx.notify();
            });
        },
    ));

    let mut rules_list = v_flex()
        .w_full()
        .min_w_0()
        .max_h(px(160.0))
        .overflow_y_scrollbar()
        .p_2()
        .pr(px(super::super::DIALOG_SCROLLBAR_GUTTER_PX))
        .pb_2()
        .gap_1p5();
    for meta in builtin_rule_metadata() {
        let rule_id = meta.id;
        let enabled = !st.proofing_rules.disabled_rules.contains(rule_id);
        let cat_tag = match meta.category {
            ProofCategory::Grammar => cat.translate("proofing.categoryGrammar"),
            ProofCategory::Style => cat.translate("proofing.categoryStyle"),
            ProofCategory::Spelling => cat.translate("proofing.categorySpelling"),
            ProofCategory::Compliance => cat.translate("proofing.categoryCompliance"),
        };
        let w_rule = weak.clone();
        rules_list = rules_list.child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap_0p5()
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .w_full()
                        .min_w_0()
                        .justify_between()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().min_w_0().child(render_checkbox_line(
                            rule_id,
                            cat.translate(meta.title_key),
                            enabled,
                            move |checked, _, app| {
                                let _ = w_rule.update(app, |v, cx| {
                                    v.dialog_host
                                        .settings
                                        .toggle_proofing_rule(rule_id, *checked);
                                    cx.notify();
                                });
                            },
                        )))
                        .child(render_compact_tag(cat_tag, false, cx)),
                )
                .child(
                    div()
                        .pl_6()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(cat.translate(meta.description_key)),
                ),
        );
    }
    items.push(
        div()
            .w_full()
            .min_w_0()
            .max_h(px(160.0))
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .overflow_hidden()
            .child(rules_list)
            .into_any_element(),
    );
}

pub(super) fn build_settings_languagetool_section(
    items: &mut Vec<AnyElement>,
    st: &SettingsDialogState,
    host: &super::super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) {
    items.push(section_heading(
        cat.translate("dialogs.settings.proofingLanguageToolHeading"),
        cx,
    ));
    let w_en = weak.clone();
    items.push(render_checkbox_line(
        "settings-lt-enable",
        cat.translate("dialogs.settings.proofingLtEnable"),
        st.languagetool_enabled,
        move |checked, _, app| {
            let _ = w_en.update(app, |v, cx| {
                v.dialog_host.settings.languagetool_enabled = *checked;
                v.dialog_host.settings.validation_error = None;
                cx.notify();
            });
        },
    ));
    items.push(form_row(
        cat.translate("dialogs.settings.proofingLtEndpoint"),
        input_control_full_width(host, "settings.lt_endpoint"),
        cx,
    ));
    let w_rem = weak.clone();
    items.push(render_checkbox_line(
        "settings-lt-remote",
        cat.translate("dialogs.settings.proofingAllowRemote"),
        st.languagetool_allow_remote,
        move |checked, _, app| {
            let _ = w_rem.update(app, |v, cx| {
                v.dialog_host.settings.languagetool_allow_remote = *checked;
                v.dialog_host.settings.validation_error = None;
                cx.notify();
            });
        },
    ));
    if st.languagetool_allow_remote {
        items.extend(info_banner(
            Some(&cat.translate("dialogs.settings.proofingAllowRemoteWarning")),
            cx,
        ));
    }
    let w_test = weak.clone();
    items.push(form_row(
        cat.translate("dialogs.settings.proofingLtTimeout"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "settings.lt_timeout",
                kind: StepperValueKind::Integer {
                    step: 500,
                    min: i32::try_from(LanguageToolConfig::MIN_TIMEOUT_MS).unwrap_or(100),
                    max: i32::try_from(LanguageToolConfig::MAX_TIMEOUT_MS).unwrap_or(30_000),
                },
                system: st.measurement_system,
                cat,
                width_px: 150.0,
            },
            cx,
        ),
        cx,
    ));
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .w_full()
            .justify_start()
            .child(
                Button::new("settings-lt-test")
                    .small()
                    .outline()
                    .icon(lucide_15_icon(IconName::Globe))
                    .label(cat.translate("dialogs.settings.proofingLtTest"))
                    .on_click(move |_, _, app| {
                        let _ = w_test.update(app, |view, cx| {
                            trigger_languagetool_connection_test(view, cx);
                        });
                    }),
            )
            .into_any_element(),
    );

    match &st.languagetool_test_status {
        Some(Ok(msg)) => items.extend(info_banner(Some(msg), cx)),
        Some(Err(err)) => items.extend(error_banner(Some(err), cx)),
        None => {}
    }
}

pub(super) fn run_languagetool_connection_probe(
    transport: &dyn LanguageToolTransport,
    cfg: &LanguageToolConfig,
    cat: &Catalog,
) -> Result<String, String> {
    let runs = [ProofRunInput {
        text: "Hello world.",
        lang: Some("en-US"),
        no_proof: false,
    }];
    match check_paragraph_with_languagetool(transport, cfg, NodeId(1), &runs) {
        Ok(report) if report.degraded_reason.is_none() => Ok(fmt_key(
            cat,
            "dialogs.settings.proofingLtConnected",
            &[("endpoint", &cfg.endpoint)],
        )),
        Ok(report) => Err(fmt_key(
            cat,
            "dialogs.settings.proofingLtUnreachable",
            &[("reason", &report.degraded_reason.unwrap_or_default())],
        )),
        Err(err) => Err(fmt_key(
            cat,
            "dialogs.settings.proofingLtUnreachable",
            &[("reason", &err.to_string())],
        )),
    }
}

pub(super) fn trigger_languagetool_connection_test(
    ws: &mut AppWorkspaceView,
    cx: &mut Context<AppWorkspaceView>,
) {
    let locale = ws.state.session.locale();
    let cat = catalog(locale);
    let mut cfg = match ws.dialog_host.settings.parse_languagetool_config_raw(cat) {
        Ok(c) => c,
        Err(err) => {
            ws.dialog_host.settings.languagetool_test_status = Some(Err(err));
            cx.notify();
            return;
        }
    };
    cfg.enabled = true;
    if let Err(err) = validate_languagetool_endpoint(&cfg) {
        let msg = fmt_key(
            cat,
            "dialogs.settings.proofingLtInvalidEndpoint",
            &[("reason", &err.to_string())],
        );
        ws.dialog_host.settings.languagetool_test_status = Some(Err(msg));
        cx.notify();
        return;
    }
    ws.dialog_host.settings.languagetool_test_status = None;
    cx.spawn(async move |weak, cx| {
        let res = cx
            .background_executor()
            .spawn(async move {
                run_languagetool_connection_probe(&LoopbackHttpTransport, &cfg, catalog(locale))
            })
            .await;
        let _ = weak.update(cx, |view, cx| {
            view.dialog_host.settings.languagetool_test_status = Some(res);
            cx.notify();
        });
    })
    .detach();
}

/// Parses a normalized BCP-47 language tag from a dictionary filename stem (e.g. `sv_SE` -> `sv-SE`).
pub(crate) fn parse_bcp47_pack_tag(stem: &str) -> Result<LanguageTag, String> {
    rocx_proof::parse_strict_bcp47_tag(stem).map_err(|err| err.to_string())
}

pub(super) fn validate_aff_filename_tag(
    st: &mut SettingsDialogState,
    aff_path: &std::path::Path,
) -> bool {
    let stem = aff_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if let Err(err) = parse_bcp47_pack_tag(stem) {
        st.pending_install_aff_path = None;
        st.dictionary_install_guidance = None;
        st.validation_error = Some(err);
        return false;
    }
    true
}

pub(crate) fn resolve_picked_dictionary_pair(
    st: &mut SettingsDialogState,
    kind: FileDialogKind,
    path: &std::path::Path,
    cat: &Catalog,
) -> PickedDictionaryStep {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_owned();
    match kind {
        FileDialogKind::InstallDictionary => {
            if ext == "aff" {
                if !validate_aff_filename_tag(st, path) {
                    return PickedDictionaryStep::HandledError;
                }
                let sibling = path.with_extension("dic");
                if sibling.is_file() {
                    st.pending_install_aff_path = None;
                    st.dictionary_install_guidance = None;
                    st.validation_error = None;
                    PickedDictionaryStep::InstallPair(path.to_path_buf(), sibling)
                } else {
                    st.pending_install_aff_path = Some(path.to_path_buf());
                    st.dictionary_install_guidance = Some(fmt_key(
                        cat,
                        "dialogs.settings.proofingInstallPickDic",
                        &[("aff", &file_name)],
                    ));
                    st.validation_error = None;
                    PickedDictionaryStep::OpenDicPicker
                }
            } else if ext == "dic" {
                let sibling = path.with_extension("aff");
                if sibling.is_file() {
                    if !validate_aff_filename_tag(st, &sibling) {
                        return PickedDictionaryStep::HandledError;
                    }
                    st.pending_install_aff_path = None;
                    st.dictionary_install_guidance = None;
                    st.validation_error = None;
                    PickedDictionaryStep::InstallPair(sibling, path.to_path_buf())
                } else {
                    st.pending_install_aff_path = None;
                    st.dictionary_install_guidance = None;
                    st.validation_error = Some(fmt_key(
                        cat,
                        "dialogs.settings.proofingInstallPickAff",
                        &[("dic", &file_name)],
                    ));
                    PickedDictionaryStep::HandledError
                }
            } else {
                st.pending_install_aff_path = None;
                st.dictionary_install_guidance = None;
                st.validation_error = Some(cat.translate("canvas.dropReasonUnsupported"));
                PickedDictionaryStep::HandledError
            }
        }
        FileDialogKind::InstallDictionaryDic => {
            st.dictionary_install_guidance = None;
            let Some(aff) = st.pending_install_aff_path.take() else {
                return PickedDictionaryStep::HandledError;
            };
            if ext != "dic" {
                st.validation_error = Some(cat.translate("canvas.dropReasonUnsupported"));
                return PickedDictionaryStep::HandledError;
            }
            if !validate_aff_filename_tag(st, &aff) {
                return PickedDictionaryStep::HandledError;
            }
            st.validation_error = None;
            PickedDictionaryStep::InstallPair(aff, path.to_path_buf())
        }
        _ => PickedDictionaryStep::HandledError,
    }
}

/// Completes a user `.aff`/`.dic` dictionary pack installation triggered from Settings -> Proofing.
pub(crate) fn apply_picked_dictionary_file(
    ws: &mut AppWorkspaceView,
    kind: FileDialogKind,
    path: &std::path::Path,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let cat = catalog(ws.state.session.locale());
    let (aff_path, dic_path) =
        match resolve_picked_dictionary_pair(&mut ws.dialog_host.settings, kind, path, cat) {
            PickedDictionaryStep::InstallPair(aff, dic) => (aff, dic),
            PickedDictionaryStep::OpenDicPicker => {
                ws.open_native_file_dialog(FileDialogKind::InstallDictionaryDic, window, cx);
                cx.notify();
                return;
            }
            PickedDictionaryStep::HandledError => {
                cx.notify();
                return;
            }
        };

    let stem = aff_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let tag = match parse_bcp47_pack_tag(stem) {
        Ok(t) => t,
        Err(err) => {
            ws.dialog_host.settings.validation_error = Some(err);
            cx.notify();
            return;
        }
    };
    let profile = ws.state.profile.clone();
    match ws.dialog_host.settings.install_dictionary_pair(
        &profile,
        &tag,
        &aff_path,
        &dic_path,
        &mut ws.state.session,
    ) {
        Ok(_) => ws.invalidate_document_caches(),
        Err(err) => ws.dialog_host.settings.validation_error = Some(err),
    }
    cx.notify();
}

pub(super) fn translate_slot_label(slot_id: &str, cat: &Catalog) -> Option<String> {
    slot_descriptor(slot_id).map(|d| cat.translate(d.label_key))
}

pub(super) fn lookup_param_command_label(
    command: &str,
    params_json: &str,
    cat: &Catalog,
) -> Option<String> {
    let params = serde_json::from_str::<Value>(params_json).ok()?;
    match command {
        "paragraph.align" => match params["align"].as_str() {
            Some("left") => translate_slot_label("paragraph.alignLeft", cat),
            Some("center") => translate_slot_label("paragraph.alignCenter", cat),
            Some("right") => translate_slot_label("paragraph.alignRight", cat),
            Some("both") => translate_slot_label("paragraph.alignJustify", cat),
            _ => None,
        },
        "edit.paste" => match params["mode"].as_str() {
            Some("keepTextOnly") => Some(cat.translate("contextMenu.pasteWithoutFormatting")),
            _ => Some(cat.translate("contextMenu.paste")),
        },
        "paragraph.lineSpacing" => params["multiple"]
            .as_f64()
            .map(|mult| format!("{} ({mult}×)", cat.translate("lineSpacing.label"))),
        "paragraph.indent" => params["deltaTwips"].as_i64().and_then(|delta| {
            let slot_id = if delta < 0 {
                "paragraph.decreaseIndent"
            } else {
                "paragraph.increaseIndent"
            };
            translate_slot_label(slot_id, cat)
        }),
        "paragraph.listToggle" => {
            let slot_id = match params["kind"].as_str() {
                Some("ordered" | "numbered") => "paragraph.listOrdered",
                _ => "paragraph.listBullet",
            };
            translate_slot_label(slot_id, cat)
        }
        _ => None,
    }
}

pub(super) fn shortcut_command_label(command: &str, params_json: &str, cat: &Catalog) -> String {
    if let Some(param_label) = lookup_param_command_label(command, params_json, cat) {
        return param_label;
    }
    if let Some(desc) = slot_descriptor(command) {
        return cat.translate(desc.label_key);
    }
    if let Some((_, key)) = COMMAND_LABEL_KEYS.iter().find(|&&(cmd, _)| cmd == command) {
        let translated = cat.translate(key);
        if !translated.starts_with("??") {
            return translated;
        }
    }
    let direct = cat.translate(command);
    if !direct.starts_with("??") {
        return direct;
    }
    command.to_owned()
}

pub(super) fn build_keyboard_command_table(
    st: &SettingsDialogState,
    entries: &[EffectiveShortcutEntry],
    platform: KeyPlatform,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let header = h_flex()
        .flex_row_dir(cx)
        .justify_between()
        .px_2p5()
        .py_1()
        .border_b_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary)
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(cat.translate("dialogs.settings.keyboardCommandCol"))
        .child(cat.translate("dialogs.settings.keyboardShortcutCol"));

    let mut list = v_flex().max_h(px(176.0)).overflow_y_scrollbar();
    if entries.is_empty() {
        list = list.child(
            div()
                .p_3()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.settings.keyboardEmptySearch")),
        );
    } else {
        for (idx, entry) in entries.iter().enumerate() {
            let selected =
                st.selected_shortcut_action_id.as_deref() == Some(entry.action_id.as_str());
            let label = shortcut_command_label(&entry.command, &entry.params_json, cat);
            let chord_text = entry
                .effective_chord
                .map(|c| format_chord(platform, c))
                .unwrap_or_else(|| cat.translate("dialogs.settings.keyboardUnbound"));
            let w = weak.clone();
            let action_id = entry.action_id.clone();

            let mut badge_row = h_flex().flex_row_dir(cx).items_center().gap_1p5();
            if entry.is_customized {
                badge_row = badge_row.child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .bg(cx.theme().primary.opacity(0.14))
                        .text_xs()
                        .text_color(cx.theme().primary)
                        .child(cat.translate("dialogs.settings.keyboardCustomBadge")),
                );
            }
            badge_row = badge_row.child(
                div()
                    .px_2()
                    .py_0p5()
                    .rounded_sm()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if entry.effective_chord.is_some() {
                        cx.theme().foreground
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(chord_text),
            );

            list = list.child(
                h_flex()
                    .id(SharedString::from(format!("settings-kbd-row-{idx}")))
                    .flex_row_dir(cx)
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2p5()
                    .py_1p5()
                    .cursor_pointer()
                    .border_b_1()
                    .border_color(cx.theme().border.opacity(0.5))
                    .bg(if selected {
                        cx.theme().primary.opacity(0.14)
                    } else {
                        cx.theme().background
                    })
                    .on_click(move |_, _, app| {
                        let _ = w.update(app, |view, cx| {
                            view.dialog_host.settings.selected_shortcut_action_id =
                                Some(action_id.clone());
                            view.dialog_host.settings.capturing_shortcut = false;
                            view.dialog_host.settings.pending_conflict = None;
                            view.dialog_host.settings.validation_error = None;
                            cx.notify();
                        });
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(cx.theme().foreground)
                                    .child(label),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(entry.command.clone()),
                            ),
                    )
                    .child(badge_row),
            );
        }
    }

    v_flex()
        .w_full()
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .overflow_hidden()
        .child(header)
        .child(list)
        .into_any_element()
}
