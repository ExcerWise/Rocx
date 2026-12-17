use super::*;

/// Selects safe auto-fixable issues ordered per paragraph in descending `utf16_start`
/// order while skipping overlapping ranges.
#[must_use]
pub fn select_safe_batch_fixes(issues: &[ComplianceIssueItem]) -> Vec<ComplianceIssueItem> {
    let mut candidates: Vec<ComplianceIssueItem> = issues
        .iter()
        .filter(|issue| {
            issue.auto_fix_safe
                && issue.utf16_start < issue.utf16_end
                && issue.suggestions.first().is_some_and(|s| !s.is_empty())
        })
        .cloned()
        .collect();
    candidates.sort_by(|a, b| {
        a.paragraph_id
            .cmp(&b.paragraph_id)
            .then_with(|| b.utf16_start.cmp(&a.utf16_start))
            .then_with(|| b.utf16_end.cmp(&a.utf16_end))
    });

    let mut out = Vec::with_capacity(candidates.len());
    let mut current_para: Option<(u64, u32)> = None;
    for issue in candidates {
        match current_para {
            Some((pid, accepted_start)) if pid == issue.paragraph_id => {
                if issue.utf16_end <= accepted_start {
                    current_para = Some((pid, issue.utf16_start));
                    out.push(issue);
                }
            }
            _ => {
                current_para = Some((issue.paragraph_id, issue.utf16_start));
                out.push(issue);
            }
        }
    }
    out
}

/// Applies a picked `.json` compliance rule package from the native OS file picker.
pub(crate) fn apply_picked_compliance_pack_file(
    ws: &mut AppWorkspaceView,
    path: &Path,
    _window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let profile = ws.state.profile.clone();
    match ws
        .dialog_host
        .compliance
        .install_pack_from_file(&profile, path, &mut ws.state.session)
    {
        Ok(info) => {
            ws.dialog_host.compliance.status_message = Some(format!(
                "{} (v{}, {} rules)",
                info.language, info.version, info.rule_count
            ));
            ws.invalidate_document_caches();
        }
        Err(err) => {
            ws.dialog_host.compliance.error_message = Some(err);
        }
    }
    cx.notify();
}

pub(super) fn domain_label(domain: ComplianceDomain, cat: &Catalog) -> String {
    match domain {
        ComplianceDomain::Writing => cat.translate("compliance.domainWriting"),
        ComplianceDomain::Orthography => cat.translate("compliance.domainOrthography"),
        ComplianceDomain::Typography => cat.translate("compliance.domainTypography"),
    }
}

pub(super) fn domain_badge(domain: ComplianceDomain, cat: &Catalog, cx: &App) -> AnyElement {
    div()
        .px_2()
        .py_0p5()
        .rounded_md()
        .bg(cx.theme().primary.opacity(0.14))
        .text_color(cx.theme().foreground)
        .text_xs()
        .line_height(gpui_kit::relative(1.4))
        .font_weight(FontWeight::SEMIBOLD)
        .child(domain_label(domain, cat))
        .into_any_element()
}

pub(in super::super) fn finish_compliance_correct_dialog(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    if ws.dialog_host.compliance_correct.return_to_overview {
        ws.dialog_host.compliance_correct.return_to_overview = false;
        ws.dialog_host
            .compliance
            .refresh_from_session(&mut ws.state.session);
        ws.dialog_host.pending_preserve_dialog = Some(ActiveDialog::Compliance);
        ws.open_dialog_for_kind(ActiveDialog::Compliance, window, cx);
    } else {
        close_active_modal(ws, window, cx);
    }
}

/// Executes **Confirm** on [`ActiveDialog::ComplianceCorrect`].
pub(in super::super) fn confirm_compliance_correct_action(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    match ws
        .dialog_host
        .compliance_correct
        .apply_fix(&mut ws.state.session)
    {
        Ok(()) => {
            ws.invalidate_document_caches();
            finish_compliance_correct_dialog(ws, window, cx);
        }
        Err(err) => {
            ws.dialog_host.compliance_correct.error_message = Some(err);
            cx.notify();
        }
    }
}

/// Builds body + footer for [`ActiveDialog::ComplianceCorrect`].
pub(in super::super) fn build_compliance_correct_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.compliance_correct;
    let mut body = Vec::new();

    if let Some(banner) = error_banner(st.error_message.as_deref(), cx) {
        body.push(banner);
    }

    let header = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .flex_wrap()
        .gap_2()
        .child(domain_badge(st.domain, cat, cx))
        .child(
            div()
                .text_sm()
                .line_height(gpui_kit::relative(1.4))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(st.rule_title.clone()),
        )
        .child(
            div()
                .px_1p5()
                .py_0p5()
                .rounded_sm()
                .bg(cx.theme().secondary)
                .text_xs()
                .line_height(gpui_kit::relative(1.35))
                .text_color(cx.theme().muted_foreground)
                .child(st.language.clone()),
        );
    body.push(header.into_any_element());

    if !st.message.trim().is_empty() {
        body.extend(info_banner(Some(st.message.as_str()), cx));
    }

    if !st.source_ref.trim().is_empty() {
        body.push(form_row(
            cat.translate("compliance.correctDialog.source"),
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(st.source_ref.clone()),
            cx,
        ));
    }

    let current_preview = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .flex_wrap()
        .gap_1()
        .w_full()
        .p_2()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .text_sm()
        .line_height(gpui_kit::relative(1.45))
        .child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(st.context_before.clone()),
        )
        .child(
            div()
                .px_1()
                .rounded_sm()
                .bg(cx.theme().primary.opacity(0.18))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(st.current_text.clone()),
        )
        .child(
            div()
                .text_color(cx.theme().muted_foreground)
                .child(st.context_after.clone()),
        );

    body.push(form_row(
        cat.translate("compliance.correctDialog.currentText"),
        current_preview,
        cx,
    ));

    body.push(form_row(
        cat.translate("compliance.correctDialog.correctedText"),
        input_control_full_width(&ws.dialog_host, "compliance.replacement"),
        cx,
    ));

    if st.suggestions.len() > 1 {
        let mut chips = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
        for (idx, sug) in st.suggestions.iter().enumerate() {
            let selected = sug == &st.replacement_text;
            let next_val = sug.clone();
            let w_chip = weak.clone();
            chips = chips.child(
                option_pill(
                    gpui_kit::SharedString::from(format!("compliance-sug-{idx}")),
                    sug.clone(),
                    selected,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w_chip.update(app, |view, cx| {
                        view.dialog_host.compliance_correct.replacement_text = next_val.clone();
                        view.dialog_host.set_input_text(
                            "compliance.replacement",
                            &next_val,
                            window,
                            cx,
                        );
                        cx.notify();
                    });
                }),
            );
        }
        body.push(form_row("", chips, cx));
    }

    let w_cancel = weak.clone();
    let w_ignore = weak.clone();
    let w_confirm = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .w_full()
        .gap_2()
        .child(
            Button::new("compliance-correct-ignore")
                .outline()
                .label(cat.translate("compliance.contextMenu.dontCheckThis"))
                .on_click(move |_, window, app| {
                    let _ = w_ignore.update(app, |view, cx| {
                        match view
                            .dialog_host
                            .compliance_correct
                            .ignore_occurrence(&mut view.state.session)
                        {
                            Ok(()) => {
                                view.invalidate_document_caches();
                                finish_compliance_correct_dialog(view, window, cx);
                            }
                            Err(err) => {
                                view.dialog_host.compliance_correct.error_message = Some(err);
                                cx.notify();
                            }
                        }
                    });
                }),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_2()
                .child(
                    Button::new("compliance-correct-cancel")
                        .outline()
                        .label(cat.translate("compliance.correctDialog.cancel"))
                        .on_click(move |_, window, app| {
                            let _ = w_cancel.update(app, |view, cx| {
                                finish_compliance_correct_dialog(view, window, cx);
                            });
                        }),
                )
                .child(
                    Button::new("compliance-correct-confirm")
                        .primary()
                        .label(cat.translate("compliance.correctDialog.confirm"))
                        .on_click(move |_, window, app| {
                            let _ = w_confirm.update(app, |view, cx| {
                                confirm_compliance_correct_action(view, window, cx);
                            });
                        }),
                ),
        )
        .into_any_element();

    (body, footer)
}

pub(super) fn build_overview_tab(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let st = &ws.dialog_host.compliance;
    let mut items = Vec::new();

    let langs_summary = if st.detected_languages.is_empty() {
        "-".to_owned()
    } else {
        st.detected_languages
            .iter()
            .map(|(lang, count)| format!("{lang} ({count})"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    items.push(form_row(
        cat.translate("compliance.detectedLanguages"),
        div()
            .text_xs()
            .line_height(gpui_kit::relative(1.4))
            .text_color(cx.theme().foreground)
            .child(langs_summary),
        cx,
    ));

    let visible_issues = st.filtered_issues();
    let visible_owned: Vec<ComplianceIssueItem> = visible_issues.iter().copied().cloned().collect();
    let safe_fix_count = select_safe_batch_fixes(&visible_owned).len();

    let domain_options = compliance_domain_filter_options(st, cat);
    let w_domain = weak.clone();
    let filters_and_actions = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .flex_wrap()
        .justify_between()
        .items_center()
        .gap_2()
        .child(div().flex_1().min_w_0().child(render_radio_selector(
            "comp-domain-radio",
            &domain_options,
            st.domain_filter,
            true,
            move |domain, _, app| {
                let _ = w_domain.update(app, |view, cx| {
                    view.dialog_host.compliance.domain_filter = domain;
                    cx.notify();
                });
            },
            cx,
        )));
    items.push(filters_and_actions.into_any_element());

    let w_verify = weak.clone();
    let w_safe = weak.clone();
    let w_reset = weak.clone();
    let safe_label = if safe_fix_count > 0 {
        format!(
            "{} ({safe_fix_count})",
            cat.translate("compliance.correctAllSafe")
        )
    } else {
        cat.translate("compliance.correctAllSafe")
    };
    let reset_label = fmt_key(
        cat,
        "compliance.resetIgnored",
        &[("count", &st.ignored_count.to_string())],
    );
    let action_bar = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .flex_wrap()
        .gap_2()
        .child(
            Button::new("comp-verify-btn")
                .small()
                .outline()
                .label(cat.translate("compliance.verifyDocument"))
                .on_click(move |_, _, app| {
                    let _ = w_verify.update(app, |view, cx| {
                        view.dialog_host
                            .compliance
                            .refresh_from_session(&mut view.state.session);
                        view.invalidate_document_caches();
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("comp-correct-safe-btn")
                .small()
                .primary()
                .label(safe_label)
                .disabled(safe_fix_count == 0)
                .on_click(move |_, _, app| {
                    let _ = w_safe.update(app, |view, cx| {
                        match view
                            .dialog_host
                            .compliance
                            .apply_all_safe(&mut view.state.session)
                        {
                            Ok(_) => view.invalidate_document_caches(),
                            Err(err) => view.dialog_host.compliance.error_message = Some(err),
                        }
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("comp-reset-ignored-btn")
                .small()
                .outline()
                .label(reset_label)
                .disabled(st.ignored_count == 0)
                .on_click(move |_, _, app| {
                    let _ = w_reset.update(app, |view, cx| {
                        match view
                            .dialog_host
                            .compliance
                            .reset_ignored(&mut view.state.session)
                        {
                            Ok(()) => view.invalidate_document_caches(),
                            Err(err) => view.dialog_host.compliance.error_message = Some(err),
                        }
                        cx.notify();
                    });
                }),
        );
    items.push(action_bar.into_any_element());

    // Bordered outer container prevents the border from scrolling with its inner viewport.
    let list_body: AnyElement = if visible_issues.is_empty() {
        div()
            .w_full()
            .h(px(280.0))
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .line_height(gpui_kit::relative(1.4))
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("compliance.noViolations"))
            .into_any_element()
    } else {
        let mut list = v_flex()
            .w_full()
            .min_w_0()
            .max_h(px(300.0))
            .overflow_y_scrollbar()
            .p_2()
            .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
            .pb_2()
            .gap_2();
        for (idx, issue) in visible_issues.into_iter().enumerate() {
            let sug_preview = issue
                .suggestions
                .first()
                .map(|s| format!(" -> {s}"))
                .unwrap_or_default();
            let issue_correct = issue.clone();
            let issue_jump = issue.clone();
            let issue_ignore = issue.clone();
            let w_corr = weak.clone();
            let w_jump = weak.clone();
            let w_ign = weak.clone();

            let mut header_row = h_flex()
                .flex_row_dir(cx)
                .items_center()
                .flex_wrap()
                .gap_1p5()
                .child(domain_badge(issue.domain, cat, cx))
                .child(
                    div()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.4))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().foreground)
                        .child(issue.rule_title.clone()),
                )
                .child(
                    div()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.35))
                        .text_color(cx.theme().muted_foreground)
                        .child(format!("[{}] {}", issue.language, issue.source_ref)),
                );
            if let Some(page) = issue.page_number {
                let page_label = fmt_key(
                    cat,
                    "dialogs.convertMaster.pageBadge",
                    &[("page", &page.to_string())],
                );
                header_row = header_row.child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .bg(cx.theme().muted)
                        .text_xs()
                        .line_height(gpui_kit::relative(1.35))
                        .text_color(cx.theme().muted_foreground)
                        .child(page_label),
                );
            }

            let row = v_flex()
                .w_full()
                .min_w_0()
                .p_2()
                .gap_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border.opacity(0.6))
                .bg(cx.theme().secondary.opacity(0.35))
                .child(header_row)
                .child(
                    div()
                        .w_full()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.4))
                        .text_color(cx.theme().foreground)
                        .child(format!(
                            "\"{}\"{} — {}",
                            issue.current_text, sug_preview, issue.message
                        )),
                )
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .justify_flex_end()
                        .gap_1p5()
                        .child(
                            Button::new(gpui_kit::SharedString::from(format!(
                                "comp-row-jump-{idx}"
                            )))
                            .small()
                            .outline()
                            .label(cat.translate("compliance.correctDialog.jumpTo"))
                            .on_click(move |_, window, app| {
                                let _ = w_jump.update(app, |view, cx| {
                                    match view
                                        .dialog_host
                                        .compliance
                                        .jump_to_issue(&mut view.state.session, &issue_jump)
                                    {
                                        Ok(()) => {
                                            view.dialog_host.compliance.error_message = None;
                                            view.state.sync_chrome_from_session();
                                            reveal_selection_in_workspace(view, window, cx);
                                        }
                                        Err(err) => {
                                            view.dialog_host.compliance.error_message = Some(err);
                                        }
                                    }
                                    cx.notify();
                                });
                            }),
                        )
                        .child(
                            Button::new(gpui_kit::SharedString::from(format!(
                                "comp-row-ign-{idx}"
                            )))
                            .small()
                            .outline()
                            .label(cat.translate("compliance.contextMenu.dontCheckThis"))
                            .on_click(move |_, _, app| {
                                let _ = w_ign.update(app, |view, cx| {
                                    match view
                                        .dialog_host
                                        .compliance
                                        .ignore_issue(&mut view.state.session, &issue_ignore)
                                    {
                                        Ok(()) => view.invalidate_document_caches(),
                                        Err(err) => {
                                            view.dialog_host.compliance.error_message = Some(err);
                                        }
                                    }
                                    cx.notify();
                                });
                            }),
                        )
                        .child(
                            Button::new(gpui_kit::SharedString::from(format!(
                                "comp-row-corr-{idx}"
                            )))
                            .small()
                            .primary()
                            .label(cat.translate("compliance.correctDialog.correct"))
                            .on_click(move |_, window, app| {
                                let _ = w_corr.update(app, |view, cx| {
                                    view.dialog_host.compliance_correct =
                                        ComplianceCorrectDialogState::from_overview_issue(
                                            &issue_correct,
                                        );
                                    view.dialog_host.pending_preserve_dialog =
                                        Some(ActiveDialog::ComplianceCorrect);
                                    view.open_dialog_for_kind(
                                        ActiveDialog::ComplianceCorrect,
                                        window,
                                        cx,
                                    );
                                });
                            }),
                        ),
                );
            list = list.child(row);
        }
        list.into_any_element()
    };

    items.push(
        div()
            .w_full()
            .min_w_0()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .overflow_hidden()
            .child(list_body)
            .into_any_element(),
    );

    items
}

pub(super) fn build_settings_tab(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let st = &ws.dialog_host.compliance;
    let mut items = Vec::new();

    let w_en = weak.clone();
    items.push(render_checkbox_line(
        "comp-set-enabled",
        cat.translate("compliance.enableMonitoring"),
        st.config.enabled,
        move |checked, _, app| {
            let _ = w_en.update(app, |view, cx| {
                view.dialog_host.compliance.config.enabled = *checked;
                cx.notify();
            });
        },
    ));

    let w_wr = weak.clone();
    let w_or = weak.clone();
    let w_ty = weak.clone();
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_4()
            .child(render_checkbox_line(
                "comp-set-writing",
                cat.translate("compliance.domainWriting"),
                st.config.check_writing,
                move |checked, _, app| {
                    let _ = w_wr.update(app, |view, cx| {
                        view.dialog_host.compliance.config.check_writing = *checked;
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "comp-set-orthography",
                cat.translate("compliance.domainOrthography"),
                st.config.check_orthography,
                move |checked, _, app| {
                    let _ = w_or.update(app, |view, cx| {
                        view.dialog_host.compliance.config.check_orthography = *checked;
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "comp-set-typography",
                cat.translate("compliance.domainTypography"),
                st.config.check_typography,
                move |checked, _, app| {
                    let _ = w_ty.update(app, |view, cx| {
                        view.dialog_host.compliance.config.check_typography = *checked;
                        cx.notify();
                    });
                },
            ))
            .into_any_element(),
    );

    items.push(section_heading(cat.translate("compliance.rulePacks"), cx));

    let (pack_labels, pack_selected_idx) =
        compliance_rule_pack_dropdown_options(&st.packs, st.selected_pack_language.as_deref());
    let pack_langs: Vec<String> = st.packs.iter().map(|p| p.language.clone()).collect();
    let w_pk = weak.clone();
    items.push(render_dropdown_index_selector(
        "comp-pack-dd",
        &pack_labels,
        pack_selected_idx,
        220.0,
        move |idx, _, app| {
            if let Some(lang) = pack_langs.get(idx).cloned() {
                let _ = w_pk.update(app, |view, cx| {
                    view.dialog_host.compliance.selected_pack_language = Some(lang);
                    cx.notify();
                });
            }
        },
        cx,
    ));

    let selected_pack = st
        .selected_pack_language
        .as_deref()
        .and_then(|lang| st.packs.iter().find(|p| p.language == lang));
    if let Some(pack) = selected_pack {
        let meta_line = format!(
            "{} (v{}, {} rules) — {}",
            pack.language,
            pack.version,
            pack.rule_count,
            pack.sources.join("; ")
        );
        items.extend(info_banner(Some(meta_line.as_str()), cx));
    }

    let sel_lang = st.selected_pack_language.as_deref();
    let mut rules_list = v_flex()
        .w_full()
        .min_w_0()
        .max_h(px(176.0))
        .overflow_y_scrollbar()
        .p_2()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .pb_2()
        .gap_1p5();
    let mut shown_rules = 0usize;
    for rule in &st.rules {
        if sel_lang.is_some_and(|l| rule.language != l) {
            continue;
        }
        shown_rules += 1;
        let enabled = !st.config.disabled_rules.contains(&rule.id);
        let rule_id = rule.id.clone();
        let w_r = weak.clone();
        let label = format!(
            "[{}] {} ({})",
            domain_label(rule.domain, cat),
            rule.title,
            rule.source_ref
        );
        rules_list = rules_list.child(render_checkbox_line(
            gpui_kit::SharedString::from(format!("comp-rule-{shown_rules}")),
            label,
            enabled,
            move |checked, _, app| {
                let _ = w_r.update(app, |view, cx| {
                    view.dialog_host.compliance.toggle_rule(&rule_id, *checked);
                    cx.notify();
                });
            },
        ));
    }
    items.push(
        div()
            .w_full()
            .min_w_0()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .overflow_hidden()
            .child(rules_list)
            .into_any_element(),
    );

    let is_user_pack = selected_pack.is_some_and(|p| p.source == DictionaryPackSource::User);
    let w_imp = weak.clone();
    let w_rem = weak;
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .justify_between()
            .items_center()
            .gap_2()
            .child(
                Button::new("comp-import-pack")
                    .small()
                    .outline()
                    .label(cat.translate("compliance.importPack"))
                    .on_click(move |_, window, app| {
                        let _ = w_imp.update(app, |view, cx| {
                            view.open_native_file_dialog(
                                FileDialogKind::InstallCompliancePack,
                                window,
                                cx,
                            );
                        });
                    }),
            )
            .child(
                Button::new("comp-remove-pack")
                    .small()
                    .outline()
                    .label(cat.translate("compliance.removePack"))
                    .disabled(!is_user_pack)
                    .on_click(move |_, _, app| {
                        let _ = w_rem.update(app, |view, cx| {
                            let profile = view.state.profile.clone();
                            match view
                                .dialog_host
                                .compliance
                                .remove_selected_user_pack(&profile, &mut view.state.session)
                            {
                                Ok(_) => view.invalidate_document_caches(),
                                Err(err) => view.dialog_host.compliance.error_message = Some(err),
                            }
                            cx.notify();
                        });
                    }),
            )
            .into_any_element(),
    );

    items
}
