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
                .library_bar_labels(&props.state.session),
            |col, bar_labels| {
                col.child(render_library_edition_action_bar(props, bar_labels, cx))
            },
        )
        .child(search_bar)
        .child(body)
        .into_any_element()
}

fn render_library_edition_action_bar(
    props: &DocumentLibraryProps<'_>,
    labels: rocx_app_core::edition::EditionLibraryBarLabels,
    cx: &App,
) -> AnyElement {
    let has_selection = !props.state.chrome.document_library.selected_paths.is_empty();
    let task_running = props
        .state
        .chrome
        .document_library
        .library_task_label
        .is_some();
    let numbers_id = props
        .state
        .edition_hooks
        .library_numbers_action_id(&props.state.session);
    let metadata_id = props
        .state
        .edition_hooks
        .library_metadata_action_id(&props.state.session);
    let w_tools = props.workspace_weak.clone();
    let w_meta = props.workspace_weak.clone();
    let w_rename = props.workspace_weak.clone();
    let on_hide = Rc::clone(&props.callbacks.on_context_hide);
    let selected_for_hide = props.state.chrome.document_library.selected_paths.clone();

    let tools_trigger = {
        use gpui_kit::component::menu::DropdownMenu as _;
        Button::new("doc-lib-edition-tools")
            .ghost()
            .small()
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .child(labels.tools_menu)
                    .child(lucide_15_icon(IconName::ChevronDown)),
            )
            .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                let w_idx = w_tools.clone();
                let w_dup = w_tools.clone();
                menu = menu
                    .item(
                        PopupMenuItem::new(labels.rebuild_index)
                            .icon(lucide_15_icon(IconName::RefreshCw))
                            .disabled(task_running)
                            .on_click(move |_, _, app| {
                                let _ = w_idx.update(app, |view, cx| {
                                    view.start_library_index_rebuild(cx);
                                });
                            }),
                    )
                    .item(
                        PopupMenuItem::new(labels.review_duplicates)
                            .icon(lucide_15_icon(IconName::Copy))
                            .disabled(task_running)
                            .on_click(move |_, _, app| {
                                let _ = w_dup.update(app, |view, cx| {
                                    view.start_library_duplicate_scan(cx);
                                });
                            }),
                    );
                if let Some(num_id) = numbers_id {
                    let w_num = w_tools.clone();
                    menu = menu.separator().item(
                        PopupMenuItem::new(labels.reserve_number)
                            .icon(lucide_15_icon(IconName::Hash))
                            .on_click(move |_, window, app| {
                                let _ = w_num.update(app, |view, cx| {
                                    view.open_edition_action(num_id, window, cx);
                                });
                            }),
                    );
                }
                menu
            })
    };

    let mut bar = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .px_6()
        .py_1p5()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .child(tools_trigger)
        .child(
            div()
                .w(px(1.0))
                .h(px(16.0))
                .bg(props.tokens.ribbon_border),
        );
    if let Some(meta_id) = metadata_id {
        bar = bar.child(
            Button::new("doc-lib-edition-edit-metadata")
                .icon(lucide_15_icon(IconName::Pencil))
                .label(labels.edit_metadata)
                .small()
                .ghost()
                .disabled(!has_selection)
                .on_click(move |_, window, app| {
                    let _ = w_meta.update(app, |view, cx| {
                        view.open_library_metadata_dialog(meta_id, window, cx);
                    });
                }),
        );
    }
    bar.child(
        Button::new("doc-lib-edition-rename")
            .icon(lucide_15_icon(IconName::Pencil))
            .label(labels.rename_selected)
            .small()
            .ghost()
            .disabled(!has_selection)
            .on_click(move |_, window, app| {
                let _ = w_rename.update(app, |view, cx| {
                    view.open_library_batch_rename(window, cx);
                });
            }),
    )
    .child(
        Button::new("doc-lib-edition-hide")
            .icon(lucide_15_icon(IconName::EyeOff))
            .label(labels.hide_selected)
            .small()
            .ghost()
            .disabled(!has_selection)
            .on_click(move |_, window, app| {
                on_hide(selected_for_hide.clone(), window, app);
            }),
    )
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

pub(super) const LIBRARY_SCOPE_DROPDOWN_MIN_WIDTH_PX: f32 = 176.0;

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
        // DatePicker renders as flex_none().w_full(); wrap in flex_1().min_w_0() so the
        // leading search icon cannot push it into the adjacent scope dropdown.
        div()
            .flex_1()
            .min_w_0()
            .child(crate::ui::dialogs::edition_action_dialog::date_control(
                picker,
                &scope_labels[scope_index],
            ))
            .into_any_element()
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
        div()
            .flex_1()
            .min_w_0()
            .child(render_dropdown_menu_with_label(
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
                            entity.update(cx, |input, cx| {
                                input.set_value(value.to_owned(), win, cx)
                            });
                            view.schedule_library_search(value.to_owned(), cx);
                        });
                    }
                },
                cx,
            ))
            .into_any_element()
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
                        .overflow_hidden()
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
                .child(
                    div()
                        .flex_shrink_0()
                        .child(render_dropdown_menu_with_label(
                            "library-scope",
                            scope_labels[scope_index].clone(),
                            &scope_labels,
                            Some(scope_index),
                            false,
                            LIBRARY_SCOPE_DROPDOWN_MIN_WIDTH_PX,
                            move |index, window, cx| {
                                if let Some((scope, _)) = scopes.get(index) {
                                    on_scope(*scope, window, cx);
                                }
                            },
                            cx,
                        )),
                )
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
            lib_state.regex_error.is_some()
                || lib_state.scanning
                || lib_state.searching_contents
                || lib_state.library_task_label.is_some(),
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
                if let Some(ref task_label) = lib_state.library_task_label {
                    status_row = status_row.child(render_library_task_progress(
                        task_label,
                        lib_state,
                        props.workspace_weak,
                        cat,
                        cx,
                    ));
                } else if lib_state.scanning {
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

    if let Some(ref report) = library.duplicate_report {
        inner = inner.child(render_duplicates_panel(report, props, cat, cx));
    } else if !has_folders {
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

pub(super) fn render_library_task_progress(
    task_label: &str,
    state: &DocumentLibraryState,
    workspace_weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let indeterminate = state.library_task_total == 0 || state.library_task_processed == 0;
    let pct = state
        .library_task_progress_percent()
        .round()
        .clamp(0.0, 100.0) as u8;
    let progress_text = if state.library_task_total > 0 {
        format!(
            "{task_label} · {} / {}",
            state.library_task_processed.min(state.library_task_total),
            state.library_task_total
        )
    } else {
        task_label.to_owned()
    };
    let w_cancel = workspace_weak.clone();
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
                .child(progress_text.clone()),
        )
        .child(
            div().flex_1().min_w(px(100.0)).max_w(px(260.0)).child(
                Progress::new("doc-lib-task-progress")
                    .small()
                    .color(cx.theme().primary)
                    .loading(indeterminate)
                    .value(state.library_task_progress_percent())
                    .accessibility_label(progress_text),
            ),
        )
        .when(state.library_task_total > 0, |row| {
            row.child(
                div()
                    .text_xs()
                    .line_height(relative(1.35))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(cx.theme().muted_foreground)
                    .whitespace_nowrap()
                    .child(format!("{pct}%")),
            )
        })
        .child(
            Button::new("doc-lib-task-cancel")
                .label(cat.translate("common.cancel"))
                .xsmall()
                .outline()
                .on_click(move |_, _, app| {
                    let _ = w_cancel.update(app, |view, cx| {
                        view.cancel_library_task(cx);
                    });
                }),
        )
        .into_any_element()
}

fn render_duplicate_file_row(
    row_id: String,
    path: &Path,
    props: &DocumentLibraryProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let file_name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let folder = path
        .parent()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let is_hidden = props
        .layout
        .model
        .hidden_keys
        .contains(&crate::document_library::normalize_library_key(path));
    let open_path = path.to_path_buf();
    let select_path = path.to_path_buf();
    let hide_path = path.to_path_buf();
    let on_open = Rc::clone(&props.callbacks.on_context_open);
    let on_hide = Rc::clone(&props.callbacks.on_context_hide);
    let w_sel = props.workspace_weak.clone();

    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .items_center()
        .justify_between()
        .gap_3()
        .px_3()
        .py_2()
        .rounded_sm()
        .border_1()
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.ribbon_group_bg)
        .when(is_hidden, |r| r.opacity(0.68))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(relative(1.35))
                        .truncate()
                        .child(file_name),
                )
                .child(
                    div()
                        .text_xs()
                        .line_height(relative(1.35))
                        .text_color(cx.theme().muted_foreground)
                        .truncate()
                        .child(folder),
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_shrink_0()
                .items_center()
                .gap_1p5()
                .child(
                    Button::new(SharedString::from(format!("{row_id}-open")))
                        .label(cat.translate("documentLibrary.open"))
                        .xsmall()
                        .outline()
                        .on_click(move |_, window, app| {
                            on_open(vec![open_path.clone()], window, app);
                        }),
                )
                .child(
                    Button::new(SharedString::from(format!("{row_id}-select")))
                        .label(cat.translate("documentLibrary.showInLibrary"))
                        .xsmall()
                        .outline()
                        .on_click(move |_, _, app| {
                            let target = select_path.clone();
                            let _ = w_sel.update(app, |view, cx| {
                                view.select_library_file_from_duplicates(target, cx);
                            });
                        }),
                )
                .when(!is_hidden, |row| {
                    row.child(
                        Button::new(SharedString::from(format!("{row_id}-hide")))
                            .label(cat.translate("documentLibrary.hide"))
                            .xsmall()
                            .ghost()
                            .on_click(move |_, window, app| {
                                on_hide(vec![hide_path.clone()], window, app);
                            }),
                    )
                }),
        )
        .into_any_element()
}

pub(super) fn render_duplicates_panel(
    report: &rocx_app_core::edition::EditionDuplicateReport,
    props: &DocumentLibraryProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    use gpui_kit::component::scroll::ScrollableElement as _;
    let w_back = props.workspace_weak.clone();
    let exact_count = report.exact.len().to_string();
    let near_count = report.near.len().to_string();
    let summary = cat
        .format(
            "documentLibrary.duplicatesSummary",
            &[("exact", &exact_count), ("near", &near_count)],
        )
        .unwrap_or_else(|_| format!("Duplicates: {exact_count} exact, {near_count} near"));

    let mut list = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .gap_3()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .overflow_y_scrollbar();

    if report.exact.is_empty() && report.near.is_empty() {
        list = list.child(
            div()
                .p_4()
                .rounded_sm()
                .border_1()
                .border_color(props.tokens.ribbon_border)
                .bg(props.tokens.ribbon_group_bg)
                .text_xs()
                .line_height(relative(1.35))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("documentLibrary.duplicatesNone")),
        );
    } else {
        for (gi, group) in report.exact.iter().enumerate() {
            let count_str = group.paths.len().to_string();
            let heading = cat
                .format("documentLibrary.duplicatesExactGroup", &[("count", &count_str)])
                .unwrap_or_else(|_| format!("Exact duplicates ({count_str} files)"));
            let mut section = v_flex().gap_1p5().child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::BOLD)
                    .line_height(relative(1.35))
                    .child(heading),
            );
            for (fi, path) in group.paths.iter().enumerate() {
                section = section.child(render_duplicate_file_row(
                    format!("dup-exact-{gi}-{fi}"),
                    path,
                    props,
                    cat,
                    cx,
                ));
            }
            list = list.child(section);
        }
        for (ni, pair) in report.near.iter().enumerate() {
            let pct = format!("{:.0}", pair.similarity * 100.0);
            let heading = cat
                .format("documentLibrary.duplicatesNearGroup", &[("percent", &pct)])
                .unwrap_or_else(|_| format!("Near duplicate ({pct}% match)"));
            let section = v_flex()
                .gap_1p5()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .line_height(relative(1.35))
                        .child(heading),
                )
                .child(render_duplicate_file_row(
                    format!("dup-near-{ni}-l"),
                    &pair.left,
                    props,
                    cat,
                    cx,
                ))
                .child(render_duplicate_file_row(
                    format!("dup-near-{ni}-r"),
                    &pair.right,
                    props,
                    cat,
                    cx,
                ));
            list = list.child(section);
        }
    }

    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .gap_3()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .pb_2()
                .border_b_1()
                .border_color(props.tokens.ribbon_border)
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_height(relative(1.35))
                        .child(summary),
                )
                .child(
                    Button::new("doc-lib-dup-back")
                        .icon(lucide_15_icon(IconName::ChevronLeft))
                        .label(cat.translate("documentLibrary.backToLibrary"))
                        .small()
                        .outline()
                        .on_click(move |_, _, app| {
                            let _ = w_back.update(app, |view, cx| {
                                view.dismiss_library_duplicates(cx);
                            });
                        }),
                ),
        )
        .child(list)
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
