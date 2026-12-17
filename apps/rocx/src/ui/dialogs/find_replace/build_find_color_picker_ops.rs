use super::*;

pub(super) fn build_format_toggle_header(
    st: &FindReplaceDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_toggle = weak.clone();
    let w_clear = weak;
    let chevron = if st.show_format_options {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    let mut row = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .w_full()
        .gap_2()
        .child(
            Button::new("fr-fmt-toggle")
                .small()
                .outline()
                .icon(lucide_15_icon(chevron))
                .label(cat.translate("findReplace.formatOptions"))
                .on_click(move |_, _, app| {
                    let _ = w_toggle.update(app, |view, cx| {
                        view.dialog_host.find_replace.show_format_options =
                            !view.dialog_host.find_replace.show_format_options;
                        cx.notify();
                    });
                }),
        );
    if st.has_any_format_criteria() {
        row = row.child(
            Button::new("fr-fmt-clear")
                .small()
                .outline()
                .icon(lucide_15_icon(IconName::Eraser))
                .label(cat.translate("findReplace.clearFormat"))
                .on_click(move |_, window, app| {
                    let _ = w_clear.update(app, |view, cx| {
                        view.dialog_host.find_replace.clear_format_filters();
                        for key in [
                            "find.fmt_font",
                            "find.fmt_size",
                            "find.rep_font",
                            "find.rep_size",
                        ] {
                            view.dialog_host.set_input_text(key, "", window, cx);
                        }
                        cx.notify();
                    });
                }),
        );
    }
    row.into_any_element()
}

pub(super) fn build_format_chips_row(chips: &[String], cx: &App) -> AnyElement {
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for chip in chips {
        row = row.child(
            div()
                .px_2()
                .py_0p5()
                .rounded_sm()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary)
                .text_xs()
                .text_color(cx.theme().foreground)
                .child(chip.clone()),
        );
    }
    row.into_any_element()
}

pub(super) fn compact_format_row(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .w_full()
        .min_w_0()
        .child(
            div()
                .w(px(96.0))
                .flex_shrink_0()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(label.into()),
        )
        .child(div().flex_1().min_w_0().child(control))
        .into_any_element()
}

pub(super) fn build_format_spec_section(
    target: FormatTarget,
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let host = &ws.dialog_host;
    let st = &host.find_replace;
    let is_replace = target.is_replace();

    v_flex()
        .w_full()
        .min_w_0()
        .p_2p5()
        .gap_2()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary)
        .child(section_heading(cat.translate(target.heading_key()), cx))
        .child(build_tristate_icon_row(st, target, weak.clone(), cat, cx))
        .child(compact_format_row(
            cat.translate("revisions.formattingDetails.fontFamily"),
            build_find_font_dropdown(
                st,
                is_replace,
                ws.font_catalog.clone(),
                weak.clone(),
                cat,
                cx,
            ),
            cx,
        ))
        .child(compact_format_row(
            cat.translate("revisions.formattingDetails.fontSize"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: target.size_input_key(),
                    kind: StepperValueKind::FontSizePt,
                    system: MeasurementSystem::Metric,
                    width_px: 160.0,
                    cat,
                },
                cx,
            ),
            cx,
        ))
        .child(compact_format_row(
            cat.translate("revisions.formattingDetails.color"),
            build_find_color_picker(st, target, weak.clone(), cat, cx),
            cx,
        ))
        .child(build_para_style_selector(st, target, weak, cat, cx))
        .into_any_element()
}

pub(super) fn build_tristate_icon_row(
    st: &FindReplaceDialogState,
    target: FormatTarget,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let is_replace = target.is_replace();
    let mut strip = h_flex().flex_row_dir(cx).items_center().gap_1p5();
    for field in [
        FormatBoolField::Bold,
        FormatBoolField::Italic,
        FormatBoolField::Underline,
        FormatBoolField::Strike,
    ] {
        let current = st.get_format_flag(is_replace, field);
        strip = strip.child(render_tristate_icon_button(
            target,
            field,
            current,
            weak.clone(),
            cat,
            cx,
        ));
    }
    compact_format_row(cat.translate("proofing.categoryStyle"), strip, cx)
}

pub(super) fn render_tristate_icon_button(
    target: FormatTarget,
    field: FormatBoolField,
    current: Option<bool>,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let is_replace = target.is_replace();
    let next_val = cycle_tristate(current);
    let btn_id = SharedString::from(format!("{}-{}", target.id_prefix(), field.id_suffix()));
    let tip = tristate_tooltip(field, current, cat);
    let base = Button::new(btn_id)
        .small()
        .w(px(32.0))
        .h(px(32.0))
        .tooltip(tip)
        .on_click(move |_, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host
                    .find_replace
                    .set_format_flag(is_replace, field, next_val);
                cx.notify();
            });
        });

    match current {
        None => base
            .outline()
            .icon(lucide_15_icon(field.icon()))
            .into_any_element(),
        Some(true) => base
            .primary()
            .icon(lucide_15_icon(field.icon()))
            .into_any_element(),
        Some(false) => {
            let slash_color = cx.theme().danger;
            let icon_el = div()
                .size(px(16.0))
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .child(lucide_15_icon(field.icon()).text_color(cx.theme().muted_foreground))
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let p0 = point(
                                bounds.origin.x + px(1.0),
                                bounds.origin.y + bounds.size.height - px(1.0),
                            );
                            let p1 = point(
                                bounds.origin.x + bounds.size.width - px(1.0),
                                bounds.origin.y + px(1.0),
                            );
                            let mut stroke = PathBuilder::stroke(px(1.75));
                            stroke.move_to(p0);
                            stroke.line_to(p1);
                            if let Ok(path) = stroke.build() {
                                window.paint_path(path, slash_color);
                            }
                        },
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                );
            base.outline()
                .border_color(slash_color)
                .bg(slash_color.opacity(0.08))
                .child(icon_el)
                .into_any_element()
        }
    }
}

pub(super) fn build_find_font_dropdown(
    st: &FindReplaceDialogState,
    is_replace: bool,
    font_catalog: Arc<[String]>,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let families: Arc<[String]> = if font_catalog.is_empty() {
        Arc::from(cx.text_system().all_font_names())
    } else {
        font_catalog
    };
    let active_family = if is_replace {
        st.replace_format
            .font_family
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    } else {
        st.find_format
            .font_family
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    };
    let any_label = cat.translate("findReplace.triAny");
    let button_label = active_family.clone().unwrap_or_else(|| any_label.clone());
    let btn_id = if is_replace {
        "fr-rep-font-dd"
    } else {
        "fr-find-font-dd"
    };
    Button::new(btn_id)
        .small()
        .outline()
        .w_full()
        .min_w(px(160.0))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .child(button_label),
                )
                .child(lucide_15_icon(IconName::ChevronDown)),
        )
        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
            menu = menu.scrollable(true).max_h(px(300.0));
            let w_clear = weak.clone();
            menu = menu.item(
                PopupMenuItem::new(any_label.clone())
                    .checked(active_family.is_none())
                    .on_click(move |_, _, app| {
                        let _ = w_clear.update(app, |view, cx| {
                            if is_replace {
                                view.dialog_host
                                    .find_replace
                                    .set_replace_font_family_text(String::new());
                            } else {
                                view.dialog_host
                                    .find_replace
                                    .set_find_font_family_text(String::new());
                            }
                            cx.notify();
                        });
                    }),
            );
            for family in families.iter() {
                let w = weak.clone();
                let fam = family.clone();
                let checked = active_family
                    .as_deref()
                    .is_some_and(|cur| cur.eq_ignore_ascii_case(family));
                menu = menu.item(
                    PopupMenuItem::new(family.clone())
                        .checked(checked)
                        .on_click(move |_, _, app| {
                            let _ = w.update(app, |view, cx| {
                                if is_replace {
                                    view.dialog_host
                                        .find_replace
                                        .set_replace_font_family_text(fam.clone());
                                } else {
                                    view.dialog_host
                                        .find_replace
                                        .set_find_font_family_text(fam.clone());
                                }
                                cx.notify();
                            });
                        }),
                );
            }
            menu
        })
        .into_any_element()
}

pub(super) fn find_color_picker_display(
    color: Option<&str>,
    cat: &Catalog,
) -> (Option<u32>, String) {
    let Some(raw) = color.map(str::trim).filter(|s| !s.is_empty()) else {
        return (None, cat.translate("findReplace.triAny"));
    };
    if raw.eq_ignore_ascii_case("auto") {
        return (Some(0x111827), cat.translate("colorPicker.automatic"));
    }
    if let Some((r, g, b)) = parse_hex_rgb(raw) {
        let u24 = (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
        return (Some(u24), format!("#{}", rgb_to_hex(r, g, b)));
    }
    (None, cat.translate("findReplace.triAny"))
}

pub(super) fn find_color_matches_swatch(active: Option<&str>, payload: &str) -> bool {
    active.is_some_and(|cur| cur.eq_ignore_ascii_case(payload))
}

pub(super) fn apply_find_replace_color(
    view: &mut AppWorkspaceView,
    is_replace: bool,
    value: String,
) {
    if is_replace {
        view.dialog_host.find_replace.set_replace_color_text(value);
    } else {
        view.dialog_host.find_replace.set_find_color_text(value);
    }
}

pub(super) fn build_find_color_picker(
    st: &FindReplaceDialogState,
    target: FormatTarget,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let is_replace = target.is_replace();
    let btn_id = target.color_picker_id();
    let color_key = target.color_input_key();
    let active_color = if is_replace {
        st.replace_format.color_hex.as_deref()
    } else {
        st.find_format.color_hex.as_deref()
    }
    .filter(|s| !s.is_empty())
    .map(ToOwned::to_owned);

    let (swatch_rgb, display_label) = find_color_picker_display(active_color.as_deref(), cat);
    let indicator = match swatch_rgb {
        Some(hex_u24) => div()
            .w(px(14.0))
            .h(px(14.0))
            .flex_shrink_0()
            .rounded_xs()
            .border_1()
            .border_color(cx.theme().border)
            .bg(rgb(hex_u24))
            .into_any_element(),
        None => lucide_15_icon(IconName::Palette)
            .text_color(cx.theme().muted_foreground)
            .into_any_element(),
    };

    let any_label = cat.translate("findReplace.triAny");
    let more_label = cat.translate("colorPicker.moreColors");
    let swatch_items: Vec<(String, &'static str, u32)> = text_color_swatches()
        .iter()
        .map(|s| (cat.translate(s.label_key), s.payload, s.rgb_hex))
        .collect();

    Button::new(btn_id)
        .small()
        .outline()
        .w_full()
        .min_w(px(160.0))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_1p5()
                        .child(indicator)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .child(display_label),
                        ),
                )
                .child(lucide_15_icon(IconName::ChevronDown)),
        )
        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
            menu = menu.scrollable(true).max_h(px(300.0));
            let w_clear = weak.clone();
            menu = menu
                .item(
                    PopupMenuItem::new(any_label.clone())
                        .checked(active_color.is_none())
                        .on_click(move |_, _, app| {
                            let _ = w_clear.update(app, |view, cx| {
                                apply_find_replace_color(view, is_replace, String::new());
                                cx.notify();
                            });
                        }),
                )
                .separator();

            for (idx, (label, payload, rgb_hex)) in swatch_items.iter().enumerate() {
                let w_sw = weak.clone();
                let val = (*payload).to_owned();
                let hex = *rgb_hex;
                let text = label.clone();
                let checked = find_color_matches_swatch(active_color.as_deref(), payload);
                let item = PopupMenuItem::element(move |_, cx| {
                    h_flex()
                        .id(SharedString::from(format!("{btn_id}-sw-{idx}")))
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
                .checked(checked)
                .on_click(move |_, _, app| {
                    let _ = w_sw.update(app, |view, cx| {
                        apply_find_replace_color(view, is_replace, val.clone());
                        cx.notify();
                    });
                });
                menu = menu.item(item);
            }

            let w_more = weak.clone();
            let initial = active_color.clone();
            menu.separator().item(
                PopupMenuItem::new(more_label.clone())
                    .icon(lucide_15_icon(IconName::Palette))
                    .on_click(move |_, window, app| {
                        let initial_color = initial.clone();
                        let _ = w_more.update(app, |view, cx| {
                            let ret = ActiveDialog::FindReplace {
                                replace: view.dialog_host.find_replace.replace_mode,
                            };
                            view.dialog_host.pending_preserve_dialog = Some(ret);
                            view.open_color_picker_dialog(
                                ColorPickerTarget::DialogField {
                                    return_dialog: ret,
                                    field_key: color_key,
                                },
                                initial_color,
                                window,
                                cx,
                            );
                        });
                    }),
            )
        })
        .into_any_element()
}

pub(super) fn para_style_list_row(
    spec: ParaStyleRowSpec,
    on_click: impl Fn(&mut gpui_kit::Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let mut row = h_flex()
        .id(spec.id)
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_sm()
        .cursor_pointer();
    row = if spec.selected {
        row.bg(cx.theme().primary)
            .text_color(cx.theme().primary_foreground)
    } else {
        row.text_color(cx.theme().foreground)
            .hover(|s| s.bg(cx.theme().accent))
    };

    let mut check_slot = div()
        .w(px(14.0))
        .h(px(14.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center();
    if spec.selected {
        check_slot = check_slot.child(lucide_15_icon(IconName::Check));
    }

    row.child(check_slot)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .child(spec.label),
        )
        .on_click(move |_, window, app| on_click(window, app))
        .into_any_element()
}

pub(super) fn build_para_style_selector(
    st: &FindReplaceDialogState,
    target: FormatTarget,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let is_replace = target.is_replace();
    let prefix = target.id_prefix();
    let any_selected = if is_replace {
        st.format_para_style(true).is_none()
    } else {
        !st.has_find_para_style_filter()
    };
    let w_any = weak.clone();
    let mut list = v_flex()
        .w_full()
        .min_w_0()
        .gap_0p5()
        .child(para_style_list_row(
            ParaStyleRowSpec {
                id: SharedString::from(format!("{prefix}-ps-any")),
                label: cat.translate("findReplace.triAny"),
                selected: any_selected,
            },
            move |_, app| {
                let _ = w_any.update(app, |view, cx| {
                    if is_replace {
                        view.dialog_host
                            .find_replace
                            .set_format_para_style(true, None);
                    } else {
                        view.dialog_host.find_replace.clear_find_para_styles();
                    }
                    cx.notify();
                });
            },
            cx,
        ));

    let replace_selected = is_replace.then(|| st.format_para_style(true)).flatten();
    for (idx, (style_id, display)) in st.available_para_styles.iter().enumerate() {
        let w = weak.clone();
        let sid = style_id.clone();
        let selected = if is_replace {
            replace_selected == Some(style_id.as_str())
        } else {
            st.is_find_para_style_selected(style_id)
        };
        list = list.child(para_style_list_row(
            ParaStyleRowSpec {
                id: SharedString::from(format!("{prefix}-ps-{idx}")),
                label: display.clone(),
                selected,
            },
            move |_, app| {
                let _ = w.update(app, |view, cx| {
                    if is_replace {
                        view.dialog_host
                            .find_replace
                            .set_format_para_style(true, Some(sid.clone()));
                    } else {
                        view.dialog_host
                            .find_replace
                            .toggle_find_para_style(sid.clone());
                    }
                    cx.notify();
                });
            },
            cx,
        ));
    }

    let listbox = div()
        .w_full()
        .min_w_0()
        .h(px(82.0))
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .overflow_hidden()
        .child(
            v_flex()
                .size_full()
                .p_1()
                .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
                .child(list)
                .overflow_y_scrollbar()
                .id(target.para_style_scroll_id()),
        );
    compact_format_row(cat.translate("findReplace.paragraphStyle"), listbox, cx)
}

pub(super) fn build_find_replace_action_row(
    replace_mode: bool,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_prev = weak.clone();
    let w_next = weak.clone();
    let w_rep = weak.clone();
    let w_all = weak;
    let mut row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .justify_flex_end()
        .w_full()
        .gap_2p5()
        .child(
            option_pill_with_icon(
                "fr-prev",
                IconName::ChevronUp,
                cat.translate("findReplace.findPrevious"),
                false,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_prev.update(app, |view, cx| {
                    record_find_replace_history(view, false);
                    let c = catalog(view.state.session.locale());
                    match view.dialog_host.find_replace.step_match(
                        &mut view.state.session,
                        false,
                        c,
                    ) {
                        Ok(()) => sync_find_dialog_hit_in_workspace(view, cx),
                        Err(err) => view.dialog_host.find_replace.error_message = Some(err),
                    }
                    cx.notify();
                });
            }),
        )
        .child(
            super::super::option_pill_with_icon_and_mnemonic(
                "fr-next",
                IconName::ChevronDown,
                Some('N'),
                &cat.translate("findReplace.findNext"),
                true,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_next.update(app, |view, cx| {
                    record_find_replace_history(view, false);
                    let c = catalog(view.state.session.locale());
                    match view
                        .dialog_host
                        .find_replace
                        .step_match(&mut view.state.session, true, c)
                    {
                        Ok(()) => sync_find_dialog_hit_in_workspace(view, cx),
                        Err(err) => view.dialog_host.find_replace.error_message = Some(err),
                    }
                    cx.notify();
                });
            }),
        );
    if replace_mode {
        row = row
            .child(
                super::super::option_pill_with_icon_and_mnemonic(
                    "fr-rep",
                    IconName::Replace,
                    Some('R'),
                    &cat.translate("findReplace.replace"),
                    false,
                    cx,
                )
                .on_click(move |_, _, app| {
                    let _ = w_rep.update(app, |view, cx| {
                        record_find_replace_history(view, true);
                        let c = catalog(view.state.session.locale());
                        match view
                            .dialog_host
                            .find_replace
                            .execute_replace(&mut view.state.session, c)
                        {
                            Ok(true) => {
                                view.invalidate_document_caches();
                                sync_find_dialog_hit_in_workspace(view, cx);
                            }
                            Ok(false) => {}
                            Err(err) => view.dialog_host.find_replace.error_message = Some(err),
                        }
                        cx.notify();
                    });
                }),
            )
            .child(
                super::super::option_pill_with_icon_and_mnemonic(
                    "fr-all",
                    IconName::CheckCheck,
                    Some('L'),
                    &cat.translate("findReplace.replaceAll"),
                    false,
                    cx,
                )
                .on_click(move |_, _, app| {
                    let _ = w_all.update(app, |view, cx| {
                        record_find_replace_history(view, true);
                        let c = catalog(view.state.session.locale());
                        match view
                            .dialog_host
                            .find_replace
                            .execute_replace_all(&mut view.state.session, c)
                        {
                            Ok(n) if n > 0 => view.invalidate_document_caches(),
                            Ok(_) => {}
                            Err(err) => view.dialog_host.find_replace.error_message = Some(err),
                        }
                        cx.notify();
                    });
                }),
            );
    }
    row.into_any_element()
}

pub(in super::super) const fn word_count_dialog_height_px(has_selection: bool) -> f32 {
    if has_selection {
        WORD_COUNT_DIALOG_WITH_SELECTION_HEIGHT_PX
    } else {
        WORD_COUNT_DIALOG_HEIGHT_PX
    }
}

pub(super) fn word_count_section_heading(title: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .text_xs()
        .line_height(gpui_kit::relative(WORD_COUNT_ROW_LINE_HEIGHT))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(title.into())
        .into_any_element()
}

pub(super) fn stat_row(label: impl Into<SharedString>, value: usize, cx: &App) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .w_full()
        .child(
            div()
                .text_sm()
                .line_height(gpui_kit::relative(WORD_COUNT_ROW_LINE_HEIGHT))
                .text_color(cx.theme().muted_foreground)
                .child(label.into()),
        )
        .child(
            div()
                .text_sm()
                .line_height(gpui_kit::relative(WORD_COUNT_ROW_LINE_HEIGHT))
                .child(value.to_string()),
        )
        .into_any_element()
}
