use super::*;

pub(super) fn build_equation_mode_and_placement_bar(
    st: &EquationDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_mode = weak.clone();
    let mode_options = [
        (
            EquationInputMode::Latex,
            cat.translate("dialogs.equation.latexMode"),
        ),
        (
            EquationInputMode::Linear,
            cat.translate("dialogs.equation.linearMode"),
        ),
    ];
    let mode_radio = render_radio_selector(
        "eq-mode-radio",
        &mode_options,
        st.mode,
        true,
        move |mode, _, app| {
            let _ = w_mode.update(app, |view, cx| {
                view.dialog_host.equation.mode = mode;
                view.dialog_host.equation.validation_error = None;
                view.refresh_equation_dialog_preview();
                cx.notify();
            });
        },
        cx,
    );
    let mode_group = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .w_full()
        .min_w_0()
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.equation.modeLabel")),
        )
        .child(div().flex_1().min_w_0().child(mode_radio))
        .into_any_element();

    let place_options = [
        (false, cat.translate("dialogs.equation.inlineMode")),
        (true, cat.translate("dialogs.equation.displayMode")),
    ];
    let place_radio = render_radio_selector(
        "eq-place-radio",
        &place_options,
        st.display,
        true,
        move |display, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.equation.display = display;
                view.dialog_host.equation.validation_error = None;
                view.refresh_equation_dialog_preview();
                cx.notify();
            });
        },
        cx,
    );
    let place_group = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .w_full()
        .min_w_0()
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.equation.placementLabel")),
        )
        .child(div().flex_1().min_w_0().child(place_radio))
        .into_any_element();

    form_grid_pair(mode_group, place_group, cx)
}

pub(super) fn build_equation_preview_pane(
    st: &EquationDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let preview_body = if let Some(img) = st.preview_image.clone() {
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
    } else if let Some(ref err) = st.preview_error {
        div()
            .size_full()
            .px_3()
            .flex()
            .items_center()
            .justify_center()
            .bg(cx.theme().danger.opacity(0.12))
            .text_xs()
            .text_color(cx.theme().foreground)
            .child(format_latex_error(err, cat))
            .into_any_element()
    } else {
        div()
            .size_full()
            .px_3()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("dialogs.equation.emptyPreview"))
            .into_any_element()
    };

    v_flex()
        .w_full()
        .gap_1()
        .child(section_heading(
            cat.translate("dialogs.equation.previewHeading"),
            cx,
        ))
        .child(
            div()
                .w_full()
                .h(px(108.0))
                .border_1()
                .border_color(if st.preview_error.is_some() {
                    cx.theme().danger
                } else {
                    cx.theme().border
                })
                .rounded_md()
                .bg(cx.theme().background)
                .overflow_hidden()
                .child(preview_body),
        )
        .into_any_element()
}

pub(super) fn build_equation_structure_palette(
    st: &EquationDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut tabs = h_flex().flex_row_dir(cx).flex_wrap().gap_1();
    for (idx, &category) in EquationStructureCategory::ALL.iter().enumerate() {
        let w = weak.clone();
        tabs = tabs.child(
            option_pill(
                format!("eq-struct-cat-{idx}"),
                cat.translate(category.label_key()),
                st.active_structure_cat == category,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.equation.active_structure_cat = category;
                    cx.notify();
                });
            }),
        );
    }

    let mut chips = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for tpl in st.active_structure_cat.templates() {
        let w = weak.clone();
        let latex = tpl.latex;
        chips = chips.child(
            Button::new(SharedString::from(format!("eq-tpl-{}", tpl.id_suffix)))
                .outline()
                .small()
                .label(tpl.display_label)
                .tooltip(latex)
                .on_click(move |_, window, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.equation.insert_structure_template(latex);
                        view.dialog_host.sync_equation_text_input(window, cx);
                        view.refresh_equation_dialog_preview();
                        cx.notify();
                    });
                }),
        );
    }

    v_flex()
        .w_full()
        .gap_1p5()
        .child(section_heading(
            cat.translate("dialogs.equation.structuresHeading"),
            cx,
        ))
        .child(tabs)
        .child(chips)
        .into_any_element()
}

pub(super) fn build_equation_symbol_palette(
    st: &EquationDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut tabs = h_flex().flex_row_dir(cx).flex_wrap().gap_1();
    for (idx, &category) in EquationSymbolCategory::ALL.iter().enumerate() {
        let w = weak.clone();
        tabs = tabs.child(
            option_pill(
                format!("eq-sym-cat-{idx}"),
                cat.translate(category.label_key()),
                st.active_symbol_cat == category,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.equation.active_symbol_cat = category;
                    cx.notify();
                });
            }),
        );
    }

    let mut grid = h_flex().flex_row_dir(cx).flex_wrap().gap_1();
    for (idx, sym) in st.active_symbol_cat.items().iter().enumerate() {
        let w = weak.clone();
        let latex = sym.latex;
        let glyph = sym.glyph;
        grid = grid.child(
            Button::new(SharedString::from(format!("eq-sym-{idx}")))
                .outline()
                .small()
                .label(glyph)
                .tooltip(latex)
                .on_click(move |_, window, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.equation.insert_symbol(latex, glyph);
                        view.dialog_host.sync_equation_text_input(window, cx);
                        view.refresh_equation_dialog_preview();
                        cx.notify();
                    });
                }),
        );
    }

    v_flex()
        .w_full()
        .gap_1p5()
        .child(section_heading(
            cat.translate("dialogs.equation.symbolsHeading"),
            cx,
        ))
        .child(tabs)
        .child(grid)
        .into_any_element()
}

pub(in super::super) fn build_equation_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.equation;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    let form_items = vec![
        build_equation_mode_and_placement_bar(st, weak.clone(), cat, cx),
        v_flex()
            .w_full()
            .gap_1()
            .child(section_heading(
                cat.translate("dialogs.equation.sourceLabel"),
                cx,
            ))
            .child(input_control(&ws.dialog_host, "equation.text", 708.0))
            .into_any_element(),
        build_equation_preview_pane(st, cat, cx),
        build_equation_structure_palette(st, weak.clone(), cat, cx),
        build_equation_symbol_palette(st, weak.clone(), cat, cx),
    ];
    body.push(scrollable_dialog_body("equation-body-scroll", form_items));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.equation.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.equation.validation_error = Some(err);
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

pub(in super::super) fn build_watermark_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.watermark;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let w_kind = weak.clone();
    let kind_idx = match st.kind.as_str() {
        "text" => 1,
        "picture" => 2,
        _ => 0,
    };
    body.push(form_row(
        cat.translate("dialogs.watermark.kind"),
        RadioGroup::horizontal("wm-kind")
            .selected_index(Some(kind_idx))
            .children([
                Radio::new("wm-none").label(cat.translate("dialogs.watermark.noWatermark")),
                Radio::new("wm-text").label(cat.translate("dialogs.watermark.text")),
                Radio::new("wm-picture").label(cat.translate("dialogs.watermark.picture")),
            ])
            .on_change(move |idx, _, app| {
                let _ = w_kind.update(app, |view, cx| {
                    view.dialog_host.watermark.kind = match *idx {
                        1 => "text",
                        2 => "picture",
                        _ => "none",
                    }
                    .to_owned();
                    view.dialog_host.watermark.validation_error = None;
                    cx.notify();
                });
            }),
        cx,
    ));

    let mut mode_body = Vec::new();
    if st.kind == "text" {
        mode_body.extend(build_text_watermark_fields(
            ws,
            st,
            host,
            weak.clone(),
            cat,
            cx,
        ));
    } else if st.kind == "picture" {
        mode_body.extend(build_picture_watermark_fields(
            st,
            host,
            weak.clone(),
            cat,
            cx,
        ));
    }
    body.push(scrollable_tab_panel("watermark-tab-scroll", mode_body));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.watermark.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.watermark.validation_error = Some(err);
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

pub(super) fn build_watermark_font_picker(
    ws: &AppWorkspaceView,
    current_family: &str,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let pkg_fonts = collect_package_font_names(ws.state.session.package());
    let families = if pkg_fonts.is_empty() {
        vec![
            "Calibri".to_owned(),
            "Arial".to_owned(),
            "Cambria".to_owned(),
            "Georgia".to_owned(),
            "Times New Roman".to_owned(),
            "Segoe UI".to_owned(),
        ]
    } else {
        pkg_fonts
    };
    let active = current_family.trim().to_owned();
    let label = if active.is_empty() {
        cat.translate("revisions.formattingDetails.default")
    } else {
        active.clone()
    };
    let w_menu = weak.clone();
    super::super::input_adjacent_button("wm-font-picker")
        .outline()
        .min_w(px(140.0))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .child(div().flex_1().min_w_0().truncate().text_xs().child(label))
                .child(lucide_15_icon(IconName::ChevronDown)),
        )
        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
            menu = menu.scrollable(true).max_h(px(240.0));
            for fam in families.iter() {
                let w = w_menu.clone();
                let picked = fam.clone();
                let checked = active.eq_ignore_ascii_case(fam);
                menu = menu.item(PopupMenuItem::new(fam.clone()).checked(checked).on_click(
                    move |_, window, app| {
                        let _ = w.update(app, |view, cx| {
                            view.dialog_host.watermark.font_family = picked.clone();
                            view.dialog_host
                                .set_input_text("watermark.font", &picked, window, cx);
                            cx.notify();
                        });
                    },
                ));
            }
            menu
        })
        .into_any_element()
}

pub(super) fn build_text_watermark_fields(
    ws: &AppWorkspaceView,
    st: &WatermarkDialogState,
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let w_diag = weak.clone();
    let w_semi = weak.clone();
    let w_col_sel = weak.clone();
    let w_col_more = weak.clone();
    let cur_wm_hex = st.color_hex.clone();
    let font_picker = build_watermark_font_picker(ws, &st.font_family, &weak, cat, cx);
    let color_picker = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_1p5()
        .child(render_dialog_color_selector(
            "wm-color-sel",
            &st.color_hex,
            text_color_swatches(),
            cat,
            move |hex, window, app| {
                let _ = w_col_sel.update(app, |view, cx| {
                    view.dialog_host.watermark.color_hex = hex.clone();
                    view.dialog_host
                        .set_input_text("watermark.color", &hex, window, cx);
                    view.dialog_host.watermark.validation_error = None;
                    cx.notify();
                });
            },
            move |window, app| {
                let initial = cur_wm_hex.clone();
                let _ = w_col_more.update(app, |view, cx| {
                    view.dialog_host.pending_preserve_dialog = Some(ActiveDialog::Watermark);
                    view.open_color_picker_dialog(
                        ColorPickerTarget::DialogField {
                            return_dialog: ActiveDialog::Watermark,
                            field_key: "watermark.color",
                        },
                        Some(initial),
                        window,
                        cx,
                    );
                });
            },
            cx,
        ))
        .child(input_control(host, "watermark.color", 96.0))
        .into_any_element();
    vec![
        form_row(
            cat.translate("dialogs.watermark.textLabel"),
            input_control_full_width(host, "watermark.text"),
            cx,
        ),
        form_row(
            cat.translate("dialogs.watermark.font"),
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .child(font_picker)
                .child(input_control(host, "watermark.font", 150.0))
                .into_any_element(),
            cx,
        ),
        form_row(cat.translate("dialogs.watermark.color"), color_picker, cx),
        h_flex()
            .flex_row_dir(cx)
            .gap_3()
            .child(render_checkbox_line(
                "wm-diag",
                cat.translate("watermark.diagonal"),
                st.diagonal,
                move |v, _, app| {
                    let _ = w_diag.update(app, |view, cx| {
                        view.dialog_host.watermark.diagonal = *v;
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "wm-semi",
                cat.translate("watermark.semitransparent"),
                st.semitransparent,
                move |v, _, app| {
                    let _ = w_semi.update(app, |view, cx| {
                        view.dialog_host.watermark.semitransparent = *v;
                        cx.notify();
                    });
                },
            ))
            .into_any_element(),
    ]
}

pub(super) fn build_picture_watermark_fields(
    st: &WatermarkDialogState,
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let w_browse = weak.clone();
    let pic_row = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .child(input_control(host, "watermark.pic_path", 210.0))
        .child(
            super::super::input_adjacent_button("wm-browse-pic")
                .outline()
                .icon(lucide_15_icon(IconName::FolderOpen))
                .label(cat.translate("dialogs.watermark.selectPicture"))
                .on_click(move |_, window, app| {
                    let _ = w_browse.update(app, |view, cx| {
                        view.open_native_file_dialog(FileDialogKind::WatermarkImage, window, cx);
                    });
                }),
        )
        .into_any_element();

    let scale_presets = [
        ("auto", cat.translate("dialogs.watermark.auto")),
        ("100%", "100%".to_owned()),
        ("150%", "150%".to_owned()),
        ("200%", "200%".to_owned()),
    ];
    let trimmed_scale = st.picture_scale_pct.trim();
    let matched_scale = scale_presets
        .iter()
        .map(|(v, _)| *v)
        .find(|&v| {
            trimmed_scale.eq_ignore_ascii_case(v)
                || (v == "auto"
                    && trimmed_scale.eq_ignore_ascii_case(&cat.translate("dialogs.watermark.auto")))
        })
        .unwrap_or("");
    let (scale_labels, scale_idx) = dropdown_presets_with_custom(
        &scale_presets,
        &matched_scale,
        &cat.translate("dialogs.caption.labelOther"),
    );
    let scale_vals: Vec<&'static str> = scale_presets.iter().map(|(v, _)| *v).collect();
    let w_sc = weak.clone();
    let scale_dd = render_dropdown_index_selector(
        "wm-sc-dd",
        &scale_labels,
        Some(scale_idx),
        120.0,
        move |idx, window, app| {
            if let Some(&val) = scale_vals.get(idx) {
                let _ = w_sc.update(app, |view, cx| {
                    view.dialog_host.watermark.picture_scale_pct = val.to_owned();
                    view.dialog_host
                        .set_input_text("watermark.pic_scale", val, window, cx);
                    cx.notify();
                });
            }
        },
        cx,
    );
    let scale_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(scale_dd)
        .child(input_control(host, "watermark.pic_scale", 95.0));

    let w_wash = weak;
    vec![
        form_row(cat.translate("dialogs.watermark.picture"), pic_row, cx),
        form_row(
            cat.translate("dialogs.watermark.scale"),
            scale_row.into_any_element(),
            cx,
        ),
        render_checkbox_line(
            "wm-pic-washout",
            cat.translate("dialogs.watermark.washout"),
            st.picture_washout,
            move |v, _, app| {
                let _ = w_wash.update(app, |view, cx| {
                    view.dialog_host.watermark.picture_washout = *v;
                    cx.notify();
                });
            },
        ),
    ]
}
