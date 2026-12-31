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
    context_menu_visibility_actions, library_path_eq,
};
use crate::feature_groups::FeatureGroup;
use crate::profile::{DocumentLibrarySortDirection, DocumentLibrarySortField, DocumentPreviewSize};
use crate::state::DocumentWindowState;
use crate::ui::AppWorkspaceView;
use crate::ui::dialogs::{
    DIALOG_SCROLLBAR_GUTTER_PX, configure_dialog_single_line_input, input_adjacent_button,
    render_dropdown_menu_with_label,
};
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
pub type LibrarySortFieldCallback = Rc<dyn Fn(DocumentLibrarySortField, &mut Window, &mut App)>;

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
    pub on_set_sort_field: LibrarySortFieldCallback,
    pub on_toggle_sort_direction: CustomUiDispatcher,
}

/// Props passed to [`render_document_library`].
pub struct DocumentLibraryProps<'a> {
    pub state: &'a DocumentWindowState,
    pub layout: &'a Rc<LibraryLayout>,
    pub scroll: &'a VirtualListScrollHandle,
    pub search_input: &'a Entity<InputState>,
    pub due_picker: Option<&'a Entity<gpui_kit::component::date_picker::DatePickerState>>,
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

mod library;
use self::library::{drag_scroll_step, indent, render_folder_section_header};
pub use self::library::{
    format_content_search_percent_label, format_content_search_progress_label,
    render_document_library, resolve_library_context_menu_spec,
};

mod card;
use self::card::render_virtual_grid;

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

struct LibraryContextMenuActions {
    open: LibraryPathsCallback,
    open_as_copy: LibraryPathsCallback,
    create_master: LibraryPathsCallback,
    hide: LibraryPathsCallback,
    show: LibraryPathsCallback,
}

#[cfg(test)]
mod tests;
