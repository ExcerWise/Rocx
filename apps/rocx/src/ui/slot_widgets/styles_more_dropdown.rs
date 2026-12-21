use super::*;

/// Returns the `1.5px` Lucide [`IconName`] representing `pref`.
#[must_use]
pub const fn ui_theme_icon(pref: UiThemePreference) -> IconName {
    match pref {
        UiThemePreference::System => IconName::Monitor,
        UiThemePreference::Light => IconName::Sun,
        UiThemePreference::Dark => IconName::Moon,
        UiThemePreference::HighContrastDark => IconName::Contrast,
    }
}

/// Returns `(wire_value, preference, lucide_icon, localized_label)` presets for `"view.theme"`.
#[must_use]
pub fn ui_theme_presets(cat: &Catalog) -> Vec<(&'static str, UiThemePreference, IconName, String)> {
    vec![
        (
            "system",
            UiThemePreference::System,
            IconName::Monitor,
            cat.translate("view.themeSystem"),
        ),
        (
            "light",
            UiThemePreference::Light,
            IconName::Sun,
            cat.translate("view.themeLight"),
        ),
        (
            "dark",
            UiThemePreference::Dark,
            IconName::Moon,
            cat.translate("view.themeDark"),
        ),
        (
            "highContrastDark",
            UiThemePreference::HighContrastDark,
            IconName::Contrast,
            cat.translate("view.themeHighContrastDark"),
        ),
    ]
}

pub(super) fn render_ui_scale_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
) -> AnyElement {
    let active_factor = ctx.ui_scale.sanitized().factor();
    let active_label = format!("{}%", (active_factor * 100.0).round() as i32);
    let options = UiScale::PRESETS
        .iter()
        .map(|&factor| {
            let label = format!("{}%", (factor * 100.0).round() as i32);
            let checked = ((factor - active_factor).abs() * 100.0) < 0.5;
            (label, json!(factor), checked)
        })
        .collect();
    render_simple_option_dropdown(slot, ctx, active_label, options)
}

pub(super) fn render_theme_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let elem_id = format!("{}-dd-{slot_id}", ctx.id_prefix);
    let presets = ui_theme_presets(cat);
    let active_pref = ctx.ui_theme_preference;
    let active_label = presets
        .iter()
        .find(|(_, pref, _, _)| *pref == active_pref)
        .map_or_else(|| slot.label.clone(), |(_, _, _, lbl)| lbl.clone());
    let menu_dispatch = Rc::clone(&ctx.on_slot);

    let btn = style_ribbon_dropdown_button(
        Button::new(SharedString::from(elem_id))
            .label(active_label)
            .icon(lucide_15_icon(ui_theme_icon(active_pref)))
            .tooltip(tip)
            .disabled(!slot.state.enabled),
        ctx.compact,
    );

    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }

    btn.dropdown_menu(move |mut menu: PopupMenu, _, _| {
        for (wire, pref, icon, label) in &presets {
            let d = Rc::clone(&menu_dispatch);
            let val = Value::String((*wire).to_owned());
            let item = PopupMenuItem::new(label.clone())
                .icon(lucide_15_icon(*icon))
                .checked(*pref == active_pref)
                .on_click(move |_, window, cx| {
                    d(slot_id, Some(val.clone()), window, cx);
                });
            menu = menu.item(item);
        }
        menu
    })
    .into_any_element()
}

pub(super) fn render_markup_mode_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let presets = markup_mode_presets(cat);
    let active_label = presets
        .iter()
        .find(|(_, mode, _)| *mode == ctx.markup_mode)
        .map(|(_, _, label)| label.clone())
        .unwrap_or_else(|| slot.label.clone());
    let options = presets
        .into_iter()
        .map(|(wire, mode, label)| {
            (
                label,
                Value::String(wire.to_owned()),
                mode == ctx.markup_mode,
            )
        })
        .collect();
    render_simple_option_dropdown(slot, ctx, active_label, options)
}

pub(super) fn render_show_markup_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
) -> AnyElement {
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let elem_id = format!("{}-dd-{slot_id}", ctx.id_prefix);
    let btn = style_ribbon_dropdown_button(
        Button::new(SharedString::from(elem_id))
            .label(slot.label.clone())
            .icon(lucide_15_icon(slot_icon(slot_id)))
            .tooltip(tip)
            .disabled(!slot.state.enabled),
        ctx.compact,
    );

    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }

    let locale = ctx.locale;
    let filter = ctx.markup_filter.clone();
    let reviewers = ctx.reviewers.to_vec();
    let author_colors = ctx.author_colors.clone();
    let enabled = slot.state.enabled;
    let dispatch = Rc::clone(&ctx.on_slot);

    btn.dropdown_menu(move |menu: PopupMenu, _, _| {
        populate_show_markup_menu(
            menu,
            catalog(locale),
            &filter,
            &reviewers,
            &author_colors,
            enabled,
            &dispatch,
        )
    })
    .into_any_element()
}

pub(crate) fn populate_show_markup_menu(
    mut menu: PopupMenu,
    cat: &Catalog,
    filter: &MarkupFilter,
    reviewers: &[String],
    author_colors: &BTreeMap<String, AuthorColorIndex>,
    enabled: bool,
    dispatch: &SlotDispatcher,
) -> PopupMenu {
    let categories = [
        ("showComments", "review.showComments", filter.show_comments),
        (
            "showInsertionsDeletions",
            "review.showInsertionsDeletions",
            filter.show_insertions_deletions,
        ),
        (
            "showFormatting",
            "review.showFormatting",
            filter.show_formatting,
        ),
    ];
    for (field, label_key, checked) in categories {
        let payload = toggle_markup_category_payload(filter, field);
        let d = Rc::clone(dispatch);
        menu = menu.item(
            PopupMenuItem::new(cat.translate(label_key))
                .checked(checked)
                .disabled(!enabled)
                .on_click(move |_, win, app| {
                    d("review.show_markup", Some(payload.clone()), win, app);
                }),
        );
    }

    menu = menu.separator().label(cat.translate("review.reviewers"));
    let all_payload = clear_reviewer_filter_payload();
    let d_all = Rc::clone(dispatch);
    menu = menu.item(
        PopupMenuItem::new(cat.translate("reviewers.all"))
            .checked(filter.hidden_authors.is_empty())
            .disabled(!enabled)
            .on_click(move |_, win, app| {
                d_all("review.show_markup", Some(all_payload.clone()), win, app);
            }),
    );

    for reviewer in reviewers {
        let color_idx = author_colors.get(reviewer).copied().unwrap_or_default();
        let hex = rgba8_to_u24(author_markup_color(color_idx));
        let visible = filter.is_author_visible(reviewer);
        let payload = toggle_reviewer_filter_payload(filter, reviewer);
        let name = reviewer.clone();
        let d = Rc::clone(dispatch);
        let item = PopupMenuItem::element(move |_, cx| {
            h_flex()
                .flex_row_dir(cx)
                .gap_2()
                .items_center()
                .child(
                    div()
                        .w(px(10.0))
                        .h(px(10.0))
                        .rounded_full()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(rgb(hex)),
                )
                .child(div().text_xs().child(name.clone()))
        })
        .checked(visible)
        .disabled(!enabled)
        .on_click(move |_, win, app| {
            d("review.show_markup", Some(payload.clone()), win, app);
        });
        menu = menu.item(item);
    }
    menu
}

pub(super) fn render_font_family_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
) -> AnyElement {
    let label = if ctx.current_font_family.is_empty() {
        slot.label.clone()
    } else {
        ctx.current_font_family.to_owned()
    };
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let elem_id = format!("{}-dd-{slot_id}", ctx.id_prefix);
    let menu_dispatch = Rc::clone(&ctx.on_slot);
    let preview = ctx.on_live_preview.clone();
    let id_prefix = ctx.id_prefix;

    let btn = style_ribbon_dropdown_button(
        Button::new(SharedString::from(elem_id))
            .label(label)
            .icon(lucide_15_icon(slot_icon(slot_id)))
            .tooltip(tip)
            .disabled(!slot.state.enabled),
        ctx.compact,
    )
    .when(!ctx.compact, |b| b.max_w(px(136.0)));

    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }

    let fonts = Arc::clone(ctx.fonts);
    let current_family = ctx.current_font_family.to_owned();
    btn.dropdown_menu(move |mut menu: PopupMenu, window, cx| {
        attach_menu_dismiss_clear_preview(window, cx, preview.as_ref());
        if should_dropdown_scroll(fonts.len(), 16) {
            menu = menu.scrollable(true).max_h(px(360.0));
        }
        for (idx, name) in fonts.iter().enumerate() {
            let d = Rc::clone(&menu_dispatch);
            let click_preview = preview.clone();
            let hover_preview = preview.clone();
            let val = Value::String(name.clone());
            let opt_text = name.clone();
            let checked = name.eq_ignore_ascii_case(&current_family);
            let tgt = Some(LivePreviewTarget::FontFamily {
                family: name.clone(),
            });
            let item_id = format!("{id_prefix}-opt-{slot_id}-{idx}");
            let item = PopupMenuItem::element(move |_, _| {
                let row = div()
                    .id(SharedString::from(item_id.clone()))
                    .flex_1()
                    .w_full()
                    .text_sm()
                    .child(opt_text.clone());
                attach_hover_preview(row, tgt.clone(), hover_preview.as_ref())
            })
            .checked(checked)
            .on_click(move |_, window, cx| {
                clear_live_preview_now(click_preview.as_ref(), window, cx);
                d(slot_id, Some(val.clone()), window, cx);
            });
            menu = menu.item(item);
        }
        menu
    })
    .into_any_element()
}

pub(super) fn render_hover_preview_option_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    button_label: String,
    options: Vec<(String, Value, bool, Option<LivePreviewTarget>)>,
) -> AnyElement {
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let elem_id = format!("{}-dd-{slot_id}", ctx.id_prefix);
    let menu_dispatch = Rc::clone(&ctx.on_slot);
    let preview = ctx.on_live_preview.clone();
    let id_prefix = ctx.id_prefix;

    let btn = style_ribbon_dropdown_button(
        Button::new(SharedString::from(elem_id))
            .label(button_label)
            .icon(lucide_15_icon(slot_icon(slot_id)))
            .tooltip(tip)
            .disabled(!slot.state.enabled),
        ctx.compact,
    );

    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }

    btn.dropdown_menu(move |mut menu: PopupMenu, window, cx| {
        attach_menu_dismiss_clear_preview(window, cx, preview.as_ref());
        if should_dropdown_scroll(options.len(), 40) {
            let max_h = (f32::from(window.viewport_size().height) - 96.0).clamp(360.0, 640.0);
            menu = menu.scrollable(true).max_h(px(max_h));
        }
        for (idx, (opt_label, payload, checked, target)) in options.iter().enumerate() {
            let d = Rc::clone(&menu_dispatch);
            let click_preview = preview.clone();
            let hover_preview = preview.clone();
            let val = payload.clone();
            let opt_text = opt_label.clone();
            let tgt = target.clone();
            let item_id = format!("{id_prefix}-opt-{slot_id}-{idx}");
            let item = PopupMenuItem::element(move |_, _| {
                let row = div()
                    .id(SharedString::from(item_id.clone()))
                    .flex_1()
                    .w_full()
                    .text_sm()
                    .child(opt_text.clone());
                attach_hover_preview(row, tgt.clone(), hover_preview.as_ref())
            })
            .checked(*checked)
            .on_click(move |_, window, cx| {
                clear_live_preview_now(click_preview.as_ref(), window, cx);
                d(slot_id, Some(val.clone()), window, cx);
            });
            menu = menu.item(item);
        }
        menu
    })
    .into_any_element()
}

/// Formats a font size in points cleanly for editable combobox display (`"283.5"` or `"150"`).
#[must_use]
pub(crate) fn format_font_size_value(pt: f32) -> String {
    let safe = if pt.is_finite() && pt > 0.0 {
        pt.clamp(
            rocx_app_core::measurement::MIN_FONT_SIZE_PT as f32,
            rocx_app_core::measurement::MAX_FONT_SIZE_PT as f32,
        )
    } else {
        11.0
    };
    let rounded = (safe * 2.0).round() / 2.0;
    if (rounded - rounded.round()).abs() < 0.05 {
        format!("{:.0}", rounded)
    } else {
        format!("{rounded:.1}")
    }
}

pub(super) fn render_font_size_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
) -> AnyElement {
    let cur = ctx.current_font_size_pt;
    let slot_id = slot.descriptor.id;
    let options: Vec<(String, Value, bool)> = FONT_SIZE_PRESETS
        .iter()
        .map(|sz| {
            let text = format!("{sz:.0} pt");
            let is_cur = (*sz - cur).abs() < 0.25;
            (text, json!(sz), is_cur)
        })
        .collect();

    let el = if let Some(input) = ctx.font_size_input {
        let enabled = slot.state.enabled;
        let tip = slot_tooltip_text(slot);
        let menu_dispatch = Rc::clone(&ctx.on_slot);
        let chevron_id = format!("{}-dd-{slot_id}", ctx.id_prefix);
        let combo_id = format!("{}-combo-{slot_id}", ctx.id_prefix);
        let chevron_btn = Button::new(SharedString::from(chevron_id))
            .icon(lucide_15_icon(IconName::ChevronDown))
            .tooltip(tip.clone())
            .disabled(!enabled)
            .xsmall()
            .ghost()
            .w(px(18.0))
            .h(px(if ctx.compact { 24.0 } else { 24.0 }));
        let chevron_el = if should_attach_slot_dropdown_menu(slot) {
            chevron_btn
                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                    menu = menu.scrollable(true).max_h(px(360.0));
                    for (opt_label, payload, checked) in &options {
                        let d = Rc::clone(&menu_dispatch);
                        let val = payload.clone();
                        menu = menu.item(
                            PopupMenuItem::new(opt_label.clone())
                                .checked(*checked)
                                .on_click(move |_, window, cx| {
                                    d(slot_id, Some(val.clone()), window, cx);
                                }),
                        );
                    }
                    menu
                })
                .into_any_element()
        } else {
            chevron_btn.into_any_element()
        };
        let input_el = Input::new(input)
            .xsmall()
            .appearance(false)
            .w(px(if ctx.compact { 44.0 } else { 52.0 }))
            .disabled(!enabled);
        h_flex()
            .id(SharedString::from(combo_id))
            .items_center()
            .h(px(if ctx.compact {
                26.0
            } else {
                RIBBON_ICON_BUTTON_PX
            }))
            .rounded_sm()
            .border_1()
            .border_color(ctx.tokens.ribbon_border)
            .bg(ctx.tokens.ribbon_group_bg)
            .pl_1()
            .child(input_el)
            .child(chevron_el)
            .into_any_element()
    } else {
        let label = format!("{} pt", format_font_size_value(cur));
        render_simple_option_dropdown(slot, ctx, label, options)
    };

    let dispatch = Rc::clone(&ctx.on_slot);
    wrap_dropdown_preset_scroll(slot, ctx, el, move |step, window, app| {
        let next = step_preset_f32(FONT_SIZE_PRESETS, cur, step);
        dispatch(slot_id, Some(json!(next)), window, app);
    })
}

pub(super) fn render_table_grid_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let elem_id = format!("{}-dd-{slot_id}", ctx.id_prefix);
    let enabled = slot.state.enabled;
    let menu_dispatch = Rc::clone(&ctx.on_slot);
    let loc = cat.locale();

    let btn = style_ribbon_dropdown_button(
        Button::new(SharedString::from(elem_id))
            .label(slot.label.clone())
            .icon(lucide_15_icon(slot_icon(slot_id)))
            .tooltip(tip)
            .disabled(!enabled),
        ctx.compact,
    );

    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }

    btn.dropdown_menu(move |menu: PopupMenu, _, cx| {
        crate::ui::dialogs::shell_dialogs::populate_table_grid_popup_menu(
            menu,
            enabled,
            catalog(loc),
            Rc::clone(&menu_dispatch),
            cx,
        )
    })
    .into_any_element()
}

pub(super) fn render_simple_option_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    button_label: String,
    options: Vec<(String, Value, bool)>,
) -> AnyElement {
    let slot_id = slot.descriptor.id;
    let tip = slot_tooltip_text(slot);
    let elem_id = format!("{}-dd-{slot_id}", ctx.id_prefix);
    let menu_dispatch = Rc::clone(&ctx.on_slot);

    let btn = style_ribbon_dropdown_button(
        Button::new(SharedString::from(elem_id))
            .label(button_label)
            .icon(lucide_15_icon(slot_icon(slot_id)))
            .tooltip(tip)
            .disabled(!slot.state.enabled),
        ctx.compact,
    );

    if !should_attach_slot_dropdown_menu(slot) {
        return btn.into_any_element();
    }

    btn.dropdown_menu(move |mut menu: PopupMenu, _, _| {
        if options.len() > 12 {
            menu = menu.scrollable(true).max_h(px(360.0));
        }
        for (opt_label, payload, checked) in &options {
            let d = Rc::clone(&menu_dispatch);
            let val = payload.clone();
            let item = PopupMenuItem::new(opt_label.clone())
                .checked(*checked)
                .on_click(move |_, window, cx| {
                    d(slot_id, Some(val.clone()), window, cx);
                });
            menu = menu.item(item);
        }
        menu
    })
    .into_any_element()
}

pub(super) fn render_style_gallery_chip(
    chip: &StyleQuickPick,
    is_selected: bool,
    enabled: bool,
    ctx: &SlotRenderContext<'_>,
    _cx: &App,
) -> AnyElement {
    let dispatch = Rc::clone(&ctx.on_slot);
    let click_preview = ctx.on_live_preview.clone();
    let style_id = chip.style_id.clone();
    let chip_id = format!("{}-style-chip-{}", ctx.id_prefix, chip.style_id);
    let preview_size = chip.font_size_pt.clamp(10.0, 12.5);
    let tokens = ctx.tokens;
    let target = enabled.then(|| LivePreviewTarget::Style {
        style_id: chip.style_id.clone(),
    });

    let chip_btn = div()
        .id(SharedString::from(chip_id))
        .h(px(RIBBON_ICON_BUTTON_PX))
        .px_1p5()
        .min_w(px(52.0))
        .max_w(px(86.0))
        .rounded_sm()
        .border_1()
        .border_color(if is_selected {
            tokens.active_chip_border
        } else {
            tokens.ribbon_border
        })
        .bg(if is_selected {
            tokens.active_chip_bg
        } else {
            tokens.ribbon_group_bg
        })
        .when(enabled, |el| el.cursor_pointer())
        .when(enabled, |el| {
            el.on_click(move |_, window, cx| {
                clear_live_preview_now(click_preview.as_ref(), window, cx);
                dispatch(
                    "styles.gallery",
                    Some(Value::String(style_id.clone())),
                    window,
                    cx,
                );
            })
        })
        .child(
            h_flex().h_full().items_center().justify_center().child(
                div()
                    .truncate()
                    .text_size(px(preview_size))
                    .font_weight(if chip.bold {
                        FontWeight::BOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .when(chip.italic, |d| d.italic())
                    .when_some(chip.color_rgb, |d, hex| d.text_color(rgb(hex)))
                    .child(chip.display_name.clone()),
            ),
        );
    attach_hover_preview(chip_btn, target, ctx.on_live_preview.as_ref()).into_any_element()
}

pub(super) fn render_styles_more_dropdown(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
) -> AnyElement {
    let enabled = slot.state.enabled;
    let tip = slot_tooltip_text(slot);
    let all_styles = ctx.styles.to_vec();
    let active_style = ctx.active_style_id.map(str::to_owned);
    let menu_dispatch = Rc::clone(&ctx.on_slot);
    let menu_preview = ctx.on_live_preview.clone();
    let open_pane = ctx.on_open_styles_pane.clone();
    let pane_item_label = cat.translate("styles.selectAriaLabel");
    let more_id = format!("{}-styles-more", ctx.id_prefix);
    let id_prefix = ctx.id_prefix;

    let dropdown_btn = Button::new(SharedString::from(more_id))
        .icon(lucide_15_icon(IconName::ChevronDown))
        .tooltip(tip)
        .disabled(!enabled)
        .when(ctx.compact, |b| b.large())
        .when(!ctx.compact, |b| b.small().h(px(RIBBON_TALL_BUTTON_PX)))
        .outline();

    if !should_attach_slot_dropdown_menu(slot) {
        return dropdown_btn.into_any_element();
    }

    dropdown_btn
        .dropdown_menu(move |mut menu: PopupMenu, window, cx| {
            attach_menu_dismiss_clear_preview(window, cx, menu_preview.as_ref());
            for (idx, st) in all_styles.iter().enumerate() {
                let d = Rc::clone(&menu_dispatch);
                let click_preview = menu_preview.clone();
                let hover_preview = menu_preview.clone();
                let sid = st.style_id.clone();
                let target = LivePreviewTarget::Style {
                    style_id: sid.clone(),
                };
                let is_cur = active_style.as_deref() == Some(sid.as_str());
                let title = st.display_name.clone();
                let preview_px = st.font_size_pt.clamp(11.0, 16.0);
                let bold = st.bold;
                let color_rgb = st.color_rgb;
                let item_id = format!("{id_prefix}-style-menu-{idx}");
                let item = PopupMenuItem::element(move |_, cx| {
                    let row = div()
                        .id(SharedString::from(item_id.clone()))
                        .flex_1()
                        .w_full()
                        .child(
                            h_flex().flex_row_dir(cx).gap_2().items_center().child(
                                div()
                                    .text_size(px(preview_px))
                                    .font_weight(if bold {
                                        FontWeight::BOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .when_some(color_rgb, |el, hex| el.text_color(rgb(hex)))
                                    .child(title.clone()),
                            ),
                        );
                    attach_hover_preview(row, Some(target.clone()), hover_preview.as_ref())
                })
                .checked(is_cur)
                .on_click(move |_, window, cx| {
                    clear_live_preview_now(click_preview.as_ref(), window, cx);
                    d(
                        "styles.gallery",
                        Some(Value::String(sid.clone())),
                        window,
                        cx,
                    );
                });
                menu = menu.item(item);
            }
            if let Some(ref open) = open_pane {
                let open_cb = Rc::clone(open);
                let pane_preview = menu_preview.clone();
                menu = menu.separator().item(
                    PopupMenuItem::new(pane_item_label.clone())
                        .icon(lucide_15_icon(IconName::SwatchBook))
                        .on_click(move |_, window, cx| {
                            clear_live_preview_now(pane_preview.as_ref(), window, cx);
                            open_cb(window, cx);
                        }),
                );
            }
            menu
        })
        .into_any_element()
}

pub(super) fn render_styles_gallery_widget(
    slot: &ProjectedSlot,
    ctx: &SlotRenderContext<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    if ctx.compact {
        let active_name = ctx
            .styles
            .iter()
            .find(|s| Some(s.style_id.as_str()) == ctx.active_style_id)
            .map(|s| s.display_name.clone())
            .unwrap_or_else(|| slot.label.clone());
        let options: Vec<(String, Value, bool, Option<LivePreviewTarget>)> = ctx
            .styles
            .iter()
            .map(|st| {
                (
                    st.display_name.clone(),
                    Value::String(st.style_id.clone()),
                    Some(st.style_id.as_str()) == ctx.active_style_id,
                    Some(LivePreviewTarget::Style {
                        style_id: st.style_id.clone(),
                    }),
                )
            })
            .collect();
        return render_hover_preview_option_dropdown(slot, ctx, active_name, options);
    }

    let enabled = slot.state.enabled;
    let (top_chips, bottom_chips) = partition_style_gallery_rows(ctx.styles);
    let build_chip_row = |chips: &[StyleQuickPick]| {
        let mut row = h_flex().flex_row_dir(cx).gap_0p5().items_center();
        for chip in chips {
            let is_selected = ctx.active_style_id == Some(chip.style_id.as_str());
            row = row.child(render_style_gallery_chip(
                chip,
                is_selected,
                enabled,
                ctx,
                cx,
            ));
        }
        row
    };
    let stacked = v_flex()
        .gap_0p5()
        .child(build_chip_row(top_chips))
        .when(!bottom_chips.is_empty(), |col| {
            col.child(build_chip_row(bottom_chips))
        });

    h_flex()
        .flex_row_dir(cx)
        .gap_1()
        .items_center()
        .child(stacked)
        .child(render_styles_more_dropdown(slot, ctx, cat))
        .into_any_element()
}

/// Returns the Lucide 1.5px icon associated with `mode`.
#[must_use]
pub const fn editor_mode_icon(mode: EditorMode) -> IconName {
    match mode {
        EditorMode::Editing => IconName::Pencil,
        EditorMode::Reviewing => IconName::FilePenLine,
        EditorMode::Viewing => IconName::Eye,
    }
}

/// Projects the three Editor Mode options (`Editing`, `Reviewing`, `Viewing`) for `session`.
#[must_use]
pub fn editor_mode_menu_options(session: &EditorSession) -> Vec<EditorModeOption> {
    let cat = catalog(session.locale());
    let active = session.editor_mode();
    let prot = read_document_protection(session.package());
    let read_only_restricted = prot.enforced
        && matches!(
            prot.edit,
            DocumentProtectionEdit::ReadOnly
                | DocumentProtectionEdit::Comments
                | DocumentProtectionEdit::Forms
        );
    let tracked_only = prot.enforced && prot.edit == DocumentProtectionEdit::TrackedChanges;

    let specs = [
        (
            EditorMode::Editing,
            "editorMode.editing",
            "editorMode.editingDesc",
            !read_only_restricted && !tracked_only,
            if tracked_only {
                Some(cat.translate("disabledReason.trackedOnly"))
            } else if read_only_restricted {
                Some(cat.translate("disabledReason.viewing"))
            } else {
                None
            },
        ),
        (
            EditorMode::Reviewing,
            "editorMode.reviewing",
            "editorMode.reviewingDesc",
            !read_only_restricted,
            read_only_restricted.then(|| cat.translate("disabledReason.viewing")),
        ),
        (
            EditorMode::Viewing,
            "editorMode.viewing",
            "editorMode.viewingDesc",
            true,
            None,
        ),
    ];

    specs
        .into_iter()
        .map(
            |(mode, label_key, desc_key, enabled, disabled_reason)| EditorModeOption {
                mode,
                icon: editor_mode_icon(mode),
                label: cat.translate(label_key),
                description: cat.translate(desc_key),
                active: active == mode,
                enabled,
                disabled_reason,
            },
        )
        .collect()
}

/// Projects the Editor Mode options (`Editing`, `Reviewing`, `Viewing`) filtered by `allow_reviewing`.
#[must_use]
pub fn editor_mode_menu_options_filtered(
    session: &EditorSession,
    allow_reviewing: bool,
) -> Vec<EditorModeOption> {
    editor_mode_menu_options(session)
        .into_iter()
        .filter(|opt| allow_reviewing || opt.mode != EditorMode::Reviewing)
        .collect()
}

/// Renders the Editor Mode switcher button + dropdown (`Editing`, `Reviewing`, `Viewing`).
#[must_use]
pub fn render_editor_mode_menu(
    id: &'static str,
    session: &EditorSession,
    allow_reviewing: bool,
    on_slot: SlotDispatcher,
    cx: &App,
) -> AnyElement {
    let cat = catalog(session.locale());
    let options = editor_mode_menu_options_filtered(session, allow_reviewing);
    let active_mode = session.editor_mode();
    let active_opt = options.iter().find(|opt| opt.active).unwrap_or(&options[0]);
    let active_icon = editor_mode_icon(active_mode);
    let active_label = active_opt.label.clone();

    Button::new(id)
        .small()
        .outline()
        .tooltip(cat.translate("editorMode.menuTooltip"))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .child(lucide_15_icon(active_icon))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .child(active_label),
                )
                .child(lucide_15_icon(IconName::ChevronDown)),
        )
        .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu: PopupMenu, _, _| {
            for opt in &options {
                let d = Rc::clone(&on_slot);
                let mode_str = opt.mode.as_str();
                let icon = opt.icon;
                let title = opt.label.clone();
                let desc = match &opt.disabled_reason {
                    Some(reason) => format!("{} ({reason})", opt.description),
                    None => opt.description.clone(),
                };
                menu = menu.item(
                    PopupMenuItem::element(move |_, cx| {
                        h_flex()
                            .flex_row_dir(cx)
                            .items_start()
                            .gap_2p5()
                            .w(px(216.0))
                            .py_0p5()
                            .child(div().flex_none().pt(px(2.0)).child(lucide_15_icon(icon)))
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(title.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .whitespace_normal()
                                            .child(desc.clone()),
                                    ),
                            )
                    })
                    .checked(opt.active)
                    .disabled(!opt.enabled)
                    .on_click(move |_, window, app| {
                        d(
                            "view.editorMode",
                            Some(json!({ "mode": mode_str })),
                            window,
                            app,
                        );
                    }),
                );
            }
            menu
        })
        .into_any_element()
}

/// Returns `(max_height_px, right_gutter_px)` for the Master subdocument dropdown menu.
#[must_use]
pub(crate) const fn master_subdoc_menu_scroll_params(item_count: usize) -> (Option<f32>, f32) {
    if item_count > MASTER_SUBDOC_SCROLL_THRESHOLD {
        (
            Some(MASTER_SUBDOC_MENU_MAX_HEIGHT_PX),
            MASTER_SUBDOC_SCROLLBAR_GUTTER_PX,
        )
    } else {
        (None, 0.0)
    }
}

/// Formats a linked [`MasterSubDocEntry`] into `(filename, directory)` matching the Recent menu style.
#[must_use]
pub(crate) fn format_master_subdoc_menu_entry(
    entry: &MasterSubDocEntry,
    master_source: Option<&Path>,
) -> (String, String) {
    let display_path =
        crate::native_io::display_path_for_master_subdoc(master_source, &entry.target_path);
    crate::ui::ribbon::format_recent_menu_entry(&display_path)
}

/// Renders the `"Master"` top-bar dropdown button listing linked subdocuments to open in a new window.
#[must_use]
pub(crate) fn render_master_subdocs_menu_button(
    id: &'static str,
    locale: Locale,
    master_source: Option<&Path>,
    subdocs: &[MasterSubDocEntry],
    on_open_subdoc: MasterSubDocOpenCallback,
    cx: &App,
) -> AnyElement {
    let cat = catalog(locale);
    let label = cat.translate("desktop.masterBarButton");
    let tooltip = cat.translate("desktop.masterBarTooltip");
    let items: Vec<(String, String, String)> = subdocs
        .iter()
        .map(|entry| {
            let (name, dir) = format_master_subdoc_menu_entry(entry, master_source);
            (entry.target_path.clone(), name, dir)
        })
        .collect();

    Button::new(id)
        .small()
        .outline()
        .tooltip(tooltip)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .child(lucide_15_icon(IconName::BookOpenText))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .line_height(gpui_kit::relative(1.35))
                        .child(label),
                )
                .child(lucide_15_icon(IconName::ChevronDown)),
        )
        .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu: PopupMenu, _, _| {
            let (max_h, right_pad) = master_subdoc_menu_scroll_params(items.len());
            if let Some(cap) = max_h {
                menu = menu.max_h(px(cap)).scrollable(true);
            }
            for (target_path, name_owned, path_owned) in &items {
                let cb = Rc::clone(&on_open_subdoc);
                let target = target_path.clone();
                let name_line = name_owned.clone();
                let path_line = path_owned.clone();
                menu = menu.item(
                    PopupMenuItem::element(move |_, _| {
                        let name_text = name_line.clone();
                        let path_text = path_line.clone();
                        v_flex()
                            .gap_0p5()
                            .py_0p5()
                            .when(right_pad > 0.0, |col| col.pr(px(right_pad)))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .line_height(gpui_kit::relative(1.3))
                                    .child(name_text),
                            )
                            .when(!path_text.is_empty(), |col| {
                                col.child(
                                    div()
                                        .text_xs()
                                        .opacity(0.72)
                                        .line_height(gpui_kit::relative(1.3))
                                        .child(path_text),
                                )
                            })
                    })
                    .icon(lucide_15_icon(IconName::FileText))
                    .on_click(move |_, win, app| cb(target.clone(), win, app)),
                );
            }
            menu
        })
        .into_any_element()
}
