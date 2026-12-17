use super::*;

pub(super) fn build_insert_shape_color_row(
    st: &InsertShapeDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_1p5()
        .items_center();
    for swatch in SHAPE_PRESET_COLOR_SWATCHES {
        let is_active = is_shape_color_preset_active(st, swatch);
        let w = weak.clone();
        let fill_hex = swatch.fill_hex.map(str::to_owned);
        let stroke_hex = swatch.stroke_hex.map(str::to_owned);
        let fill_rgb =
            crate::ui::slot_widgets::parse_rgb_hex_u24(swatch.fill_hex.unwrap_or("FFFFFF"));
        let border_rgb =
            crate::ui::slot_widgets::parse_rgb_hex_u24(swatch.stroke_hex.unwrap_or("2F5597"));
        let check_rgb = swatch_checkmark_rgb(fill_rgb);
        let id = SharedString::from(format!("ins-shp-sw-{}", swatch.id));
        row = row.child(
            div()
                .id(id)
                .w(px(26.0))
                .h(px(22.0))
                .flex()
                .items_center()
                .justify_center()
                .rounded_sm()
                .border_2()
                .border_color(if is_active {
                    cx.theme().primary
                } else {
                    gpui_kit::rgb(border_rgb).into()
                })
                .bg(gpui_kit::rgb(fill_rgb))
                .cursor_pointer()
                .when(is_active, |el| {
                    el.child(
                        lucide_15_icon(IconName::Check)
                            .size(px(14.0))
                            .text_color(gpui_kit::rgb(check_rgb)),
                    )
                })
                .on_click(move |_, _, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.insert_shape.fill_hex = fill_hex.clone();
                        view.dialog_host.insert_shape.stroke_hex = stroke_hex.clone();
                        view.dialog_host.insert_shape.validation_error = None;
                        cx.notify();
                    });
                }),
        );
    }
    let w_nofill = weak.clone();
    row = row.child(
        option_pill(
            "ins-shp-no-fill",
            cat.translate("shape.pane.noFill"),
            st.fill_hex.is_none(),
            cx,
        )
        .on_click(move |_, _, app| {
            let _ = w_nofill.update(app, |view, cx| {
                view.dialog_host.insert_shape.fill_hex = None;
                cx.notify();
            });
        }),
    );
    let w_nostroke = weak;
    row = row.child(
        option_pill(
            "ins-shp-no-stroke",
            cat.translate("shape.pane.noOutline"),
            st.stroke_hex.is_none(),
            cx,
        )
        .on_click(move |_, _, app| {
            let _ = w_nostroke.update(app, |view, cx| {
                view.dialog_host.insert_shape.stroke_hex = None;
                cx.notify();
            });
        }),
    );
    form_row(cat.translate("dialogs.insertShape.colorPresets"), row, cx)
}

pub(in super::super) fn build_insert_shape_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.insert_shape;
    let catalog = shape_template_catalog();
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let recent_entries: Vec<&ShapeTemplateEntry> = ws
        .state
        .settings
        .recent_shapes
        .iter()
        .filter_map(|id| catalog.find_by_id(id))
        .collect();
    let has_recent = !recent_entries.is_empty();
    let active_section = match st.active_section {
        InsertShapeSection::Recent if !has_recent => {
            InsertShapeSection::Category(ShapeTemplateCategory::Lines)
        }
        other => other,
    };

    let mut sections: Vec<(InsertShapeSection, &'static str, String)> = Vec::new();
    if has_recent {
        sections.push((
            InsertShapeSection::Recent,
            "ins-shp-nav-recent",
            cat.translate("dialogs.insertShape.catRecent"),
        ));
    }
    for cat_kind in ShapeTemplateCategory::ALL {
        sections.push((
            InsertShapeSection::Category(cat_kind),
            cat_kind.label_key(),
            cat.translate(cat_kind.label_key()),
        ));
    }

    let mut nav_rail = v_flex().w(px(176.0)).flex_shrink_0().gap_0p5().pr_2();
    for (section, id_key, label) in &sections {
        let sec = *section;
        let selected = active_section == sec;
        let w = weak.clone();
        let btn = Button::new(SharedString::from(format!("ins-shp-sec-{id_key}")))
            .small()
            .h(px(26.0))
            .w_full()
            .justify_start()
            .label(label.clone());
        let btn = if selected { btn.primary() } else { btn.ghost() };
        nav_rail = nav_rail.child(btn.on_click(move |_, _, app| {
            let _ = w.update(app, |view, cx| {
                view.dialog_host.insert_shape.active_section = sec;
                cx.notify();
            });
        }));
    }

    let (active_heading, tile_grid) = match active_section {
        InsertShapeSection::Recent => (
            cat.translate("dialogs.insertShape.catRecent"),
            build_insert_shape_tile_grid(
                "ins-shp-rec-",
                recent_entries,
                &st.template_id,
                weak.clone(),
                cat,
                cx,
            ),
        ),
        InsertShapeSection::Category(cat_kind) => (
            cat.translate(cat_kind.label_key()),
            build_insert_shape_tile_grid(
                "ins-shp-",
                catalog.by_category(cat_kind),
                &st.template_id,
                weak.clone(),
                cat,
                cx,
            ),
        ),
    };

    let right_panel = v_flex()
        .flex_1()
        .min_w_0()
        .border_l_1()
        .border_color(cx.theme().border)
        .pl_3()
        .gap_2()
        .child(section_heading(active_heading, cx))
        .child(tile_grid);

    body.push(
        h_flex()
            .flex_row_dir(cx)
            .w_full()
            .min_w_0()
            .items_start()
            .child(nav_rail)
            .child(right_panel)
            .into_any_element(),
    );
    body.push(build_insert_shape_color_row(st, weak.clone(), cat, cx));

    let w_tb = weak.clone();
    body.push(render_checkbox_line(
        "ins-shp-textbox",
        cat.translate("insert.textBox"),
        st.is_textbox,
        move |checked, _, app| {
            let _ = w_tb.update(app, |view, cx| {
                view.dialog_host.insert_shape.is_textbox = *checked;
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
                match view.dialog_host.insert_shape.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.insert_shape.validation_error = Some(err);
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

pub(super) fn build_shape_preset_switcher_row(
    st: &ShapePropertiesDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1();
    let mut seen_presets = BTreeSet::new();
    for entry in shape_template_catalog().entries() {
        if entry.is_textbox {
            continue;
        }
        let Some(preset) = entry.preset_kind() else {
            continue;
        };
        if !seen_presets.insert(preset) {
            continue;
        }
        let w = weak.clone();
        let id = SharedString::from(format!("shp-prst-{}", preset.as_prst_str()));
        row = row.child(render_shape_tile_button(
            id,
            entry,
            cat.translate(&entry.label_key),
            st.preset == preset,
            26.0,
            cx,
            move |_, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.shape_properties.preset = preset;
                    view.dialog_host.shape_properties.validation_error = None;
                    cx.notify();
                });
            },
        ));
    }
    let scroll_canvas = div()
        .w_full()
        .h(px(76.0))
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .bg(cx.theme().background)
        .overflow_hidden()
        .child(
            div()
                .id("shp-prst-scroll")
                .size_full()
                .p_1()
                .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
                .overflow_y_scrollbar()
                .child(row),
        );
    form_row(
        cat.translate("dialogs.insertShape.preset"),
        scroll_canvas,
        cx,
    )
}

pub(super) fn render_shape_color_row(
    spec: ShapeColorRowSpec<'_>,
    host: &super::super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_toggle = weak.clone();
    let w_sel = weak.clone();
    let w_more = weak.clone();
    let set_toggle = spec.set_toggle;
    let set_hex = spec.set_hex;
    let field_key = spec.field_key;
    let cur_hex = spec.current_hex.to_owned();
    let cb = render_checkbox_line(
        spec.checkbox_id,
        spec.checkbox_label,
        spec.checked,
        move |checked, _, app| {
            let _ = w_toggle.update(app, |view, cx| {
                set_toggle(&mut view.dialog_host.shape_properties, *checked);
                view.dialog_host.shape_properties.validation_error = None;
                cx.notify();
            });
        },
    );
    let selector = render_dialog_color_selector(
        spec.selector_id,
        spec.current_hex,
        text_color_swatches(),
        cat,
        move |hex, window, app| {
            let _ = w_sel.update(app, |view, cx| {
                set_toggle(&mut view.dialog_host.shape_properties, false);
                set_hex(&mut view.dialog_host.shape_properties, hex.clone());
                view.dialog_host.set_input_text(field_key, &hex, window, cx);
                view.dialog_host.shape_properties.validation_error = None;
                cx.notify();
            });
        },
        move |window, app| {
            let initial = cur_hex.clone();
            let _ = w_more.update(app, |view, cx| {
                view.dialog_host.pending_preserve_dialog = Some(ActiveDialog::ShapeProperties);
                view.open_color_picker_dialog(
                    ColorPickerTarget::DialogField {
                        return_dialog: ActiveDialog::ShapeProperties,
                        field_key,
                    },
                    Some(initial),
                    window,
                    cx,
                );
            });
        },
        cx,
    );
    form_row(
        spec.row_label,
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_2()
            .items_center()
            .child(cb)
            .child(selector)
            .child(input_control_disabled(host, field_key, 90.0, spec.checked))
            .into_any_element(),
        cx,
    )
}

pub(super) fn build_shape_color_pickers(
    st: &ShapePropertiesDialogState,
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let fill_row = render_shape_color_row(
        ShapeColorRowSpec {
            selector_id: "shp-fill-color-sel",
            checkbox_id: "shp-no-fill",
            checkbox_label: cat.translate("shape.pane.noFill"),
            checked: st.no_fill,
            current_hex: &st.fill_hex_text,
            field_key: "shape.fill_hex",
            row_label: cat.translate("shape.pane.fillColor"),
            set_toggle: |s, val| s.no_fill = val,
            set_hex: |s, hex| s.fill_hex_text = hex,
        },
        host,
        &weak,
        cat,
        cx,
    );
    let stroke_row = render_shape_color_row(
        ShapeColorRowSpec {
            selector_id: "shp-stroke-color-sel",
            checkbox_id: "shp-no-stroke",
            checkbox_label: cat.translate("shape.pane.noOutline"),
            checked: st.no_stroke,
            current_hex: &st.stroke_hex_text,
            field_key: "shape.stroke_hex",
            row_label: cat.translate("shape.pane.outlineColor"),
            set_toggle: |s, val| s.no_stroke = val,
            set_hex: |s, hex| s.stroke_hex_text = hex,
        },
        host,
        &weak,
        cat,
        cx,
    );
    v_flex()
        .gap_2()
        .child(fill_row)
        .child(stroke_row)
        .into_any_element()
}

pub(super) fn build_shape_stroke_dash_row(
    st: &ShapePropertiesDialogState,
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let dashes = [
        (
            ShapeStrokeDash::Solid,
            cat.translate("shape.pane.dashes.solid"),
        ),
        (
            ShapeStrokeDash::Dash,
            cat.translate("shape.pane.dashes.dash"),
        ),
        (ShapeStrokeDash::Dot, cat.translate("shape.pane.dashes.dot")),
        (
            ShapeStrokeDash::DashDot,
            cat.translate("shape.pane.dashes.dashDot"),
        ),
    ];
    let mut dash_pills = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (dash, label) in dashes {
        let w = weak.clone();
        let selected = st.stroke_dash == dash;
        let id = SharedString::from(format!("shp-dash-{}", dash.as_prst_str()));
        dash_pills = dash_pills.child(
            painted_stroke_option_pill(id, shape_dash_stroke_pattern(dash), label, selected, cx)
                .on_click(move |_, _, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.shape_properties.stroke_dash = dash;
                        view.dialog_host.shape_properties.validation_error = None;
                        cx.notify();
                    });
                }),
        );
    }
    let width_control = render_numeric_stepper(
        host,
        weak,
        NumericStepperConfig {
            key: "shape.stroke_width",
            kind: StepperValueKind::LengthInUnit {
                unit: LengthUnit::Pt,
                step_pt: 0.25,
                min_pt: 0.0,
                max_pt: 72.0,
            },
            system: MeasurementSystem::Metric,
            width_px: 132.0,
            cat,
        },
        cx,
    );
    form_grid_pair(
        form_row(cat.translate("shape.pane.width"), width_control, cx),
        form_row(cat.translate("shape.pane.dash"), dash_pills, cx),
        cx,
    )
}

pub(super) fn build_shape_margins_grid(
    host: &super::super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let make_margin = |label_key: &'static str, key: &'static str| {
        form_row(
            cat.translate(label_key),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key,
                    kind: StepperValueKind::LengthInUnit {
                        unit: LengthUnit::Pt,
                        step_pt: 1.0,
                        min_pt: 0.0,
                        max_pt: 360.0,
                    },
                    system: MeasurementSystem::Metric,
                    width_px: 120.0,
                    cat,
                },
                cx,
            ),
            cx,
        )
    };
    v_flex()
        .gap_1p5()
        .child(section_heading(
            cat.translate("dialogs.shapeProperties.internalMargins"),
            cx,
        ))
        .child(form_grid_pair(
            make_margin("dialogs.pageSetup.left", "shape.margin_l"),
            make_margin("dialogs.pageSetup.right", "shape.margin_r"),
            cx,
        ))
        .child(form_grid_pair(
            make_margin("dialogs.pageSetup.top", "shape.margin_t"),
            make_margin("dialogs.pageSetup.bottom", "shape.margin_b"),
            cx,
        ))
        .into_any_element()
}

pub(super) fn build_shape_linking_section(
    st: &ShapePropertiesDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let status_text = match (st.linked_txbx_id, st.linked_txbx_seq) {
        (Some(id), seq) => fmt_key(
            cat,
            "dialogs.shapeProperties.chainLinked",
            &[
                ("id", &id.to_string()),
                ("seq", &seq.unwrap_or(0).to_string()),
            ],
        ),
        (None, _) => cat.translate("dialogs.shapeProperties.chainStandalone"),
    };
    let mut section = v_flex()
        .gap_1p5()
        .child(section_heading(
            cat.translate("dialogs.shapeProperties.linkTarget"),
            cx,
        ))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(status_text),
        );
    if st.linked_txbx_id.is_some() {
        let w_un = weak.clone();
        section = section.child(render_checkbox_line(
            "shp-unlink-cb",
            cat.translate("dialogs.shapeProperties.unlink"),
            st.unlink_requested,
            move |checked, _, app| {
                let _ = w_un.update(app, |view, cx| {
                    view.dialog_host.shape_properties.unlink_requested = *checked;
                    if *checked {
                        view.dialog_host.shape_properties.selected_link_target_id = None;
                    }
                    cx.notify();
                });
            },
        ));
    }
    if st.available_link_targets.is_empty() {
        section = section.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.shapeProperties.noTargets")),
        );
    } else {
        let mut labels = Vec::with_capacity(1 + st.available_link_targets.len());
        labels.push(cat.translate("dialogs.paragraph.specialNone"));
        let target_ids: Vec<u64> = st
            .available_link_targets
            .iter()
            .map(|(id, _)| *id)
            .collect();
        for (_, label) in &st.available_link_targets {
            labels.push(label.clone());
        }
        let selected_idx = st
            .selected_link_target_id
            .and_then(|tid| target_ids.iter().position(|id| *id == tid))
            .map_or(0, |pos| pos + 1);
        let w = weak;
        section = section.child(render_dropdown_index_selector(
            "shp-link-tgt-dd",
            &labels,
            Some(selected_idx),
            220.0,
            move |idx, _, app| {
                let next_tid = idx
                    .checked_sub(1)
                    .and_then(|pos| target_ids.get(pos).copied());
                let _ = w.update(app, |view, cx| {
                    match next_tid {
                        None => {
                            view.dialog_host.shape_properties.selected_link_target_id = None;
                            if view.dialog_host.shape_properties.linked_txbx_id.is_some() {
                                view.dialog_host.shape_properties.unlink_requested = true;
                            }
                        }
                        Some(tid) => {
                            view.dialog_host.shape_properties.selected_link_target_id = Some(tid);
                            view.dialog_host.shape_properties.unlink_requested = false;
                        }
                    }
                    cx.notify();
                });
            },
            cx,
        ));
    }
    section.into_any_element()
}

pub(in super::super) fn build_shape_properties_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.shape_properties;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let mut content = v_flex()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .min_w_0()
        .overflow_y_scrollbar()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .pb_2()
        .gap_1p5();
    content = content
        .child(build_shape_preset_switcher_row(st, weak.clone(), cat, cx))
        .child(build_shape_color_pickers(st, host, weak.clone(), cat, cx))
        .child(build_shape_stroke_dash_row(st, host, weak.clone(), cat, cx))
        .child(form_row(
            cat.translate("dialogs.shapeProperties.bodyText"),
            input_control(host, "shape.body_text", 340.0),
            cx,
        ));
    if st.linked_txbx_seq.unwrap_or(0) > 0
        && let Some(chain_id) = st.linked_txbx_id
    {
        content = content.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(fmt_key(
                    cat,
                    "dialogs.shapeProperties.chainBodyHint",
                    &[("id", &chain_id.to_string())],
                )),
        );
    }

    let valigns = [
        (ShapeVerticalAnchor::Top, cat.translate("tableAdvanced.top")),
        (
            ShapeVerticalAnchor::Center,
            cat.translate("tableAdvanced.middle"),
        ),
        (
            ShapeVerticalAnchor::Bottom,
            cat.translate("tableAdvanced.bottom"),
        ),
    ];
    let mut va_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (anchor, label) in valigns {
        let w = weak.clone();
        let id = SharedString::from(format!("shp-va-{}", anchor.as_wml_str()));
        va_row = va_row.child(
            icon_only_option_pill(
                id,
                vertical_align_icon(anchor.as_wml_str()),
                label,
                st.vertical_anchor == anchor,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.shape_properties.vertical_anchor = anchor;
                    cx.notify();
                });
            }),
        );
    }
    content = content
        .child(form_row(
            cat.translate("tableAdvanced.verticalAlignment"),
            va_row,
            cx,
        ))
        .child(build_shape_margins_grid(host, weak.clone(), cat, cx))
        .child(build_shape_linking_section(st, weak.clone(), cat, cx));
    body.push(content.into_any_element());

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.shape_properties.validate_and_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.shape_properties.validation_error = Some(err);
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
