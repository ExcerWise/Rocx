use super::*;

pub(super) fn caption_label_pills(
    st: &CaptionDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let options = [
        (
            CaptionLabelKind::Figure,
            cat.translate("dialogs.caption.labelFigure"),
        ),
        (
            CaptionLabelKind::Table,
            cat.translate("dialogs.caption.labelTable"),
        ),
        (
            CaptionLabelKind::Equation,
            cat.translate("dialogs.caption.labelEquation"),
        ),
        (
            CaptionLabelKind::Custom,
            cat.translate("dialogs.caption.labelOther"),
        ),
    ];
    let dd = render_dropdown_selector(
        "cap-lbl-dd",
        &options,
        st.label_kind,
        180.0,
        move |kind, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.caption.label_kind = kind;
                view.dialog_host.caption.validation_error = None;
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.caption.label"), dd, cx)
}

pub(super) fn cross_ref_kind_pills(
    st: &CrossReferenceDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    const KINDS: [(&str, &str); 6] = [
        ("heading", "dialogs.crossReference.heading"),
        ("bookmark", "dialogs.crossReference.bookmark"),
        ("caption", "dialogs.crossReference.caption"),
        ("numberedItem", "dialogs.crossReference.numberedItem"),
        ("footnote", "dialogs.crossReference.footnote"),
        ("endnote", "dialogs.crossReference.endnote"),
    ];
    let options: Vec<(&'static str, String)> = KINDS
        .iter()
        .map(|(id, key)| (*id, cat.translate(key)))
        .collect();
    let current = KINDS
        .iter()
        .find(|(id, _)| *id == st.target_kind)
        .map_or("heading", |(id, _)| *id);
    let dd = render_dropdown_selector(
        "xref-kind-dd",
        &options,
        current,
        200.0,
        move |id, _, app| {
            let _ = weak.update(app, |view, cx| {
                let mut next = view.dialog_host.cross_reference.clone();
                next.set_target_kind(id, &mut view.state.session);
                next.validation_error = None;
                view.dialog_host.cross_reference = next;
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.crossReference.targetKind"), dd, cx)
}

pub(super) fn cross_ref_insert_as_pills(
    st: &CrossReferenceDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let valid_opts = st.valid_insert_as_options();
    let options: Vec<(&'static str, String)> = valid_opts
        .iter()
        .map(|(id, key)| (*id, cat.translate(key)))
        .collect();
    let current = options
        .iter()
        .find(|(id, _)| *id == st.insert_as)
        .map_or_else(|| options.first().map_or("", |(id, _)| *id), |(id, _)| *id);
    let dd = render_dropdown_selector(
        "xref-as-dd",
        &options,
        current,
        200.0,
        move |id, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.cross_reference.insert_as = id.to_owned();
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.crossReference.insertAs"), dd, cx)
}

pub(in super::super) fn build_cross_reference_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.cross_reference;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(cross_ref_kind_pills(st, weak.clone(), cat, cx));
    body.push(cross_ref_insert_as_pills(st, weak.clone(), cat, cx));

    let mut list = v_flex()
        .max_h(px(160.0))
        .overflow_y_scrollbar()
        .gap_1()
        .p_2()
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md();
    if st.targets.is_empty() {
        list = list.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.crossReference.noTargets")),
        );
    } else {
        for (idx, item) in st.targets.iter().enumerate() {
            let w_pick = weak.clone();
            let chosen = st.selected_index == Some(idx);
            let label = match item.page_number.as_deref() {
                Some(p) if !p.is_empty() => format!("{} (p. {p})", item.display),
                _ => item.display.clone(),
            };
            list = list.child(
                option_pill(
                    SharedString::from(format!("xref-tgt-{idx}")),
                    label,
                    chosen,
                    cx,
                )
                .on_click(move |_, _, app| {
                    let _ = w_pick.update(app, |view, cx| {
                        view.dialog_host.cross_reference.selected_index = Some(idx);
                        view.dialog_host.cross_reference.validation_error = None;
                        cx.notify();
                    });
                }),
            );
        }
    }
    body.push(form_row(
        cat.translate("dialogs.crossReference.targets"),
        list.into_any_element(),
        cx,
    ));

    let w_hl = weak.clone();
    body.push(render_checkbox_line(
        "xref-hyperlink",
        cat.translate("dialogs.crossReference.hyperlink"),
        st.hyperlink,
        move |checked, _, app| {
            let next = *checked;
            let _ = w_hl.update(app, |view, cx| {
                view.dialog_host.cross_reference.hyperlink = next;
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
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.cross_reference.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.cross_reference.validation_error = Some(err);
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

pub(super) fn mark_index_options_row(
    st: &MarkIndexEntryDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let options = [
        (
            IndexEntryOptionMode::CurrentPage,
            cat.translate("dialogs.markIndexEntry.currentPage"),
        ),
        (
            IndexEntryOptionMode::CrossReference,
            cat.translate("dialogs.markIndexEntry.crossReference"),
        ),
        (
            IndexEntryOptionMode::BookmarkRange,
            cat.translate("dialogs.markIndexEntry.pageRange"),
        ),
    ];
    let radio = render_radio_selector(
        "xe-opt-radio",
        &options,
        st.option_mode,
        true,
        move |mode, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.mark_index_entry.option_mode = mode;
                view.dialog_host.mark_index_entry.validation_error = None;
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.markIndexEntry.options"), radio, cx)
}

pub(super) fn mark_index_bookmark_row(
    st: &MarkIndexEntryDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let control = if st.available_bookmarks.is_empty() {
        div()
            .text_xs()
            .line_height(gpui_kit::relative(1.4))
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("dialogs.bookmark.empty"))
            .into_any_element()
    } else {
        let bookmarks = st.available_bookmarks.clone();
        let selected_idx = st
            .selected_bookmark
            .as_deref()
            .and_then(|cur| bookmarks.iter().position(|bm| bm == cur));
        render_dropdown_index_selector(
            "xe-bm-dd",
            &st.available_bookmarks,
            selected_idx,
            200.0,
            move |idx, _, app| {
                if let Some(owned) = bookmarks.get(idx).cloned() {
                    let _ = weak.update(app, |view, cx| {
                        view.dialog_host.mark_index_entry.selected_bookmark = Some(owned);
                        view.dialog_host.mark_index_entry.validation_error = None;
                        cx.notify();
                    });
                }
            },
            cx,
        )
    };
    form_row(
        cat.translate("dialogs.markIndexEntry.bookmark"),
        control,
        cx,
    )
}

pub(super) fn mark_index_footer(
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_close = weak.clone();
    let w_all = weak.clone();
    let w_mark = weak;
    h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_2()
        .w_full()
        .child(
            super::super::mnemonics::button_with_mnemonic(
                "xe-mark-all",
                Some('L'),
                &cat.translate("dialogs.markIndexEntry.markAll"),
                super::super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .outline()
            .on_click(move |_, window, app| {
                let _ = w_all.update(app, |view, cx| {
                    let c = rocx_i18n::catalog(view.state.session.locale());
                    match view.dialog_host.mark_index_entry.to_command(true, c) {
                        Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                        Err(err) => {
                            view.dialog_host.mark_index_entry.validation_error = Some(err);
                            cx.notify();
                        }
                    }
                });
            }),
        )
        .child(
            super::super::mnemonics::button_with_mnemonic(
                "xe-mark",
                Some('M'),
                &cat.translate("dialogs.markIndexEntry.mark"),
                super::super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .primary()
            .on_click(move |_, window, app| {
                let _ = w_mark.update(app, |view, cx| {
                    let c = rocx_i18n::catalog(view.state.session.locale());
                    match view.dialog_host.mark_index_entry.to_command(false, c) {
                        Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                        Err(err) => {
                            view.dialog_host.mark_index_entry.validation_error = Some(err);
                            cx.notify();
                        }
                    }
                });
            }),
        )
        .child(
            super::super::mnemonics::button_with_mnemonic(
                "xe-close",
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

pub(in super::super) fn build_mark_index_entry_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let host = &ws.dialog_host;
    let st = &host.mark_index_entry;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    body.push(form_row(
        cat.translate("dialogs.markIndexEntry.mainEntry"),
        input_control(host, "mark_index.main", 300.0),
        cx,
    ));
    body.push(form_row(
        cat.translate("dialogs.markIndexEntry.subEntry"),
        input_control(host, "mark_index.sub", 300.0),
        cx,
    ));
    body.push(mark_index_options_row(st, weak.clone(), cat, cx));

    match st.option_mode {
        IndexEntryOptionMode::CurrentPage => {}
        IndexEntryOptionMode::CrossReference => {
            body.push(form_row(
                cat.translate("dialogs.markIndexEntry.crossReferenceText"),
                input_control(host, "mark_index.cross_ref", 300.0),
                cx,
            ));
        }
        IndexEntryOptionMode::BookmarkRange => {
            body.push(mark_index_bookmark_row(st, weak.clone(), cat, cx));
        }
    }

    let w_bold = weak.clone();
    let w_italic = weak.clone();
    let fmt_row = h_flex()
        .gap_4()
        .child(render_checkbox_line(
            "xe-bold-page",
            cat.translate("dialogs.markIndexEntry.boldPage"),
            st.bold_page,
            move |checked, _, app| {
                let next = *checked;
                let _ = w_bold.update(app, |view, cx| {
                    view.dialog_host.mark_index_entry.bold_page = next;
                    cx.notify();
                });
            },
        ))
        .child(render_checkbox_line(
            "xe-italic-page",
            cat.translate("dialogs.markIndexEntry.italicPage"),
            st.italic_page,
            move |checked, _, app| {
                let next = *checked;
                let _ = w_italic.update(app, |view, cx| {
                    view.dialog_host.mark_index_entry.italic_page = next;
                    cx.notify();
                });
            },
        ));
    body.push(form_row(
        cat.translate("dialogs.markIndexEntry.pageNumberFormat"),
        fmt_row.into_any_element(),
        cx,
    ));

    (body, mark_index_footer(weak, cat, cx))
}

#[must_use]
pub(in super::super) fn mark_toc_level_options() -> Vec<(u8, String)> {
    (1..=9_u8).map(|lvl| (lvl, lvl.to_string())).collect()
}

pub(super) fn mark_toc_level_row(
    st: &MarkTocEntryDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_dec = weak.clone();
    let w_dd = weak.clone();
    let w_inc = weak;
    let options = mark_toc_level_options();
    let row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_1p5()
        .child(
            Button::new("tc-lvl-dec")
                .outline()
                .small()
                .icon(lucide_15_icon(IconName::Minus))
                .on_click(move |_, _, app| {
                    let _ = w_dec.update(app, |view, cx| {
                        view.dialog_host.mark_toc_entry.step_level(false);
                        cx.notify();
                    });
                }),
        )
        .child(render_dropdown_selector(
            "tc-lvl-dd",
            &options,
            st.level,
            88.0,
            move |lvl, _, app| {
                let _ = w_dd.update(app, |view, cx| {
                    view.dialog_host.mark_toc_entry.set_level(lvl);
                    cx.notify();
                });
            },
            cx,
        ))
        .child(
            Button::new("tc-lvl-inc")
                .outline()
                .small()
                .icon(lucide_15_icon(IconName::Plus))
                .on_click(move |_, _, app| {
                    let _ = w_inc.update(app, |view, cx| {
                        view.dialog_host.mark_toc_entry.step_level(true);
                        cx.notify();
                    });
                }),
        );
    form_row(
        cat.translate("dialogs.markTocEntry.level"),
        row.into_any_element(),
        cx,
    )
}

pub(super) fn mark_toc_footer(
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_close = weak.clone();
    let w_mark = weak;
    h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_2()
        .w_full()
        .child(
            Button::new("tc-close")
                .outline()
                .label(cat.translate("common.close"))
                .on_click(move |_, window, app| {
                    let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
                }),
        )
        .child(
            Button::new("tc-mark")
                .primary()
                .label(cat.translate("dialogs.markTocEntry.mark"))
                .on_click(move |_, window, app| {
                    let _ = w_mark.update(app, |view, cx| {
                        let c = rocx_i18n::catalog(view.state.session.locale());
                        match view.dialog_host.mark_toc_entry.to_command(c) {
                            Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                            Err(err) => {
                                view.dialog_host.mark_toc_entry.validation_error = Some(err);
                                cx.notify();
                            }
                        }
                    });
                }),
        )
        .into_any_element()
}

pub(in super::super) fn build_mark_toc_entry_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let host = &ws.dialog_host;
    let st = &host.mark_toc_entry;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    body.push(form_row(
        cat.translate("dialogs.markTocEntry.entry"),
        input_control(host, "mark_toc.entry", 300.0),
        cx,
    ));
    body.push(form_row(
        cat.translate("dialogs.markTocEntry.identifier"),
        input_control(host, "mark_toc.identifier", 100.0),
        cx,
    ));
    body.push(mark_toc_level_row(st, weak.clone(), cat, cx));

    (body, mark_toc_footer(weak, cat, cx))
}

pub(super) fn render_insert_index_preview(st: &InsertIndexDialogState, cx: &App) -> AnyElement {
    let cols = usize::from(st.columns_clamped()).max(1);
    let mut grid = h_flex()
        .w_full()
        .gap_3()
        .p_2p5()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .overflow_y_scrollbar();
    let chunk_size = st.preview_rows.len().div_ceil(cols).max(1);
    for col_idx in 0..cols {
        let start = col_idx * chunk_size;
        let end = (start + chunk_size).min(st.preview_rows.len());
        let mut col = v_flex().flex_1().gap_1();
        if start < end {
            for row in &st.preview_rows[start..end] {
                let line = div()
                    .text_xs()
                    .when(row.is_heading, |el| el.font_weight(FontWeight::BOLD))
                    .when(row.style_id == "Index2", |el| el.pl_3())
                    .when(row.style_id == "Index3", |el| el.pl_6())
                    .child(row.text.clone());
                col = col.child(line);
            }
        }
        grid = grid.child(col);
    }
    div()
        .w_full()
        .max_h(px(110.0))
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .overflow_hidden()
        .child(grid)
        .into_any_element()
}

pub(in super::super) fn build_insert_index_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let host = &ws.dialog_host;
    let st = &host.insert_index;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let w_type = weak.clone();
    let type_options = [
        (false, cat.translate("dialogs.insertIndex.indented")),
        (true, cat.translate("dialogs.insertIndex.runIn")),
    ];
    let type_radio = render_radio_selector(
        "idx-type-radio",
        &type_options,
        st.run_in,
        true,
        move |run_in, _, app| {
            let _ = w_type.update(app, |view, cx| {
                view.dialog_host.insert_index.run_in = run_in;
                view.dialog_host.insert_index.recompute_preview();
                cx.notify();
            });
        },
        cx,
    );
    body.push(form_row(
        cat.translate("dialogs.insertIndex.type"),
        type_radio,
        cx,
    ));

    body.push(form_row(
        cat.translate("dialogs.insertIndex.columns"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "index.columns",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: 1,
                    max: 4,
                },
                system: ws.state.measurement_system,
                width_px: 136.0,
                cat,
            },
            cx,
        ),
        cx,
    ));

    let w_hdr = weak.clone();
    body.push(render_checkbox_line(
        "idx-heading-letter",
        cat.translate("dialogs.insertIndex.headingLetter"),
        st.heading_letter,
        move |checked, _, app| {
            let next = *checked;
            let _ = w_hdr.update(app, |view, cx| {
                view.dialog_host.insert_index.heading_letter = next;
                view.dialog_host.insert_index.recompute_preview();
                cx.notify();
            });
        },
    ));

    body.push(form_row(
        cat.translate("dialogs.insertIndex.preview"),
        render_insert_index_preview(st, cx),
        cx,
    ));

    let w_conc = weak.clone();
    body.push(
        h_flex()
            .child(
                Button::new("idx-automark-concordance")
                    .outline()
                    .icon(lucide_15_icon(IconName::FolderOpen))
                    .label(cat.translate("dialogs.insertIndex.autoMark"))
                    .on_click(move |_, window, app| {
                        let _ = w_conc.update(app, |view, cx| {
                            view.open_native_file_dialog(FileDialogKind::Concordance, window, cx);
                        });
                    }),
            )
            .into_any_element(),
    );

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.insert_index.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.insert_index.validation_error = Some(err);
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
