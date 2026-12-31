use super::*;

pub(super) fn build_color_preview_column(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let st = &ws.dialog_host.color_picker;
    let comparison_block = v_flex()
        .w(px(COLOR_PICKER_SWATCH_BLOCK_WIDTH_PX))
        .flex_shrink_0()
        .gap_1()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .justify_center()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(cat.translate("colorPicker.newColor")),
                )
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .justify_center()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(cat.translate("colorPicker.currentColor")),
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .h(px(39.0))
                .rounded_sm()
                .overflow_hidden()
                .border_1()
                .border_color(cx.theme().border)
                .child(div().flex_1().h_full().bg(rgb(st.selected_u24())))
                .child(div().flex_1().h_full().bg(rgb(st.original_u24()))),
        );

    let hex_block = v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("colorPicker.hex")),
        )
        .child(input_control(
            &ws.dialog_host,
            "cp.hex",
            COLOR_PICKER_HEX_INPUT_WIDTH_PX,
        ));

    v_flex()
        .w(px(COLOR_PICKER_SV_WIDTH_PX))
        .flex_shrink_0()
        .gap_3()
        .child(render_sv_square(st, weak))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .items_end()
                .justify_between()
                .gap_3()
                .child(comparison_block)
                .child(hex_block),
        )
        .into_any_element()
}

pub(super) fn build_channel_sliders_column(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let rgb_section = v_flex()
        .w_full()
        .min_w_0()
        .gap_1p5()
        .child(section_heading(cat.translate("colorPicker.rgbSection"), cx))
        .child(channel_row(
            ChannelRowSpec {
                label: cat.translate("colorPicker.red"),
                bar_id: "cp-bar-r",
                input_key: "cp.r",
                channel: ColorChannel::Red,
            },
            ws,
            weak.clone(),
            cx,
        ))
        .child(channel_row(
            ChannelRowSpec {
                label: cat.translate("colorPicker.green"),
                bar_id: "cp-bar-g",
                input_key: "cp.g",
                channel: ColorChannel::Green,
            },
            ws,
            weak.clone(),
            cx,
        ))
        .child(channel_row(
            ChannelRowSpec {
                label: cat.translate("colorPicker.blue"),
                bar_id: "cp-bar-b",
                input_key: "cp.b",
                channel: ColorChannel::Blue,
            },
            ws,
            weak.clone(),
            cx,
        ));

    let hsl_section = v_flex()
        .w_full()
        .min_w_0()
        .gap_1p5()
        .child(section_heading(cat.translate("colorPicker.hslSection"), cx))
        .child(channel_row(
            ChannelRowSpec {
                label: cat.translate("colorPicker.hue"),
                bar_id: "cp-bar-hue",
                input_key: "cp.h",
                channel: ColorChannel::Hue,
            },
            ws,
            weak.clone(),
            cx,
        ))
        .child(channel_row(
            ChannelRowSpec {
                label: cat.translate("colorPicker.saturation"),
                bar_id: "cp-bar-s",
                input_key: "cp.s",
                channel: ColorChannel::Saturation,
            },
            ws,
            weak.clone(),
            cx,
        ))
        .child(channel_row(
            ChannelRowSpec {
                label: cat.translate("colorPicker.lightness"),
                bar_id: "cp-bar-l",
                input_key: "cp.l",
                channel: ColorChannel::Lightness,
            },
            ws,
            weak,
            cx,
        ));

    v_flex()
        .flex_1()
        .min_w_0()
        .gap_3()
        .child(rgb_section)
        .child(hsl_section)
        .into_any_element()
}

/// Builds body + footer for [`ActiveDialog::ColorPicker`].
pub(in super::super) fn build_color_picker_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.color_picker;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let columns = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_start()
        .gap(px(COLOR_PICKER_COLUMN_GAP_PX))
        .child(build_color_preview_column(ws, weak.clone(), cat, cx))
        .child(build_channel_sliders_column(ws, weak.clone(), cat, cx))
        .into_any_element();
    body.push(columns);

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                confirm_color_picker_dialog(view, window, cx);
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| {
                cancel_color_picker_dialog(view, window, cx);
            });
        },
    );
    (body, footer)
}

/// Applies the chosen color to `target` and either closes the modal or returns to `return_dialog`.
pub(crate) fn confirm_color_picker_dialog(
    view: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> bool {
    let cp = view.dialog_host.color_picker.clone();
    let hex = cp.selected_hex_no_hash();
    match cp.target {
        ColorPickerTarget::Slot(slot_id) => {
            let param = if slot_id == "text.highlight" {
                serde_json::Value::String(nearest_highlight_token(cp.r, cp.g, cp.b).to_owned())
            } else {
                serde_json::Value::String(hex)
            };
            super::super::close_active_modal(view, window, cx);
            super::super::run_on_workspace_window(view, cx, move |ws, ws_win, ws_cx| {
                ws.activate_chrome_slot(slot_id, Some(param), ws_win, ws_cx);
            });
            true
        }
        ColorPickerTarget::DialogField {
            return_dialog,
            field_key,
        } => {
            if field_key.starts_with("style_fmt.") {
                super::super::style_format_editors::apply_style_fmt_input(
                    &mut view.dialog_host,
                    field_key,
                    hex.clone(),
                    cx,
                );
            } else {
                apply_hex_to_dialog_field(&mut view.dialog_host, field_key, &hex);
            }
            view.dialog_host.set_input_text(field_key, &hex, window, cx);
            view.dialog_host.pending_preserve_dialog = Some(return_dialog);
            view.state.chrome.active_dialog = return_dialog;
            view.sync_active_dialog_to_window(window, cx);
            cx.notify();
            true
        }
        ColorPickerTarget::TablePaneBorder => {
            view.dialog_host.table_pane_border_color_hex = hex;
            view.state.chrome.active_dialog = ActiveDialog::None;
            view.sync_active_dialog_to_window(window, cx);
            cx.notify();
            true
        }
        ColorPickerTarget::TablePaneBackground => {
            view.dialog_host.table_pane_cell_fill_hex = hex.clone();
            super::super::close_active_modal(view, window, cx);
            super::super::run_on_workspace_window(view, cx, move |ws, ws_win, ws_cx| {
                ws.activate_chrome_slot(
                    "table.cellFill",
                    Some(serde_json::Value::String(hex)),
                    ws_win,
                    ws_cx,
                );
                ws_cx.notify();
            });
            true
        }
    }
}

/// Cancels the Color Picker dialog, returning to `return_dialog` if opened from a parent dialog.
pub(crate) fn cancel_color_picker_dialog(
    view: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    if let ColorPickerTarget::DialogField { return_dialog, .. } =
        view.dialog_host.color_picker.target
    {
        view.dialog_host.pending_preserve_dialog = Some(return_dialog);
        view.state.chrome.active_dialog = return_dialog;
        view.sync_active_dialog_to_window(window, cx);
        cx.notify();
    } else {
        super::super::close_active_modal(view, window, cx);
    }
}

pub(super) fn apply_hex_to_dialog_field(
    host: &mut super::super::DialogHost,
    field_key: &str,
    hex: &str,
) {
    match field_key {
        "font.color" => host.font.color_hex = hex.to_owned(),
        "borders.color" => host.borders.color_hex = hex.to_owned(),
        "borders.shading" => host.borders.shading_fill_hex = hex.to_owned(),
        "page_borders.color" => host.page_borders.color_hex = hex.to_owned(),
        "table.cell_fill" => host.table_props.cell_fill_hex = hex.to_owned(),
        "table.border_color" => host.table_props.border_color_hex = hex.to_owned(),
        "tstyle.fill" => host.table_style.cell_fill_hex = hex.to_owned(),
        "tstyle.tbl_fill" => host.table_style.tbl_fill_hex = hex.to_owned(),
        "tstyle.border_color" => host.table_style.border_color_hex = hex.to_owned(),
        "tstyle.text_color" => host.table_style.text_color_hex = hex.to_owned(),
        "style.new_color" => host.new_style.color_hex = hex.to_owned(),
        "style.mod_color" => host.modify_style.color_hex = hex.to_owned(),
        "find.fmt_color" => host.find_replace.set_find_color_text(hex.to_owned()),
        "find.rep_color" => host.find_replace.set_replace_color_text(hex.to_owned()),
        "barcode.fg_hex" => {
            host.barcode.fg_hex_text = hex.to_owned();
            host.barcode.validation_error = None;
        }
        "barcode.bg_hex" => {
            host.barcode.transparent_bg = false;
            host.barcode.bg_hex_text = hex.to_owned();
            host.barcode.validation_error = None;
        }
        "insert_table.border_color" => {
            host.insert_table.border_color_hex = hex.to_owned();
            host.insert_table_error = None;
        }
        "shape.fill_hex" => {
            host.shape_properties.no_fill = false;
            host.shape_properties.fill_hex_text = hex.to_owned();
            host.shape_properties.validation_error = None;
        }
        "shape.stroke_hex" => {
            host.shape_properties.no_stroke = false;
            host.shape_properties.stroke_hex_text = hex.to_owned();
            host.shape_properties.validation_error = None;
        }
        "watermark.color" => {
            host.watermark.color_hex = hex.to_owned();
            host.watermark.validation_error = None;
        }
        _ => {}
    }
}

/// Reusable color selector button (swatch preview + dropdown of presets + "More Colors...")
/// shared across modal dialogs and side panes.
#[must_use]
pub(crate) fn render_dialog_color_selector(
    id: &'static str,
    current_hex: &str,
    swatches: &'static [ColorSwatch],
    cat: &Catalog,
    on_select: impl Fn(String, &mut Window, &mut App) + Clone + 'static,
    on_more_colors: impl Fn(&mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> AnyElement {
    let parsed = parse_hex_rgb(current_hex);
    let display_label = match parsed {
        Some((r, g, b)) => format!("#{}", rgb_to_hex(r, g, b)),
        None if current_hex.eq_ignore_ascii_case("auto") => cat.translate("colorPicker.automatic"),
        None => cat.translate("colorPicker.noColor"),
    };
    let swatch_items: Vec<(String, &'static str, u32)> = swatches
        .iter()
        .map(|s| (cat.translate(s.label_key), s.payload, s.rgb_hex))
        .collect();
    let more_label = cat.translate("colorPicker.moreColors");

    let preview_box = match parsed {
        Some((r, g, b)) => div()
            .w(px(14.0))
            .h(px(14.0))
            .rounded_xs()
            .border_1()
            .border_color(cx.theme().border)
            .bg(hsla_from_rgb(r, g, b)),
        None if current_hex.eq_ignore_ascii_case("auto") => div()
            .w(px(14.0))
            .h(px(14.0))
            .rounded_xs()
            .border_1()
            .border_color(cx.theme().border)
            .bg(rgb(0x111827)),
        None => div()
            .w(px(14.0))
            .h(px(14.0))
            .rounded_xs()
            .border_1()
            .border_color(cx.theme().border)
            .bg(rgb(0xFFFFFF)),
    };

    super::super::input_adjacent_button(id)
        .outline()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .child(preview_box)
                .child(div().text_xs().child(display_label))
                .child(lucide_15_icon(IconName::ChevronDown)),
        )
        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
            for (idx, (label, payload, rgb_hex)) in swatch_items.iter().enumerate() {
                let cb = on_select.clone();
                let val = (*payload).to_owned();
                let hex = *rgb_hex;
                let text = label.clone();
                let item = PopupMenuItem::element(move |_, cx| {
                    h_flex()
                        .id(SharedString::from(format!("{id}-sw-{idx}")))
                        .flex_row_dir(cx)
                        .gap_2()
                        .items_center()
                        .child(
                            div()
                                .w(px(14.0))
                                .h(px(14.0))
                                .rounded_xs()
                                .border_1()
                                .border_color(cx.theme().border)
                                .bg(rgb(hex)),
                        )
                        .child(div().text_xs().child(text.clone()))
                })
                .on_click(move |_, window, cx| cb(val.clone(), window, cx));
                menu = menu.item(item);
            }
            let more_cb = on_more_colors.clone();
            menu.separator().item(
                PopupMenuItem::new(more_label.clone())
                    .icon(lucide_15_icon(IconName::Palette))
                    .on_click(move |_, window, cx| more_cb(window, cx)),
            )
        })
        .into_any_element()
}
