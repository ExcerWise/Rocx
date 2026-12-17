use super::*;

pub(super) fn build_table_style_id_and_actions(
    st: &TableStyleDialogState,
    host: &super::super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let style_ids = st.table_style_ids.clone();
    let selected_id_idx = style_ids.iter().position(|sid| *sid == st.style_id);
    let w_id = weak.clone();
    let id_dd = render_dropdown_index_selector(
        "ts-id-dd",
        &st.table_style_ids,
        selected_id_idx,
        200.0,
        move |idx, window, app| {
            if let Some(sid_owned) = style_ids.get(idx).cloned() {
                let _ = w_id.update(app, |v, cx| {
                    v.dialog_host.table_style.select_style(sid_owned);
                    v.dialog_host.sync_table_style_inputs(window, cx);
                    cx.notify();
                });
            }
        },
        cx,
    );

    let w_new = weak.clone();
    let w_dup = weak.clone();
    let w_app = weak.clone();
    let mut apply_pill = option_pill_with_icon(
        "ts-action-apply",
        IconName::Check,
        cat.translate("stylesDialog.applyToTable"),
        false,
        cx,
    );
    if st.can_apply_to_table {
        apply_pill = apply_pill.on_click(move |_, window, app| {
            let _ = w_app.update(app, |view, cx| {
                let c = catalog(view.state.session.locale());
                let cmds = match view.dialog_host.table_style.to_commands(c) {
                    Ok(mut mod_cmds) => {
                        mod_cmds.push(view.dialog_host.table_style.to_apply_to_table_command());
                        mod_cmds
                    }
                    Err(err) => {
                        view.dialog_host.table_style.validation_error = Some(err);
                        cx.notify();
                        return;
                    }
                };
                apply_and_close_dialog(view, &cmds, window, cx);
            });
        });
    } else {
        apply_pill = apply_pill.opacity(0.45);
    }

    let create_bar = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .child(input_control(host, "tstyle.new_name", 160.0))
        .child(
            option_pill_with_icon(
                "ts-action-new",
                IconName::Plus,
                cat.translate("stylesDialog.newTableStyle"),
                false,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_new.update(app, |view, cx| {
                    let c = catalog(view.state.session.locale());
                    let cmd_res = view.dialog_host.table_style.to_create_command(c);
                    let target_id = cmd_res
                        .as_ref()
                        .ok()
                        .and_then(|req| req.params["styleId"].as_str().map(ToOwned::to_owned));
                    run_table_style_immediate_action(view, window, cx, cmd_res, target_id);
                });
            }),
        )
        .child(
            option_pill_with_icon(
                "ts-action-dup",
                IconName::Copy,
                cat.translate("stylesDialog.duplicateTableStyle"),
                false,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_dup.update(app, |view, cx| {
                    let cmd = view.dialog_host.table_style.to_duplicate_command();
                    let target_id = cmd.params["newStyleId"].as_str().map(ToOwned::to_owned);
                    run_table_style_immediate_action(view, window, cx, Ok(cmd), target_id);
                });
            }),
        )
        .into_any_element();

    let style_id_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .w_full()
        .child(div().flex_1().min_w_0().child(id_dd))
        .child(apply_pill)
        .into_any_element();

    vec![
        form_row(cat.translate("stylesDialog.styleId"), style_id_row, cx),
        form_row(cat.translate("stylesDialog.newTableStyle"), create_bar, cx),
    ]
}

pub(super) fn render_table_style_color_control(
    cfg: TableStyleColorField<'_>,
    host: &super::super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_sel = weak.clone();
    let w_more = weak.clone();
    let initial_hex = cfg.current_hex.to_owned();
    let field_key = cfg.field_key;
    let set_field = cfg.set_field;
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_1p5()
        .child(render_dialog_color_selector(
            cfg.selector_id,
            cfg.current_hex,
            cfg.swatches,
            cat,
            move |hex, window, app| {
                let _ = w_sel.update(app, |v, cx| {
                    set_field(&mut v.dialog_host.table_style, hex.clone());
                    v.dialog_host.set_input_text(field_key, &hex, window, cx);
                    cx.notify();
                });
            },
            move |window, app| {
                let initial = initial_hex.clone();
                let _ = w_more.update(app, |view, cx| {
                    view.dialog_host.pending_preserve_dialog = Some(ActiveDialog::TableStyle);
                    view.open_color_picker_dialog(
                        ColorPickerTarget::DialogField {
                            return_dialog: ActiveDialog::TableStyle,
                            field_key,
                        },
                        Some(initial),
                        window,
                        cx,
                    );
                });
            },
            cx,
        ))
        .child(input_control(host, field_key, 90.0))
        .into_any_element()
}

#[must_use]
pub(in super::super) fn table_style_cell_valign_options(
    cat: &Catalog,
) -> [(&'static str, IconName, String); 4] {
    [
        (
            "",
            IconName::RotateCcw,
            cat.translate("dialogs.font.optionDefault"),
        ),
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
    ]
}

#[must_use]
pub(in super::super) fn table_style_conditional_region_options(
    cat: &Catalog,
) -> [(Option<TableStyleRegion>, String); 14] {
    table_style_all_regions(cat)
}

pub(super) fn build_table_style_border_and_text_rows(
    st: &TableStyleDialogState,
    host: &super::super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let mut rows = Vec::new();
    let border_choices = [
        ("inherit", cat.translate("dialogs.font.optionDefault")),
        ("none", cat.translate("table.borders.none")),
        ("single", cat.translate("table.borderStyles.single")),
        ("double", cat.translate("table.borderStyles.double")),
        ("dashed", cat.translate("table.borderStyles.dashed")),
        ("dotted", cat.translate("table.borderStyles.dotted")),
    ];
    let selected_border = border_choices
        .iter()
        .find(|(val, _)| *val == st.border_style)
        .map_or("inherit", |(val, _)| *val);
    let w_bdr = weak.clone();
    let bdr_dd = render_dropdown_selector(
        "ts-bdr-dd",
        &border_choices,
        selected_border,
        180.0,
        move |val, _, app| {
            let _ = w_bdr.update(app, |v, cx| {
                v.dialog_host.table_style.border_style = val.to_owned();
                cx.notify();
            });
        },
        cx,
    );
    rows.push(form_row(
        cat.translate("stylesDialog.borderStyle"),
        bdr_dd,
        cx,
    ));

    let w_bold = weak.clone();
    let w_italic = weak.clone();
    let text_selector = render_table_style_color_control(
        TableStyleColorField {
            selector_id: "ts-text-color-sel",
            field_key: "tstyle.text_color",
            current_hex: &st.text_color_hex,
            swatches: text_color_swatches(),
            set_field: |ts, hex| ts.text_color_hex = hex,
        },
        host,
        weak,
        cat,
        cx,
    );
    let fmt_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(
            option_pill_with_icon(
                "ts-bold",
                IconName::Bold,
                cat.translate("formattingBar.bold"),
                st.bold,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_bold.update(app, |v, cx| {
                    v.dialog_host.table_style.bold = !v.dialog_host.table_style.bold;
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                "ts-italic",
                IconName::Italic,
                cat.translate("formattingBar.italic"),
                st.italic,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_italic.update(app, |v, cx| {
                    v.dialog_host.table_style.italic = !v.dialog_host.table_style.italic;
                    cx.notify();
                });
            }),
        )
        .child(text_selector)
        .into_any_element();
    rows.push(form_row(cat.translate("formattingBar.font"), fmt_row, cx));

    let valign_choices = table_style_cell_valign_options(cat);
    let mut va_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (idx, (val, icon, label)) in valign_choices.into_iter().enumerate() {
        let w = weak.clone();
        let pill_id = SharedString::from(format!("ts-va-{idx}"));
        let pill = icon_only_option_pill(pill_id, icon, label, st.cell_vertical_align == val, cx);
        va_row = va_row.child(pill.on_click(move |_, _, app| {
            let _ = w.update(app, |v, cx| {
                v.dialog_host.table_style.cell_vertical_align = val.to_owned();
                cx.notify();
            });
        }));
    }
    rows.push(form_row(
        cat.translate("tableAdvanced.verticalAlignment"),
        va_row,
        cx,
    ));
    rows
}

pub(in super::super) fn build_table_style_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.table_style;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(render_table_style_live_preview(st, cat, cx));
    let mut scroll_rows = Vec::new();
    scroll_rows.extend(build_table_style_id_and_actions(st, host, &weak, cat, cx));

    let regions = table_style_conditional_region_options(cat);
    let w_reg = weak.clone();
    let reg_dd = render_dropdown_selector(
        "ts-reg-dd",
        &regions,
        st.region,
        200.0,
        move |reg, window, app| {
            let _ = w_reg.update(app, |v, cx| {
                v.dialog_host.table_style.select_region(reg);
                v.dialog_host.sync_table_style_inputs(window, cx);
                cx.notify();
            });
        },
        cx,
    );
    scroll_rows.push(form_row(cat.translate("stylesDialog.region"), reg_dd, cx));

    scroll_rows.push(form_row(
        cat.translate("stylesDialog.cellShading"),
        render_table_style_color_control(
            TableStyleColorField {
                selector_id: "ts-cell-fill-sel",
                field_key: "tstyle.fill",
                current_hex: &st.cell_fill_hex,
                swatches: shading_color_swatches(),
                set_field: |ts, hex| ts.cell_fill_hex = hex,
            },
            host,
            &weak,
            cat,
            cx,
        ),
        cx,
    ));

    scroll_rows.push(form_row(
        cat.translate("stylesDialog.tableShading"),
        render_table_style_color_control(
            TableStyleColorField {
                selector_id: "ts-tbl-fill-sel",
                field_key: "tstyle.tbl_fill",
                current_hex: &st.tbl_fill_hex,
                swatches: shading_color_swatches(),
                set_field: |ts, hex| ts.tbl_fill_hex = hex,
            },
            host,
            &weak,
            cat,
            cx,
        ),
        cx,
    ));

    scroll_rows.push(form_row(
        cat.translate("table.borderColor"),
        render_table_style_color_control(
            TableStyleColorField {
                selector_id: "ts-bdr-color-sel",
                field_key: "tstyle.border_color",
                current_hex: &st.border_color_hex,
                swatches: text_color_swatches(),
                set_field: |ts, hex| ts.border_color_hex = hex,
            },
            host,
            &weak,
            cat,
            cx,
        ),
        cx,
    ));
    scroll_rows.extend(build_table_style_border_and_text_rows(
        st, host, &weak, cat, cx,
    ));
    if st.region.is_none() {
        let band_kind = StepperValueKind::Integer {
            step: 1,
            min: 1,
            max: 8,
        };
        scroll_rows.push(form_grid_pair(
            form_row(
                cat.translate("stylesDialog.rowBandSize"),
                render_numeric_stepper(
                    host,
                    weak.clone(),
                    NumericStepperConfig {
                        key: "tstyle.row_band",
                        kind: band_kind,
                        system: MeasurementSystem::Metric,
                        width_px: 128.0,
                        cat,
                    },
                    cx,
                ),
                cx,
            ),
            form_row(
                cat.translate("stylesDialog.colBandSize"),
                render_numeric_stepper(
                    host,
                    weak.clone(),
                    NumericStepperConfig {
                        key: "tstyle.col_band",
                        kind: band_kind,
                        system: MeasurementSystem::Metric,
                        width_px: 128.0,
                        cat,
                    },
                    cx,
                ),
                cx,
            ),
            cx,
        ));
    } else {
        let w_rm = weak.clone();
        scroll_rows.push(render_checkbox_line(
            "ts-remove-region",
            cat.translate("common.remove"),
            st.remove_region,
            move |checked, _, app| {
                let checked_val = *checked;
                let _ = w_rm.update(app, |v, cx| {
                    v.dialog_host.table_style.remove_region = checked_val;
                    cx.notify();
                });
            },
        ));
    }
    body.push(
        v_flex()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .min_w_0()
            .overflow_y_scrollbar()
            .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
            .pb_2()
            .gap_2p5()
            .children(scroll_rows)
            .into_any_element(),
    );

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = catalog(view.state.session.locale());
                match view.dialog_host.table_style.to_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.table_style.validation_error = Some(err);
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

// --- Helpers (BTreeMap/BTreeSet only, zero HashMap/HashSet) ---

pub(super) fn build_style_alignment_row(
    id_prefix: &'static str,
    current_align: &str,
    is_new_style: bool,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let aligns = [
        ("left", cat.translate("dialogs.paragraph.alignLeft")),
        ("center", cat.translate("dialogs.paragraph.alignCenter")),
        ("right", cat.translate("dialogs.paragraph.alignRight")),
        ("both", cat.translate("dialogs.paragraph.alignJustify")),
    ];
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_2();
    for (val, label) in aligns {
        let w = weak.clone();
        let id = SharedString::from(format!("{id_prefix}-{val}"));
        row = row.child(
            icon_only_option_pill(
                id,
                horizontal_align_icon(val),
                label,
                current_align == val,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    if is_new_style {
                        view.dialog_host.new_style.alignment = val.to_owned();
                    } else {
                        view.dialog_host.modify_style.alignment = val.to_owned();
                    }
                    cx.notify();
                });
            }),
        );
    }
    compact_style_row(cat.translate("dialogs.paragraph.alignment"), row, cx)
}

pub(super) fn collect_parent_candidates(
    styles: &[StyleDefinition],
    kind: StyleKind,
    exclude_id: Option<&str>,
) -> Vec<String> {
    styles
        .iter()
        .filter(|s| s.kind == kind && exclude_id != Some(s.style_id.as_str()))
        .map(|s| s.style_id.clone())
        .collect()
}

pub fn would_create_based_on_cycle(
    styles: &[StyleDefinition],
    style_id: &str,
    candidate_base: &str,
) -> bool {
    if candidate_base == style_id {
        return true;
    }
    let map: BTreeMap<&str, Option<&str>> = styles
        .iter()
        .map(|s| (s.style_id.as_str(), s.based_on.as_deref()))
        .collect();
    let mut visited = BTreeSet::new();
    let mut cur = Some(candidate_base);
    while let Some(id) = cur {
        if id == style_id {
            return true;
        }
        if !visited.insert(id) {
            return false;
        }
        cur = map.get(id).copied().flatten();
    }
    false
}

pub(super) fn style_kind_str(kind: StyleKind) -> &'static str {
    match kind {
        StyleKind::Paragraph => "paragraph",
        StyleKind::Character => "character",
        StyleKind::Table => "table",
        StyleKind::Numbering => "numbering",
    }
}

pub(super) fn localized_style_kind_label(kind: StyleKind, cat: &Catalog) -> String {
    match kind {
        StyleKind::Paragraph => cat.translate("stylesDialog.kindParagraph"),
        StyleKind::Character => cat.translate("stylesDialog.kindCharacter"),
        StyleKind::Table => cat.translate("stylesDialog.kindTable"),
        StyleKind::Numbering => cat.translate("dialogs.footnoteProperties.numbering"),
    }
}

pub(super) fn unique_custom_style_id(styles: &[StyleDefinition]) -> String {
    let ids: BTreeSet<&str> = styles.iter().map(|s| s.style_id.as_str()).collect();
    for idx in 1..1000usize {
        let candidate = format!("CustomStyle{idx}");
        if !ids.contains(candidate.as_str()) {
            return candidate;
        }
    }
    "CustomStyle".to_owned()
}

pub(super) fn unique_custom_style_name(styles: &[StyleDefinition]) -> String {
    let names: BTreeSet<&str> = styles.iter().map(|s| s.name.as_str()).collect();
    for idx in 1..1000usize {
        let candidate = format!("Custom Style {idx}");
        if !names.contains(candidate.as_str()) {
            return candidate;
        }
    }
    "Custom Style".to_owned()
}

pub(super) fn derive_style_id(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(64)
        .collect()
}

pub(super) fn find_prop_val<'a>(props: &'a [OoxmlProperty], local_name: &str) -> Option<&'a str> {
    props
        .iter()
        .find(|p| p.local_name == local_name)
        .and_then(|p| p.attributes.get("val").map(String::as_str))
}

pub(super) fn find_prop_attr<'a>(
    props: &'a [OoxmlProperty],
    local_name: &str,
    attr: &str,
) -> Option<&'a str> {
    props
        .iter()
        .find(|p| p.local_name == local_name)
        .and_then(|p| p.attributes.get(attr).map(String::as_str))
}

pub(super) fn prop_toggle_on(props: &[OoxmlProperty], local_name: &str) -> bool {
    props
        .iter()
        .find(|p| p.local_name == local_name)
        .is_some_and(|p| {
            p.attributes
                .get("val")
                .is_none_or(|v| !matches!(v.as_str(), "0" | "false" | "off"))
        })
}
