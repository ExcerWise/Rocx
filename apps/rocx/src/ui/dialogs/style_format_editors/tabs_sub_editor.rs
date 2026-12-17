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

pub(super) fn build_border_sub_editor(
    ws: &AppWorkspaceView,
    target: StyleEditorHostKind,
    kind: StyleKind,
    b: &StyleBordersDraft,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let host = &ws.dialog_host;
    let mut items = Vec::new();
    let preset = b.preset_kind(kind);

    let w_none = weak.clone();
    let w_box = weak.clone();
    items.push(form_row(
        cat.translate("stylesDialog.fmtBorder.setting"),
        h_flex()
            .flex_row_dir(cx)
            .gap_2()
            .child(
                option_pill(
                    "sfmt-bdr-none",
                    cat.translate("dialogs.paragraph.specialNone"),
                    preset == StyleBorderPreset::None,
                    cx,
                )
                .on_click(move |_, _, app| {
                    let _ = w_none.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| {
                            t.format.borders.apply_none();
                            *t.validation_error = None;
                        });
                        cx.notify();
                    });
                }),
            )
            .child(
                option_pill(
                    "sfmt-bdr-box",
                    cat.translate("stylesDialog.fmtBorder.box"),
                    preset == StyleBorderPreset::Box,
                    cx,
                )
                .on_click(move |_, _, app| {
                    let _ = w_box.update(app, |v, cx| {
                        let c = catalog(v.state.session.locale());
                        mutate_host_target(v, target, |t| {
                            if let Err(e) = t.format.borders.apply_box(t.kind, c) {
                                *t.validation_error = Some(e);
                            } else {
                                *t.validation_error = None;
                            }
                        });
                        cx.notify();
                    });
                }),
            )
            .child(option_pill(
                "sfmt-bdr-custom",
                cat.translate("stylesDialog.fmtBorder.custom"),
                preset == StyleBorderPreset::Custom,
                cx,
            ))
            .into_any_element(),
        cx,
    ));

    let style_opts = [
        (
            "single".to_owned(),
            cat.translate("stylesDialog.fmtBorder.single"),
        ),
        (
            "double".to_owned(),
            cat.translate("stylesDialog.fmtBorder.double"),
        ),
        (
            "dotted".to_owned(),
            cat.translate("stylesDialog.fmtBorder.dotted"),
        ),
        (
            "dashed".to_owned(),
            cat.translate("stylesDialog.fmtBorder.dashed"),
        ),
        ("dashDotStroked".to_owned(), "Dash Dot".to_owned()),
        ("triple".to_owned(), "Triple".to_owned()),
        ("thickThinSmallGap".to_owned(), "Thick Thin".to_owned()),
    ];
    let width_opts = [
        ("2".to_owned(), "0.25 pt".to_owned()),
        ("4".to_owned(), "0.5 pt".to_owned()),
        ("6".to_owned(), "0.75 pt".to_owned()),
        ("8".to_owned(), "1 pt".to_owned()),
        ("12".to_owned(), "1.5 pt".to_owned()),
        ("18".to_owned(), "2.25 pt".to_owned()),
        ("24".to_owned(), "3 pt".to_owned()),
        ("36".to_owned(), "4.5 pt".to_owned()),
        ("48".to_owned(), "6 pt".to_owned()),
    ];
    let w_st = weak.clone();
    let w_wd = weak.clone();
    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtBorder.brushStyle"),
            render_str_dropdown(
                "sfmt-bdr-style",
                &style_opts,
                &b.brush_style,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_st.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| {
                            t.format.borders.brush_style = next_s;
                        });
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtBorder.brushWidth"),
            render_str_dropdown(
                "sfmt-bdr-width",
                &width_opts,
                &b.brush_width_eighths.to_string(),
                160.0,
                move |next, _, app| {
                    if let Ok(w) = next.parse::<u32>() {
                        let _ = w_wd.update(app, |v, cx| {
                            mutate_host_target(v, target, |t| {
                                t.format.borders.brush_width_eighths = w;
                            });
                            cx.notify();
                        });
                    }
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtBorder.brushColor"),
            input_control_full_width(host, "style_fmt.bdr_color"),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtBorder.paddingPt"),
            input_control_full_width(host, "style_fmt.bdr_space"),
            cx,
        ),
        cx,
    ));

    if kind != StyleKind::Character {
        items.push(build_per_edge_border_box(target, b, weak, cat, cx));
    }

    let mut shd_swatches = h_flex().flex_row_dir(cx).flex_wrap().items_center().gap_1();
    for (idx, sw) in shading_color_swatches().iter().take(6).enumerate() {
        let w_sw = weak.clone();
        let hex = sw.payload.to_owned();
        let active = b.shading_fill.eq_ignore_ascii_case(&hex);
        shd_swatches = shd_swatches.child(
            option_pill(
                SharedString::from(format!("sfmt-shd-{idx}")),
                cat.translate(sw.label_key),
                active,
                cx,
            )
            .on_click(move |_, window, app| {
                let hex_val = hex.clone();
                let _ = w_sw.update(app, |v, cx| {
                    mutate_host_target(v, target, |t| {
                        t.format.borders.shading_fill = hex_val.clone();
                        t.format.borders.dirty = true;
                    });
                    v.dialog_host
                        .set_input_text("style_fmt.shd_fill", &hex_val, window, cx);
                    cx.notify();
                });
            }),
        );
    }
    items.push(form_row(
        cat.translate("stylesDialog.fmtBorder.shading"),
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .gap_2()
            .child(input_control(host, "style_fmt.shd_fill", 96.0))
            .child(shd_swatches)
            .into_any_element(),
        cx,
    ));

    items
}

pub(super) fn build_per_edge_border_box(
    target: StyleEditorHostKind,
    b: &StyleBordersDraft,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let edge_btn = |edge: &'static str, key: &'static str| -> AnyElement {
        let w = weak.clone();
        let on = b.edge_ref(edge).is_some();
        let hint = b
            .edge_ref(edge)
            .map(|e| {
                format!(
                    "{} ({}px)",
                    cat.translate(key),
                    (e.size_eighths_pt / 4).max(1)
                )
            })
            .unwrap_or_else(|| cat.translate(key));
        option_pill(
            SharedString::from(format!("sfmt-edge-{edge}")),
            hint,
            on,
            cx,
        )
        .on_click(move |_, _, app| {
            let _ = w.update(app, |v, cx| {
                let c = catalog(v.state.session.locale());
                mutate_host_target(v, target, |t| {
                    if let Err(e) = t.format.borders.toggle_or_paint_edge(edge, c) {
                        *t.validation_error = Some(e);
                    } else {
                        *t.validation_error = None;
                    }
                });
                cx.notify();
            });
        })
        .into_any_element()
    };

    let edge_color = |opt: Option<&StyleBorderEdgeDraft>| -> gpui_kit::Hsla {
        match opt {
            Some(e) => {
                let rgb = u32::from_str_radix(&e.color, 16).unwrap_or(0x111827);
                gpui_kit::rgb(rgb).into()
            }
            None => cx.theme().border,
        }
    };
    let preview_box = div()
        .w(px(170.0))
        .h(px(64.0))
        .rounded(px(4.0))
        .border_t(px(if b.top.is_some() { 3.0 } else { 1.0 }))
        .border_b(px(if b.bottom.is_some() { 3.0 } else { 1.0 }))
        .border_l(px(if b.left.is_some() { 3.0 } else { 1.0 }))
        .border_r(px(if b.right.is_some() { 3.0 } else { 1.0 }))
        .border_color(edge_color(
            b.top
                .as_ref()
                .or(b.bottom.as_ref())
                .or(b.left.as_ref())
                .or(b.right.as_ref()),
        ))
        .bg(u32::from_str_radix(&b.shading_fill, 16)
            .map(|c| gpui_kit::rgb(c).into())
            .unwrap_or_else(|_| cx.theme().background))
        .flex()
        .items_center()
        .justify_center()
        .text_xs()
        .line_height(gpui_kit::relative(1.4))
        .text_color(cx.theme().foreground)
        .child(cat.translate("stylesDialog.previewSample"));

    v_flex()
        .w_full()
        .gap_2()
        .p_2()
        .rounded(px(6.0))
        .border_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("stylesDialog.fmtBorder.perEdgeHint")),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .justify_center()
                .child(edge_btn("top", "stylesDialog.fmtBorder.top")),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_center()
                .gap_3()
                .child(edge_btn("left", "stylesDialog.fmtBorder.left"))
                .child(preview_box)
                .child(edge_btn("right", "stylesDialog.fmtBorder.right")),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .justify_center()
                .gap_2()
                .child(edge_btn("bottom", "stylesDialog.fmtBorder.bottom"))
                .child(edge_btn("between", "stylesDialog.fmtBorder.between"))
                .child(edge_btn("bar", "stylesDialog.fmtBorder.bar")),
        )
        .into_any_element()
}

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

pub(super) fn build_frame_sub_editor(
    ws: &AppWorkspaceView,
    target: StyleEditorHostKind,
    frame: &StyleFrameDraft,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let host = &ws.dialog_host;
    let mut items = Vec::new();
    let w_en = weak.clone();
    let w_rm = weak.clone();
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .justify_between()
            .child(render_checkbox_line(
                "sfmt-frame-en",
                cat.translate("stylesDialog.fmtFrame.enable"),
                frame.enabled,
                move |checked, _, app| {
                    let _ = w_en.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| {
                            t.format.frame.enabled = *checked;
                        });
                        cx.notify();
                    });
                },
            ))
            .child(
                Button::new("sfmt-frame-remove")
                    .small()
                    .outline()
                    .disabled(!frame.enabled)
                    .label(cat.translate("stylesDialog.fmtFrame.removeFrame"))
                    .on_click(move |_, _, app| {
                        let _ = w_rm.update(app, |v, cx| {
                            mutate_host_target(v, target, |t| {
                                t.format.frame.remove_frame();
                            });
                            cx.notify();
                        });
                    }),
            )
            .into_any_element(),
    );

    if !frame.enabled {
        return items;
    }

    let wrap_opts = [
        (
            "auto".to_owned(),
            cat.translate("stylesDialog.fmtFrame.wrapAuto"),
        ),
        (
            "around".to_owned(),
            cat.translate("stylesDialog.fmtFrame.wrapAround"),
        ),
        (
            "notBeside".to_owned(),
            cat.translate("stylesDialog.fmtFrame.wrapNotBeside"),
        ),
        (
            "none".to_owned(),
            cat.translate("dialogs.paragraph.specialNone"),
        ),
    ];
    let hrule_opts = [
        (
            "auto".to_owned(),
            cat.translate("stylesDialog.fmtFrame.hRuleAuto"),
        ),
        (
            "atLeast".to_owned(),
            cat.translate("dialogs.paragraph.ruleAtLeast"),
        ),
        (
            "exact".to_owned(),
            cat.translate("dialogs.paragraph.ruleExactly"),
        ),
    ];
    let w_wr = weak.clone();
    let w_hr = weak.clone();
    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtFrame.wrapping"),
            render_str_dropdown(
                "sfmt-frame-wrap",
                &wrap_opts,
                &frame.wrap,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_wr.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.frame.wrap = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtFrame.heightRule"),
            render_str_dropdown(
                "sfmt-frame-hrule",
                &hrule_opts,
                &frame.h_rule,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_hr.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.frame.h_rule = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtFrame.width"),
            input_control_full_width(host, "style_fmt.frame_w"),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtFrame.height"),
            input_control_full_width(host, "style_fmt.frame_h"),
            cx,
        ),
        cx,
    ));

    let anchor_opts = [
        (
            "text".to_owned(),
            cat.translate("stylesDialog.fmtFrame.anchorText"),
        ),
        (
            "margin".to_owned(),
            cat.translate("stylesDialog.fmtFrame.anchorMargin"),
        ),
        (
            "page".to_owned(),
            cat.translate("stylesDialog.fmtFrame.anchorPage"),
        ),
    ];
    let w_ha = weak.clone();
    let w_va = weak.clone();
    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtFrame.hAnchor"),
            render_str_dropdown(
                "sfmt-frame-hanc",
                &anchor_opts,
                &frame.h_anchor,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_ha.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.frame.h_anchor = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtFrame.vAnchor"),
            render_str_dropdown(
                "sfmt-frame-vanc",
                &anchor_opts,
                &frame.v_anchor,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_va.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.frame.v_anchor = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtFrame.hPos"),
            input_control_full_width(host, "style_fmt.frame_x"),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtFrame.vPos"),
            input_control_full_width(host, "style_fmt.frame_y"),
            cx,
        ),
        cx,
    ));
    items.push(form_grid_pair(
        form_row(
            cat.translate("stylesDialog.fmtFrame.hSpace"),
            input_control_full_width(host, "style_fmt.frame_hspace"),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtFrame.vSpace"),
            input_control_full_width(host, "style_fmt.frame_vspace"),
            cx,
        ),
        cx,
    ));

    let w_lock = weak.clone();
    items.push(render_checkbox_line(
        "sfmt-frame-lock",
        cat.translate("stylesDialog.fmtFrame.lockAnchor"),
        frame.anchor_lock,
        move |checked, _, app| {
            let _ = w_lock.update(app, |v, cx| {
                mutate_host_target(v, target, |t| t.format.frame.anchor_lock = *checked);
                cx.notify();
            });
        },
    ));
    items
}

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
