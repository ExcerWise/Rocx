use super::*;

// --- Insert Symbol Dialog Builder ---

pub(in super::super) fn build_insert_symbol_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.insert_symbol;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    body.push(form_row(
        cat.translate("desktop.find"),
        input_control_full_width(host, "sym.search"),
        cx,
    ));

    let mut panel_body = Vec::new();
    if !st.recent_symbols.is_empty() {
        let mut rec_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
        for (idx, glyph) in st.recent_symbols.iter().enumerate() {
            let w = weak.clone();
            let g = glyph.clone();
            let selected = st.selected_glyph == *glyph;
            rec_row = rec_row.child(
                option_pill(
                    SharedString::from(format!("sym-recent-{idx}")),
                    glyph.clone(),
                    selected,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.insert_symbol.selected_glyph = g.clone();
                        view.dialog_host.insert_symbol.validation_error = None;
                        if let Some(focus) = view.dialog_host.symbol_grid_focus.clone() {
                            window.focus(&focus, cx);
                        }
                        cx.notify();
                    });
                }),
            );
        }
        panel_body.push(form_row(
            cat.translate("dialogs.insertSymbol.recentHeading"),
            rec_row,
            cx,
        ));
    }

    let vis = ws.state.chrome.feature_visibility;
    if st.search_query.trim().is_empty() {
        let mut cat_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
        for category in SymbolCategory::ALL
            .into_iter()
            .filter(|&c| vis.is_symbol_category_visible(c))
        {
            let w = weak.clone();
            cat_row = cat_row.child(
                option_pill(
                    SharedString::from(format!("sym-cat-{category:?}")),
                    cat.translate(category.label_key()),
                    st.category == category,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.insert_symbol.category = category;
                        let vis = view.state.chrome.feature_visibility;
                        if let Some(first) = view
                            .dialog_host
                            .insert_symbol
                            .filtered_entries_for_visibility(&vis)
                            .first()
                        {
                            view.dialog_host.insert_symbol.selected_glyph = first.glyph.to_owned();
                        }
                        if let Some(focus) = view.dialog_host.symbol_grid_focus.clone() {
                            window.focus(&focus, cx);
                        }
                        cx.notify();
                    });
                }),
            );
        }
        panel_body.push(cat_row.into_any_element());
    }

    let entries = st.filtered_entries_for_visibility(&vis);
    let grid_box = build_symbol_grid_box(ws, &entries, &weak, cat, cx);
    panel_body.push(grid_box);

    let selected_info = match st.selected_metadata() {
        Some(meta) => format!("{}  {}  (U+{:04X})", meta.glyph, meta.name, meta.codepoint),
        None => st.selected_glyph.clone(),
    };
    panel_body.push(form_row(
        cat.translate("dialogs.insertSymbol.selectedCodepoint"),
        div()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().foreground)
            .child(selected_info),
        cx,
    ));
    body.push(scrollable_tab_panel("sym-tab-scroll", panel_body));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                super::super::confirm_and_close_dialog(
                    view,
                    ActiveDialog::InsertSymbol,
                    window,
                    cx,
                );
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

pub(super) fn build_symbol_grid_box(
    ws: &AppWorkspaceView,
    entries: &[&'static SymbolEntry],
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let st = &ws.dialog_host.insert_symbol;
    if entries.is_empty() {
        return div()
            .p_3()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("dialogs.insertSymbol.emptySearch"))
            .into_any_element();
    }

    let mut grid = v_flex().gap_1p5();
    for (row_idx, chunk) in entries.chunks(SYMBOL_GRID_COLS).enumerate() {
        let mut row_el = h_flex().flex_row_dir(cx).gap_1p5();
        for (col_idx, entry) in chunk.iter().enumerate() {
            let active = st.selected_glyph == entry.glyph;
            let w = weak.clone();
            let glyph = entry.glyph.to_owned();
            row_el = row_el.child(
                div()
                    .id(SharedString::from(format!("sym-cell-{row_idx}-{col_idx}")))
                    .w(px(42.0))
                    .h(px(34.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .border_1()
                    .border_color(if active {
                        cx.theme().primary
                    } else {
                        cx.theme().border
                    })
                    .bg(if active {
                        cx.theme().primary.opacity(0.18)
                    } else {
                        cx.theme().background
                    })
                    .cursor_pointer()
                    .text_size(px(21.0))
                    .line_height(gpui_kit::relative(1.1))
                    .text_color(cx.theme().foreground)
                    .child(entry.glyph)
                    .on_click(move |_, window, app| {
                        let _ = w.update(app, |view, cx| {
                            view.dialog_host.insert_symbol.selected_glyph = glyph.clone();
                            view.dialog_host.insert_symbol.validation_error = None;
                            if let Some(focus) = view.dialog_host.symbol_grid_focus.clone() {
                                window.focus(&focus, cx);
                            }
                            cx.notify();
                        });
                    }),
            );
        }
        grid = grid.child(row_el);
    }

    let w_key = weak.clone();
    let w_mouse = weak.clone();
    let mut box_el = v_flex()
        .id("symbol-grid-nav")
        .tab_index(0)
        .size_full()
        .overflow_y_scrollbar()
        .p_2()
        .pr(px(super::super::DIALOG_SCROLLBAR_GUTTER_PX))
        .child(grid)
        .on_mouse_down(MouseButton::Left, move |_, window, app| {
            let _ = w_mouse.update(app, |view, cx| {
                if let Some(focus) = view.dialog_host.symbol_grid_focus.clone() {
                    window.focus(&focus, cx);
                }
            });
        })
        .on_key_down(move |ev: &KeyDownEvent, window, app| {
            let key = ev.keystroke.key.as_str();
            let step = match key {
                "left" | "arrowleft" => Some((0, -1)),
                "right" | "arrowright" => Some((0, 1)),
                "up" | "arrowup" => Some((-1, 0)),
                "down" | "arrowdown" => Some((1, 0)),
                _ => None,
            };
            let _ = w_key.update(app, |view, cx| {
                if let Some((dr, dc)) = step {
                    view.dialog_host.insert_symbol.select_by_arrow(dr, dc);
                    window.prevent_default();
                    cx.notify();
                } else if key == "enter" || key == "return" {
                    window.prevent_default();
                    super::super::confirm_and_close_dialog(
                        view,
                        ActiveDialog::InsertSymbol,
                        window,
                        cx,
                    );
                }
            });
        });
    if let Some(focus) = &ws.dialog_host.symbol_grid_focus {
        box_el = box_el.track_focus(focus);
    }
    div()
        .w_full()
        .max_h(px(210.0))
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .overflow_hidden()
        .child(box_el)
        .into_any_element()
}

// --- Go To Dialog Builder ---

pub(in super::super) fn build_go_to_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.go_to;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let cur_kind = st.target_kind;
    let vis = ws.state.chrome.feature_visibility;
    let mut icon_bar = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for kind in GoToTargetKind::ALL
        .into_iter()
        .filter(|&k| vis.is_goto_target_visible(k))
    {
        let w = weak.clone();
        let selected = cur_kind == kind;
        let label = cat.translate(kind.label_key());
        let btn = Button::new(SharedString::from(format!("goto-kind-{kind:?}")))
            .small()
            .w(px(36.0))
            .h(px(30.0))
            .p_0()
            .icon(lucide_15_icon(kind.icon()))
            .tooltip(label);
        let btn = if selected {
            btn.primary()
        } else {
            btn.outline()
        };
        icon_bar = icon_bar.child(btn.on_click(move |_, window, app| {
            let _ = w.update(app, |view, cx| {
                let host = &mut view.dialog_host;
                host.go_to.switch_target(
                    kind,
                    &mut host.go_to_last_values,
                    &mut host.go_to_last_target,
                );
                let val = host.go_to.input_text.clone();
                host.set_input_text("goto.value", &val, window, cx);
                cx.notify();
            });
        }));
    }

    let mut panel_col = v_flex()
        .w_full()
        .min_w_0()
        .flex_1()
        .justify_between()
        .gap_2p5();
    let mut top_section = v_flex()
        .w_full()
        .min_w_0()
        .gap_2()
        .child(section_heading(
            format!(
                "{}: {}",
                cat.translate("dialogs.goTo.targetKind"),
                cat.translate(cur_kind.label_key())
            ),
            cx,
        ))
        .child(icon_bar);

    if cur_kind.uses_object_list() {
        let items = st
            .objects_by_kind
            .get(&cur_kind)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mut list = v_flex()
            .size_full()
            .p_1p5()
            .pr(px(super::super::DIALOG_SCROLLBAR_GUTTER_PX))
            .gap_1()
            .overflow_y_scrollbar();
        if items.is_empty() {
            list = list.child(
                div()
                    .p_2()
                    .text_xs()
                    .line_height(gpui_kit::relative(1.4))
                    .text_color(cx.theme().muted_foreground)
                    .child("—"),
            );
        } else {
            for (idx, item) in items.iter().enumerate() {
                let w_sel = weak.clone();
                let selected = st.selected_object_index == Some(idx);
                let target_val = item.target_value.clone();
                let row = h_flex()
                    .id(SharedString::from(format!("goto-obj-{idx}")))
                    .flex_row_dir(cx)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(if selected {
                        cx.theme().primary
                    } else {
                        cx.theme().background
                    })
                    .text_color(if selected {
                        cx.theme().primary_foreground
                    } else {
                        cx.theme().foreground
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .line_height(gpui_kit::relative(1.4))
                            .truncate()
                            .child(item.label.clone()),
                    )
                    .when(!item.detail.is_empty(), |this| {
                        this.child(
                            div()
                                .flex_none()
                                .text_xs()
                                .line_height(gpui_kit::relative(1.4))
                                .opacity(0.8)
                                .child(item.detail.clone()),
                        )
                    })
                    .on_click(move |_, window, app| {
                        let _ = w_sel.update(app, |view, cx| {
                            view.dialog_host.go_to.selected_object_index = Some(idx);
                            view.dialog_host.go_to.input_text = target_val.clone();
                            view.dialog_host
                                .go_to_last_values
                                .insert(cur_kind, target_val.clone());
                            view.dialog_host
                                .set_input_text("goto.value", &target_val, window, cx);
                            view.dialog_host.go_to.validation_error = None;
                            cx.notify();
                        });
                    });
                list = list.child(row);
            }
        }
        top_section = top_section.child(
            div()
                .w_full()
                .h(px(160.0))
                .flex_shrink_0()
                .border_1()
                .border_color(cx.theme().border)
                .rounded_md()
                .overflow_hidden()
                .child(list),
        );
    } else {
        let goto_value_control = super::super::steppers_previews::wrap_numeric_input_with_scroll(
            weak.clone(),
            host,
            "goto.value",
            None,
            super::super::steppers_previews::StepperValueKind::Integer {
                step: 1,
                min: 1,
                max: 100_000,
            },
            crate::measurement::MeasurementSystem::Metric,
        );
        top_section = top_section
            .child(form_row(
                cat.translate("dialogs.goTo.valueLabel"),
                goto_value_control,
                cx,
            ))
            .child(
                div()
                    .text_xs()
                    .line_height(gpui_kit::relative(1.4))
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("dialogs.goTo.hintNumber")),
            );
    }

    let w_prev = weak.clone();
    let w_next = weak.clone();
    let w_ok = weak.clone();
    let w_close = weak;
    let action_row = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .justify_between()
        .items_center()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_2()
                .child(
                    super::super::mnemonics::button_with_mnemonic(
                        "goto-prev",
                        Some('P'),
                        &cat.translate("dialogs.goTo.previous"),
                        super::super::mnemonics::current_dialog_show_mnemonics(),
                        cx,
                    )
                    .icon(lucide_15_icon(IconName::ChevronLeft))
                    .small()
                    .outline()
                    .on_click(move |_, window, app| {
                        let _ = w_prev.update(app, |view, cx| {
                            run_go_to_step(view, false, window, cx);
                        });
                    }),
                )
                .child(
                    super::super::mnemonics::button_with_mnemonic(
                        "goto-next",
                        Some('N'),
                        &cat.translate("dialogs.goTo.next"),
                        super::super::mnemonics::current_dialog_show_mnemonics(),
                        cx,
                    )
                    .icon(lucide_15_icon(IconName::ChevronRight))
                    .small()
                    .outline()
                    .on_click(move |_, window, app| {
                        let _ = w_next.update(app, |view, cx| {
                            run_go_to_step(view, true, window, cx);
                        });
                    }),
                ),
        )
        .child(
            super::super::mnemonics::button_with_mnemonic(
                "dlg-ok",
                Some('G'),
                &cat.translate("dialogs.goTo.dialogTitle"),
                super::super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .icon(lucide_15_icon(IconName::TextSearch))
            .small()
            .primary()
            .on_click(move |_, window, app| {
                let _ = w_ok.update(app, |view, cx| {
                    super::super::confirm_and_close_dialog(view, ActiveDialog::GoTo, window, cx);
                });
            }),
        );

    panel_col = panel_col.child(top_section).child(action_row);
    body.push(scrollable_tab_panel(
        "goto-tab-scroll",
        vec![panel_col.into_any_element()],
    ));

    let footer = dialog_footer_close_only(cat, cx, move |window, app| {
        let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
    });
    (body, footer)
}

pub(in super::super) fn run_go_to_step(
    ws: &mut AppWorkspaceView,
    next: bool,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let cmd = ws.dialog_host.go_to.build_step_command(next);
    match apply_dialog_commands(ws, &[cmd], window, cx) {
        Ok(()) => {
            ws.dialog_host.go_to.validation_error = None;
            ws.scroll_to_caret_after_navigation();
        }
        Err(err) => {
            ws.dialog_host.go_to.validation_error = Some(err);
        }
    }
    cx.notify();
}

pub(super) fn docprops_metadata_field_specs(
    st: &DocumentPropertiesDialogState,
) -> [DocPropsFieldSpec; 6] {
    let ro = st.is_read_only;
    [
        DocPropsFieldSpec {
            label_key: "dialogs.docProps.title",
            input_key: "docprops.title",
            disabled: ro,
        },
        DocPropsFieldSpec {
            label_key: "dialogs.docProps.subject",
            input_key: "docprops.subject",
            disabled: ro,
        },
        DocPropsFieldSpec {
            label_key: "dialogs.docProps.author",
            input_key: "docprops.author",
            disabled: ro,
        },
        DocPropsFieldSpec {
            label_key: "dialogs.docProps.category",
            input_key: "docprops.category",
            disabled: ro,
        },
        DocPropsFieldSpec {
            label_key: "dialogs.docProps.keywords",
            input_key: "docprops.keywords",
            disabled: ro,
        },
        DocPropsFieldSpec {
            label_key: "dialogs.docProps.description",
            input_key: "docprops.description",
            disabled: ro,
        },
    ]
}

pub(in super::super) fn build_document_properties_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.document_properties;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    if st.is_read_only {
        body.extend(info_banner(
            Some(&cat.translate("dialogs.docProps.readOnlyNote")),
            cx,
        ));
    }

    let mut scroll_items = Vec::new();
    scroll_items.push(section_heading(
        cat.translate("dialogs.docProps.metadataSection"),
        cx,
    ));
    let [title, subject, author, category, keywords, description] =
        docprops_metadata_field_specs(st);
    let render_stacked_field = |spec: DocPropsFieldSpec| {
        v_flex()
            .w_full()
            .min_w_0()
            .gap_0p5()
            .child(
                div()
                    .text_xs()
                    .line_height(gpui_kit::relative(1.4))
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate(spec.label_key)),
            )
            .child(input_control_full_width_disabled(
                host,
                spec.input_key,
                spec.disabled,
            ))
            .into_any_element()
    };
    let fpn_control = if st.is_read_only {
        input_control_full_width_disabled(host, "docprops.first_page_number", true)
    } else {
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "docprops.first_page_number",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: 1,
                    max: 10_000,
                },
                system: ws.state.measurement_system,
                width_px: 156.0,
                cat,
            },
            cx,
        )
    };
    scroll_items.push(
        v_flex()
            .w_full()
            .min_w_0()
            .gap_1()
            .child(form_grid_pair(
                render_stacked_field(title),
                render_stacked_field(subject),
                cx,
            ))
            .child(form_grid_pair(
                render_stacked_field(author),
                render_stacked_field(category),
                cx,
            ))
            .child(form_grid_pair(
                render_stacked_field(keywords),
                render_stacked_field(description),
                cx,
            ))
            .child(form_row(
                cat.translate("dialogs.docProps.firstPageNumber"),
                fpn_control,
                cx,
            ))
            .into_any_element(),
    );
    if !st.edition_extra_fields.is_empty() {
        scroll_items.push(section_heading("Smart Assembly", cx));
        for (idx, field) in st.edition_extra_fields.iter().enumerate() {
            let key = match idx {
                0 => "docprops.edition.0",
                1 => "docprops.edition.1",
                2 => "docprops.edition.2",
                _ => continue,
            };
            scroll_items.push(
                v_flex()
                    .w_full()
                    .min_w_0()
                    .gap_0p5()
                    .child(
                        div()
                            .text_xs()
                            .line_height(gpui_kit::relative(1.4))
                            .text_color(cx.theme().muted_foreground)
                            .child(field.label.clone()),
                    )
                    .child(input_control_full_width_disabled(
                        host,
                        key,
                        st.is_read_only,
                    ))
                    .when(!field.hint.is_empty(), |col| {
                        col.child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(field.hint.clone()),
                        )
                    })
                    .into_any_element(),
            );
        }
    }
    build_document_properties_custom_section(&mut scroll_items, st, host, weak.clone(), cat, cx);
    scroll_items.push(render_docprops_timestamps_and_stats(st, cat, cx));

    body.push(
        v_flex()
            .id("docprops-body-scroll")
            .w_full()
            .min_w_0()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scrollbar()
            .pl(px(3.0))
            .pt(px(2.0))
            .pr(px(super::super::DIALOG_SCROLLBAR_GUTTER_PX))
            .pb_2()
            .gap_1p5()
            .children(scroll_items)
            .into_any_element(),
    );

    let footer = if st.is_read_only {
        dialog_footer_close_only(cat, cx, move |window, app| {
            let _ = weak.update(app, |view, cx| close_active_modal(view, window, cx));
        })
    } else {
        let w_ok = weak.clone();
        let w_cancel = weak;
        dialog_footer_ok_cancel(
            cat,
            cx,
            move |window, app| {
                let _ = w_ok.update(app, |view, cx| {
                    let c = catalog(view.state.session.locale());
                    for field in &view.dialog_host.document_properties.edition_extra_fields {
                        if let Err(err) = view
                            .state
                            .edition_hooks
                            .validate_document_property_extra(&field.key, &field.value)
                        {
                            view.dialog_host.document_properties.validation_error = Some(err);
                            cx.notify();
                            return;
                        }
                    }
                    if view
                        .dialog_host
                        .document_properties
                        .external_target_path
                        .is_some()
                    {
                        let hooks = std::sync::Arc::clone(&view.state.edition_hooks);
                        match view.dialog_host.document_properties.save_external_docx(
                            &view.state.session,
                            hooks.as_ref(),
                            c,
                        ) {
                            Ok(()) => {
                                view.state.chrome.set_status_banner(
                                    crate::state::StatusBannerKind::Success,
                                    "Linked document properties saved.",
                                );
                                close_active_modal(view, window, cx);
                            }
                            Err(err) => {
                                view.dialog_host.document_properties.validation_error = Some(err);
                                cx.notify();
                            }
                        }
                        return;
                    }
                    view.dialog_host
                        .document_properties
                        .sync_edition_extra_into_custom_props();
                    match view.dialog_host.document_properties.to_command(c) {
                        Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                        Err(err) => {
                            view.dialog_host.document_properties.validation_error = Some(err);
                            cx.notify();
                        }
                    }
                });
            },
            move |window, app| {
                let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
            },
        )
    };
    (body, footer)
}
