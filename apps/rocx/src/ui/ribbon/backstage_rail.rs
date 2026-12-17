use super::*;

/// Renders the full-pane File Backstage overlay (`Esc` or Back closes, personal templates, recent files).
#[must_use]
pub fn render_file_backstage(props: &BackstageProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.state.session.locale());
    let rail = render_backstage_rail(props, cat, cx);

    let recent_files = filter_recent_files_for_sandbox(
        &props.state.settings.recent_files,
        props.state.session.sandbox(),
    );

    let show_templates = props
        .state
        .chrome
        .feature_visibility
        .is_enabled(FeatureGroup::StylesAndTemplates);
    let templates_section =
        show_templates.then(|| render_backstage_templates_section(props, cat, cx));
    let recent_section = render_backstage_recent_section(props, &recent_files, cat, cx);

    let is_dark = should_use_dark_branding(cx);
    let header = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_4()
        .pb_3()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .when_some(render_brand_logo(is_dark, 320, 128, cx), |row, logo| {
            row.child(
                img(ImageSource::Render(logo))
                    .w(px(160.0))
                    .h(px(64.0))
                    .object_fit(ObjectFit::Contain),
            )
        })
        .child(
            div()
                .text_lg()
                .font_weight(FontWeight::BOLD)
                .truncate()
                .child(props.state.window_title()),
        );

    let right_panel = v_flex()
        .flex_1()
        .h_full()
        .p_6()
        .gap_6()
        .overflow_y_scrollbar()
        .bg(props.tokens.backstage_panel_bg)
        .child(header)
        .when_some(templates_section, |panel, tpl| panel.child(tpl))
        .child(recent_section);

    h_flex()
        .id("rocx-file-backstage")
        .flex_row_dir(cx)
        .flex_1()
        .w_full()
        .h_full()
        .child(rail)
        .child(right_panel)
        .into_any_element()
}

pub(super) fn render_backstage_rail(
    props: &BackstageProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let on_close = Rc::clone(&props.on_close);
    let on_start_screen = Rc::clone(&props.on_open_start_screen);
    let on_new_blank = Rc::clone(&props.on_new_blank);
    let on_save_tpl = Rc::clone(&props.on_save_as_template);
    let on_new_win = Rc::clone(&props.on_new_window);
    let on_about = Rc::clone(&props.on_about);

    let slot_btn = |slot_id: &'static str, label_key: &'static str| {
        let st = crate::chrome_router::HostChromeRouter::slot_state(
            &props.state.session,
            &props.state.chrome,
            slot_id,
        );
        let shortcut = crate::keymap_bridge::shortcut_label_for_slot(
            slot_id,
            &props.state.settings.custom_shortcuts,
        );
        let dispatch = Rc::clone(&props.on_slot);
        let label_text = if crate::chrome_router::slot_opens_dialog_in_menu(slot_id) {
            crate::chrome_router::ensure_menu_ellipsis(cat.translate(label_key))
        } else {
            cat.translate(label_key)
        };
        let mut row = h_flex()
            .flex_row_dir(cx)
            .flex_1()
            .w_full()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap_3()
            .child(div().truncate().child(label_text.clone()));
        if let Some(sc) = shortcut {
            row = row.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(props.tokens.backstage_rail_fg.opacity(0.72))
                    .child(sc),
            );
        }
        let btn = Button::new(SharedString::from(format!("backstage-{slot_id}")))
            .icon(lucide_15_icon(crate::ui::slot_widgets::slot_icon(slot_id)))
            .small()
            .ghost()
            .w_full()
            .justify_start()
            .disabled(!st.enabled)
            .tooltip(if st.enabled {
                cat.translate(label_key)
            } else {
                st.disabled_reason
            })
            .text_color(props.tokens.backstage_rail_fg)
            .child(row)
            .on_click(move |_, window, cx| dispatch(slot_id, None, window, cx))
            .into_any_element();
        wrap_help_target(
            btn,
            props.help_registry,
            HelpTarget::Slot(slot_id),
            HELP_PRIORITY_CONTROL,
            cat.translate(label_key),
        )
    };

    let vis = props.state.chrome.feature_visibility;
    let show_templates = vis.is_enabled(FeatureGroup::StylesAndTemplates);
    let show_multi_export = vis.is_enabled(FeatureGroup::MultiFormatExport);
    let edition_actions = props
        .state
        .edition_hooks
        .ui_actions(&props.state.session, &props.state.profile);

    v_flex()
        .w(px(230.0))
        .h_full()
        .p_3()
        .gap_1p5()
        .overflow_y_scrollbar()
        .bg(props.tokens.backstage_rail_bg)
        .text_color(props.tokens.backstage_rail_fg)
        .child(
            Button::new("backstage-close-btn")
                .icon(lucide_15_icon(if LayoutDirection::global(cx).is_rtl() {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronLeft
                }))
                .label(cat.translate("common.close"))
                .small()
                .ghost()
                .text_color(props.tokens.backstage_rail_fg)
                .on_click(move |_, window, cx| on_close(window, cx)),
        )
        .child(div().h(px(1.0)).w_full().bg(cx.theme().border.opacity(0.3)))
        .child(
            Button::new("backstage-file.startScreen")
                .icon(lucide_15_icon(IconName::House))
                .label(cat.translate("file.startScreen"))
                .small()
                .ghost()
                .text_color(props.tokens.backstage_rail_fg)
                .on_click(move |_, window, cx| on_start_screen(window, cx)),
        )
        .child(
            Button::new("backstage-new-blank")
                .icon(lucide_15_icon(IconName::FilePlus))
                .label(cat.translate("desktop.fileNew"))
                .small()
                .ghost()
                .text_color(props.tokens.backstage_rail_fg)
                .on_click(move |_, window, cx| on_new_blank(window, cx)),
        )
        .when(show_templates, |rail| {
            rail.child(slot_btn(
                "file.newFromTemplate",
                "desktop.fileNewFromTemplate",
            ))
        })
        .child(slot_btn("file.open", "toolbar.open"))
        .child(slot_btn("file.save", "toolbar.save"))
        .child(slot_btn("file.saveAs", "desktop.fileSaveAs"))
        .when(show_templates, |rail| {
            rail.child(
                Button::new("backstage-save-template")
                    .icon(lucide_15_icon(IconName::LayoutTemplate))
                    .label(cat.translate("desktop.saveAsTemplate"))
                    .small()
                    .ghost()
                    .text_color(props.tokens.backstage_rail_fg)
                    .on_click(move |_, window, cx| on_save_tpl(window, cx)),
            )
        })
        .when(show_multi_export, |rail| {
            rail.child(slot_btn("file.exportMarkdown", "toolbar.exportMarkdown"))
                .child(slot_btn("file.exportOdt", "toolbar.exportOdt"))
                .child(slot_btn("file.exportFodt", "toolbar.exportFodt"))
                .child(slot_btn("file.exportHwpx", "toolbar.exportHwpx"))
                .child(slot_btn("file.exportRtf", "toolbar.exportRtf"))
                .child(slot_btn("file.exportTxt", "toolbar.exportTxt"))
                .child(slot_btn("file.exportHtml", "toolbar.exportHtml"))
                .child(slot_btn("file.exportEpub", "toolbar.exportEpub"))
        })
        .child(slot_btn("file.exportPdf", "toolbar.exportPdf"))
        .child(div().h(px(1.0)).w_full().bg(cx.theme().border.opacity(0.3)))
        .when(show_multi_export, |rail| {
            rail.child(slot_btn("file.exportMulti", "file.exportMulti"))
        })
        .child(slot_btn("file.print", "toolbar.print"))
        .when(show_templates, |rail| {
            let st = slot_state(&props.state.session, "file.updateAttachedTemplate");
            let dispatch = Rc::clone(&props.on_slot);
            let payload = backstage_update_template_payload(
                &props.state.profile,
                props.state.session.sandbox(),
            );
            rail.child(
                Button::new("backstage-file.updateAttachedTemplate")
                    .icon(lucide_15_icon(crate::ui::slot_widgets::slot_icon(
                        "file.updateAttachedTemplate",
                    )))
                    .label(cat.translate("desktop.updateTemplate"))
                    .small()
                    .ghost()
                    .disabled(!st.enabled)
                    .tooltip(if st.enabled {
                        cat.translate("desktop.updateTemplate")
                    } else {
                        st.disabled_reason
                    })
                    .text_color(props.tokens.backstage_rail_fg)
                    .on_click(move |_, window, cx| {
                        dispatch(
                            "file.updateAttachedTemplate",
                            Some(payload.clone()),
                            window,
                            cx,
                        );
                    }),
            )
        })
        .child(
            Button::new("backstage-new-window")
                .icon(lucide_15_icon(IconName::AppWindow))
                .label(cat.translate("desktop.newWindow"))
                .small()
                .ghost()
                .text_color(props.tokens.backstage_rail_fg)
                .on_click(move |_, window, cx| on_new_win(window, cx)),
        )
        .child(slot_btn("file.properties", "desktop.documentProperties"))
        .child(slot_btn("file.documentLibrary", "file.documentLibrary"))
        .when(!edition_actions.is_empty(), |rail| {
            let mut r = rail.child(div().h(px(1.0)).w_full().bg(cx.theme().border.opacity(0.3)));
            for action in edition_actions {
                let icon = match action.category {
                    EditionActionCategory::Export => IconName::FileOutput,
                    EditionActionCategory::Security => IconName::ShieldCheck,
                    EditionActionCategory::Governance => IconName::Tag,
                };
                let aid = action.id;
                let on_ed = Rc::clone(&props.on_edition_action);
                r = r.child(
                    Button::new(SharedString::from(format!("backstage-edition-{aid}")))
                        .icon(lucide_15_icon(icon))
                        .label(action.label)
                        .small()
                        .ghost()
                        .w_full()
                        .justify_start()
                        .text_color(props.tokens.backstage_rail_fg)
                        .on_click(move |_, window, cx| on_ed(aid.clone(), window, cx)),
                );
            }
            r
        })
        .child(slot_btn("app.settings", "desktop.settings"))
        .child(slot_btn("help.onlineHelp", "help.onlineHelp"))
        .child(slot_btn("help.howTo", "help.howTo"))
        .when(props.state.chrome.updates_enabled, |rail| {
            rail.child(slot_btn("help.checkForUpdates", "help.checkForUpdates"))
        })
        .child(wrap_help_target(
            Button::new("backstage-about")
                .icon(lucide_15_icon(IconName::Info))
                .label(cat.translate("desktop.about"))
                .small()
                .ghost()
                .text_color(props.tokens.backstage_rail_fg)
                .on_click(move |_, window, cx| on_about(window, cx))
                .into_any_element(),
            props.help_registry,
            HelpTarget::Slot("help.about"),
            HELP_PRIORITY_CONTROL,
            cat.translate("desktop.about"),
        ))
        .child(div().h(px(1.0)).w_full().bg(cx.theme().border.opacity(0.3)))
        .child(slot_btn("file.exit", "file.exit"))
        .into_any_element()
}

pub(super) fn render_template_thumbnail_box(
    preview: Option<&TemplatePreviewEntry>,
    props: &BackstageProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    render_document_card_thumbnail(
        preview,
        IconName::LayoutTemplate,
        props.state.settings.templates_preview_size,
        props.tokens,
        cat,
        cx,
    )
}

pub(super) fn render_backstage_template_card(
    idx: usize,
    card: &BackstageTemplateCard,
    props: &BackstageProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let cb_path = Rc::clone(&props.on_new_from_template_path);
    let cb_blank = Rc::clone(&props.on_new_blank);
    let path_opt = card.path.clone();
    let thumb_box = render_template_thumbnail_box(card.preview.as_ref(), props, cat, cx);
    let card_w = props
        .state
        .settings
        .templates_preview_size
        .template_card_width_px();

    div()
        .id(SharedString::from(format!("backstage-tpl-{idx}")))
        .w(px(card_w))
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
            v_flex().items_center().gap_2().child(thumb_box).child(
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

pub(super) fn render_backstage_templates_section(
    props: &BackstageProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let collapsed = props.state.settings.templates_section_collapsed;
    let browse_dispatch = Rc::clone(&props.on_slot);

    let mut section = v_flex().gap_2().child(
        h_flex()
            .flex_row_dir(cx)
            .justify_between()
            .items_center()
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_2()
                    .child(render_section_collapse_button(
                        SharedString::from("backstage-templates-toggle"),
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
                            .child(cat.translate("desktop.fileNewFromTemplate")),
                    ),
            )
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_2()
                    .child(render_preview_size_selector(
                        "backstage-templates-preview-size",
                        props.state.settings.templates_preview_size,
                        cat,
                        Rc::clone(&props.on_set_templates_preview_size),
                        cx,
                    ))
                    .child(
                        Button::new("backstage-browse-template")
                            .icon(lucide_15_icon(IconName::FolderOpen))
                            .label(cat.translate("desktop.browse"))
                            .small()
                            .outline()
                            .on_click(move |_, window, cx| {
                                browse_dispatch("file.newFromTemplate", None, window, cx);
                            }),
                    ),
            ),
    );

    if collapsed {
        return section.into_any_element();
    }

    let mut cards = h_flex().flex_row_dir(cx).flex_wrap().gap_3();
    if props.template_cards.is_empty() {
        for (idx, path) in props.personal_templates.iter().enumerate() {
            let fallback_card = BackstageTemplateCard {
                title: path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Template")
                    .to_owned(),
                subtitle: path.display().to_string(),
                path: Some(path.clone()),
                preview: None,
            };
            cards = cards.child(render_backstage_template_card(
                idx,
                &fallback_card,
                props,
                cat,
                cx,
            ));
        }
    } else {
        for (idx, card) in props.template_cards.iter().enumerate() {
            cards = cards.child(render_backstage_template_card(idx, card, props, cat, cx));
        }
    }

    section = section.child(cards);
    section.into_any_element()
}

/// Formats a recent document path into `(filename, parent_directory_path)` for two-line menus.
#[must_use]
pub fn format_recent_menu_entry(path: &std::path::Path) -> (String, String) {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Document.docx")
        .to_owned();
    let parent = path
        .parent()
        .map(|p| p.display().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_default();
    (name, parent)
}

pub(super) fn render_backstage_recent_section(
    props: &BackstageProps<'_>,
    recent_files: &[PathBuf],
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let collapsed = props.state.settings.recent_section_collapsed;
    let mut section = v_flex().gap_2().child(
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .gap_2()
            .child(render_section_collapse_button(
                SharedString::from("backstage-recent-toggle"),
                collapsed,
                cat,
                Rc::clone(&props.on_toggle_recent_collapsed),
                cx,
            ))
            .child(
                div()
                    .text_sm()
                    .line_height(gpui_kit::relative(1.35))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(cat.translate("desktop.recentFiles")),
            ),
    );
    if collapsed {
        return section.into_any_element();
    }

    let mut list = v_flex().gap_1();
    for (idx, path) in recent_files.iter().enumerate() {
        let (name, parent_dir) = format_recent_menu_entry(path);
        let cb = Rc::clone(&props.on_open_recent);
        let owned = path.clone();

        list = list.child(
            div()
                .id(SharedString::from(format!("backstage-recent-{idx}")))
                .px_3()
                .py_2()
                .rounded_sm()
                .border_1()
                .border_color(props.tokens.ribbon_border)
                .bg(props.tokens.ribbon_group_bg)
                .cursor_pointer()
                .on_click(move |_, window, cx| cb(owned.clone(), window, cx))
                .child(
                    v_flex()
                        .gap_0p5()
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(name))
                        .when(!parent_dir.is_empty(), |col| {
                            col.child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .truncate()
                                    .child(parent_dir),
                            )
                        }),
                ),
        );
    }

    section = section.child(list);
    section.into_any_element()
}

/// Renders the currently active collapsible Side Pane (`None` returns empty `None`).
#[must_use]
pub fn render_active_side_pane(props: &SidePaneProps<'_>, cx: &App) -> Option<AnyElement> {
    let locale: Locale = props.state.session.locale();
    let cat = catalog(locale);

    match props.state.chrome.active_panel {
        ActivePanel::None => None,
        ActivePanel::Navigation => Some(render_navigation_pane(props, cat, cx)),
        ActivePanel::Styles => Some(render_styles_pane(props, cat, cx)),
        ActivePanel::StyleInspector => Some(render_style_inspector_pane(props, cat, cx)),
        ActivePanel::Comments => Some(render_comments_pane(props.comments_pane, cx)),
        ActivePanel::Reviewing => Some(render_reviewing_pane(props.reviewing_pane, cx)),
        ActivePanel::VersionHistory => Some(render_version_history_pane(props.version_pane, cx)),
        ActivePanel::ImageSettings => Some(render_image_settings_pane(props.image_pane, cx)),
        ActivePanel::TableSettings => Some(render_table_settings_pane(props.table_pane, cx)),
    }
}

pub(crate) fn pane_header(
    title: String,
    close_tip: String,
    tokens: ChromeUiTokens,
    on_close: CustomUiDispatcher,
    cx: &App,
) -> AnyElement {
    h_flex()
        .flex_none()
        .w_full()
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(tokens.ribbon_border)
        .bg(tokens.pane_header_bg)
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            Button::new("side-pane-close-btn")
                .icon(lucide_15_icon(IconName::X))
                .xsmall()
                .ghost()
                .compact()
                .tooltip(close_tip)
                .on_click(move |_, window, cx| on_close(window, cx)),
        )
        .into_any_element()
}

pub(crate) fn render_navigation_pane_body(
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let selected_ix = match props.nav_tab {
        NavigationTabKind::Headings => 0,
        NavigationTabKind::Pages => 1,
        NavigationTabKind::Objects => 2,
        NavigationTabKind::Find => 3,
    };
    let on_tab = Rc::clone(&props.on_select_nav_tab);
    let sub_tabs = TabBar::new("nav-pane-subtabs")
        .segmented()
        .xsmall()
        .selected_index(selected_ix)
        .child(Tab::new().label(cat.translate("navigation.tabs.headings")))
        .child(Tab::new().label(cat.translate("editor.documentViewport")))
        .child(Tab::new().label(cat.translate("navigator.objectsTab")))
        .child(Tab::new().label(cat.translate("navigation.tabs.find")))
        .on_click(move |ix, window, cx| {
            let next = match *ix {
                0 => NavigationTabKind::Headings,
                1 => NavigationTabKind::Pages,
                2 => NavigationTabKind::Objects,
                _ => NavigationTabKind::Find,
            };
            on_tab(next, window, cx);
        });

    let body = match props.nav_tab {
        NavigationTabKind::Headings => render_nav_headings_body(props, cat, cx),
        NavigationTabKind::Pages => render_nav_pages_body(props, cx),
        NavigationTabKind::Objects => render_nav_objects_body(
            props.object_nav,
            props.collapsed_object_kinds,
            &props.state.chrome.feature_visibility,
            cat,
            Rc::clone(&props.on_toggle_object_category),
            Rc::clone(&props.on_jump_object),
            cx,
        ),
        NavigationTabKind::Find => render_nav_find_body(props, cat, cx),
    };

    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(div().p_2().child(sub_tabs))
        .child(body)
        .into_any_element()
}

pub(super) fn render_navigation_pane(
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let pane = v_flex()
        .id("rocx-navigation-pane")
        .flex_none()
        .w(px(280.0))
        .h_full();
    let content = render_navigation_pane_body(props, cat, cx);
    SidePaneLogicalDividerEdge::for_panel(ActivePanel::Navigation)
        .unwrap_or(SidePaneLogicalDividerEdge::End)
        .apply_border(pane, cx)
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.pane_bg)
        .child(pane_header(
            cat.translate("navigation.title"),
            cat.translate("navigation.closeTitle"),
            props.tokens,
            Rc::clone(&props.on_close),
            cx,
        ))
        .child(content)
        .into_any_element()
}

pub(super) fn format_heading_stats(
    item: &NavigationHeadingItem,
    cat: &Catalog,
) -> (String, String) {
    let words_s = item.word_count.to_string();
    let chars_s = item.char_count.to_string();
    let badge = cat
        .format("navigator.wordCountShort", &[("words", words_s.as_str())])
        .unwrap_or_else(|_| format!("{words_s} w"));
    let tip = cat
        .format(
            "navigator.headingStats",
            &[("words", words_s.as_str()), ("chars", chars_s.as_str())],
        )
        .unwrap_or_else(|_| format!("{words_s} words, {chars_s} chars"));
    (badge, tip)
}
