use super::*;

pub(super) fn append_design_colors_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let cat = catalog(data.locale);
    let items: Vec<(ThemePresetInfo, String, bool)> = THEME_PRESETS
        .iter()
        .map(|p| {
            (
                *p,
                cat.translate(p.label_key),
                data.active_color_scheme == Some(p.id),
            )
        })
        .collect();
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for (preset, label, active) in &items {
            let p = *preset;
            let text = label.clone();
            let d = Rc::clone(&dispatch);
            sub = sub.item(
                PopupMenuItem::element(move |_, cx| {
                    h_flex()
                        .flex_row_dir(cx)
                        .gap_2()
                        .items_center()
                        .child(theme_swatch_strip(&p, 6, cx))
                        .child(div().text_xs().child(text.clone()))
                })
                .checked(*active)
                .disabled(!enabled)
                .on_click(move |_, win, app| {
                    d(
                        "design.colors",
                        Some(Value::String(p.id.to_owned())),
                        win,
                        app,
                    );
                }),
            );
        }
        sub
    })
}

pub(super) fn append_design_fonts_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let cat = catalog(data.locale);
    let items: Vec<(ThemePresetInfo, String, bool)> = THEME_PRESETS
        .iter()
        .map(|p| {
            let text = format!(
                "{} — {} / {}",
                cat.translate(p.label_key),
                p.major_latin,
                p.minor_latin
            );
            (*p, text, data.active_font_scheme == Some(p.id))
        })
        .collect();
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for (preset, text, active) in &items {
            let p = *preset;
            let d = Rc::clone(&dispatch);
            sub = sub.item(
                PopupMenuItem::new(text.clone())
                    .checked(*active)
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d(
                            "design.fonts",
                            Some(Value::String(p.id.to_owned())),
                            win,
                            app,
                        );
                    }),
            );
        }
        sub
    })
}

pub(super) fn append_string_presets_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    presets: Vec<(&'static str, String)>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let slot_id = slot.descriptor.id;
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for (val_str, label) in &presets {
            let d = Rc::clone(&dispatch);
            let val = Value::String((*val_str).to_owned());
            sub = sub.item(
                PopupMenuItem::new(label.clone())
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d(slot_id, Some(val.clone()), win, app);
                    }),
            );
        }
        sub
    })
}

pub(super) fn append_shape_color_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let cat = catalog(data.locale);
    let slot_id = slot.descriptor.id;
    let clear_label = if slot_id == "shape.fillColor" {
        cat.translate("shape.pane.noFill")
    } else {
        cat.translate("shape.pane.noOutline")
    };
    let swatches: Vec<(String, &'static str, u32)> = shading_color_swatches()
        .iter()
        .map(|s| (cat.translate(s.label_key), s.payload, s.rgb_hex))
        .collect();
    let dispatch = Rc::clone(&data.on_slot);
    let open_picker = data.on_open_color_picker.clone();
    let more_label = cat.translate("colorPicker.moreColors");
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        let d_clr = Rc::clone(&dispatch);
        sub = sub
            .item(
                PopupMenuItem::new(clear_label.clone())
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d_clr(slot_id, Some(Value::String("clear".to_owned())), win, app);
                    }),
            )
            .separator();
        for (label, payload, rgb_hex) in &swatches {
            let d = Rc::clone(&dispatch);
            let val = Value::String((*payload).to_owned());
            let hex = *rgb_hex;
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
                            .bg(gpui_kit::rgb(hex)),
                    )
                    .child(div().text_xs().child(text.clone()))
            })
            .disabled(!enabled)
            .on_click(move |_, win, app| {
                d(slot_id, Some(val.clone()), win, app);
            });
            sub = sub.item(item);
        }
        if let Some(picker) = open_picker.clone() {
            sub = sub.separator().item(
                PopupMenuItem::new(more_label.clone())
                    .icon(lucide_15_icon(IconName::Palette))
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        picker(
                            crate::ui::dialogs::color_picker::ColorPickerTarget::Slot(slot_id),
                            None,
                            win,
                            app,
                        );
                    }),
            );
        }
        sub
    })
}

pub(super) fn append_page_color_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let cat = catalog(data.locale);
    let swatches: Vec<(String, &'static str, u32)> = page_color_swatches()
        .iter()
        .map(|s| (cat.translate(s.label_key), s.payload, s.rgb_hex))
        .collect();
    let dispatch = Rc::clone(&data.on_slot);
    let open_picker = data.on_open_color_picker.clone();
    let more_label = cat.translate("colorPicker.moreColors");
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for (label, payload, rgb_hex) in &swatches {
            let d = Rc::clone(&dispatch);
            let val = Value::String((*payload).to_owned());
            let hex = *rgb_hex;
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
                            .bg(gpui_kit::rgb(hex)),
                    )
                    .child(div().text_xs().child(text.clone()))
            })
            .disabled(!enabled)
            .on_click(move |_, win, app| {
                d("design.pageColor", Some(val.clone()), win, app);
            });
            sub = sub.item(item);
        }
        if let Some(picker) = open_picker.clone() {
            sub = sub.separator().item(
                PopupMenuItem::new(more_label.clone())
                    .icon(lucide_15_icon(IconName::Palette))
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        picker(
                            crate::ui::dialogs::color_picker::ColorPickerTarget::Slot(
                                "design.pageColor",
                            ),
                            None,
                            win,
                            app,
                        );
                    }),
            );
        }
        sub
    })
}

pub(super) fn append_columns_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let cat = catalog(data.locale);
    let presets = column_presets(cat);
    let more_label = cat.translate("layout.columnsMore");
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for (key, label) in &presets {
            let d = Rc::clone(&dispatch);
            let val = Value::String((*key).to_owned());
            sub = sub.item(
                PopupMenuItem::new(label.clone())
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d("layout.columns", Some(val.clone()), win, app);
                    }),
            );
        }
        let d_more = Rc::clone(&dispatch);
        sub = sub.separator().item(
            PopupMenuItem::new(more_label.clone())
                .disabled(!enabled)
                .on_click(move |_, win, app| {
                    d_more("layout.pageSetup", None, win, app);
                }),
        );
        sub
    })
}

pub(super) fn append_line_numbers_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let cat = catalog(data.locale);
    let presets = line_numbers_presets(cat);
    let options_label = cat.translate("dialogs.lineNumbers.options");
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for (key, label) in &presets {
            let d = Rc::clone(&dispatch);
            let val = Value::String((*key).to_owned());
            sub = sub.item(
                PopupMenuItem::new(label.clone())
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d("layout.lineNumbers", Some(val.clone()), win, app);
                    }),
            );
        }
        let d_opts = Rc::clone(&dispatch);
        sub = sub.separator().item(
            PopupMenuItem::new(options_label.clone())
                .disabled(!enabled)
                .on_click(move |_, win, app| {
                    d_opts("layout.lineNumbers", None, win, app);
                }),
        );
        sub
    })
}

pub(super) fn append_citation_style_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let active = data.citation_style;
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for style in [
            CitationStyle::Apa,
            CitationStyle::Mla,
            CitationStyle::Chicago,
            CitationStyle::Ieee,
            CitationStyle::Harvard,
            CitationStyle::Iso690,
        ] {
            let d = Rc::clone(&dispatch);
            let id = style.as_id_str().to_owned();
            sub = sub.item(
                PopupMenuItem::new(style.display_name())
                    .checked(style == active)
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d(
                            "bibliography.style",
                            Some(Value::String(id.clone())),
                            win,
                            app,
                        );
                    }),
            );
        }
        sub
    })
}

pub(super) fn append_table_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    let loc = data.locale;
    menu.submenu(slot.label.clone(), window, cx, move |sub, _, cx| {
        crate::ui::dialogs::shell_dialogs::populate_table_grid_popup_menu(
            sub,
            enabled,
            catalog(loc),
            Rc::clone(&dispatch),
            cx,
        )
    })
}

pub(super) fn append_templates_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let templates = data.personal_templates.clone();
    let browse_label = data.browse_label.clone();
    let on_slot = Rc::clone(&data.on_slot);
    let on_tpl_path = Rc::clone(&data.on_new_from_template_path);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        let d = Rc::clone(&on_slot);
        sub = sub.item(
            PopupMenuItem::new(browse_label.clone())
                .icon(lucide_15_icon(slot_icon("file.newFromTemplate")))
                .disabled(!enabled)
                .on_click(move |_, win, app| d("file.newFromTemplate", None, win, app)),
        );
        sub = sub.separator();
        for path in &templates {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Template.dotx")
                .to_owned();
            let cb = Rc::clone(&on_tpl_path);
            let p = path.clone();
            sub = sub.item(
                PopupMenuItem::new(name)
                    .icon(lucide_15_icon(IconName::LayoutTemplate))
                    .on_click(move |_, win, app| cb(p.clone(), win, app)),
            );
        }
        sub
    })
}

pub(super) fn append_file_recent_submenu(
    menu: PopupMenu,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    if data.recent_files.is_empty() {
        return menu;
    }
    let recents = data.recent_files.clone();
    let on_recent = Rc::clone(&data.on_open_recent);
    menu.separator().submenu(
        data.recent_label.clone(),
        window,
        cx,
        move |mut sub, win, _| {
            let (popup_max_w, text_max_w) = resolve_recent_submenu_max_widths_px(
                f32::from(win.viewport_size().width),
                f32::from(win.rem_size()),
            );
            sub = sub.max_w(px(popup_max_w));
            for path in &recents {
                let (name_owned, path_owned) = format_recent_menu_entry(path);
                let cb = Rc::clone(&on_recent);
                let p = path.clone();
                sub = sub.item(
                    PopupMenuItem::element(move |_, _| {
                        let name_line = name_owned.clone();
                        let path_line = path_owned.clone();
                        v_flex()
                            .max_w(px(text_max_w))
                            .overflow_hidden()
                            .gap_0p5()
                            .py_0p5()
                            .child(
                                div()
                                    .w_full()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis_middle()
                                    .text_sm()
                                    .line_height(gpui_kit::relative(1.35))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(name_line),
                            )
                            .when(!path_line.is_empty(), |col| {
                                col.child(
                                    div()
                                        .w_full()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis_middle()
                                        .text_xs()
                                        .line_height(gpui_kit::relative(1.35))
                                        .opacity(0.72)
                                        .child(path_line),
                                )
                            })
                    })
                    .icon(lucide_15_icon(IconName::FileText))
                    .on_click(move |_, win, app| cb(p.clone(), win, app)),
                );
            }
            sub
        },
    )
}

pub(super) fn append_view_toolbars_submenu(
    menu: PopupMenu,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let show_standard = data.show_standard;
    let show_formatting = data.show_formatting;
    let show_reviewing = data.show_reviewing;
    let show_redaction = data.show_redaction;
    let allow_reviewing = data.feature_visibility.is_enabled(FeatureGroup::Reviewing);
    let allow_redaction = data
        .feature_visibility
        .is_enabled(FeatureGroup::SecurityPrivacy);
    let std_label = data.toolbar_standard_label.clone();
    let fmt_label = data.toolbar_formatting_label.clone();
    let rev_label = data.toolbar_reviewing_label.clone();
    let red_label = data.toolbar_redaction_label.clone();
    let reset_label = data.toolbar_reset_positions_label.clone();
    let on_toggle = Rc::clone(&data.on_toggle_toolbar);
    let on_reset = Rc::clone(&data.on_reset_toolbar_rows);
    menu.separator()
        .submenu(data.toolbars_label.clone(), window, cx, move |sub, _, _| {
            let toggle_std = Rc::clone(&on_toggle);
            let toggle_fmt = Rc::clone(&on_toggle);
            let toggle_rev = Rc::clone(&on_toggle);
            let toggle_red = Rc::clone(&on_toggle);
            let reset_cb = Rc::clone(&on_reset);
            let mut popup = sub
                .item(
                    PopupMenuItem::new(std_label.clone())
                        .checked(show_standard)
                        .on_click(move |_, win, app| {
                            toggle_std(ClassicToolbarKind::Standard, win, app);
                        }),
                )
                .item(
                    PopupMenuItem::new(fmt_label.clone())
                        .checked(show_formatting)
                        .on_click(move |_, win, app| {
                            toggle_fmt(ClassicToolbarKind::Formatting, win, app);
                        }),
                );
            if allow_reviewing {
                popup = popup.item(
                    PopupMenuItem::new(rev_label.clone())
                        .checked(show_reviewing)
                        .on_click(move |_, win, app| {
                            toggle_rev(ClassicToolbarKind::Reviewing, win, app);
                        }),
                );
            }
            if allow_redaction {
                popup = popup.item(
                    PopupMenuItem::new(red_label.clone())
                        .checked(show_redaction)
                        .on_click(move |_, win, app| {
                            toggle_red(ClassicToolbarKind::Redaction, win, app);
                        }),
                );
            }
            popup
                .separator()
                .item(
                    PopupMenuItem::new(reset_label.clone()).on_click(move |_, win, app| {
                        reset_cb(win, app);
                    }),
                )
        })
}

/// Renders Mode 2 Chrome: Top `Role::MenuBar` + toggleable `Standard` and `Formatting` toolbars.
#[must_use]
pub fn render_classic_chrome(
    props: &ClassicChromeProps<'_>,
    cx: &mut Context<AppWorkspaceView>,
) -> AnyElement {
    let vis = props.state.chrome.feature_visibility;
    let menu_headers = HostChromeRouter::visible_classic_menu_headers_for_chrome(
        &props.state.session,
        &props.state.chrome,
    );
    let toolbars = visible_classic_toolbars(&props.state.session, &props.state.chrome);
    let cat = catalog(props.state.session.locale());
    let menu_bar_label = cat.translate("titleBar.menuBarAriaLabel");
    let is_rtl = LayoutDirection::global(cx).is_rtl();

    let mut menu_bar = h_flex()
        .id("classic-menu-bar")
        .track_focus(&props.menu_host.bar_focus_handle)
        .flex_row_dir(cx)
        .role(Role::MenuBar)
        .aria_label(menu_bar_label)
        .w_full()
        .px_3()
        .py_1()
        .gap_1p5()
        .items_center()
        .bg(props.tokens.ribbon_tab_bar_bg)
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .on_action(cx.listener(|view, _: &SelectLeft, window, cx| {
            view.handle_classic_menu_action(-1, window, cx);
        }))
        .on_action(cx.listener(|view, _: &SelectRight, window, cx| {
            view.handle_classic_menu_action(1, window, cx);
        }))
        .on_action(cx.listener(|view, _: &Cancel, window, cx| {
            view.close_classic_menu_to_canvas(window, cx);
        }))
        .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
            view.handle_classic_menu_key_down(event, window, cx);
        }));

    for (idx, menu) in menu_headers.iter().enumerate() {
        let (clean_label, _) = parse_mnemonic(&menu.label);
        let trigger = render_classic_menu_trigger(
            idx,
            menu.id,
            &menu.label,
            props.menu_host,
            is_rtl,
            props.show_mnemonics,
            cx,
        );
        menu_bar = menu_bar.child(wrap_help_target(
            trigger,
            props.help_registry,
            HelpTarget::ClassicMenu(menu.id),
            HELP_PRIORITY_CONTROL,
            clean_label,
        ));
    }
    let master_subdocs = if vis.is_enabled(FeatureGroup::LargeDocuments) {
        rocx_store::list_master_subdocs(props.state.session.package())
    } else {
        Vec::new()
    };
    menu_bar = menu_bar
        .child(div().flex_1())
        .when(!master_subdocs.is_empty(), |bar| {
            bar.child(wrap_help_target(
                render_master_subdocs_menu_button(
                    "classic-master-subdocs-btn",
                    props.state.session.locale(),
                    props.state.session.lifecycle().source_path.as_deref(),
                    &master_subdocs,
                    Rc::clone(&props.on_open_master_subdoc),
                    cx,
                ),
                props.help_registry,
                HelpTarget::Slot("master.manage"),
                HELP_PRIORITY_CONTROL,
                cat.translate("desktop.masterBarButton"),
            ))
        })
        .child(wrap_help_target(
            render_editor_mode_menu(
                "classic-editor-mode-btn",
                &props.state.session,
                vis.is_enabled(FeatureGroup::Reviewing),
                Rc::clone(&props.slot_ctx.on_slot),
                cx,
            ),
            props.help_registry,
            HelpTarget::Slot("view.editorMode"),
            HELP_PRIORITY_CONTROL,
            cat.translate("view.editorMode"),
        ));

    let mut container = v_flex()
        .id("classic-chrome-root")
        .flex_none()
        .w_full()
        .bg(props.tokens.ribbon_strip_bg)
        .child(menu_bar);

    if let Some(tr) = props.toolbar_rows {
        if let Ok(mut guard) = tr.row_bounds.try_borrow_mut() {
            guard.clear();
        }
        if let Ok(mut guard) = tr.bar_bounds.try_borrow_mut() {
            guard.clear();
        }
    }
    let active_row_drop = props
        .toolbar_rows
        .and_then(|tr| tr.drag_state.as_ref())
        .filter(|d| d.active)
        .and_then(|d| d.target);

    let sanitized_rows = sanitize_classic_toolbar_rows(&props.state.chrome.classic_toolbar_rows);
    let mut visible_rows: Vec<(usize, Vec<&ProjectedClassicToolbar>)> = Vec::new();
    for (row_idx, row_ids) in sanitized_rows.iter().enumerate() {
        let row_tbs: Vec<&ProjectedClassicToolbar> = row_ids
            .iter()
            .filter_map(|id| toolbars.iter().find(|tb| tb.id == id.as_str()))
            .collect();
        if !row_tbs.is_empty() {
            visible_rows.push((row_idx, row_tbs));
        }
    }

    for (render_idx, (row_idx, row_tbs)) in visible_rows.iter().enumerate() {
        if active_row_drop == Some(ToolbarDropTarget::InsertNewRow { row_idx: *row_idx }) {
            container = container.child(div().w_full().h(px(2.0)).bg(cx.theme().primary));
        }

        let is_solo = row_tbs.len() == 1;
        let mut dock_row = h_flex()
            .id(SharedString::from(format!("classic-toolbar-row-{row_idx}")))
            .relative()
            .flex_row_dir(cx)
            .flex_wrap()
            .w_full()
            .items_center()
            .bg(props.tokens.ribbon_strip_bg)
            .border_b_1()
            .border_color(props.tokens.ribbon_border);

        for (col_idx, tb) in row_tbs.iter().enumerate() {
            if active_row_drop
                == Some(ToolbarDropTarget::InsertInRow {
                    row_idx: *row_idx,
                    col_idx,
                })
            {
                dock_row = dock_row.child(render_toolbar_drop_bar(cx));
            }
            if col_idx > 0 {
                dock_row = dock_row.child(
                    div()
                        .flex_none()
                        .w(px(1.0))
                        .h(px(18.0))
                        .mx(px(2.0))
                        .bg(props.tokens.ribbon_border),
                );
            }
            let seg = super::toolbar::render_classic_toolbar_segment(
                tb, *row_idx, col_idx, is_solo, props, cx,
            );
            dock_row = dock_row.child(wrap_help_target(
                seg,
                props.help_registry,
                HelpTarget::ClassicToolbar(tb.id),
                HELP_PRIORITY_CONTAINER,
                tb.label.clone(),
            ));
        }

        if active_row_drop
            == Some(ToolbarDropTarget::InsertInRow {
                row_idx: *row_idx,
                col_idx: row_tbs.len(),
            })
        {
            dock_row = dock_row.child(render_toolbar_drop_bar(cx));
        }

        if let Some(tr) = props.toolbar_rows {
            let row_bounds_rc = Rc::clone(&tr.row_bounds);
            let r_idx = *row_idx;
            dock_row = dock_row.child(
                canvas(
                    move |bounds, _, _| {
                        if let Ok(mut guard) = row_bounds_rc.try_borrow_mut() {
                            guard.push((r_idx, bounds));
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        }

        container = container.child(dock_row);

        if render_idx + 1 == visible_rows.len()
            && matches!(
                active_row_drop,
                Some(ToolbarDropTarget::InsertNewRow { row_idx: r }) if r > *row_idx
            )
        {
            container = container.child(div().w_full().h(px(2.0)).bg(cx.theme().primary));
        }
    }
    if !is_canvas_read_only(&props.state.session)
        && props.state.session.view_mode() != DocumentViewMode::Outline
    {
        if props.state.session.selection().selected_drawing().is_some()
            && !rocx_commands::selected_drawing_is_shape(&props.state.session)
            && !rocx_commands::selected_drawing_is_smartart(&props.state.session)
            && !rocx_commands::selected_drawing_is_media_or_ole(&props.state.session)
            && let Some(pic_row) = render_classic_contextual_toolbar_row(
                props,
                "picture",
                "classic-toolbar-picture",
                "classic-tb-pic",
                cx,
            )
        {
            container = container.child(pic_row);
        }
        if rocx_commands::selected_drawing_is_shape(&props.state.session)
            && let Some(shape_row) = render_classic_contextual_toolbar_row(
                props,
                "shape",
                "classic-toolbar-shape",
                "classic-tb-shape",
                cx,
            )
        {
            container = container.child(shape_row);
        }
        if matches!(
            props.state.session.selection().story(),
            rocx_store::StoryScope::HeaderFooter { .. }
        ) && let Some(hf_row) = render_classic_contextual_toolbar_row(
            props,
            "headerFooter",
            "classic-toolbar-header-footer",
            "classic-tb-hf",
            cx,
        ) {
            container = container.child(hf_row);
        }
        if crate::chrome_router::selection_in_equation(&props.state.session)
            && let Some(eq_row) = render_classic_contextual_toolbar_row(
                props,
                "equation",
                "classic-toolbar-equation",
                "classic-tb-eq",
                cx,
            )
        {
            container = container.child(eq_row);
        }
    }

    container.into_any_element()
}

pub(super) fn render_classic_contextual_toolbar_row(
    props: &ClassicChromeProps<'_>,
    tab_id: &'static str,
    row_id: &'static str,
    id_prefix: &'static str,
    cx: &App,
) -> Option<AnyElement> {
    let tab =
        HostChromeRouter::project_ribbon_tab(&props.state.session, &props.state.chrome, tab_id)?;
    let mut ctx = props.slot_ctx.clone();
    ctx.id_prefix = id_prefix;
    ctx.compact = true;

    let mut slot_map: BTreeMap<&'static str, ProjectedSlot> = BTreeMap::new();
    for group in tab.groups {
        for slot in group.slots {
            slot_map.insert(slot.descriptor.id, slot);
        }
    }
    let ordered_ids = resolve_toolbar_slots(tab_id, &props.state.chrome.toolbar_layouts);
    let projected_slots: Vec<ProjectedSlot> = ordered_ids
        .iter()
        .filter_map(|id| slot_map.remove(id))
        .collect();
    if projected_slots.is_empty() {
        return None;
    }
    let enabled_ids: Vec<String> = projected_slots
        .iter()
        .map(|s| s.descriptor.id.to_owned())
        .collect();

    let mut row = h_flex()
        .id(row_id)
        .flex_row_dir(cx)
        .flex_wrap()
        .role(Role::Toolbar)
        .aria_label(tab.label)
        .w_full()
        .px_3()
        .py_1()
        .gap_1p5()
        .items_center()
        .bg(props.tokens.ribbon_strip_bg)
        .border_b_1()
        .border_color(props.tokens.ribbon_border);

    row = append_customizable_toolbar_slots(
        row,
        ToolbarSlotSpec {
            toolbar_id: tab_id,
            slots: &projected_slots,
            enabled_ids: &enabled_ids,
            vis: &props.state.chrome.feature_visibility,
        },
        &ctx,
        props.toolbar_custom,
        cx,
    );
    if tab_id == "picture" && props.state.chrome.image_crop_mode {
        row = row.child(render_crop_mode_pill(
            "classic-pic",
            ctx.locale,
            &ctx.on_slot,
            cx,
        ));
    }
    Some(row.into_any_element())
}

pub(super) fn render_classic_menu_trigger(
    idx: usize,
    menu_id: &'static str,
    menu_label: &str,
    host: &ClassicMenuHostState,
    is_rtl: bool,
    show_mnemonics: bool,
    cx: &mut Context<AppWorkspaceView>,
) -> AnyElement {
    let is_open = host.bar.active_menu == Some(idx);
    let is_focused = host.bar.focused_menu == Some(idx) && host.bar.active_menu.is_none();
    let popup_to_render = is_open.then(|| host.open_popup.clone()).flatten();
    let trigger_focus = host.trigger_focus_handles.get(idx);
    let bounds_cell = host.trigger_bounds.get(idx).cloned();
    let trigger_bounds = bounds_cell.as_ref().and_then(|cell| cell.get());
    let popup_anchor = if is_rtl {
        Anchor::TopRight
    } else {
        Anchor::TopLeft
    };
    let attach_corner = if is_rtl {
        Anchor::BottomRight
    } else {
        Anchor::BottomLeft
    };
    let (clean_label, _) = parse_mnemonic(menu_label);
    let label_el = render_classic_mnemonic_label(menu_id, menu_label, show_mnemonics, cx);

    let mut btn = Button::new(SharedString::from(format!("classic-menu-{menu_id}")))
        .accessibility_label(clean_label)
        .ghost()
        .px_2p5()
        .open(is_open)
        .when(is_focused, |btn| btn.selected(true))
        .child(label_el)
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |view, _, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
                view.toggle_classic_menu_at(idx, window, cx);
            }),
        )
        .on_click(cx.listener(move |view, event: &ClickEvent, window, cx| {
            if should_activate_trigger_on_click(event) {
                view.toggle_classic_menu_at(idx, window, cx);
            }
        }));
    if let Some(handle) = trigger_focus {
        btn = btn.track_focus(handle);
    }

    let mut trigger_box = div()
        .id(SharedString::from(format!("classic-menu-wrap-{menu_id}")))
        .relative()
        .child(btn);
    if let Some(cell) = bounds_cell {
        trigger_box = trigger_box.child(
            canvas(move |bounds, _, _| cell.set(Some(bounds)), |_, _, _, _| {})
                .absolute()
                .inset_0()
                .size_full(),
        );
    }

    v_flex()
        .id(SharedString::from(format!("classic-menu-col-{menu_id}")))
        .relative()
        .when_else(is_rtl, |col| col.items_end(), |col| col.items_start())
        .child(trigger_box)
        .on_hover(cx.listener(move |view, hovered: &bool, window, cx| {
            if *hovered {
                view.hover_classic_menu_at(idx, window, cx);
            }
        }))
        .when_some(popup_to_render, |col, popup| {
            let mut placed = anchored()
                .anchor(popup_anchor)
                .snap_to_window_with_margin(px(CLASSIC_MENU_VIEWPORT_SNAP_MARGIN_PX));
            if let Some(tb) = trigger_bounds.filter(|b| b.size.height > px(0.0)) {
                placed = placed
                    .attach(tb, attach_corner)
                    .offset(point(px(0.0), px(CLASSIC_MENU_ATTACH_OFFSET_Y_PX)));
            } else {
                placed = placed.offset(point(px(0.0), px(CLASSIC_MENU_FALLBACK_OFFSET_Y_PX)));
            }
            col.child(
                deferred(placed.child(div().occlude().child(popup))).with_priority(POPUP_PRIORITY),
            )
        })
        .into_any_element()
}
