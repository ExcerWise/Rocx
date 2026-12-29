use super::*;

// --- Settings Dialog Builder ---

pub(in super::super) fn build_settings_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.settings;
    let mut rail = v_flex().w(px(168.0)).gap_1().pr_2();
    for tab in SettingsTab::ALL {
        let w = weak.clone();
        let active = st.tab == tab;
        rail = rail.child(
            Button::new(SharedString::from(format!("settings-tab-{tab:?}")))
                .icon(lucide_15_icon(tab.icon()))
                .label(cat.translate(tab.label_key()))
                .small()
                .w_full()
                .justify_start()
                .when(active, |b| b.primary())
                .when(!active, |b| b.ghost())
                .on_click(move |_, _, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.settings.tab = tab;
                        view.dialog_host.settings.capturing_shortcut = false;
                        view.dialog_host.settings.pending_conflict = None;
                        view.dialog_host.settings.validation_error = None;
                        cx.notify();
                    });
                }),
        );
    }

    let tab_body = match st.tab {
        SettingsTab::General => build_settings_general_tab(st, &weak, cat, cx),
        SettingsTab::Appearance => build_settings_appearance_tab(ws, &weak, cat, cx),
        SettingsTab::Editing => build_settings_editing_tab(ws, &weak, cat, cx),
        SettingsTab::Proofing => build_settings_proofing_tab(ws, &weak, cat, cx),
        SettingsTab::References => build_settings_references_tab(ws, &weak, cat, cx),
        SettingsTab::Keyboard => build_settings_keyboard_tab(ws, &weak, cat, cx),
        SettingsTab::FileAssociations => build_settings_file_associations_tab(st, &weak, cat, cx),
        SettingsTab::Features => build_settings_features_tab(st, &weak, cat, cx),
    };

    let mut body = Vec::new();
    if let Some(ws_state) = &ws.state.active_workspace {
        let override_count = ws_state.current_overrides.len();
        let w_reset = weak.clone();
        body.push(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .w_full()
                .px_3()
                .py_1p5()
                .mb_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().secondary)
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!(
                            "Workspace: {} ({override_count} override(s) active)",
                            ws_state.display_name
                        )),
                )
                .child(
                    Button::new("settings-workspace-reset-global")
                        .outline()
                        .xsmall()
                        .label("Reset to Global")
                        .on_click(move |_, _, app| {
                            let _ = w_reset.update(app, |view, cx| {
                                match view.state.reset_active_workspace_overrides() {
                                    Ok(()) => {
                                        view.invalidate_word_count_caches();
                                        view.dialog_host.settings =
                                            SettingsDialogState::from_state(&view.state);
                                        view.state.chrome.set_status_banner(
                                            crate::state::StatusBannerKind::Success,
                                            "Workspace settings reset to global defaults.",
                                        );
                                    }
                                    Err(err) => {
                                        view.dialog_host.settings.validation_error = Some(err);
                                    }
                                }
                                cx.notify();
                            });
                        }),
                )
                .into_any_element(),
        );
    }
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .min_w_0()
            .items_stretch()
            .gap_4()
            .child(rail.flex_shrink_0())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(0.0))
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .child(
                        v_flex()
                            .id("settings-tab-scroll")
                            .size_full()
                            .overflow_y_scrollbar()
                            .pl_4()
                            .pt(px(2.0))
                            .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
                            .pb_2()
                            .gap_2()
                            .children(tab_body),
                    ),
            )
            .into_any_element(),
    );

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let next = super::settings_references::read_zotero_settings_from_inputs(view, cx);
                view.state.session.set_zotero_config(next);
                view.dialog_host
                    .set_input_text("settings.zotero.webApiKey", "", window, cx);
                super::super::confirm_and_close_dialog(view, ActiveDialog::Settings, window, cx);
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| {
                view.dialog_host
                    .set_input_text("settings.zotero.webApiKey", "", window, cx);
                close_active_modal(view, window, cx);
            });
        },
    );
    (body, footer)
}

pub(super) fn build_settings_general_tab(
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let w_start = weak.clone();
    let start_cb = render_checkbox_line(
        "settings-start-screen",
        cat.translate("dialogs.settings.showStartScreen"),
        st.show_start_screen,
        move |checked, _, app| {
            let _ = w_start.update(app, |v, cx| {
                v.dialog_host.settings.show_start_screen = *checked;
                cx.notify();
            });
        },
    );

    let w_fonts = weak.clone();
    let fonts_cb = render_checkbox_line(
        "settings-filter-fonts",
        cat.translate("dialogs.settings.filterFonts"),
        st.filter_fonts_by_language,
        move |checked, _, app| {
            let _ = w_fonts.update(app, |v, cx| {
                v.dialog_host.settings.filter_fonts_by_language = *checked;
                cx.notify();
            });
        },
    );

    let w_master_offer = weak.clone();
    let master_offer_cb = render_checkbox_line(
        "settings-offer-master-conversion",
        cat.translate("dialogs.settings.offerMasterDocConversion"),
        st.offer_master_doc_conversion,
        move |checked, _, app| {
            let _ = w_master_offer.update(app, |v, cx| {
                v.dialog_host.settings.offer_master_doc_conversion = *checked;
                cx.notify();
            });
        },
    );

    let chrome_opts = [
        (
            ChromeMode::ModernRibbon,
            cat.translate("desktop.chromeModeModern"),
        ),
        (
            ChromeMode::ClassicMenus,
            cat.translate("desktop.chromeModeClassic"),
        ),
    ];
    let w_chrome = weak.clone();
    let chrome_row = render_radio_selector(
        "settings-chrome-radio",
        &chrome_opts,
        st.chrome_mode,
        true,
        move |mode, _, app| {
            let _ = w_chrome.update(app, |v, cx| {
                v.dialog_host.settings.chrome_mode = mode;
                cx.notify();
            });
        },
        cx,
    );

    let unit_opts = [
        (
            MeasurementSystem::Metric,
            cat.translate("dialogs.settings.measurementMetric"),
        ),
        (
            MeasurementSystem::Imperial,
            cat.translate("dialogs.settings.measurementImperial"),
        ),
    ];
    let w_unit = weak.clone();
    let unit_row = render_radio_selector(
        "settings-unit-radio",
        &unit_opts,
        st.measurement_system,
        true,
        move |sys, _, app| {
            let _ = w_unit.update(app, |v, cx| {
                v.dialog_host.settings.measurement_system = sys;
                cx.notify();
            });
        },
        cx,
    );

    let dir_opts = [
        DirectionChoice::Auto,
        DirectionChoice::Ltr,
        DirectionChoice::Rtl,
    ]
    .map(|dir| (dir, cat.translate(dir.label_key())));
    let w_dir = weak.clone();
    let dir_row = render_radio_selector(
        "settings-dir-radio",
        &dir_opts,
        st.direction,
        true,
        move |dir, _, app| {
            let _ = w_dir.update(app, |v, cx| {
                v.dialog_host.settings.direction = dir;
                cx.notify();
            });
        },
        cx,
    );

    let lang_opts: Vec<(Locale, String)> = Locale::ALL
        .iter()
        .map(|&loc| (loc, locale_display_name(loc).to_owned()))
        .collect();
    let w_lang = weak.clone();
    let lang_row = render_dropdown_selector(
        "settings-lang-dd",
        &lang_opts,
        st.locale,
        220.0,
        move |loc, _, app| {
            let _ = w_lang.update(app, |v, cx| {
                v.dialog_host.settings.locale = loc;
                v.dialog_host.settings.direction = DirectionChoice::Auto;
                cx.notify();
            });
        },
        cx,
    );

    let auto_save_opts: Vec<(AutoSaveInterval, String)> = AutoSaveInterval::ALL
        .iter()
        .map(|&interval| (interval, cat.translate(interval.label_key())))
        .collect();
    let w_autosave = weak.clone();
    let auto_save_row = render_dropdown_selector(
        "settings-autosave-dd",
        &auto_save_opts,
        st.auto_save_interval,
        200.0,
        move |interval, _, app| {
            let _ = w_autosave.update(app, |v, cx| {
                v.dialog_host.settings.auto_save_interval = interval;
                cx.notify();
            });
        },
        cx,
    );

    let wc_opts: Vec<(WordCountMethod, String)> = WordCountMethod::ALL
        .iter()
        .map(|&m| {
            (
                m,
                cat.translate(super::super::find_replace::word_count_method_label_key(m)),
            )
        })
        .collect();
    let w_wc = weak.clone();
    let wc_row = render_dropdown_selector(
        "settings-word-count-method-dd",
        &wc_opts,
        st.word_count_method,
        260.0,
        move |method, _, app| {
            let _ = w_wc.update(app, |v, cx| {
                v.dialog_host.settings.word_count_method = method;
                cx.notify();
            });
        },
        cx,
    );
    let wc_desc = div()
        .w_full()
        .min_w_0()
        .px_2p5()
        .py_1p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary)
        .text_xs()
        .line_height(gpui_kit::relative(1.4))
        .text_color(cx.theme().muted_foreground)
        .child(
            cat.translate(super::super::find_replace::word_count_method_desc_key(
                st.word_count_method,
            )),
        )
        .into_any_element();

    let mut items = vec![
        section_heading(cat.translate("dialogs.settings.generalTab"), cx),
        start_cb,
        fonts_cb,
        master_offer_cb,
        form_row(
            cat.translate("dialogs.settings.autoSaveInterval"),
            auto_save_row,
            cx,
        ),
        form_row(
            cat.translate("dialogs.settings.wordCountMethod"),
            wc_row,
            cx,
        ),
        wc_desc,
        form_row(cat.translate("dialogs.settings.chromeMode"), chrome_row, cx),
        form_row(
            cat.translate("dialogs.settings.measurementUnit"),
            unit_row,
            cx,
        ),
    ];
    let show_direction = st
        .feature_visibility
        .is_enabled(FeatureGroup::MultiLanguage)
        || st.direction == DirectionChoice::Rtl
        || st.locale.direction() == TextDirection::Rtl;
    if show_direction {
        items.push(form_row(
            cat.translate("dialogs.settings.interfaceDirection"),
            dir_row,
            cx,
        ));
    }
    items.push(form_row(
        cat.translate("desktop.interfaceLanguage"),
        lang_row,
        cx,
    ));
    items
}

pub(super) fn build_settings_appearance_tab(
    ws: &AppWorkspaceView,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let st = &ws.dialog_host.settings;
    let theme_opts = [
        (UiThemePreference::System, cat.translate("view.themeSystem")),
        (UiThemePreference::Light, cat.translate("view.themeLight")),
        (UiThemePreference::Dark, cat.translate("view.themeDark")),
        (
            UiThemePreference::HighContrastDark,
            cat.translate("view.themeHighContrastDark"),
        ),
    ];
    let w_theme = weak.clone();
    let theme_row = render_dropdown_selector(
        "settings-theme-dd",
        &theme_opts,
        st.theme,
        220.0,
        move |pref, _, app| {
            let _ = w_theme.update(app, |v, cx| {
                v.dialog_host.settings.theme = pref;
                cx.notify();
            });
        },
        cx,
    );

    let w_dark = weak.clone();
    let dark_cb = render_checkbox_line(
        "settings-dark-canvas",
        cat.translate("dialogs.settings.darkCanvas"),
        st.dark_canvas,
        move |checked, _, app| {
            let _ = w_dark.update(app, |v, cx| {
                v.dialog_host.settings.dark_canvas = *checked;
                cx.notify();
            });
        },
    );

    let w_ribbon = weak.clone();
    let ribbon_cb = render_checkbox_line(
        "settings-ribbon-collapsed",
        cat.translate("view.ribbonCollapsed"),
        st.ribbon_collapsed,
        move |checked, _, app| {
            let _ = w_ribbon.update(app, |v, cx| {
                v.dialog_host.settings.ribbon_collapsed = *checked;
                cx.notify();
            });
        },
    );

    let stepper = render_numeric_stepper(
        &ws.dialog_host,
        weak.clone(),
        NumericStepperConfig {
            key: "settings.ui_scale",
            kind: StepperValueKind::Percent {
                step: 5.0,
                min: 75.0,
                max: 200.0,
            },
            system: st.measurement_system,
            width_px: 136.0,
            cat,
        },
        cx,
    );
    let scale_labels: Vec<String> = [75, 100, 125, 150, 200]
        .into_iter()
        .map(|pct| format!("{pct}%"))
        .collect();
    let selected_scale_idx = scale_labels
        .iter()
        .position(|label| st.ui_scale_pct_text.trim() == label);
    let scale_labels_cb = scale_labels.clone();
    let w_scale = weak.clone();
    let preset_row = h_flex()
        .flex_row_dir(cx)
        .child(render_dropdown_index_selector(
            "settings-scale-dd",
            &scale_labels,
            selected_scale_idx,
            140.0,
            move |idx, window, app| {
                if let Some(val) = scale_labels_cb.get(idx) {
                    let _ = w_scale.update(app, |v, cx| {
                        v.dialog_host.settings.ui_scale_pct_text = val.clone();
                        v.dialog_host
                            .set_input_text("settings.ui_scale", val, window, cx);
                        v.dialog_host.settings.validation_error = None;
                        cx.notify();
                    });
                }
            },
            cx,
        ));

    vec![
        section_heading(cat.translate("dialogs.settings.appearanceTab"), cx),
        form_row(cat.translate("view.theme"), theme_row, cx),
        dark_cb,
        ribbon_cb,
        form_row(cat.translate("view.uiScale"), stepper, cx),
        preset_row.into_any_element(),
    ]
}

pub(super) fn build_settings_editing_tab(
    ws: &AppWorkspaceView,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let st = &ws.dialog_host.settings;
    let host = &ws.dialog_host;

    let grid_spacing_row = form_row(
        cat.translate("dialogs.settings.gridSpacingPt"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "settings.grid_spacing",
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 2.0,
                    min_pt: f64::from(GridConfig::MIN_SPACING_PT),
                    max_pt: f64::from(GridConfig::MAX_SPACING_PT),
                },
                system: st.measurement_system,
                width_px: 150.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    let baseline_step_row = form_row(
        cat.translate("dialogs.settings.baselineStepPt"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "settings.baseline_step",
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 2.0,
                    min_pt: f64::from(GridConfig::MIN_SPACING_PT),
                    max_pt: f64::from(GridConfig::MAX_SPACING_PT),
                },
                system: st.measurement_system,
                width_px: 150.0,
                cat,
            },
            cx,
        ),
        cx,
    );

    let w1 = weak.clone();
    let w2 = weak.clone();
    let w3 = weak.clone();
    let w4 = weak.clone();
    let w5 = weak.clone();
    let w_reset = weak.clone();

    let mut qat_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .w_full()
        .min_w_0()
        .gap_1p5();
    for slot_id in QAT_CUSTOMIZABLE_SLOTS
        .iter()
        .copied()
        .filter(|id| st.feature_visibility.is_slot_visible(id))
    {
        let label = slot_descriptor(slot_id)
            .map(|d| cat.translate(d.label_key))
            .unwrap_or_else(|| (*slot_id).to_owned());
        let active = st.qat_slots.iter().any(|s| s == slot_id);
        let w = weak.clone();
        qat_row = qat_row.child(
            option_pill(
                SharedString::from(format!("settings-qat-{slot_id}")),
                label,
                active,
                cx,
            )
            .icon(lucide_15_icon(slot_icon(slot_id)))
            .on_click(move |_, _, app| {
                let _ = w.update(app, |v, cx| {
                    v.dialog_host.settings.toggle_qat_slot(slot_id);
                    cx.notify();
                });
            }),
        );
    }

    let show_grid_controls = st
        .feature_visibility
        .is_enabled(FeatureGroup::ShapesAndObjects)
        || st
            .feature_visibility
            .is_enabled(FeatureGroup::DesktopPublishing);
    let mut items = vec![section_heading(
        cat.translate("dialogs.settings.editingTab"),
        cx,
    )];
    if show_grid_controls {
        items.push(grid_spacing_row);
        items.push(baseline_step_row);
        items.push(render_checkbox_line(
            "settings-gridlines",
            cat.translate("view.gridlines"),
            st.show_gridlines,
            move |checked, _, app| {
                let _ = w1.update(app, |v, cx| {
                    v.dialog_host.settings.show_gridlines = *checked;
                    cx.notify();
                });
            },
        ));
        items.push(render_checkbox_line(
            "settings-snap-grid",
            cat.translate("view.snapToGrid"),
            st.snap_to_grid,
            move |checked, _, app| {
                let _ = w2.update(app, |v, cx| {
                    v.dialog_host.settings.snap_to_grid = *checked;
                    cx.notify();
                });
            },
        ));
        items.push(render_checkbox_line(
            "settings-baseline-grid",
            cat.translate("view.baselineGrid"),
            st.show_baseline_grid,
            move |checked, _, app| {
                let _ = w3.update(app, |v, cx| {
                    v.dialog_host.settings.show_baseline_grid = *checked;
                    cx.notify();
                });
            },
        ));
    }
    items.push(render_checkbox_line(
        "settings-boundaries",
        cat.translate("view.boundaries"),
        st.show_boundaries,
        move |checked, _, app| {
            let _ = w4.update(app, |v, cx| {
                v.dialog_host.settings.show_boundaries = *checked;
                cx.notify();
            });
        },
    ));
    if st
        .feature_visibility
        .is_enabled(FeatureGroup::StylesAndTemplates)
    {
        items.push(render_checkbox_line(
            "settings-spotlight",
            cat.translate("view.styleSpotlight"),
            st.show_style_spotlight,
            move |checked, _, app| {
                let _ = w5.update(app, |v, cx| {
                    v.dialog_host.settings.show_style_spotlight = *checked;
                    cx.notify();
                });
            },
        ));
    }
    if st
        .feature_visibility
        .is_enabled(FeatureGroup::MultiLanguage)
    {
        let w_lang_tags = weak.clone();
        items.push(render_checkbox_line(
            "settings-language-tags",
            cat.translate("view.languageTags"),
            st.show_language_tags,
            move |checked, _, app| {
                let _ = w_lang_tags.update(app, |v, cx| {
                    v.dialog_host.settings.show_language_tags = *checked;
                    cx.notify();
                });
            },
        ));
        items.push(form_row(
            cat.translate("composer.mode"),
            build_settings_composer_pills(st, weak.clone(), cat, cx),
            cx,
        ));
    }
    items.push(section_heading(cat.translate("qat.title"), cx));
    items.push(qat_row.into_any_element());
    items.push(
        Button::new("settings-qat-reset")
            .icon(lucide_15_icon(IconName::RotateCcw))
            .label(cat.translate("qat.resetDefaults"))
            .small()
            .outline()
            .on_click(move |_, _, app| {
                let _ = w_reset.update(app, |v, cx| {
                    v.dialog_host.settings.qat_slots = default_qat_slots();
                    cx.notify();
                });
            })
            .into_any_element(),
    );
    items
}

pub(super) fn build_settings_composer_pills(
    st: &SettingsDialogState,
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
        "settings-composer-radio",
        &items,
        st.composer_mode,
        true,
        &disabled,
        move |mode, _, app| {
            let _ = weak.update(app, |v, cx| {
                v.dialog_host.settings.composer_mode = mode;
                cx.notify();
            });
        },
        cx,
    )
}

pub(in super::super) fn build_settings_proofing_tab(
    ws: &AppWorkspaceView,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let st = &ws.dialog_host.settings;
    let host = &ws.dialog_host;
    let mut items = vec![section_heading(
        cat.translate("dialogs.settings.proofingTab"),
        cx,
    )];
    if st.feature_visibility.is_enabled(FeatureGroup::Reviewing) {
        items.push(form_row(
            cat.translate("dialogs.settings.authorName"),
            input_control_full_width(host, "settings.author"),
            cx,
        ));
    }
    if st
        .feature_visibility
        .is_enabled(FeatureGroup::MultiLanguage)
    {
        build_settings_dictionaries_section(&mut items, st, weak, cat, cx);
    }
    build_settings_custom_dict_section(&mut items, st, host, weak, cat, cx);
    build_settings_grammar_rules_section(&mut items, st, weak, cat, cx);
    build_settings_languagetool_section(&mut items, st, host, weak, cat, cx);
    items
}

pub(super) fn dictionary_list_scroll_viewport()
-> impl gpui_kit::ParentElement + gpui_kit::Styled + gpui_kit::IntoElement {
    v_flex()
        .w_full()
        .min_w_0()
        .max_h(px(DICTIONARY_LIST_MAX_HEIGHT_PX))
        .overflow_y_scrollbar()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
}

pub(super) fn wrap_dictionary_list_outer_frame(
    list: impl gpui_kit::IntoElement,
    border: gpui_kit::Hsla,
) -> gpui_kit::Div {
    div()
        .w_full()
        .min_w_0()
        .max_h(px(DICTIONARY_LIST_MAX_HEIGHT_PX))
        .border_1()
        .border_color(border)
        .rounded_md()
        .overflow_hidden()
        .child(list)
}

pub(super) fn build_settings_dictionaries_section(
    items: &mut Vec<AnyElement>,
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) {
    let w_install = weak.clone();
    let w_catalog = weak.clone();
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .justify_between()
            .items_center()
            .flex_wrap()
            .gap_1p5()
            .pt_1p5()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("dialogs.settings.proofingDictionariesHeading")),
            )
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_1p5()
                    .child(
                        Button::new("settings-toggle-pack-catalog")
                            .small()
                            .when(st.pack_catalog_open, |b| b.primary())
                            .when(!st.pack_catalog_open, |b| b.outline())
                            .icon(lucide_15_icon(IconName::Download))
                            .label(cat.translate("dialogs.settings.proofingDownloadPacks"))
                            .on_click(move |_, _, app| {
                                let _ = w_catalog.update(app, |view, cx| {
                                    view.dialog_host.settings.pack_catalog_open =
                                        !view.dialog_host.settings.pack_catalog_open;
                                    cx.notify();
                                });
                            }),
                    )
                    .child(
                        Button::new("settings-install-dict-pack")
                            .small()
                            .outline()
                            .icon(lucide_15_icon(IconName::Plus))
                            .label(cat.translate("dialogs.settings.proofingInstallDict"))
                            .on_click(move |_, window, app| {
                                let _ = w_install.update(app, |view, cx| {
                                    view.dialog_host.settings.pending_install_aff_path = None;
                                    view.dialog_host.settings.dictionary_install_guidance = None;
                                    view.open_native_file_dialog(
                                        FileDialogKind::InstallDictionary,
                                        window,
                                        cx,
                                    );
                                });
                            }),
                    ),
            )
            .into_any_element(),
    );
    if let Some(guidance) = st
        .dictionary_install_guidance
        .as_deref()
        .filter(|s| !s.is_empty())
    {
        items.push(
            div()
                .text_xs()
                .px_2p5()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().primary)
                .text_color(cx.theme().foreground)
                .child(guidance.to_owned())
                .into_any_element(),
        );
    }

    let total = st.dictionary_packs.len();
    let has_user_packs = st
        .dictionary_packs
        .iter()
        .any(|p| p.source == DictionaryPackSource::User);
    let mut list = dictionary_list_scroll_viewport();
    for (idx, pack) in st.dictionary_packs.iter().enumerate() {
        list = list.child(render_dictionary_pack_row(
            idx,
            total,
            has_user_packs,
            pack,
            weak,
            cat,
            cx,
        ));
    }
    items.push(wrap_dictionary_list_outer_frame(list, cx.theme().border).into_any_element());

    if st.pack_catalog_open {
        build_extended_pack_catalog_panel(items, st, weak, cat, cx);
    }
}
