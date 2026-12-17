use super::*;

pub(super) fn push_insert_table_controls(
    body: &mut Vec<AnyElement>,
    ws: &AppWorkspaceView,
    weak: &WeakEntity<AppWorkspaceView>,
    sys: MeasurementSystem,
    cat: &Catalog,
    cx: &App,
) {
    let host = &ws.dialog_host;
    let st = &host.insert_table;
    body.push(section_heading(
        cat.translate("dialogs.insertTable.dialogTitle"),
        cx,
    ));
    body.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.insertTable.columns"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "table.insert_cols",
                    kind: StepperValueKind::Integer {
                        step: 1,
                        min: 1,
                        max: 32,
                    },
                    system: sys,
                    width_px: 120.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.insertTable.rows"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "table.insert_rows",
                    kind: StepperValueKind::Integer {
                        step: 1,
                        min: 1,
                        max: 64,
                    },
                    system: sys,
                    width_px: 120.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    body.push(section_heading(
        cat.translate("tableAdvanced.preferredWidth"),
        cx,
    ));
    let size_opts = [
        (
            InsertTableSizeMode::AutoFitWindow,
            cat.translate("tableAdvanced.autoFit"),
        ),
        (
            InsertTableSizeMode::FixedWidth,
            cat.translate("tableAdvanced.measureMeasure"),
        ),
    ];
    let w_size = weak.clone();
    let size_radio = render_radio_selector(
        "instbl-size-radio",
        &size_opts,
        st.size_mode,
        true,
        move |mode, _, app| {
            let _ = w_size.update(app, |view, cx| {
                view.dialog_host.insert_table.size_mode = mode;
                view.dialog_host.insert_table_error = None;
                cx.notify();
            });
        },
        cx,
    );
    body.push(form_row(
        cat.translate("tableSidebar.width"),
        size_radio,
        cx,
    ));
    if st.size_mode == InsertTableSizeMode::FixedWidth {
        let width_unit = st.measurement_system.default_length_unit();
        body.push(form_row(
            cat.translate("tableAdvanced.measureMeasure"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "table.insert_width",
                    kind: StepperValueKind::LengthInUnit {
                        unit: width_unit,
                        step_pt: default_length_step_pt(st.measurement_system),
                        min_pt: 36.0,
                        max_pt: 2160.0,
                    },
                    system: st.measurement_system,
                    width_px: 150.0,
                    cat,
                },
                cx,
            ),
            cx,
        ));
    }

    let align_opts = [
        ("left", cat.translate("tableAdvanced.alignTableLeft")),
        ("center", cat.translate("tableAdvanced.alignTableCenter")),
        ("right", cat.translate("tableAdvanced.alignTableRight")),
    ];
    let mut align_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (val, label) in align_opts {
        let w = weak.clone();
        align_row = align_row.child(
            icon_only_option_pill(
                SharedString::from(format!("instbl-align-{val}")),
                horizontal_align_icon(val),
                label,
                st.alignment == val,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.insert_table.alignment = val.to_owned();
                    view.dialog_host.insert_table_error = None;
                    cx.notify();
                });
            }),
        );
    }
    body.push(form_row(
        cat.translate("tableSidebar.alignment"),
        align_row,
        cx,
    ));

    body.push(section_heading(cat.translate("tableSidebar.borders"), cx));
    let preset_opts = [
        (
            InsertTableBorderPreset::All,
            "all",
            cat.translate("table.borders.all"),
        ),
        (
            InsertTableBorderPreset::Box,
            "box",
            cat.translate("table.borders.outside"),
        ),
        (
            InsertTableBorderPreset::None,
            "none",
            cat.translate("table.borders.none"),
        ),
    ];
    let mut preset_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (preset, id_suffix, label) in preset_opts {
        let w = weak.clone();
        preset_row = preset_row.child(
            icon_only_option_pill(
                SharedString::from(format!("instbl-bdr-{id_suffix}")),
                insert_table_border_preset_icon(preset),
                label,
                st.border_preset == preset,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.insert_table.border_preset = preset;
                    view.dialog_host.insert_table_error = None;
                    cx.notify();
                });
            }),
        );
    }
    body.push(form_row(
        cat.translate("tableSidebar.borders"),
        preset_row,
        cx,
    ));

    if st.border_preset != InsertTableBorderPreset::None {
        let style_row = render_border_style_pills(
            "instbl-bstyle",
            &st.border_style,
            |val, view, _| {
                view.dialog_host.insert_table.border_style = val.to_owned();
                view.dialog_host.insert_table_error = None;
            },
            cat,
            cx,
            weak,
        );
        body.push(form_row(cat.translate("table.borderStyle"), style_row, cx));

        let w_sel = weak.clone();
        let w_more = weak.clone();
        let cur_hex = st.border_color_hex.clone();
        body.push(form_row(
            cat.translate("table.borderColor"),
            render_dialog_color_selector(
                "instbl-bdr-color",
                &st.border_color_hex,
                text_color_swatches(),
                cat,
                move |hex, _, app| {
                    let _ = w_sel.update(app, |view, cx| {
                        view.dialog_host.insert_table.border_color_hex = hex;
                        view.dialog_host.insert_table_error = None;
                        cx.notify();
                    });
                },
                move |window, app| {
                    let initial = cur_hex.clone();
                    let _ = w_more.update(app, |view, cx| {
                        view.dialog_host.pending_preserve_dialog = Some(ActiveDialog::InsertTable);
                        view.open_color_picker_dialog(
                            ColorPickerTarget::DialogField {
                                return_dialog: ActiveDialog::InsertTable,
                                field_key: "insert_table.border_color",
                            },
                            Some(initial),
                            window,
                            cx,
                        );
                    });
                },
                cx,
            ),
            cx,
        ));
    }
}

pub(in super::super) fn build_insert_table_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let mut body = Vec::new();
    body.extend(error_banner(
        ws.dialog_host.insert_table_error.as_deref(),
        cx,
    ));
    let mut form_items = Vec::new();
    push_insert_table_controls(
        &mut form_items,
        ws,
        &weak,
        ws.state.measurement_system,
        cat,
        cx,
    );
    body.push(scrollable_dialog_body(
        "insert-table-body-scroll",
        form_items,
    ));
    let w_ins = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ins.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.insert_table.to_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.insert_table_error = Some(err);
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

pub(super) fn render_h_align_pills(
    id_prefix: &'static str,
    selected: &str,
    cat: &Catalog,
    on_pick: impl Fn(&mut TablePropertiesDialogState, &'static str) + Clone + 'static,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let opts = [
        (
            "left",
            horizontal_align_icon("left"),
            cat.translate("dialogs.paragraph.alignLeft"),
        ),
        (
            "center",
            horizontal_align_icon("center"),
            cat.translate("dialogs.paragraph.alignCenter"),
        ),
        (
            "right",
            horizontal_align_icon("right"),
            cat.translate("dialogs.paragraph.alignRight"),
        ),
        (
            "both",
            horizontal_align_icon("both"),
            cat.translate("tableAdvanced.justify"),
        ),
    ];
    let selected_val = opts
        .iter()
        .map(|(v, _, _)| *v)
        .find(|&v| v == selected)
        .unwrap_or("");
    let w = weak.clone();
    render_radio_selector_with_icons(
        id_prefix,
        &opts,
        selected_val,
        true,
        move |val, _, app| {
            let _ = w.update(app, |view, cx| {
                on_pick(&mut view.dialog_host.table_props, val);
                cx.notify();
            });
        },
        cx,
    )
}

pub(super) fn render_v_align_pills(
    id_prefix: &'static str,
    selected: &str,
    cat: &Catalog,
    on_pick: impl Fn(&mut TablePropertiesDialogState, &'static str) + Clone + 'static,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let opts = [
        (
            "top",
            vertical_align_icon("top"),
            cat.translate("tableAdvanced.top"),
        ),
        (
            "center",
            vertical_align_icon("center"),
            cat.translate("tableAdvanced.middle"),
        ),
        (
            "bottom",
            vertical_align_icon("bottom"),
            cat.translate("tableAdvanced.bottom"),
        ),
    ];
    let selected_val = opts
        .iter()
        .map(|(v, _, _)| *v)
        .find(|&v| v == selected)
        .unwrap_or("");
    let w = weak.clone();
    render_radio_selector_with_icons(
        id_prefix,
        &opts,
        selected_val,
        true,
        move |val, _, app| {
            let _ = w.update(app, |view, cx| {
                on_pick(&mut view.dialog_host.table_props, val);
                cx.notify();
            });
        },
        cx,
    )
}

pub(super) fn render_measure_unit_pills(
    id_prefix: &'static str,
    selected: &str,
    cat: &Catalog,
    on_pick: impl Fn(&mut TablePropertiesDialogState, &'static str) + Clone + 'static,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let opts = [
        ("dxa", cat.translate("tableAdvanced.measureMeasure")),
        ("pct", cat.translate("tableAdvanced.measurePercent")),
    ];
    let selected_val = opts
        .iter()
        .map(|(v, _)| *v)
        .find(|&v| v == selected)
        .unwrap_or("dxa");
    let w = weak.clone();
    render_dropdown_selector(
        id_prefix,
        &opts,
        selected_val,
        136.0,
        move |unit_val, _, app| {
            let _ = w.update(app, |view, cx| {
                on_pick(&mut view.dialog_host.table_props, unit_val);
                cx.notify();
            });
        },
        cx,
    )
}

pub(super) fn table_length_stepper(
    host: &super::super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    key: &'static str,
    sys: MeasurementSystem,
    width_px: f32,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    render_numeric_stepper(
        host,
        weak.clone(),
        NumericStepperConfig {
            key,
            kind: StepperValueKind::LengthPt {
                step_pt: default_length_step_pt(sys),
                min_pt: 0.0,
                max_pt: 1584.0,
            },
            system: sys,
            width_px,
            cat,
        },
        cx,
    )
}

pub(super) fn build_table_adv_nav_rail(
    st: &TablePropertiesDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let entries = [
        (
            "nav-table",
            TableAdvancedTab::Table,
            cat.translate("tableAdvanced.tabTable"),
            true,
        ),
        (
            "nav-row",
            TableAdvancedTab::Row,
            cat.translate("tableAdvanced.tabRow"),
            true,
        ),
        (
            "nav-col",
            TableAdvancedTab::Column,
            cat.translate("tableAdvanced.tabColumn"),
            true,
        ),
        (
            "nav-cell",
            TableAdvancedTab::Cell,
            cat.translate("tableAdvanced.tabCell"),
            true,
        ),
        (
            "nav-borders",
            TableAdvancedTab::BordersAndBackground,
            cat.translate("tableAdvanced.tabBordersBackground"),
            true,
        ),
        (
            "nav-pos",
            TableAdvancedTab::TablePosition,
            cat.translate("tableAdvanced.tabPosition"),
            st.wrap_around,
        ),
        (
            "nav-wrap",
            TableAdvancedTab::TextWrapping,
            cat.translate("tableAdvanced.tabTextWrapping"),
            true,
        ),
        (
            "nav-alt",
            TableAdvancedTab::AlternativeText,
            cat.translate("tableAdvanced.tabAltText"),
            true,
        ),
    ];
    let mut rail = v_flex()
        .w(px(170.0))
        .flex_none()
        .gap_0p5()
        .p_1p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary);
    for (id, tab, label, enabled) in entries {
        let active = st.active_tab == tab;
        let bg = if active {
            cx.theme().primary
        } else {
            gpui_kit::transparent_black()
        };
        let fg = if !enabled {
            cx.theme().muted_foreground
        } else if active {
            cx.theme().primary_foreground
        } else {
            cx.theme().foreground
        };
        let w = weak.clone();
        let mut item = h_flex()
            .id(SharedString::from(id))
            .flex_row_dir(cx)
            .w_full()
            .items_center()
            .justify_flex_start()
            .px_2p5()
            .py_1p5()
            .rounded_sm()
            .bg(bg)
            .text_xs()
            .text_color(fg)
            .child(div().truncate().child(label));
        if enabled {
            item = item.cursor_pointer().on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.table_props.active_tab = tab;
                    cx.notify();
                });
            });
        } else {
            let tip: SharedString = format!(
                "{}: {}",
                cat.translate("tableAdvanced.tabTextWrapping"),
                cat.translate("tableAdvanced.wrapAround")
            )
            .into();
            item = item
                .opacity(0.6)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx));
        }
        rail = rail.child(item);
    }
    rail.into_any_element()
}

pub(super) fn build_table_adv_table_tab(
    st: &TablePropertiesDialogState,
    host: &super::super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let mut items = vec![section_heading(
        cat.translate("tableAdvanced.tableSize"),
        cx,
    )];
    let w_pw = weak.clone();
    items.push(render_checkbox_line(
        "tbl-pref-w",
        cat.translate("tableAdvanced.preferredWidth"),
        st.table_width_enabled,
        move |checked, _, app| {
            let _ = w_pw.update(app, |view, cx| {
                view.dialog_host.table_props.table_width_enabled = *checked;
                view.dialog_host.table_props.advanced_table_dirty = true;
                cx.notify();
            });
        },
    ));
    let w_stepper = if st.table_width_enabled {
        table_length_stepper(
            host,
            weak,
            "table.width",
            st.measurement_system,
            130.0,
            cat,
            cx,
        )
    } else {
        input_control_disabled(host, "table.width", 130.0, true)
    };
    let w_unit = render_measure_unit_pills(
        "tbl-w-unit",
        &st.table_width_unit,
        cat,
        |tp, u| {
            tp.table_width_unit = u.to_owned();
            tp.advanced_table_dirty = true;
        },
        weak,
        cx,
    );
    items.push(form_grid_pair(
        form_row(cat.translate("tableDialog.tableWidth"), w_stepper, cx),
        form_row(cat.translate("tableAdvanced.measureIn"), w_unit, cx),
        cx,
    ));

    let aligns = [
        (
            "tbl-al-left",
            "left",
            cat.translate("tableAdvanced.alignTableLeft"),
        ),
        (
            "tbl-al-center",
            "center",
            cat.translate("tableAdvanced.alignTableCenter"),
        ),
        (
            "tbl-al-right",
            "right",
            cat.translate("tableAdvanced.alignTableRight"),
        ),
    ];
    let mut al_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (id, val, label) in aligns {
        let w = weak.clone();
        al_row = al_row.child(
            icon_only_option_pill(
                id,
                horizontal_align_icon(val),
                label,
                st.table_alignment == val,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.table_props.table_alignment = val.to_owned();
                    cx.notify();
                });
            }),
        );
    }
    items.push(form_row(
        cat.translate("tableAdvanced.tableAlignment"),
        al_row,
        cx,
    ));
    items.push(form_row(
        cat.translate("tableAdvanced.indentFromLeft"),
        table_length_stepper(
            host,
            weak,
            "table.indent",
            st.measurement_system,
            115.0,
            cat,
            cx,
        ),
        cx,
    ));

    let w_af = weak.clone();
    items.push(render_checkbox_line(
        "tbl-autofit",
        cat.translate("tableAdvanced.autoResizeToContent"),
        st.auto_fit,
        move |checked, _, app| {
            let _ = w_af.update(app, |view, cx| {
                view.dialog_host.table_props.auto_fit = *checked;
                view.dialog_host.table_props.advanced_table_dirty = true;
                cx.notify();
            });
        },
    ));
    let w_sp = weak.clone();
    items.push(form_grid_pair(
        render_checkbox_line(
            "tbl-spacing-on",
            cat.translate("tableAdvanced.allowCellSpacing"),
            st.cell_spacing_enabled,
            move |checked, _, app| {
                let _ = w_sp.update(app, |view, cx| {
                    view.dialog_host.table_props.cell_spacing_enabled = *checked;
                    view.dialog_host.table_props.advanced_table_dirty = true;
                    cx.notify();
                });
            },
        ),
        if st.cell_spacing_enabled {
            table_length_stepper(
                host,
                weak,
                "table.cell_spacing",
                st.measurement_system,
                115.0,
                cat,
                cx,
            )
        } else {
            input_control_disabled(host, "table.cell_spacing", 115.0, true)
        },
        cx,
    ));
    items.push(section_heading(
        cat.translate("tableAdvanced.defaultCellMargins"),
        cx,
    ));
    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.pageSetup.marginTop"),
            table_length_stepper(
                host,
                weak,
                "table.def_mar_top",
                st.measurement_system,
                110.0,
                cat,
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.pageSetup.marginLeft"),
            table_length_stepper(
                host,
                weak,
                "table.def_mar_left",
                st.measurement_system,
                110.0,
                cat,
                cx,
            ),
            cx,
        ),
        cx,
    ));
    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.pageSetup.marginBottom"),
            table_length_stepper(
                host,
                weak,
                "table.def_mar_bottom",
                st.measurement_system,
                110.0,
                cat,
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.pageSetup.marginRight"),
            table_length_stepper(
                host,
                weak,
                "table.def_mar_right",
                st.measurement_system,
                110.0,
                cat,
                cx,
            ),
            cx,
        ),
        cx,
    ));
    items
}
