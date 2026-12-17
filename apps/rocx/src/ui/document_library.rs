#![forbid(unsafe_code)]

//! Full-pane Document Library view with folder sections, recursive subfolder subsections,
//! first-page document previews, expression search, multi-select, and context menu actions.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::{
    LayoutDirection, LogicalStyledExt as _, VirtualListScrollHandle, v_virtual_list,
};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::scroll::{Scrollbar, ScrollbarAxis, ScrollbarMode};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Entity, FontWeight, InteractiveElement as _, IntoElement,
    Modifiers, MouseButton, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, WeakEntity, Window, div, px, relative,
};
use rocx_i18n::{Catalog, catalog};

use crate::document_library::{
    DocumentLibraryCard, DocumentLibraryModel, DocumentLibrarySearchScope, DocumentLibraryState,
    context_menu_visibility_actions, is_document_hidden, library_path_eq,
};
use crate::feature_groups::FeatureGroup;
use crate::profile::DocumentPreviewSize;
use crate::state::DocumentWindowState;
use crate::ui::AppWorkspaceView;
use crate::ui::dialogs::DIALOG_SCROLLBAR_GUTTER_PX;
use crate::ui::slot_widgets::{CustomUiDispatcher, lucide_15_icon};
use crate::ui::start_screen::{
    PreviewSizeCallback, format_badge_for_path, render_document_card_thumbnail,
    render_preview_size_selector, render_section_collapse_button,
};
use crate::ui::theme::ChromeUiTokens;

pub type LibraryPathCallback = Rc<dyn Fn(PathBuf, &mut Window, &mut App)>;
pub type LibrarySearchScopeCallback = Rc<dyn Fn(DocumentLibrarySearchScope, &mut Window, &mut App)>;
pub type LibraryCardClickCallback = Rc<dyn Fn(PathBuf, Modifiers, usize, &mut Window, &mut App)>;
pub type LibraryPathsCallback = Rc<dyn Fn(Vec<PathBuf>, &mut Window, &mut App)>;

/// Callback bundle passed to [`render_document_library`].
#[derive(Clone)]
pub struct DocumentLibraryCallbacks {
    pub on_close: CustomUiDispatcher,
    pub on_add_folder: CustomUiDispatcher,
    pub on_refresh: CustomUiDispatcher,
    pub on_remove_folder: Rc<dyn Fn(PathBuf, PathBuf, &mut Window, &mut App)>,
    pub on_toggle_show_hidden: LibraryPathCallback,
    pub on_toggle_collapsed: LibraryPathCallback,
    pub on_clear_search: CustomUiDispatcher,
    pub on_set_search_scope: LibrarySearchScopeCallback,
    pub on_toggle_regex: CustomUiDispatcher,
    pub on_card_click: LibraryCardClickCallback,
    pub on_card_right_click: LibraryPathCallback,
    pub on_context_open: LibraryPathsCallback,
    pub on_context_open_as_copy: LibraryPathsCallback,
    pub on_context_create_master: LibraryPathsCallback,
    pub on_context_hide: LibraryPathsCallback,
    pub on_context_show: LibraryPathsCallback,
    pub on_set_preview_size: PreviewSizeCallback,
}

/// Props passed to [`render_document_library`].
pub struct DocumentLibraryProps<'a> {
    pub state: &'a DocumentWindowState,
    pub layout: &'a Rc<LibraryLayout>,
    pub scroll: &'a VirtualListScrollHandle,
    pub search_input: &'a Entity<InputState>,
    pub workspace_weak: &'a WeakEntity<AppWorkspaceView>,
    pub tokens: ChromeUiTokens,
    pub callbacks: DocumentLibraryCallbacks,
}

/// Pure representation of context-menu item visibility and enablement for unit testing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryContextMenuSpec {
    pub targets: Vec<PathBuf>,
    pub show_create_master: bool,
    pub enable_create_master: bool,
    pub show_hide: bool,
    pub show_unhide: bool,
}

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
        .child(search_bar)
        .child(body)
        .into_any_element()
}

fn render_library_header(props: &DocumentLibraryProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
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

fn render_library_search_bar(
    props: &DocumentLibraryProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let lib_state = &props.state.chrome.document_library;
    let on_clear = Rc::clone(&props.callbacks.on_clear_search);
    let on_scope_names = Rc::clone(&props.callbacks.on_set_search_scope);
    let on_scope_contents = Rc::clone(&props.callbacks.on_set_search_scope);
    let on_regex = Rc::clone(&props.callbacks.on_toggle_regex);
    let is_filenames = lib_state.search_scope == DocumentLibrarySearchScope::Filenames;
    let is_contents = lib_state.search_scope == DocumentLibrarySearchScope::Contents;
    let has_query = !lib_state.search_input_text().trim().is_empty();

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
                        .child(Input::new(props.search_input).small().flex_1())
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
                .child(render_scope_button(
                    "doc-lib-scope-filenames",
                    cat.translate("documentLibrary.searchFilenames"),
                    is_filenames,
                    move |window, cx| {
                        on_scope_names(DocumentLibrarySearchScope::Filenames, window, cx);
                    },
                ))
                .child(render_scope_button(
                    "doc-lib-scope-contents",
                    cat.translate("documentLibrary.searchContents"),
                    is_contents,
                    move |window, cx| {
                        on_scope_contents(DocumentLibrarySearchScope::Contents, window, cx);
                    },
                ))
                .child({
                    let btn = Button::new("doc-lib-regex-toggle")
                        .label(".*")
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

fn render_content_search_progress(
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

fn render_scope_button(
    id: &'static str,
    label: String,
    active: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    let btn = Button::new(id)
        .label(label)
        .small()
        .on_click(move |_, window, cx| on_click(window, cx));
    if active {
        btn.primary().into_any_element()
    } else {
        btn.outline().into_any_element()
    }
}

fn render_library_scroll_body(
    props: &DocumentLibraryProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let has_folders = !props.state.settings.document_library.folders.is_empty();
    let has_query = !props
        .state
        .chrome
        .document_library
        .search_query
        .trim()
        .is_empty();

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

fn render_searching_contents_placeholder(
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

fn render_empty_library_cta(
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

struct LibraryDrag {
    path: PathBuf,
    workspace: WeakEntity<AppWorkspaceView>,
}

struct DragLabel {
    locale: rocx_i18n::Locale,
    file: String,
}

impl gpui_kit::Render for DragLabel {
    fn render(
        &mut self,
        window: &mut Window,
        cx: &mut gpui_kit::Context<Self>,
    ) -> impl IntoElement {
        let key = if window.modifiers().control {
            "canvas.dragCopyTooltip"
        } else {
            "canvas.dragMoveTooltip"
        };
        div()
            .p_2()
            .rounded_sm()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(format!(
                "{} · {}",
                catalog(self.locale).translate(key),
                self.file
            ))
    }
}

struct FolderHeaderSpec {
    id_prefix: String,
    folder_path: PathBuf,
    title: String,
    count: usize,
    show_hidden: bool,
    collapsed: bool,
    on_remove: Option<LibraryPathCallback>,
}

fn render_folder_section_header(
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

#[derive(Debug)]
enum LibraryRow {
    Header(usize, Option<usize>),
    Message(&'static str),
    Cards(std::ops::Range<usize>, usize),
}

pub struct LibraryLayout {
    model: Rc<DocumentLibraryModel>,
    width: f32,
    preview: DocumentPreviewSize,
    rows: Vec<LibraryRow>,
    sizes: Rc<Vec<gpui_kit::Size<gpui_kit::Pixels>>>,
}

fn indent(depth: usize) -> f32 {
    depth.min(6) as f32 * 16.0
}

impl LibraryLayout {
    pub(super) fn resolve(
        cached: &mut Option<Rc<Self>>,
        model: Rc<DocumentLibraryModel>,
        preview: DocumentPreviewSize,
        width: f32,
    ) -> Rc<Self> {
        if let Some(layout) = cached.as_ref()
            && Rc::ptr_eq(&layout.model, &model)
            && layout.preview == preview
            && layout.width == width
        {
            return layout.clone();
        }
        let mut rows = Vec::new();
        let add_cards = |rows: &mut Vec<LibraryRow>, paths: std::ops::Range<usize>, depth| {
            let available = width - 48.0 - DIALOG_SCROLLBAR_GUTTER_PX - indent(depth);
            let columns = ((available + 12.0) / (preview.document_card_width_px() + 12.0))
                .floor()
                .max(1.0) as usize;
            for start in paths.clone().step_by(columns) {
                rows.push(LibraryRow::Cards(
                    start..paths.end.min(start + columns),
                    depth,
                ));
            }
        };
        for (i, section) in model.sections.iter().enumerate() {
            rows.push(LibraryRow::Header(i, None));
            if section.collapsed {
                continue;
            }
            if section.unavailable {
                rows.push(LibraryRow::Message("documentLibrary.folderUnavailable"));
            } else if section.total_unfiltered_docs == 0 {
                rows.push(LibraryRow::Message("documentLibrary.emptyFolder"));
            } else {
                add_cards(&mut rows, section.direct_items.clone(), 0);
                for (j, sub) in section.subsections.iter().enumerate() {
                    rows.push(LibraryRow::Header(i, Some(j)));
                    add_cards(&mut rows, sub.items.clone(), sub.depth);
                }
            }
        }
        let sizes = Rc::new(
            rows.iter()
                .map(|row| {
                    let height = match row {
                        LibraryRow::Header(..) => 52.0,
                        LibraryRow::Message(_) => 64.0,
                        LibraryRow::Cards(..) => preview.thumbnail_dimensions_px().1 + 112.0,
                    };
                    gpui_kit::size(px(0.), px(height))
                })
                .collect(),
        );
        let layout = Rc::new(Self {
            model,
            width,
            preview,
            rows,
            sizes,
        });
        *cached = Some(layout.clone());
        layout
    }
}

fn drag_scroll_step(y: f32, height: f32) -> f32 {
    let edge = 40.0_f32.min(height / 3.0);
    if y < 0.0 || y > height {
        0.0
    } else {
        (edge - y).max(0.0) - (edge - (height - y)).max(0.0)
    }
}

fn render_virtual_grid(props: &DocumentLibraryProps<'_>) -> AnyElement {
    let Some(entity) = props.workspace_weak.upgrade() else {
        return div().into_any_element();
    };
    let layout = props.layout.clone();
    let callbacks = props.callbacks.clone();
    let tokens = props.tokens;
    let weak = props.workspace_weak.clone();
    let input = props.search_input.clone();
    let scroll = props.scroll.clone();
    let list_handle = scroll.clone();
    let list = v_virtual_list(
        entity,
        "doc-lib-grid",
        layout.sizes.clone(),
        move |view, range, _window, cx| {
            let cat = catalog(view.state.session.locale());
            let mut previews = std::collections::BTreeMap::new();
            for row in &layout.rows[range.clone()] {
                if let LibraryRow::Cards(paths, _) = row {
                    for path in &layout.model.visible_paths_order[paths.clone()] {
                        if previews.len() < crate::limits::MAX_LIBRARY_PREVIEWS {
                            previews.insert(path, view.library_preview(path, cx));
                        }
                    }
                }
            }
            // Keep version metadata bounded too, including failed probes for unsupported previews.
            if view.library_preview_keys.len() > crate::limits::MAX_LIBRARY_PREVIEWS * 2 {
                view.library_preview_keys.retain(|path, (_, key)| {
                    previews.contains_key(path)
                        || key
                            .as_ref()
                            .is_some_and(|k| view.library_preview_cache.contains(k))
                });
            }
            let props = DocumentLibraryProps {
                state: &view.state,
                layout: &layout,
                scroll: &list_handle,
                search_input: &input,
                workspace_weak: &weak,
                tokens,
                callbacks: callbacks.clone(),
            };
            range
                .map(|index| match &layout.rows[index] {
                    LibraryRow::Header(i, sub) => {
                        let root = &layout.model.sections[*i];
                        let (folder, title, hidden, collapsed, total, depth) = match sub {
                            Some(j) => {
                                let s = &root.subsections[*j];
                                (
                                    &s.folder_path,
                                    &s.title,
                                    s.show_hidden,
                                    s.collapsed,
                                    s.total_unfiltered_docs,
                                    s.depth,
                                )
                            }
                            None => (
                                &root.root_path,
                                &root.title,
                                root.show_hidden,
                                root.collapsed,
                                root.total_unfiltered_docs,
                                0,
                            ),
                        };
                        let header = render_folder_section_header(
                            FolderHeaderSpec {
                                id_prefix: format!("doc-lib-header-{index}"),
                                folder_path: folder.clone(),
                                title: title.clone(),
                                count: total,
                                show_hidden: hidden,
                                collapsed,
                                on_remove: Some({
                                    let owner = root.root_path.clone();
                                    let remove = props.callbacks.on_remove_folder.clone();
                                    Rc::new(move |folder, window, app| {
                                        remove(owner.clone(), folder, window, app)
                                    })
                                }),
                            },
                            &props,
                            cat,
                            cx,
                        );
                        div()
                            .w_full()
                            .ps(px(indent(depth)), cx)
                            .child(header)
                            .into_any_element()
                    }
                    LibraryRow::Message(key) => {
                        render_section_message(cat.translate(key), &props, cx)
                    }
                    LibraryRow::Cards(paths, depth) => {
                        let mut row = h_flex()
                            .flex_row_dir(cx)
                            .w_full()
                            .ps(px(indent(*depth)), cx)
                            .gap(px(12.));
                        for i in paths.clone() {
                            let path = &layout.model.visible_paths_order[i];
                            let item = DocumentLibraryCard {
                                file_name: path
                                    .file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                                    .into_owned(),
                                format_badge: format_badge_for_path(path),
                                is_hidden: is_document_hidden(
                                    &view.state.settings.document_library,
                                    path,
                                ),
                                is_selected: view
                                    .state
                                    .chrome
                                    .document_library
                                    .selected_paths
                                    .iter()
                                    .any(|p| p == path),
                                preview: previews.remove(path).flatten(),
                                path: path.clone(),
                            };
                            row = row.child(render_library_card(
                                i.to_string(),
                                &item,
                                &props,
                                cat,
                                cx,
                            ));
                        }
                        row.into_any_element()
                    }
                })
                .collect::<Vec<_>>()
        },
    )
    .size_full()
    .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
    .track_scroll(&scroll);
    let drag_scroll = scroll.clone();
    div()
        .on_drag_move::<LibraryDrag>(move |event, window, _| {
            let pos = event.event.position;
            if event.bounds.contains(&pos) {
                let step = drag_scroll_step(
                    (pos.y - event.bounds.origin.y).into(),
                    event.bounds.size.height.into(),
                );
                if step != 0.0 {
                    let mut offset = drag_scroll.offset();
                    offset.y = (offset.y + px(step)).clamp(-drag_scroll.max_offset().y, px(0.0));
                    drag_scroll.set_offset(offset);
                    window.refresh();
                }
            }
        })
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_hidden()
        .child(list)
        .child(
            div().absolute().inset_0().child(
                Scrollbar::new(&scroll)
                    .id("doc-lib-scrollbar")
                    .axis(ScrollbarAxis::Vertical)
                    .mode(ScrollbarMode::Always)
                    .viewport_from_layout(),
            ),
        )
        .into_any_element()
}

fn render_section_message(
    message: String,
    props: &DocumentLibraryProps<'_>,
    cx: &App,
) -> AnyElement {
    div()
        .p_3()
        .rounded_sm()
        .border_1()
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.ribbon_group_bg)
        .text_xs()
        .line_height(relative(1.35))
        .text_color(cx.theme().muted_foreground)
        .child(message)
        .into_any_element()
}

fn render_library_card(
    card_id: String,
    item: &DocumentLibraryCard,
    props: &DocumentLibraryProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let on_click = Rc::clone(&props.callbacks.on_card_click);
    let on_right = Rc::clone(&props.callbacks.on_card_right_click);
    let menu_actions = LibraryContextMenuActions {
        open: Rc::clone(&props.callbacks.on_context_open),
        open_as_copy: Rc::clone(&props.callbacks.on_context_open_as_copy),
        create_master: Rc::clone(&props.callbacks.on_context_create_master),
        hide: Rc::clone(&props.callbacks.on_context_hide),
        show: Rc::clone(&props.callbacks.on_context_show),
    };

    let click_path = item.path.clone();
    let right_path = item.path.clone();
    let menu_path = item.path.clone();
    let ws_weak = props.workspace_weak.clone();

    let border_color = if item.is_selected {
        cx.theme().primary
    } else {
        props.tokens.ribbon_border
    };
    let card_bg = if item.is_selected {
        cx.theme().primary.opacity(0.10)
    } else {
        props.tokens.ribbon_group_bg
    };

    let preview_size = props.state.settings.document_library.preview_size;
    let thumb = render_document_card_thumbnail(
        item.preview.as_ref(),
        IconName::FileText,
        preview_size,
        props.tokens,
        cat,
        cx,
    );

    let drag = LibraryDrag {
        path: item.path.clone(),
        workspace: ws_weak.clone(),
    };
    let locale = props.state.session.locale();
    let card = v_flex()
        .id(SharedString::from(format!("doc-lib-card-{card_id}")))
        .w(px(preview_size.document_card_width_px()))
        .p_3()
        .gap_2()
        .rounded_sm()
        .border_1()
        .border_color(border_color)
        .bg(card_bg)
        .cursor_pointer()
        .when(item.is_hidden, |el| el.opacity(0.68))
        .on_drag(drag, move |drag, _, _, app| {
            app.new(|_| DragLabel {
                locale,
                file: drag
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
            })
        })
        .on_click(move |event, window, cx| {
            on_click(
                click_path.clone(),
                event.modifiers(),
                event.click_count(),
                window,
                cx,
            );
        })
        .on_mouse_down(MouseButton::Right, move |_, window, cx| {
            on_right(right_path.clone(), window, cx);
        })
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
                                .line_height(relative(1.35))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(item.format_badge.clone()),
                        ),
                )
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .items_center()
                        .gap_1()
                        .when(item.is_hidden, |row| {
                            row.child(
                                div()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_xs()
                                    .bg(cx.theme().muted)
                                    .text_xs()
                                    .line_height(relative(1.35))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(cat.translate("documentLibrary.hiddenBadge")),
                            )
                        })
                        .when(item.is_selected, |row| {
                            row.child(
                                lucide_15_icon(IconName::Check).text_color(cx.theme().primary),
                            )
                        }),
                ),
        )
        .child(div().w_full().flex().justify_center().child(thumb))
        .child(
            div()
                .w_full()
                .text_sm()
                .line_height(relative(1.35))
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(item.file_name.clone()),
        );

    card.context_menu(move |menu, _window, cx| {
        build_library_card_context_menu(menu, &menu_path, &ws_weak, &menu_actions, cx)
    })
    .into_any_element()
}

struct LibraryContextMenuActions {
    open: LibraryPathsCallback,
    open_as_copy: LibraryPathsCallback,
    create_master: LibraryPathsCallback,
    hide: LibraryPathsCallback,
    show: LibraryPathsCallback,
}

fn build_library_card_context_menu(
    mut menu: PopupMenu,
    card_path: &Path,
    ws_weak: &WeakEntity<AppWorkspaceView>,
    actions: &LibraryContextMenuActions,
    cx: &App,
) -> PopupMenu {
    let Some(ws_ent) = ws_weak.upgrade() else {
        return menu;
    };
    let ws = ws_ent.read(cx);
    let cat = catalog(ws.state.session.locale());
    let spec = resolve_library_context_menu_spec(&ws.state, card_path);

    let open_targets = spec.targets.clone();
    let open_cb = Rc::clone(&actions.open);
    menu = menu.item(
        PopupMenuItem::new(cat.translate("documentLibrary.open"))
            .icon(lucide_15_icon(IconName::FileText))
            .on_click(move |_, window, app| open_cb(open_targets.clone(), window, app)),
    );

    let copy_targets = spec.targets.clone();
    let copy_cb = Rc::clone(&actions.open_as_copy);
    menu = menu.item(
        PopupMenuItem::new(cat.translate("documentLibrary.openAsCopy"))
            .icon(lucide_15_icon(IconName::Copy))
            .on_click(move |_, window, app| copy_cb(copy_targets.clone(), window, app)),
    );

    if spec.show_create_master {
        let master_targets = spec.targets.clone();
        let master_cb = Rc::clone(&actions.create_master);
        menu = menu.item(
            PopupMenuItem::new(cat.translate("documentLibrary.createMaster"))
                .icon(lucide_15_icon(IconName::BookMarked))
                .disabled(!spec.enable_create_master)
                .on_click(move |_, window, app| master_cb(master_targets.clone(), window, app)),
        );
    }

    menu = menu.separator();
    if spec.show_hide {
        let hide_targets = spec.targets.clone();
        let hide_cb = Rc::clone(&actions.hide);
        menu = menu.item(
            PopupMenuItem::new(cat.translate("documentLibrary.hide"))
                .icon(lucide_15_icon(IconName::EyeOff))
                .on_click(move |_, window, app| hide_cb(hide_targets.clone(), window, app)),
        );
    }
    if spec.show_unhide {
        let show_targets = spec.targets.clone();
        let show_cb = Rc::clone(&actions.show);
        menu = menu.item(
            PopupMenuItem::new(cat.translate("documentLibrary.show"))
                .icon(lucide_15_icon(IconName::Eye))
                .on_click(move |_, window, app| show_cb(show_targets.clone(), window, app)),
        );
    }
    menu
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use rocx_commands::{EditorSession, SessionConfig};
    use rocx_i18n::{Locale, catalog};

    use super::{
        format_content_search_percent_label, format_content_search_progress_label,
        resolve_library_context_menu_spec,
    };
    use crate::document_library::DocumentLibraryState;
    use crate::feature_groups::FeatureGroup;
    use crate::profile::{DesktopSettings, ProfilePaths};
    use crate::state::DocumentWindowState;

    #[test]
    fn drag_scrolls_only_near_edges_inside_the_grid() {
        use super::drag_scroll_step;
        assert_eq!(drag_scroll_step(5.0, 100.0), -drag_scroll_step(95.0, 100.0));
        assert!(drag_scroll_step(5.0, 100.0) > 0.0);
        for y in [-1.0, 50.0, 101.0] {
            assert_eq!(drag_scroll_step(y, 100.0), 0.0);
        }
    }

    fn test_state() -> DocumentWindowState {
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        DocumentWindowState::from_startup(
            session,
            ProfilePaths::from_root(std::env::temp_dir().join("rocx_doc_lib_ui_test")),
            DesktopSettings::default(),
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        )
    }

    #[test]
    fn virtual_rows_cover_each_document_once_and_reflow_on_resize() {
        use super::{DocumentPreviewSize, LibraryLayout, LibraryRow};
        use crate::document_library::{
            ScannedLibraryRoot, ScannedSubfolder, build_document_library_model,
        };
        use std::rc::Rc;
        let root = ScannedLibraryRoot {
            root_path: "books".into(),
            unavailable: false,
            direct_documents: vec!["books/root.txt".into()],
            subfolders: vec![ScannedSubfolder {
                relative_label: "notes".into(),
                folder_path: "books/notes".into(),
                depth: 1,
                total_documents: 2050,
                documents: (0..2050)
                    .map(|i| PathBuf::from(format!("books/notes/{i}.txt")))
                    .collect(),
            }],
        };
        let model = Rc::new(build_document_library_model(
            &[root],
            &Default::default(),
            &Default::default(),
            None,
        ));
        assert_eq!(model.sections[0].total_unfiltered_docs, 2051);
        assert_eq!(model.sections[0].subsections[0].total_unfiltered_docs, 2050);
        let mut cache = None;
        let mut layout = |width| {
            LibraryLayout::resolve(
                &mut cache,
                model.clone(),
                DocumentPreviewSize::Medium,
                width,
            )
        };
        let wide = layout(1200.);
        assert!(Rc::ptr_eq(&wide, &layout(1200.)));
        assert_eq!(wide.sizes.len(), wide.rows.len());
        let narrow = layout(300.);
        assert!(wide.rows.len() < narrow.rows.len());
        assert_eq!(narrow.rows.len(), 2053);
        for grid in [wide, narrow] {
            let mut cursor = 0;
            for row in &grid.rows {
                if let LibraryRow::Cards(paths, _) = row {
                    assert_eq!(paths.start, cursor);
                    cursor = paths.end;
                }
            }
            assert_eq!(cursor, model.visible_paths_order.len());
        }
    }

    #[test]
    fn context_menu_spec_controls_create_master_and_hide_show_visibility() {
        let mut state = test_state();
        state
            .chrome
            .feature_visibility
            .set_enabled(FeatureGroup::LargeDocuments, true);

        let a = PathBuf::from("C:\\Docs\\a.docx");
        let b = PathBuf::from("C:\\Docs\\b.docx");
        let c = PathBuf::from("C:\\Docs\\notes.md");
        state
            .settings
            .document_library
            .hidden_documents
            .push(b.clone());

        // Single visible selection: no Create Master Document, Hide only.
        state.chrome.document_library.select_single(a.clone());
        let single_vis = resolve_library_context_menu_spec(&state, &a);
        assert_eq!(single_vis.targets, vec![a.clone()]);
        assert!(!single_vis.show_create_master);
        assert!(single_vis.show_hide);
        assert!(!single_vis.show_unhide);

        // Right-clicking an unselected hidden item resolves to that item: Show only.
        let single_hid = resolve_library_context_menu_spec(&state, &b);
        assert_eq!(single_hid.targets, vec![b.clone()]);
        assert!(!single_hid.show_create_master);
        assert!(!single_hid.show_hide);
        assert!(single_hid.show_unhide);

        // Multi-selection with mixed visibility + .docx: shows Create Master Document + Hide + Show.
        state.chrome.document_library.selected_paths = vec![a.clone(), b.clone()];
        let multi = resolve_library_context_menu_spec(&state, &a);
        assert!(multi.show_create_master);
        assert!(multi.enable_create_master);
        assert!(multi.show_hide);
        assert!(multi.show_unhide);

        // Multi-selection with no .docx files shows Create Master Document disabled.
        let d = PathBuf::from("C:\\Docs\\readme.txt");
        state.chrome.document_library.selected_paths = vec![c.clone(), d];
        let no_docx = resolve_library_context_menu_spec(&state, &c);
        assert!(no_docx.show_create_master);
        assert!(!no_docx.enable_create_master);
    }

    #[test]
    fn content_search_progress_label_and_percent_formatting() {
        let cat_en = catalog(Locale::En);
        let mut state = DocumentLibraryState::default();
        assert_eq!(
            format_content_search_progress_label(cat_en, &state),
            "Searching contents…"
        );
        assert_eq!(format_content_search_percent_label(&state), None);

        state.begin_content_search(12);
        assert_eq!(
            format_content_search_progress_label(cat_en, &state),
            "Searching contents… 0 / 12"
        );
        assert_eq!(
            format_content_search_percent_label(&state).as_deref(),
            Some("0%")
        );

        state.update_content_search_progress(3, 12);
        assert_eq!(
            format_content_search_progress_label(cat_en, &state),
            "Searching contents… 3 / 12"
        );
        assert_eq!(
            format_content_search_percent_label(&state).as_deref(),
            Some("25%")
        );

        state.update_content_search_progress(12, 12);
        assert_eq!(
            format_content_search_percent_label(&state).as_deref(),
            Some("100%")
        );

        let cat_de = catalog(Locale::De);
        state.update_content_search_progress(4, 8);
        assert_eq!(
            format_content_search_progress_label(cat_de, &state),
            "Inhalte werden durchsucht… 4 / 8"
        );
    }
}
