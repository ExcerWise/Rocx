use super::*;

pub(super) fn master_click_modifiers(ev: &gpui_kit::ClickEvent) -> (bool, bool) {
    match ev {
        gpui_kit::ClickEvent::Mouse(m) => (
            m.down.modifiers.control
                || m.down.modifiers.platform
                || m.up.modifiers.control
                || m.up.modifiers.platform,
            m.down.modifiers.shift || m.up.modifiers.shift,
        ),
        _ => (false, false),
    }
}

pub(super) fn format_master_dialog_error(locale: Locale, raw: String) -> String {
    let cat = rocx_i18n::catalog(locale);
    let lower = raw.to_ascii_lowercase();
    if lower.contains("unsaved changes") {
        return cat.translate("dialogs.masterDocument.unsavedSubdocsError");
    }
    if lower.contains("locked") || lower.contains("protected") {
        return cat.translate("dialogs.masterDocument.subdocLockedError");
    }
    raw
}

pub(super) fn run_master_dialog_action(
    view: &mut AppWorkspaceView,
    cmd: CommandRequest,
    prefer_rel_id: Option<&str>,
    status_override: Option<String>,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    match apply_dialog_commands(view, &[cmd], window, cx) {
        Ok(()) => {
            view.dialog_host
                .master_document
                .refresh_from_session(&view.state.session, prefer_rel_id);
            view.dialog_host.master_document.status_summary = status_override;
        }
        Err(err) => {
            let localized = format_master_dialog_error(view.state.session.locale(), err);
            view.dialog_host.master_document.validation_error = Some(localized);
            view.dialog_host.master_document.status_summary = None;
        }
    }
    cx.notify();
}

pub(crate) fn insert_picked_master_subdocs_batch(
    session: &mut EditorSession,
    state: &mut MasterDocumentDialogState,
    paths: &[PathBuf],
) -> usize {
    if paths.is_empty() {
        return 0;
    }
    let before: BTreeSet<String> = state.subdocs.iter().map(|e| e.rel_id.clone()).collect();
    let mut inserted = 0usize;
    let mut errors = Vec::new();
    let mut after_block_id = state.insert_after_block_id;
    for path in paths {
        if state.subdocs.len() + inserted >= rocx_store::MAX_MASTER_SUBDOCS {
            errors.push(format!(
                "master document cannot exceed {} subdocuments",
                rocx_store::MAX_MASTER_SUBDOCS
            ));
            break;
        }
        let target = MasterDocumentDialogState::format_picked_chapter_target(session, path);
        let params = match after_block_id {
            Some(id) => json!({ "targetPath": target, "insertAfterBlockId": id.0 }),
            None => json!({ "targetPath": target }),
        };
        let cmd = cmd_req("master.insertSubDocument", params);
        match session.execute_command(cmd) {
            Ok(outcome) => {
                inserted += 1;
                if let Some(subdoc_nid) = outcome.data.get("nodeId").and_then(Value::as_u64)
                    && let Some(block_id) =
                        find_direct_body_block_for_node(session.package(), NodeId(subdoc_nid))
                {
                    after_block_id = Some(block_id);
                }
            }
            Err(err) => {
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("chapter");
                errors.push(format!("{name}: {err}"));
            }
        }
    }
    state.insert_after_block_id = after_block_id;
    state.refresh_from_session(session, None);
    if let Some(created) = state
        .subdocs
        .iter()
        .find(|e| !before.contains(&e.rel_id))
        .map(|e| e.rel_id.clone())
    {
        state.select_row(&created, false, false);
    }
    state.status_summary = (inserted > 0).then(|| format!("Added {inserted} chapter(s)."));
    state.validation_error = (!errors.is_empty()).then(|| errors.join("; "));
    inserted
}

pub(crate) fn apply_picked_master_subdocs(
    view: &mut AppWorkspaceView,
    paths: &[PathBuf],
    _window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let inserted = insert_picked_master_subdocs_batch(
        &mut view.state.session,
        &mut view.dialog_host.master_document,
        paths,
    );
    if inserted > 0 {
        view.invalidate_document_caches();
        view.state.sync_chrome_from_session();
    }
    if view.dialog_host.mounted_dialog != ActiveDialog::MasterDocument {
        if let Some(err) = view.dialog_host.master_document.validation_error.clone() {
            view.state
                .chrome
                .set_status_banner(crate::state::StatusBannerKind::Error, err);
        } else if let Some(summary) = view.dialog_host.master_document.status_summary.clone() {
            view.state
                .chrome
                .set_status_banner(crate::state::StatusBannerKind::Success, summary);
        } else {
            view.state.chrome.clear_status_banner();
        }
    }
    cx.notify();
}

pub(super) fn render_master_badge(label: String, locked: bool, cx: &App) -> AnyElement {
    let bg = if locked {
        cx.theme().warning.opacity(0.18)
    } else {
        cx.theme().secondary
    };
    let fg = if locked {
        cx.theme().warning
    } else {
        cx.theme().muted_foreground
    };
    h_flex()
        .flex_row_dir(cx)
        .flex_shrink_0()
        .items_center()
        .gap_1()
        .px_1p5()
        .py_0p5()
        .rounded_sm()
        .bg(bg)
        .text_xs()
        .text_color(fg)
        .when(locked, |el| {
            el.child(lucide_15_icon(IconName::Lock).size(px(11.0)))
        })
        .child(label)
        .into_any_element()
}

pub(super) fn render_master_subdoc_list(
    st: &MasterDocumentDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut list = v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1()
        .p_2();

    if st.subdocs.is_empty() {
        list = list.child(
            div()
                .px_2()
                .py_2()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.masterDocument.empty")),
        );
    } else {
        let locked_lbl = cat.translate("dialogs.masterDocument.badgeLocked");
        let ro_lbl = cat.translate("dialogs.masterDocument.badgeReadOnly");
        let mod_lbl = cat.translate("dialogs.masterDocument.badgeModified");
        for (idx, entry) in st.subdocs.iter().enumerate() {
            let selected = st.selected_rel_ids.contains(&entry.rel_id)
                || st.selected_rel_id.as_deref() == Some(entry.rel_id.as_str());
            let meta = st.entry_meta(&entry.rel_id);
            let rid = entry.rel_id.clone();
            let w = weak.clone();
            let label = format!("{}. {} [{}]", idx + 1, entry.target_path, entry.rel_id);
            list = list.child(
                h_flex()
                    .id(("master-subdoc-row", idx))
                    .flex_row_dir(cx)
                    .w_full()
                    .min_h(px(28.0))
                    .items_center()
                    .gap_2()
                    .px_2p5()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_xs()
                    .when(selected, |el| {
                        el.bg(cx.theme().accent)
                            .text_color(cx.theme().accent_foreground)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .on_click(move |ev, _, app| {
                        let (multi, shift) = master_click_modifiers(ev);
                        let _ = w.update(app, |view, cx| {
                            view.dialog_host
                                .master_document
                                .select_row(&rid, multi, shift);
                            cx.notify();
                        });
                    })
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .when(meta.locked, |el| {
                        el.child(render_master_badge(locked_lbl.clone(), true, cx))
                    })
                    .when(meta.os_read_only, |el| {
                        el.child(render_master_badge(ro_lbl.clone(), false, cx))
                    })
                    .when(meta.dirty, |el| {
                        el.child(render_master_badge(mod_lbl.clone(), false, cx))
                    }),
            );
        }
    }
    div()
        .w_full()
        .h(px(176.0))
        .flex_shrink_0()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .overflow_hidden()
        .child(list)
        .into_any_element()
}

pub(super) fn render_master_action_bar(
    st: &MasterDocumentDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_add = weak.clone();
    let w_create = weak.clone();
    let w_up = weak.clone();
    let w_dn = weak.clone();
    let w_rm = weak.clone();
    let w_un = weak.clone();
    let w_exp = weak.clone();
    let w_lock = weak.clone();
    let w_merge = weak.clone();
    let w_split = weak.clone();
    let w_tpl = weak.clone();

    let has_collapsed_sel = !st.read_only && !st.expanded && st.selected_rel_id.is_some();
    let has_any_sel = !st.read_only && st.selected_rel_id.is_some();
    let selected_locked = st.is_selected_locked();
    let can_expand_toggle = if st.expanded {
        !st.read_only
    } else {
        !st.read_only && !st.subdocs.is_empty()
    };

    v_flex()
        .w_full()
        .gap_1p5()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_wrap()
                .gap_1p5()
                .child(
                    Button::new("master-add-btn")
                        .outline()
                        .small()
                        .disabled(st.read_only || st.expanded)
                        .icon(lucide_15_icon(IconName::FilePlus))
                        .label(cat.translate("dialogs.masterDocument.addChapter"))
                        .on_click(move |_, window, app| {
                            let _ = w_add.update(app, |view, cx| {
                                view.dialog_host
                                    .master_document
                                    .capture_insert_anchor_from_session(&view.state.session);
                                view.open_native_multi_file_dialog(
                                    FileDialogKind::MasterSubDoc,
                                    window,
                                    cx,
                                );
                            });
                        }),
                )
                .child(
                    Button::new("master-create-sel-btn")
                        .outline()
                        .small()
                        .disabled(!st.can_create_from_selection)
                        .icon(lucide_15_icon(IconName::FilePlus))
                        .label(cat.translate("dialogs.masterDocument.createFromSelection"))
                        .on_click(move |_, window, app| {
                            let _ = w_create.update(app, |view, cx| {
                                let cmd = view
                                    .dialog_host
                                    .master_document
                                    .create_from_selection_command();
                                run_master_dialog_action(view, cmd, None, None, window, cx);
                            });
                        }),
                )
                .child(
                    Button::new("master-up-btn")
                        .outline()
                        .small()
                        .disabled(!st.can_move_up())
                        .icon(lucide_15_icon(IconName::ArrowUp))
                        .label(cat.translate("dialogs.masterDocument.moveUp"))
                        .on_click(move |_, window, app| {
                            let _ = w_up.update(app, |view, cx| {
                                if let Some((cmd, rid)) =
                                    view.dialog_host.master_document.reorder_step_command(-1)
                                {
                                    run_master_dialog_action(
                                        view,
                                        cmd,
                                        Some(&rid),
                                        None,
                                        window,
                                        cx,
                                    );
                                }
                            });
                        }),
                )
                .child(
                    Button::new("master-down-btn")
                        .outline()
                        .small()
                        .disabled(!st.can_move_down())
                        .icon(lucide_15_icon(IconName::ArrowDown))
                        .label(cat.translate("dialogs.masterDocument.moveDown"))
                        .on_click(move |_, window, app| {
                            let _ = w_dn.update(app, |view, cx| {
                                if let Some((cmd, rid)) =
                                    view.dialog_host.master_document.reorder_step_command(1)
                                {
                                    run_master_dialog_action(
                                        view,
                                        cmd,
                                        Some(&rid),
                                        None,
                                        window,
                                        cx,
                                    );
                                }
                            });
                        }),
                )
                .child(
                    Button::new("master-remove-btn")
                        .outline()
                        .small()
                        .disabled(!has_collapsed_sel)
                        .icon(lucide_15_icon(IconName::Trash))
                        .label(cat.translate("dialogs.masterDocument.removeLink"))
                        .on_click(move |_, window, app| {
                            let _ = w_rm.update(app, |view, cx| {
                                if let Some(cmd) =
                                    view.dialog_host.master_document.remove_link_command()
                                {
                                    run_master_dialog_action(view, cmd, None, None, window, cx);
                                }
                            });
                        }),
                )
                .child(
                    Button::new("master-unlink-btn")
                        .outline()
                        .small()
                        .disabled(!has_collapsed_sel || selected_locked)
                        .icon(lucide_15_icon(IconName::Unlink))
                        .label(cat.translate("dialogs.masterDocument.unlinkInline"))
                        .on_click(move |_, window, app| {
                            let _ = w_un.update(app, |view, cx| {
                                if let Some(cmd) =
                                    view.dialog_host.master_document.unlink_inline_command()
                                {
                                    run_master_dialog_action(view, cmd, None, None, window, cx);
                                }
                            });
                        }),
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_wrap()
                .gap_1p5()
                .child(
                    Button::new("master-expand-collapse-btn")
                        .outline()
                        .small()
                        .disabled(!can_expand_toggle)
                        .icon(lucide_15_icon(if st.expanded {
                            IconName::FoldVertical
                        } else {
                            IconName::UnfoldVertical
                        }))
                        .label(cat.translate(if st.expanded {
                            "dialogs.masterDocument.collapseAll"
                        } else {
                            "dialogs.masterDocument.expandAll"
                        }))
                        .on_click(move |_, window, app| {
                            let _ = w_exp.update(app, |view, cx| {
                                let cmd = if view.dialog_host.master_document.expanded {
                                    view.dialog_host.master_document.collapse_all_command()
                                } else {
                                    view.dialog_host.master_document.expand_all_command()
                                };
                                run_master_dialog_action(view, cmd, None, None, window, cx);
                            });
                        }),
                )
                .child(
                    Button::new("master-lock-toggle-btn")
                        .outline()
                        .small()
                        .disabled(!has_any_sel)
                        .icon(lucide_15_icon(if selected_locked {
                            IconName::LockOpen
                        } else {
                            IconName::Lock
                        }))
                        .label(cat.translate(if selected_locked {
                            "dialogs.masterDocument.unlockToggle"
                        } else {
                            "dialogs.masterDocument.lockToggle"
                        }))
                        .on_click(move |_, window, app| {
                            let _ = w_lock.update(app, |view, cx| {
                                let prefer =
                                    view.dialog_host.master_document.selected_rel_id.clone();
                                if let Some(cmd) =
                                    view.dialog_host.master_document.toggle_lock_command()
                                {
                                    run_master_dialog_action(
                                        view,
                                        cmd,
                                        prefer.as_deref(),
                                        None,
                                        window,
                                        cx,
                                    );
                                }
                            });
                        }),
                )
                .child(
                    Button::new("master-merge-btn")
                        .outline()
                        .small()
                        .disabled(!st.can_merge())
                        .icon(lucide_15_icon(IconName::GitMerge))
                        .label(cat.translate("dialogs.masterDocument.mergeSelected"))
                        .on_click(move |_, window, app| {
                            let _ = w_merge.update(app, |view, cx| {
                                if let Some(cmd) =
                                    view.dialog_host.master_document.merge_selected_command()
                                {
                                    run_master_dialog_action(view, cmd, None, None, window, cx);
                                }
                            });
                        }),
                )
                .child(
                    Button::new("master-split-btn")
                        .outline()
                        .small()
                        .disabled(!st.can_split_at_selection)
                        .icon(lucide_15_icon(IconName::SquareSplitVertical))
                        .label(cat.translate("dialogs.masterDocument.splitSelected"))
                        .on_click(move |_, window, app| {
                            let _ = w_split.update(app, |view, cx| {
                                let cmd = view.dialog_host.master_document.split_selected_command();
                                run_master_dialog_action(view, cmd, None, None, window, cx);
                            });
                        }),
                )
                .child(
                    Button::new("master-apply-template-btn")
                        .outline()
                        .small()
                        .disabled(st.read_only || st.subdocs.is_empty())
                        .icon(lucide_15_icon(IconName::LayoutTemplate))
                        .label(cat.translate("dialogs.masterDocument.applyTemplate"))
                        .on_click(move |_, window, app| {
                            let _ = w_tpl.update(app, |view, cx| {
                                view.dialog_host.pending_return_to_master_dialog = true;
                                view.open_dialog_for_kind(
                                    ActiveDialog::MasterApplyTemplate,
                                    window,
                                    cx,
                                );
                            });
                        }),
                ),
        )
        .into_any_element()
}

pub(in super::super) fn build_master_document_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.master_document;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.extend(info_banner(st.status_summary.as_deref(), cx));
    if st.read_only {
        let note = cat.translate("dialogs.masterDocument.readOnlyNote");
        body.extend(info_banner(Some(note.as_str()), cx));
    } else if !st.has_saved_master_path {
        let hint = cat.translate("dialogs.masterDocument.saveHint");
        body.extend(info_banner(Some(hint.as_str()), cx));
    }

    let count_str = st.subdocs.len().to_string();
    let list_lbl = cat
        .format("dialogs.masterDocument.chapters", &[("count", &count_str)])
        .unwrap_or_else(|_| format!("Linked Subdocuments ({count_str})"));
    let status_pill_lbl = if st.expanded {
        cat.format(
            "dialogs.masterDocument.statusExpanded",
            &[("count", &count_str)],
        )
        .unwrap_or_else(|_| cat.translate("dialogs.masterDocument.statusExpanded"))
    } else {
        cat.translate("dialogs.masterDocument.statusCollapsed")
    };
    body.push(
        h_flex()
            .flex_row_dir(cx)
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .child(section_heading(list_lbl, cx))
            .child(
                div()
                    .flex_shrink_0()
                    .px_2()
                    .py_0p5()
                    .rounded_sm()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .bg(if st.expanded {
                        cx.theme().primary.opacity(0.15)
                    } else {
                        cx.theme().secondary
                    })
                    .text_color(if st.expanded {
                        cx.theme().primary
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(status_pill_lbl),
            )
            .into_any_element(),
    );
    body.push(render_master_subdoc_list(st, &weak, cat, cx));
    body.push(render_master_action_bar(st, &weak, cat, cx));

    let w_brk = weak.clone();
    body.push(super::super::render_checkbox_line_disabled(
        "master-section-breaks",
        cat.translate("dialogs.masterDocument.insertSectionBreaks"),
        st.insert_section_breaks,
        st.read_only,
        move |checked, _, app| {
            let _ = w_brk.update(app, |view, cx| {
                view.dialog_host.master_document.insert_section_breaks = *checked;
                cx.notify();
            });
        },
    ));

    let w_compile = weak.clone();
    let w_close = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_end()
        .gap_2()
        .w_full()
        .child(
            Button::new("master-compile-btn")
                .primary()
                .disabled(st.read_only || st.subdocs.is_empty())
                .icon(lucide_15_icon(IconName::BookOpenText))
                .label(cat.translate("dialogs.masterDocument.compileBook"))
                .on_click(move |_, window, app| {
                    let _ = w_compile.update(app, |view, cx| {
                        let chapters = view.dialog_host.master_document.subdocs.len();
                        let cmd = view.dialog_host.master_document.compile_book_command();
                        run_master_dialog_action(view, cmd, None, None, window, cx);
                        if view.dialog_host.master_document.validation_error.is_none() {
                            let pages = view
                                .state
                                .session
                                .ensure_print_layout_arc()
                                .map_or(1, |l| l.pages.len());
                            let c = rocx_i18n::catalog(view.state.session.locale());
                            let ch_s = chapters.to_string();
                            let pg_s = pages.to_string();
                            let summary = c
                                .format(
                                    "dialogs.masterDocument.compiledCount",
                                    &[("chapters", &ch_s), ("pages", &pg_s)],
                                )
                                .unwrap_or_else(|_| {
                                    format!("Compiled {ch_s} chapters across {pg_s} pages.")
                                });
                            view.dialog_host.master_document.status_summary = Some(summary);
                            cx.notify();
                        }
                    });
                }),
        )
        .child(
            Button::new("master-close-btn")
                .outline()
                .label(cat.translate("common.close"))
                .on_click(move |_, window, app| {
                    let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
                }),
        )
        .into_any_element();
    (body, footer)
}

pub(in super::super) fn build_paste_special_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.paste_special;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(section_heading(
        cat.translate("pasteSpecial.pasteOptions"),
        cx,
    ));

    let modes = [
        PasteSpecialMode::KeepSource,
        PasteSpecialMode::MergeFormatting,
        PasteSpecialMode::PlainText,
    ];
    let mut list = v_flex().w_full().gap_2();
    for mode in modes {
        let selected = st.mode == mode;
        let w_pick = weak.clone();
        let icon = Icon::default().path(crate::branding::lucide_icon_15px_path(mode.icon_name()));
        let card = div()
            .id(SharedString::from(format!(
                "paste-special-{}",
                mode.wire_str()
            )))
            .w_full()
            .p_2p5()
            .rounded_md()
            .border_1()
            .border_color(if selected {
                cx.theme().primary
            } else {
                cx.theme().border
            })
            .bg(if selected {
                cx.theme().primary.opacity(0.08)
            } else {
                cx.theme().background
            })
            .cursor_pointer()
            .on_click(move |_, _, app| {
                let _ = w_pick.update(app, |view, cx| {
                    view.dialog_host.paste_special.mode = mode;
                    view.dialog_host.paste_special.validation_error = None;
                    cx.notify();
                });
            })
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .gap_3()
                    .items_start()
                    .child(icon)
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_sm()
                                    .line_height(gpui_kit::relative(1.4))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(cat.translate(mode.label_key())),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .line_height(gpui_kit::relative(1.4))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(cat.translate(mode.desc_key())),
                            ),
                    ),
            );
        list = list.child(card);
    }
    body.push(list.into_any_element());

    let w_def = weak.clone();
    body.push(render_checkbox_line(
        "paste-special-use-default",
        cat.translate("pasteSpecial.useAsDefault"),
        st.use_as_default,
        move |checked, _, app| {
            let _ = w_def.update(app, |view, cx| {
                view.dialog_host.paste_special.use_as_default = *checked;
                cx.notify();
            });
        },
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                super::super::confirm_and_close_dialog(
                    view,
                    ActiveDialog::PasteSpecial,
                    window,
                    cx,
                );
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}
