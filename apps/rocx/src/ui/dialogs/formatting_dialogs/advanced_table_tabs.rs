use super::*;

pub(super) fn build_table_adv_row_tab(
    st: &TablePropertiesDialogState,
    host: &super::super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let total_rows = st.row_ids.len().max(1);
    let cur_row = st.selected_row_index + 1;
    let w_prev = weak.clone();
    let w_next = weak.clone();
    let nav_row = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .child(section_heading(
            format!(
                "{} {cur_row} / {total_rows}",
                cat.translate("tableAdvanced.tabRow")
            ),
            cx,
        ))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_1p5()
                .child(
                    Button::new("tbl-row-prev")
                        .xsmall()
                        .outline()
                        .icon(lucide_15_icon(IconName::ChevronLeft))
                        .disabled(st.selected_row_index == 0)
                        .label(cat.translate("tableAdvanced.previousRow"))
                        .on_click(move |_, _, app| {
                            let _ = w_prev.update(app, |view, cx| {
                                let tp = &mut view.dialog_host.table_props;
                                tp.selected_row_index = tp.selected_row_index.saturating_sub(1);
                                tp.row_dirty = true;
                                cx.notify();
                            });
                        }),
                )
                .child(
                    Button::new("tbl-row-next")
                        .xsmall()
                        .outline()
                        .icon(lucide_15_icon(IconName::ChevronRight))
                        .disabled(st.selected_row_index + 1 >= total_rows)
                        .label(cat.translate("tableAdvanced.nextRow"))
                        .on_click(move |_, _, app| {
                            let _ = w_next.update(app, |view, cx| {
                                let tp = &mut view.dialog_host.table_props;
                                if tp.selected_row_index + 1 < tp.row_ids.len() {
                                    tp.selected_row_index += 1;
                                }
                                tp.row_dirty = true;
                                cx.notify();
                            });
                        }),
                ),
        )
        .into_any_element();

    let w_sh = weak.clone();
    let mut items = vec![
        nav_row,
        render_checkbox_line(
            "tbl-row-h-on",
            cat.translate("tableAdvanced.specifyHeight"),
            st.row_height_enabled,
            move |checked, _, app| {
                let _ = w_sh.update(app, |view, cx| {
                    view.dialog_host.table_props.row_height_enabled = *checked;
                    view.dialog_host.table_props.row_dirty = true;
                    cx.notify();
                });
            },
        ),
    ];
    let rh_ctrl = if st.row_height_enabled {
        table_length_stepper(
            host,
            weak,
            "table.row_height",
            st.measurement_system,
            120.0,
            cat,
            cx,
        )
    } else {
        input_control_disabled(host, "table.row_height", 120.0, true)
    };
    let rule_opts = [
        ("atLeast", cat.translate("tableAdvanced.heightAtLeast")),
        ("exact", cat.translate("tableAdvanced.heightExact")),
    ];
    let selected_rule = rule_opts
        .iter()
        .map(|(v, _)| *v)
        .find(|&v| v == st.row_height_rule)
        .unwrap_or("atLeast");
    let w_rule = weak.clone();
    let rule_dd = render_dropdown_selector(
        "tbl-row-rule-dd",
        &rule_opts,
        selected_rule,
        140.0,
        move |rule_val, _, app| {
            let _ = w_rule.update(app, |view, cx| {
                view.dialog_host.table_props.row_height_rule = rule_val.to_owned();
                view.dialog_host.table_props.row_dirty = true;
                cx.notify();
            });
        },
        cx,
    );
    items.push(form_grid_pair(
        form_row(cat.translate("tableAdvanced.rowHeight"), rh_ctrl, cx),
        form_row(cat.translate("tableAdvanced.rowHeightIs"), rule_dd, cx),
        cx,
    ));

    let w_brk = weak.clone();
    items.push(render_checkbox_line(
        "tbl-row-break",
        cat.translate("tableAdvanced.allowBreakAcrossPages"),
        st.row_allow_break,
        move |checked, _, app| {
            let _ = w_brk.update(app, |view, cx| {
                view.dialog_host.table_props.row_allow_break = *checked;
                view.dialog_host.table_props.row_dirty = true;
                cx.notify();
            });
        },
    ));
    let w_hdr = weak.clone();
    items.push(render_checkbox_line(
        "tbl-hdr-repeat",
        cat.translate("tableDialog.headerRowRepeat"),
        st.header_row_repeat,
        move |checked, _, app| {
            let _ = w_hdr.update(app, |view, cx| {
                view.dialog_host.table_props.header_row_repeat = *checked;
                view.dialog_host.table_props.row_dirty = true;
                cx.notify();
            });
        },
    ));
    items.push(form_row(
        cat.translate("tableAdvanced.horizontalAlignment"),
        render_h_align_pills(
            "row-ha",
            &st.row_h_align,
            cat,
            |tp, v| {
                tp.row_h_align = v.to_owned();
                tp.row_dirty = true;
            },
            weak,
            cx,
        ),
        cx,
    ));
    items.push(form_row(
        cat.translate("tableAdvanced.verticalAlignment"),
        render_v_align_pills(
            "row-va",
            &st.row_v_align,
            cat,
            |tp, v| {
                tp.row_v_align = v.to_owned();
                tp.row_dirty = true;
            },
            weak,
            cx,
        ),
        cx,
    ));
    items
}

pub(super) fn build_table_adv_col_tab(
    st: &TablePropertiesDialogState,
    host: &super::super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let total_cols = st.column_count.max(1);
    let cur_col = st.selected_col_index + 1;
    let w_prev = weak.clone();
    let w_next = weak.clone();
    let nav_col = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .child(section_heading(
            format!(
                "{} {cur_col} / {total_cols}",
                cat.translate("tableAdvanced.tabColumn")
            ),
            cx,
        ))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_1p5()
                .child(
                    Button::new("tbl-col-prev")
                        .xsmall()
                        .outline()
                        .icon(lucide_15_icon(IconName::ChevronLeft))
                        .disabled(st.selected_col_index == 0)
                        .label(cat.translate("tableAdvanced.previousColumn"))
                        .on_click(move |_, _, app| {
                            let _ = w_prev.update(app, |view, cx| {
                                let tp = &mut view.dialog_host.table_props;
                                tp.selected_col_index = tp.selected_col_index.saturating_sub(1);
                                tp.col_dirty = true;
                                cx.notify();
                            });
                        }),
                )
                .child(
                    Button::new("tbl-col-next")
                        .xsmall()
                        .outline()
                        .icon(lucide_15_icon(IconName::ChevronRight))
                        .disabled(st.selected_col_index + 1 >= total_cols)
                        .label(cat.translate("tableAdvanced.nextColumn"))
                        .on_click(move |_, _, app| {
                            let _ = w_next.update(app, |view, cx| {
                                let tp = &mut view.dialog_host.table_props;
                                if tp.selected_col_index + 1 < tp.column_count {
                                    tp.selected_col_index += 1;
                                }
                                tp.col_dirty = true;
                                cx.notify();
                            });
                        }),
                ),
        )
        .into_any_element();

    let w_cw = weak.clone();
    let mut items = vec![
        nav_col,
        render_checkbox_line(
            "tbl-col-w-on",
            cat.translate("tableAdvanced.preferredWidth"),
            st.col_width_enabled,
            move |checked, _, app| {
                let _ = w_cw.update(app, |view, cx| {
                    view.dialog_host.table_props.col_width_enabled = *checked;
                    view.dialog_host.table_props.col_dirty = true;
                    cx.notify();
                });
            },
        ),
    ];
    let cw_ctrl = if st.col_width_enabled {
        table_length_stepper(
            host,
            weak,
            "table.col_width",
            st.measurement_system,
            120.0,
            cat,
            cx,
        )
    } else {
        input_control_disabled(host, "table.col_width", 120.0, true)
    };
    let cw_unit = render_measure_unit_pills(
        "col-w-unit",
        &st.col_width_unit,
        cat,
        |tp, u| {
            tp.col_width_unit = u.to_owned();
            tp.col_dirty = true;
        },
        weak,
        cx,
    );
    items.push(form_grid_pair(
        form_row(cat.translate("tableAdvanced.preferredWidth"), cw_ctrl, cx),
        form_row(cat.translate("tableAdvanced.measureIn"), cw_unit, cx),
        cx,
    ));
    if st.column_count > 0 {
        items.push(form_row(
            cat.translate("tableDialog.columnWidths"),
            input_control(host, "table.col_widths", 320.0),
            cx,
        ));
    }
    items.push(form_row(
        cat.translate("tableAdvanced.horizontalAlignment"),
        render_h_align_pills(
            "col-ha",
            &st.col_h_align,
            cat,
            |tp, v| {
                tp.col_h_align = v.to_owned();
                tp.col_dirty = true;
            },
            weak,
            cx,
        ),
        cx,
    ));
    items.push(form_row(
        cat.translate("tableAdvanced.verticalAlignment"),
        render_v_align_pills(
            "col-va",
            &st.col_v_align,
            cat,
            |tp, v| {
                tp.col_v_align = v.to_owned();
                tp.col_dirty = true;
            },
            weak,
            cx,
        ),
        cx,
    ));
    items
}

pub(super) fn build_table_adv_cell_tab(
    st: &TablePropertiesDialogState,
    host: &super::super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let mut items = vec![section_heading(cat.translate("tableAdvanced.cellSize"), cx)];
    let w_cw = weak.clone();
    items.push(render_checkbox_line(
        "tbl-cell-w-on",
        cat.translate("tableAdvanced.preferredWidth"),
        st.cell_width_enabled,
        move |checked, _, app| {
            let _ = w_cw.update(app, |view, cx| {
                view.dialog_host.table_props.cell_width_enabled = *checked;
                view.dialog_host.table_props.cell_dirty = true;
                cx.notify();
            });
        },
    ));
    let cell_w_ctrl = if st.cell_width_enabled {
        table_length_stepper(
            host,
            weak,
            "table.cell_width",
            st.measurement_system,
            120.0,
            cat,
            cx,
        )
    } else {
        input_control_disabled(host, "table.cell_width", 120.0, true)
    };
    let cell_u = render_measure_unit_pills(
        "cell-w-unit",
        &st.cell_width_unit,
        cat,
        |tp, u| {
            tp.cell_width_unit = u.to_owned();
            tp.cell_dirty = true;
        },
        weak,
        cx,
    );
    items.push(form_grid_pair(
        form_row(
            cat.translate("tableAdvanced.preferredWidth"),
            cell_w_ctrl,
            cx,
        ),
        form_row(cat.translate("tableAdvanced.measureIn"), cell_u, cx),
        cx,
    ));

    items.push(section_heading(
        cat.translate("tableAdvanced.cellMargins"),
        cx,
    ));
    let w_def = weak.clone();
    items.push(render_checkbox_line(
        "tbl-cell-def-mar",
        cat.translate("tableAdvanced.useDefaultMargins"),
        st.cell_use_default_margins,
        move |checked, _, app| {
            let _ = w_def.update(app, |view, cx| {
                view.dialog_host.table_props.cell_use_default_margins = *checked;
                view.dialog_host.table_props.cell_dirty = true;
                cx.notify();
            });
        },
    ));
    let mar_ctrl = |key: &'static str| {
        if st.cell_use_default_margins {
            input_control_disabled(host, key, 110.0, true)
        } else {
            table_length_stepper(host, weak, key, st.measurement_system, 110.0, cat, cx)
        }
    };
    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.pageSetup.marginTop"),
            mar_ctrl("table.cell_mar_top"),
            cx,
        ),
        form_row(
            cat.translate("dialogs.pageSetup.marginLeft"),
            mar_ctrl("table.cell_mar_left"),
            cx,
        ),
        cx,
    ));
    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.pageSetup.marginBottom"),
            mar_ctrl("table.cell_mar_bottom"),
            cx,
        ),
        form_row(
            cat.translate("dialogs.pageSetup.marginRight"),
            mar_ctrl("table.cell_mar_right"),
            cx,
        ),
        cx,
    ));

    items.push(section_heading(
        cat.translate("tableAdvanced.cellOptions"),
        cx,
    ));
    let w_wrap = weak.clone();
    items.push(render_checkbox_line(
        "tbl-cell-wrap",
        cat.translate("tableAdvanced.wrapText"),
        st.cell_wrap_text,
        move |checked, _, app| {
            let _ = w_wrap.update(app, |view, cx| {
                view.dialog_host.table_props.cell_wrap_text = *checked;
                view.dialog_host.table_props.cell_dirty = true;
                cx.notify();
            });
        },
    ));
    items.push(form_row(
        cat.translate("tableAdvanced.horizontalAlignment"),
        render_h_align_pills(
            "cell-ha",
            &st.cell_h_align,
            cat,
            |tp, v| {
                tp.cell_h_align = v.to_owned();
                tp.cell_dirty = true;
            },
            weak,
            cx,
        ),
        cx,
    ));
    items.push(form_row(
        cat.translate("tableAdvanced.verticalAlignment"),
        render_v_align_pills(
            "tc-va",
            &st.cell_valign,
            cat,
            |tp, v| {
                tp.cell_valign = v.to_owned();
                tp.cell_dirty = true;
            },
            weak,
            cx,
        ),
        cx,
    ));
    items
}

pub(super) fn build_table_adv_borders_tab(
    st: &TablePropertiesDialogState,
    host: &super::super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let mut items = Vec::new();
    let scopes = [
        (
            TableBorderScope::Keep,
            cat.translate("dialogs.paragraph.specialNone"),
        ),
        (TableBorderScope::All, cat.translate("table.borders.all")),
        (
            TableBorderScope::Outside,
            cat.translate("table.borders.outside"),
        ),
        (TableBorderScope::None, cat.translate("table.borders.none")),
    ];
    let w_sc = weak.clone();
    items.push(form_row(
        cat.translate("tableDialog.borderScope"),
        render_radio_selector(
            "tb-sc-radio",
            &scopes,
            st.border_scope,
            true,
            move |scope, _, app| {
                let _ = w_sc.update(app, |view, cx| {
                    view.dialog_host.table_props.border_scope = scope;
                    cx.notify();
                });
            },
            cx,
        ),
        cx,
    ));

    let styles = [
        ("single", cat.translate("table.borderStyles.single")),
        ("double", cat.translate("table.borderStyles.double")),
        ("dashed", cat.translate("table.borderStyles.dashed")),
        ("dotted", cat.translate("table.borderStyles.dotted")),
        ("thick", cat.translate("table.borderStyles.thick")),
    ];
    let selected_style = styles
        .iter()
        .map(|(v, _)| *v)
        .find(|&v| v == st.border_style)
        .unwrap_or("single");
    let w_st = weak.clone();
    items.push(form_row(
        cat.translate("table.borderStyle"),
        render_dropdown_selector(
            "tb-sty-dd",
            &styles,
            selected_style,
            180.0,
            move |val, _, app| {
                let _ = w_st.update(app, |view, cx| {
                    view.dialog_host.table_props.border_style = val.to_owned();
                    cx.notify();
                });
            },
            cx,
        ),
        cx,
    ));

    let w_b_sel = weak.clone();
    let w_b_more = weak.clone();
    let cur_b = st.border_color_hex.clone();
    items.push(form_row(
        cat.translate("table.borderColor"),
        render_dialog_color_selector(
            "table-border-color-sel",
            &st.border_color_hex,
            text_color_swatches(),
            cat,
            move |hex, _, app| {
                let _ = w_b_sel.update(app, |view, cx| {
                    view.dialog_host.table_props.border_color_hex = hex;
                    cx.notify();
                });
            },
            move |window, app| {
                let initial = cur_b.clone();
                let _ = w_b_more.update(app, |view, cx| {
                    view.dialog_host.pending_preserve_dialog = Some(ActiveDialog::TableProperties);
                    view.open_color_picker_dialog(
                        ColorPickerTarget::DialogField {
                            return_dialog: ActiveDialog::TableProperties,
                            field_key: "table.border_color",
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

    let w_f_sel = weak.clone();
    let w_f_more = weak.clone();
    let cur_f = st.cell_fill_hex.clone();
    items.push(form_row(
        cat.translate("table.cellFillColor"),
        h_flex()
            .flex_row_dir(cx)
            .gap_1p5()
            .items_center()
            .child(render_dialog_color_selector(
                "table-cell-fill-sel",
                &st.cell_fill_hex,
                shading_color_swatches(),
                cat,
                move |hex, window, app| {
                    let _ = w_f_sel.update(app, |view, cx| {
                        view.dialog_host.table_props.cell_fill_hex = hex.clone();
                        view.dialog_host
                            .set_input_text("table.cell_fill", &hex, window, cx);
                        cx.notify();
                    });
                },
                move |window, app| {
                    let initial = cur_f.clone();
                    let _ = w_f_more.update(app, |view, cx| {
                        view.dialog_host.pending_preserve_dialog =
                            Some(ActiveDialog::TableProperties);
                        view.open_color_picker_dialog(
                            ColorPickerTarget::DialogField {
                                return_dialog: ActiveDialog::TableProperties,
                                field_key: "table.cell_fill",
                            },
                            Some(initial),
                            window,
                            cx,
                        );
                    });
                },
                cx,
            ))
            .child(input_control(host, "table.cell_fill", 98.0))
            .into_any_element(),
        cx,
    ));
    items
}

pub(super) fn build_table_adv_pos_tab(
    st: &TablePropertiesDialogState,
    host: &super::super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let mut items = vec![section_heading(
        cat.translate("tableAdvanced.tabPosition"),
        cx,
    )];
    items.push(form_grid_pair(
        form_row(
            cat.translate("tableAdvanced.horizontalPosition"),
            table_length_stepper(
                host,
                weak,
                "table.pos_x",
                st.measurement_system,
                115.0,
                cat,
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("tableAdvanced.verticalPosition"),
            table_length_stepper(
                host,
                weak,
                "table.pos_y",
                st.measurement_system,
                115.0,
                cat,
                cx,
            ),
            cx,
        ),
        cx,
    ));
    let rel_opts = [
        ("margin", cat.translate("tableAdvanced.relMargin")),
        ("page", cat.translate("tableAdvanced.relPage")),
        ("text", cat.translate("tableAdvanced.relColumn")),
    ];
    let selected_rel = rel_opts
        .iter()
        .map(|(v, _)| *v)
        .find(|&v| v == st.pos_horz_anchor)
        .unwrap_or("text");
    let w_ha = weak.clone();
    items.push(form_row(
        cat.translate("tableAdvanced.relativeTo"),
        render_dropdown_selector(
            "pos-ha-dd",
            &rel_opts,
            selected_rel,
            180.0,
            move |val, _, app| {
                let _ = w_ha.update(app, |view, cx| {
                    view.dialog_host.table_props.pos_horz_anchor = val.to_owned();
                    view.dialog_host.table_props.advanced_table_dirty = true;
                    cx.notify();
                });
            },
            cx,
        ),
        cx,
    ));

    items.push(section_heading(
        cat.translate("tableAdvanced.distanceFromText"),
        cx,
    ));
    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.pageSetup.marginTop"),
            table_length_stepper(
                host,
                weak,
                "table.pos_top",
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
                "table.pos_left",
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
                "table.pos_bottom",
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
                "table.pos_right",
                st.measurement_system,
                110.0,
                cat,
                cx,
            ),
            cx,
        ),
        cx,
    ));
    let w_ov = weak.clone();
    items.push(render_checkbox_line(
        "tbl-pos-overlap",
        cat.translate("tableAdvanced.allowOverlap"),
        st.pos_allow_overlap,
        move |checked, _, app| {
            let _ = w_ov.update(app, |view, cx| {
                view.dialog_host.table_props.pos_allow_overlap = *checked;
                view.dialog_host.table_props.advanced_table_dirty = true;
                cx.notify();
            });
        },
    ));
    items
}
