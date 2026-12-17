use super::*;

pub(super) fn render_convert_separator_pills(
    st: &ConvertTextTableDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let options = [
        (
            ConvertSeparatorKind::Paragraph,
            cat.translate("dialogs.convertTextTable.paragraph"),
        ),
        (
            ConvertSeparatorKind::Tab,
            cat.translate("dialogs.convertTextTable.tab"),
        ),
        (
            ConvertSeparatorKind::Comma,
            cat.translate("dialogs.convertTextTable.comma"),
        ),
        (
            ConvertSeparatorKind::Other,
            cat.translate("dialogs.convertTextTable.customChar"),
        ),
    ];
    render_radio_selector(
        "ctt-sep-radio",
        &options,
        st.separator_kind,
        true,
        move |next_kind, window, app| {
            let _ = weak.update(app, |view, cx| {
                let ctt = &mut view.dialog_host.convert_text_table;
                ctt.separator_kind = next_kind;
                ctt.validation_error = None;
                if !ctt.table_to_text {
                    ctt.sync_auto_columns_and_preview();
                    let col_str = ctt.column_count_text.clone();
                    view.dialog_host
                        .set_input_text("table.convert_cols", &col_str, window, cx);
                }
                cx.notify();
            });
        },
        cx,
    )
}

pub(in super::super) fn build_convert_text_table_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.convert_text_table;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let custom_input = input_control_disabled(
        host,
        "table.convert_custom_sep",
        72.0,
        st.separator_kind != ConvertSeparatorKind::Other,
    );
    let sep_controls = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(render_convert_separator_pills(st, weak.clone(), cat, cx))
        .child(custom_input)
        .into_any_element();
    body.push(form_row(
        cat.translate("dialogs.convertTextTable.separateBy"),
        sep_controls,
        cx,
    ));

    if !st.table_to_text {
        body.push(form_row(
            cat.translate("dialogs.convertTextTable.colCount"),
            super::super::steppers_previews::wrap_numeric_input_with_scroll(
                weak.clone(),
                host,
                "table.convert_cols",
                Some(96.0),
                StepperValueKind::Integer {
                    step: 1,
                    min: 1,
                    max: 63,
                },
                MeasurementSystem::Metric,
            ),
            cx,
        ));
        let rows_s = st.detected_rows.to_string();
        let cols_s = st.detected_cols.to_string();
        let preview_text = cat
            .format(
                "dialogs.convertTextTable.preview",
                &[("rows", &rows_s), ("cols", &cols_s)],
            )
            .unwrap_or_else(|_| format!("{rows_s} × {cols_s}"));
        body.push(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .p_2p5()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().muted.opacity(0.25))
                .child(lucide_15_icon(IconName::Table).text_color(cx.theme().primary))
                .child(div().text_xs().child(preview_text))
                .into_any_element(),
        );
    }

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.convert_text_table.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.convert_text_table.validation_error = Some(err);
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

#[must_use]
pub(crate) const fn image_dialog_visible_tabs(is_shape: bool) -> &'static [ImageDialogTab] {
    if is_shape {
        &[ImageDialogTab::SizeAndWrap]
    } else {
        &[
            ImageDialogTab::SizeAndWrap,
            ImageDialogTab::Crop,
            ImageDialogTab::Metadata,
        ]
    }
}

pub(in super::super) fn build_image_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.image;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let visible_tabs = image_dialog_visible_tabs(st.is_shape);
    let active_tab = if visible_tabs.contains(&st.tab) {
        st.tab
    } else {
        ImageDialogTab::SizeAndWrap
    };
    if visible_tabs.len() > 1 {
        let selected_idx = visible_tabs
            .iter()
            .position(|t| *t == active_tab)
            .unwrap_or(0);
        let tab_items: Vec<Tab> = visible_tabs
            .iter()
            .map(|&tab| {
                let label_key = match tab {
                    ImageDialogTab::SizeAndWrap => "image.sizeAndWrap",
                    ImageDialogTab::Crop => "image.cropSection",
                    ImageDialogTab::Metadata => "dialogs.imageProperties.altText",
                };
                Tab::new().label(cat.translate(label_key))
            })
            .collect();
        let w = weak.clone();
        let tabs_slice = visible_tabs;
        body.push(
            TabBar::new("img-prop-tabs")
                .underline()
                .selected_index(selected_idx)
                .children(tab_items)
                .on_click(move |ix, _, app| {
                    if let Some(&tab) = tabs_slice.get(*ix) {
                        let _ = w.update(app, |view, cx| {
                            view.dialog_host.image.tab = tab;
                            cx.notify();
                        });
                    }
                })
                .into_any_element(),
        );
    }

    let mut tab_body = Vec::new();
    match active_tab {
        ImageDialogTab::SizeAndWrap => {
            build_image_size_wrap_section(st, host, weak.clone(), cat, cx, &mut tab_body)
        }
        ImageDialogTab::Crop => {
            build_image_crop_section(host, weak.clone(), cat, cx, &mut tab_body)
        }
        ImageDialogTab::Metadata => {
            build_image_metadata_section(host, weak.clone(), cat, cx, &mut tab_body)
        }
    }
    body.push(scrollable_tab_panel("image-tab-scroll", tab_body));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.image.validate_and_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.image.validation_error = Some(err);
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

pub(super) fn build_compress_preset_row(
    st: &CompressImageDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let presets = [
        (
            ImageCompressionPreset::Print220,
            cat.translate("dialogs.compressImage.print220"),
        ),
        (
            ImageCompressionPreset::Web150,
            cat.translate("dialogs.compressImage.web150"),
        ),
        (
            ImageCompressionPreset::Email96,
            cat.translate("dialogs.compressImage.email96"),
        ),
        (
            ImageCompressionPreset::Custom,
            cat.translate("dialogs.compressImage.customPpi"),
        ),
    ];
    let radio = render_radio_selector(
        "cmp-preset-radio",
        &presets,
        st.preset,
        true,
        move |preset_val, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.compress_image.preset = preset_val;
                view.dialog_host.compress_image.validation_error = None;
                view.dialog_host
                    .compress_image
                    .refresh_preview(&view.state.session);
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.compressImage.preset"), radio, cx)
}

pub(super) fn build_compress_format_row(
    st: &CompressImageDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let formats = [
        (
            ImageCompressionFormat::Auto,
            cat.translate("dialogs.compressImage.formatAuto"),
        ),
        (ImageCompressionFormat::Jpeg, "JPEG".to_owned()),
        (ImageCompressionFormat::Png, "PNG".to_owned()),
        (ImageCompressionFormat::Jxl, "JPEG XL".to_owned()),
    ];
    let dd = render_dropdown_selector(
        "cmp-fmt-dd",
        &formats,
        st.format,
        180.0,
        move |fmt_val, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.compress_image.format = fmt_val;
                view.dialog_host.compress_image.validation_error = None;
                view.dialog_host
                    .compress_image
                    .refresh_preview(&view.state.session);
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.compressImage.format"), dd, cx)
}

pub(super) fn build_compress_jxl_rate_row(
    st: &CompressImageDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let rates = [
        (55u8, cat.translate("dialogs.compressImage.rateCompact")),
        (75, cat.translate("dialogs.compressImage.rateBalanced")),
        (90, cat.translate("dialogs.compressImage.rateHigh")),
        (100, cat.translate("dialogs.compressImage.rateLossless")),
    ];
    let current = st.jpeg_quality_text.trim().parse::<u8>().unwrap_or(0);
    let (labels, selected_idx) = dropdown_presets_with_custom(
        &rates,
        &current,
        &cat.translate("dialogs.caption.labelOther"),
    );
    let rate_vals: Vec<u8> = rates.iter().map(|(r, _)| *r).collect();
    let dd = render_dropdown_index_selector(
        "cmp-jxl-rate-dd",
        &labels,
        Some(selected_idx),
        180.0,
        move |idx, window, app| {
            if let Some(&rate_val) = rate_vals.get(idx) {
                let _ = weak.update(app, |view, cx| {
                    view.dialog_host.compress_image.apply_jxl_rate(rate_val);
                    view.dialog_host.set_input_text(
                        "compress.quality",
                        &rate_val.to_string(),
                        window,
                        cx,
                    );
                    view.dialog_host
                        .compress_image
                        .refresh_preview(&view.state.session);
                    cx.notify();
                });
            }
        },
        cx,
    );
    form_row(cat.translate("dialogs.compressImage.jxlRate"), dd, cx)
}

pub(in super::super) fn build_compress_image_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.compress_image;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    let mut form_items = Vec::new();

    form_items.push(build_compress_preset_row(st, weak.clone(), cat, cx));
    if st.preset == ImageCompressionPreset::Custom {
        form_items.push(form_row(
            cat.translate("dialogs.compressImage.customPpi"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "compress.custom_ppi",
                    kind: StepperValueKind::Integer {
                        step: 25,
                        min: 1,
                        max: 2400,
                    },
                    system: MeasurementSystem::Metric,
                    width_px: 150.0,
                    cat,
                },
                cx,
            ),
            cx,
        ));
    }

    let quality_label = if st.format == ImageCompressionFormat::Jxl {
        cat.translate("dialogs.compressImage.jxlQuality")
    } else {
        cat.translate("dialogs.compressImage.quality")
    };
    form_items.push(form_grid_pair(
        build_compress_format_row(st, weak.clone(), cat, cx),
        form_row(
            quality_label,
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "compress.quality",
                    kind: StepperValueKind::Integer {
                        step: 5,
                        min: 10,
                        max: 100,
                    },
                    system: MeasurementSystem::Metric,
                    width_px: 140.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));
    if st.format == ImageCompressionFormat::Jxl {
        form_items.push(build_compress_jxl_rate_row(st, weak.clone(), cat, cx));
    }

    let w_scope = weak.clone();
    let scope_cb = render_checkbox_line_disabled(
        "cmp-apply-selected",
        cat.translate("dialogs.compressImage.applySelected"),
        st.apply_only_to_selected,
        !st.has_selected_drawing,
        move |checked, _, app| {
            let _ = w_scope.update(app, |view, cx| {
                view.dialog_host.compress_image.apply_only_to_selected = *checked;
                view.dialog_host.compress_image.validation_error = None;
                view.dialog_host
                    .compress_image
                    .refresh_preview(&view.state.session);
                cx.notify();
            });
        },
    );

    let w_crop = weak.clone();
    let crop_cb = render_checkbox_line(
        "cmp-delete-cropped",
        cat.translate("dialogs.compressImage.deleteCropped"),
        st.delete_cropped_areas,
        move |checked, _, app| {
            let _ = w_crop.update(app, |view, cx| {
                view.dialog_host.compress_image.delete_cropped_areas = *checked;
                view.dialog_host.compress_image.validation_error = None;
                view.dialog_host
                    .compress_image
                    .refresh_preview(&view.state.session);
                cx.notify();
            });
        },
    );
    form_items.push(form_row(
        cat.translate("dialogs.compressImage.scope"),
        v_flex().gap_2().child(scope_cb).child(crop_cb),
        cx,
    ));

    form_items.extend(info_banner(Some(&st.format_preview_banner(cat)), cx));
    body.push(scrollable_dialog_body(
        "compress-image-body-scroll",
        form_items,
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.compress_image.validate_and_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.compress_image.validation_error = Some(err);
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

pub(super) fn push_flat_path_el(builder: &mut PathBuilder, el: kurbo::PathEl, ox: f64, oy: f64) {
    let to_pt = |p: kurbo::Point| point(px((ox + p.x) as f32), px((oy + p.y) as f32));
    match el {
        kurbo::PathEl::MoveTo(p) => builder.move_to(to_pt(p)),
        kurbo::PathEl::LineTo(p) => builder.line_to(to_pt(p)),
        kurbo::PathEl::ClosePath => builder.close(),
        _ => {}
    }
}

pub(super) fn paint_shape_bez_path(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    bez: &kurbo::BezPath,
    fill_color: Option<Hsla>,
    stroke_color: Hsla,
) {
    let pad = 4.0_f64;
    let ox = f64::from(bounds.origin.x) + pad;
    let oy = f64::from(bounds.origin.y) + pad;
    let mut stroke_builder = PathBuilder::stroke(px(1.25));
    let mut fill_builder = fill_color.map(|_| PathBuilder::fill());
    kurbo::flatten(bez, 0.35, |el| {
        push_flat_path_el(&mut stroke_builder, el, ox, oy);
        if let Some(fb) = fill_builder.as_mut() {
            push_flat_path_el(fb, el, ox, oy);
        }
    });
    if let (Some(color), Some(fb)) = (fill_color, fill_builder)
        && let Ok(path) = fb.build()
    {
        window.paint_path(path, color);
    }
    if let Ok(path) = stroke_builder.build() {
        window.paint_path(path, stroke_color);
    }
}

pub(super) fn render_shape_tile_button(
    id: SharedString,
    entry: &ShapeTemplateEntry,
    label: String,
    is_selected: bool,
    tile_size_px: f32,
    cx: &App,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> Button {
    let tile_entry = entry.clone();
    let stroke_color = if is_selected {
        cx.theme().primary_foreground
    } else {
        cx.theme().foreground
    };
    let fill_color = if entry.default_no_fill {
        None
    } else if is_selected {
        Some(cx.theme().primary_foreground.opacity(0.28))
    } else {
        Some(cx.theme().primary.opacity(0.22))
    };
    Button::new(id)
        .w(px(tile_size_px))
        .h(px(tile_size_px))
        .p_0()
        .when(is_selected, |b| b.primary())
        .when(!is_selected, |b| b.outline())
        .tooltip(label)
        .on_click(move |_, window, app| on_click(window, app))
        .child(
            gpui_kit::canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let w = (f64::from(bounds.size.width) - 8.0).max(4.0);
                    let h = (f64::from(bounds.size.height) - 8.0).max(4.0);
                    if let Some(bez) = tile_entry.to_bez_path(w, h) {
                        paint_shape_bez_path(window, bounds, &bez, fill_color, stroke_color);
                    }
                },
            )
            .size_full(),
        )
}

pub(super) fn build_insert_shape_tile_grid<'a>(
    prefix: &str,
    entries: impl IntoIterator<Item = &'a ShapeTemplateEntry>,
    selected_id: &str,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut grid = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for entry in entries {
        let is_selected = selected_id == entry.id;
        let entry_owned = entry.clone();
        let w = weak.clone();
        let id = SharedString::from(format!("{prefix}{}", entry.id));
        grid = grid.child(render_shape_tile_button(
            id,
            entry,
            cat.translate(&entry.label_key),
            is_selected,
            30.0,
            cx,
            move |_, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.insert_shape.select_template(&entry_owned);
                    cx.notify();
                });
            },
        ));
    }
    div()
        .w_full()
        .h(px(268.0))
        .flex_shrink_0()
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .bg(cx.theme().background)
        .overflow_hidden()
        .child(
            div()
                .id("ins-shp-tile-scroll")
                .size_full()
                .p_2()
                .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
                .overflow_y_scrollbar()
                .child(grid),
        )
        .into_any_element()
}

pub(in super::super) fn is_shape_color_preset_active(
    st: &InsertShapeDialogState,
    swatch: &ShapeColorPresetSwatch,
) -> bool {
    st.fill_hex.as_deref() == swatch.fill_hex && st.stroke_hex.as_deref() == swatch.stroke_hex
}

pub(in super::super) const fn swatch_checkmark_rgb(fill_rgb: u32) -> u32 {
    let r = (fill_rgb >> 16) & 0xFF;
    let g = (fill_rgb >> 8) & 0xFF;
    let b = fill_rgb & 0xFF;
    if (299 * r + 587 * g + 114 * b) >= 160_000 {
        0x111827
    } else {
        0xFFFFFF
    }
}
