use super::*;

pub(super) fn format_catalog_size(cat: &Catalog, approx_size_kb: u32) -> String {
    if approx_size_kb >= 1024 {
        let mb = (f64::from(approx_size_kb) / 1024.0 * 10.0).round() / 10.0;
        let size_str = format!("{mb:.1}");
        fmt_key(
            cat,
            "dialogs.settings.proofingCatalogSizeMb",
            &[("size", &size_str)],
        )
    } else {
        let size_str = approx_size_kb.to_string();
        fmt_key(
            cat,
            "dialogs.settings.proofingCatalogSizeKb",
            &[("size", &size_str)],
        )
    }
}

pub(super) fn build_extended_pack_catalog_panel(
    items: &mut Vec<AnyElement>,
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) {
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .justify_between()
            .items_center()
            .flex_wrap()
            .gap_1p5()
            .pt_1()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("dialogs.settings.proofingCatalogHeading")),
            )
            .child(render_catalog_filter_bar(
                st.pack_catalog_filter,
                weak,
                cat,
                cx,
            ))
            .into_any_element(),
    );

    if let Some(status) = &st.pack_download_status {
        let (msg, is_err) = match status {
            Ok(ok) => (ok.as_str(), false),
            Err(err) => (err.as_str(), true),
        };
        items.push(
            div()
                .text_xs()
                .px_2p5()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(if is_err {
                    cx.theme().danger
                } else {
                    cx.theme().primary
                })
                .text_color(cx.theme().foreground)
                .child(msg.to_owned())
                .into_any_element(),
        );
    }

    let packs = st.filtered_catalog_packs();
    let total = packs.len();
    let mut list = v_flex()
        .w_full()
        .min_w_0()
        .max_h(px(180.0))
        .overflow_y_scrollbar()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX));
    for (idx, spec) in packs.into_iter().enumerate() {
        list = list.child(render_catalog_pack_row(idx, total, spec, st, weak, cat, cx));
    }
    items.push(
        div()
            .w_full()
            .min_w_0()
            .max_h(px(180.0))
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .overflow_hidden()
            .child(list)
            .into_any_element(),
    );

    if let Some(expanded_id) = &st.expanded_bundle_id
        && let Some(bundle_spec) = st
            .filtered_catalog_packs()
            .into_iter()
            .find(|s| s.id == expanded_id && s.kind == PackKind::DictionaryBundle)
    {
        items.push(render_bundle_member_picker_panel(
            bundle_spec,
            st,
            weak,
            cat,
            cx,
        ));
    }
}

pub(super) fn default_bundle_selection(
    st: &SettingsDialogState,
    spec: &DownloadablePackSpec,
) -> BTreeSet<String> {
    let uninstalled: BTreeSet<String> = spec
        .members
        .iter()
        .filter(|m| !st.is_user_dictionary_installed(m.language))
        .map(|m| m.language.to_owned())
        .collect();
    if uninstalled.is_empty() {
        spec.members.iter().map(|m| m.language.to_owned()).collect()
    } else {
        uninstalled
    }
}

pub(super) fn render_catalog_filter_bar(
    active: PackCatalogFilter,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let filters = [
        (
            "settings-catalog-filter-all",
            PackCatalogFilter::All,
            cat.translate("dialogs.settings.proofingCatalogAll"),
        ),
        (
            "settings-catalog-filter-dicts",
            PackCatalogFilter::Dictionaries,
            cat.translate("dialogs.settings.proofingCatalogDictionaries"),
        ),
        (
            "settings-catalog-filter-thes",
            PackCatalogFilter::Thesauri,
            cat.translate("dialogs.settings.proofingCatalogThesauri"),
        ),
    ];
    let mut bar = h_flex().flex_row_dir(cx).items_center().gap_1();
    for (id, filter, label) in filters {
        let is_active = active == filter;
        let w = weak.clone();
        bar = bar.child(
            Button::new(id)
                .xsmall()
                .when(is_active, |b| b.primary())
                .when(!is_active, |b| b.outline())
                .label(label)
                .on_click(move |_, _, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.settings.pack_catalog_filter = filter;
                        cx.notify();
                    });
                }),
        );
    }
    bar.into_any_element()
}

pub(super) fn render_catalog_pack_row(
    idx: usize,
    total: usize,
    spec: &'static DownloadablePackSpec,
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let kind_label = match spec.kind {
        PackKind::Dictionary => cat.translate("dialogs.settings.proofingCatalogDictionaries"),
        PackKind::DictionaryBundle => cat.translate("dialogs.settings.proofingCatalogBundleTag"),
        PackKind::Thesaurus => cat.translate("dialogs.settings.proofingThesaurusTag"),
    };
    let size_label = format_catalog_size(cat, spec.approx_size_kb);

    let meta = h_flex()
        .flex_row_dir(cx)
        .flex_1()
        .min_w_0()
        .items_center()
        .gap_1p5()
        .child(
            div()
                .w(px(54.0))
                .flex_shrink_0()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .whitespace_nowrap()
                .truncate()
                .child(spec.language),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().foreground)
                .truncate()
                .child(spec.display_name),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w(px(96.0))
                .flex_shrink_0()
                .items_center()
                .child(render_compact_tag(kind_label, false, cx)),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w(px(110.0))
                .flex_shrink_0()
                .items_center()
                .child(render_compact_tag(spec.license.to_owned(), false, cx)),
        )
        .child(
            div()
                .w(px(74.0))
                .flex_shrink_0()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .whitespace_nowrap()
                .text_right()
                .child(size_label),
        );

    let actions = if spec.kind == PackKind::DictionaryBundle {
        render_bundle_pack_actions(idx, spec, st, weak, cat, cx)
    } else {
        render_single_pack_actions(idx, spec, st, weak, cat, cx)
    };

    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .justify_between()
        .items_center()
        .gap_2()
        .px_2p5()
        .py_1p5()
        .when(idx + 1 < total, |r| {
            r.border_b_1().border_color(cx.theme().border.opacity(0.5))
        })
        .child(meta)
        .child(actions)
        .into_any_element()
}

pub(super) fn render_single_pack_actions(
    idx: usize,
    spec: &'static DownloadablePackSpec,
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let is_installed = st.is_catalog_pack_installed(spec);
    let is_downloading = st.downloading_pack_id.as_deref() == Some(spec.id);
    let any_downloading = st.downloading_pack_id.is_some();
    let mut actions = h_flex()
        .flex_row_dir(cx)
        .flex_shrink_0()
        .items_center()
        .gap_1();
    if is_downloading {
        actions = actions.child(render_downloading_button(idx, cat));
    } else if is_installed {
        actions = actions
            .child(render_compact_tag(
                cat.translate("dialogs.settings.proofingCatalogInstalled"),
                true,
                cx,
            ))
            .child(render_remove_pack_button(
                idx,
                spec,
                any_downloading,
                weak,
                cat,
            ));
    } else {
        let w_dl = weak.clone();
        actions = actions.child(
            Button::new(SharedString::from(format!("settings-dl-pack-{idx}")))
                .xsmall()
                .outline()
                .disabled(any_downloading)
                .icon(lucide_15_icon(IconName::Download))
                .label(cat.translate("dialogs.settings.proofingCatalogDownload"))
                .on_click(move |_, _, app| {
                    let _ = w_dl.update(app, |view, cx| {
                        start_extended_pack_download(view, spec, cx);
                    });
                }),
        );
    }
    actions.into_any_element()
}

pub(super) fn render_bundle_pack_actions(
    idx: usize,
    spec: &'static DownloadablePackSpec,
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let installed_count = st.installed_bundle_member_count(spec);
    let total_count = spec.members.len();
    let is_downloading = st.downloading_pack_id.as_deref() == Some(spec.id);
    let any_downloading = st.downloading_pack_id.is_some();
    let is_expanded = st.expanded_bundle_id.as_deref() == Some(spec.id);

    let mut actions = h_flex()
        .flex_row_dir(cx)
        .flex_shrink_0()
        .items_center()
        .gap_1();
    if is_downloading {
        return actions
            .child(render_downloading_button(idx, cat))
            .into_any_element();
    }
    if installed_count == total_count && total_count > 0 {
        actions = actions.child(render_compact_tag(
            cat.translate("dialogs.settings.proofingCatalogInstalled"),
            true,
            cx,
        ));
    } else if installed_count > 0 {
        let installed_str = installed_count.to_string();
        let total_str = total_count.to_string();
        let partial_label = fmt_key(
            cat,
            "dialogs.settings.proofingCatalogPartialInstalled",
            &[("installed", &installed_str), ("total", &total_str)],
        );
        actions = actions.child(render_compact_tag(partial_label, true, cx));
    }

    let w_pick = weak.clone();
    actions = actions.child(
        Button::new(SharedString::from(format!("settings-pick-bundle-{idx}")))
            .xsmall()
            .when(is_expanded, |b| b.primary())
            .when(!is_expanded, |b| b.outline())
            .disabled(any_downloading)
            .label(cat.translate("dialogs.settings.proofingCatalogSelectLanguages"))
            .on_click(move |_, _, app| {
                let _ = w_pick.update(app, |view, cx| {
                    view.dialog_host.settings.toggle_bundle_picker(spec);
                    cx.notify();
                });
            }),
    );

    if installed_count > 0 {
        actions = actions.child(render_remove_pack_button(
            idx,
            spec,
            any_downloading,
            weak,
            cat,
        ));
    }
    actions.into_any_element()
}

pub(super) fn render_downloading_button(idx: usize, cat: &Catalog) -> Button {
    Button::new(SharedString::from(format!("settings-dl-pack-{idx}")))
        .xsmall()
        .outline()
        .disabled(true)
        .label(cat.translate("dialogs.settings.proofingCatalogDownloading"))
}

pub(super) fn render_remove_pack_button(
    idx: usize,
    spec: &'static DownloadablePackSpec,
    disabled: bool,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
) -> Button {
    let w_rm = weak.clone();
    Button::new(SharedString::from(format!("settings-rm-ext-{idx}")))
        .xsmall()
        .ghost()
        .disabled(disabled)
        .icon(lucide_15_icon(IconName::Trash))
        .label(cat.translate("dialogs.settings.proofingRemoveDict"))
        .on_click(move |_, _, app| {
            let _ = w_rm.update(app, |view, cx| {
                let profile = view.state.profile.clone();
                let c = catalog(view.state.session.locale());
                match view.dialog_host.settings.remove_extended_pack(
                    &profile,
                    spec,
                    &mut view.state.session,
                    c,
                ) {
                    Ok(_) => view.invalidate_document_caches(),
                    Err(err) => {
                        view.dialog_host.settings.pack_download_status = Some(Err(err));
                    }
                }
                cx.notify();
            });
        })
}

pub(super) fn render_bundle_member_picker_panel(
    spec: &'static DownloadablePackSpec,
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let selected = st.selected_bundle_languages(spec);
    let any_downloading = st.downloading_pack_id.is_some();
    let count_str = selected.len().to_string();
    let install_label = fmt_key(
        cat,
        "dialogs.settings.proofingCatalogInstallSelected",
        &[("count", &count_str)],
    );

    let w_all = weak.clone();
    let w_clr = weak.clone();
    let w_inst = weak.clone();
    let selected_for_install = selected.clone();

    let header = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .justify_between()
        .items_center()
        .flex_wrap()
        .gap_1()
        .px_2p5()
        .py_1p5()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .text_xs()
                .py_0p5()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(spec.display_name),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .child(
                    Button::new("settings-bundle-select-all")
                        .xsmall()
                        .outline()
                        .disabled(any_downloading)
                        .label(cat.translate("dialogs.settings.proofingCatalogSelectAll"))
                        .on_click(move |_, _, app| {
                            let _ = w_all.update(app, |view, cx| {
                                view.dialog_host.settings.select_all_bundle_languages(spec);
                                cx.notify();
                            });
                        }),
                )
                .child(
                    Button::new("settings-bundle-clear")
                        .xsmall()
                        .outline()
                        .disabled(any_downloading)
                        .label(cat.translate("dialogs.settings.proofingCatalogClearSelection"))
                        .on_click(move |_, _, app| {
                            let _ = w_clr.update(app, |view, cx| {
                                view.dialog_host.settings.clear_bundle_languages(spec.id);
                                cx.notify();
                            });
                        }),
                )
                .child(
                    Button::new("settings-bundle-install-selected")
                        .xsmall()
                        .primary()
                        .disabled(any_downloading || selected.is_empty())
                        .icon(lucide_15_icon(IconName::Download))
                        .label(install_label)
                        .on_click(move |_, _, app| {
                            let sel = selected_for_install.clone();
                            let _ = w_inst.update(app, |view, cx| {
                                start_extended_pack_download_filtered(view, spec, Some(sel), cx);
                            });
                        }),
                ),
        );

    let mut list = v_flex()
        .w_full()
        .max_h(px(160.0))
        .overflow_y_scrollbar()
        .p_2()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1();
    for (idx, member) in spec.members.iter().enumerate() {
        list = list.child(render_bundle_member_row(
            idx, spec, member, st, weak, cat, cx,
        ));
    }

    v_flex()
        .w_full()
        .min_w_0()
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .overflow_hidden()
        .child(header)
        .child(list)
        .into_any_element()
}

pub(super) fn render_bundle_member_row(
    idx: usize,
    spec: &'static DownloadablePackSpec,
    member: &'static rocx_proof::BundleMemberSpec,
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let checked = st.selected_bundle_languages(spec).contains(member.language);
    let installed = st.is_user_dictionary_installed(member.language);
    let w_cb = weak.clone();
    let lang = member.language;
    let mut row = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_2()
        .child(
            Checkbox::new(("settings-bundle-member-cb", idx))
                .checked(checked)
                .accessibility_label(member.display_name)
                .on_click(move |_, _, app| {
                    let _ = w_cb.update(app, |view, cx| {
                        view.dialog_host.settings.toggle_bundle_language(spec, lang);
                        cx.notify();
                    });
                }),
        )
        .child(
            div()
                .text_xs()
                .py_0p5()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(member.language),
        )
        .child(
            div()
                .text_xs()
                .py_0p5()
                .flex_1()
                .min_w_0()
                .text_color(cx.theme().foreground)
                .child(member.display_name),
        );
    if installed {
        row = row.child(render_compact_tag(
            cat.translate("dialogs.settings.proofingCatalogInstalled"),
            true,
            cx,
        ));
    }
    row.into_any_element()
}

pub(super) fn start_extended_pack_download(
    ws: &mut AppWorkspaceView,
    spec: &'static DownloadablePackSpec,
    cx: &mut Context<AppWorkspaceView>,
) {
    start_extended_pack_download_filtered(ws, spec, None, cx);
}

pub(super) fn start_extended_pack_download_filtered(
    ws: &mut AppWorkspaceView,
    spec: &'static DownloadablePackSpec,
    selected_languages: Option<BTreeSet<String>>,
    cx: &mut Context<AppWorkspaceView>,
) {
    if ws.dialog_host.settings.downloading_pack_id.is_some() {
        return;
    }
    let locale = ws.state.session.locale();
    ws.dialog_host.settings.downloading_pack_id = Some(spec.id.to_owned());
    ws.dialog_host.settings.pack_download_status = None;
    cx.notify();

    cx.spawn(async move |weak, cx| {
        let res = cx
            .background_executor()
            .spawn(async move {
                let fetcher = UreqPackFetcher::new();
                download_and_prepare_pack_filtered(&fetcher, spec, selected_languages.as_ref())
            })
            .await;
        let _ = weak.update(cx, |view, cx| {
            view.dialog_host.settings.downloading_pack_id = None;
            let cat = catalog(locale);
            match res {
                Ok(payload) => {
                    let profile = view.state.profile.clone();
                    match view.dialog_host.settings.apply_downloaded_pack(
                        &profile,
                        spec,
                        payload,
                        &mut view.state.session,
                        cat,
                    ) {
                        Ok(_) => view.invalidate_document_caches(),
                        Err(err) => {
                            let msg = fmt_key(
                                cat,
                                "dialogs.settings.proofingCatalogError",
                                &[("reason", &err)],
                            );
                            view.dialog_host.settings.pack_download_status = Some(Err(msg));
                        }
                    }
                }
                Err(err) => {
                    let msg = fmt_key(
                        cat,
                        "dialogs.settings.proofingCatalogError",
                        &[("reason", &err.to_string())],
                    );
                    view.dialog_host.settings.pack_download_status = Some(Err(msg));
                }
            }
            cx.notify();
        });
    })
    .detach();
}

pub(super) fn render_dictionary_pack_row(
    idx: usize,
    total: usize,
    has_user_packs: bool,
    pack: &DictionaryPackInfo,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let is_user = pack.source == DictionaryPackSource::User;
    let source_lbl = if is_user {
        cat.translate("dialogs.settings.proofingUser")
    } else {
        cat.translate("dialogs.settings.proofingBundled")
    };
    let count_str = pack.word_count.to_string();
    let word_lbl = fmt_key(
        cat,
        "dialogs.settings.proofingWordCount",
        &[("count", &count_str)],
    );
    let display_name = catalog_language_display_name(&pack.language).unwrap_or_default();

    let mut caps = h_flex()
        .flex_row_dir(cx)
        .flex_1()
        .min_w_0()
        .items_center()
        .gap_1();
    if pack.has_hyphenation {
        caps = caps.child(render_compact_tag(
            cat.translate("dialogs.settings.proofingHyphenationTag"),
            false,
            cx,
        ));
    }
    if pack.has_thesaurus {
        caps = caps.child(render_compact_tag(
            cat.translate("dialogs.settings.proofingThesaurusTag"),
            false,
            cx,
        ));
    }

    let mut row = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_1p5()
        .px_2p5()
        .py_1p5()
        .when(idx + 1 < total, |r| {
            r.border_b_1().border_color(cx.theme().border.opacity(0.5))
        })
        .child(
            div()
                .w(px(52.0))
                .flex_shrink_0()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .whitespace_nowrap()
                .truncate()
                .child(pack.language.clone()),
        )
        .child(
            div()
                .w(px(132.0))
                .flex_shrink_0()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().foreground)
                .truncate()
                .child(display_name),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w(px(76.0))
                .flex_shrink_0()
                .items_center()
                .child(render_compact_tag(source_lbl, is_user, cx)),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w(px(90.0))
                .flex_shrink_0()
                .items_center()
                .justify_end()
                .child(
                    div()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.4))
                        .text_color(cx.theme().muted_foreground)
                        .whitespace_nowrap()
                        .child(word_lbl),
                ),
        )
        .child(caps);

    if has_user_packs {
        let mut action_col = h_flex()
            .flex_row_dir(cx)
            .w(px(76.0))
            .flex_shrink_0()
            .items_center()
            .justify_end();
        if is_user {
            let lang_owned = pack.language.clone();
            let w_rm = weak.clone();
            action_col = action_col.child(
                Button::new(SharedString::from(format!("settings-rm-pack-{idx}")))
                    .xsmall()
                    .ghost()
                    .icon(lucide_15_icon(IconName::Trash))
                    .label(cat.translate("dialogs.settings.proofingRemoveDict"))
                    .on_click(move |_, _, app| {
                        let _ = w_rm.update(app, |view, cx| {
                            let profile = view.state.profile.clone();
                            match view.dialog_host.settings.remove_dictionary_pack(
                                &profile,
                                &lang_owned,
                                &mut view.state.session,
                            ) {
                                Ok(_) => view.invalidate_document_caches(),
                                Err(err) => {
                                    view.dialog_host.settings.validation_error = Some(err);
                                }
                            }
                            cx.notify();
                        });
                    }),
            );
        }
        row = row.child(action_col);
    }
    row.into_any_element()
}

pub(super) fn render_compact_tag(label: String, accent: bool, cx: &App) -> AnyElement {
    div()
        .flex_shrink_0()
        .px_1p5()
        .py_0p5()
        .rounded(px(4.0))
        .border_1()
        .border_color(if accent {
            cx.theme().primary
        } else {
            cx.theme().border
        })
        .when(accent, |d| d.bg(cx.theme().primary.opacity(0.12)))
        .text_xs()
        .line_height(gpui_kit::relative(1.25))
        .whitespace_nowrap()
        .text_color(if accent {
            cx.theme().primary
        } else {
            cx.theme().muted_foreground
        })
        .child(label)
        .into_any_element()
}
