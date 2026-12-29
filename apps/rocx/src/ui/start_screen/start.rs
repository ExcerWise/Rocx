use super::*;

/// Renders a crisp vector grid icon representing a preview size preset (`3x3`, `2x2`, `1x1`).
fn render_preview_size_grid_icon(preset: DocumentPreviewSize, color: Hsla) -> AnyElement {
    let (grid, tile_px, gap_px, radius_px) = match preset {
        DocumentPreviewSize::Small => (3usize, 3.0_f32, 2.0_f32, 0.5_f32),
        DocumentPreviewSize::Medium => (2usize, 5.5_f32, 2.0_f32, 1.0_f32),
        DocumentPreviewSize::Large => (1usize, 13.0_f32, 0.0_f32, 1.5_f32),
    };
    let icon_side = 13.0_f32;
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let ox = bounds.origin.x + (bounds.size.width - px(icon_side)) * 0.5;
            let oy = bounds.origin.y + (bounds.size.height - px(icon_side)) * 0.5;
            let radii = Corners::all(px(radius_px));
            for row in 0..grid {
                for col in 0..grid {
                    let x = ox + px(col as f32 * (tile_px + gap_px));
                    let y = oy + px(row as f32 * (tile_px + gap_px));
                    window.paint_quad(gpui_kit::PaintQuad {
                        bounds: gpui_kit::Bounds::new(
                            gpui_kit::point(x, y),
                            gpui_kit::size(px(tile_px), px(tile_px)),
                        ),
                        corner_radii: radii,
                        background: color.into(),
                        border_widths: gpui_kit::Edges::default(),
                        border_color: gpui_kit::transparent_black(),
                        border_style: gpui_kit::BorderStyle::Solid,
                    });
                }
            }
        },
    )
    .size(px(icon_side))
    .flex_shrink_0()
    .into_any_element()
}

/// Renders a compact `Preview size: [3x3] [2x2] [1x1]` segmented icon control row.
#[must_use]
pub(crate) fn render_preview_size_selector(
    id_prefix: &'static str,
    active: DocumentPreviewSize,
    cat: &Catalog,
    on_select: PreviewSizeCallback,
    cx: &App,
) -> AnyElement {
    let mut buttons = h_flex().flex_row_dir(cx).items_center().gap_1();
    for preset in DocumentPreviewSize::ALL {
        let cb = Rc::clone(&on_select);
        let label = cat.translate(preset.label_key());
        let is_active = preset == active;
        let icon_color = if is_active {
            cx.theme().primary_foreground
        } else {
            cx.theme().foreground
        };
        let btn = Button::new(SharedString::from(format!(
            "{id_prefix}-{}",
            preset.id_suffix()
        )))
        .small()
        .w(px(28.0))
        .h(px(24.0))
        .p_0()
        .tooltip(label.clone())
        .accessibility_label(label)
        .child(render_preview_size_grid_icon(preset, icon_color))
        .on_click(move |_, window, cx| cb(preset, window, cx));
        buttons = buttons.child(if is_active {
            btn.primary()
        } else {
            btn.outline()
        });
    }

    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_1p5()
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.35))
                .text_color(cx.theme().muted_foreground)
                .whitespace_nowrap()
                .child(cat.translate("previewSize.label")),
        )
        .child(buttons)
        .into_any_element()
}

/// Renders a compact file-explorer-style `+` / `-` button to expand or collapse a section.
#[must_use]
pub(crate) fn render_section_collapse_button(
    id: SharedString,
    collapsed: bool,
    cat: &Catalog,
    on_toggle: CustomUiDispatcher,
    cx: &App,
) -> AnyElement {
    let (icon, tip_key) = if collapsed {
        (IconName::Plus, "sectionToggle.expand")
    } else {
        (IconName::Minus, "sectionToggle.collapse")
    };
    let _ = cx;
    Button::new(id)
        .icon(lucide_15_icon(icon))
        .xsmall()
        .outline()
        .tooltip(cat.translate(tip_key))
        .on_click(move |_, window, cx| on_toggle(window, cx))
        .into_any_element()
}

/// Returns `true` only on cold blank interactive startup when Start Screen is enabled.
#[must_use]
pub const fn should_open_start_screen_on_launch(cli: &CliArgs, settings: &DesktopSettings) -> bool {
    settings.show_start_screen
        && cli.open_path.is_none()
        && cli.new_from_template.is_none()
        && cli.open_as_copy.is_none()
        && !cli.no_start_screen
        && cli.control_port.is_none()
        && !cli.headless_probe
}

pub(super) fn is_symlink_path(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

pub(super) fn is_path_allowed_for_start_screen(path: &Path, sandbox: &PathSandbox) -> bool {
    if is_symlink_path(path) {
        return false;
    }
    !sandbox.is_confined() || sandbox.resolve_read_path(path).is_ok()
}

/// Extracts a compact uppercase format badge (`DOCX`, `DOTX`, `ODT`, `MD`, etc.) from `path`.
#[must_use]
pub fn format_badge_for_path(path: &Path) -> String {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return "DOC".to_owned();
    };
    let upper = ext.trim().to_ascii_uppercase();
    if upper.is_empty() {
        "DOC".to_owned()
    } else if upper.len() > 6 {
        upper.chars().take(6).collect()
    } else {
        upper
    }
}

/// Shortens `path`'s parent directory for compact card display without truncating filenames.
#[must_use]
pub fn shorten_parent_path(path: &Path) -> String {
    let Some(parent) = path.parent() else {
        return String::new();
    };
    let full = parent.display().to_string();
    if full.is_empty() || full.chars().count() <= MAX_SHORT_PARENT_CHARS {
        return full;
    }
    let mut prefix: Option<String> = None;
    let mut normals: Vec<String> = Vec::new();
    for component in parent.components() {
        match component {
            Component::Prefix(p) => {
                prefix = Some(p.as_os_str().to_string_lossy().into_owned());
            }
            Component::RootDir => {
                if prefix.is_none() {
                    prefix = Some(String::from(std::path::MAIN_SEPARATOR));
                }
            }
            Component::Normal(seg) => normals.push(seg.to_string_lossy().into_owned()),
            Component::CurDir | Component::ParentDir => {}
        }
    }
    if normals.len() <= 2 {
        return full;
    }
    let sep = std::path::MAIN_SEPARATOR;
    let tail_start = normals.len().saturating_sub(2);
    let tail = normals[tail_start..].join(&sep.to_string());
    match prefix {
        Some(head) if head == sep.to_string() => format!("{head}…{sep}{tail}"),
        Some(head) => format!("{head}{sep}…{sep}{tail}"),
        None => format!("…{sep}{tail}"),
    }
}

pub(super) fn matches_query_haystacks(query_lower: &str, haystacks: &[&str]) -> bool {
    query_lower.is_empty()
        || haystacks
            .iter()
            .any(|text| text.to_lowercase().contains(query_lower))
}

/// Projects sandboxed recent documents and template cards filtered case-insensitively by `query`.
#[must_use]
pub fn build_start_screen_model(
    recent_files: &[PathBuf],
    templates: &[BackstageTemplateCard],
    sandbox: &PathSandbox,
    query: &str,
) -> StartScreenModel {
    build_start_screen_model_with_pins(recent_files, &[], templates, sandbox, query)
}

/// Projects sandboxed recent documents (with pinned entries sorted first) and templates.
#[must_use]
pub fn build_start_screen_model_with_pins(
    recent_files: &[PathBuf],
    pinned_files: &[PathBuf],
    templates: &[BackstageTemplateCard],
    sandbox: &PathSandbox,
    query: &str,
) -> StartScreenModel {
    build_start_screen_model_with_previews(
        recent_files,
        pinned_files,
        &BTreeMap::new(),
        templates,
        sandbox,
        query,
    )
}

/// Projects sandboxed recent documents (with cached previews and pinned entries sorted first) and templates.
#[must_use]
pub fn build_start_screen_model_with_previews(
    recent_files: &[PathBuf],
    pinned_files: &[PathBuf],
    recent_previews: &BTreeMap<PathBuf, TemplatePreviewEntry>,
    templates: &[BackstageTemplateCard],
    sandbox: &PathSandbox,
    query: &str,
) -> StartScreenModel {
    let query_lower = query.trim().to_lowercase();
    let sandboxed_recent = filter_recent_files_for_sandbox(recent_files, sandbox);

    let mut pinned_items = Vec::new();
    let mut unpinned_items = Vec::new();
    for path in sandboxed_recent {
        if !is_path_allowed_for_start_screen(&path, sandbox) {
            continue;
        }
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Document")
            .to_owned();
        let parent_display = shorten_parent_path(&path);
        let full_display = path.display().to_string();
        if !matches_query_haystacks(&query_lower, &[&file_name, &parent_display, &full_display]) {
            continue;
        }
        let pinned = pinned_files.iter().any(|p| p == &path);
        let preview = recent_previews.get(&path).cloned();
        let item = StartScreenRecentItem {
            format_badge: format_badge_for_path(&path),
            path,
            file_name,
            parent_display,
            pinned,
            preview,
        };
        if pinned {
            pinned_items.push(item);
        } else {
            unpinned_items.push(item);
        }
    }
    pinned_items.extend(unpinned_items);

    let mut template_items = Vec::new();
    for card in templates {
        if let Some(ref path) = card.path
            && !is_path_allowed_for_start_screen(path, sandbox)
        {
            continue;
        }
        let path_text = card
            .path
            .as_ref()
            .map_or_else(String::new, |p| p.display().to_string());
        if !matches_query_haystacks(&query_lower, &[&card.title, &card.subtitle, &path_text]) {
            continue;
        }
        template_items.push(StartScreenTemplateItem {
            title: card.title.clone(),
            subtitle: card.subtitle.clone(),
            path: card.path.clone(),
            preview: card.preview.clone(),
        });
    }

    StartScreenModel {
        recent_items: pinned_items,
        template_items,
    }
}

/// Renders the LibreOffice-style Welcome Hub (`Start Screen`).
#[must_use]
pub fn render_start_screen(props: &StartScreenProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.state.session.locale());
    let rail = render_start_screen_rail(props, cat, cx);
    let main_area = render_start_screen_main(props, cat, cx);

    h_flex()
        .id("rocx-start-screen")
        .flex_row_dir(cx)
        .flex_1()
        .w_full()
        .h_full()
        .child(rail)
        .child(main_area)
        .into_any_element()
}

pub(super) fn render_start_rail_button(
    spec: StartRailButtonSpec,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    Button::new(spec.id)
        .w_full()
        .flex_none()
        .h_auto()
        .min_h(gpui_kit::rems(1.5))
        .py_1()
        .small()
        .accessibility_label(spec.label.clone())
        .when_else(
            spec.primary,
            |btn| btn.primary(),
            |btn| btn.ghost().selected(spec.active).text_color(spec.fg),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .items_center()
                .justify_flex_start()
                .ps(px(8.0), cx)
                .gap_2()
                .child(lucide_15_icon(spec.icon))
                .child(div().min_w_0().whitespace_normal().child(spec.label)),
        )
        .on_click(move |_, window, cx| on_click(window, cx))
        .into_any_element()
}

pub(super) fn render_start_screen_rail(
    props: &StartScreenProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let is_dark = should_use_dark_branding(cx);
    let vis = props.state.chrome.feature_visibility;
    let show_templates = vis.is_enabled(FeatureGroup::StylesAndTemplates);
    let selected = if !show_templates
        && props.state.chrome.start_screen.selected_category == StartScreenCategory::Templates
    {
        StartScreenCategory::All
    } else {
        props.state.chrome.start_screen.selected_category
    };
    let on_new_blank = Rc::clone(&props.on_new_blank);
    let on_open_doc = Rc::clone(&props.on_open_document);
    let on_new_tpl = Rc::clone(&props.on_new_from_template);
    let on_doc_lib = Rc::clone(&props.on_open_document_library);
    let on_settings = Rc::clone(&props.on_open_settings);
    let on_toggle_startup = Rc::clone(&props.on_toggle_show_on_startup);
    let on_close = Rc::clone(&props.on_close);
    let show_startup = props.state.settings.show_start_screen;
    let fg = props.tokens.backstage_rail_fg;

    v_flex()
        // Keep the label budget proportional to the UI font. On narrow
        // windows reserve space for the document list and wrap rail labels.
        .w(gpui_kit::rems(17.5))
        .max_w(gpui_kit::relative(0.45))
        .flex_none()
        .id("start-screen-rail")
        .overflow_y_scroll()
        .h_full()
        .p_4()
        .gap_2()
        .bg(props.tokens.backstage_rail_bg)
        .text_color(fg)
        .when_some(render_brand_logo(is_dark, 260, 104, cx), |col, logo| {
            col.child(
                div().pb_2().ps(px(8.0), cx).child(
                    img(ImageSource::Render(logo))
                        .w(px(140.0))
                        .h(px(56.0))
                        .object_fit(ObjectFit::Contain),
                ),
            )
        })
        .child(render_start_rail_button(
            StartRailButtonSpec {
                id: "start-screen-new-blank",
                icon: IconName::FilePlus,
                label: cat.translate("startScreen.newBlank"),
                active: false,
                primary: true,
                fg,
            },
            move |window, cx| on_new_blank(window, cx),
            cx,
        ))
        .child(render_start_rail_button(
            StartRailButtonSpec {
                id: "start-screen-open-doc",
                icon: IconName::FolderOpen,
                label: cat.translate("startScreen.openDocument"),
                active: false,
                primary: false,
                fg,
            },
            move |window, cx| on_open_doc(window, cx),
            cx,
        ))
        .when(show_templates, |col| {
            col.child(render_start_rail_button(
                StartRailButtonSpec {
                    id: "start-screen-new-template",
                    icon: IconName::LayoutTemplate,
                    label: cat.translate("desktop.fileNewFromTemplate"),
                    active: false,
                    primary: false,
                    fg,
                },
                move |window, cx| on_new_tpl(window, cx),
                cx,
            ))
        })
        .child(
            div()
                .h(px(1.0))
                .w_full()
                .my_1()
                .bg(cx.theme().border.opacity(0.3)),
        )
        .child(render_rail_category_button(
            "start-screen-cat-all",
            IconName::House,
            cat.translate("startScreen.allCategory"),
            StartScreenCategory::All,
            selected == StartScreenCategory::All,
            props,
            cx,
        ))
        .child(render_rail_category_button(
            "start-screen-cat-recent",
            IconName::FileText,
            cat.translate("startScreen.recentDocuments"),
            StartScreenCategory::Recent,
            selected == StartScreenCategory::Recent,
            props,
            cx,
        ))
        .child(render_start_rail_button(
            StartRailButtonSpec {
                id: "start-screen-document-library",
                icon: IconName::BookOpen,
                label: cat.translate("file.documentLibrary"),
                active: false,
                primary: false,
                fg,
            },
            move |window, cx| on_doc_lib(window, cx),
            cx,
        ))
        .when(show_templates, |col| {
            col.child(render_rail_category_button(
                "start-screen-cat-templates",
                IconName::LayoutTemplate,
                cat.translate("startScreen.templates"),
                StartScreenCategory::Templates,
                selected == StartScreenCategory::Templates,
                props,
                cx,
            ))
        })
        .child(render_start_rail_button(
            StartRailButtonSpec {
                id: "start-screen-open-settings",
                icon: IconName::Settings,
                label: cat.translate("startScreen.openSettings"),
                active: selected == StartScreenCategory::Settings,
                primary: false,
                fg,
            },
            move |window, cx| on_settings(window, cx),
            cx,
        ))
        .child(div().flex_1())
        .child(
            div()
                .p_2()
                .rounded_sm()
                .bg(cx.theme().background.opacity(0.12))
                .child(
                    Checkbox::new("start-screen-show-on-startup")
                        .checked(show_startup)
                        .label(cat.translate("startScreen.showOnStartup"))
                        .on_click(move |_, window, cx| on_toggle_startup(window, cx)),
                ),
        )
        .child(render_start_rail_button(
            StartRailButtonSpec {
                id: "start-screen-close",
                icon: IconName::X,
                label: cat.translate("common.close"),
                active: false,
                primary: false,
                fg,
            },
            move |window, cx| on_close(window, cx),
            cx,
        ))
        .into_any_element()
}

pub(super) fn render_rail_category_button(
    id: &'static str,
    icon: IconName,
    label: String,
    category: StartScreenCategory,
    active: bool,
    props: &StartScreenProps<'_>,
    cx: &App,
) -> AnyElement {
    let on_select = Rc::clone(&props.on_select_category);
    render_start_rail_button(
        StartRailButtonSpec {
            id,
            icon,
            label,
            active,
            primary: false,
            fg: props.tokens.backstage_rail_fg,
        },
        move |window, cx| on_select(category, window, cx),
        cx,
    )
}

pub(super) fn render_start_screen_main(
    props: &StartScreenProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let show_templates = props
        .state
        .chrome
        .feature_visibility
        .is_enabled(FeatureGroup::StylesAndTemplates);
    let selected = if !show_templates
        && props.state.chrome.start_screen.selected_category == StartScreenCategory::Templates
    {
        StartScreenCategory::All
    } else {
        props.state.chrome.start_screen.selected_category
    };
    let header = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_4()
        .pb_3()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .child(
            v_flex()
                .gap_0p5()
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::BOLD)
                        .child(cat.translate("startScreen.title")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(cat.translate("startScreen.subtitle")),
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .w(px(300.0))
                .max_w_full()
                .child(lucide_15_icon(IconName::Search).text_color(cx.theme().muted_foreground))
                .child(Input::new(props.search_input).small().w_full()),
        );

    let mut content = v_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .p_6()
        .gap_6()
        .overflow_y_scrollbar()
        .bg(props.tokens.backstage_panel_bg)
        .child(header);

    if let Some(ref msg) = props.state.chrome.last_status_banner {
        let accent = props
            .tokens
            .status_banner_fg(props.state.chrome.last_status_banner_kind);
        content = content.child(
            div()
                .px_3()
                .py_2()
                .rounded_sm()
                .border_1()
                .border_color(accent)
                .bg(accent.opacity(0.10))
                .text_xs()
                .text_color(accent)
                .child(msg.clone()),
        );
    }

    if selected == StartScreenCategory::Settings {
        content = content.child(render_start_screen_settings_panel(props, cat, cx));
        return content.into_any_element();
    }

    if matches!(
        selected,
        StartScreenCategory::All | StartScreenCategory::Recent
    ) {
        content = content.child(render_recent_documents_grid(props, cat, cx));
    }
    if show_templates
        && matches!(
            selected,
            StartScreenCategory::All | StartScreenCategory::Templates
        )
    {
        content = content.child(render_templates_strip(props, cat, cx));
    }

    content.into_any_element()
}

pub(super) fn render_recent_documents_grid(
    props: &StartScreenProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let collapsed = props.state.settings.recent_section_collapsed;
    let mut section = v_flex().gap_3().child(
        h_flex()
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
                        SharedString::from("start-recent-toggle"),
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
                            .child(cat.translate("startScreen.recentDocuments")),
                    ),
            )
            .child(render_preview_size_selector(
                "start-recent-preview-size",
                props.state.settings.recent_preview_size,
                cat,
                Rc::clone(&props.on_set_recent_preview_size),
                cx,
            )),
    );

    if collapsed {
        return section.into_any_element();
    }

    if props.model.recent_items.is_empty() {
        return section
            .child(
                div()
                    .p_4()
                    .rounded_sm()
                    .border_1()
                    .border_color(props.tokens.ribbon_border)
                    .bg(props.tokens.ribbon_group_bg)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("startScreen.emptyRecent")),
            )
            .into_any_element();
    }

    let mut grid = h_flex().flex_row_dir(cx).flex_wrap().gap_3();
    for (idx, item) in props.model.recent_items.iter().enumerate() {
        grid = grid.child(render_recent_document_card(idx, item, props, cat, cx));
    }
    section = section.child(grid);
    section.into_any_element()
}

pub(super) fn render_recent_document_card(
    idx: usize,
    item: &StartScreenRecentItem,
    props: &StartScreenProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let open_cb = Rc::clone(&props.on_open_recent);
    let pin_cb = Rc::clone(&props.on_toggle_pin_recent);
    let remove_cb = Rc::clone(&props.on_remove_recent);
    let open_path = item.path.clone();
    let pin_path = item.path.clone();
    let remove_path = item.path.clone();
    let (pin_icon, pin_tip) = if item.pinned {
        (IconName::PinOff, cat.translate("startScreen.unpinRecent"))
    } else {
        (IconName::Pin, cat.translate("startScreen.pinRecent"))
    };

    let preview_size = props.state.settings.recent_preview_size;
    let thumb = render_card_thumbnail(
        item.preview.as_ref(),
        IconName::FileText,
        preview_size,
        props,
        cat,
        cx,
    );

    v_flex()
        .id(SharedString::from(format!("start-recent-card-{idx}")))
        .w(px(preview_size.document_card_width_px()))
        .p_3()
        .gap_2()
        .rounded_sm()
        .border_1()
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.ribbon_group_bg)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .gap_1p5()
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .items_center()
                        .gap_1p5()
                        .child(lucide_15_icon(IconName::FileText).text_color(cx.theme().primary))
                        .child(
                            div()
                                .px_1p5()
                                .py_0p5()
                                .rounded_xs()
                                .bg(cx.theme().secondary)
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(item.format_badge.clone()),
                        ),
                )
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .items_center()
                        .gap_1()
                        .child(
                            Button::new(SharedString::from(format!("start-recent-pin-{idx}")))
                                .icon(lucide_15_icon(pin_icon))
                                .xsmall()
                                .ghost()
                                .selected(item.pinned)
                                .tooltip(pin_tip)
                                .on_click(move |_, window, cx| {
                                    pin_cb(pin_path.clone(), window, cx);
                                }),
                        )
                        .child(
                            Button::new(SharedString::from(format!("start-recent-remove-{idx}")))
                                .icon(lucide_15_icon(IconName::X))
                                .xsmall()
                                .ghost()
                                .tooltip(cat.translate("startScreen.removeRecent"))
                                .on_click(move |_, window, cx| {
                                    remove_cb(remove_path.clone(), window, cx);
                                }),
                        ),
                ),
        )
        .child(
            v_flex()
                .id(SharedString::from(format!("start-recent-open-{idx}")))
                .w_full()
                .gap_1p5()
                .cursor_pointer()
                .on_click(move |_, window, cx| open_cb(open_path.clone(), window, cx))
                .child(div().w_full().flex().justify_center().child(thumb))
                .child(
                    v_flex()
                        .w_full()
                        .gap_0p5()
                        .child(
                            div()
                                .text_sm()
                                .line_height(gpui_kit::relative(1.35))
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(item.file_name.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .line_height(gpui_kit::relative(1.35))
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
                                .child(item.parent_display.clone()),
                        ),
                ),
        )
        .into_any_element()
}
