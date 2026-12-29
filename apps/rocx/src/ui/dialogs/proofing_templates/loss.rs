use super::*;

pub(in super::super) fn build_recovery_prompt_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let drafts = &ws.state.chrome.pending_recovery_drafts;
    let mut body = vec![
        div()
            .text_sm()
            .child(cat.translate("recovery.backupAvailable"))
            .into_any_element(),
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("recovery.chooseDraftHint"))
            .into_any_element(),
    ];
    let mut list = v_flex().max_h(px(220.0)).overflow_y_scrollbar().gap_2();
    if drafts.is_empty() {
        list = list.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("recovery.noDrafts")),
        );
    } else {
        for (idx, draft) in drafts.iter().enumerate() {
            let doc_id = draft.doc_id.clone();
            let candidate = draft.clone();
            let confirm = ws.dialog_host.discard_candidate.as_ref() == Some(draft);
            let w_restore = weak.clone();
            let w_discard = weak.clone();
            let human_time =
                crate::recovery_bridge::format_epoch_utc_human(draft.timestamp_epoch_secs);
            let mod_txt = fmt_key(cat, "recovery.modifiedAt", &[("time", &human_time)]);
            let discard_label = if confirm {
                format!(
                    "{} · {}?",
                    cat.translate("compliance.correctDialog.confirm"),
                    cat.translate("recovery.discardDraft")
                )
            } else {
                cat.translate("recovery.discardDraft")
            };
            let cancel_or_restore = if confirm {
                let mut cancel = Button::new("cancel-discard")
                    .outline()
                    .label(cat.translate("common.cancel"));
                if let Some(focus) = ws.dialog_host.safe_action_focus.as_ref() {
                    cancel = cancel.track_focus(focus);
                }
                cancel
                    .on_click(move |_, _, app| {
                        let _ = w_restore.update(app, |view, cx| {
                            view.dialog_host.discard_candidate = None;
                            cx.notify();
                        });
                    })
                    .into_any_element()
            } else {
                option_pill_with_icon(
                    SharedString::from(format!("rec-rst-{idx}")),
                    IconName::RotateCcw,
                    cat.translate("recovery.restoreDraft"),
                    true,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w_restore.update(app, |view, cx| {
                        view.dialog_host.discard_candidate = None;
                        view.restore_recovery_draft(&doc_id, window, cx);
                        if view.state.chrome.active_dialog == ActiveDialog::None {
                            close_active_modal(view, window, cx);
                        }
                    });
                })
                .into_any_element()
            };
            list = list.child(
                h_flex()
                    .flex_row_dir(cx)
                    .justify_between()
                    .items_center()
                    .p_3()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded_md()
                    .child(
                        v_flex()
                            .gap_0p5()
                            .child(div().text_sm().child(draft.display_name.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(mod_txt),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_row_dir(cx)
                            .gap_2()
                            .child(cancel_or_restore)
                            .child(
                                option_pill_with_icon(
                                    SharedString::from(format!("rec-dsc-{idx}-{confirm}")),
                                    IconName::Trash,
                                    discard_label,
                                    false,
                                    cx,
                                )
                                .on_click(move |_, window, app| {
                                    let _ = w_discard.update(app, |view, cx| {
                                        confirm_discard(view, &candidate, confirm, window, cx);
                                        if view.state.chrome.active_dialog == ActiveDialog::None {
                                            close_active_modal(view, window, cx);
                                        }
                                    });
                                }),
                            ),
                    ),
            );
        }
    }
    body.extend(error_banner(ws.dialog_host.recovery_error.as_deref(), cx));
    body.push(list.into_any_element());

    let footer = Button::new("recovery-keep")
        .outline()
        .label(cat.translate("recovery.keep"))
        .on_click(move |_, window, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.discard_candidate = None;
                view.dialog_host.recovery_error = None;
                view.dismiss_recovery_prompt(cx);
                close_active_modal(view, window, cx);
            });
        })
        .into_any_element();
    (body, footer)
}

pub(in super::super) fn build_unsaved_changes_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let doc_name = ws
        .state
        .session
        .lifecycle()
        .source_path
        .as_deref()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| cat.translate("titleBar.untitled"));
    let body_msg = fmt_key(cat, "savePrompt.body", &[("name", &doc_name)]);
    let save_lbl = cat.translate("savePrompt.save");
    let dont_save_lbl = cat.translate("savePrompt.dontSave");
    let cancel_lbl = cat.translate("common.cancel");

    let body = vec![div().text_sm().child(body_msg).into_any_element()];

    let w_save = weak.clone();
    let w_discard = weak.clone();
    let w_cancel = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            super::super::option_pill_with_mnemonic(
                "unsaved-cancel",
                Some('C'),
                &cancel_lbl,
                false,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_cancel.update(app, |view, cx| {
                    view.state.cancel_pending_lifecycle_action();
                    close_active_modal(view, window, cx);
                });
            }),
        )
        .child(
            super::super::option_pill_with_icon_and_mnemonic(
                "unsaved-discard",
                IconName::Trash,
                Some('D'),
                &dont_save_lbl,
                false,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_discard.update(app, |view, cx| {
                    close_active_modal(view, window, cx);
                    super::super::run_on_workspace_window(view, cx, |ws, ws_win, ws_cx| {
                        ws.resolve_unsaved_discard(ws_win, ws_cx);
                    });
                });
            }),
        )
        .child(
            super::super::option_pill_with_icon_and_mnemonic(
                "unsaved-save",
                IconName::Save,
                Some('S'),
                &save_lbl,
                true,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_save.update(app, |view, cx| {
                    close_active_modal(view, window, cx);
                    super::super::run_on_workspace_window(view, cx, |ws, ws_win, ws_cx| {
                        ws.resolve_unsaved_save(ws_win, ws_cx);
                    });
                });
            }),
        )
        .into_any_element();

    (body, footer)
}

pub(in super::super) fn should_cancel_unsaved_on_close(active: ActiveDialog) -> bool {
    active == ActiveDialog::UnsavedChangesPrompt
}

pub(super) fn build_markdown_save_loss_spec<'a>(
    pending: &'a PendingMarkdownSave,
) -> SaveLossDialogSpec<'a> {
    SaveLossDialogSpec {
        kind: SaveLossPromptKind::Markdown,
        target_display_name: &pending.target_display_name,
        category_keys: pending.categories.iter().map(|c| c.i18n_key()).collect(),
        allow_save_as_docx: !matches!(pending.mode, MarkdownSaveMode::Export { .. }),
        body_key: "markdownSave.body",
        continue_note_key: "markdownSave.continueNote",
        save_as_docx_key: "markdownSave.saveAsDocx",
        confirm_key: "markdownSave.saveAsMarkdown",
        cancel_id: "md-save-cancel",
        docx_id: "md-save-as-docx",
        confirm_id: "md-save-confirm",
    }
}

pub(super) fn build_odt_save_loss_spec<'a>(pending: &'a PendingOdtSave) -> SaveLossDialogSpec<'a> {
    SaveLossDialogSpec {
        kind: SaveLossPromptKind::Odt,
        target_display_name: &pending.target_display_name,
        category_keys: pending.categories.iter().map(|c| c.i18n_key()).collect(),
        allow_save_as_docx: !matches!(pending.mode, OdtSaveMode::Export { .. }),
        body_key: "odtSave.body",
        continue_note_key: "odtSave.continueNote",
        save_as_docx_key: "odtSave.saveAsDocx",
        confirm_key: "odtSave.saveAsOdt",
        cancel_id: "odt-save-cancel",
        docx_id: "odt-save-as-docx",
        confirm_id: "odt-save-confirm",
    }
}

pub(super) fn build_save_loss_fallback(
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let footer = dialog_footer_close_only(cat, cx, move |window, app| {
        let _ = weak.update(app, |view, cx| close_active_modal(view, window, cx));
    });
    (Vec::new(), footer)
}

pub(super) fn build_save_loss_dialog(
    spec: SaveLossDialogSpec<'_>,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let intro = if spec.allow_save_as_docx {
        fmt_key(cat, spec.body_key, &[("name", spec.target_display_name)])
    } else {
        fmt_key(
            cat,
            "exportLoss.copyBody",
            &[
                ("name", spec.target_display_name),
                (
                    "format",
                    &cat.translate(match spec.kind {
                        SaveLossPromptKind::Markdown => "exportLoss.format.markdown",
                        SaveLossPromptKind::Odt => "exportLoss.format.odt",
                    }),
                ),
            ],
        )
    };
    let mut cat_list = v_flex()
        .w_full()
        .gap_2()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary);
    for key in spec.category_keys {
        cat_list = cat_list.child(div().text_sm().child(format!("• {}", cat.translate(key))));
    }

    let body = vec![scrollable_dialog_body(
        "save-loss-body-scroll",
        vec![
            div().text_sm().child(intro).into_any_element(),
            cat_list.into_any_element(),
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate(if spec.allow_save_as_docx {
                    spec.continue_note_key
                } else {
                    "exportLoss.copyNote"
                }))
                .into_any_element(),
        ],
    )];

    let kind = spec.kind;
    let w_cancel = weak.clone();
    let w_docx = weak.clone();
    let w_save = weak;

    let mut footer_row = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            super::super::mnemonics::button_with_mnemonic(
                spec.cancel_id,
                Some('C'),
                &cat.translate("common.cancel"),
                super::super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .outline()
            .on_click(move |_, window, app| {
                let _ = w_cancel.update(app, |view, cx| {
                    match kind {
                        SaveLossPromptKind::Markdown => {
                            view.cancel_pending_markdown_save(window, cx);
                        }
                        SaveLossPromptKind::Odt => view.cancel_pending_odt_save(window, cx),
                    }
                    close_active_modal(view, window, cx);
                });
            }),
        );

    footer_row = footer_row.child(
        super::super::mnemonics::button_with_mnemonic(
            spec.confirm_id,
            Some('E'),
            &cat.translate(if spec.allow_save_as_docx {
                spec.confirm_key
            } else {
                "exportLoss.continueExport"
            }),
            super::super::mnemonics::current_dialog_show_mnemonics(),
            cx,
        )
        .outline()
        .on_click(move |_, window, app| {
            let _ =
                w_save.update(app, |view, cx| {
                    close_active_modal(view, window, cx);
                    super::super::run_on_workspace_window(view, cx, move |ws, ws_win, ws_cx| {
                        match kind {
                            SaveLossPromptKind::Markdown => {
                                ws.confirm_pending_markdown_save(ws_win, ws_cx);
                            }
                            SaveLossPromptKind::Odt => ws.confirm_pending_odt_save(ws_win, ws_cx),
                        }
                    });
                });
        }),
    );

    if spec.allow_save_as_docx {
        footer_row = footer_row.child(
            super::super::mnemonics::button_with_mnemonic(
                spec.docx_id,
                Some('S'),
                &cat.translate(spec.save_as_docx_key),
                super::super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .primary()
            .icon(lucide_15_icon(IconName::Save))
            .on_click(move |_, window, app| {
                let _ = w_docx.update(app, |view, cx| {
                    close_active_modal(view, window, cx);
                    super::super::run_on_workspace_window(view, cx, move |ws, ws_win, ws_cx| {
                        match kind {
                            SaveLossPromptKind::Markdown => {
                                ws.redirect_pending_markdown_save_to_docx(ws_win, ws_cx);
                            }
                            SaveLossPromptKind::Odt => {
                                ws.redirect_pending_odt_save_to_docx(ws_win, ws_cx);
                            }
                        }
                    });
                });
            }),
        );
    }

    (body, footer_row.into_any_element())
}

pub(in super::super) fn build_markdown_save_loss_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let Some(pending) = ws.state.pending_markdown_save.as_ref() else {
        return build_save_loss_fallback(weak, cat, cx);
    };
    build_save_loss_dialog(build_markdown_save_loss_spec(pending), weak, cat, cx)
}

pub(in super::super) fn build_odt_save_loss_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let Some(pending) = ws.state.pending_odt_save.as_ref() else {
        return build_save_loss_fallback(weak, cat, cx);
    };
    build_save_loss_dialog(build_odt_save_loss_spec(pending), weak, cat, cx)
}

pub(in super::super) fn build_export_loss_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let Some(pending) = ws.state.pending_export_loss.as_ref() else {
        return build_save_loss_fallback(weak, cat, cx);
    };
    let intro = fmt_key(
        cat,
        if pending.mode == crate::state::ExportLossMode::Export {
            "exportLoss.copyBody"
        } else {
            "exportLoss.body"
        },
        &[
            ("name", &pending.target_display_name),
            ("format", &pending.format_label),
        ],
    );
    let mut cat_list = v_flex()
        .w_full()
        .gap_2()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary);
    for key in &pending.i18n_keys {
        cat_list = cat_list.child(div().text_sm().child(format!("• {}", cat.translate(key))));
    }
    let body = vec![scrollable_dialog_body(
        "export-loss-body-scroll",
        vec![
            div().text_sm().child(intro).into_any_element(),
            cat_list.into_any_element(),
        ],
    )];

    let w_cancel = weak.clone();
    let w_docx = weak.clone();
    let w_save = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            super::super::mnemonics::button_with_mnemonic(
                "export-loss-cancel",
                Some('C'),
                &cat.translate("common.cancel"),
                super::super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .outline()
            .on_click(move |_, window, app| {
                let _ = w_cancel.update(app, |view, cx| {
                    view.cancel_pending_export_loss(window, cx);
                    close_active_modal(view, window, cx);
                });
            }),
        )
        .child(
            super::super::mnemonics::button_with_mnemonic(
                "export-loss-continue",
                Some('E'),
                &cat.translate(if pending.mode == crate::state::ExportLossMode::Export {
                    "exportLoss.continueExport"
                } else {
                    "toolbar.save"
                }),
                super::super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .outline()
            .on_click(move |_, window, app| {
                let _ = w_save.update(app, |view, cx| {
                    close_active_modal(view, window, cx);
                    super::super::run_on_workspace_window(view, cx, |ws, ws_win, ws_cx| {
                        ws.confirm_pending_export_loss(ws_win, ws_cx);
                    });
                });
            }),
        )
        .children(
            (pending.mode != crate::state::ExportLossMode::Export).then(|| {
                super::super::mnemonics::button_with_mnemonic(
                    "export-loss-docx",
                    Some('S'),
                    &cat.translate("exportLoss.saveAsDocx"),
                    super::super::mnemonics::current_dialog_show_mnemonics(),
                    cx,
                )
                .primary()
                .icon(lucide_15_icon(IconName::Save))
                .on_click(move |_, window, app| {
                    let _ = w_docx.update(app, |view, cx| {
                        close_active_modal(view, window, cx);
                        super::super::run_on_workspace_window(view, cx, |ws, ws_win, ws_cx| {
                            ws.redirect_pending_export_loss_to_docx(ws_win, ws_cx);
                        });
                    });
                })
            }),
        )
        .into_any_element();

    (body, footer)
}

pub(crate) fn apply_license_install_outcome(
    state: &mut AboutDialogState,
    hooks: &dyn crate::launcher::EditionHooks,
    profile: &ProfilePaths,
    outcome: Result<String, String>,
) -> bool {
    match outcome {
        Ok(msg) => {
            state.edition_lines = hooks.about_info_lines(profile);
            state.license_prompt = hooks.about_license_prompt(profile);
            state.show_license_import = false;
            state.license_paste_text.clear();
            state.error_message = None;
            state.status_message = Some(msg);
            true
        }
        Err(err) => {
            state.status_message = None;
            state.error_message = Some(err);
            false
        }
    }
}

pub(crate) fn apply_picked_edition_license_file(
    ws: &mut AppWorkspaceView,
    path: &Path,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let outcome = ws
        .state
        .edition_hooks
        .install_license_file(&ws.state.profile, path);
    if apply_license_install_outcome(
        &mut ws.dialog_host.about,
        ws.state.edition_hooks.as_ref(),
        &ws.state.profile,
        outcome,
    ) {
        ws.state
            .edition_hooks
            .configure_session(&mut ws.state.session);
        ws.dialog_host
            .set_input_text("about.license_paste", "", window, cx);
    }
    cx.notify();
}

pub(super) fn apply_pasted_edition_license(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let raw = ws.dialog_host.about.license_paste_text.clone();
    let outcome = ws
        .state
        .edition_hooks
        .install_license_bytes(&ws.state.profile, raw.as_bytes());
    if apply_license_install_outcome(
        &mut ws.dialog_host.about,
        ws.state.edition_hooks.as_ref(),
        &ws.state.profile,
        outcome,
    ) {
        ws.state
            .edition_hooks
            .configure_session(&mut ws.state.session);
        ws.dialog_host
            .set_input_text("about.license_paste", "", window, cx);
    }
    cx.notify();
}

pub(crate) fn parse_windows_ver_output(output: &str, arch: &str) -> String {
    for token in output.split_whitespace() {
        let trimmed = token.trim_matches(|ch: char| !ch.is_ascii_digit() && ch != '.');
        let mut parts = trimmed.split('.');
        if let (Some(maj_s), Some(min_s), Some(bld_s)) = (parts.next(), parts.next(), parts.next())
            && let (Ok(major), Ok(minor), Ok(build)) = (
                maj_s.parse::<u32>(),
                min_s.parse::<u32>(),
                bld_s.parse::<u32>(),
            )
        {
            if major == 10 && minor == 0 {
                let edition = if build >= 22_000 {
                    "Windows 11"
                } else {
                    "Windows 10"
                };
                return format!("{edition} (build {build}, {arch})");
            }
            return format!("Windows {major}.{minor} (build {build}, {arch})");
        }
    }
    format!("Windows ({arch})")
}

pub(in super::super) fn confirm_discard_step(
    view: &mut AppWorkspaceView,
    candidate: &crate::recovery_bridge::PendingRecoveryDraft,
    confirm: bool,
    cx: &mut Context<AppWorkspaceView>,
) -> bool {
    if !view
        .state
        .chrome
        .pending_recovery_drafts
        .contains(candidate)
    {
        return false;
    }
    view.dialog_host.recovery_error = None;
    if !confirm || view.dialog_host.discard_candidate.as_ref() != Some(candidate) {
        view.dialog_host.discard_candidate = Some(candidate.clone());
        return true;
    }
    view.dialog_host.discard_candidate = None;
    match crate::recovery_bridge::scan_recoverable_drafts_in_sandbox(
        &view.state.profile.recovery_dir(),
        view.state.session.sandbox(),
    ) {
        Ok(current) if current.contains(candidate) => {
            view.discard_recovery_draft(&candidate.doc_id, cx);
        }
        Ok(current) => {
            view.state.chrome.pending_recovery_drafts = current;
            cx.notify();
        }
        Err(err) => {
            view.dialog_host.recovery_error = Some(err.to_string());
            cx.notify();
        }
    }
    false
}

fn confirm_discard(
    view: &mut AppWorkspaceView,
    candidate: &crate::recovery_bridge::PendingRecoveryDraft,
    confirm: bool,
    window: &mut gpui_kit::Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    if confirm_discard_step(view, candidate, confirm, cx) {
        view.dialog_host.focus_safe_action(window, cx);
    }
}
