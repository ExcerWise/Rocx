use super::*;

pub(in super::super) fn build_drop_cap_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let host = &ws.dialog_host;
    let st = &host.drop_cap;
    let mode_idx = match st.mode {
        DropCapMode::None => 0,
        DropCapMode::Dropped => 1,
        DropCapMode::InMargin => 2,
    };
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    let mut form_items: Vec<AnyElement> = Vec::new();
    let w_mode = weak.clone();
    form_items.push(form_row(
        cat.translate("dropCap.title"),
        RadioGroup::horizontal("dropcap-mode")
            .selected_index(Some(mode_idx))
            .children([
                Radio::new("dropcap-none").label(cat.translate("dropCap.none")),
                Radio::new("dropcap-dropped").label(cat.translate("dropCap.dropped")),
                Radio::new("dropcap-margin").label(cat.translate("dropCap.inMargin")),
            ])
            .on_change(move |idx, _, app| {
                let _ = w_mode.update(app, |view, cx| {
                    view.dialog_host.drop_cap.mode = match *idx {
                        1 => DropCapMode::Dropped,
                        2 => DropCapMode::InMargin,
                        _ => DropCapMode::None,
                    };
                    view.dialog_host.drop_cap.validation_error = None;
                    cx.notify();
                });
            })
            .into_any_element(),
        cx,
    ));

    form_items.push(form_row(
        cat.translate("dropCap.font"),
        input_control(host, "dropcap.font", 220.0),
        cx,
    ));

    let lines_row = form_row(
        cat.translate("dropCap.linesToDrop"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "dropcap.lines",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: i32::from(DropCapSpec::MIN_LINES),
                    max: i32::from(DropCapSpec::MAX_LINES),
                },
                system: ws.state.measurement_system,
                width_px: 136.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    let chars_row = form_row(
        cat.translate("dropCap.charCount"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "dropcap.chars",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: i32::from(DropCapSpec::MIN_CHARS),
                    max: i32::from(DropCapSpec::MAX_CHARS),
                },
                system: ws.state.measurement_system,
                width_px: 136.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    form_items.push(form_grid_pair(lines_row, chars_row, cx));

    form_items.push(form_row(
        cat.translate("dropCap.distanceFromText"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "dropcap.distance",
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 1.0,
                    min_pt: 0.0,
                    max_pt: 72.0,
                },
                system: ws.state.measurement_system,
                width_px: 164.0,
                cat,
            },
            cx,
        ),
        cx,
    ));

    form_items.push(render_drop_cap_live_preview(st, cat, cx));
    body.push(scrollable_dialog_body("dropcap-body-scroll", form_items));
    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.drop_cap.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.drop_cap.validation_error = Some(err);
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

pub(super) fn render_line_numbers_restart_row(
    st: &LineNumbersDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let restart_idx = match st.restart {
        LineNumberRestart::NewPage => 0,
        LineNumberRestart::NewSection => 1,
        LineNumberRestart::Continuous => 2,
    };
    let w_restart = weak;
    form_row(
        cat.translate("dialogs.lineNumbers.restartMode"),
        RadioGroup::vertical("ln-restart")
            .selected_index(Some(restart_idx))
            .children([
                Radio::new("ln-page").label(cat.translate("dialogs.lineNumbers.restartEachPage")),
                Radio::new("ln-section")
                    .label(cat.translate("dialogs.lineNumbers.restartEachSection")),
                Radio::new("ln-cont").label(cat.translate("dialogs.lineNumbers.continuous")),
            ])
            .on_change(move |idx, _, app| {
                let _ = w_restart.update(app, |view, cx| {
                    view.dialog_host.line_numbers.restart = match *idx {
                        1 => LineNumberRestart::NewSection,
                        2 => LineNumberRestart::Continuous,
                        _ => LineNumberRestart::NewPage,
                    };
                    view.dialog_host.line_numbers.validation_error = None;
                    cx.notify();
                });
            })
            .into_any_element(),
        cx,
    )
}

pub(in super::super) fn build_line_numbers_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let host = &ws.dialog_host;
    let st = &host.line_numbers;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    let mut form_items: Vec<AnyElement> = Vec::new();
    let w_en = weak.clone();
    form_items.push(render_checkbox_line(
        "ln-enable",
        cat.translate("dialogs.lineNumbers.addLineNumbering"),
        st.enabled,
        move |checked, _, app| {
            let next = *checked;
            let _ = w_en.update(app, |view, cx| {
                view.dialog_host.line_numbers.enabled = next;
                view.dialog_host.line_numbers.validation_error = None;
                cx.notify();
            });
        },
    ));
    form_items.push(render_line_numbers_restart_row(st, weak.clone(), cat, cx));

    let start_row = form_row(
        cat.translate("dialogs.lineNumbers.startAt"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "ln.start",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: 1,
                    max: 32_767,
                },
                system: ws.state.measurement_system,
                width_px: 136.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    let count_row = form_row(
        cat.translate("dialogs.lineNumbers.countBy"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "ln.count_by",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: 1,
                    max: 100,
                },
                system: ws.state.measurement_system,
                width_px: 136.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    form_items.push(form_grid_pair(start_row, count_row, cx));

    form_items.push(form_row(
        cat.translate("dialogs.lineNumbers.fromText"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "ln.distance",
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 2.0,
                    min_pt: 0.0,
                    max_pt: 720.0,
                },
                system: ws.state.measurement_system,
                width_px: 164.0,
                cat,
            },
            cx,
        ),
        cx,
    ));

    let w_sup = weak.clone();
    form_items.push(render_checkbox_line(
        "ln-suppress",
        cat.translate("dialogs.lineNumbers.suppressParagraph"),
        st.suppress_paragraph,
        move |checked, _, app| {
            let next = *checked;
            let _ = w_sup.update(app, |view, cx| {
                view.dialog_host.line_numbers.suppress_paragraph = next;
                view.dialog_host.line_numbers.validation_error = None;
                cx.notify();
            });
        },
    ));
    form_items.push(render_line_numbers_live_preview(st, cat, cx));
    body.push(scrollable_dialog_body("linenum-body-scroll", form_items));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.line_numbers.validate_and_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.line_numbers.validation_error = Some(err);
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

pub(super) fn multilevel_preset_row(
    st: &MultilevelListDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    const PRESETS: [(&str, &str); 5] = [
        ("decimalOutline", "dialogs.multilevelList.presetDecimal"),
        (
            "headingChapter",
            "dialogs.multilevelList.presetHeadingChapter",
        ),
        (
            "chapterPrefix",
            "dialogs.multilevelList.presetChapterPrefix",
        ),
        ("legal", "dialogs.multilevelList.presetLegal"),
        ("romanAlpha", "dialogs.multilevelList.presetRomanAlpha"),
    ];
    let preset_opts: Vec<(&'static str, String)> = PRESETS
        .iter()
        .map(|&(id, key)| (id, cat.translate(key)))
        .collect();
    let current = PRESETS
        .iter()
        .map(|(id, _)| *id)
        .find(|&id| id == st.selected_preset)
        .unwrap_or("");
    let (labels, selected_idx) = dropdown_presets_with_custom(
        &preset_opts,
        &current,
        &cat.translate("dialogs.caption.labelOther"),
    );
    let dd = render_dropdown_index_selector(
        "ml-preset-dd",
        &labels,
        Some(selected_idx),
        220.0,
        move |idx, window, app| {
            if let Some(&(id, _)) = PRESETS.get(idx) {
                let _ = weak.update(app, |view, cx| {
                    view.dialog_host.multilevel_list.apply_preset(id);
                    view.dialog_host.sync_multilevel_inputs(window, cx);
                    cx.notify();
                });
            }
        },
        cx,
    );
    form_row(cat.translate("dialogs.multilevelList.presets"), dd, cx)
}

pub(super) fn multilevel_level_selector_row(
    st: &MultilevelListDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let labels: Vec<String> = (0..9_u8).map(|lvl| (lvl + 1).to_string()).collect();
    let selected_idx = usize::from(st.active_level.min(8));
    let dd = render_dropdown_index_selector(
        "ml-lvl-dd",
        &labels,
        Some(selected_idx),
        96.0,
        move |idx, window, app| {
            let lvl = (idx.min(8)) as u8;
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.multilevel_list.select_level(lvl);
                view.dialog_host.sync_multilevel_inputs(window, cx);
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("dialogs.multilevelList.level"), dd, cx)
}

pub(super) fn multilevel_num_fmt_dropdown(
    st: &MultilevelListDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    const NUM_FORMATS: [(&str, &str); 14] = [
        ("decimal", "1, 2, 3"),
        ("decimalZero", "01, 02, 03"),
        ("upperRoman", "I, II, III"),
        ("lowerRoman", "i, ii, iii"),
        ("upperLetter", "A, B, C"),
        ("lowerLetter", "a, b, c"),
        ("ordinal", "1st, 2nd, 3rd"),
        ("cardinalText", "One, Two, Three"),
        ("ordinalText", "First, Second, Third"),
        ("hex", "1, 2, ... A"),
        ("chicago", "*, †, ‡"),
        ("numberInDash", "- 1 -, - 2 -"),
        ("bullet", "•"),
        ("none", "(none)"),
    ];
    let idx = usize::from(st.active_level.min(8));
    let cur_fmt = st.levels[idx].num_fmt.clone();
    let label = NUM_FORMATS
        .iter()
        .find(|(k, _)| *k == cur_fmt)
        .map_or_else(|| cur_fmt.clone(), |(k, sample)| format!("{k} ({sample})"));
    let btn = Button::new("ml-num-fmt-dd")
        .label(label)
        .small()
        .outline()
        .icon(lucide_15_icon(IconName::ChevronDown))
        .dropdown_menu(move |mut menu, _, _| {
            for (fmt, sample) in NUM_FORMATS {
                let w = weak.clone();
                let active = cur_fmt == fmt;
                menu = menu.item(
                    PopupMenuItem::new(format!("{fmt} ({sample})"))
                        .checked(active)
                        .on_click(move |_, _, app| {
                            let _ = w.update(app, |view, cx| {
                                let i = usize::from(
                                    view.dialog_host.multilevel_list.active_level.min(8),
                                );
                                view.dialog_host.multilevel_list.levels[i].num_fmt = fmt.to_owned();
                                view.dialog_host.multilevel_list.selected_preset =
                                    "custom".to_owned();
                                cx.notify();
                            });
                        }),
                );
            }
            menu
        });
    form_row(
        cat.translate("dialogs.multilevelList.numFmt"),
        btn.into_any_element(),
        cx,
    )
}

pub(super) fn multilevel_link_style_dropdown(
    st: &MultilevelListDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let idx = usize::from(st.active_level.min(8));
    let cur_link = st.levels[idx].linked_style_id.clone();
    let no_link_lbl = cat.translate("dialogs.multilevelList.noLink");
    let active_lbl = cur_link.clone().unwrap_or_else(|| no_link_lbl.clone());
    let styles = st.available_styles.clone();
    let btn = Button::new("ml-link-style-dd")
        .label(active_lbl)
        .small()
        .outline()
        .icon(lucide_15_icon(IconName::ChevronDown))
        .dropdown_menu(move |mut menu, _, _| {
            let w_none = weak.clone();
            menu = menu.item(
                PopupMenuItem::new(no_link_lbl.clone())
                    .checked(cur_link.is_none())
                    .on_click(move |_, _, app| {
                        let _ = w_none.update(app, |view, cx| {
                            let i =
                                usize::from(view.dialog_host.multilevel_list.active_level.min(8));
                            view.dialog_host.multilevel_list.levels[i].linked_style_id = None;
                            cx.notify();
                        });
                    }),
            );
            menu = menu.separator();
            for sid in &styles {
                let w = weak.clone();
                let sid_owned = sid.clone();
                let checked = cur_link.as_deref() == Some(sid.as_str());
                menu = menu.item(PopupMenuItem::new(sid.clone()).checked(checked).on_click(
                    move |_, _, app| {
                        let _ = w.update(app, |view, cx| {
                            let i =
                                usize::from(view.dialog_host.multilevel_list.active_level.min(8));
                            view.dialog_host.multilevel_list.levels[i].linked_style_id =
                                Some(sid_owned.clone());
                            cx.notify();
                        });
                    },
                ));
            }
            menu
        });
    form_row(
        cat.translate("dialogs.multilevelList.linkStyle"),
        btn.into_any_element(),
        cx,
    )
}

pub(super) fn multilevel_restart_after_dropdown(
    st: &MultilevelListDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let idx = usize::from(st.active_level.min(8));
    let cur_restart = st.levels[idx].lvl_restart;
    let never_lbl = cat.translate("dialogs.multilevelList.restartNever");
    let level_word = cat.translate("dialogs.multilevelList.level");
    let cur_lbl = match cur_restart {
        Some(0) => never_lbl.clone(),
        Some(n) => format!("{level_word} {n}"),
        None if st.active_level > 0 => format!("{level_word} {}", st.active_level),
        None => never_lbl.clone(),
    };
    let active_lvl = st.active_level;
    let btn = Button::new("ml-restart-dd")
        .label(cur_lbl)
        .small()
        .outline()
        .icon(lucide_15_icon(IconName::ChevronDown))
        .dropdown_menu(move |mut menu, _, _| {
            let w_never = weak.clone();
            menu = menu.item(
                PopupMenuItem::new(never_lbl.clone())
                    .checked(cur_restart == Some(0))
                    .on_click(move |_, _, app| {
                        let _ = w_never.update(app, |view, cx| {
                            let i =
                                usize::from(view.dialog_host.multilevel_list.active_level.min(8));
                            view.dialog_host.multilevel_list.levels[i].lvl_restart = Some(0);
                            cx.notify();
                        });
                    }),
            );
            for parent in 1..=active_lvl {
                let w = weak.clone();
                menu = menu.item(
                    PopupMenuItem::new(format!("{level_word} {parent}"))
                        .checked(
                            cur_restart == Some(parent)
                                || (cur_restart.is_none() && parent == active_lvl),
                        )
                        .on_click(move |_, _, app| {
                            let _ = w.update(app, |view, cx| {
                                let i = usize::from(
                                    view.dialog_host.multilevel_list.active_level.min(8),
                                );
                                view.dialog_host.multilevel_list.levels[i].lvl_restart =
                                    Some(parent);
                                cx.notify();
                            });
                        }),
                );
            }
            menu
        });
    form_row(
        cat.translate("dialogs.multilevelList.restartAfter"),
        btn.into_any_element(),
        cx,
    )
}

pub(in super::super) fn build_multilevel_list_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let host = &ws.dialog_host;
    let st = &host.multilevel_list;
    let idx = usize::from(st.active_level.min(8));
    let is_lgl = st.levels[idx].is_lgl;

    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    let mut form_items: Vec<AnyElement> = Vec::new();
    form_items.push(multilevel_preset_row(st, weak.clone(), cat, cx));
    form_items.push(multilevel_level_selector_row(st, weak.clone(), cat, cx));

    let fmt_row = multilevel_num_fmt_dropdown(st, weak.clone(), cat, cx);
    let pattern_row = form_row(
        cat.translate("dialogs.multilevelList.lvlText"),
        input_control(host, "ml.lvl_text", 200.0),
        cx,
    );
    form_items.push(form_grid_pair(fmt_row, pattern_row, cx));

    let start_row = form_row(
        cat.translate("dialogs.multilevelList.startAt"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "ml.start",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: 0,
                    max: 999_999,
                },
                system: ws.state.measurement_system,
                width_px: 148.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    let restart_row = multilevel_restart_after_dropdown(st, weak.clone(), cat, cx);
    form_items.push(form_grid_pair(start_row, restart_row, cx));

    let left_row = form_row(
        cat.translate("dialogs.multilevelList.leftIndent"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "ml.left",
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 6.0,
                    min_pt: 0.0,
                    max_pt: 1584.0,
                },
                system: ws.state.measurement_system,
                width_px: 156.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    let hang_row = form_row(
        cat.translate("dialogs.multilevelList.hangingIndent"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "ml.hanging",
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 6.0,
                    min_pt: 0.0,
                    max_pt: 1584.0,
                },
                system: ws.state.measurement_system,
                width_px: 156.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    form_items.push(form_grid_pair(left_row, hang_row, cx));

    let link_row = multilevel_link_style_dropdown(st, weak.clone(), cat, cx);
    let style_name_row = form_row(
        cat.translate("dialogs.multilevelList.listStyleName"),
        input_control(host, "ml.style_name", 200.0),
        cx,
    );
    form_items.push(form_grid_pair(link_row, style_name_row, cx));

    let w_lgl = weak.clone();
    form_items.push(render_checkbox_line(
        "ml-is-lgl",
        cat.translate("dialogs.multilevelList.isLgl"),
        is_lgl,
        move |checked, _, app| {
            let next = *checked;
            let _ = w_lgl.update(app, |view, cx| {
                let i = usize::from(view.dialog_host.multilevel_list.active_level.min(8));
                view.dialog_host.multilevel_list.levels[i].is_lgl = next;
                cx.notify();
            });
        },
    ));
    let w_apply = weak.clone();
    form_items.push(render_checkbox_line(
        "ml-apply-sel",
        cat.translate("dialogs.multilevelList.applyToSelection"),
        st.apply_to_selection,
        move |checked, _, app| {
            let next = *checked;
            let _ = w_apply.update(app, |view, cx| {
                view.dialog_host.multilevel_list.apply_to_selection = next;
                cx.notify();
            });
        },
    ));

    form_items.push(render_multilevel_list_live_preview(st, cat, cx));
    body.push(scrollable_dialog_body("ml-body-scroll", form_items));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.multilevel_list.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.multilevel_list.validation_error = Some(err);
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
