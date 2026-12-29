use super::*;

pub(in super::super) fn build_paragraph_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.paragraph;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let mut tab_body = Vec::new();
    match st.active_tab {
        ParagraphDialogTab::IndentsAndSpacing => {
            build_paragraph_indents_tab(ws, weak.clone(), cat, cx, &mut tab_body);
        }
        ParagraphDialogTab::LineAndPageBreaks => {
            build_paragraph_pagination_tab(st, weak.clone(), cat, cx, &mut tab_body);
        }
        ParagraphDialogTab::BordersAndFill => {
            build_borders_editor_fields(
                BordersEditorTarget::ParagraphBorders,
                ws,
                weak.clone(),
                cat,
                cx,
                &mut tab_body,
            );
            tab_body.push(render_borders_live_preview(&st.borders, cat, cx));
        }
        ParagraphDialogTab::Font => {
            build_font_basic_tab_for_target(
                FontEditorTarget::ParagraphFont,
                ws,
                weak.clone(),
                cat,
                cx,
                &mut tab_body,
            );
            tab_body.push(render_font_live_preview(
                ws.state.session.fonts_arc(),
                &st.font,
                cat,
                cx,
            ));
        }
        ParagraphDialogTab::Tabs => {
            build_paragraph_tabs_tab(ws, weak.clone(), cat, cx, &mut tab_body);
        }
        ParagraphDialogTab::Paddings => {
            build_paragraph_paddings_tab(ws, weak.clone(), cat, cx, &mut tab_body);
        }
    }

    let split = h_flex()
        .flex_row_dir(cx)
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .items_stretch()
        .gap_3()
        .child(build_paragraph_sidebar(
            st.active_tab,
            weak.clone(),
            cat,
            cx,
        ))
        .child(scrollable_tab_panel("para-tab-scroll", tab_body))
        .into_any_element();
    body.push(split);

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.paragraph.validate_and_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.paragraph.validation_error = Some(err);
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

pub(super) fn build_paragraph_sidebar(
    active: ParagraphDialogTab,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let tabs = [
        (
            ParagraphDialogTab::IndentsAndSpacing,
            "para-tab-indents",
            "dialogs.paragraph.indentsTab",
        ),
        (
            ParagraphDialogTab::LineAndPageBreaks,
            "para-tab-breaks",
            "dialogs.paragraph.paginationTab",
        ),
        (
            ParagraphDialogTab::BordersAndFill,
            "para-tab-borders",
            "dialogs.paragraph.bordersTab",
        ),
        (
            ParagraphDialogTab::Font,
            "para-tab-font",
            "dialogs.paragraph.fontTab",
        ),
        (
            ParagraphDialogTab::Tabs,
            "para-tab-tabs",
            "dialogs.paragraph.tabsTab",
        ),
        (
            ParagraphDialogTab::Paddings,
            "para-tab-paddings",
            "dialogs.paragraph.paddingsTab",
        ),
    ];
    let mut sidebar = v_flex()
        .id("paragraph-sidebar")
        .min_h(px(0.0))
        .overflow_y_scrollbar()
        .w(px(176.0))
        .flex_shrink_0()
        .gap_1()
        .pr_2()
        .border_r_1()
        .border_color(cx.theme().border);
    for (tab, id, key) in tabs {
        let w = weak.clone();
        sidebar = sidebar.child(
            option_pill(id, cat.translate(key), active == tab, cx).on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.paragraph.active_tab = tab;
                    view.dialog_host.paragraph.validation_error = None;
                    cx.notify();
                });
            }),
        );
    }
    sidebar.into_any_element()
}

pub(super) fn build_paragraph_outline_row(
    outline_level: Option<u8>,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut options: Vec<(Option<u8>, String)> = Vec::with_capacity(10);
    options.push((None, cat.translate("dialogs.paragraph.outlineBodyText")));
    for lvl in 0u8..9u8 {
        let display_lvl = (lvl + 1).to_string();
        let label = fmt_key(
            cat,
            "dialogs.paragraph.outlineLevelItem",
            &[("level", &display_lvl)],
        );
        options.push((Some(lvl), label));
    }
    let dd = render_dropdown_selector(
        "p-outline-dd",
        &options,
        outline_level,
        180.0,
        move |val, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.paragraph.outline_level = val;
                cx.notify();
            });
        },
        cx,
    );
    form_row(cat.translate("styleInspector.outlineLevel"), dd, cx)
}

pub(super) fn build_paragraph_indents_tab(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let st = &ws.dialog_host.paragraph;
    let host = &ws.dialog_host;
    body.push(section_heading(
        cat.translate("dialogs.paragraph.general"),
        cx,
    ));
    let aligns = [
        (
            "p-align-left",
            "left",
            cat.translate("dialogs.paragraph.alignLeft"),
        ),
        (
            "p-align-center",
            "center",
            cat.translate("dialogs.paragraph.alignCenter"),
        ),
        (
            "p-align-right",
            "right",
            cat.translate("dialogs.paragraph.alignRight"),
        ),
        (
            "p-align-both",
            "both",
            cat.translate("dialogs.paragraph.alignJustify"),
        ),
    ];
    let mut align_row = h_flex().flex_row_dir(cx).flex_wrap().gap_2();
    for (id, val, label) in aligns {
        let w = weak.clone();
        align_row = align_row.child(
            option_pill_with_icon(
                id,
                horizontal_align_icon(val),
                label,
                st.alignment == val,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.paragraph.alignment = val.to_owned();
                    cx.notify();
                });
            }),
        );
    }
    body.push(form_row(
        cat.translate("dialogs.paragraph.alignment"),
        align_row,
        cx,
    ));
    body.push(build_paragraph_outline_row(
        st.outline_level,
        weak.clone(),
        cat,
        cx,
    ));
    let w_bidi = weak.clone();
    body.push(render_checkbox_line(
        "para-bidi",
        cat.translate("dialogs.paragraph.directionRtl"),
        st.bidi,
        move |checked, _, app| {
            let _ = w_bidi.update(app, |view, cx| {
                view.dialog_host.paragraph.bidi = *checked;
                cx.notify();
            });
        },
    ));

    body.push(section_heading(
        cat.translate("dialogs.paragraph.indentation"),
        cx,
    ));
    let indent_sys = st.measurement_system;
    let indent_step = default_length_step_pt(indent_sys);
    let indent_kind = StepperValueKind::LengthPt {
        step_pt: indent_step,
        min_pt: -1584.0,
        max_pt: 1584.0,
    };
    let special_kind = StepperValueKind::LengthPt {
        step_pt: indent_step,
        min_pt: 0.0,
        max_pt: 1584.0,
    };
    let left_col = form_row(
        cat.translate("dialogs.paragraph.beforeText"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "para.left",
                kind: indent_kind,
                system: indent_sys,
                width_px: 132.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    let right_col = form_row(
        cat.translate("dialogs.paragraph.afterText"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "para.right",
                kind: indent_kind,
                system: indent_sys,
                width_px: 132.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    body.push(form_grid_pair(left_col, right_col, cx));

    let sp_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .items_center()
        .child(build_special_indent_pills(st, weak.clone(), cat, cx))
        .child(render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "para.special",
                kind: special_kind,
                system: indent_sys,
                width_px: 144.0,
                cat,
            },
            cx,
        ))
        .into_any_element();
    body.push(form_row(
        cat.translate("dialogs.paragraph.special"),
        sp_row,
        cx,
    ));

    body.push(section_heading(
        cat.translate("dialogs.paragraph.spacing"),
        cx,
    ));
    let spacing_kind = StepperValueKind::LengthInUnit {
        unit: LengthUnit::Pt,
        step_pt: 2.0,
        min_pt: 0.0,
        max_pt: 1584.0,
    };
    let bef_col = form_row(
        cat.translate("dialogs.paragraph.spaceBefore"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "para.before",
                kind: spacing_kind,
                system: indent_sys,
                width_px: 132.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    let aft_col = form_row(
        cat.translate("dialogs.paragraph.spaceAfter"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "para.after",
                kind: spacing_kind,
                system: indent_sys,
                width_px: 132.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    body.push(form_grid_pair(bef_col, aft_col, cx));

    let line_kind = if st.line_rule == "auto" {
        StepperValueKind::Scalar {
            step: 0.05,
            min: 0.05,
            max: 100.0,
        }
    } else {
        StepperValueKind::LengthInUnit {
            unit: LengthUnit::Pt,
            step_pt: 1.0,
            min_pt: 1.0,
            max_pt: 1584.0,
        }
    };
    let lr_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .items_center()
        .child(build_line_rule_pills(st, weak.clone(), cat, cx))
        .child(render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "para.line",
                kind: line_kind,
                system: indent_sys,
                width_px: 144.0,
                cat,
            },
            cx,
        ))
        .into_any_element();
    body.push(form_row(
        cat.translate("dialogs.paragraph.lineSpacing"),
        lr_row,
        cx,
    ));

    let w_ctx = weak;
    body.push(render_checkbox_line(
        "para-contextual",
        cat.translate("dialogs.paragraph.contextualSpacing"),
        st.contextual_spacing,
        move |checked, _, app| {
            let _ = w_ctx.update(app, |view, cx| {
                view.dialog_host.paragraph.contextual_spacing = *checked;
                cx.notify();
            });
        },
    ));
    body.push(render_paragraph_live_preview(st, cat, cx));
}

pub(super) fn build_paragraph_pagination_tab(
    st: &ParagraphDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    body.push(section_heading(
        cat.translate("dialogs.paragraph.pagination"),
        cx,
    ));
    let w1 = weak.clone();
    body.push(render_checkbox_line(
        "para-widow-control",
        cat.translate("dialogs.paragraph.widowControl"),
        st.widow_control,
        move |checked, _, app| {
            let _ = w1.update(app, |view, cx| {
                view.dialog_host.paragraph.widow_control = *checked;
                cx.notify();
            });
        },
    ));
    let w2 = weak.clone();
    body.push(render_checkbox_line(
        "para-keep-next",
        cat.translate("dialogs.paragraph.keepNext"),
        st.keep_next,
        move |checked, _, app| {
            let _ = w2.update(app, |view, cx| {
                view.dialog_host.paragraph.keep_next = *checked;
                cx.notify();
            });
        },
    ));
    let w3 = weak.clone();
    body.push(render_checkbox_line(
        "para-keep-lines",
        cat.translate("dialogs.paragraph.keepLines"),
        st.keep_lines,
        move |checked, _, app| {
            let _ = w3.update(app, |view, cx| {
                view.dialog_host.paragraph.keep_lines = *checked;
                cx.notify();
            });
        },
    ));
    let w4 = weak.clone();
    body.push(render_checkbox_line(
        "para-page-break-before",
        cat.translate("dialogs.paragraph.pageBreakBefore"),
        st.page_break_before,
        move |checked, _, app| {
            let _ = w4.update(app, |view, cx| {
                view.dialog_host.paragraph.page_break_before = *checked;
                cx.notify();
            });
        },
    ));
    let w_ln = weak.clone();
    let ln_editable = st.suppress_line_numbers_editable;
    body.push(render_checkbox_line_disabled(
        "para-suppress-line-numbers",
        cat.translate("dialogs.paragraph.suppressLineNumbers"),
        st.suppress_line_numbers,
        !ln_editable,
        move |checked, _, app| {
            if !ln_editable {
                return;
            }
            let _ = w_ln.update(app, |view, cx| {
                view.dialog_host.paragraph.suppress_line_numbers = *checked;
                cx.notify();
            });
        },
    ));
    let w5 = weak.clone();
    let suppress_editable = st.suppress_auto_hyphens_editable;
    body.push(render_checkbox_line_disabled(
        "para-suppress-hyphens",
        cat.translate("dialogs.hyphenation.suppressParagraph"),
        st.suppress_auto_hyphens,
        !suppress_editable,
        move |checked, _, app| {
            if !suppress_editable {
                return;
            }
            let _ = w5.update(app, |view, cx| {
                view.dialog_host.paragraph.suppress_auto_hyphens = *checked;
                cx.notify();
            });
        },
    ));
    body.push(form_row(
        cat.translate("composer.mode"),
        build_paragraph_composer_pills(st, weak, cat, cx),
        cx,
    ));
    body.push(render_paragraph_live_preview(st, cat, cx));
}

pub(super) fn build_paragraph_tabs_tab(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let st = &ws.dialog_host.paragraph;
    let host = &ws.dialog_host;
    let sys = st.measurement_system;
    body.push(form_row(
        cat.translate("dialogs.paragraph.defaultTabStops"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "para.tab_default",
                kind: StepperValueKind::LengthPt {
                    step_pt: default_length_step_pt(sys),
                    min_pt: 0.5,
                    max_pt: 1584.0,
                },
                system: sys,
                width_px: 156.0,
                cat,
            },
            cx,
        ),
        cx,
    ));
    build_tabs_editor_fields(TabsEditorTarget::ParagraphTabs, ws, weak, cat, cx, body);
}

pub(super) fn build_paragraph_paddings_tab(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let st = &ws.dialog_host.paragraph;
    let host = &ws.dialog_host;
    body.push(section_heading(
        cat.translate("dialogs.paragraph.paddingDistance"),
        cx,
    ));
    let pad_kind = StepperValueKind::LengthInUnit {
        unit: LengthUnit::Pt,
        step_pt: 1.0,
        min_pt: 0.0,
        max_pt: 31.0,
    };
    let make_pad = |label_key: &str, key: &'static str| {
        form_row(
            cat.translate(label_key),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key,
                    kind: pad_kind,
                    system: st.measurement_system,
                    width_px: 132.0,
                    cat,
                },
                cx,
            ),
            cx,
        )
    };
    body.push(form_grid_pair(
        make_pad("dialogs.pageSetup.top", "para.pad_top"),
        make_pad("dialogs.pageSetup.bottom", "para.pad_bottom"),
        cx,
    ));
    body.push(form_grid_pair(
        make_pad("dialogs.pageSetup.left", "para.pad_left"),
        make_pad("dialogs.pageSetup.right", "para.pad_right"),
        cx,
    ));
}

pub(super) fn build_paragraph_composer_pills(
    st: &ParagraphDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let items = [
        (
            ParagraphComposerMode::Greedy,
            cat.translate("composer.greedy"),
        ),
        (
            ParagraphComposerMode::MultiLine,
            cat.translate("composer.multiLine"),
        ),
    ];
    let disabled = [!st.composer_editable, !st.composer_editable];
    render_radio_selector_with_disabled(
        "p-comp-radio",
        &items,
        st.composer_mode,
        true,
        &disabled,
        move |mode, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.paragraph.composer_mode = mode;
                cx.notify();
            });
        },
        cx,
    )
}

pub(super) fn build_special_indent_pills(
    st: &ParagraphDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let items = [
        (
            SpecialIndentKind::None,
            cat.translate("dialogs.paragraph.specialNone"),
        ),
        (
            SpecialIndentKind::FirstLine,
            cat.translate("dialogs.paragraph.specialFirstLine"),
        ),
        (
            SpecialIndentKind::Hanging,
            cat.translate("dialogs.paragraph.specialHanging"),
        ),
    ];
    render_radio_selector(
        "p-sp-radio",
        &items,
        st.special_indent,
        true,
        move |kind, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.paragraph.special_indent = kind;
                cx.notify();
            });
        },
        cx,
    )
}

pub(super) fn build_line_rule_pills(
    st: &ParagraphDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let items = [
        ("auto", cat.translate("dialogs.paragraph.ruleMultiple")),
        ("exact", cat.translate("dialogs.paragraph.ruleExactly")),
        ("atLeast", cat.translate("dialogs.paragraph.ruleAtLeast")),
    ];
    let selected = items
        .iter()
        .map(|(v, _)| *v)
        .find(|&v| v == st.line_rule)
        .unwrap_or("auto");
    render_dropdown_selector(
        "p-lr-dd",
        &items,
        selected,
        150.0,
        move |val, window, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.paragraph.line_rule = val.to_owned();
                let next_default = if val == "auto" { "1.15" } else { "14 pt" };
                view.dialog_host.paragraph.line_value_text = next_default.to_owned();
                view.dialog_host
                    .set_input_text("para.line", next_default, window, cx);
                cx.notify();
            });
        },
        cx,
    )
}
