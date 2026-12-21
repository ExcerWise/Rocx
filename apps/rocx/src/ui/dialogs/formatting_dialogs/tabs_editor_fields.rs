use super::*;

pub(super) fn build_paragraph_tabs_list_section(
    target: TabsEditorTarget,
    st: &TabsDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let pfx = target.prefix();
    let pos_key = target.pos_key();
    let mut list = v_flex()
        .max_h(px(120.0))
        .overflow_y_scrollbar()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_2()
        .p_3()
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md();
    if st.stops.is_empty() {
        list = list.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.paragraph.tabEmpty")),
        );
    } else {
        for (idx, stop) in st.stops.iter().enumerate() {
            let w_sel = weak.clone();
            let selected = st.selected_index == Some(idx);
            let label = format!(
                "{} ({}, {})",
                format_length(f64::from(stop.position_twips) / TWIPS_PER_PT, st.unit()),
                stop.alignment,
                stop.leader
            );
            list = list.child(
                option_pill(
                    SharedString::from(format!("{pfx}-item-{idx}")),
                    label,
                    selected,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w_sel.update(app, |view, cx| {
                        let mut selected_pos: Option<String> = None;
                        target.update_tabs(view, |t| {
                            t.selected_index = Some(idx);
                            if let Some(item) = t.stops.get(idx).cloned() {
                                let pos_str = format_length(
                                    f64::from(item.position_twips) / TWIPS_PER_PT,
                                    t.unit(),
                                );
                                t.position_pt_text = pos_str.clone();
                                t.alignment = item.alignment;
                                t.leader = item.leader;
                                selected_pos = Some(pos_str);
                            }
                        });
                        if let Some(pos_str) = selected_pos {
                            view.dialog_host
                                .set_input_text(pos_key, &pos_str, window, cx);
                        }
                        cx.notify();
                    });
                }),
            );
        }
    }
    list.into_any_element()
}

pub(super) fn build_tabs_editor_fields(
    target: TabsEditorTarget,
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let host = &ws.dialog_host;
    let st = target.state(host);
    let pfx = target.prefix();
    let pos_key = target.pos_key();

    let pos_row = h_flex()
        .flex_row_dir(cx)
        .gap_2()
        .items_center()
        .child(render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: pos_key,
                kind: StepperValueKind::LengthPt {
                    step_pt: default_length_step_pt(st.measurement_system),
                    min_pt: 0.0,
                    max_pt: 1584.0,
                },
                system: st.measurement_system,
                width_px: 156.0,
                cat,
            },
            cx,
        ))
        .into_any_element();
    body.push(form_row(
        cat.translate("dialogs.paragraph.tabPosition"),
        pos_row,
        cx,
    ));

    let aligns = [
        (
            "al-left",
            "left",
            cat.translate("dialogs.paragraph.tabAlignLeft"),
        ),
        (
            "al-center",
            "center",
            cat.translate("dialogs.paragraph.tabAlignCenter"),
        ),
        (
            "al-right",
            "right",
            cat.translate("dialogs.paragraph.tabAlignRight"),
        ),
        (
            "al-decimal",
            "decimal",
            cat.translate("dialogs.paragraph.tabAlignDecimal"),
        ),
        (
            "al-bar",
            "bar",
            cat.translate("dialogs.paragraph.tabAlignBar"),
        ),
    ];
    let mut align_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (suffix, val, label) in aligns {
        let w = weak.clone();
        align_row = align_row.child(
            icon_only_option_pill(
                SharedString::from(format!("{pfx}-{suffix}")),
                horizontal_align_icon(val),
                label,
                st.alignment == val,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    target.update_tabs(view, |t| t.alignment = val.to_owned());
                    cx.notify();
                });
            }),
        );
    }
    body.push(form_row(
        cat.translate("dialogs.paragraph.tabAlignment"),
        align_row,
        cx,
    ));

    let leaders = [
        (
            "ld-none",
            "none",
            cat.translate("dialogs.paragraph.tabNone"),
        ),
        (
            "ld-dot",
            "dot",
            cat.translate("dialogs.paragraph.tabLeaderDot"),
        ),
        (
            "ld-hyphen",
            "hyphen",
            cat.translate("dialogs.paragraph.tabLeaderHyphen"),
        ),
        (
            "ld-under",
            "underscore",
            cat.translate("dialogs.paragraph.tabLeaderUnderscore"),
        ),
    ];
    let mut leader_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (suffix, val, label) in leaders {
        let w = weak.clone();
        let id = SharedString::from(format!("{pfx}-{suffix}"));
        let selected = st.leader == val;
        let btn = match tab_leader_stroke_pattern(val) {
            None => icon_only_option_pill(id, IconName::Ban, label, selected, cx),
            Some(pattern) => painted_stroke_option_pill(id, pattern, label, selected, cx),
        };
        leader_row = leader_row.child(btn.on_click(move |_, _, app| {
            let _ = w.update(app, |view, cx| {
                target.update_tabs(view, |t| t.leader = val.to_owned());
                cx.notify();
            });
        }));
    }
    body.push(form_row(
        cat.translate("dialogs.paragraph.tabLeader"),
        leader_row,
        cx,
    ));

    let w_set = weak.clone();
    let w_rm = weak.clone();
    let w_clr = weak.clone();
    let stop_actions = h_flex()
        .flex_row_dir(cx)
        .gap_2()
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-set-btn")),
                IconName::Plus,
                cat.translate("dialogs.paragraph.tabAdd"),
                false,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_set.update(app, |view, cx| {
                    let c = rocx_i18n::catalog(view.state.session.locale());
                    let mut next_pos: Option<String> = None;
                    let mut err_out: Option<String> = None;
                    target.update_tabs(view, |t| match t.set_or_add_stop(c) {
                        Ok(()) => next_pos = Some(t.position_pt_text.clone()),
                        Err(err) => err_out = Some(err),
                    });
                    if let Some(pos_text) = next_pos {
                        view.dialog_host
                            .set_input_text(pos_key, &pos_text, window, cx);
                    } else if let Some(err) = err_out {
                        view.dialog_host.paragraph.validation_error = Some(err);
                    }
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-rm-btn")),
                IconName::Trash,
                cat.translate("dialogs.paragraph.tabRemove"),
                false,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_rm.update(app, |view, cx| {
                    target.update_tabs(view, TabsDialogState::remove_selected);
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                SharedString::from(format!("{pfx}-clear-btn")),
                IconName::Eraser,
                cat.translate("dialogs.paragraph.tabClearAll"),
                false,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_clr.update(app, |view, cx| {
                    target.update_tabs(view, TabsDialogState::clear_all);
                    cx.notify();
                });
            }),
        )
        .into_any_element();
    body.push(stop_actions);
    body.push(build_paragraph_tabs_list_section(target, st, weak, cat, cx));
}

pub(in super::super) fn build_borders_shading_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.borders;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    let mut form_items = Vec::new();
    build_borders_editor_fields(
        BordersEditorTarget::BordersDialog,
        ws,
        weak.clone(),
        cat,
        cx,
        &mut form_items,
    );
    form_items.push(render_borders_live_preview(st, cat, cx));
    body.push(scrollable_dialog_body("borders-body-scroll", form_items));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.borders.validate_and_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.borders.validation_error = Some(err);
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

pub(super) fn build_borders_editor_fields(
    target: BordersEditorTarget,
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let host = &ws.dialog_host;
    let st = target.state(host);
    let pfx = target.prefix();
    let (width_key, color_key, shading_key) = target.keys();

    let edge_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .child(build_border_edge_toggles(target, st, weak.clone(), cat, cx))
        .into_any_element();
    body.push(form_row(
        cat.translate("tableDialog.borderScope"),
        edge_row,
        cx,
    ));

    let st_row = render_border_style_pills(
        &format!("{pfx}-st"),
        &st.border_style,
        move |val, view, _| {
            target.update_borders(view, |b| b.border_style = val.to_owned());
        },
        cat,
        cx,
        &weak,
    );
    body.push(form_row(
        cat.translate("table.borders.styleAriaLabel"),
        st_row,
        cx,
    ));

    let w_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .items_center()
        .child(render_border_width_preset_dropdown(
            SharedString::from(format!("{pfx}-w-dd")),
            st.width_eighths_pt,
            move |eighths, view, window, cx| {
                target.update_borders(view, |b| b.width_eighths_pt = eighths);
                let formatted = format_length(f64::from(eighths) / 8.0, LengthUnit::Pt);
                view.dialog_host
                    .set_input_text(width_key, &formatted, window, cx);
            },
            cat,
            cx,
            weak.clone(),
        ))
        .child(render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: width_key,
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 0.25,
                    min_pt: 0.25,
                    max_pt: 12.0,
                },
                system: ws.state.measurement_system,
                width_px: 136.0,
                cat,
            },
            cx,
        ))
        .into_any_element();
    body.push(form_row(cat.translate("table.borderWidth"), w_row, cx));

    let w_b_col_sel = weak.clone();
    let w_b_col_more = weak.clone();
    let cur_b_col = st.color_hex.clone();
    let c1 = form_row(
        cat.translate("table.borderColor"),
        h_flex()
            .flex_row_dir(cx)
            .gap_1p5()
            .items_center()
            .child(render_dialog_color_selector(
                target.color_selector_id(),
                &st.color_hex,
                text_color_swatches(),
                cat,
                move |hex, window, app| {
                    let _ = w_b_col_sel.update(app, |view, cx| {
                        target.update_borders(view, |b| b.color_hex = hex.clone());
                        view.dialog_host.set_input_text(color_key, &hex, window, cx);
                        cx.notify();
                    });
                },
                move |window, app| {
                    let initial = cur_b_col.clone();
                    let _ = w_b_col_more.update(app, |view, cx| {
                        let ret = target.return_dialog();
                        view.dialog_host.pending_preserve_dialog = Some(ret);
                        view.open_color_picker_dialog(
                            ColorPickerTarget::DialogField {
                                return_dialog: ret,
                                field_key: color_key,
                            },
                            Some(initial),
                            window,
                            cx,
                        );
                    });
                },
                cx,
            ))
            .child(input_control(host, color_key, 98.0))
            .into_any_element(),
        cx,
    );
    let w_b_shd_sel = weak.clone();
    let w_b_shd_more = weak;
    let cur_b_shd = st.shading_fill_hex.clone();
    let c2 = form_row(
        cat.translate("desktop.paragraphShading"),
        h_flex()
            .flex_row_dir(cx)
            .gap_1p5()
            .items_center()
            .child(render_dialog_color_selector(
                target.shading_selector_id(),
                &st.shading_fill_hex,
                shading_color_swatches(),
                cat,
                move |hex, window, app| {
                    let _ = w_b_shd_sel.update(app, |view, cx| {
                        target.update_borders(view, |b| b.shading_fill_hex = hex.clone());
                        view.dialog_host
                            .set_input_text(shading_key, &hex, window, cx);
                        cx.notify();
                    });
                },
                move |window, app| {
                    let initial = cur_b_shd.clone();
                    let _ = w_b_shd_more.update(app, |view, cx| {
                        let ret = target.return_dialog();
                        view.dialog_host.pending_preserve_dialog = Some(ret);
                        view.open_color_picker_dialog(
                            ColorPickerTarget::DialogField {
                                return_dialog: ret,
                                field_key: shading_key,
                            },
                            Some(initial),
                            window,
                            cx,
                        );
                    });
                },
                cx,
            ))
            .child(input_control(host, shading_key, 98.0))
            .into_any_element(),
        cx,
    );
    body.push(c1);
    body.push(c2);
}

pub(super) fn build_border_edge_toggles(
    target: BordersEditorTarget,
    st: &BordersShadingDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w1 = weak.clone();
    let w2 = weak.clone();
    let w3 = weak.clone();
    let w4 = weak;
    let pfx = target.prefix();
    h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .child(crate::ui::slot_widgets::paint_border_target_icon(
                    crate::ui::slot_widgets::BorderTargetIcon::Top,
                    cx.theme().foreground,
                    cx.theme().muted_foreground,
                ))
                .child(render_checkbox_line(
                    SharedString::from(format!("{pfx}-top")),
                    cat.translate("dialogs.pageSetup.top"),
                    st.top,
                    move |v, _, app| {
                        let _ = w1.update(app, |view, cx| {
                            target.update_borders(view, |b| b.top = *v);
                            cx.notify();
                        });
                    },
                )),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .child(crate::ui::slot_widgets::paint_border_target_icon(
                    crate::ui::slot_widgets::BorderTargetIcon::Bottom,
                    cx.theme().foreground,
                    cx.theme().muted_foreground,
                ))
                .child(render_checkbox_line(
                    SharedString::from(format!("{pfx}-bot")),
                    cat.translate("dialogs.pageSetup.bottom"),
                    st.bottom,
                    move |v, _, app| {
                        let _ = w2.update(app, |view, cx| {
                            target.update_borders(view, |b| b.bottom = *v);
                            cx.notify();
                        });
                    },
                )),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .child(crate::ui::slot_widgets::paint_border_target_icon(
                    crate::ui::slot_widgets::BorderTargetIcon::Left,
                    cx.theme().foreground,
                    cx.theme().muted_foreground,
                ))
                .child(render_checkbox_line(
                    SharedString::from(format!("{pfx}-left")),
                    cat.translate("dialogs.pageSetup.left"),
                    st.left,
                    move |v, _, app| {
                        let _ = w3.update(app, |view, cx| {
                            target.update_borders(view, |b| b.left = *v);
                            cx.notify();
                        });
                    },
                )),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .child(crate::ui::slot_widgets::paint_border_target_icon(
                    crate::ui::slot_widgets::BorderTargetIcon::Right,
                    cx.theme().foreground,
                    cx.theme().muted_foreground,
                ))
                .child(render_checkbox_line(
                    SharedString::from(format!("{pfx}-right")),
                    cat.translate("dialogs.pageSetup.right"),
                    st.right,
                    move |v, _, app| {
                        let _ = w4.update(app, |view, cx| {
                            target.update_borders(view, |b| b.right = *v);
                            cx.notify();
                        });
                    },
                )),
        )
        .into_any_element()
}

pub(crate) fn orientation_icon(orientation: &str) -> IconName {
    if orientation == "landscape" {
        IconName::RectangleHorizontal
    } else {
        IconName::RectangleVertical
    }
}

pub(super) fn strip_trailing_paren_dimensions(label: &str) -> &str {
    let trimmed = label.trim();
    if let Some(stripped) = trimmed.strip_suffix(')')
        && let Some(idx) = stripped.rfind('(')
    {
        return stripped[..idx].trim_end();
    }
    if let Some(stripped) = trimmed.strip_suffix('）')
        && let Some(idx) = stripped.rfind('（')
    {
        return stripped[..idx].trim_end();
    }
    trimmed
}

pub(crate) fn paper_format_option_label(
    spec: &PaperFormatSpec,
    unit: LengthUnit,
    cat: &Catalog,
) -> String {
    let key = format!("dialogs.pageSetup.pageSizes.{}", spec.id);
    let translated = cat.translate(&key);
    let base_name = strip_trailing_paren_dimensions(&translated);
    let w_str = format_length(f64::from(spec.width_twips) / TWIPS_PER_PT, unit);
    let h_str = format_length(f64::from(spec.height_twips) / TWIPS_PER_PT, unit);
    format!("{base_name} ({w_str} × {h_str})")
}

pub(crate) fn paper_format_dropdown_options(
    st: &PageSetupDialogState,
    cat: &Catalog,
) -> (Vec<&'static str>, Vec<String>, usize) {
    let unit = st.unit();
    let mut ids = Vec::with_capacity(PAPER_FORMATS.len() + 1);
    let mut labels = Vec::with_capacity(PAPER_FORMATS.len() + 1);
    for spec in PAPER_FORMATS {
        ids.push(spec.id);
        labels.push(paper_format_option_label(spec, unit, cat));
    }
    ids.push("custom");
    labels.push(cat.translate("dialogs.pageSetup.custom"));
    let selected_idx = ids
        .iter()
        .position(|id| *id == st.preset.as_str())
        .unwrap_or_else(|| ids.len().saturating_sub(1));
    (ids, labels, selected_idx)
}

pub(super) fn orientation_radio_option(
    id: &'static str,
    orientation: &str,
    label: String,
    cx: &App,
) -> Radio {
    Radio::new(id).accessibility_label(label.clone()).child(
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .gap_1p5()
            .line_height(gpui_kit::relative(1.4))
            .child(lucide_15_icon(orientation_icon(orientation)))
            .child(label),
    )
}
