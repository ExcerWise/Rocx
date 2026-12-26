use super::*;

pub(in super::super) fn sync_manage_sources_inputs(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let st = ws.dialog_host.manage_sources.clone();
    ws.dialog_host
        .set_input_text("bib.search", &st.search_query, window, cx);
    ws.dialog_host
        .set_input_text("bib.tag", &st.tag, window, cx);
    ws.dialog_host
        .set_input_text("bib.title", &st.title, window, cx);
    ws.dialog_host
        .set_input_text("bib.first", &st.author_first, window, cx);
    ws.dialog_host
        .set_input_text("bib.middle", &st.author_middle, window, cx);
    ws.dialog_host
        .set_input_text("bib.last", &st.author_last, window, cx);
    ws.dialog_host
        .set_input_text("bib.corporate", &st.corporate_author, window, cx);
    ws.dialog_host
        .set_input_text("bib.year", &st.year, window, cx);
    ws.dialog_host
        .set_input_text("bib.publisher", &st.publisher, window, cx);
    ws.dialog_host
        .set_input_text("bib.city", &st.city, window, cx);
    ws.dialog_host
        .set_input_text("bib.journal", &st.journal_name, window, cx);
    ws.dialog_host
        .set_input_text("bib.volume", &st.volume, window, cx);
    ws.dialog_host
        .set_input_text("bib.issue", &st.issue, window, cx);
    ws.dialog_host
        .set_input_text("bib.pages", &st.pages, window, cx);
    ws.dialog_host
        .set_input_text("bib.url", &st.url, window, cx);
    ws.dialog_host
        .set_input_text("bib.doi", &st.doi, window, cx);
    ws.dialog_host
        .set_input_text("bib.access_date", &st.access_date, window, cx);
}

pub(in super::super) fn run_manage_sources_action(
    view: &mut AppWorkspaceView,
    cmd: CommandRequest,
    prefer_tag: Option<String>,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    match apply_dialog_commands(view, &[cmd], window, cx) {
        Ok(()) => {
            view.dialog_host
                .manage_sources
                .refresh_from_session(&view.state.session, prefer_tag.as_deref());
            sync_manage_sources_inputs(view, window, cx);
        }
        Err(err) => {
            view.dialog_host.manage_sources.validation_error = Some(err);
        }
    }
    cx.notify();
}

pub(super) fn render_manage_sources_style_row(
    st: &ManageSourcesDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let options: Vec<(CitationStyle, String)> = ALL_CITATION_STYLES
        .into_iter()
        .map(|style| (style, style.display_name().to_owned()))
        .collect();
    let w = weak.clone();
    render_dropdown_selector_disabled(
        "bib-style-dd",
        &options,
        st.selected_style,
        st.read_only,
        220.0,
        move |style, window, app| {
            let _ = w.update(app, |view, cx| {
                let cmd = ManageSourcesDialogState::set_style_command(style);
                let cur = view.dialog_host.manage_sources.selected_tag.clone();
                run_manage_sources_action(view, cmd, cur, window, cx);
            });
        },
        cx,
    )
}

pub(super) fn render_manage_sources_list(
    st: &ManageSourcesDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let filtered = st.filtered_sources();
    let mut list = v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .p_1p5()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1();
    if filtered.is_empty() {
        list = list.child(
            div()
                .px_2()
                .py_1()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.manageSources.emptyList")),
        );
    } else {
        for (idx, src) in filtered.into_iter().enumerate() {
            let selected = st.selected_tag.as_deref() == Some(src.tag.as_str());
            let cloned = src.clone();
            let w = weak.clone();
            list = list.child(
                div()
                    .id(("bib-src-row", idx))
                    .w_full()
                    .px_2p5()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_xs()
                    .line_height(gpui_kit::relative(1.4))
                    .truncate()
                    .when(selected, |el| {
                        el.bg(cx.theme().accent)
                            .text_color(cx.theme().accent_foreground)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .on_click(move |_, window, app| {
                        let _ = w.update(app, |view, cx| {
                            view.dialog_host.manage_sources.load_from_source(&cloned);
                            sync_manage_sources_inputs(view, window, cx);
                            cx.notify();
                        });
                    })
                    .child(format_source_summary(src)),
            );
        }
    }
    div()
        .w_full()
        .h(px(170.0))
        .flex_shrink_0()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .overflow_hidden()
        .child(list)
        .into_any_element()
}

pub(super) fn render_manage_sources_type_row(
    st: &ManageSourcesDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let options: Vec<(BibSourceType, String)> = BibSourceType::ALL
        .into_iter()
        .map(|ty| (ty, bib_source_type_label(ty, cat)))
        .collect();
    let w = weak.clone();
    render_dropdown_selector_disabled(
        "bib-type-dd",
        &options,
        st.source_type,
        st.read_only,
        220.0,
        move |ty, _, app| {
            let _ = w.update(app, |view, cx| {
                view.dialog_host.manage_sources.source_type = ty;
                view.dialog_host.manage_sources.validation_error = None;
                cx.notify();
            });
        },
        cx,
    )
}

pub(super) fn ms_compact_row(
    label: impl Into<SharedString>,
    control: AnyElement,
    cx: &App,
) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .w_full()
        .min_w_0()
        .child(
            div()
                .w(px(110.0))
                .flex_shrink_0()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .truncate()
                .text_color(cx.theme().muted_foreground)
                .child(label.into()),
        )
        .child(div().flex_1().min_w_0().child(control))
        .into_any_element()
}

pub(super) fn render_manage_sources_form(
    host: &super::super::DialogHost,
    st: &ManageSourcesDialogState,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let ro = st.read_only;
    let field = |key: &'static str| input_control_full_width_disabled(host, key, ro);
    vec![
        form_grid_pair(
            ms_compact_row(
                cat.translate("dialogs.manageSources.tag"),
                field("bib.tag"),
                cx,
            ),
            ms_compact_row(
                cat.translate("dialogs.manageSources.year"),
                field("bib.year"),
                cx,
            ),
            cx,
        ),
        ms_compact_row(
            cat.translate("dialogs.manageSources.titleField"),
            field("bib.title"),
            cx,
        ),
        form_grid_pair(
            ms_compact_row(
                cat.translate("dialogs.manageSources.firstName"),
                field("bib.first"),
                cx,
            ),
            ms_compact_row(
                cat.translate("dialogs.manageSources.lastName"),
                field("bib.last"),
                cx,
            ),
            cx,
        ),
        form_grid_pair(
            ms_compact_row(
                cat.translate("dialogs.manageSources.middleName"),
                field("bib.middle"),
                cx,
            ),
            ms_compact_row(
                cat.translate("dialogs.manageSources.corporateAuthor"),
                field("bib.corporate"),
                cx,
            ),
            cx,
        ),
        form_grid_pair(
            ms_compact_row(
                cat.translate("dialogs.manageSources.journalName"),
                field("bib.journal"),
                cx,
            ),
            ms_compact_row(
                cat.translate("dialogs.manageSources.publisher"),
                field("bib.publisher"),
                cx,
            ),
            cx,
        ),
        form_grid_pair(
            ms_compact_row(
                cat.translate("dialogs.manageSources.city"),
                field("bib.city"),
                cx,
            ),
            ms_compact_row(
                cat.translate("dialogs.manageSources.volume"),
                field("bib.volume"),
                cx,
            ),
            cx,
        ),
        form_grid_pair(
            ms_compact_row(
                cat.translate("dialogs.manageSources.issue"),
                field("bib.issue"),
                cx,
            ),
            ms_compact_row(
                cat.translate("dialogs.manageSources.pages"),
                field("bib.pages"),
                cx,
            ),
            cx,
        ),
        form_grid_pair(
            ms_compact_row(
                cat.translate("dialogs.manageSources.url"),
                field("bib.url"),
                cx,
            ),
            ms_compact_row(
                cat.translate("dialogs.manageSources.doi"),
                field("bib.doi"),
                cx,
            ),
            cx,
        ),
        ms_compact_row(
            cat.translate("dialogs.manageSources.accessDate"),
            field("bib.access_date"),
            cx,
        ),
    ]
}

pub(super) fn render_manage_sources_preview(
    st: &ManageSourcesDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let (inline_prev, bib_prev) = st.live_previews();
    v_flex()
        .w_full()
        .gap_1()
        .p_2p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .font_weight(FontWeight::SEMIBOLD)
                .child(format!(
                    "{}: {}",
                    cat.translate("dialogs.manageSources.citationPreview"),
                    inline_prev
                )),
        )
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(format!(
                    "{}: {}",
                    cat.translate("dialogs.manageSources.bibliographyPreview"),
                    bib_prev
                )),
        )
        .into_any_element()
}

pub(super) fn build_manage_sources_footer(
    st: &ManageSourcesDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_save = weak.clone();
    let w_close = weak;
    h_flex()
        .flex_row_dir(cx)
        .justify_end()
        .gap_2()
        .w_full()
        .child(
            super::super::mnemonics::button_with_mnemonic(
                "bib-save-btn",
                Some('S'),
                &cat.translate("dialogs.manageSources.saveSource"),
                super::super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .primary()
            .icon(lucide_15_icon(IconName::Save))
            .disabled(st.read_only)
            .on_click(move |_, window, app| {
                let _ = w_save.update(app, |view, cx| {
                    let c = rocx_i18n::catalog(view.state.session.locale());
                    match view.dialog_host.manage_sources.upsert_command(c) {
                        Ok(cmd) => {
                            let next_tag = view.dialog_host.manage_sources.tag.trim().to_owned();
                            run_manage_sources_action(view, cmd, Some(next_tag), window, cx);
                        }
                        Err(err) => {
                            view.dialog_host.manage_sources.validation_error = Some(err);
                            cx.notify();
                        }
                    }
                });
            }),
        )
        .child(
            super::super::mnemonics::button_with_mnemonic(
                "bib-close-btn",
                Some('C'),
                &cat.translate("common.close"),
                super::super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .outline()
            .on_click(move |_, window, app| {
                let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
            }),
        )
        .into_any_element()
}

pub(in super::super) fn build_manage_sources_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let host = &ws.dialog_host;
    let st = &host.manage_sources;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    if st.read_only {
        let note = cat.translate("dialogs.manageSources.readOnlyNote");
        body.extend(info_banner(Some(note.as_str()), cx));
    }

    let w_new = weak.clone();
    let w_del = weak.clone();
    let w_zot = weak.clone();
    let left_col = v_flex()
        .w(px(300.0))
        .flex_shrink_0()
        .gap_2()
        .child(section_heading(
            cat.translate("dialogs.manageSources.style"),
            cx,
        ))
        .child(render_manage_sources_style_row(st, &weak, cx))
        .child(ms_compact_row(
            cat.translate("dialogs.manageSources.search"),
            input_control_full_width(host, "bib.search"),
            cx,
        ))
        .child(render_manage_sources_list(st, &weak, cat, cx))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_2()
                .child(
                    super::super::mnemonics::button_with_mnemonic(
                        "bib-new-btn",
                        Some('N'),
                        &cat.translate("dialogs.manageSources.newSource"),
                        super::super::mnemonics::current_dialog_show_mnemonics(),
                        cx,
                    )
                    .outline()
                    .disabled(st.read_only)
                    .icon(lucide_15_icon(IconName::Plus))
                    .on_click(move |_, window, app| {
                        let _ = w_new.update(app, |view, cx| {
                            view.dialog_host.manage_sources.clear_form_for_new();
                            sync_manage_sources_inputs(view, window, cx);
                            cx.notify();
                        });
                    }),
                )
                .child(
                    super::super::mnemonics::button_with_mnemonic(
                        "bib-del-btn",
                        Some('D'),
                        &cat.translate("dialogs.manageSources.delete"),
                        super::super::mnemonics::current_dialog_show_mnemonics(),
                        cx,
                    )
                    .outline()
                    .disabled(st.read_only || st.selected_tag.is_none())
                    .icon(lucide_15_icon(IconName::Trash))
                    .on_click(move |_, window, app| {
                        let _ = w_del.update(app, |view, cx| {
                            if let Some(cmd) =
                                view.dialog_host.manage_sources.delete_selected_command()
                            {
                                run_manage_sources_action(view, cmd, None, window, cx);
                            }
                        });
                    }),
                )
                .child(
                    Button::new("bib-import-zotero-btn")
                        .outline()
                        .disabled(st.read_only)
                        .icon(lucide_15_icon(IconName::BookOpen))
                        .label(cat.translate("dialogs.manageSources.importFromZotero"))
                        .on_click(move |_, window, app| {
                            let _ = w_zot.update(app, |view, cx| {
                                let cached =
                                    crate::zotero_bridge::collect_document_cached_items(view, "");
                                if cached.is_empty() {
                                    view.dialog_host.manage_sources.validation_error = Some(
                                        rocx_i18n::catalog(view.state.session.locale())
                                            .translate("dialogs.zotero.noResults"),
                                    );
                                    cx.notify();
                                    return;
                                }
                                let raw_items: Vec<serde_json::Value> =
                                    cached.into_iter().map(|i| i.csl_json).collect();
                                if let Ok(id) = rocx_contracts::CommandId::new(
                                    "zotero.importToOoxmlSources",
                                ) {
                                    let req = rocx_commands::CommandRequest::new(
                                        id,
                                        serde_json::json!({ "items": raw_items }),
                                    );
                                    run_manage_sources_action(view, req, None, window, cx);
                                }
                            });
                        }),
                ),
        )
        .child(render_manage_sources_preview(st, cat, cx));

    let right_col = v_flex()
        .flex_1()
        .min_w_0()
        .border_l_1()
        .border_color(cx.theme().border)
        .pl_4()
        .gap_1p5()
        .child(section_heading(
            cat.translate("dialogs.manageSources.sourceType"),
            cx,
        ))
        .child(render_manage_sources_type_row(st, &weak, cat, cx))
        .children(render_manage_sources_form(host, st, cat, cx));

    body.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .min_w_0()
            .gap_4()
            .items_start()
            .child(left_col)
            .child(right_col)
            .into_any_element(),
    );

    let footer = build_manage_sources_footer(st, weak, cat, cx);
    (body, footer)
}

pub(super) fn build_insert_citation_source_picker(
    st: &InsertCitationDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let filtered = st.filtered_sources();
    let mut list = v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1()
        .p_1p5();
    if filtered.is_empty() {
        list = list.child(
            div()
                .px_2()
                .py_1()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.insertCitation.emptySources")),
        );
    } else {
        for (idx, src) in filtered.into_iter().enumerate() {
            let selected = st.selected_tag.as_deref() == Some(src.tag.as_str());
            let tag = src.tag.clone();
            let w = weak.clone();
            list = list.child(
                div()
                    .id(("cite-src-row", idx))
                    .w_full()
                    .px_2p5()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .text_xs()
                    .truncate()
                    .when(selected, |el| {
                        el.bg(cx.theme().accent)
                            .text_color(cx.theme().accent_foreground)
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .on_click(move |_, _, app| {
                        let _ = w.update(app, |view, cx| {
                            view.dialog_host.insert_citation.selected_tag = Some(tag.clone());
                            view.dialog_host.insert_citation.validation_error = None;
                            cx.notify();
                        });
                    })
                    .child(format_source_summary(src)),
            );
        }
    }
    div()
        .w_full()
        .h(px(110.0))
        .flex_shrink_0()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .overflow_hidden()
        .child(list)
        .into_any_element()
}

pub(in super::super) fn build_insert_citation_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let host = &ws.dialog_host;
    let st = &host.insert_citation;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    let mut form_items: Vec<AnyElement> = Vec::new();

    form_items.push(form_row(
        cat.translate("dialogs.insertCitation.search"),
        input_control_full_width(host, "cite.search"),
        cx,
    ));
    form_items.push(form_row(
        cat.translate("dialogs.insertCitation.source"),
        build_insert_citation_source_picker(st, &weak, cat, cx),
        cx,
    ));
    form_items.push(form_row(
        cat.translate("dialogs.insertCitation.pages"),
        input_control_full_width(host, "cite.pages"),
        cx,
    ));

    let w_auth = weak.clone();
    let w_year = weak.clone();
    let w_title = weak.clone();
    form_items.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_4()
            .child(render_checkbox_line(
                "cite-suppress-author",
                cat.translate("dialogs.insertCitation.suppressAuthor"),
                st.suppress_author,
                move |checked, _, app| {
                    let next = *checked;
                    let _ = w_auth.update(app, |view, cx| {
                        view.dialog_host.insert_citation.suppress_author = next;
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "cite-suppress-year",
                cat.translate("dialogs.insertCitation.suppressYear"),
                st.suppress_year,
                move |checked, _, app| {
                    let next = *checked;
                    let _ = w_year.update(app, |view, cx| {
                        view.dialog_host.insert_citation.suppress_year = next;
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "cite-suppress-title",
                cat.translate("dialogs.insertCitation.suppressTitle"),
                st.suppress_title,
                move |checked, _, app| {
                    let next = *checked;
                    let _ = w_title.update(app, |view, cx| {
                        view.dialog_host.insert_citation.suppress_title = next;
                        cx.notify();
                    });
                },
            ))
            .into_any_element(),
    );

    let preview = st.live_preview();
    form_items.push(form_row(
        cat.translate("dialogs.insertCitation.preview"),
        div()
            .px_2p5()
            .py_1p5()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().muted)
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .child(if preview.is_empty() {
                "–".to_owned()
            } else {
                preview
            })
            .into_any_element(),
        cx,
    ));

    let w_add = weak.clone();
    form_items.push(
        h_flex()
            .child(
                Button::new("cite-add-source-btn")
                    .outline()
                    .icon(lucide_15_icon(IconName::BookOpen))
                    .label(cat.translate("dialogs.insertCitation.addNewSource"))
                    .on_click(move |_, window, app| {
                        let _ = w_add.update(app, |view, cx| {
                            view.state.chrome.active_dialog =
                                crate::state::ActiveDialog::ManageSources;
                            view.mount_active_dialog(
                                crate::state::ActiveDialog::ManageSources,
                                window,
                                cx,
                            );
                            cx.notify();
                        });
                    }),
            )
            .into_any_element(),
    );
    body.push(scrollable_dialog_body("citation-body-scroll", form_items));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.insert_citation.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.insert_citation.validation_error = Some(err);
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
