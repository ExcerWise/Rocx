use super::*;

pub(super) fn parse_bounded_u8(raw: &str, min: u8, max: u8, cat: &Catalog) -> Result<u8, String> {
    let val =
        eval_integer_usize(raw).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    let val_u8 =
        u8::try_from(val).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    if val_u8 < min || val_u8 > max {
        return Err(fmt_key(
            cat,
            "dialogs.validation.outOfRange",
            &[("min", &min.to_string()), ("max", &max.to_string())],
        ));
    }
    Ok(val_u8)
}

pub(super) fn parse_bounded_u16(
    raw: &str,
    min: u16,
    max: u16,
    cat: &Catalog,
) -> Result<u16, String> {
    let val =
        eval_integer_usize(raw).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    let val_u16 =
        u16::try_from(val).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    if val_u16 < min || val_u16 > max {
        return Err(fmt_key(
            cat,
            "dialogs.validation.outOfRange",
            &[("min", &min.to_string()), ("max", &max.to_string())],
        ));
    }
    Ok(val_u16)
}

pub(super) fn parse_bounded_pct_u16(
    raw: &str,
    min: u16,
    max: u16,
    cat: &Catalog,
) -> Result<u16, String> {
    let pct = eval_percent(raw).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    if !pct.is_finite() {
        return Err(cat.translate("dialogs.validation.invalidNumber"));
    }
    let rounded = pct.round();
    if rounded < f64::from(min) || rounded > f64::from(max) {
        return Err(fmt_key(
            cat,
            "dialogs.validation.outOfRange",
            &[("min", &format!("{min}%")), ("max", &format!("{max}%"))],
        ));
    }
    Ok(rounded as u16)
}

/// Formats the localized linked-template switch confirmation prompt body for `pending`.
pub(crate) fn format_language_template_prompt_body(
    cat: &Catalog,
    pending: &PendingLanguageTemplateSwitch,
) -> String {
    fmt_key(
        cat,
        "proofing.switchTemplatePromptBody",
        &[("template", &pending.display_rel_path)],
    )
}

/// Applies `lang_cmd` to `session` and, when `switch_template` is `true`, imports styles, defaults,
/// page setup, and attaches `<profile>/Templates/<folder>/Normal.dotx` in one undoable step.
pub(crate) fn apply_language_template_decision(
    session: &mut EditorSession,
    switch: &PendingLanguageTemplateSwitch,
    switch_template: bool,
    lang_cmd: &CommandRequest,
) -> Result<(), String> {
    if switch_template {
        let (resolved, bytes) = read_sandboxed_regular_file(
            session.sandbox(),
            &switch.template_path,
            session.resource_limits().max_package_bytes,
        )
        .map_err(|e| e.to_string())?;
        let (tpl_pkg, _) = open_template_for_editing(&bytes, session.resource_limits())
            .map_err(|e| e.to_string())?;
        session
            .apply_template_switch_and_language(&tpl_pkg, Some(&resolved), true, lang_cmd.clone())
            .map_err(|e| e.to_string())?;
        return Ok(());
    }
    session
        .execute_command(lang_cmd.clone())
        .map_err(|e| e.to_string())?;
    Ok(())
}

// --- GPUI Builders ---

pub(in super::super) fn build_spelling_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.spelling;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.error_message.as_deref(), cx));
    body.extend(info_banner(st.status_message.as_deref(), cx));

    if let Some(span) = st.current_span() {
        build_spelling_span_section(&mut body, st, span, host, weak.clone(), cat, cx);
    } else {
        body.push(
            div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("proofing.noIssues"))
                .into_any_element(),
        );
        if st.languagetool_enabled {
            body.push(build_languagetool_check_button(
                "sp-lt-check-empty",
                weak.clone(),
                cat,
                cx,
            ));
        }
    }

    let footer = dialog_footer_close_only(cat, cx, move |window, app| {
        let _ = weak.update(app, |view, cx| close_active_modal(view, window, cx));
    });
    (body, footer)
}

pub(super) fn spelling_category_label_and_title(
    span: &SpellingSpanItem,
    cat: &Catalog,
) -> (String, String) {
    let cat_label = match span.category {
        ProofCategory::Spelling => cat.translate("proofing.categorySpelling"),
        ProofCategory::Grammar => cat.translate("proofing.categoryGrammar"),
        ProofCategory::Style => cat.translate("proofing.categoryStyle"),
        ProofCategory::Compliance => cat.translate("proofing.categoryCompliance"),
    };
    let rule_title = builtin_rule_metadata()
        .iter()
        .find(|m| m.id == span.rule_code)
        .map(|m| cat.translate(m.title_key))
        .unwrap_or_else(|| span.rule_code.clone());
    (cat_label, rule_title)
}

pub(super) fn build_spelling_span_section(
    body: &mut Vec<AnyElement>,
    st: &SpellingDialogState,
    span: &SpellingSpanItem,
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) {
    let (cat_label, rule_title) = spelling_category_label_and_title(span, cat);
    let badge_color = match span.category {
        ProofCategory::Spelling => cx.theme().danger,
        ProofCategory::Grammar | ProofCategory::Compliance => cx.theme().primary,
        ProofCategory::Style => cx.theme().border,
    };
    let mut header = h_flex().flex_row_dir(cx).items_center().gap_2().child(
        div()
            .px_2()
            .py_0p5()
            .rounded_md()
            .bg(badge_color.opacity(0.14))
            .text_color(cx.theme().foreground)
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .child(cat_label),
    );
    if span.category != ProofCategory::Spelling && !rule_title.is_empty() {
        header = header.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(format!(
                    "{}: {}",
                    cat.translate("proofing.grammarRule"),
                    rule_title
                )),
        );
    }
    body.push(header.into_any_element());

    if !span.explanation.trim().is_empty() && span.category != ProofCategory::Spelling {
        body.extend(info_banner(Some(span.explanation.as_str()), cx));
    }

    let flagged_label = if span.category == ProofCategory::Spelling {
        cat.translate("proofing.notInDictionary")
    } else {
        cat.translate("proofing.grammarRule")
    };
    body.push(form_row(
        flagged_label,
        div().text_sm().child(span.word.clone()).into_any_element(),
        cx,
    ));
    body.push(form_row(
        cat.translate("proofing.replaceWith"),
        input_control(host, "proof.replacement", 260.0),
        cx,
    ));
    body.push(section_heading(cat.translate("proofing.suggestions"), cx));
    if span.suggestions.is_empty() {
        body.push(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.spelling.noSuggestions"))
                .into_any_element(),
        );
    } else {
        let mut sug_row = h_flex().flex_row_dir(cx).flex_wrap().gap_2();
        for (idx, sug) in span.suggestions.iter().take(6).enumerate() {
            let w = weak.clone();
            let sug_owned = sug.clone();
            sug_row = sug_row.child(
                option_pill(
                    SharedString::from(format!("sp-sug-{idx}")),
                    sug.clone(),
                    st.replacement_text == *sug,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.spelling.replacement_text = sug_owned.clone();
                        view.dialog_host.set_input_text(
                            "proof.replacement",
                            &sug_owned,
                            window,
                            cx,
                        );
                        cx.notify();
                    });
                }),
            );
        }
        body.push(sug_row.into_any_element());
    }
    body.push(build_spelling_actions_row(st, span, weak, cat, cx));
}

pub(in super::super) fn sync_spelling_replacement_input(
    view: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let next = view.dialog_host.spelling.replacement_text.clone();
    view.dialog_host
        .set_input_text("proof.replacement", &next, window, cx);
    view.invalidate_document_caches();
}

pub(super) fn build_languagetool_check_button(
    id: &'static str,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    _cx: &App,
) -> AnyElement {
    Button::new(id)
        .small()
        .outline()
        .icon(lucide_15_icon(IconName::Globe))
        .label(cat.translate("proofing.grammarCheckLt"))
        .on_click(move |_, window, app| {
            let _ = weak.update(app, |view, cx| {
                if let Err(err) = view
                    .dialog_host
                    .spelling
                    .check_current_with_languagetool(&mut view.state.session)
                {
                    view.dialog_host.spelling.error_message = Some(err);
                } else {
                    sync_spelling_replacement_input(view, window, cx);
                }
                cx.notify();
            });
        })
        .into_any_element()
}

pub(super) fn build_spelling_actions_row(
    st: &SpellingDialogState,
    span: &SpellingSpanItem,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_chg = weak.clone();
    let w_once = weak.clone();
    let mut row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .child(
            super::super::option_pill_with_icon_and_mnemonic(
                "sp-change",
                IconName::Replace,
                Some('R'),
                &cat.translate("proofing.change"),
                true,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_chg.update(app, |view, cx| {
                    if let Err(err) = view
                        .dialog_host
                        .spelling
                        .change_current(&mut view.state.session)
                    {
                        view.dialog_host.spelling.error_message = Some(err);
                    } else {
                        sync_spelling_replacement_input(view, window, cx);
                    }
                    cx.notify();
                });
            }),
        )
        .child(
            super::super::option_pill_with_mnemonic(
                "sp-ignore-once",
                Some('I'),
                &cat.translate("proofing.ignoreOnce"),
                false,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_once.update(app, |view, cx| {
                    view.dialog_host.spelling.ignore_once();
                    let next = view.dialog_host.spelling.replacement_text.clone();
                    view.dialog_host
                        .set_input_text("proof.replacement", &next, window, cx);
                    cx.notify();
                });
            }),
        );

    if span.category == ProofCategory::Spelling {
        let w_ign = weak.clone();
        let w_add = weak.clone();
        row = row
            .child(
                super::super::option_pill_with_mnemonic(
                    "sp-ignore",
                    Some('G'),
                    &cat.translate("proofing.ignoreAll"),
                    false,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w_ign.update(app, |view, cx| {
                        if let Err(err) = view
                            .dialog_host
                            .spelling
                            .ignore_current(&mut view.state.session)
                        {
                            view.dialog_host.spelling.error_message = Some(err);
                        } else {
                            sync_spelling_replacement_input(view, window, cx);
                        }
                        cx.notify();
                    });
                }),
            )
            .child(
                super::super::option_pill_with_icon_and_mnemonic(
                    "sp-add",
                    IconName::BookA,
                    Some('A'),
                    &cat.translate("proofing.addToDictionary"),
                    false,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w_add.update(app, |view, cx| {
                        let c = catalog(view.state.session.locale());
                        let profile = view.state.profile.clone();
                        if let Err(err) = view.dialog_host.spelling.add_current_to_dictionary(
                            &profile,
                            &mut view.state.session,
                            c,
                        ) {
                            view.dialog_host.spelling.error_message = Some(err);
                        } else {
                            sync_spelling_replacement_input(view, window, cx);
                        }
                        cx.notify();
                    });
                }),
            );
    } else {
        let w_dis = weak.clone();
        row = row.child(
            option_pill(
                "sp-disable-rule",
                cat.translate("proofing.grammarDisableRule"),
                false,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_dis.update(app, |view, cx| {
                    if let Err(err) = view
                        .dialog_host
                        .spelling
                        .disable_current_rule(&mut view.state.session)
                    {
                        view.dialog_host.spelling.error_message = Some(err);
                    } else {
                        sync_spelling_replacement_input(view, window, cx);
                    }
                    cx.notify();
                });
            }),
        );
    }

    if st.languagetool_enabled {
        row = row.child(build_languagetool_check_button(
            "sp-lt-check",
            weak,
            cat,
            cx,
        ));
    }
    row.into_any_element()
}

pub(in super::super) fn build_thesaurus_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.thesaurus;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let w_back = weak.clone();
    let w_lookup = weak.clone();
    let search_bar = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_2()
        .child(
            super::super::input_adjacent_button("thesaurus-back")
                .outline()
                .icon(lucide_15_icon(IconName::ArrowLeft))
                .label(cat.translate("dialogs.thesaurus.back"))
                .disabled(st.history.is_empty())
                .on_click(move |_, window, app| {
                    let _ = w_back.update(app, |view, cx| {
                        let c = catalog(view.state.session.locale());
                        if let Err(err) = view
                            .dialog_host
                            .thesaurus
                            .go_back(&mut view.state.session, c)
                        {
                            view.dialog_host.thesaurus.validation_error = Some(err);
                        } else {
                            let q = view.dialog_host.thesaurus.query_text.clone();
                            view.dialog_host
                                .set_input_text("thesaurus.query", &q, window, cx);
                        }
                        cx.notify();
                    });
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(input_control_full_width(host, "thesaurus.query")),
        )
        .child(
            super::super::input_adjacent_button("thesaurus-lookup")
                .outline()
                .icon(lucide_15_icon(IconName::Search))
                .label(cat.translate("dialogs.thesaurus.lookUp"))
                .on_click(move |_, window, app| {
                    let _ = w_lookup.update(app, |view, cx| {
                        let c = catalog(view.state.session.locale());
                        let q = view.dialog_host.thesaurus.query_text.clone();
                        if let Err(err) = view.dialog_host.thesaurus.lookup_word(
                            &mut view.state.session,
                            &q,
                            true,
                            c,
                        ) {
                            view.dialog_host.thesaurus.validation_error = Some(err);
                        } else {
                            let next = view.dialog_host.thesaurus.query_text.clone();
                            view.dialog_host
                                .set_input_text("thesaurus.query", &next, window, cx);
                        }
                        cx.notify();
                    });
                }),
        )
        .child(
            div()
                .flex_shrink_0()
                .px_2()
                .py_0p5()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(st.language.clone()),
        );
    body.push(form_row(
        cat.translate("dialogs.thesaurus.wordLabel"),
        search_bar,
        cx,
    ));

    body.push(build_thesaurus_senses_list(st, weak.clone(), cat, cx));

    let can_replace = st.has_target_word
        && st
            .selected_synonym
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
    let w_cancel = weak.clone();
    let w_replace = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            Button::new("thesaurus-cancel")
                .outline()
                .label(cat.translate("common.cancel"))
                .on_click(move |_, window, app| {
                    let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
                }),
        )
        .child(
            Button::new("thesaurus-replace")
                .primary()
                .icon(lucide_15_icon(IconName::Replace))
                .disabled(!can_replace)
                .label(cat.translate("dialogs.thesaurus.replace"))
                .on_click(move |_, window, app| {
                    let _ = w_replace.update(app, |view, cx| {
                        confirm_and_close_dialog(view, ActiveDialog::Thesaurus, window, cx);
                    });
                }),
        )
        .into_any_element();
    (body, footer)
}

pub(super) fn build_thesaurus_senses_list(
    st: &ThesaurusDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut list = v_flex()
        .w_full()
        .max_h(px(280.0))
        .overflow_y_scrollbar()
        .p_3()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_2p5();
    let Some(entry) = &st.entry else {
        let msg = if st.active_word.trim().is_empty() {
            cat.translate("dialogs.thesaurus.wordLabel")
        } else {
            fmt_key(
                cat,
                "dialogs.thesaurus.noResults",
                &[("word", &st.active_word)],
            )
        };
        return div()
            .w_full()
            .min_w_0()
            .max_h(px(280.0))
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .overflow_hidden()
            .child(
                list.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(msg),
                ),
            )
            .into_any_element();
    };

    for (s_idx, sense) in entry.senses.iter().enumerate() {
        let mut sense_box = v_flex().gap_1p5().pb_2().child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(format!("({}) {}", sense.part_of_speech, sense.meaning)),
        );
        if !sense.synonyms.is_empty() {
            sense_box = sense_box.child(build_thesaurus_term_pills(
                &cat.translate("dialogs.thesaurus.synonyms"),
                &sense.synonyms,
                st.selected_synonym.as_deref(),
                format!("th-syn-{s_idx}"),
                weak.clone(),
                cx,
            ));
        }
        if !sense.antonyms.is_empty() {
            sense_box = sense_box.child(build_thesaurus_term_pills(
                &cat.translate("dialogs.thesaurus.antonyms"),
                &sense.antonyms,
                st.selected_synonym.as_deref(),
                format!("th-ant-{s_idx}"),
                weak.clone(),
                cx,
            ));
        }
        list = list.child(sense_box);
    }
    list.into_any_element()
}

pub(super) fn build_thesaurus_term_pills(
    heading: &str,
    terms: &[String],
    selected: Option<&str>,
    prefix: String,
    weak: WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (idx, term) in terms.iter().enumerate() {
        let is_sel = selected == Some(term.as_str());
        let term_owned = term.clone();
        let w = weak.clone();
        row = row.child(
            option_pill(
                SharedString::from(format!("{prefix}-{idx}")),
                term.clone(),
                is_sel,
                cx,
            )
            .on_click(move |ev, window, app| {
                let _ = w.update(app, |view, cx| {
                    let already_selected = view.dialog_host.thesaurus.selected_synonym.as_deref()
                        == Some(term_owned.as_str());
                    if ev.click_count() >= 2 || already_selected {
                        let c = catalog(view.state.session.locale());
                        if let Err(err) = view.dialog_host.thesaurus.drill_down(
                            &mut view.state.session,
                            &term_owned,
                            c,
                        ) {
                            view.dialog_host.thesaurus.validation_error = Some(err);
                        } else {
                            let next = view.dialog_host.thesaurus.query_text.clone();
                            view.dialog_host
                                .set_input_text("thesaurus.query", &next, window, cx);
                        }
                    } else {
                        view.dialog_host.thesaurus.select_term(&term_owned);
                    }
                    cx.notify();
                });
            }),
        );
    }
    v_flex()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(heading.to_owned()),
        )
        .child(row)
        .into_any_element()
}
