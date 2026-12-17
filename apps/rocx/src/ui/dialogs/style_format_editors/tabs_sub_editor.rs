use super::*;

pub(super) fn build_tabs_sub_editor(
    ws: &AppWorkspaceView,
    target: StyleEditorHostKind,
    fmt: &StyleFormatDraft,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let host = &ws.dialog_host;
    let mut items = Vec::new();
    let aligns = [
        (
            "left".to_owned(),
            cat.translate("dialogs.paragraph.tabAlignLeft"),
        ),
        (
            "center".to_owned(),
            cat.translate("dialogs.paragraph.tabAlignCenter"),
        ),
        (
            "right".to_owned(),
            cat.translate("dialogs.paragraph.tabAlignRight"),
        ),
        (
            "decimal".to_owned(),
            cat.translate("dialogs.paragraph.tabAlignDecimal"),
        ),
        (
            "bar".to_owned(),
            cat.translate("dialogs.paragraph.tabAlignBar"),
        ),
    ];
    let leaders = [
        (
            "none".to_owned(),
            cat.translate("dialogs.paragraph.tabNone"),
        ),
        (
            "dot".to_owned(),
            cat.translate("dialogs.paragraph.tabLeaderDot"),
        ),
        (
            "hyphen".to_owned(),
            cat.translate("dialogs.paragraph.tabLeaderHyphen"),
        ),
        (
            "underscore".to_owned(),
            cat.translate("dialogs.paragraph.tabLeaderUnderscore"),
        ),
    ];
    let w_al = weak.clone();
    let w_ld = weak.clone();

    items.push(form_row(
        cat.translate("dialogs.paragraph.tabPosition"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "style_fmt.tab_pos",
                kind: StepperValueKind::LengthPt {
                    step_pt: 6.0,
                    min_pt: 0.0,
                    max_pt: 1584.0,
                },
                system: fmt.measurement_system,
                width_px: 160.0,
                cat,
            },
            cx,
        ),
        cx,
    ));

    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.paragraph.tabAlignment"),
            render_str_dropdown(
                "sfmt-tab-align",
                &aligns,
                &fmt.tab_alignment,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_al.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.tab_alignment = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.paragraph.tabLeader"),
            render_str_dropdown(
                "sfmt-tab-leader",
                &leaders,
                &fmt.tab_leader,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_ld.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.tab_leader = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    let w_set = weak.clone();
    let w_clr = weak.clone();
    let w_clr_all = weak.clone();
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .gap_2()
            .child(
                Button::new("sfmt-tab-set")
                    .small()
                    .primary()
                    .label(cat.translate("dialogs.paragraph.tabAdd"))
                    .on_click(move |_, _, app| {
                        let _ = w_set.update(app, |v, cx| {
                            let c = catalog(v.state.session.locale());
                            mutate_host_target(v, target, |t| {
                                let f = t.format;
                                match parse_bounded_length_pt(
                                    &f.tab_pos_text,
                                    f.measurement_system.default_length_unit(),
                                    0.0,
                                    1584.0,
                                    c,
                                ) {
                                    Ok(pt) => {
                                        let tw = (pt * 20.0).round() as i32;
                                        let al = TabAlignment::from_wml_str(&f.tab_alignment)
                                            .unwrap_or(TabAlignment::Left);
                                        let ld = TabLeader::from_wml_str(&f.tab_leader)
                                            .unwrap_or(TabLeader::None);
                                        f.tabs.retain(|tb| tb.position_twips != tw);
                                        f.tabs.push(StyleTabStopItem {
                                            position_twips: tw,
                                            alignment: al,
                                            leader: ld,
                                        });
                                        f.tabs.sort_by_key(|tb| tb.position_twips);
                                        f.tabs_dirty = true;
                                        *t.validation_error = None;
                                    }
                                    Err(e) => *t.validation_error = Some(e),
                                }
                            });
                            cx.notify();
                        });
                    }),
            )
            .child(
                Button::new("sfmt-tab-clear")
                    .small()
                    .outline()
                    .disabled(fmt.tab_selected_idx.is_none())
                    .label(cat.translate("dialogs.paragraph.tabRemove"))
                    .on_click(move |_, _, app| {
                        let _ = w_clr.update(app, |v, cx| {
                            mutate_host_target(v, target, |t| {
                                if let Some(idx) = t.format.tab_selected_idx.take()
                                    && idx < t.format.tabs.len()
                                {
                                    t.format.tabs.remove(idx);
                                    t.format.tabs_dirty = true;
                                }
                            });
                            cx.notify();
                        });
                    }),
            )
            .child(
                Button::new("sfmt-tab-clear-all")
                    .small()
                    .outline()
                    .disabled(fmt.tabs.is_empty())
                    .label(cat.translate("dialogs.paragraph.tabClearAll"))
                    .on_click(move |_, _, app| {
                        let _ = w_clr_all.update(app, |v, cx| {
                            mutate_host_target(v, target, |t| {
                                t.format.tabs.clear();
                                t.format.tab_selected_idx = None;
                                t.format.tabs_dirty = true;
                            });
                            cx.notify();
                        });
                    }),
            )
            .into_any_element(),
    );

    let unit = fmt.measurement_system.default_length_unit();
    let mut list_inner = v_flex()
        .w_full()
        .min_w_0()
        .max_h(px(160.0))
        .overflow_y_scrollbar()
        .p_2()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1();
    for (idx, stop) in fmt.tabs.iter().enumerate() {
        let selected = fmt.tab_selected_idx == Some(idx);
        let w_row = weak.clone();
        let label = format!(
            "{} — {} ({})",
            format_twips_to_unit_str(f64::from(stop.position_twips), unit),
            stop.alignment.as_wml_str(),
            stop.leader.as_wml_str()
        );
        list_inner = list_inner.child(
            option_pill(
                SharedString::from(format!("sfmt-tab-row-{idx}")),
                label,
                selected,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_row.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| {
                        t.format.tab_selected_idx = Some(idx);
                    });
                    cx.notify();
                });
            }),
        );
    }
    items.push(
        div()
            .w_full()
            .rounded(px(6.0))
            .border_1()
            .border_color(cx.theme().border)
            .child(list_inner)
            .into_any_element(),
    );
    items
}

mod borders;
pub(super) use self::borders::build_border_sub_editor;

pub(super) fn build_language_sub_editor(
    ws: &AppWorkspaceView,
    target: StyleEditorHostKind,
    lang: &StyleLanguageDraft,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let host = &ws.dialog_host;
    let mut items = Vec::new();
    let (presets, labels, selected_idx) =
        language_preset_dropdown_options_with_installed(&lang.lang, &lang.installed_languages, cat);
    let w_pre = weak.clone();
    items.push(form_row(
        cat.translate("styleInspector.language"),
        render_dropdown_index_selector(
            "sfmt-lang-preset",
            &labels,
            Some(selected_idx),
            240.0,
            move |idx, window, app| {
                if let Some((tag, _)) = presets.get(idx).cloned() {
                    let _ = w_pre.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| {
                            t.format.language.lang = tag.clone();
                        });
                        v.dialog_host
                            .set_input_text("style_fmt.lang_val", &tag, window, cx);
                        cx.notify();
                    });
                }
            },
            cx,
        ),
        cx,
    ));

    items.push(form_row(
        cat.translate("proofing.languagePrimary"),
        input_control_full_width(host, "style_fmt.lang_val"),
        cx,
    ));
    items.push(form_grid_pair(
        form_row(
            cat.translate("proofing.eastAsiaLanguage"),
            input_control_full_width(host, "style_fmt.lang_ea"),
            cx,
        ),
        form_row(
            cat.translate("proofing.languageBidi"),
            input_control_full_width(host, "style_fmt.lang_bidi"),
            cx,
        ),
        cx,
    ));
    let w_np = weak.clone();
    items.push(render_checkbox_line(
        "sfmt-lang-noproof",
        cat.translate("proofing.doNotCheck"),
        lang.no_proof,
        move |checked, _, app| {
            let _ = w_np.update(app, |v, cx| {
                mutate_host_target(v, target, |t| {
                    t.format.language.no_proof = *checked;
                });
                cx.notify();
            });
        },
    ));
    items
}

mod frame;
pub(super) use self::frame::build_frame_sub_editor;

pub(super) fn build_numbering_sub_editor(
    target: StyleEditorHostKind,
    num: &StyleNumberingDraft,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let mut items = Vec::new();
    let mode_btn = |mode: StyleNumberingMode, label_key: &'static str, id: &'static str| {
        let w = weak.clone();
        let disabled = mode == StyleNumberingMode::Existing && num.available_defs.is_empty();
        option_pill(
            SharedString::from(id),
            cat.translate(label_key),
            num.mode == mode,
            cx,
        )
        .disabled(disabled)
        .on_click(move |_, _, app| {
            let _ = w.update(app, |v, cx| {
                mutate_host_target(v, target, |t| {
                    t.format.numbering.mode = mode;
                    t.format.numbering.dirty = true;
                });
                cx.notify();
            });
        })
    };

    items.push(form_row(
        cat.translate("stylesDialog.fmtNumbering.mode"),
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_2()
            .child(mode_btn(
                StyleNumberingMode::Inherit,
                "stylesDialog.fmtNumbering.inherit",
                "sfmt-num-inh",
            ))
            .child(mode_btn(
                StyleNumberingMode::Remove,
                "stylesDialog.fmtNumbering.none",
                "sfmt-num-rm",
            ))
            .child(mode_btn(
                StyleNumberingMode::Existing,
                "stylesDialog.fmtNumbering.existing",
                "sfmt-num-ex",
            ))
            .child(mode_btn(
                StyleNumberingMode::Preset,
                "stylesDialog.fmtNumbering.preset",
                "sfmt-num-pre",
            ))
            .into_any_element(),
        cx,
    ));

    if num.mode == StyleNumberingMode::Existing && !num.available_defs.is_empty() {
        let w_ex = weak.clone();
        items.push(form_row(
            cat.translate("stylesDialog.fmtNumbering.existingList"),
            render_str_dropdown(
                "sfmt-num-existing-dd",
                &num.available_defs,
                &num.existing_num_id,
                240.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_ex.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| {
                            t.format.numbering.existing_num_id = next_s;
                            t.format.numbering.dirty = true;
                        });
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ));
    }

    if num.mode == StyleNumberingMode::Preset {
        let preset_opts = [
            (
                "decimalOutline".to_owned(),
                "1 / 1.1 / 1.1.1 (Decimal Outline)".to_owned(),
            ),
            ("headingChapter".to_owned(), "Chapter / Heading".to_owned()),
            ("legal".to_owned(), "Article / Section (Legal)".to_owned()),
            (
                "romanAlpha".to_owned(),
                "I / A / 1 (Roman / Alpha)".to_owned(),
            ),
        ];
        let w_pr = weak.clone();
        items.push(form_row(
            cat.translate("stylesDialog.fmtNumbering.preset"),
            render_str_dropdown(
                "sfmt-num-preset-dd",
                &preset_opts,
                &num.preset_id,
                240.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_pr.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| {
                            t.format.numbering.preset_id = next_s;
                            t.format.numbering.dirty = true;
                        });
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ));
    }

    if matches!(
        num.mode,
        StyleNumberingMode::Existing | StyleNumberingMode::Preset
    ) {
        let lvl_opts: Vec<(String, String)> = (0..9_u8)
            .map(|i| (i.to_string(), format!("Level {}", i + 1)))
            .collect();
        let w_lvl = weak.clone();
        items.push(form_row(
            cat.translate("stylesDialog.fmtNumbering.level"),
            render_str_dropdown(
                "sfmt-num-lvl-dd",
                &lvl_opts,
                &num.ilvl.to_string(),
                140.0,
                move |next, _, app| {
                    if let Ok(lvl) = next.parse::<u8>() {
                        let _ = w_lvl.update(app, |v, cx| {
                            mutate_host_target(v, target, |t| {
                                t.format.numbering.ilvl = lvl.min(8);
                                t.format.numbering.dirty = true;
                            });
                            cx.notify();
                        });
                    }
                },
                cx,
            ),
            cx,
        ));
    }
    items
}
