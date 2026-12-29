use super::*;

pub(super) fn format_redaction_mark_label(mark: &RedactionMark, cat: &Catalog) -> String {
    let target_desc = match &mark.target {
        RedactionTarget::ParagraphRange {
            paragraph_id,
            utf16_start,
            utf16_end,
            ..
        } => {
            let start_str = utf16_start.to_string();
            let end_str = utf16_end.to_string();
            let span = fmt_key(
                cat,
                "dialogs.redaction.markTextSpan",
                &[("start", &start_str), ("end", &end_str)],
            );
            format!("¶{} · {span}", paragraph_id.0)
        }
        RedactionTarget::BlockNode { node_id, .. } => {
            let id_str = node_id.0.to_string();
            fmt_key(cat, "dialogs.redaction.markBlock", &[("id", &id_str)])
        }
        RedactionTarget::PageRect {
            page_index,
            x_pt,
            y_pt,
            width_pt,
            height_pt,
            ..
        } => format!(
            "{} {} ({x_pt:.0}, {y_pt:.0} · {width_pt:.0}×{height_pt:.0} pt)",
            cat.translate("dialogs.redaction.areaPage"),
            page_index + 1
        ),
    };
    match mark.label.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(tag) => format!("#{}: {tag} — {target_desc}", mark.id),
        None => format!("#{}: {target_desc}", mark.id),
    }
}

pub(super) fn build_redaction_search_section(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let st = &ws.dialog_host.redaction;
    let w_find = weak.clone();
    let w_sel = weak.clone();
    let w_case = weak.clone();
    let w_word = weak.clone();
    let w_preview = weak;

    v_flex()
        .gap_2()
        .child(form_row(
            cat.translate("findReplace.findWhat"),
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .child(input_control(&ws.dialog_host, "redact.search", 230.0))
                .child(
                    super::super::mnemonics::button_with_mnemonic(
                        "dlg-redact-find-mark",
                        Some('F'),
                        &cat.translate("findReplace.findTab"),
                        super::super::mnemonics::current_dialog_show_mnemonics(),
                        cx,
                    )
                    .outline()
                    .icon(lucide_15_icon(IconName::Search))
                    .on_click(move |_, _, app| {
                        let _ = w_find.update(app, |view, cx| {
                            let cat = rocx_i18n::catalog(view.state.session.locale());
                            let cmd = view.dialog_host.redaction.build_find_and_mark_command(cat);
                            execute_redact_command(view, cmd, None, cx);
                        });
                    }),
                )
                .into_any_element(),
            cx,
        ))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .flex_wrap()
                .gap_3()
                .child(render_checkbox_line(
                    "dlg-redact-case",
                    cat.translate("navigation.find.matchCase"),
                    st.match_case,
                    move |next, _, app| {
                        let _ = w_case.update(app, |view, cx| {
                            view.dialog_host.redaction.match_case = *next;
                            cx.notify();
                        });
                    },
                ))
                .child(render_checkbox_line(
                    "dlg-redact-word",
                    cat.translate("navigation.find.wholeWord"),
                    st.whole_word,
                    move |next, _, app| {
                        let _ = w_word.update(app, |view, cx| {
                            view.dialog_host.redaction.whole_word = *next;
                            cx.notify();
                        });
                    },
                ))
                .child(render_checkbox_line(
                    "dlg-redact-preview",
                    cat.translate("dialogs.preview"),
                    st.show_preview,
                    move |next, _, app| {
                        let _ = w_preview.update(app, |view, cx| {
                            view.dialog_host.redaction.show_preview = *next;
                            view.state.chrome.show_redaction_preview = *next;
                            cx.notify();
                        });
                    },
                ))
                .child(
                    super::super::mnemonics::button_with_mnemonic(
                        "dlg-redact-mark-sel",
                        Some('M'),
                        &cat.translate("dialogs.redaction.markSelection"),
                        super::super::mnemonics::current_dialog_show_mnemonics(),
                        cx,
                    )
                    .outline()
                    .icon(lucide_15_icon(IconName::EyeOff))
                    .on_click(move |_, _, app| {
                        let _ = w_sel.update(app, |view, cx| {
                            let cmd = view.dialog_host.redaction.build_mark_selection_command();
                            execute_redact_command(view, cmd, None, cx);
                        });
                    }),
                ),
        )
        .into_any_element()
}

pub(super) fn build_redaction_options_section(
    st: &RedactionDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_style = weak.clone();
    let w_dpi = weak.clone();
    let w_strip = weak;

    let style_options = [
        (
            RedactionStyle::Black,
            cat.translate("dialogs.redaction.styleBlack"),
        ),
        (
            RedactionStyle::White,
            cat.translate("dialogs.redaction.styleWhite"),
        ),
    ];
    let dpi_options = [
        (72u16, "72 DPI".to_owned()),
        (150u16, "150 DPI".to_owned()),
        (300u16, "300 DPI".to_owned()),
    ];

    v_flex()
        .gap_2()
        .child(form_row(
            cat.translate("dialogs.redaction.style"),
            render_radio_selector(
                "dlg-redact-style-radio",
                &style_options,
                st.style,
                true,
                move |style, _, app| {
                    let _ = w_style.update(app, |view, cx| {
                        view.dialog_host.redaction.style = style;
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ))
        .child(form_row(
            cat.translate("dialogs.redaction.dpi"),
            render_radio_selector(
                "dlg-redact-dpi-radio",
                &dpi_options,
                st.dpi,
                true,
                move |dpi_val, _, app| {
                    let _ = w_dpi.update(app, |view, cx| {
                        view.dialog_host.redaction.dpi = dpi_val;
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ))
        .child(render_checkbox_line(
            "dlg-redact-strip-meta",
            cat.translate("dialogs.redaction.stripMetadata"),
            st.strip_all_metadata,
            move |next, _, app| {
                let _ = w_strip.update(app, |view, cx| {
                    view.dialog_host.redaction.strip_all_metadata = *next;
                    cx.notify();
                });
            },
        ))
        .into_any_element()
}

pub(super) fn build_redaction_marks_list(
    st: &RedactionDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let count_str = st.marks.len().to_string();
    let heading = fmt_key(
        cat,
        "dialogs.redaction.marksCount",
        &[("count", &count_str)],
    );
    let mut col = v_flex().gap_1p5();
    let w_clear = weak.clone();
    col = col.child(
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .justify_between()
            .child(section_heading(heading, cx))
            .child(
                Button::new("dlg-redact-clear")
                    .outline()
                    .small()
                    .disabled(st.marks.is_empty())
                    .label(cat.translate("dialogs.redaction.clearAll"))
                    .on_click(move |_, _, app| {
                        let _ = w_clear.update(app, |view, cx| {
                            let cmd = view.dialog_host.redaction.build_clear_marks_command();
                            execute_redact_command(view, cmd, None, cx);
                        });
                    }),
            ),
    );

    if st.marks.is_empty() {
        return col
            .child(
                gpui_kit::div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("dialogs.redaction.empty")),
            )
            .into_any_element();
    }

    for mark in &st.marks {
        let mark_id = mark.id;
        let w_rm = weak.clone();
        let rm_btn_id: SharedString = format!("dlg-redact-rm-{mark_id}").into();
        col = col.child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .gap_2()
                .px_2p5()
                .py_1()
                .rounded_sm()
                .bg(cx.theme().secondary.opacity(0.35))
                .child(
                    gpui_kit::div()
                        .text_xs()
                        .text_color(cx.theme().foreground)
                        .child(format_redaction_mark_label(mark, cat)),
                )
                .child(
                    Button::new(rm_btn_id)
                        .ghost()
                        .xsmall()
                        .icon(lucide_15_icon(IconName::Trash))
                        .accessibility_label(format!(
                            "{} #{}",
                            cat.translate("dialogs.redaction.removeMark"),
                            mark_id
                        ))
                        .tooltip(cat.translate("dialogs.redaction.removeMark"))
                        .on_click(move |_, _, app| {
                            let _ = w_rm.update(app, |view, cx| {
                                let cmd = view
                                    .dialog_host
                                    .redaction
                                    .build_remove_mark_command(mark_id);
                                execute_redact_command(view, cmd, None, cx);
                            });
                        }),
                ),
        );
    }
    col.into_any_element()
}

pub(super) fn redaction_compact_field(
    weak: WeakEntity<AppWorkspaceView>,
    label: String,
    host: &super::super::DialogHost,
    key: &'static str,
    width_px: f32,
    kind: super::super::steppers_previews::StepperValueKind,
    cx: &App,
) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_1()
        .child(
            gpui_kit::div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(
            super::super::steppers_previews::wrap_numeric_input_with_scroll(
                weak,
                host,
                key,
                Some(width_px),
                kind,
                crate::measurement::MeasurementSystem::Metric,
            ),
        )
        .into_any_element()
}

pub(super) fn build_redaction_area_section(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_rect = weak.clone();
    let page_kind = super::super::steppers_previews::StepperValueKind::Integer {
        step: 1,
        min: 1,
        max: 100_000,
    };
    let pos_kind = super::super::steppers_previews::StepperValueKind::Scalar {
        step: 1.0,
        min: 0.0,
        max: 5000.0,
    };
    let size_kind = super::super::steppers_previews::StepperValueKind::Scalar {
        step: 1.0,
        min: 1.0,
        max: 5000.0,
    };
    form_row(
        cat.translate("dialogs.redaction.markPageArea"),
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(redaction_compact_field(
                weak.clone(),
                cat.translate("dialogs.redaction.areaPage"),
                &ws.dialog_host,
                "redact.rect_page",
                44.0,
                page_kind,
                cx,
            ))
            .child(redaction_compact_field(
                weak.clone(),
                cat.translate("dialogs.redaction.areaX"),
                &ws.dialog_host,
                "redact.rect_x",
                52.0,
                pos_kind,
                cx,
            ))
            .child(redaction_compact_field(
                weak.clone(),
                cat.translate("dialogs.redaction.areaY"),
                &ws.dialog_host,
                "redact.rect_y",
                52.0,
                pos_kind,
                cx,
            ))
            .child(redaction_compact_field(
                weak.clone(),
                cat.translate("dialogs.redaction.areaWidth"),
                &ws.dialog_host,
                "redact.rect_w",
                52.0,
                size_kind,
                cx,
            ))
            .child(redaction_compact_field(
                weak,
                cat.translate("dialogs.redaction.areaHeight"),
                &ws.dialog_host,
                "redact.rect_h",
                52.0,
                size_kind,
                cx,
            ))
            .child(
                Button::new("dlg-redact-add-rect")
                    .outline()
                    .icon(lucide_15_icon(IconName::SquarePlus))
                    .label(cat.translate("dialogs.redaction.markPageAreaAction"))
                    .on_click(move |_, _, app| {
                        let _ = w_rect.update(app, |view, cx| {
                            let cat = rocx_i18n::catalog(view.state.session.locale());
                            let cmd = view.dialog_host.redaction.build_add_rect_command(cat);
                            execute_redact_command(view, cmd, None, cx);
                        });
                    }),
            ),
        cx,
    )
    .into_any_element()
}

pub(in super::super) fn build_redaction_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.redaction;
    let mut items = Vec::new();
    if let Some(warn) = info_banner(
        Some(&cat.translate("dialogs.redaction.warningIrreversible")),
        cx,
    ) {
        items.push(warn);
    }
    items.push(build_redaction_search_section(ws, weak.clone(), cat, cx));
    items.push(build_redaction_area_section(ws, weak.clone(), cat, cx));
    items.push(build_redaction_options_section(st, weak.clone(), cat, cx));
    items.push(build_redaction_marks_list(st, weak.clone(), cat, cx));

    if let Some(info) = info_banner(st.status_message.as_deref(), cx) {
        items.push(info);
    }
    if let Some(err) = error_banner(st.validation_error.as_deref(), cx) {
        items.push(err);
    }

    let can_apply = match ws.state.session.redaction_eligibility() {
        Ok((enabled, areas, nodes)) => {
            if (areas > 0 || nodes > 0)
                && let Some(message) = info_banner(
                    Some(&super::privacy::exclusions(cat, areas as u64, nodes as u64)),
                    cx,
                )
            {
                items.insert(0, message);
            }
            enabled
        }
        Err(err) => {
            if let Some(message) = error_banner(Some(&err.to_string()), cx) {
                items.insert(0, message);
            }
            false
        }
    };
    let w_apply = weak.clone();
    let w_export = weak.clone();
    let w_close = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            super::super::mnemonics::button_with_mnemonic(
                "dlg-redact-close",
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
        .child(
            Button::new("dlg-redact-apply-doc")
                .outline()
                .disabled(!can_apply)
                .icon(lucide_15_icon(IconName::ShieldAlert))
                .label(cat.translate("dialogs.redaction.applyToDocument"))
                .on_click(move |_, _, app| {
                    let _ = w_apply.update(app, |view, cx| {
                        let cat = rocx_i18n::catalog(view.state.session.locale());
                        execute_apply_redactions_command(view, cat, cx);
                    });
                }),
        )
        .child(
            super::super::mnemonics::button_with_mnemonic(
                "dlg-redact-export-pdf",
                Some('E'),
                &cat.translate("dialogs.redaction.applyAndExport"),
                super::super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .primary()
            .icon(lucide_15_icon(IconName::ShieldCheck))
            .on_click(move |_, window, app| {
                let _ = w_export.update(app, |view, cx| {
                    view.open_native_redacted_pdf_dialog(window, cx);
                });
            }),
        )
        .into_any_element();

    (
        vec![super::super::scrollable_dialog_body(
            "redaction-list",
            items,
        )],
        footer,
    )
}
