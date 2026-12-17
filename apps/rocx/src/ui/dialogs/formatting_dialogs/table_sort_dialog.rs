use super::*;

pub(super) fn build_table_adv_wrap_tab(
    st: &TablePropertiesDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let wrap_opts = [
        (false, cat.translate("tableAdvanced.wrapNone")),
        (true, cat.translate("tableAdvanced.wrapAround")),
    ];
    let w_wrap = weak.clone();
    vec![
        section_heading(cat.translate("tableAdvanced.tabTextWrapping"), cx),
        render_radio_selector(
            "tbl-wrap-radio",
            &wrap_opts,
            st.wrap_around,
            true,
            move |around, _, app| {
                let _ = w_wrap.update(app, |view, cx| {
                    view.dialog_host.table_props.wrap_around = around;
                    view.dialog_host.table_props.advanced_table_dirty = true;
                    cx.notify();
                });
            },
            cx,
        ),
    ]
}

pub(super) fn build_table_adv_alt_tab(
    host: &super::super::DialogHost,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    vec![
        section_heading(cat.translate("tableAdvanced.tabAltText"), cx),
        form_row(
            cat.translate("tableAdvanced.altTitle"),
            input_control(host, "table.alt_title", 360.0),
            cx,
        ),
        form_row(
            cat.translate("tableAdvanced.altDescription"),
            input_control(host, "table.alt_description", 360.0),
            cx,
        ),
    ]
}

pub(in super::super) fn build_table_properties_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.table_props;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    if !st.has_table {
        push_insert_table_controls(&mut body, ws, &weak, st.measurement_system, cat, cx);
        let w_ins = weak.clone();
        let w_cancel = weak;
        let footer = dialog_footer_ok_cancel(
            cat,
            cx,
            move |window, app| {
                let _ = w_ins.update(app, |view, cx| {
                    let c = rocx_i18n::catalog(view.state.session.locale());
                    match view.dialog_host.insert_table.to_command(c) {
                        Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                        Err(err) => {
                            view.dialog_host.table_props.validation_error = Some(err);
                            cx.notify();
                        }
                    }
                });
            },
            move |window, app| {
                let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
            },
        );
        return (body, footer);
    }

    let tab_items = match st.active_tab {
        TableAdvancedTab::Table => build_table_adv_table_tab(st, host, &weak, cat, cx),
        TableAdvancedTab::Row => build_table_adv_row_tab(st, host, &weak, cat, cx),
        TableAdvancedTab::Column => build_table_adv_col_tab(st, host, &weak, cat, cx),
        TableAdvancedTab::Cell => build_table_adv_cell_tab(st, host, &weak, cat, cx),
        TableAdvancedTab::BordersAndBackground => {
            build_table_adv_borders_tab(st, host, &weak, cat, cx)
        }
        TableAdvancedTab::TablePosition => build_table_adv_pos_tab(st, host, &weak, cat, cx),
        TableAdvancedTab::TextWrapping => build_table_adv_wrap_tab(st, &weak, cat, cx),
        TableAdvancedTab::AlternativeText => build_table_adv_alt_tab(host, cat, cx),
    };
    let split = h_flex()
        .flex_row_dir(cx)
        .flex_1()
        .min_h(px(0.0))
        .items_stretch()
        .gap_3()
        .w_full()
        .child(build_table_adv_nav_rail(st, &weak, cat, cx))
        .child(scrollable_tab_panel("tbl-adv-tab-scroll", tab_items))
        .into_any_element();
    body.push(split);

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.table_props.validate_and_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.table_props.validation_error = Some(err);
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

pub(in super::super) fn build_split_cell_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.split_cell;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(form_row(
        cat.translate("dialogs.splitCell.columns"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "table.split_cols",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: 1,
                    max: 32,
                },
                system: ws.state.measurement_system,
                width_px: 136.0,
                cat,
            },
            cx,
        ),
        cx,
    ));
    body.push(form_row(
        cat.translate("dialogs.splitCell.rows"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "table.split_rows",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: 1,
                    max: 64,
                },
                system: ws.state.measurement_system,
                width_px: 136.0,
                cat,
            },
            cx,
        ),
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
                match view.dialog_host.split_cell.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.split_cell.validation_error = Some(err);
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

pub(super) fn render_table_formula_chips_row(
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1();
    for (idx, func) in TABLE_FORMULA_FUNCTION_CHIPS.iter().enumerate() {
        let w_chip = weak.clone();
        let fn_name = (*func).to_owned();
        row = row.child(
            Button::new(SharedString::from(format!("tf-chip-{idx}")))
                .xsmall()
                .outline()
                .label(*func)
                .on_click(move |_, window, app| {
                    let f = fn_name.clone();
                    let _ = w_chip.update(app, |view, cx| {
                        let next = view
                            .dialog_host
                            .table_formula
                            .apply_function_chip(&f, &view.state.session);
                        view.dialog_host
                            .set_input_text("table.formula_expr", &next, window, cx);
                        cx.notify();
                    });
                }),
        );
    }
    form_row(
        cat.translate("dialogs.tableFormula.pasteFunction"),
        row.into_any_element(),
        cx,
    )
}

pub(super) fn render_table_formula_formats_row(
    st: &TableFormulaDialogState,
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let presets = locale_table_formula_formats(&st.lang_tag);
    let current_key = if st.effective_number_format().is_none() {
        "General".to_owned()
    } else {
        st.number_format.trim().to_owned()
    };
    let (labels, selected_idx) = dropdown_presets_with_custom(
        &presets,
        &current_key,
        &cat.translate("dialogs.caption.labelOther"),
    );
    let dd = render_dropdown_index_selector(
        "tf-fmt-dd",
        &labels,
        Some(selected_idx),
        160.0,
        move |idx, window, app| {
            if let Some((fmt_val, _)) = presets.get(idx) {
                let next_fmt = fmt_val.clone();
                let _ = weak.update(app, |view, cx| {
                    view.dialog_host.table_formula.number_format = next_fmt.clone();
                    view.dialog_host.table_formula.validation_error = None;
                    view.dialog_host
                        .set_input_text("table.formula_format", &next_fmt, window, cx);
                    view.dialog_host
                        .table_formula
                        .refresh_preview(&view.state.session);
                    cx.notify();
                });
            }
        },
        cx,
    );
    let row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(dd)
        .child(input_control(host, "table.formula_format", 168.0))
        .into_any_element();
    form_row(cat.translate("dialogs.tableFormula.numberFormat"), row, cx)
}

pub(super) fn render_table_formula_preview_card(
    st: &TableFormulaDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let val_color = if st.preview_is_error {
        cx.theme().danger
    } else {
        cx.theme().foreground
    };
    v_flex()
        .w_full()
        .gap_1()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted.opacity(0.25))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .child(lucide_15_icon(IconName::SquareFunction).text_color(cx.theme().primary))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().muted_foreground)
                        .child(cat.translate("dialogs.tableFormula.preview")),
                ),
        )
        .child(
            div()
                .text_base()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(val_color)
                .child(st.preview_result.clone()),
        )
        .into_any_element()
}

pub(in super::super) fn build_table_formula_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.table_formula;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(form_row(
        cat.translate("dialogs.tableFormula.formulaLabel"),
        input_control(host, "table.formula_expr", 340.0),
        cx,
    ));
    body.push(render_table_formula_chips_row(weak.clone(), cat, cx));
    body.push(render_table_formula_formats_row(
        st,
        host,
        weak.clone(),
        cat,
        cx,
    ));
    body.push(render_table_formula_preview_card(st, cat, cx));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.table_formula.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.table_formula.validation_error = Some(err);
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

pub(super) fn render_sort_key_columns(
    st: &TableSortDialogState,
    level_idx: usize,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let visible_cols = st.column_count.clamp(1, 63);
    let labels: Vec<String> = (0..visible_cols)
        .map(|col_idx| st.column_label(col_idx, cat))
        .collect();
    let selected_idx = st.keys[level_idx].column_index.min(visible_cols - 1);
    render_dropdown_index_selector(
        SharedString::from(format!("ts-col-dd-{level_idx}")),
        &labels,
        Some(selected_idx),
        160.0,
        move |col_idx, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.table_sort.keys[level_idx].column_index = col_idx;
                cx.notify();
            });
        },
        cx,
    )
}

pub(super) fn render_sort_key_type_and_dir(
    st: &TableSortDialogState,
    level_idx: usize,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let cur = st.keys[level_idx];
    let types = [
        (TableSortType::Text, cat.translate("dialogs.tableSort.text")),
        (
            TableSortType::Number,
            cat.translate("dialogs.tableSort.number"),
        ),
        (TableSortType::Date, cat.translate("dialogs.tableSort.date")),
    ];
    let w_ty = weak.clone();
    let type_dd = render_dropdown_selector(
        SharedString::from(format!("ts-type-dd-{level_idx}")),
        &types,
        cur.sort_type,
        130.0,
        move |next_ty, _, app| {
            let _ = w_ty.update(app, |view, cx| {
                view.dialog_host.table_sort.keys[level_idx].sort_type = next_ty;
                cx.notify();
            });
        },
        cx,
    );

    let dirs = [
        (
            TableSortDirection::Ascending,
            cat.translate("dialogs.tableSort.ascending"),
        ),
        (
            TableSortDirection::Descending,
            cat.translate("dialogs.tableSort.descending"),
        ),
    ];
    let dir_radio = render_radio_selector(
        SharedString::from(format!("ts-dir-radio-{level_idx}")),
        &dirs,
        cur.direction,
        true,
        move |next_dir, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.table_sort.keys[level_idx].direction = next_dir;
                cx.notify();
            });
        },
        cx,
    );

    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap_2()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(cat.translate("dialogs.tableSort.typeLabel")),
                )
                .child(type_dd),
        )
        .child(div().flex_1().min_w_0().child(dir_radio))
        .into_any_element()
}

pub(super) fn render_sort_key_card(
    st: &TableSortDialogState,
    level_idx: usize,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let heading_key = if level_idx == 0 {
        "dialogs.tableSort.sortBy"
    } else {
        "dialogs.tableSort.thenBy"
    };
    let mut header = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .child(lucide_15_icon(IconName::ListFilter).text_color(cx.theme().primary))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(cat.translate(heading_key)),
                ),
        );
    if level_idx > 0 && level_idx + 1 == st.active_levels {
        let w_rem = weak.clone();
        header = header.child(
            Button::new(SharedString::from(format!("ts-remove-{level_idx}")))
                .xsmall()
                .ghost()
                .icon(lucide_15_icon(IconName::Minus))
                .label(cat.translate("dialogs.tableSort.removeLevel"))
                .on_click(move |_, _, app| {
                    let _ = w_rem.update(app, |view, cx| {
                        view.dialog_host.table_sort.remove_level();
                        cx.notify();
                    });
                }),
        );
    }

    v_flex()
        .w_full()
        .gap_1p5()
        .p_2p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted.opacity(0.18))
        .child(header)
        .child(render_sort_key_columns(
            st,
            level_idx,
            weak.clone(),
            cat,
            cx,
        ))
        .child(render_sort_key_type_and_dir(st, level_idx, weak, cat, cx))
        .into_any_element()
}

pub(in super::super) fn build_table_sort_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.table_sort;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    for level_idx in 0..st.active_levels {
        body.push(render_sort_key_card(st, level_idx, weak.clone(), cat, cx));
    }
    if st.active_levels < 3 {
        let w_add = weak.clone();
        body.push(
            h_flex()
                .flex_row_dir(cx)
                .justify_start()
                .child(
                    Button::new("ts-add-level")
                        .xsmall()
                        .outline()
                        .icon(lucide_15_icon(IconName::Plus))
                        .label(cat.translate("dialogs.tableSort.addLevel"))
                        .on_click(move |_, _, app| {
                            let _ = w_add.update(app, |view, cx| {
                                view.dialog_host.table_sort.add_level();
                                cx.notify();
                            });
                        }),
                )
                .into_any_element(),
        );
    }

    let header_opts = [
        (true, cat.translate("dialogs.tableSort.hasHeaderRow")),
        (false, cat.translate("dialogs.tableSort.noHeaderRow")),
    ];
    let w_hdr = weak.clone();
    let header_row_radio = render_radio_selector(
        "ts-header-radio",
        &header_opts,
        st.has_header_row,
        true,
        move |has_hdr, _, app| {
            let _ = w_hdr.update(app, |view, cx| {
                view.dialog_host.table_sort.has_header_row = has_hdr;
                cx.notify();
            });
        },
        cx,
    );
    body.push(form_row(
        cat.translate("dialogs.tableSort.myListHas"),
        header_row_radio,
        cx,
    ));

    let w_case = weak.clone();
    body.push(render_checkbox_line(
        "ts-case-sensitive",
        cat.translate("dialogs.tableSort.caseSensitive"),
        st.case_sensitive,
        move |checked, _, app| {
            let next = *checked;
            let _ = w_case.update(app, |view, cx| {
                view.dialog_host.table_sort.case_sensitive = next;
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
                match view.dialog_host.table_sort.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.table_sort.validation_error = Some(err);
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
