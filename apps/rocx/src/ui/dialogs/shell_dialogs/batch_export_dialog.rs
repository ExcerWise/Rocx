use super::*;

pub(super) fn render_docprops_timestamps_and_stats(
    st: &DocumentPropertiesDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let dash = "—";
    let ts_col = v_flex()
        .w(px(220.0))
        .flex_shrink_0()
        .gap_1()
        .child(section_heading(
            cat.translate("dialogs.docProps.timestampsSection"),
            cx,
        ))
        .child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap_1()
                .child(stat_row(
                    cat.translate("dialogs.docProps.created"),
                    if st.created.is_empty() {
                        dash
                    } else {
                        &st.created
                    },
                    cx,
                ))
                .child(stat_row(
                    cat.translate("dialogs.docProps.modified"),
                    if st.modified.is_empty() {
                        dash
                    } else {
                        &st.modified
                    },
                    cx,
                ))
                .child(stat_row(
                    cat.translate("dialogs.docProps.lastModifiedBy"),
                    if st.last_modified_by.is_empty() {
                        dash
                    } else {
                        &st.last_modified_by
                    },
                    cx,
                )),
        )
        .into_any_element();

    let stats_left = v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(stat_row(
            cat.translate("wordCount.pages"),
            &st.pages.to_string(),
            cx,
        ))
        .child(stat_row(
            cat.translate("wordCount.words"),
            &st.words.to_string(),
            cx,
        ))
        .child(stat_row(
            cat.translate("wordCount.charsWithSpaces"),
            &st.chars_with_spaces.to_string(),
            cx,
        ));
    let stats_right = v_flex()
        .w(px(145.0))
        .flex_shrink_0()
        .gap_1()
        .child(stat_row(
            cat.translate("wordCount.paragraphs"),
            &st.paragraphs.to_string(),
            cx,
        ))
        .child(stat_row(
            cat.translate("navigator.tables"),
            &st.tables.to_string(),
            cx,
        ))
        .child(stat_row(
            cat.translate("navigator.images"),
            &st.images.to_string(),
            cx,
        ));
    let stats_col = v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(section_heading(
            cat.translate("dialogs.docProps.statsSection"),
            cx,
        ))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .items_start()
                .gap_4()
                .child(stats_left)
                .child(stats_right),
        )
        .into_any_element();
    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_start()
        .gap_4()
        .child(ts_col)
        .child(stats_col)
        .into_any_element()
}

pub(super) fn custom_prop_type_label(cat: &Catalog, prop_type: CustomPropertyType) -> String {
    match prop_type {
        CustomPropertyType::Text => cat.translate("dialogs.docProps.customTypeText"),
        CustomPropertyType::Number => cat.translate("dialogs.docProps.customTypeNumber"),
        CustomPropertyType::Date => cat.translate("dialogs.docProps.customTypeDate"),
        CustomPropertyType::Boolean => cat.translate("dialogs.docProps.customTypeBoolean"),
    }
}

pub(super) fn build_document_properties_custom_section(
    body: &mut Vec<AnyElement>,
    st: &DocumentPropertiesDialogState,
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) {
    body.push(section_heading(
        cat.translate("dialogs.docProps.customSection"),
        cx,
    ));
    let mut rows = v_flex().w_full().min_w_0().gap_1p5();
    if st.custom_properties.is_empty() {
        rows = rows.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.docProps.customEmpty")),
        );
    } else {
        for (idx, item) in st.custom_properties.iter().enumerate() {
            let mut row = h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(150.0))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(item.name.clone()),
                )
                .child(
                    div()
                        .w(px(76.0))
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(custom_prop_type_label(cat, item.prop_type)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .truncate()
                        .child(item.value.clone()),
                );
            if !st.is_read_only {
                let w_del = weak.clone();
                row = row.child(
                    Button::new(SharedString::from(format!("docprops-custom-del-{idx}")))
                        .icon(lucide_15_icon(IconName::Trash))
                        .tooltip(cat.translate("dialogs.docProps.customRemove"))
                        .small()
                        .outline()
                        .flex_shrink_0()
                        .on_click(move |_, _, app| {
                            let _ = w_del.update(app, |view, cx| {
                                view.dialog_host
                                    .document_properties
                                    .remove_custom_property(idx);
                                cx.notify();
                            });
                        }),
                );
            }
            rows = rows.child(row);
        }
    }
    body.push(
        div()
            .w_full()
            .min_w_0()
            .h(px(96.0))
            .flex_shrink_0()
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .overflow_hidden()
            .child(
                div()
                    .id("docprops-custom-scroll")
                    .size_full()
                    .overflow_y_scrollbar()
                    .p_2()
                    .pr(px(super::super::DIALOG_SCROLLBAR_GUTTER_PX + 6.0))
                    .child(rows),
            )
            .into_any_element(),
    );

    if st.is_read_only {
        return;
    }
    let types = [
        CustomPropertyType::Text,
        CustomPropertyType::Number,
        CustomPropertyType::Date,
        CustomPropertyType::Boolean,
    ];
    let type_options: Vec<(CustomPropertyType, String)> = types
        .into_iter()
        .map(|kind| (kind, custom_prop_type_label(cat, kind)))
        .collect();
    let w_t = weak.clone();
    let type_dd = render_dropdown_selector(
        "docprops-ct-dd",
        &type_options,
        st.custom_new_type,
        160.0,
        move |kind, _, app| {
            let _ = w_t.update(app, |view, cx| {
                view.dialog_host.document_properties.custom_new_type = kind;
                view.dialog_host.document_properties.validation_error = None;
                cx.notify();
            });
        },
        cx,
    );
    let w_add = weak;
    let add_grid = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_2()
        .child(
            div()
                .w(px(160.0))
                .child(input_control_full_width(host, "docprops.custom_name")),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(input_control_full_width(host, "docprops.custom_value")),
        )
        .child(
            Button::new("docprops-custom-add")
                .icon(lucide_15_icon(IconName::Plus))
                .label(cat.translate("dialogs.docProps.customAdd"))
                .small()
                .outline()
                .on_click(move |_, window, app| {
                    let _ = w_add.update(app, |view, cx| {
                        let c = catalog(view.state.session.locale());
                        if view.dialog_host.document_properties.add_custom_property(c) {
                            view.dialog_host
                                .set_input_text("docprops.custom_name", "", window, cx);
                            view.dialog_host.set_input_text(
                                "docprops.custom_value",
                                "",
                                window,
                                cx,
                            );
                        }
                        cx.notify();
                    });
                }),
        )
        .into_any_element();
    body.push(form_row(
        cat.translate("dialogs.docProps.customType"),
        type_dd,
        cx,
    ));
    body.push(add_grid);
}

pub(super) fn stat_row(label: String, value: &str, cx: &App) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .justify_between()
        .gap_2()
        .text_xs()
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(
            div()
                .flex_shrink_0()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(value.to_owned()),
        )
        .into_any_element()
}

pub(in super::super) fn execute_batch_export_dialog(
    ws: &mut AppWorkspaceView,
    cat: &Catalog,
) -> bool {
    let (dir, formats) = match ws.dialog_host.batch_export.validate(cat) {
        Ok(pair) => pair,
        Err(err) => {
            ws.dialog_host.batch_export.validation_error = Some(err);
            return false;
        }
    };
    let targets = batch_export_targets(&ws.state, &dir, &formats);
    let files = targets
        .iter()
        .map(|(_, path)| path.clone())
        .collect::<Vec<_>>();
    let collisions = files
        .iter()
        .filter(|path| path.is_file())
        .cloned()
        .collect::<Vec<_>>();
    let revision = ws.state.session.store().revision().0;
    let st = &mut ws.dialog_host.batch_export;
    let preview = (revision, files, collisions.clone());
    if !collisions.is_empty() && st.overwrite.as_ref() != Some(&preview) {
        st.validation_error = Some(format!(
            "{}\n{}",
            cat.translate("dialogs.convertMaster.overwriteExisting"),
            collisions
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join("\n")
        ));
        st.overwrite = Some(preview);
        return false;
    }
    st.overwrite = None;
    match execute_batch_export_approved(&mut ws.state, &dir, &formats, &collisions) {
        Ok(report) => {
            st.validation_error = None;
            st.selected_formats = report.errors.iter().map(|(id, _)| id.clone()).collect();
            st.report.errors = report.errors;
            for path in report.written {
                if !st.report.written.contains(&path) {
                    st.report.written.push(path);
                }
            }
        }
        Err(err) => st.validation_error = Some(err.to_string()),
    }
    false
}

pub(in super::super) fn build_batch_export_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.batch_export;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    let retry = !st.report.errors.is_empty()
        && st.report.errors.len() == st.selected_formats.len()
        && st.report.errors.iter().all(|(id, _)| st.is_selected(id));
    if !st.report.written.is_empty() {
        body.push(
            div()
                .text_sm()
                .child(format!(
                    "✓ {} · {}",
                    st.report.written.len(),
                    st.report
                        .written
                        .iter()
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join("\n")
                ))
                .into_any_element(),
        );
        if let Some(dir) = st
            .report
            .written
            .last()
            .and_then(|path| path.parent())
            .map(std::path::Path::to_path_buf)
        {
            let w = weak.clone();
            body.push(
                Button::new("batch-open-folder")
                    .outline()
                    .label(cat.translate("dialogs.batchExport.openFolder"))
                    .on_click(move |_, _, app| {
                        if let Err(err) = crate::native_io::open_folder_in_file_manager(&dir) {
                            let _ = w.update(app, |view, cx| {
                                view.dialog_host.batch_export.validation_error =
                                    Some(err.to_string());
                                cx.notify();
                            });
                        }
                    })
                    .into_any_element(),
            );
        }
    }
    for (_, err) in &st.report.errors {
        body.extend(error_banner(Some(err), cx));
    }
    if let Ok((dir, formats)) = st.validate(cat) {
        for (_, path) in batch_export_targets(&ws.state, &dir, &formats) {
            let flag = if path.exists() { "⚠ " } else { "" };
            body.push(
                div()
                    .text_xs()
                    .child(format!("{flag}{}", path.display()))
                    .into_any_element(),
            );
        }
    }

    let w_all = weak.clone();
    let w_none = weak.clone();
    body.push(
        h_flex()
            .flex_row_dir(cx)
            .w_full()
            .justify_between()
            .items_center()
            .child(section_heading(
                cat.translate("dialogs.batchExport.formatsHeading"),
                cx,
            ))
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .gap_1p5()
                    .child(
                        Button::new("batch-export-select-all")
                            .small()
                            .outline()
                            .label(cat.translate("dialogs.batchExport.selectAll"))
                            .on_click(move |_, _, app| {
                                let _ = w_all.update(app, |view, cx| {
                                    view.dialog_host.batch_export.select_all();
                                    cx.notify();
                                });
                            }),
                    )
                    .child(
                        Button::new("batch-export-select-none")
                            .small()
                            .outline()
                            .label(cat.translate("dialogs.batchExport.selectNone"))
                            .on_click(move |_, _, app| {
                                let _ = w_none.update(app, |view, cx| {
                                    view.dialog_host.batch_export.clear_all();
                                    cx.notify();
                                });
                            }),
                    ),
            )
            .into_any_element(),
    );

    let mut fmt_box = v_flex()
        .w_full()
        .min_w_0()
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .p_2p5()
        .gap_1p5();
    for pair in BATCH_EXPORT_FORMATS.chunks(2) {
        let left_spec = pair[0];
        let w_left = weak.clone();
        let left_cb = render_checkbox_line(
            left_spec.id,
            cat.translate(left_spec.label_key),
            st.is_selected(left_spec.id),
            move |checked, _, app| {
                let _ = w_left.update(app, |view, cx| {
                    view.dialog_host
                        .batch_export
                        .toggle_format(left_spec.id, *checked);
                    cx.notify();
                });
            },
        );
        let right_cb = if let Some(right_spec) = pair.get(1) {
            let w_right = weak.clone();
            render_checkbox_line(
                right_spec.id,
                cat.translate(right_spec.label_key),
                st.is_selected(right_spec.id),
                move |checked, _, app| {
                    let _ = w_right.update(app, |view, cx| {
                        view.dialog_host
                            .batch_export
                            .toggle_format(right_spec.id, *checked);
                        cx.notify();
                    });
                },
            )
        } else {
            div().into_any_element()
        };
        fmt_box = fmt_box.child(form_grid_pair(left_cb, right_cb, cx));
    }
    body.push(fmt_box.into_any_element());

    let w_browse = weak.clone();
    body.push(form_row(
        cat.translate("dialogs.batchExport.targetFolder"),
        h_flex()
            .flex_row_dir(cx)
            .w_full()
            .min_w_0()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(input_control_full_width(host, "batch_export.dir")),
            )
            .child(
                Button::new("batch-export-browse")
                    .small()
                    .flex_shrink_0()
                    .outline()
                    .icon(lucide_15_icon(IconName::FolderOpen))
                    .label(cat.translate("dialogs.batchExport.browse"))
                    .on_click(move |_, window, app| {
                        let _ = w_browse.update(app, |view, cx| {
                            view.open_native_folder_dialog_for_batch_export(window, cx);
                        });
                    }),
            ),
        cx,
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .w_full()
        .justify_end()
        .gap_2()
        .child(
            super::super::mnemonics::button_with_mnemonic(
                "dlg-cancel",
                Some('C'),
                &cat.translate(if st.report.written.is_empty() {
                    "common.cancel"
                } else {
                    "common.close"
                }),
                super::super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .small()
            .outline()
            .on_click(move |_, window, app| {
                let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
            }),
        )
        .child(
            super::super::mnemonics::button_with_mnemonic(
                if st.overwrite.is_some() {
                    "batch-overwrite"
                } else {
                    "dlg-ok"
                },
                st.overwrite.is_none().then_some('A'),
                &cat.translate(if st.overwrite.is_some() {
                    "dialogs.convertMaster.overwriteExisting"
                } else if retry {
                    "dialogs.batchExport.retry"
                } else {
                    "dialogs.batchExport.exportButton"
                }),
                super::super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .icon(lucide_15_icon(IconName::FolderOutput))
            .small()
            .primary()
            .disabled(st.selected_formats.is_empty())
            .on_click(move |_, window, app| {
                let _ = w_ok.update(app, |view, cx| {
                    super::super::confirm_and_close_dialog(
                        view,
                        ActiveDialog::BatchExport,
                        window,
                        cx,
                    );
                });
            }),
        )
        .into_any_element();
    (
        vec![super::super::scrollable_dialog_body(
            "batch-export-list",
            body,
        )],
        footer,
    )
}
