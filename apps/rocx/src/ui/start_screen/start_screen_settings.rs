use super::*;

pub(super) fn template_language_options() -> Vec<(&'static str, String)> {
    crate::profile::TEMPLATE_LANGUAGE_SUBFOLDERS
        .iter()
        .map(|&tag| {
            let label = match tag {
                "en-GB" => "English (UK)",
                "en" => "English (US)",
                _ => locale_display_name(Locale::from_bcp47(tag)),
            };
            (tag, label.to_owned())
        })
        .collect()
}

pub(super) fn render_templates_strip(
    props: &StartScreenProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let collapsed = props.state.settings.templates_section_collapsed;
    let on_browse = Rc::clone(&props.on_new_from_template);
    let header = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .child(render_section_collapse_button(
                    SharedString::from("start-templates-toggle"),
                    collapsed,
                    cat,
                    Rc::clone(&props.on_toggle_templates_collapsed),
                    cx,
                ))
                .child(
                    div()
                        .text_sm()
                        .line_height(gpui_kit::relative(1.35))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(cat.translate("startScreen.templates")),
                )
                .when(
                    props
                        .state
                        .chrome
                        .feature_visibility
                        .is_enabled(FeatureGroup::MultiLanguage),
                    |row| {
                        let change = props.on_template_language.clone();
                        row.child(render_dropdown_selector(
                            "home-template-language",
                            &template_language_options(),
                            props.template_language,
                            162.0,
                            move |tag, window, app| change(tag, window, app),
                            cx,
                        ))
                    },
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .child(render_preview_size_selector(
                    "start-templates-preview-size",
                    props.state.settings.templates_preview_size,
                    cat,
                    Rc::clone(&props.on_set_templates_preview_size),
                    cx,
                ))
                .child(
                    Button::new("start-screen-browse-templates")
                        .icon(lucide_15_icon(IconName::FolderOpen))
                        .label(cat.translate("desktop.browse"))
                        .small()
                        .outline()
                        .on_click(move |_, window, cx| on_browse(window, cx)),
                ),
        );

    if collapsed {
        return v_flex().gap_3().child(header).into_any_element();
    }

    if props.model.template_items.is_empty() {
        return v_flex()
            .gap_3()
            .child(header)
            .child(
                div()
                    .p_4()
                    .rounded_sm()
                    .border_1()
                    .border_color(props.tokens.ribbon_border)
                    .bg(props.tokens.ribbon_group_bg)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("startScreen.emptyTemplates")),
            )
            .into_any_element();
    }

    let mut strip = h_flex().flex_row_dir(cx).flex_wrap().gap_3();
    for (idx, tpl) in props.model.template_items.iter().enumerate() {
        strip = strip.child(render_start_template_card(idx, tpl, props, cat, cx));
    }

    v_flex()
        .gap_3()
        .child(header)
        .child(strip)
        .into_any_element()
}

pub(super) fn render_start_template_card(
    idx: usize,
    card: &StartScreenTemplateItem,
    props: &StartScreenProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let cb_path = Rc::clone(&props.on_new_from_template_path);
    let cb_blank = Rc::clone(&props.on_new_blank);
    let path_opt = card.path.clone();
    let preview_size = props.state.settings.templates_preview_size;
    let thumb =
        render_start_template_thumbnail(card.preview.as_ref(), preview_size, props, cat, cx);

    div()
        .id(SharedString::from(format!("start-tpl-card-{idx}")))
        .w(px(preview_size.template_card_width_px()))
        .p_2p5()
        .rounded_sm()
        .border_1()
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.ribbon_group_bg)
        .cursor_pointer()
        .on_click(move |_, window, cx| match &path_opt {
            Some(path) => cb_path(path.clone(), window, cx),
            None => cb_blank(window, cx),
        })
        .child(
            v_flex().items_center().gap_2().child(thumb).child(
                v_flex()
                    .w_full()
                    .gap_0p5()
                    .child(
                        div()
                            .text_sm()
                            .line_height(gpui_kit::relative(1.35))
                            .font_weight(FontWeight::MEDIUM)
                            .truncate()
                            .child(card.title.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .line_height(gpui_kit::relative(1.35))
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(card.subtitle.clone()),
                    ),
            ),
        )
        .into_any_element()
}

pub(super) fn render_start_template_thumbnail(
    preview: Option<&TemplatePreviewEntry>,
    size: DocumentPreviewSize,
    props: &StartScreenProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    render_card_thumbnail(preview, IconName::LayoutTemplate, size, props, cat, cx)
}

pub(super) fn render_card_thumbnail(
    preview: Option<&TemplatePreviewEntry>,
    failed_icon: IconName,
    size: DocumentPreviewSize,
    props: &StartScreenProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    render_document_card_thumbnail(preview, failed_icon, size, props.tokens, cat, cx)
}

/// Renders a sized first-page preview thumbnail (`Small`/`Medium`/`Large`) with clean fallback placeholders.
#[must_use]
pub(crate) fn render_document_card_thumbnail(
    preview: Option<&TemplatePreviewEntry>,
    failed_icon: IconName,
    size: DocumentPreviewSize,
    tokens: ChromeUiTokens,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let (thumb_w_px, thumb_h_px) = size.thumbnail_dimensions_px();
    let thumb_w = px(thumb_w_px);
    let thumb_h = px(thumb_h_px);
    let border_color = tokens.ribbon_border;

    match preview {
        Some(TemplatePreviewEntry::Ready(img)) => {
            let img_arc = Arc::clone(img);
            div()
                .w(thumb_w)
                .h(thumb_h)
                .rounded_xs()
                .overflow_hidden()
                .border_1()
                .border_color(border_color)
                .bg(gpui_kit::rgb(0xFFFFFF))
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let _ = window.paint_image(
                                bounds,
                                bounds,
                                Corners::default(),
                                Arc::clone(&img_arc),
                                0,
                                false,
                            );
                        },
                    )
                    .size_full(),
                )
                .into_any_element()
        }
        Some(TemplatePreviewEntry::Failed) => div()
            .w(thumb_w)
            .h(thumb_h)
            .rounded_xs()
            .border_1()
            .border_color(border_color)
            .bg(tokens.pane_bg)
            .flex()
            .items_center()
            .justify_center()
            .child(
                v_flex()
                    .max_w_full()
                    .min_w_0()
                    .items_center()
                    .gap_1p5()
                    .px_2()
                    .child(lucide_15_icon(failed_icon).text_color(cx.theme().muted_foreground))
                    .child(
                        div()
                            .max_w_full()
                            .text_xs()
                            .line_height(gpui_kit::relative(1.35))
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(cat.translate("print.noPreview")),
                    ),
            )
            .into_any_element(),
        None => {
            div()
                .w(thumb_w)
                .h(thumb_h)
                .rounded_xs()
                .overflow_hidden()
                .border_1()
                .border_color(border_color)
                .bg(gpui_kit::rgb(0xFFFFFF))
                .p_3()
                .flex()
                .flex_col()
                .justify_between()
                .child(
                    v_flex()
                        .w_full()
                        .gap_1p5()
                        .child(
                            div()
                                .h(px(6.0))
                                .w(gpui_kit::relative(0.65))
                                .rounded_xs()
                                .bg(border_color),
                        )
                        .child(div().h(px(4.0)).w_full().rounded_xs().bg(border_color))
                        .child(
                            div()
                                .h(px(4.0))
                                .w(gpui_kit::relative(0.80))
                                .rounded_xs()
                                .bg(border_color),
                        ),
                )
                .child(div().w_full().flex().justify_center().child(
                    lucide_15_icon(IconName::FileText).text_color(cx.theme().muted_foreground),
                ))
                .into_any_element()
        }
    }
}

pub(super) fn render_start_screen_settings_panel(
    props: &StartScreenProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let active_theme = props.state.session.ui_theme_preference();
    let active_chrome = props.state.chrome.chrome_mode;
    let active_locale = props.state.session.locale();
    let active_scale = props.state.session.ui_scale().sanitized();
    let on_toggle_startup = Rc::clone(&props.on_toggle_show_on_startup);
    let on_save_settings = Rc::clone(&props.on_save_settings);

    let theme_presets = ui_theme_presets(cat);
    let theme_wires: Vec<&'static str> =
        theme_presets.iter().map(|(wire, _, _, _)| *wire).collect();
    let theme_labels: Vec<String> = theme_presets
        .iter()
        .map(|(_, _, _, label)| label.clone())
        .collect();
    let selected_theme_idx = theme_presets
        .iter()
        .position(|(_, pref, _, _)| *pref == active_theme);
    let d_theme = Rc::clone(&props.on_slot);
    let theme_row = h_flex()
        .flex_row_dir(cx)
        .child(render_dropdown_index_selector(
            "start-settings-theme-dd",
            &theme_labels,
            selected_theme_idx,
            220.0,
            move |idx, window, cx| {
                if let Some(&wire) = theme_wires.get(idx) {
                    d_theme("view.theme", Some(json!(wire)), window, cx);
                }
            },
            cx,
        ));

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
    let d_chrome = Rc::clone(&props.on_slot);
    let chrome_row = render_radio_selector(
        "start-settings-chrome-radio",
        &chrome_opts,
        active_chrome,
        true,
        move |mode, window, cx| {
            let wire = match mode {
                ChromeMode::ModernRibbon => "modernRibbon",
                ChromeMode::ClassicMenus => "classicMenus",
            };
            d_chrome("view.chrome_mode", Some(json!(wire)), window, cx);
        },
        cx,
    );

    let scale_opts: Vec<(u16, String)> = [100u16, 110, 125, 150, 175, 200]
        .into_iter()
        .map(|pct| (pct, format!("{pct}%")))
        .collect();
    let active_scale_pct = (active_scale.factor() * 100.0).round() as u16;
    let d_scale = Rc::clone(&props.on_slot);
    let scale_row = h_flex().flex_row_dir(cx).child(render_dropdown_selector(
        "start-settings-scale-dd",
        &scale_opts,
        active_scale_pct,
        140.0,
        move |pct, window, cx| {
            let factor = f64::from(pct) / 100.0;
            d_scale("view.uiScale", Some(json!(factor)), window, cx);
        },
        cx,
    ));

    let query = props.language_search.read(cx).value().trim().to_lowercase();
    let locale_opts: Vec<(Locale, String)> = Locale::choices()
        .iter()
        .filter_map(|&loc| {
            let native = locale_display_name(loc);
            let translated = cat.translate(&format!("languageName.{}", loc.bcp47_tag()));
            let label = if rocx_proof::eq_ignore_unicode_case(native, &translated) {
                native.to_owned()
            } else {
                format!("{native} ({translated})")
            };
            (label.to_lowercase().contains(&query)
                || loc.bcp47_tag().to_lowercase().contains(&query))
            .then_some((loc, label))
        })
        .collect();
    let d_locale = Rc::clone(&props.on_slot);
    let locale_row = v_flex()
        .gap_1()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_1()
                .items_center()
                .child(lucide_15_icon(IconName::Search))
                .child(Input::new(props.language_search).small().w_full()),
        )
        .child(crate::ui::dialogs::render_dropdown_menu_with_label(
            "start-settings-locale-dd",
            active_locale.native_name().to_owned(),
            &locale_opts
                .iter()
                .map(|(_, label)| label.clone())
                .collect::<Vec<_>>(),
            locale_opts
                .iter()
                .position(|(loc, _)| *loc == active_locale),
            locale_opts.is_empty(),
            250.0,
            move |index, window, cx| {
                if let Some((loc, _)) = locale_opts.get(index) {
                    d_locale("view.setLocale", Some(json!(loc.bcp47_tag())), window, cx);
                }
            },
            cx,
        ));

    let qat_controls = render_settings_qat_controls(props, cat, cx);
    let classic_tb_controls = render_settings_classic_toolbar_controls(props, cat, cx);
    let on_ribbon_collapse = Rc::clone(&props.on_slot);

    let vis = props.state.chrome.feature_visibility;
    let enabled_count = vis.enabled_count().to_string();
    let total_count = crate::feature_groups::FeatureGroup::ALL.len().to_string();
    let features_summary = cat
        .format(
            "dialogs.settings.featuresEnabledCount",
            &[
                ("enabled", enabled_count.as_str()),
                ("total", total_count.as_str()),
            ],
        )
        .unwrap_or_else(|_| format!("{enabled_count} / {total_count}"));
    let on_open_features = Rc::clone(&props.on_open_features_settings);
    let on_run_wizard = Rc::clone(&props.on_run_setup_wizard);
    let features_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(features_summary),
        )
        .child(
            Button::new("start-settings-customize-features")
                .icon(lucide_15_icon(IconName::SlidersHorizontal))
                .label(cat.translate("dialogs.settings.featuresTab"))
                .xsmall()
                .outline()
                .on_click(move |_, window, cx| on_open_features(window, cx)),
        )
        .child(
            Button::new("start-settings-run-wizard")
                .icon(lucide_15_icon(IconName::Sparkles))
                .label(cat.translate("dialogs.settings.featuresRunWizard"))
                .xsmall()
                .outline()
                .on_click(move |_, window, cx| on_run_wizard(window, cx)),
        );

    v_flex()
        .p_4()
        .gap_4()
        .rounded_sm()
        .border_1()
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.ribbon_group_bg)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .flex_wrap()
                .gap_2()
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(cat.translate("startScreen.settingsHeading")),
                )
                .child(
                    Button::new("start-settings-back")
                        .icon(lucide_15_icon(IconName::Check))
                        .label(cat.translate("startScreen.saveSettings"))
                        .small()
                        .outline()
                        .on_click(move |_, window, cx| {
                            on_save_settings(window, cx);
                        }),
                ),
        )
        .child(
            Checkbox::new("start-settings-show-startup")
                .checked(props.state.settings.show_start_screen)
                .label(cat.translate("startScreen.showOnStartup"))
                .on_click(move |_, window, cx| on_toggle_startup(window, cx)),
        )
        .child(
            Checkbox::new("start-settings-ribbon-collapsed")
                .checked(props.state.chrome.ribbon_collapsed)
                .label(cat.translate("view.ribbonCollapsed"))
                .on_click(move |_, window, cx| {
                    on_ribbon_collapse("view.ribbonCollapsed", None, window, cx);
                }),
        )
        .child(settings_group(
            cat.translate("dialogs.settings.featuresTab"),
            features_row,
            cx,
        ))
        .child(settings_group(cat.translate("view.theme"), theme_row, cx))
        .child(settings_group(
            cat.translate("desktop.chromeModeToggle"),
            chrome_row,
            cx,
        ))
        .child(settings_group(cat.translate("qat.title"), qat_controls, cx))
        .child(settings_group(
            cat.translate("ribbon.classicToolbars"),
            classic_tb_controls,
            cx,
        ))
        .child(settings_group(cat.translate("view.uiScale"), scale_row, cx))
        .child(settings_group(
            cat.translate("desktop.interfaceLanguage"),
            locale_row,
            cx,
        ))
        .into_any_element()
}

pub(super) fn render_settings_qat_controls(
    props: &StartScreenProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let vis = props.state.chrome.feature_visibility;
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (idx, &slot_id) in QAT_CUSTOMIZABLE_SLOTS.iter().enumerate() {
        if !vis.is_slot_visible(slot_id) {
            continue;
        }
        let active = props.state.chrome.qat_slots.iter().any(|s| s == slot_id);
        let label = slot_descriptor(slot_id)
            .map_or_else(|| slot_id.to_owned(), |d| cat.translate(d.label_key));
        let prefix = if active { "−" } else { "+" };
        let on_toggle = Rc::clone(&props.on_toggle_qat_slot);
        row = row.child(
            Button::new(SharedString::from(format!("start-settings-qat-{idx}")))
                .icon(lucide_15_icon(slot_icon(slot_id)))
                .label(format!("{prefix} {label}"))
                .xsmall()
                .outline()
                .selected(active)
                .on_click(move |_, window, cx| on_toggle(slot_id, window, cx)),
        );
    }
    let on_reset = Rc::clone(&props.on_reset_qat_slots);
    row.child(
        Button::new("start-settings-qat-reset")
            .icon(lucide_15_icon(IconName::RotateCcw))
            .label(cat.translate("qat.resetDefaults"))
            .xsmall()
            .ghost()
            .on_click(move |_, window, cx| on_reset(window, cx)),
    )
    .into_any_element()
}

pub(super) fn render_settings_classic_toolbar_controls(
    props: &StartScreenProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let toggle_std = Rc::clone(&props.on_toggle_classic_toolbar);
    let toggle_fmt = Rc::clone(&props.on_toggle_classic_toolbar);
    let toggle_rev = Rc::clone(&props.on_toggle_classic_toolbar);
    h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_3()
        .child(
            Checkbox::new("start-settings-classic-std")
                .checked(props.state.chrome.show_classic_standard_toolbar)
                .label(cat.translate("classicMenu.toolbarStandard"))
                .on_click(move |_, window, cx| {
                    toggle_std(ClassicToolbarKind::Standard, window, cx)
                }),
        )
        .child(
            Checkbox::new("start-settings-classic-fmt")
                .checked(props.state.chrome.show_classic_formatting_toolbar)
                .label(cat.translate("classicMenu.toolbarFormatting"))
                .on_click(move |_, window, cx| {
                    toggle_fmt(ClassicToolbarKind::Formatting, window, cx)
                }),
        )
        .when(
            props
                .state
                .chrome
                .feature_visibility
                .is_enabled(FeatureGroup::Reviewing),
            |row| {
                row.child(
                    Checkbox::new("start-settings-classic-rev")
                        .checked(props.state.chrome.show_classic_reviewing_toolbar)
                        .label(cat.translate("classicToolbar.reviewing"))
                        .on_click(move |_, window, cx| {
                            toggle_rev(ClassicToolbarKind::Reviewing, window, cx)
                        }),
                )
            },
        )
        .when(
            props
                .state
                .chrome
                .feature_visibility
                .is_enabled(FeatureGroup::SecurityPrivacy),
            |row| {
                let toggle_red = Rc::clone(&props.on_toggle_classic_toolbar);
                row.child(
                    Checkbox::new("start-settings-classic-red")
                        .checked(props.state.chrome.show_classic_redaction_toolbar)
                        .label(cat.translate("classicToolbar.redaction"))
                        .on_click(move |_, window, cx| {
                            toggle_red(ClassicToolbarKind::Redaction, window, cx)
                        }),
                )
            },
        )
        .into_any_element()
}

pub(super) fn settings_group(label: String, control: impl IntoElement, cx: &App) -> AnyElement {
    v_flex()
        .gap_1p5()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(control)
        .into_any_element()
}

/// Ensures `UiThemePreference` variant import stays coupled for settings controls.
#[allow(dead_code)]
pub(super) const fn _assert_theme_pref_used(_pref: UiThemePreference) {}

/// Ensures `UiScale` variant import stays coupled for settings controls.
#[allow(dead_code)]
pub(super) const fn _assert_ui_scale_used(_scale: UiScale) {}
