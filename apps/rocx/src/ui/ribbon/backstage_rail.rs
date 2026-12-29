use super::*;

/// Fixed width in logical pixels of the File Backstage left navigation rail.
pub(crate) const BACKSTAGE_RAIL_WIDTH_PX: f32 = 256.0;
/// Base horizontal padding in logical pixels inside the File Backstage left rail.
pub(crate) const BACKSTAGE_RAIL_PAD_X_PX: f32 = 12.0;
/// Base horizontal padding in logical pixels inside the File Backstage right content panel.
pub(crate) const BACKSTAGE_PANEL_PAD_X_PX: f32 = 24.0;

const BACKSTAGE_EXPORT_PRIMARY_SLOT: (&str, &str) = ("file.exportPdf", "toolbar.exportPdf");
const BACKSTAGE_EXPORT_MULTI_FORMAT_SLOTS: &[(&str, &str)] = &[
    ("file.exportOdt", "toolbar.exportOdt"),
    ("file.exportFodt", "toolbar.exportFodt"),
    ("file.exportMarkdown", "toolbar.exportMarkdown"),
    ("file.exportRtf", "toolbar.exportRtf"),
    ("file.exportHtml", "toolbar.exportHtml"),
    ("file.exportEpub", "toolbar.exportEpub"),
    ("file.exportHwpx", "toolbar.exportHwpx"),
    ("file.exportTxt", "toolbar.exportTxt"),
];

/// Returns ordered `(slot_id, label_key)` pairs displayed in the File Backstage Export view.
#[must_use]
pub(crate) fn collect_backstage_export_format_slots(
    show_multi_export: bool,
) -> Vec<(&'static str, &'static str)> {
    let mut slots = Vec::with_capacity(1 + BACKSTAGE_EXPORT_MULTI_FORMAT_SLOTS.len());
    slots.push(BACKSTAGE_EXPORT_PRIMARY_SLOT);
    if show_multi_export {
        slots.extend_from_slice(BACKSTAGE_EXPORT_MULTI_FORMAT_SLOTS);
    }
    slots
}

/// Collects edition-supplied actions belonging in the File Backstage Export section (`Export` only).
#[must_use]
pub(crate) fn collect_backstage_export_edition_actions(
    state: &DocumentWindowState,
) -> Vec<EditionActionDescriptor> {
    state
        .edition_hooks
        .ui_actions(&state.session, &state.profile)
        .into_iter()
        .filter(|action| action.category == EditionActionCategory::Export)
        .collect()
}

/// Toggles between File Backstage `Overview` and `Export` sections when clicking the rail Export entry.
#[must_use]
pub(crate) const fn toggle_backstage_export_section(current: BackstageSection) -> BackstageSection {
    match current {
        BackstageSection::Overview => BackstageSection::Export,
        BackstageSection::Export => BackstageSection::Overview,
    }
}

struct BackstageRailItemSpec {
    id: SharedString,
    icon: IconName,
    label: String,
    tooltip: Option<String>,
    shortcut: Option<String>,
    trailing_chevron: bool,
    selected: bool,
    enabled: bool,
    fg: gpui_kit::Hsla,
}

fn render_backstage_rail_button(
    spec: BackstageRailItemSpec,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let is_rtl = LayoutDirection::global(cx).is_rtl();
    let leading = h_flex()
        .flex_row_dir(cx)
        .flex_1()
        .min_w_0()
        .items_center()
        .justify_flex_start()
        .gap_2p5()
        .child(div().flex_none().child(lucide_15_icon(spec.icon)))
        .child(
            div()
                .min_w_0()
                .line_height(gpui_kit::relative(1.35))
                .truncate()
                .child(spec.label.clone()),
        );

    let row = h_flex()
        .flex_row_dir(cx)
        .flex_1()
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap_2()
        .child(leading)
        .when_some(spec.shortcut, |r, sc| {
            r.child(
                div()
                    .flex_none()
                    .text_xs()
                    .line_height(gpui_kit::relative(1.35))
                    .text_color(spec.fg.opacity(0.72))
                    .child(sc),
            )
        })
        .when(spec.trailing_chevron, |r| {
            r.child(
                div()
                    .flex_none()
                    .text_color(spec.fg.opacity(0.78))
                    .child(lucide_15_icon(if is_rtl {
                        IconName::ChevronLeft
                    } else {
                        IconName::ChevronRight
                    })),
            )
        });

    Button::new(spec.id)
        .w_full()
        .flex_none()
        .h_auto()
        .min_h(px(30.0))
        .px_2p5()
        .py_1()
        .small()
        .ghost()
        .selected(spec.selected)
        .disabled(!spec.enabled)
        .accessibility_label(spec.label)
        .text_color(spec.fg)
        .when_some(spec.tooltip, |btn, tip| btn.tooltip(tip))
        .child(row)
        .on_click(move |_, window, cx| on_click(window, cx))
        .into_any_element()
}

fn render_backstage_rail_divider(cx: &App) -> AnyElement {
    div()
        .flex_none()
        .h(px(1.0))
        .w_full()
        .my_1()
        .bg(cx.theme().border.opacity(0.3))
        .into_any_element()
}

fn render_backstage_slot_button(
    props: &BackstageProps<'_>,
    cat: &Catalog,
    slot_id: &'static str,
    label_key: &'static str,
    cx: &App,
) -> AnyElement {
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
    let raw_label = cat.translate(label_key);
    let label_text = if crate::chrome_router::slot_opens_dialog_in_menu(slot_id) {
        crate::chrome_router::ensure_menu_ellipsis(raw_label.clone())
    } else {
        raw_label.clone()
    };
    let tooltip = if st.enabled {
        raw_label.clone()
    } else {
        st.disabled_reason
    };
    let btn = render_backstage_rail_button(
        BackstageRailItemSpec {
            id: SharedString::from(format!("backstage-{slot_id}")),
            icon: crate::ui::slot_widgets::slot_icon(slot_id),
            label: label_text,
            tooltip: Some(tooltip),
            shortcut,
            trailing_chevron: false,
            selected: false,
            enabled: st.enabled,
            fg: props.tokens.backstage_rail_fg,
        },
        move |window, cx| dispatch(slot_id, None, window, cx),
        cx,
    );
    wrap_help_target(
        btn,
        props.help_registry,
        HelpTarget::Slot(slot_id),
        HELP_PRIORITY_CONTROL,
        raw_label,
    )
}

/// Renders the full-pane File Backstage overlay (`Esc` or Back closes, personal templates, recent files, and Export view).
#[must_use]
pub fn render_file_backstage(props: &BackstageProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.state.session.locale());
    let rail = render_backstage_rail(props, cat, cx);

    let is_dark = should_use_dark_branding(cx);
    let header = h_flex()
        .flex_none()
        .w_full()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_4()
        .px_6()
        .py_4()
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
                .line_height(gpui_kit::relative(1.35))
                .font_weight(FontWeight::BOLD)
                .truncate()
                .child(props.state.window_title()),
        );

    let content_inner = match props.state.chrome.backstage_section {
        BackstageSection::Overview => {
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
            v_flex()
                .w_full()
                .ps(px(BACKSTAGE_PANEL_PAD_X_PX), cx)
                .pe(
                    px(nav_scroll_content_padding_right_px(
                        BACKSTAGE_PANEL_PAD_X_PX,
                    )),
                    cx,
                )
                .py_5()
                .gap_6()
                .when_some(templates_section, |panel, tpl| panel.child(tpl))
                .child(recent_section)
        }
        BackstageSection::Export => v_flex()
            .w_full()
            .ps(px(BACKSTAGE_PANEL_PAD_X_PX), cx)
            .pe(
                px(nav_scroll_content_padding_right_px(
                    BACKSTAGE_PANEL_PAD_X_PX,
                )),
                cx,
            )
            .py_5()
            .gap_6()
            .child(render_backstage_export_section(props, cat, cx)),
    };

    let right_panel = v_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .bg(props.tokens.backstage_panel_bg)
        .child(header)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scrollbar()
                .child(content_inner),
        );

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
    let fg = props.tokens.backstage_rail_fg;
    let is_rtl = LayoutDirection::global(cx).is_rtl();
    let vis = props.state.chrome.feature_visibility;
    let show_templates = vis.is_enabled(FeatureGroup::StylesAndTemplates);
    let active_section = props.state.chrome.backstage_section;

    let on_close = Rc::clone(&props.on_close);
    let on_start_screen = Rc::clone(&props.on_open_start_screen);
    let on_new_blank = Rc::clone(&props.on_new_blank);
    let on_save_tpl = Rc::clone(&props.on_save_as_template);
    let on_new_win = Rc::clone(&props.on_new_window);
    let on_select_section = Rc::clone(&props.on_select_section);
    let on_about = Rc::clone(&props.on_about);

    let close_btn = render_backstage_rail_button(
        BackstageRailItemSpec {
            id: SharedString::from("backstage-close-btn"),
            icon: if is_rtl {
                IconName::ChevronRight
            } else {
                IconName::ChevronLeft
            },
            label: cat.translate("common.close"),
            tooltip: Some(cat.translate("common.close")),
            shortcut: None,
            trailing_chevron: false,
            selected: false,
            enabled: true,
            fg,
        },
        move |window, cx| on_close(window, cx),
        cx,
    );

    let start_label = cat.translate("file.startScreen");
    let start_btn = wrap_help_target(
        render_backstage_rail_button(
            BackstageRailItemSpec {
                id: SharedString::from("backstage-file.startScreen"),
                icon: IconName::House,
                label: start_label.clone(),
                tooltip: Some(start_label.clone()),
                shortcut: None,
                trailing_chevron: false,
                selected: false,
                enabled: true,
                fg,
            },
            move |window, cx| on_start_screen(window, cx),
            cx,
        ),
        props.help_registry,
        HelpTarget::Slot("file.startScreen"),
        HELP_PRIORITY_CONTROL,
        start_label,
    );

    let new_label = cat.translate("desktop.fileNew");
    let new_shortcut = crate::keymap_bridge::shortcut_label_for_slot(
        "file.new",
        &props.state.settings.custom_shortcuts,
    );
    let new_btn = wrap_help_target(
        render_backstage_rail_button(
            BackstageRailItemSpec {
                id: SharedString::from("backstage-new-blank"),
                icon: IconName::FilePlus,
                label: new_label.clone(),
                tooltip: Some(new_label.clone()),
                shortcut: new_shortcut,
                trailing_chevron: false,
                selected: false,
                enabled: true,
                fg,
            },
            move |window, cx| on_new_blank(window, cx),
            cx,
        ),
        props.help_registry,
        HelpTarget::Slot("file.new"),
        HELP_PRIORITY_CONTROL,
        new_label,
    );

    let new_window_label = cat.translate("desktop.newWindow");
    let new_window_btn = wrap_help_target(
        render_backstage_rail_button(
            BackstageRailItemSpec {
                id: SharedString::from("backstage-new-window"),
                icon: IconName::AppWindow,
                label: new_window_label.clone(),
                tooltip: Some(new_window_label.clone()),
                shortcut: None,
                trailing_chevron: false,
                selected: false,
                enabled: true,
                fg,
            },
            move |window, cx| on_new_win(window, cx),
            cx,
        ),
        props.help_registry,
        HelpTarget::Slot("window.newWindow"),
        HELP_PRIORITY_CONTROL,
        new_window_label,
    );

    let save_tpl_label = cat.translate("desktop.saveAsTemplate");
    let save_tpl_btn = render_backstage_rail_button(
        BackstageRailItemSpec {
            id: SharedString::from("backstage-save-template"),
            icon: IconName::LayoutTemplate,
            label: save_tpl_label.clone(),
            tooltip: Some(save_tpl_label),
            shortcut: None,
            trailing_chevron: false,
            selected: false,
            enabled: true,
            fg,
        },
        move |window, cx| on_save_tpl(window, cx),
        cx,
    );

    let export_label = cat.translate("toolbar.export");
    let next_export_section = toggle_backstage_export_section(active_section);
    let export_btn = render_backstage_rail_button(
        BackstageRailItemSpec {
            id: SharedString::from("backstage-export-section"),
            icon: IconName::FileOutput,
            label: export_label.clone(),
            tooltip: Some(export_label),
            shortcut: None,
            trailing_chevron: true,
            selected: active_section == BackstageSection::Export,
            enabled: true,
            fg,
        },
        move |window, cx| on_select_section(next_export_section, window, cx),
        cx,
    );

    let about_label = cat.translate("desktop.about");
    let about_btn = wrap_help_target(
        render_backstage_rail_button(
            BackstageRailItemSpec {
                id: SharedString::from("backstage-about"),
                icon: IconName::Info,
                label: about_label.clone(),
                tooltip: Some(about_label.clone()),
                shortcut: None,
                trailing_chevron: false,
                selected: false,
                enabled: true,
                fg,
            },
            move |window, cx| on_about(window, cx),
            cx,
        ),
        props.help_registry,
        HelpTarget::Slot("help.about"),
        HELP_PRIORITY_CONTROL,
        about_label,
    );

    let edition_file_actions = props
        .state
        .edition_hooks
        .file_menu_actions(&props.state.session);

    let rail_items = v_flex()
        .w_full()
        .ps(px(BACKSTAGE_RAIL_PAD_X_PX), cx)
        .pe(
            px(nav_scroll_content_padding_right_px(BACKSTAGE_RAIL_PAD_X_PX)),
            cx,
        )
        .py_2()
        .gap_1()
        .child(start_btn)
        .child(render_backstage_slot_button(
            props,
            cat,
            "file.documentLibrary",
            "file.documentLibrary",
            cx,
        ))
        .child(new_btn)
        .when(show_templates, |rail| {
            rail.child(render_backstage_slot_button(
                props,
                cat,
                "file.newFromTemplate",
                "desktop.fileNewFromTemplate",
                cx,
            ))
        })
        .child(render_backstage_slot_button(
            props,
            cat,
            "file.open",
            "toolbar.open",
            cx,
        ))
        .child(new_window_btn)
        .child(render_backstage_rail_divider(cx))
        .child(render_backstage_slot_button(
            props,
            cat,
            "file.save",
            "toolbar.save",
            cx,
        ))
        .child(render_backstage_slot_button(
            props,
            cat,
            "file.saveAs",
            "desktop.fileSaveAs",
            cx,
        ))
        .when(show_templates, |rail| rail.child(save_tpl_btn))
        .child(export_btn)
        .child(render_backstage_slot_button(
            props,
            cat,
            "file.print",
            "toolbar.print",
            cx,
        ))
        .child(render_backstage_slot_button(
            props,
            cat,
            "file.properties",
            "desktop.documentProperties",
            cx,
        ))
        .when_some(props.workspace_menu.clone(), |rail, ws| {
            rail.child(
                Button::new("workspace-submenu")
                    .ghost()
                    .w_full()
                    .label(ws.labels.title)
                    .icon(lucide_15_icon(IconName::ChevronRight))
                    .dropdown_menu(move |menu, _, _| ws.populate(menu)),
            )
        })
        .when(!edition_file_actions.is_empty(), |mut rail| {
            for action in edition_file_actions {
                let id = action.id.clone();
                let on_act = Rc::clone(&props.on_edition_action);
                rail = rail.child(render_backstage_rail_button(
                    BackstageRailItemSpec {
                        id: SharedString::from(format!("backstage-file-ed-{id}")),
                        icon: IconName::FilePlus,
                        label: action.label.clone(),
                        tooltip: Some(action.label.clone()),
                        shortcut: None,
                        trailing_chevron: false,
                        selected: false,
                        enabled: true,
                        fg,
                    },
                    move |window, cx| on_act(id.clone(), window, cx),
                    cx,
                ));
            }
            rail
        })
        .child(render_backstage_rail_divider(cx))
        .child(render_backstage_slot_button(
            props,
            cat,
            "app.settings",
            "desktop.settings",
            cx,
        ))
        .child(render_backstage_slot_button(
            props,
            cat,
            "help.onlineHelp",
            "help.onlineHelp",
            cx,
        ))
        .child(render_backstage_slot_button(
            props,
            cat,
            "help.howTo",
            "help.howTo",
            cx,
        ))
        .when(props.state.chrome.updates_enabled, |rail| {
            rail.child(render_backstage_slot_button(
                props,
                cat,
                "help.checkForUpdates",
                "help.checkForUpdates",
                cx,
            ))
        })
        .child(about_btn)
        .child(render_backstage_rail_divider(cx))
        .child(render_backstage_slot_button(
            props,
            cat,
            "file.exit",
            "file.exit",
            cx,
        ));

    v_flex()
        .id("backstage-rail")
        .flex_none()
        .w(px(BACKSTAGE_RAIL_WIDTH_PX))
        .h_full()
        .bg(props.tokens.backstage_rail_bg)
        .text_color(fg)
        .border_e(px(1.0), cx)
        .border_color(props.tokens.ribbon_border)
        .child(
            div()
                .flex_none()
                .w_full()
                .ps(px(BACKSTAGE_RAIL_PAD_X_PX), cx)
                .pe(
                    px(nav_scroll_content_padding_right_px(BACKSTAGE_RAIL_PAD_X_PX)),
                    cx,
                )
                .pt_3()
                .pb_2()
                .border_b_1()
                .border_color(cx.theme().border.opacity(0.3))
                .child(close_btn),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scrollbar()
                .child(rail_items),
        )
        .into_any_element()
}

fn render_backstage_export_slot_card(
    props: &BackstageProps<'_>,
    cat: &Catalog,
    slot_id: &'static str,
    label_key: &'static str,
    cx: &App,
) -> AnyElement {
    let st = crate::chrome_router::HostChromeRouter::slot_state(
        &props.state.session,
        &props.state.chrome,
        slot_id,
    );
    let dispatch = Rc::clone(&props.on_slot);
    let raw_label = cat.translate(label_key);
    let label_text = if crate::chrome_router::slot_opens_dialog_in_menu(slot_id) {
        crate::chrome_router::ensure_menu_ellipsis(raw_label.clone())
    } else {
        raw_label.clone()
    };
    let tooltip = if st.enabled {
        raw_label.clone()
    } else {
        st.disabled_reason
    };
    let btn = Button::new(SharedString::from(format!("backstage-{slot_id}")))
        .w(px(270.0))
        .h_auto()
        .min_h(px(40.0))
        .px_3()
        .py_2()
        .outline()
        .disabled(!st.enabled)
        .accessibility_label(label_text.clone())
        .tooltip(tooltip)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_1()
                .w_full()
                .min_w_0()
                .items_center()
                .justify_flex_start()
                .gap_2p5()
                .child(
                    div()
                        .flex_none()
                        .child(lucide_15_icon(crate::ui::slot_widgets::slot_icon(slot_id))),
                )
                .child(
                    div()
                        .min_w_0()
                        .text_sm()
                        .line_height(gpui_kit::relative(1.35))
                        .truncate()
                        .child(label_text),
                ),
        )
        .on_click(move |_, window, cx| dispatch(slot_id, None, window, cx))
        .into_any_element();
    wrap_help_target(
        btn,
        props.help_registry,
        HelpTarget::Slot(slot_id),
        HELP_PRIORITY_CONTROL,
        raw_label,
    )
}

pub(super) fn render_backstage_export_section(
    props: &BackstageProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let show_multi_export = props
        .state
        .chrome
        .feature_visibility
        .is_enabled(FeatureGroup::MultiFormatExport);
    let format_slots = collect_backstage_export_format_slots(show_multi_export);
    let edition_exports = collect_backstage_export_edition_actions(props.state);
    let on_back = Rc::clone(&props.on_select_section);
    let is_rtl = LayoutDirection::global(cx).is_rtl();

    let header = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_3()
        .child(
            Button::new("backstage-export-back")
                .icon(lucide_15_icon(if is_rtl {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronLeft
                }))
                .label(cat.translate("compliance.tabOverview"))
                .small()
                .outline()
                .on_click(move |_, window, cx| on_back(BackstageSection::Overview, window, cx)),
        )
        .child(
            div()
                .text_base()
                .line_height(gpui_kit::relative(1.35))
                .font_weight(FontWeight::SEMIBOLD)
                .child(cat.translate("toolbar.export")),
        );

    let mut format_grid = h_flex().flex_row_dir(cx).flex_wrap().gap_3();
    for (slot_id, label_key) in format_slots {
        format_grid = format_grid.child(render_backstage_export_slot_card(
            props, cat, slot_id, label_key, cx,
        ));
    }

    let formats_block = v_flex()
        .gap_2p5()
        .child(
            div()
                .text_sm()
                .line_height(gpui_kit::relative(1.35))
                .font_weight(FontWeight::SEMIBOLD)
                .child(cat.translate("dialogs.batchExport.formatsHeading")),
        )
        .child(format_grid);

    let batch_block = show_multi_export.then(|| {
        v_flex()
            .gap_2p5()
            .child(
                div()
                    .text_sm()
                    .line_height(gpui_kit::relative(1.35))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(cat.translate("dialogs.batchExport.title")),
            )
            .child(h_flex().flex_row_dir(cx).flex_wrap().gap_3().child(
                render_backstage_export_slot_card(
                    props,
                    cat,
                    "file.exportMulti",
                    "dialogs.batchExport.title",
                    cx,
                ),
            ))
    });

    let edition_block = (!edition_exports.is_empty()).then(|| {
        let mut cards = h_flex().flex_row_dir(cx).flex_wrap().gap_3();
        for action in edition_exports {
            let aid = action.id;
            let on_ed = Rc::clone(&props.on_edition_action);
            let label = action.label;
            let description = action.description;
            cards = cards.child(
                Button::new(SharedString::from(format!("backstage-edition-{aid}")))
                    .w(px(270.0))
                    .h_auto()
                    .min_h(px(40.0))
                    .px_3()
                    .py_2()
                    .outline()
                    .accessibility_label(label.clone())
                    .tooltip(if description.is_empty() {
                        label.clone()
                    } else {
                        description.clone()
                    })
                    .child(
                        h_flex()
                            .flex_row_dir(cx)
                            .flex_1()
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .justify_flex_start()
                            .gap_2p5()
                            .child(
                                div()
                                    .flex_none()
                                    .child(lucide_15_icon(edition_action_icon(action.category))),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap_0p5()
                                    .child(
                                        div()
                                            .text_sm()
                                            .line_height(gpui_kit::relative(1.35))
                                            .font_weight(FontWeight::MEDIUM)
                                            .truncate()
                                            .child(label),
                                    )
                                    .when(!description.is_empty(), |col| {
                                        col.child(
                                            div()
                                                .text_xs()
                                                .line_height(gpui_kit::relative(1.35))
                                                .text_color(cx.theme().muted_foreground)
                                                .truncate()
                                                .child(description),
                                        )
                                    }),
                            ),
                    )
                    .on_click(move |_, window, cx| on_ed(aid.clone(), window, cx)),
            );
        }
        v_flex()
            .gap_2p5()
            .child(
                div()
                    .text_sm()
                    .line_height(gpui_kit::relative(1.35))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(props.state.edition_display_name),
            )
            .child(cards)
    });

    v_flex()
        .id("backstage-export-section-panel")
        .w_full()
        .gap_6()
        .child(header)
        .child(formats_block)
        .when_some(batch_block, |col, b| col.child(b))
        .when_some(edition_block, |col, e| col.child(e))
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
                        .child(
                            div()
                                .text_sm()
                                .line_height(gpui_kit::relative(1.35))
                                .font_weight(FontWeight::MEDIUM)
                                .truncate()
                                .child(name),
                        )
                        .when(!parent_dir.is_empty(), |col| {
                            col.child(
                                div()
                                    .text_xs()
                                    .line_height(gpui_kit::relative(1.35))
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
        ActivePanel::EditionSidePanel => {
            Some(crate::ui::edition_side_pane::render_edition_side_pane_body(
                props.edition_side_pane,
                cx,
            ))
        }
        ActivePanel::Zotero => Some(crate::ui::zotero_pane::render_zotero_pane_body(
            props.zotero_pane,
            cat,
            cx,
        )),
        ActivePanel::Redaction => Some(crate::ui::redaction_pane::render_redaction_pane_body(
            props.redaction_pane,
            cat,
            cx,
        )),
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
        .w(px(crate::ui::side_panes::DEFAULT_PANE_WIDTH_PX))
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
