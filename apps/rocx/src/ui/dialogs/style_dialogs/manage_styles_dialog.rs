use super::*;

pub(in super::super) fn build_new_style_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.new_style;
    if let Some(sub) = st.active_sub_editor {
        return build_active_sub_editor(ws, StyleEditorHostKind::New, sub, weak, cat, cx);
    }
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let w_parent = weak.clone();
    let parent_items: Vec<(Option<String>, String, bool)> = std::iter::once((
        None,
        cat.translate("dialogs.paragraph.specialNone"),
        st.based_on.is_none(),
    ))
    .chain(st.filtered_parents().into_iter().map(|pid| {
        (
            Some(pid.to_owned()),
            pid.to_owned(),
            st.based_on.as_deref() == Some(pid),
        )
    }))
    .collect();
    let parent_picker = build_style_search_list_picker(
        host,
        StyleListPickerSpec {
            label: cat.translate("stylesDialog.basedOn"),
            id_prefix: "ns-base",
            scroll_id: "ns-base-scroll",
            search_key: "style.new_parent_search",
            list_height_px: Some(STYLE_PICKER_LIST_HEIGHT_PX),
            items: &parent_items,
        },
        Rc::new(move |chosen, _, app| {
            let _ = w_parent.update(app, |v, cx| {
                v.dialog_host.new_style.based_on = chosen.clone();
                let styles = list_styles(v.state.session.package());
                v.dialog_host.new_style.parent_redacts =
                    effective_based_on_redact(&styles, chosen.as_deref());
                cx.notify();
            });
        }),
        cx,
    );

    let w_next = weak.clone();
    let next_items: Vec<(Option<String>, String, bool)> = std::iter::once((
        None,
        cat.translate("dialogs.paragraph.specialNone"),
        st.next_style.is_none(),
    ))
    .chain(st.filtered_next_style_candidates().into_iter().map(|pid| {
        (
            Some(pid.to_owned()),
            pid.to_owned(),
            st.next_style.as_deref() == Some(pid),
        )
    }))
    .collect();
    let next_picker = build_style_search_list_picker(
        host,
        StyleListPickerSpec {
            label: cat.translate("stylesDialog.nextStyle"),
            id_prefix: "ns-next",
            scroll_id: "ns-next-scroll",
            search_key: "style.new_next_search",
            list_height_px: Some(STYLE_PICKER_LIST_HEIGHT_PX),
            items: &next_items,
        },
        Rc::new(move |chosen, _, app| {
            let _ = w_next.update(app, |v, cx| {
                v.dialog_host.new_style.next_style = chosen;
                cx.notify();
            });
        }),
        cx,
    );

    let mut content = v_flex()
        .w_full()
        .min_w_0()
        .gap_2()
        .child(form_grid_pair(
            compact_style_row(
                cat.translate("stylesDialog.styleName"),
                input_control_full_width(host, "style.new_name"),
                cx,
            ),
            compact_style_row(
                cat.translate("stylesDialog.styleId"),
                input_control_full_width(host, "style.new_id"),
                cx,
            ),
            cx,
        ))
        .child(build_new_style_kind_row(st, weak.clone(), cat, cx))
        .child(form_grid_pair(parent_picker, next_picker, cx));
    for row in build_style_formatting_section(StyleDialogTarget::New, ws, weak.clone(), cat, cx) {
        content = content.child(row);
    }
    if st.kind == StyleKind::Paragraph {
        let w_red = weak.clone();
        let mut red_row =
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .child(render_checkbox_line(
                    "ns-redact",
                    cat.translate("stylesDialog.redactParagraphs"),
                    st.redact,
                    move |v, _, app| {
                        let _ = w_red.update(app, |view, cx| {
                            view.dialog_host.new_style.redact = *v;
                            cx.notify();
                        });
                    },
                ));
        if st.parent_redacts && st.redact {
            red_row = red_row.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("stylesDialog.redactInheritedHint")),
            );
        }
        content = content.child(red_row);
    }
    let mut summary = st.format.human_summary(
        st.kind,
        &st.font_family,
        &st.font_size_pt,
        st.bold,
        st.italic,
    );
    if st.kind == StyleKind::Paragraph && st.redact {
        summary.push_str(" · ");
        summary.push_str(&cat.translate("stylesDialog.summaryRedacted"));
    }
    let mut preview_input = StylePreviewInput::from_new_style(st);
    preview_input.summary = Some(summary.as_str());
    content = content.child(render_style_live_preview(&preview_input, cat, cx));
    body.push(content.into_any_element());

    let w_ok = weak.clone();
    let w_cancel = weak.clone();
    let footer = build_style_editor_footer_with_format(
        StyleEditorHostKind::New,
        st.kind,
        weak,
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = catalog(view.state.session.locale());
                match view.dialog_host.new_style.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.new_style.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

pub(super) fn build_modify_style_sidebar(
    st: &ModifyStyleDialogState,
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let style_items: Vec<(Option<String>, String, bool)> = st
        .filtered_styles()
        .into_iter()
        .map(|item| {
            (
                Some(item.style_id.clone()),
                item.name.clone(),
                st.style_id == item.style_id,
            )
        })
        .collect();
    let picker = build_style_search_list_picker(
        host,
        StyleListPickerSpec {
            label: cat.translate("formattingBar.groups.styles"),
            id_prefix: "ms-pick",
            scroll_id: "ms-pick-scroll",
            search_key: "style.mod_search",
            list_height_px: None,
            items: &style_items,
        },
        Rc::new(move |chosen, window, app| {
            let Some(target_id) = chosen else {
                return;
            };
            let _ = weak.update(app, |view, cx| {
                let prev_q = view.dialog_host.modify_style.style_search_query.clone();
                let mut next =
                    ModifyStyleDialogState::from_session(&view.state.session, Some(&target_id));
                next.style_search_query = prev_q;
                view.dialog_host.modify_style = next;
                view.dialog_host.sync_modify_style_inputs(window, cx);
                cx.notify();
            });
        }),
        cx,
    );
    div()
        .w(px(MODIFY_STYLE_SIDEBAR_WIDTH_PX))
        .flex_shrink_0()
        .h_full()
        .min_h(px(0.0))
        .child(picker)
        .into_any_element()
}

pub(super) fn build_modify_style_detail(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let st = &ws.dialog_host.modify_style;
    let host = &ws.dialog_host;

    let w_base = weak.clone();
    let base_items: Vec<(Option<String>, String, bool)> = std::iter::once((
        None,
        cat.translate("dialogs.paragraph.specialNone"),
        st.based_on.is_none(),
    ))
    .chain(st.filtered_based_on_candidates().into_iter().map(|cand| {
        (
            Some(cand.style_id.clone()),
            cand.name.clone(),
            st.based_on.as_deref() == Some(cand.style_id.as_str()),
        )
    }))
    .collect();
    let base_picker = build_style_search_list_picker(
        host,
        StyleListPickerSpec {
            label: cat.translate("stylesDialog.basedOn"),
            id_prefix: "ms-base",
            scroll_id: "ms-base-scroll",
            search_key: "style.mod_base_search",
            list_height_px: Some(STYLE_PICKER_LIST_HEIGHT_PX),
            items: &base_items,
        },
        Rc::new(move |chosen, _, app| {
            let _ = w_base.update(app, |view, cx| {
                view.dialog_host.modify_style.based_on = chosen.clone();
                view.dialog_host.modify_style.parent_redacts = effective_based_on_redact(
                    &view.dialog_host.modify_style.all_styles,
                    chosen.as_deref(),
                );
                let c = catalog(view.state.session.locale());
                view.dialog_host.modify_style.validation_error = view
                    .dialog_host
                    .modify_style
                    .validate_no_cycle(&view.state.session, c)
                    .err();
                cx.notify();
            });
        }),
        cx,
    );

    let w_next = weak.clone();
    let next_items: Vec<(Option<String>, String, bool)> = std::iter::once((
        None,
        cat.translate("dialogs.paragraph.specialNone"),
        st.next_style.is_none(),
    ))
    .chain(st.filtered_next_style_candidates().into_iter().map(|cand| {
        (
            Some(cand.style_id.clone()),
            cand.name.clone(),
            st.next_style.as_deref() == Some(cand.style_id.as_str()),
        )
    }))
    .collect();
    let next_picker = build_style_search_list_picker(
        host,
        StyleListPickerSpec {
            label: cat.translate("stylesDialog.nextStyle"),
            id_prefix: "ms-next",
            scroll_id: "ms-next-scroll",
            search_key: "style.mod_next_search",
            list_height_px: Some(STYLE_PICKER_LIST_HEIGHT_PX),
            items: &next_items,
        },
        Rc::new(move |chosen, _, app| {
            let _ = w_next.update(app, |view, cx| {
                view.dialog_host.modify_style.next_style = chosen;
                cx.notify();
            });
        }),
        cx,
    );

    let w_q = weak.clone();
    let mut col = v_flex()
        .flex_1()
        .min_w_0()
        .gap_2()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .items_center()
                .justify_between()
                .gap_3()
                .child(div().flex_1().min_w_0().child(compact_style_row(
                    cat.translate("stylesDialog.styleName"),
                    super::super::input_control_full_width_disabled(
                        host,
                        "style.mod_name",
                        st.is_selected_builtin(),
                    ),
                    cx,
                )))
                .child(div().flex_shrink_0().child(render_checkbox_line(
                    "ms-qfmt",
                    cat.translate("stylesDialog.quickStyle"),
                    st.quick_style,
                    move |v, _, app| {
                        let _ = w_q.update(app, |view, cx| {
                            view.dialog_host.modify_style.quick_style = *v;
                            cx.notify();
                        });
                    },
                ))),
        )
        .child(form_grid_pair(base_picker, next_picker, cx));
    for row in build_style_formatting_section(StyleDialogTarget::Modify, ws, weak.clone(), cat, cx)
    {
        col = col.child(row);
    }
    if st.kind == StyleKind::Paragraph {
        let w_red = weak;
        let mut red_row =
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .child(render_checkbox_line(
                    "ms-redact",
                    cat.translate("stylesDialog.redactParagraphs"),
                    st.redact,
                    move |v, _, app| {
                        let _ = w_red.update(app, |view, cx| {
                            view.dialog_host.modify_style.redact = *v;
                            cx.notify();
                        });
                    },
                ));
        if st.parent_redacts && st.redact {
            red_row = red_row.child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("stylesDialog.redactInheritedHint")),
            );
        }
        col = col.child(red_row);
    }
    let mut summary = st.format.human_summary(
        st.kind,
        &st.font_family,
        &st.font_size_pt,
        st.bold,
        st.italic,
    );
    if st.kind == StyleKind::Paragraph && st.redact {
        summary.push_str(" · ");
        summary.push_str(&cat.translate("stylesDialog.summaryRedacted"));
    }
    let mut preview_input = StylePreviewInput::from_modify_style(st);
    preview_input.summary = Some(summary.as_str());
    col.child(render_style_live_preview(&preview_input, cat, cx))
        .into_any_element()
}

pub(in super::super) fn build_modify_style_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.modify_style;
    if let Some(sub) = st.active_sub_editor {
        return build_active_sub_editor(ws, StyleEditorHostKind::Modify, sub, weak, cat, cx);
    }
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let split = h_flex()
        .flex_row_dir(cx)
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .min_w_0()
        .items_stretch()
        .gap_4()
        .child(build_modify_style_sidebar(st, host, weak.clone(), cat, cx))
        .child(build_modify_style_detail(ws, weak.clone(), cat, cx))
        .into_any_element();
    body.push(split);

    let w_ok = weak.clone();
    let w_cancel = weak.clone();
    let footer = build_style_editor_footer_with_format(
        StyleEditorHostKind::Modify,
        st.kind,
        weak,
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = catalog(view.state.session.locale());
                match view
                    .dialog_host
                    .modify_style
                    .to_command(&view.state.session, c)
                {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.modify_style.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

pub(in super::super) fn build_manage_styles_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.manage_styles;
    let tpl = &ws.dialog_host.templates;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(
        st.validation_error
            .as_deref()
            .or(tpl.validation_error.as_deref()),
        cx,
    ));
    body.extend(info_banner(
        st.status_message
            .as_deref()
            .or(tpl.status_message.as_deref()),
        cx,
    ));

    let mut list = v_flex().w_full().min_w_0().gap_0p5();
    for (idx, item) in st.styles.iter().enumerate() {
        let w = weak.clone();
        let sid = item.style_id.clone();
        let sname = item.name.clone();
        let selected = st.selected_style_id.as_deref() == Some(item.style_id.as_str());
        let label = format!(
            "{} ({})",
            item.name,
            localized_style_kind_label(item.kind, cat)
        );
        list = list.child(style_list_row(
            SharedString::from(format!("mng-st-{idx}")),
            label,
            selected,
            move |window, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.manage_styles.selected_style_id = Some(sid.clone());
                    view.dialog_host.manage_styles.rename_text = sname.clone();
                    view.dialog_host.manage_styles.validation_error = None;
                    view.dialog_host
                        .set_input_text("style.rename", &sname, window, cx);
                    cx.notify();
                });
            },
            cx,
        ));
    }
    let listbox = div()
        .w_full()
        .min_w_0()
        .h(px(190.0))
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .overflow_hidden()
        .child(
            v_flex()
                .size_full()
                .p_1()
                .pb_2()
                .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
                .child(list)
                .overflow_y_scrollbar()
                .id("mng-styles-scroll"),
        );
    body.push(listbox.into_any_element());

    body.push(form_row(
        cat.translate("stylesDialog.newName"),
        input_control(host, "style.rename", 220.0),
        cx,
    ));

    let w_mod = weak.clone();
    let w_ren = weak.clone();
    let w_del = weak.clone();
    let w_tbl = weak.clone();
    body.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_2()
            .child(
                option_pill_with_icon(
                    "mng-mod",
                    IconName::Pencil,
                    cat.translate("stylesDialog.modifyStyle"),
                    false,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w_mod.update(app, |view, cx| {
                        let chosen = view.dialog_host.manage_styles.selected_style_id.clone();
                        view.dialog_host.modify_style = ModifyStyleDialogState::from_session(
                            &view.state.session,
                            chosen.as_deref(),
                        );
                        view.open_dialog_for_kind(
                            crate::state::ActiveDialog::ModifyStyle,
                            window,
                            cx,
                        );
                    });
                }),
            )
            .child(
                option_pill_with_icon(
                    "mng-ren",
                    IconName::Type,
                    cat.translate("stylesDialog.renameStyle"),
                    false,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w_ren.update(app, |view, cx| {
                        let c = catalog(view.state.session.locale());
                        let cmd_res = view.dialog_host.manage_styles.rename_selected_command(c);
                        run_manage_styles_action(view, window, cx, cmd_res);
                    });
                }),
            )
            .child(
                option_pill_with_icon(
                    "mng-del",
                    IconName::Trash,
                    cat.translate("stylesDialog.deleteStyle"),
                    false,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w_del.update(app, |view, cx| {
                        let c = catalog(view.state.session.locale());
                        let cmd_res = view.dialog_host.manage_styles.delete_selected_command(c);
                        run_manage_styles_action(view, window, cx, cmd_res);
                    });
                }),
            )
            .child(
                option_pill_with_icon(
                    "mng-tbl",
                    IconName::Table2,
                    cat.translate("dialogs.tableStyle.title"),
                    false,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w_tbl.update(app, |view, cx| {
                        view.open_dialog_for_kind(
                            crate::state::ActiveDialog::TableStyle,
                            window,
                            cx,
                        );
                    });
                }),
            )
            .into_any_element(),
    );

    body.push(div().h(px(1.0)).bg(cx.theme().border).into_any_element());
    body.push(section_heading(
        cat.translate("stylesDialog.templatesHeading"),
        cx,
    ));
    body.push(
        super::super::proofing_templates::render_attached_template_section(
            ws,
            weak.clone(),
            cat,
            cx,
        ),
    );

    let footer = dialog_footer_close_only(cat, cx, move |window, app| {
        let _ = weak.update(app, |view, cx| close_active_modal(view, window, cx));
    });
    (body, footer)
}

pub(in super::super) fn run_manage_styles_action(
    view: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
    cmd_res: Result<CommandRequest, String>,
) {
    if let Ok(changed) = view
        .dialog_host
        .manage_styles
        .apply_session_mutation(&mut view.state.session, cmd_res)
    {
        let next_name = view.dialog_host.manage_styles.rename_text.clone();
        view.dialog_host
            .set_input_text("style.rename", &next_name, window, cx);
        if changed {
            view.invalidate_document_caches();
            view.canvas_view
                .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
        }
    }
    cx.notify();
}

pub(super) fn run_table_style_immediate_action(
    view: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
    cmd_res: Result<CommandRequest, String>,
    next_style_id: Option<String>,
) {
    let cmd = match cmd_res {
        Ok(c) => c,
        Err(err) => {
            view.dialog_host.table_style.validation_error = Some(err);
            cx.notify();
            return;
        }
    };
    match view.state.session.execute_command(cmd) {
        Ok(outcome) => {
            let mut next =
                TableStyleDialogState::from_session(&view.state.session, next_style_id.as_deref());
            next.new_style_name.clear();
            next.new_style_id.clear();
            view.dialog_host.table_style = next;
            view.dialog_host.sync_table_style_inputs(window, cx);
            if outcome.changed {
                view.invalidate_document_caches();
                view.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
            }
        }
        Err(err) => {
            let msg =
                crate::chrome_router::localized_command_error(view.state.session.locale(), &err);
            view.dialog_host.table_style.validation_error = Some(msg);
        }
    }
    cx.notify();
}

pub(super) fn table_style_all_regions(cat: &Catalog) -> [(Option<TableStyleRegion>, String); 14] {
    [
        (None, cat.translate("tableStyleRegion.base")),
        (
            Some(TableStyleRegion::WholeTable),
            cat.translate("tableStyleRegion.wholeTable"),
        ),
        (
            Some(TableStyleRegion::FirstRow),
            cat.translate("tableStyleRegion.firstRow"),
        ),
        (
            Some(TableStyleRegion::LastRow),
            cat.translate("tableStyleRegion.lastRow"),
        ),
        (
            Some(TableStyleRegion::FirstCol),
            cat.translate("tableStyleRegion.firstCol"),
        ),
        (
            Some(TableStyleRegion::LastCol),
            cat.translate("tableStyleRegion.lastCol"),
        ),
        (
            Some(TableStyleRegion::Band1Horz),
            cat.translate("tableStyleRegion.band1Horz"),
        ),
        (
            Some(TableStyleRegion::Band2Horz),
            cat.translate("tableStyleRegion.band2Horz"),
        ),
        (
            Some(TableStyleRegion::Band1Vert),
            cat.translate("tableStyleRegion.band1Vert"),
        ),
        (
            Some(TableStyleRegion::Band2Vert),
            cat.translate("tableStyleRegion.band2Vert"),
        ),
        (
            Some(TableStyleRegion::NwCell),
            cat.translate("tableStyleRegion.nwCell"),
        ),
        (
            Some(TableStyleRegion::NeCell),
            cat.translate("tableStyleRegion.neCell"),
        ),
        (
            Some(TableStyleRegion::SwCell),
            cat.translate("tableStyleRegion.swCell"),
        ),
        (
            Some(TableStyleRegion::SeCell),
            cat.translate("tableStyleRegion.seCell"),
        ),
    ]
}
