use super::*;

pub(super) fn build_barcode_color_rows(
    st: &BarcodeDialogState,
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (AnyElement, AnyElement) {
    let mut fg_chips = h_flex().flex_row_dir(cx).flex_wrap().gap_1().items_center();
    for (idx, &hex) in BARCODE_FG_SWATCHES.iter().enumerate() {
        fg_chips = fg_chips.child(build_barcode_swatch_chip(
            SharedString::from(format!("bc-fg-{idx}")),
            hex,
            false,
            weak.clone(),
            cx,
        ));
    }
    let w_fg_sel = weak.clone();
    let w_fg_more = weak.clone();
    let fg_cur = st.fg_hex_text.clone();
    let fg_selector = render_dialog_color_selector(
        "bc-fg-picker",
        &st.fg_hex_text,
        text_color_swatches(),
        cat,
        move |val, window, app| {
            let hex = if val.eq_ignore_ascii_case("auto") {
                "000000".to_owned()
            } else {
                val
            };
            let _ = w_fg_sel.update(app, |view, cx| {
                view.dialog_host.barcode.fg_hex_text = hex.clone();
                view.dialog_host.syncing_barcode_fields = true;
                view.dialog_host
                    .set_input_text("barcode.fg_hex", &hex, window, cx);
                view.dialog_host.syncing_barcode_fields = false;
                view.dialog_host.barcode.validation_error = None;
                view.refresh_barcode_dialog_preview();
                cx.notify();
            });
        },
        move |window, app| {
            let initial = fg_cur.clone();
            let _ = w_fg_more.update(app, |view, cx| {
                view.dialog_host.pending_preserve_dialog = Some(ActiveDialog::InsertBarcode);
                view.open_color_picker_dialog(
                    ColorPickerTarget::DialogField {
                        return_dialog: ActiveDialog::InsertBarcode,
                        field_key: "barcode.fg_hex",
                    },
                    Some(initial),
                    window,
                    cx,
                );
            });
        },
        cx,
    );
    let fg_row = form_row(
        cat.translate("dialogs.barcode.foregroundColor"),
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_1p5()
            .items_center()
            .child(fg_selector)
            .child(input_control(host, "barcode.fg_hex", 76.0))
            .child(fg_chips),
        cx,
    );

    let w_tr = weak.clone();
    let tr_cb = render_checkbox_line(
        "bc-bg-transparent",
        cat.translate("dialogs.barcode.transparent"),
        st.transparent_bg,
        move |checked, _, app| {
            let _ = w_tr.update(app, |view, cx| {
                view.dialog_host.barcode.transparent_bg = *checked;
                view.dialog_host.barcode.validation_error = None;
                view.refresh_barcode_dialog_preview();
                cx.notify();
            });
        },
    );
    let mut bg_chips = h_flex().flex_row_dir(cx).flex_wrap().gap_1().items_center();
    for (idx, &hex) in BARCODE_BG_SWATCHES.iter().enumerate() {
        bg_chips = bg_chips.child(build_barcode_swatch_chip(
            SharedString::from(format!("bc-bg-{idx}")),
            hex,
            true,
            weak.clone(),
            cx,
        ));
    }
    let w_bg_sel = weak.clone();
    let w_bg_more = weak;
    let bg_cur = st.bg_hex_text.clone();
    let bg_selector = render_dialog_color_selector(
        "bc-bg-picker",
        if st.transparent_bg {
            "clear"
        } else {
            &st.bg_hex_text
        },
        shading_color_swatches(),
        cat,
        move |val, window, app| {
            let _ = w_bg_sel.update(app, |view, cx| {
                if val.eq_ignore_ascii_case("clear") {
                    view.dialog_host.barcode.transparent_bg = true;
                } else {
                    let hex = if val.eq_ignore_ascii_case("auto") {
                        "FFFFFF".to_owned()
                    } else {
                        val
                    };
                    view.dialog_host.barcode.transparent_bg = false;
                    view.dialog_host.barcode.bg_hex_text = hex.clone();
                    view.dialog_host.syncing_barcode_fields = true;
                    view.dialog_host
                        .set_input_text("barcode.bg_hex", &hex, window, cx);
                    view.dialog_host.syncing_barcode_fields = false;
                }
                view.dialog_host.barcode.validation_error = None;
                view.refresh_barcode_dialog_preview();
                cx.notify();
            });
        },
        move |window, app| {
            let initial = bg_cur.clone();
            let _ = w_bg_more.update(app, |view, cx| {
                view.dialog_host.pending_preserve_dialog = Some(ActiveDialog::InsertBarcode);
                view.open_color_picker_dialog(
                    ColorPickerTarget::DialogField {
                        return_dialog: ActiveDialog::InsertBarcode,
                        field_key: "barcode.bg_hex",
                    },
                    Some(initial),
                    window,
                    cx,
                );
            });
        },
        cx,
    );
    let bg_row = form_row(
        cat.translate("dialogs.barcode.backgroundColor"),
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_1p5()
            .items_center()
            .child(tr_cb)
            .child(bg_selector)
            .child(input_control_disabled(
                host,
                "barcode.bg_hex",
                76.0,
                st.transparent_bg,
            ))
            .child(bg_chips),
        cx,
    );
    (fg_row, bg_row)
}

pub(super) fn build_barcode_preview_pane(
    st: &BarcodeDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let inner = if let Some(img) = st.preview_image.clone() {
        gpui_kit::canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let _ = window.paint_image(
                    bounds,
                    bounds,
                    gpui_kit::Corners::default(),
                    std::sync::Arc::clone(&img),
                    0,
                    false,
                );
            },
        )
        .size_full()
        .into_any_element()
    } else {
        let msg = st
            .preview_error
            .clone()
            .unwrap_or_else(|| cat.translate("dialogs.barcode.preview"));
        div()
            .size_full()
            .p_3()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(if st.preview_error.is_some() {
                cx.theme().danger
            } else {
                cx.theme().muted_foreground
            })
            .child(msg)
            .into_any_element()
    };
    v_flex()
        .w(px(236.0))
        .gap_1p5()
        .child(section_heading(
            cat.translate("dialogs.barcode.preview"),
            cx,
        ))
        .child(
            div()
                .w(px(236.0))
                .h(px(220.0))
                .border_1()
                .border_color(cx.theme().border)
                .rounded_md()
                .bg(cx.theme().background)
                .overflow_hidden()
                .child(inner),
        )
        .into_any_element()
}

pub(in super::super) fn build_barcode_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.barcode;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(build_barcode_symbology_tabs(
        st.symbology,
        weak.clone(),
        cat,
        cx,
    ));

    let mut left_col = v_flex().flex_1().gap_2p5().child(form_row(
        cat.translate("dialogs.barcode.payload"),
        input_control(host, "barcode.payload", 290.0),
        cx,
    ));
    if st.symbology == BarcodeSymbology::QrCode {
        left_col = left_col.child(build_barcode_ec_row(st.ec_level, weak.clone(), cat, cx));
    }
    let (fg_row, bg_row) = build_barcode_color_rows(st, host, weak.clone(), cat, cx);
    left_col = left_col.child(fg_row).child(bg_row);

    let w_txt = weak.clone();
    left_col = left_col.child(render_checkbox_line(
        "bc-show-human-text",
        cat.translate("dialogs.barcode.showHumanText"),
        st.show_human_text,
        move |checked, _, app| {
            let _ = w_txt.update(app, |view, cx| {
                view.dialog_host.barcode.show_human_text = *checked;
                view.dialog_host.barcode.validation_error = None;
                view.refresh_barcode_dialog_preview();
                cx.notify();
            });
        },
    ));

    let sys = st.measurement_system;
    let dim_kind = StepperValueKind::LengthPt {
        step_pt: default_length_step_pt(sys),
        min_pt: 18.0,
        max_pt: 720.0,
    };
    let width_row = form_row(
        cat.translate("dialogs.barcode.width"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "barcode.width",
                kind: dim_kind,
                system: sys,
                width_px: 148.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    let height_row = form_row(
        cat.translate("dialogs.barcode.height"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "barcode.height",
                kind: dim_kind,
                system: sys,
                width_px: 148.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    left_col = left_col.child(width_row).child(height_row);

    let preview_col = build_barcode_preview_pane(st, cat, cx);
    body.push(scrollable_tab_panel(
        "barcode-tab-scroll",
        vec![
            h_flex()
                .flex_row_dir(cx)
                .items_start()
                .gap_3()
                .w_full()
                .min_w_0()
                .child(left_col.min_w_0())
                .child(preview_col)
                .into_any_element(),
        ],
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.barcode.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.barcode.validation_error = Some(err);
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

pub(super) fn build_media_ole_tabs(
    selected: MediaOleTab,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let options = [
        (MediaOleTab::Ole, cat.translate("dialogs.mediaOle.tabOle")),
        (
            MediaOleTab::Media,
            cat.translate("dialogs.mediaOle.tabMedia"),
        ),
        (
            MediaOleTab::Online,
            cat.translate("dialogs.mediaOle.tabOnline"),
        ),
    ];
    let radio = render_radio_selector(
        "mo-kind-radio",
        &options,
        selected,
        true,
        move |tab, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.media_ole.active_tab = tab;
                view.dialog_host.media_ole.validation_error = None;
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.mediaOle.kindLabel"), radio, cx)
}

pub(super) fn build_media_ole_notice_box(
    text: String,
    icon_name: IconName,
    cx: &App,
) -> AnyElement {
    h_flex()
        .w_full()
        .min_w_0()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .p_2p5()
        .rounded_sm()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary)
        .child(lucide_15_icon(icon_name))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(text),
        )
        .into_any_element()
}

pub(super) fn build_media_ole_existing_card(
    summary: &EmbeddedObjectSummary,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut actions = h_flex().flex_row_dir(cx).gap_1p5().items_center();
    if summary.kind != EmbeddedObjectKind::OnlineMedia {
        let nid = summary.node_id.0;
        let fname = summary
            .filename
            .clone()
            .unwrap_or_else(|| format!("attachment_{nid}"));
        let w_ext = weak.clone();
        actions = actions.child(
            Button::new("mo-extract-copy")
                .outline()
                .small()
                .icon(lucide_15_icon(IconName::Download))
                .label(cat.translate("dialogs.mediaOle.extractButton"))
                .on_click(move |_, window, app| {
                    let fname_cloned = fname.clone();
                    let _ = w_ext.update(app, |view, cx| {
                        view.open_native_extract_media_dialog(nid, &fname_cloned, window, cx);
                    });
                }),
        );
    }
    let nid_rm = summary.node_id.0;
    actions = actions.child(
        Button::new("mo-remove-existing")
            .danger()
            .small()
            .icon(lucide_15_icon(IconName::Trash))
            .label(cat.translate("dialogs.mediaOle.removeButton"))
            .on_click(move |_, window, app| {
                if let Ok(cmd_id) = CommandId::new("media.remove") {
                    let req = CommandRequest::new(cmd_id, json!({ "nodeId": nid_rm }));
                    let _ = weak.update(app, |view, cx| {
                        apply_and_close_dialog(view, &[req], window, cx);
                    });
                }
            }),
    );

    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_2()
        .p_2p5()
        .rounded_sm()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .child(
            v_flex()
                .gap_0p5()
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .gap_1p5()
                        .items_center()
                        .child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded_xs()
                                .bg(cx.theme().primary)
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(cx.theme().primary_foreground)
                                .child(summary.kind_badge.clone()),
                        )
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(summary.label.clone()),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(summary.size_label.clone()),
                ),
        )
        .child(actions)
        .into_any_element()
}

pub(in super::super) fn build_media_ole_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let host = &ws.dialog_host;
    let st = &host.media_ole;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    if let Some(summary) = &st.editing_summary {
        body.push(build_media_ole_existing_card(
            summary,
            weak.clone(),
            cat,
            cx,
        ));
    }
    body.push(build_media_ole_tabs(st.active_tab, weak.clone(), cat, cx));

    let mut tab_body: Vec<AnyElement> = Vec::new();
    match st.active_tab {
        MediaOleTab::Ole => {
            let w_pick = weak.clone();
            let browse_btn = Button::new("mo-browse-ole")
                .outline()
                .small()
                .icon(lucide_15_icon(IconName::FolderOpen))
                .label(cat.translate("dialogs.mediaOle.browseFile"))
                .on_click(move |_, window, app| {
                    let _ = w_pick.update(app, |view, cx| {
                        view.open_native_file_dialog(FileDialogKind::OleAttachment, window, cx);
                    });
                });
            tab_body.push(form_row(
                cat.translate("dialogs.mediaOle.olePath"),
                h_flex()
                    .flex_row_dir(cx)
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(input_control_full_width(host, "media_ole.ole_path")),
                    )
                    .child(browse_btn),
                cx,
            ));
            let w_cb = weak.clone();
            tab_body.push(render_checkbox_line(
                "mo-display-icon",
                cat.translate("dialogs.mediaOle.displayAsIcon"),
                st.display_as_icon,
                move |checked, _, app| {
                    let _ = w_cb.update(app, |view, cx| {
                        view.dialog_host.media_ole.display_as_icon = *checked;
                        cx.notify();
                    });
                },
            ));
            tab_body.push(build_media_ole_notice_box(
                cat.translate("dialogs.mediaOle.allowedOleNote"),
                IconName::Paperclip,
                cx,
            ));
        }
        MediaOleTab::Media => {
            let w_pick = weak.clone();
            let browse_media = Button::new("mo-browse-media")
                .outline()
                .small()
                .icon(lucide_15_icon(IconName::FolderOpen))
                .label(cat.translate("dialogs.mediaOle.browseFile"))
                .on_click(move |_, window, app| {
                    let _ = w_pick.update(app, |view, cx| {
                        view.open_native_file_dialog(FileDialogKind::EmbeddedMedia, window, cx);
                    });
                });
            tab_body.push(form_row(
                cat.translate("dialogs.mediaOle.mediaPath"),
                h_flex()
                    .flex_row_dir(cx)
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(input_control_full_width(host, "media_ole.media_path")),
                    )
                    .child(browse_media),
                cx,
            ));
            tab_body.push(form_row(
                cat.translate("dialogs.mediaOle.labelField"),
                input_control_full_width(host, "media_ole.label"),
                cx,
            ));
            let w_poster = weak.clone();
            let browse_poster = Button::new("mo-browse-poster")
                .outline()
                .small()
                .icon(lucide_15_icon(IconName::Image))
                .label(cat.translate("dialogs.mediaOle.browsePoster"))
                .on_click(move |_, window, app| {
                    let _ = w_poster.update(app, |view, cx| {
                        view.open_native_file_dialog(FileDialogKind::MediaPoster, window, cx);
                    });
                });
            tab_body.push(form_row(
                cat.translate("dialogs.mediaOle.posterPath"),
                h_flex()
                    .flex_row_dir(cx)
                    .w_full()
                    .min_w_0()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(input_control_full_width(host, "media_ole.poster_path")),
                    )
                    .child(browse_poster),
                cx,
            ));
            tab_body.push(build_media_ole_notice_box(
                cat.translate("dialogs.mediaOle.allowedMediaNote"),
                IconName::Film,
                cx,
            ));
        }
        MediaOleTab::Online => {
            tab_body.push(form_row(
                cat.translate("dialogs.mediaOle.onlineUrl"),
                input_control_full_width(host, "media_ole.online_url"),
                cx,
            ));
            tab_body.push(form_row(
                cat.translate("dialogs.mediaOle.labelField"),
                input_control_full_width(host, "media_ole.label"),
                cx,
            ));
        }
    }
    body.push(scrollable_tab_panel("media-ole-tab-scroll", tab_body));

    body.push(build_media_ole_notice_box(
        cat.translate("dialogs.mediaOle.securityNotice"),
        IconName::FileLock,
        cx,
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.media_ole.to_commands(c) {
                    Ok(cmds) if cmds.is_empty() => close_active_modal(view, window, cx),
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.media_ole.validation_error = Some(err);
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
