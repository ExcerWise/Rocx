use super::*;

pub(in super::super) fn build_page_setup_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.page_setup;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    let mut form_items = Vec::new();

    let (preset_ids, preset_labels, selected_preset_idx) = paper_format_dropdown_options(st, cat);
    let w_preset = weak.clone();
    let size_selector = render_dropdown_index_selector(
        "ps-size-dd",
        &preset_labels,
        Some(selected_preset_idx),
        260.0,
        move |idx, window, app| {
            if let Some(&val) = preset_ids.get(idx) {
                let _ = w_preset.update(app, |view, cx| {
                    view.dialog_host.page_setup.select_preset(val);
                    let w_str = view.dialog_host.page_setup.width_in_text.clone();
                    let h_str = view.dialog_host.page_setup.height_in_text.clone();
                    view.dialog_host
                        .set_input_text("page.width", &w_str, window, cx);
                    view.dialog_host
                        .set_input_text("page.height", &h_str, window, cx);
                    cx.notify();
                });
            }
        },
        cx,
    );
    form_items.push(form_row(
        cat.translate("dialogs.pageSetup.sizeLabel"),
        size_selector,
        cx,
    ));

    let w_or = weak.clone();
    let orient_idx = usize::from(st.orientation == "landscape");
    let orient_radio = RadioGroup::horizontal("ps-orient")
        .selected_index(Some(orient_idx))
        .children([
            orientation_radio_option(
                "ps-port",
                "portrait",
                cat.translate("dialogs.pageSetup.portrait"),
                cx,
            ),
            orientation_radio_option(
                "ps-land",
                "landscape",
                cat.translate("dialogs.pageSetup.landscape"),
                cx,
            ),
        ])
        .on_change(move |idx, window, app| {
            let _ = w_or.update(app, |view, cx| {
                let next = if *idx == 1 { "landscape" } else { "portrait" };
                view.dialog_host.page_setup.select_orientation(next);
                let w_str = view.dialog_host.page_setup.width_in_text.clone();
                let h_str = view.dialog_host.page_setup.height_in_text.clone();
                view.dialog_host
                    .set_input_text("page.width", &w_str, window, cx);
                view.dialog_host
                    .set_input_text("page.height", &h_str, window, cx);
                cx.notify();
            });
        })
        .into_any_element();
    form_items.push(form_row(
        cat.translate("dialogs.pageSetup.orientation"),
        orient_radio,
        cx,
    ));

    let page_sys = st.measurement_system;
    let page_step = default_length_step_pt(page_sys);
    let page_size_kind = StepperValueKind::LengthPt {
        step_pt: page_step,
        min_pt: 72.0,
        max_pt: 1584.0,
    };
    let margin_kind = StepperValueKind::LengthPt {
        step_pt: page_step,
        min_pt: 0.0,
        max_pt: 720.0,
    };

    form_items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.imageProperties.widthLabel"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "page.width",
                    kind: page_size_kind,
                    system: page_sys,
                    width_px: 148.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.imageProperties.heightLabel"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "page.height",
                    kind: page_size_kind,
                    system: page_sys,
                    width_px: 148.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    form_items.push(section_heading(
        cat.translate("dialogs.pageSetup.margins"),
        cx,
    ));
    form_items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.pageSetup.top"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "page.m_top",
                    kind: margin_kind,
                    system: page_sys,
                    width_px: 148.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.pageSetup.bottom"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "page.m_bottom",
                    kind: margin_kind,
                    system: page_sys,
                    width_px: 148.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));
    form_items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.pageSetup.left"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "page.m_left",
                    kind: margin_kind,
                    system: page_sys,
                    width_px: 148.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.pageSetup.right"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "page.m_right",
                    kind: margin_kind,
                    system: page_sys,
                    width_px: 148.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));
    form_items.extend(build_page_setup_layout_section(
        st,
        host,
        weak.clone(),
        cat,
        cx,
    ));
    form_items.extend(build_page_setup_columns_section(
        st,
        host,
        weak.clone(),
        cat,
        cx,
    ));
    form_items.push(render_page_setup_live_preview(st, cat, cx));
    body.push(scrollable_dialog_body("pagesetup-body-scroll", form_items));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.page_setup.validate_and_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.page_setup.validation_error = Some(err);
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

pub(super) fn build_page_setup_layout_section(
    st: &PageSetupDialogState,
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let mut rows = Vec::new();
    rows.push(section_heading(
        cat.translate("dialogs.pageSetup.layoutSection"),
        cx,
    ));
    let w_mm = weak.clone();
    let w_rtl = weak.clone();
    let page_sys = st.measurement_system;
    let gutter_kind = StepperValueKind::LengthPt {
        step_pt: default_length_step_pt(page_sys),
        min_pt: 0.0,
        max_pt: 720.0,
    };
    rows.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.pageSetup.gutter"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "page.gutter",
                    kind: gutter_kind,
                    system: page_sys,
                    width_px: 148.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        v_flex()
            .gap_1p5()
            .child(render_checkbox_line(
                "ps-mirror-margins",
                cat.translate("dialogs.pageSetup.mirrorMargins"),
                st.mirror_margins,
                move |v, _, app| {
                    let _ = w_mm.update(app, |view, cx| {
                        view.dialog_host.page_setup.mirror_margins = *v;
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "ps-rtl-gutter",
                cat.translate("dialogs.pageSetup.rtlGutter"),
                st.rtl_gutter,
                move |v, _, app| {
                    let _ = w_rtl.update(app, |view, cx| {
                        view.dialog_host.page_setup.rtl_gutter = *v;
                        cx.notify();
                    });
                },
            ))
            .into_any_element(),
        cx,
    ));

    let valigns = [
        ("top", cat.translate("tableAdvanced.top")),
        ("center", cat.translate("tableAdvanced.middle")),
        ("both", cat.translate("dialogs.pageSetup.valignJustified")),
        ("bottom", cat.translate("tableAdvanced.bottom")),
    ];
    let selected_va: &'static str = ["top", "center", "both", "bottom"]
        .into_iter()
        .find(|&v| v == st.vertical_align)
        .unwrap_or("");
    let w_va = weak.clone();
    let va_radio = render_radio_selector(
        "ps-valign-radio",
        &valigns,
        selected_va,
        true,
        move |val, _, app| {
            let _ = w_va.update(app, |view, cx| {
                view.dialog_host.page_setup.vertical_align = val.to_owned();
                cx.notify();
            });
        },
        cx,
    );
    rows.push(form_row(
        cat.translate("dialogs.pageSetup.verticalAlignment"),
        va_radio,
        cx,
    ));
    rows
}

pub(super) fn build_page_setup_columns_section(
    st: &PageSetupDialogState,
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let mut rows = Vec::new();
    rows.push(section_heading(
        cat.translate("dialogs.pageSetup.columnsSection"),
        cx,
    ));
    let page_sys = st.measurement_system;
    rows.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.pageSetup.columnCount"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "page.cols_count",
                    kind: StepperValueKind::Integer {
                        step: 1,
                        min: 1,
                        max: 45,
                    },
                    system: page_sys,
                    width_px: 140.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.pageSetup.columnSpacing"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "page.cols_space",
                    kind: StepperValueKind::LengthPt {
                        step_pt: default_length_step_pt(page_sys),
                        min_pt: 0.0,
                        max_pt: 720.0,
                    },
                    system: page_sys,
                    width_px: 148.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));
    rows.push(render_checkbox_line(
        "ps-cols-sep",
        cat.translate("dialogs.pageSetup.columnLineBetween"),
        st.columns_separator,
        move |v, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.page_setup.columns_separator = *v;
                cx.notify();
            });
        },
    ));
    rows
}

pub(in super::super) fn build_page_borders_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.page_borders;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(form_row(
        cat.translate("dialogs.watermark.preset"),
        build_page_borders_presets_row(st, weak.clone(), cat, cx),
        cx,
    ));
    body.push(form_row(
        cat.translate("tableDialog.borderScope"),
        build_page_borders_edge_row(st, weak.clone(), cat, cx),
        cx,
    ));
    body.extend(build_page_borders_style_and_width(
        st,
        host,
        weak.clone(),
        cat,
        cx,
    ));
    body.extend(build_page_borders_options_rows(
        st,
        host,
        weak.clone(),
        cat,
        cx,
    ));
    body.push(render_page_borders_live_preview(st, cat, cx));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.page_borders.validate_and_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.page_borders.validation_error = Some(err);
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

pub(super) fn build_page_borders_presets_row(
    st: &PageBordersDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let all_on = st.top && st.bottom && st.left && st.right;
    let none_on = !st.top && !st.bottom && !st.left && !st.right;
    let active_preset = if none_on {
        "none"
    } else if all_on && st.z_order == "back" {
        "shadow"
    } else if all_on {
        "box"
    } else {
        ""
    };
    let presets = [
        ("none", cat.translate("dialogs.paragraph.specialNone")),
        ("box", cat.translate("dialogs.pageBorders.box")),
        ("shadow", cat.translate("dialogs.pageBorders.shadow")),
    ];
    render_radio_selector(
        "pb-pre-radio",
        &presets,
        active_preset,
        true,
        move |preset, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.page_borders.apply_preset(preset);
                cx.notify();
            });
        },
        cx,
    )
}

pub(super) fn build_page_borders_edge_row(
    st: &PageBordersDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w1 = weak.clone();
    let w2 = weak.clone();
    let w3 = weak.clone();
    let w4 = weak;
    h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .child(render_checkbox_line(
            "pb-top",
            cat.translate("dialogs.pageSetup.top"),
            st.top,
            move |v, _, app| {
                let _ = w1.update(app, |view, cx| {
                    view.dialog_host.page_borders.top = *v;
                    cx.notify();
                });
            },
        ))
        .child(render_checkbox_line(
            "pb-bot",
            cat.translate("dialogs.pageSetup.bottom"),
            st.bottom,
            move |v, _, app| {
                let _ = w2.update(app, |view, cx| {
                    view.dialog_host.page_borders.bottom = *v;
                    cx.notify();
                });
            },
        ))
        .child(render_checkbox_line(
            "pb-left",
            cat.translate("dialogs.pageSetup.left"),
            st.left,
            move |v, _, app| {
                let _ = w3.update(app, |view, cx| {
                    view.dialog_host.page_borders.left = *v;
                    cx.notify();
                });
            },
        ))
        .child(render_checkbox_line(
            "pb-right",
            cat.translate("dialogs.pageSetup.right"),
            st.right,
            move |v, _, app| {
                let _ = w4.update(app, |view, cx| {
                    view.dialog_host.page_borders.right = *v;
                    cx.notify();
                });
            },
        ))
        .into_any_element()
}

pub(super) fn build_page_borders_style_and_width(
    st: &PageBordersDialogState,
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let st_row = render_border_style_pills(
        "pb-st",
        &st.border_style,
        |val, view, _| {
            view.dialog_host.page_borders.border_style = val.to_owned();
        },
        cat,
        cx,
        &weak,
    );

    let w_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .items_center()
        .child(render_border_width_preset_dropdown(
            "pb-w-dd",
            st.width_eighths_pt,
            |eighths, view, window, cx| {
                view.dialog_host.page_borders.width_eighths_pt = eighths;
                let formatted = format_length(f64::from(eighths) / 8.0, LengthUnit::Pt);
                view.dialog_host
                    .set_input_text("page_borders.width", &formatted, window, cx);
            },
            cat,
            cx,
            weak.clone(),
        ))
        .child(render_numeric_stepper(
            host,
            weak,
            NumericStepperConfig {
                key: "page_borders.width",
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 0.25,
                    min_pt: 0.25,
                    max_pt: 12.0,
                },
                system: MeasurementSystem::Metric,
                width_px: 136.0,
                cat,
            },
            cx,
        ))
        .into_any_element();

    vec![
        form_row(cat.translate("table.borders.styleAriaLabel"), st_row, cx),
        form_row(cat.translate("table.borderWidth"), w_row, cx),
    ]
}

pub(super) fn build_page_borders_options_rows(
    st: &PageBordersDialogState,
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let w_pb_col_sel = weak.clone();
    let w_pb_col_more = weak.clone();
    let cur_pb_col = st.color_hex.clone();
    let c1 = form_row(
        cat.translate("table.borderColor"),
        h_flex()
            .flex_row_dir(cx)
            .gap_1p5()
            .items_center()
            .child(render_dialog_color_selector(
                "page-borders-color-selector",
                &st.color_hex,
                text_color_swatches(),
                cat,
                move |hex, window, app| {
                    let _ = w_pb_col_sel.update(app, |view, cx| {
                        view.dialog_host.page_borders.color_hex = hex.clone();
                        view.dialog_host
                            .set_input_text("page_borders.color", &hex, window, cx);
                        cx.notify();
                    });
                },
                move |window, app| {
                    let initial = cur_pb_col.clone();
                    let _ = w_pb_col_more.update(app, |view, cx| {
                        view.dialog_host.pending_preserve_dialog = Some(ActiveDialog::PageBorders);
                        view.open_color_picker_dialog(
                            ColorPickerTarget::DialogField {
                                return_dialog: ActiveDialog::PageBorders,
                                field_key: "page_borders.color",
                            },
                            Some(initial),
                            window,
                            cx,
                        );
                    });
                },
                cx,
            ))
            .child(input_control(host, "page_borders.color", 98.0))
            .into_any_element(),
        cx,
    );
    let c2 = form_row(
        cat.translate("dialogs.pageBorders.distanceFromEdge"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "page_borders.space",
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 1.0,
                    min_pt: 0.0,
                    max_pt: 31.0,
                },
                system: MeasurementSystem::Metric,
                width_px: 144.0,
                cat,
            },
            cx,
        ),
        cx,
    );

    let offsets = [
        ("page", cat.translate("dialogs.pageBorders.measureFromPage")),
        ("text", cat.translate("dialogs.pageBorders.measureFromText")),
    ];
    let selected_off = offsets
        .iter()
        .map(|(v, _)| *v)
        .find(|&v| v == st.offset_from)
        .unwrap_or("page");
    let w_off = weak.clone();
    let off_row = render_radio_selector(
        "pb-off-radio",
        &offsets,
        selected_off,
        true,
        move |val, _, app| {
            let _ = w_off.update(app, |view, cx| {
                view.dialog_host.page_borders.offset_from = val.to_owned();
                cx.notify();
            });
        },
        cx,
    );

    let displays = [
        ("allPages", cat.translate("dialogs.pageBorders.allPages")),
        (
            "firstPage",
            cat.translate("dialogs.pageBorders.firstPageOnly"),
        ),
        (
            "notFirstPage",
            cat.translate("dialogs.pageBorders.notFirstPage"),
        ),
    ];
    let selected_disp = displays
        .iter()
        .map(|(v, _)| *v)
        .find(|&v| v == st.display)
        .unwrap_or("allPages");
    let disp_row = render_dropdown_selector(
        "pb-disp-dd",
        &displays,
        selected_disp,
        180.0,
        move |val, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.page_borders.display = val.to_owned();
                cx.notify();
            });
        },
        cx,
    );

    vec![
        form_grid_pair(c1, c2, cx),
        form_row(
            cat.translate("dialogs.pageBorders.measureFrom"),
            off_row,
            cx,
        ),
        form_row(cat.translate("dialogs.pageBorders.display"), disp_row, cx),
    ]
}
