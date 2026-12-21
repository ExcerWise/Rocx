use super::*;

pub(super) fn color_swatch_preview_target(
    slot_id: &str,
    payload: &str,
) -> Option<LivePreviewTarget> {
    match slot_id {
        "text.color" => Some(LivePreviewTarget::TextColor {
            hex: Some(payload.to_owned()),
        }),
        "text.highlight" => Some(LivePreviewTarget::HighlightColor {
            color: (payload != "none").then(|| payload.to_owned()),
        }),
        _ => None,
    }
}

pub(super) fn render_slot_color_split(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let swatches = match slot_id {
        "text.color" => text_color_swatches(),
        "text.highlight" => highlight_color_swatches(),
        _ => shading_color_swatches(),
    };
    let default_val = ctx
        .active_slot_colors
        .and_then(|fb| fb.last_payload(slot_id).cloned())
        .or_else(|| default_param_for_slot(slot_id));
    let active_rgb = ctx.active_slot_color(slot_id);
    let primary_dispatch = Rc::clone(&ctx.on_slot);
    let primary_preview = ctx.on_live_preview.clone();
    let menu_dispatch = Rc::clone(&ctx.on_slot);
    let more_picker = ctx.on_open_color_picker.clone();
    let more_preview = ctx.on_live_preview.clone();
    let more_label = cat.translate("colorPicker.moreColors");
    let menu_preview = ctx.on_live_preview.clone();
    let elem_id = format!("{}-split-{slot_id}", ctx.id_prefix);
    let inner_id = format!("{}-btn-{slot_id}", ctx.id_prefix);

    let icon = if let Some(rgb_u24) = active_rgb {
        lucide_15_icon(slot_icon(slot_id))
            .text_color(crate::state::contrast_foreground_for_rgb(rgb_u24))
    } else {
        lucide_15_icon(slot_icon(slot_id))
    };
    let inner_btn = Button::new(SharedString::from(inner_id))
        .icon(icon)
        .tooltip(tip)
        .disabled(!slot.state.enabled)
        .when(ctx.compact, |b| b.large())
        .when(!ctx.compact, |b| b.small())
        .ghost()
        .when_some(active_rgb, |b, rgb_u24| {
            b.bg(rgb(rgb_u24))
                .border_1()
                .border_color(crate::state::contrast_foreground_for_rgb(rgb_u24).opacity(0.28))
                .text_color(crate::state::contrast_foreground_for_rgb(rgb_u24))
        })
        .on_click(move |_, window, cx| {
            clear_live_preview_now(primary_preview.as_ref(), window, cx);
            primary_dispatch(slot_id, default_val.clone(), window, cx);
        });

    let clear_item_label: Option<String> = match slot_id {
        "shape.fillColor" => Some(cat.translate("shape.pane.noFill")),
        "shape.outlineColor" => Some(cat.translate("shape.pane.noOutline")),
        _ => None,
    };
    let swatch_items: Vec<(String, &'static str, u32)> = swatches
        .iter()
        .map(|s| (cat.translate(s.label_key), s.payload, s.rgb_hex))
        .collect();
    let id_prefix = ctx.id_prefix;

    DropdownButton::new(SharedString::from(elem_id))
        .button(inner_btn)
        .disabled(!slot.state.enabled)
        .when(ctx.compact, |b| b.large())
        .when(!ctx.compact, |b| b.small())
        .ghost()
        .when(should_attach_slot_dropdown_menu(slot), |dd| {
            dd.dropdown_menu(move |mut menu, window, cx| {
                attach_menu_dismiss_clear_preview(window, cx, menu_preview.as_ref());
                if let Some(ref clear_text) = clear_item_label {
                    let d_clear = Rc::clone(&menu_dispatch);
                    let cp_clear = menu_preview.clone();
                    menu = menu
                        .item(PopupMenuItem::new(clear_text.clone()).on_click(
                            move |_, window, cx| {
                                clear_live_preview_now(cp_clear.as_ref(), window, cx);
                                d_clear(
                                    slot_id,
                                    Some(Value::String("clear".to_owned())),
                                    window,
                                    cx,
                                );
                            },
                        ))
                        .separator();
                }
                for (idx, (label, payload, rgb_hex)) in swatch_items.iter().enumerate() {
                    let d = Rc::clone(&menu_dispatch);
                    let click_preview = menu_preview.clone();
                    let hover_preview = menu_preview.clone();
                    let payload_val = Value::String((*payload).to_owned());
                    let preview_target = color_swatch_preview_target(slot_id, payload);
                    let hex = *rgb_hex;
                    let text = label.clone();
                    let item_id = format!("{id_prefix}-{slot_id}-swatch-{idx}");
                    let item = PopupMenuItem::element(move |_, cx| {
                        let row = div()
                            .id(SharedString::from(item_id.clone()))
                            .flex_1()
                            .w_full()
                            .child(
                                h_flex()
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
                                    .child(div().text_xs().child(text.clone())),
                            );
                        attach_hover_preview(row, preview_target.clone(), hover_preview.as_ref())
                    })
                    .on_click(move |_, window, cx| {
                        clear_live_preview_now(click_preview.as_ref(), window, cx);
                        d(slot_id, Some(payload_val.clone()), window, cx);
                    });
                    menu = menu.item(item);
                }
                if let Some(picker) = more_picker.clone() {
                    let p_preview = more_preview.clone();
                    menu = menu.separator().item(
                        PopupMenuItem::new(more_label.clone())
                            .icon(lucide_15_icon(IconName::Palette))
                            .on_click(move |_, window, cx| {
                                clear_live_preview_now(p_preview.as_ref(), window, cx);
                                picker(ColorPickerTarget::Slot(slot_id), None, window, cx);
                            }),
                    );
                }
                menu
            })
        })
        .into_any_element()
}

pub(super) fn render_slot_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    match slot.descriptor.id {
        "styles.gallery" => render_styles_gallery_widget(slot, ctx, cat, cx),
        "font.family" => render_font_family_dropdown(slot, ctx),
        "font.size" => render_font_size_dropdown(slot, ctx),
        "paragraph.lineSpacing" => {
            let el = render_simple_option_dropdown(
                slot,
                ctx,
                slot.label.clone(),
                line_spacing_presets()
                    .iter()
                    .map(|(m, lbl)| ((*lbl).to_owned(), json!(m), false))
                    .collect(),
            );
            let dispatch = Rc::clone(&ctx.on_slot);
            let cur = ctx.current_line_spacing_multiple;
            let slot_id = slot.descriptor.id;
            wrap_dropdown_preset_scroll(slot, ctx, el, move |step, window, app| {
                let next = step_preset_f64(line_spacing_multiples_slice(), cur, step);
                dispatch(slot_id, Some(json!(next)), window, app);
            })
        }
        "paragraph.borders" | "table.cellBorders" => render_borders_dropdown(slot, ctx, cat),
        "layout.margins" => render_simple_option_dropdown(
            slot,
            ctx,
            slot.label.clone(),
            margin_presets(cat)
                .into_iter()
                .map(|(k, l)| (l, Value::String(k.to_owned()), false))
                .collect(),
        ),
        "layout.orientation" => render_simple_option_dropdown(
            slot,
            ctx,
            slot.label.clone(),
            orientation_presets(cat)
                .into_iter()
                .map(|(k, l)| (l, Value::String(k.to_owned()), false))
                .collect(),
        ),
        "layout.pageSize" => render_simple_option_dropdown(
            slot,
            ctx,
            slot.label.clone(),
            page_size_presets(cat)
                .into_iter()
                .map(|(k, l)| (l, Value::String(k.to_owned()), false))
                .collect(),
        ),
        "insert.table" => render_table_grid_dropdown(slot, ctx, cat),
        "bibliography.style" => render_simple_option_dropdown(
            slot,
            ctx,
            format!("{} ({})", slot.label, ctx.citation_style.display_name()),
            [
                CitationStyle::Apa,
                CitationStyle::Mla,
                CitationStyle::Chicago,
                CitationStyle::Ieee,
                CitationStyle::Harvard,
                CitationStyle::Iso690,
            ]
            .into_iter()
            .map(|st| {
                (
                    st.display_name().to_owned(),
                    Value::String(st.as_id_str().to_owned()),
                    st == ctx.citation_style,
                )
            })
            .collect(),
        ),
        "table.cellAlign" => render_simple_option_dropdown(
            slot,
            ctx,
            slot.label.clone(),
            table_align_presets(cat)
                .into_iter()
                .map(|(k, l)| (l, Value::String(k.to_owned()), false))
                .collect(),
        ),
        "image.wrap" | "shape.wrap" => render_simple_option_dropdown(
            slot,
            ctx,
            slot.label.clone(),
            image_wrap_presets(cat)
                .into_iter()
                .map(|(k, l)| (l, Value::String(k.to_owned()), false))
                .collect(),
        ),
        "shape.outlineDash" => render_simple_option_dropdown(
            slot,
            ctx,
            slot.label.clone(),
            shape_dash_presets(cat)
                .into_iter()
                .map(|(k, l)| (l, Value::String(k.to_owned()), false))
                .collect(),
        ),
        "image.colorMode" => render_simple_option_dropdown(
            slot,
            ctx,
            slot.label.clone(),
            image_color_mode_presets(cat)
                .into_iter()
                .map(|(k, l)| (l, Value::String(k.to_owned()), false))
                .collect(),
        ),
        "view.setLocale" => {
            let options = Locale::choices()
                .iter()
                .map(|loc| {
                    (
                        format!("{} ({})", locale_display_name(*loc), loc.bcp47_tag()),
                        Value::String(loc.bcp47_tag().to_owned()),
                        *loc == ctx.locale,
                    )
                })
                .collect();
            render_simple_option_dropdown(
                slot,
                ctx,
                locale_display_name(ctx.locale).to_owned(),
                options,
            )
        }
        "view.theme" => render_theme_dropdown(slot, ctx, cat),
        "view.uiScale" => render_ui_scale_dropdown(slot, ctx),
        "review.markup_mode" => render_markup_mode_dropdown(slot, ctx, cat),
        "review.show_markup" => render_show_markup_dropdown(slot, ctx),
        "design.themes" => render_design_themes_dropdown(slot, ctx, cat),
        "design.colors" => render_design_colors_dropdown(slot, ctx, cat),
        "design.fonts" => render_design_fonts_dropdown(slot, ctx, cat),
        "design.pageColor" => render_page_color_dropdown(slot, ctx, cat),
        "layout.columns" => render_columns_dropdown(slot, ctx, cat),
        "layout.lineNumbers" => render_line_numbers_dropdown(slot, ctx, cat),
        _ => render_slot_icon_button(slot, ctx),
    }
}

pub(super) fn render_page_color_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let active_rgb = ctx.active_slot_color("design.pageColor");
    let icon = if let Some(rgb_u24) = active_rgb {
        lucide_15_icon(slot_icon(slot.descriptor.id))
            .text_color(crate::state::contrast_foreground_for_rgb(rgb_u24))
    } else {
        lucide_15_icon(slot_icon(slot.descriptor.id))
    };
    let btn = style_ribbon_dropdown_button(
        Button::new(SharedString::from(format!(
            "{}-dd-{}",
            ctx.id_prefix, slot.descriptor.id
        )))
        .label(slot.label.clone())
        .icon(icon)
        .tooltip(slot_tooltip_text(slot))
        .disabled(!slot.state.enabled),
        ctx.compact,
    )
    .when_some(active_rgb, |b, rgb_u24| {
        let fg = crate::state::contrast_foreground_for_rgb(rgb_u24);
        b.bg(rgb(rgb_u24))
            .border_1()
            .border_color(fg.opacity(0.28))
            .text_color(fg)
    });
    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }
    let swatches: Vec<(String, &'static str, u32)> = page_color_swatches()
        .iter()
        .map(|s| (cat.translate(s.label_key), s.payload, s.rgb_hex))
        .collect();
    let dispatch = Rc::clone(&ctx.on_slot);
    let more_picker = ctx.on_open_color_picker.clone();
    let more_label = cat.translate("colorPicker.moreColors");
    btn.dropdown_menu(move |mut menu: PopupMenu, _, _| {
        for (label, payload, hex_rgb) in &swatches {
            let d = Rc::clone(&dispatch);
            let payload_val = Value::String((*payload).to_owned());
            let hex = *hex_rgb;
            let text = label.clone();
            let item = PopupMenuItem::element(move |_, cx| {
                h_flex()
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
            .on_click(move |_, window, cx| {
                d("design.pageColor", Some(payload_val.clone()), window, cx);
            });
            menu = menu.item(item);
        }
        if let Some(picker) = more_picker.clone() {
            menu = menu.separator().item(
                PopupMenuItem::new(more_label.clone())
                    .icon(lucide_15_icon(IconName::Palette))
                    .on_click(move |_, window, cx| {
                        picker(
                            ColorPickerTarget::Slot("design.pageColor"),
                            None,
                            window,
                            cx,
                        );
                    }),
            );
        }
        menu
    })
    .into_any_element()
}

pub(super) fn render_columns_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let btn = design_dropdown_button(slot, ctx);
    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }
    let presets = column_presets(cat);
    let more_label = cat.translate("layout.columnsMore");
    let dispatch = Rc::clone(&ctx.on_slot);
    btn.dropdown_menu(move |mut menu: PopupMenu, _, _| {
        for (key, label) in &presets {
            let d = Rc::clone(&dispatch);
            let val = Value::String((*key).to_owned());
            menu = menu.item(
                PopupMenuItem::new(label.clone()).on_click(move |_, window, cx| {
                    d("layout.columns", Some(val.clone()), window, cx);
                }),
            );
        }
        let d_more = Rc::clone(&dispatch);
        menu = menu
            .separator()
            .item(
                PopupMenuItem::new(more_label.clone()).on_click(move |_, window, cx| {
                    d_more("layout.pageSetup", None, window, cx);
                }),
            );
        menu
    })
    .into_any_element()
}

pub(super) fn render_line_numbers_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let btn = design_dropdown_button(slot, ctx);
    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }
    let presets = line_numbers_presets(cat);
    let options_label = cat.translate("dialogs.lineNumbers.options");
    let dispatch = Rc::clone(&ctx.on_slot);
    btn.dropdown_menu(move |mut menu: PopupMenu, _, _| {
        for (key, label) in &presets {
            let d = Rc::clone(&dispatch);
            let val = Value::String((*key).to_owned());
            menu = menu.item(
                PopupMenuItem::new(label.clone()).on_click(move |_, window, cx| {
                    d("layout.lineNumbers", Some(val.clone()), window, cx);
                }),
            );
        }
        let d_opts = Rc::clone(&dispatch);
        menu = menu
            .separator()
            .item(
                PopupMenuItem::new(options_label.clone()).on_click(move |_, window, cx| {
                    d_opts("layout.lineNumbers", None, window, cx);
                }),
            );
        menu
    })
    .into_any_element()
}

pub(super) fn design_dropdown_button(slot: &ProjectedSlot, ctx: &SlotRenderContext<'_>) -> Button {
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let elem_id = format!("{}-dd-{slot_id}", ctx.id_prefix);
    style_ribbon_dropdown_button(
        Button::new(SharedString::from(elem_id))
            .label(slot.label.clone())
            .icon(lucide_15_icon(slot_icon(slot_id)))
            .tooltip(tip)
            .disabled(!slot.state.enabled),
        ctx.compact,
    )
}

pub(crate) fn theme_swatch_strip(preset: &ThemePresetInfo, limit: usize, cx: &App) -> AnyElement {
    let mut row = h_flex().flex_row_dir(cx).gap_0p5().items_center();
    for hex in preset.accents.iter().take(limit) {
        row = row.child(
            div()
                .w(px(10.0))
                .h(px(10.0))
                .rounded_xs()
                .border_1()
                .border_color(cx.theme().border)
                .bg(rgb(parse_rgb_hex_u24(hex))),
        );
    }
    row.into_any_element()
}

pub(super) fn render_design_themes_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let btn = design_dropdown_button(slot, ctx);
    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }
    let items: Vec<(ThemePresetInfo, String, bool)> = THEME_PRESETS
        .iter()
        .map(|p| {
            let active =
                ctx.active_color_scheme == Some(p.id) && ctx.active_font_scheme == Some(p.id);
            (*p, cat.translate(p.label_key), active)
        })
        .collect();
    let dispatch = Rc::clone(&ctx.on_slot);
    let preview = ctx.on_live_preview.clone();
    let id_prefix = ctx.id_prefix;
    btn.dropdown_menu(move |mut menu: PopupMenu, window, cx| {
        attach_menu_dismiss_clear_preview(window, cx, preview.as_ref());
        for (idx, (preset, label, active)) in items.iter().enumerate() {
            let d = Rc::clone(&dispatch);
            let click_preview = preview.clone();
            let hover_preview = preview.clone();
            let p = *preset;
            let text = label.clone();
            let item_id = format!("{id_prefix}-theme-preset-{idx}");
            let target = LivePreviewTarget::ThemePreset {
                preset_id: p.id.to_owned(),
            };
            let item = PopupMenuItem::element(move |_, cx| {
                let row = div()
                    .id(SharedString::from(item_id.clone()))
                    .flex_1()
                    .w_full()
                    .child(
                        h_flex()
                            .flex_row_dir(cx)
                            .gap_2()
                            .items_center()
                            .child(theme_swatch_strip(&p, 3, cx))
                            .child(
                                v_flex()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .child(text.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!(
                                                "{} / {}",
                                                p.major_latin, p.minor_latin
                                            )),
                                    ),
                            ),
                    );
                attach_hover_preview(row, Some(target.clone()), hover_preview.as_ref())
            })
            .checked(*active)
            .on_click(move |_, window, cx| {
                clear_live_preview_now(click_preview.as_ref(), window, cx);
                d(
                    "design.themes",
                    Some(Value::String(p.id.to_owned())),
                    window,
                    cx,
                );
            });
            menu = menu.item(item);
        }
        menu
    })
    .into_any_element()
}

pub(super) fn render_design_colors_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let btn = design_dropdown_button(slot, ctx);
    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }
    let items: Vec<(ThemePresetInfo, String, bool)> = THEME_PRESETS
        .iter()
        .map(|p| {
            let active = ctx.active_color_scheme == Some(p.id);
            (*p, cat.translate(p.label_key), active)
        })
        .collect();
    let dispatch = Rc::clone(&ctx.on_slot);
    let preview = ctx.on_live_preview.clone();
    let id_prefix = ctx.id_prefix;
    btn.dropdown_menu(move |mut menu: PopupMenu, window, cx| {
        attach_menu_dismiss_clear_preview(window, cx, preview.as_ref());
        for (idx, (preset, label, active)) in items.iter().enumerate() {
            let d = Rc::clone(&dispatch);
            let click_preview = preview.clone();
            let hover_preview = preview.clone();
            let p = *preset;
            let text = label.clone();
            let item_id = format!("{id_prefix}-theme-color-{idx}");
            let target = LivePreviewTarget::ThemeColorScheme {
                scheme_id: p.id.to_owned(),
            };
            let item = PopupMenuItem::element(move |_, cx| {
                let row = div()
                    .id(SharedString::from(item_id.clone()))
                    .flex_1()
                    .w_full()
                    .child(
                        h_flex()
                            .flex_row_dir(cx)
                            .gap_2()
                            .items_center()
                            .child(theme_swatch_strip(&p, 6, cx))
                            .child(div().text_xs().child(text.clone())),
                    );
                attach_hover_preview(row, Some(target.clone()), hover_preview.as_ref())
            })
            .checked(*active)
            .on_click(move |_, window, cx| {
                clear_live_preview_now(click_preview.as_ref(), window, cx);
                d(
                    "design.colors",
                    Some(Value::String(p.id.to_owned())),
                    window,
                    cx,
                );
            });
            menu = menu.item(item);
        }
        menu
    })
    .into_any_element()
}

pub(super) fn render_design_fonts_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let options: Vec<(String, Value, bool, Option<LivePreviewTarget>)> = THEME_PRESETS
        .iter()
        .map(|p| {
            let label = format!(
                "{} — {} / {}",
                cat.translate(p.label_key),
                p.major_latin,
                p.minor_latin
            );
            let active = ctx.active_font_scheme == Some(p.id);
            (
                label,
                Value::String(p.id.to_owned()),
                active,
                Some(LivePreviewTarget::ThemeFontScheme {
                    scheme_id: p.id.to_owned(),
                }),
            )
        })
        .collect();
    render_hover_preview_option_dropdown(slot, ctx, slot.label.clone(), options)
}

pub(super) const fn rgba8_to_u24(color: rocx_paint_ir::Rgba8) -> u32 {
    ((color.r as u32) << 16) | ((color.g as u32) << 8) | (color.b as u32)
}
