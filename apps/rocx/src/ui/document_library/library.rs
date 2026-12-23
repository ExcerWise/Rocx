use super::*;
use gpui_kit::component::Disableable as _;

/// Resolves effective target paths and menu actions for a right-click on `card_path`.
#[must_use]
pub fn resolve_library_context_menu_spec(
    state: &DocumentWindowState,
    card_path: &Path,
) -> LibraryContextMenuSpec {
    let selected = &state.chrome.document_library.selected_paths;
    let targets = if selected.iter().any(|p| library_path_eq(p, card_path)) {
        selected.clone()
    } else {
        vec![card_path.to_path_buf()]
    };
    let show_create_master = targets.len() > 1;
    let has_docx = targets.iter().any(|p| {
        p.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("docx"))
    });
    let large_docs_enabled = state
        .chrome
        .feature_visibility
        .is_enabled(FeatureGroup::LargeDocuments);
    let (show_hide, show_unhide) =
        context_menu_visibility_actions(&state.settings.document_library, &targets);
    LibraryContextMenuSpec {
        targets,
        show_create_master,
        enable_create_master: show_create_master && large_docs_enabled && has_docx,
        show_hide,
        show_unhide,
    }
}

/// Renders the full-pane Document Library overlay.
#[must_use]
pub fn render_document_library(props: &DocumentLibraryProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.state.session.locale());
    let header = render_library_header(props, cat, cx);
    let search_bar = render_library_search_bar(props, cat, cx);
    let body = render_library_scroll_body(props, cat, cx);

    v_flex()
        .id("rocx-document-library")
        .flex_1()
        .w_full()
        .h_full()
        .bg(props.tokens.backstage_panel_bg)
        .child(header)
        .when_some(
            props
                .state
                .edition_hooks
                .library_action(&props.state.session),
            |col, action| {
                if let Some(chrome) = props
                    .state
                    .edition_hooks
                    .action_chrome(&props.state.session, action.id)
                {
                    col.child(div().px_6().child(
                        crate::ui::dialogs::edition_action_dialog::render_chrome_menu_bar(
                            Some(action.id),
                            &chrome,
                            "",
                            crate::ui::dialogs::EditionActionSlot::Modal,
                            props.workspace_weak,
                            cx,
                        ),
                    ))
                } else {
                    col
                }
            },
        )
        .child(search_bar)
        .child(body)
        .into_any_element()
}

pub(super) fn render_library_header(
    props: &DocumentLibraryProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let on_close = Rc::clone(&props.callbacks.on_close);
    let on_add = Rc::clone(&props.callbacks.on_add_folder);
    let on_refresh = Rc::clone(&props.callbacks.on_refresh);
    let sel_count = props.state.chrome.document_library.selected_paths.len();
    let close_icon = if LayoutDirection::global(cx).is_rtl() {
        IconName::ChevronRight
    } else {
        IconName::ChevronLeft
    };

    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_3()
        .px_6()
        .py_3()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_3()
                .child(
                    Button::new("doc-lib-close")
                        .icon(lucide_15_icon(close_icon))
                        .label(cat.translate("common.close"))
                        .small()
                        .outline()
                        .on_click(move |_, window, cx| on_close(window, cx)),
                )
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .items_center()
                        .gap_2()
                        .child(lucide_15_icon(IconName::BookOpen).text_color(cx.theme().primary))
                        .when(props.state.chrome.document_library.transferring, |row| {
                            row.child(Spinner::new().small())
                        })
                        .child(
                            div()
                                .text_lg()
                                .line_height(relative(1.35))
                                .font_weight(FontWeight::BOLD)
                                .child(cat.translate("documentLibrary.title")),
                        ),
                )
                .when(sel_count > 1, |row| {
                    let count_str = sel_count.to_string();
                    let label = cat
                        .format("documentLibrary.selectedCount", &[("count", &count_str)])
                        .unwrap_or_else(|_| format!("{sel_count} selected"));
                    row.child(
                        div()
                            .px_2()
                            .py_0p5()
                            .rounded_sm()
                            .bg(cx.theme().primary.opacity(0.14))
                            .text_xs()
                            .line_height(relative(1.35))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(cx.theme().primary)
                            .child(label),
                    )
                }),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_3()
                .child(render_library_sort_controls(props, cat, cx))
                .child(render_preview_size_selector(
                    "doc-lib-preview-size",
                    props.state.settings.document_library.preview_size,
                    cat,
                    Rc::clone(&props.callbacks.on_set_preview_size),
                    cx,
                ))
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new("doc-lib-refresh")
                                .icon(lucide_15_icon(IconName::RefreshCw))
                                .label(cat.translate("documentLibrary.refresh"))
                                .small()
                                .outline()
                                .on_click(move |_, window, cx| on_refresh(window, cx)),
                        )
                        .child(
                            Button::new("doc-lib-add-folder")
                                .icon(lucide_15_icon(IconName::FolderPlus))
                                .label(cat.translate("documentLibrary.addFolder"))
                                .small()
                                .primary()
                                .on_click(move |_, window, cx| on_add(window, cx)),
                        ),
                ),
        )
        .into_any_element()
}

pub(super) fn render_library_sort_controls(
    props: &DocumentLibraryProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let supports_status_tags = props
        .state
        .edition_hooks
        .supports_library_status_tags_sort(&props.state.session);
    let fields: &'static [DocumentLibrarySortField] = if supports_status_tags {
        &DocumentLibrarySortField::ALL_WITH_PRO
    } else {
        &DocumentLibrarySortField::ALL_BASIC
    };
    let active_field = props
        .state
        .settings
        .document_library
        .sort_field
        .effective_for_edition(supports_status_tags);
    let direction = props.state.settings.document_library.sort_direction;
    let labels: Vec<String> = fields
        .iter()
        .map(|field| cat.translate(field.label_key()))
        .collect();
    let selected_idx = fields.iter().position(|field| *field == active_field);
    let on_set_sort_field = Rc::clone(&props.callbacks.on_set_sort_field);
    let on_toggle_direction = Rc::clone(&props.callbacks.on_toggle_sort_direction);
    let (dir_icon, dir_tip_key) = match direction {
        DocumentLibrarySortDirection::Ascending => (
            IconName::ArrowUpNarrowWide,
            DocumentLibrarySortDirection::Ascending.label_key(),
        ),
        DocumentLibrarySortDirection::Descending => (
            IconName::ArrowDownWideNarrow,
            DocumentLibrarySortDirection::Descending.label_key(),
        ),
    };
    let dir_tip = cat.translate(dir_tip_key);

    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_1p5()
        .child(
            div()
                .text_xs()
                .line_height(relative(1.35))
                .text_color(cx.theme().muted_foreground)
                .whitespace_nowrap()
                .child(cat.translate("documentLibrary.sort.label")),
        )
        .child(render_dropdown_menu_with_label(
            "doc-lib-sort-field",
            cat.translate(active_field.label_key()),
            &labels,
            selected_idx,
            false,
            108.0,
            move |idx, window, cx| {
                if let Some(&field) = fields.get(idx) {
                    on_set_sort_field(field, window, cx);
                }
            },
            cx,
        ))
        .child(
            Button::new("doc-lib-sort-direction")
                .icon(lucide_15_icon(dir_icon))
                .small()
                .outline()
                .tooltip(dir_tip.clone())
                .accessibility_label(dir_tip)
                .on_click(move |_, window, cx| on_toggle_direction(window, cx)),
        )
        .into_any_element()
}

pub(super) fn render_library_search_bar(
    props: &DocumentLibraryProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let lib_state = &props.state.chrome.document_library;
    let on_clear = Rc::clone(&props.callbacks.on_clear_search);
    let on_scope = Rc::clone(&props.callbacks.on_set_search_scope);
    let on_regex = Rc::clone(&props.callbacks.on_toggle_regex);
    use DocumentLibrarySearchScope as Scope;
    let options = props
        .state
        .edition_hooks
        .library_search_options(&props.state.session);
    let mut scopes = vec![
        (
            Scope::Filenames,
            cat.translate("documentLibrary.searchFilenames"),
        ),
        (
            Scope::Contents,
            cat.translate("documentLibrary.searchContents"),
        ),
    ];
    if let Some(opts) = &options {
        scopes.extend([
            (Scope::Tags, opts.tags.to_owned()),
            (Scope::Owner, opts.owner.to_owned()),
            (Scope::Status, opts.status.to_owned()),
            (Scope::DueBy, opts.due.to_owned()),
        ]);
    }
    let scope_index = scopes
        .iter()
        .position(|(scope, _)| *scope == lib_state.search_scope)
        .unwrap_or_default();
    let scope_labels: Vec<_> = scopes.iter().map(|(_, label)| label.clone()).collect();
    let input = if let Some(picker) = props.due_picker {
        crate::ui::dialogs::edition_action_dialog::date_control(picker, &scope_labels[scope_index])
    } else if lib_state.search_scope == Scope::Status
        && let Some(opts) = options
    {
        let labels: Vec<_> = opts
            .statuses
            .iter()
            .map(|(_, label)| label.to_string())
            .collect();
        let selected = opts
            .statuses
            .iter()
            .position(|(value, _)| *value == lib_state.search_input_text());
        let weak = props.workspace_weak.clone();
        let entity = props.search_input.clone();
        render_dropdown_menu_with_label(
            "library-status",
            labels
                .get(selected.unwrap_or_default())
                .cloned()
                .unwrap_or_default(),
            &labels,
            selected,
            false,
            180.,
            move |index, win, app| {
                if let Some(&(value, _)) = opts.statuses.get(index) {
                    let _ = weak.update(app, |view, cx| {
                        entity.update(cx, |input, cx| input.set_value(value.to_owned(), win, cx));
                        view.schedule_library_search(value.to_owned(), cx);
                    });
                }
            },
            cx,
        )
    } else {
        Input::new(props.search_input)
            .small()
            .flex_1()
            .into_any_element()
    };
    let has_query = props.due_picker.is_none() && !lib_state.search_input_text().trim().is_empty();

    v_flex()
        .gap_2()
        .px_6()
        .py_3()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.ribbon_group_bg)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap_1p5()
                        .child(
                            lucide_15_icon(IconName::Search)
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(input)
                        .when(has_query, |row| {
                            row.child(
                                Button::new("doc-lib-clear-search")
                                    .icon(lucide_15_icon(IconName::X))
                                    .xsmall()
                                    .ghost()
                                    .tooltip(cat.translate("documentLibrary.clearSearch"))
                                    .on_click(move |_, window, cx| on_clear(window, cx)),
                            )
                        }),
                )
                .child(render_dropdown_menu_with_label(
                    "library-scope",
                    scope_labels[scope_index].clone(),
                    &scope_labels,
                    Some(scope_index),
                    false,
                    140.,
                    move |index, window, cx| {
                        if let Some((scope, _)) = scopes.get(index) {
                            on_scope(*scope, window, cx);
                        }
                    },
                    cx,
                ))
                .child({
                    let btn = Button::new("doc-lib-regex-toggle")
                        .label(".*")
                        .disabled(matches!(
                            lib_state.search_scope,
                            Scope::Status | Scope::DueBy
                        ))
                        .small()
                        .tooltip(cat.translate("documentLibrary.regexToggle"))
                        .on_click(move |_, window, cx| on_regex(window, cx));
                    if lib_state.use_regex {
                        btn.primary()
                    } else {
                        btn.outline()
                    }
                }),
        )
        .when(
            lib_state.regex_error.is_some() || lib_state.scanning || lib_state.searching_contents,
            |col| {
                let mut status_row = h_flex().flex_row_dir(cx).items_center().gap_3();
                if let Some(ref err) = lib_state.regex_error {
                    status_row = status_row.child(
                        div()
                            .text_xs()
                            .line_height(relative(1.35))
                            .text_color(cx.theme().danger)
                            .child(format!(
                                "{}: {err}",
                                cat.translate("documentLibrary.invalidExpression")
                            )),
                    );
                }
                if lib_state.scanning {
                    status_row = status_row.child(
                        h_flex()
                            .flex_row_dir(cx)
                            .items_center()
                            .gap_2()
                            .child(
                                Spinner::new()
                                    .icon(lucide_15_icon(IconName::Loader))
                                    .small()
                                    .color(cx.theme().primary),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .line_height(relative(1.35))
                                    .text_color(cx.theme().muted_foreground)
                                    .whitespace_nowrap()
                                    .child(cat.translate("documentLibrary.scanning")),
                            )
                            .child(lucide_15_icon(IconName::Folder))
                            .child(lib_state.scan_folders.to_string())
                            .child(lucide_15_icon(IconName::FileText))
                            .child(lib_state.scan_documents.to_string())
                            .child(
                                div().w(px(140.0)).child(
                                    Progress::new("doc-lib-scan-progress")
                                        .small()
                                        .color(cx.theme().primary)
                                        .loading(true),
                                ),
                            ),
                    );
                } else if lib_state.searching_contents {
                    status_row =
                        status_row.child(render_content_search_progress(lib_state, cat, cx));
                }
                col.child(status_row)
            },
        )
        .into_any_element()
}

/// Formats the localized content-search progress status string (`scanned / total` when known).
#[must_use]
pub fn format_content_search_progress_label(cat: &Catalog, state: &DocumentLibraryState) -> String {
    if state.search_progress_total == 0 {
        return cat.translate("documentLibrary.searching");
    }
    let scanned_num = state
        .search_progress_scanned
        .min(state.search_progress_total);
    let scanned = scanned_num.to_string();
    let total = state.search_progress_total.to_string();
    cat.format(
        "documentLibrary.searchingProgress",
        &[("scanned", &scanned), ("total", &total)],
    )
    .unwrap_or_else(|_| format!("Searching contents… {scanned} / {total}"))
}

/// Formats the integer completion percentage (`"25%"`) when content-search total > 0.
#[must_use]
pub fn format_content_search_percent_label(state: &DocumentLibraryState) -> Option<String> {
    if state.search_progress_total == 0 {
        return None;
    }
    let pct = state
        .content_search_progress_percent()
        .round()
        .clamp(0.0, 100.0) as u8;
    Some(format!("{pct}%"))
}

pub(super) fn render_content_search_progress(
    state: &DocumentLibraryState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let label = format_content_search_progress_label(cat, state);
    let percent_label = format_content_search_percent_label(state);
    h_flex()
        .flex_row_dir(cx)
        .flex_1()
        .min_w_0()
        .items_center()
        .gap_2()
        .child(
            Spinner::new()
                .icon(lucide_15_icon(IconName::Loader))
                .small()
                .color(cx.theme().primary),
        )
        .child(
            div()
                .text_xs()
                .line_height(relative(1.35))
                .text_color(cx.theme().muted_foreground)
                .whitespace_nowrap()
                .child(label.clone()),
        )
        .child(
            div().flex_1().min_w(px(100.0)).max_w(px(260.0)).child(
                Progress::new("doc-lib-search-progress")
                    .small()
                    .color(cx.theme().primary)
                    .loading(state.is_content_search_indeterminate())
                    .value(state.content_search_progress_percent())
                    .accessibility_label(label),
            ),
        )
        .when_some(percent_label, |row, pct| {
            row.child(
                div()
                    .text_xs()
                    .line_height(relative(1.35))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(cx.theme().muted_foreground)
                    .whitespace_nowrap()
                    .child(pct),
            )
        })
        .into_any_element()
}

pub(super) fn render_library_scroll_body(
    props: &DocumentLibraryProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let has_folders = !props.state.settings.document_library.folders.is_empty();
    let library = &props.state.chrome.document_library;
    let has_query = !library.search_query.trim().is_empty() || library.edition_filter.is_some();

    let mut inner = v_flex().size_full().p(px(24.)).gap_6();

    if let Some(ref banner) = props.state.chrome.last_status_banner {
        inner = inner.child(
            div()
                .px_3()
                .py_2()
                .rounded_sm()
                .border_1()
                .border_color(cx.theme().warning)
                .bg(cx.theme().warning.opacity(0.08))
                .text_xs()
                .line_height(relative(1.35))
                .child(banner.clone()),
        );
    }

    if !has_folders {
        inner = inner.child(render_empty_library_cta(props, cat, cx));
    } else if props.layout.model.sections.is_empty() && has_query {
        if props.state.chrome.document_library.searching_contents {
            inner = inner.child(render_searching_contents_placeholder(
                &props.state.chrome.document_library,
                props.tokens,
                cat,
                cx,
            ));
        } else {
            inner = inner.child(
                div()
                    .p_4()
                    .rounded_sm()
                    .border_1()
                    .border_color(props.tokens.ribbon_border)
                    .bg(props.tokens.ribbon_group_bg)
                    .text_xs()
                    .line_height(relative(1.35))
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("documentLibrary.noMatches")),
            );
        }
    } else {
        inner = inner.child(render_virtual_grid(props));
    }

    // Stationary outer wrapper ensures scrollbars never overlap content or scroll outer borders.
    div()
        .flex_1()
        .w_full()
        .min_h_0()
        .overflow_hidden()
        .child(inner)
        .into_any_element()
}

pub(super) fn render_searching_contents_placeholder(
    state: &DocumentLibraryState,
    tokens: ChromeUiTokens,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let label = format_content_search_progress_label(cat, state);
    let percent_label = format_content_search_percent_label(state);
    v_flex()
        .p_6()
        .gap_3()
        .items_center()
        .rounded_sm()
        .border_1()
        .border_color(tokens.ribbon_border)
        .bg(tokens.ribbon_group_bg)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .child(
                    Spinner::new()
                        .icon(lucide_15_icon(IconName::Loader))
                        .color(cx.theme().primary),
                )
                .child(
                    div()
                        .text_sm()
                        .line_height(relative(1.35))
                        .text_color(cx.theme().muted_foreground)
                        .child(label.clone()),
                )
                .when_some(percent_label, |row, pct| {
                    row.child(
                        div()
                            .text_xs()
                            .line_height(relative(1.35))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(cx.theme().muted_foreground)
                            .child(pct),
                    )
                }),
        )
        .child(
            div().w(px(280.0)).max_w_full().child(
                Progress::new("doc-lib-body-search-progress")
                    .small()
                    .color(cx.theme().primary)
                    .loading(state.is_content_search_indeterminate())
                    .value(state.content_search_progress_percent())
                    .accessibility_label(label),
            ),
        )
        .into_any_element()
}

pub(super) fn render_empty_library_cta(
    props: &DocumentLibraryProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let on_add = Rc::clone(&props.callbacks.on_add_folder);
    v_flex()
        .p_6()
        .gap_3()
        .items_start()
        .rounded_sm()
        .border_1()
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.ribbon_group_bg)
        .child(
            div()
                .text_sm()
                .line_height(relative(1.35))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("documentLibrary.emptyLibrary")),
        )
        .child(
            Button::new("doc-lib-empty-add-folder")
                .icon(lucide_15_icon(IconName::FolderPlus))
                .label(cat.translate("documentLibrary.addFolder"))
                .small()
                .primary()
                .on_click(move |_, window, cx| on_add(window, cx)),
        )
        .into_any_element()
}

pub(super) fn render_folder_section_header(
    spec: FolderHeaderSpec,
    props: &DocumentLibraryProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let on_toggle = Rc::clone(&props.callbacks.on_toggle_show_hidden);
    let on_toggle_collapsed = Rc::clone(&props.callbacks.on_toggle_collapsed);
    let toggle_path = spec.folder_path.clone();
    let collapse_path = spec.folder_path.clone();
    let folder_icon = if spec.collapsed {
        IconName::Folder
    } else {
        IconName::FolderOpen
    };

    let folder = spec.folder_path.clone();
    let target_view = props.workspace_weak.clone();
    h_flex()
        .id(SharedString::from(format!("{}-drop", spec.id_prefix)))
        .drag_over::<LibraryDrag>(|style, _, _, app| style.bg(app.theme().primary.opacity(0.18)))
        .on_drop::<LibraryDrag>(move |drag, window, app| {
            if drag.workspace.entity_id() != target_view.entity_id() {
                return;
            }
            let copy = window.modifiers().control;
            let _ = target_view.update(app, |view, cx| {
                let model = view.build_projected_library_model();
                let selected = &view.state.chrome.document_library.selected_paths;
                let files = if selected.contains(&drag.path) {
                    let mut chosen: std::collections::HashSet<_> = selected.iter().collect();
                    model
                        .visible_paths_order
                        .iter()
                        .filter(|p| chosen.remove(*p))
                        .cloned()
                        .collect()
                } else {
                    vec![drag.path.clone()]
                };
                window.focus(&view.focus_handle, cx);
                view.run_library_transfer(
                    crate::document_library::transfers::Action::Drop {
                        files,
                        folder: folder.clone(),
                        copy,
                    },
                    cx,
                );
            });
        })
        .flex_row_dir(cx)
        .w_full()
        .items_center()
        .justify_between()
        .gap_3()
        .pb_2()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_2()
                .child(render_section_collapse_button(
                    SharedString::from(format!("{}-toggle", spec.id_prefix)),
                    spec.collapsed,
                    cat,
                    Rc::new(move |window, cx| {
                        on_toggle_collapsed(collapse_path.clone(), window, cx);
                    }),
                    cx,
                ))
                .child(lucide_15_icon(folder_icon).text_color(cx.theme().primary))
                .child(
                    div()
                        .min_w_0()
                        .text_sm()
                        .line_height(relative(1.35))
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(spec.title),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_sm()
                        .child(format!("({})", spec.count)),
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_shrink_0()
                .items_center()
                .gap_2()
                .child(
                    Checkbox::new(SharedString::from(format!(
                        "{}-show-hidden",
                        spec.id_prefix
                    )))
                    .checked(spec.show_hidden)
                    .label(cat.translate("documentLibrary.showHidden"))
                    .on_click(move |_, window, cx| {
                        on_toggle(toggle_path.clone(), window, cx);
                    }),
                )
                .when_some(spec.on_remove, |row, remove_cb| {
                    let rm_path = spec.folder_path.clone();
                    row.child(
                        Button::new(SharedString::from(format!("{}-remove", spec.id_prefix)))
                            .icon(lucide_15_icon(IconName::Trash))
                            .xsmall()
                            .ghost()
                            .tooltip(cat.translate("documentLibrary.removeFolder"))
                            .on_click(move |_, window, cx| {
                                remove_cb(rm_path.clone(), window, cx);
                            }),
                    )
                }),
        )
        .into_any_element()
}

pub(super) fn indent(depth: usize) -> f32 {
    depth.min(6) as f32 * 16.0
}

pub(super) fn drag_scroll_step(y: f32, height: f32) -> f32 {
    let edge = 40.0_f32.min(height / 3.0);
    if y < 0.0 || y > height {
        0.0
    } else {
        (edge - y).max(0.0) - (edge - (height - y)).max(0.0)
    }
}
