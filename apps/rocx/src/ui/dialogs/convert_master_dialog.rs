#![forbid(unsafe_code)]

//! Non-destructive Monolithic-to-Master document conversion prompt and split-planning modal.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::{
    ScrollableElement as _, Scrollbar, ScrollbarAxis, ScrollbarMode,
};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, Corners, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, RenderImage, ScrollStrategy, StatefulInteractiveElement as _, Styled as _,
    UniformListScrollHandle, WeakEntity, Window, canvas, div, px, relative, uniform_list,
};
use rocx_commands::{
    CommandRequest, EditorSession, MasterConversionAssessment, MasterFolderLayout, PageBlockInfo,
    PathSandbox, PlannedConversionPaths, SessionConfig, SplitStrategy, SuggestedSplit,
    assess_document_for_master_conversion_opt, build_page_block_index,
    compute_splits_for_strategy_opt, derive_master_conversion_paths,
};
use rocx_contracts::CommandId;
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_i18n::{Catalog, catalog};
use rocx_io::FormatId;
use rocx_layout::DocumentLayout;
use rocx_paint_ir::paint_single_page_layout;
use rocx_paint_ir::painter::PaintOptions;
use rocx_render::{FontRegistryGlyphProvider, TileRequest, rasterize_page_tile};
use rocx_store::{
    MAX_MASTER_SUBDOCS, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, package_has_subdocs,
    project_final_paragraph_text,
};
use serde_json::json;

use crate::profile::{DesktopSettings, ProfileError, ProfilePaths};
use crate::state::{ActiveDialog, DocumentWindowState};
use crate::tile_cache::rgba_tile_into_render_image;
use crate::ui::AppWorkspaceView;
use crate::ui::slot_widgets::lucide_15_icon;

use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, close_active_modal, error_banner, fmt_key, info_banner,
    input_adjacent_button, input_control, input_control_full_width, option_pill,
    render_checkbox_line, render_dropdown_index_selector, render_radio_selector,
    run_on_workspace_window, section_heading,
};

pub(super) const CONVERT_MASTER_PROMPT_WIDTH_PX: f32 = 500.0;
pub(super) const CONVERT_MASTER_PROMPT_HEIGHT_PX: f32 = 340.0;
pub(super) const CONVERT_MASTER_DIALOG_WIDTH_PX: f32 = 900.0;
pub(super) const CONVERT_MASTER_DIALOG_HEIGHT_PX: f32 = 680.0;

const DEFAULT_FIXED_INTERVAL_PAGES: usize = 15;
const MAX_FIXED_INTERVAL_PAGES: usize = 500;
const MAX_THUMBNAIL_CACHE_ENTRIES: usize = 32;
const THUMB_RASTER_MAX_W_PX: u32 = 148;
const THUMB_RASTER_MAX_H_PX: u32 = 192;
const GRID_COLUMNS: usize = 3;
const GRID_ROW_HEIGHT_PX: f32 = 166.0;
const BOUNDARY_ROW_HEIGHT_PX: f32 = 72.0;
const LARGE_DOC_BOUNDARY_DEFAULT_THRESHOLD: usize = 64;
const TITLE_LOOKAHEAD_BLOCKS: usize = 5;
const MAX_BLOCK_TITLE_CHARS: usize = 80;
const DEFAULT_ALL_SUBFOLDER: &str = "master_document";
const DEFAULT_SUBDOCS_SUBFOLDER: &str = "subdocuments";

/// Preview display mode in [`ActiveDialog::ConvertToMasterDocument`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PreviewViewMode {
    /// Shows only split boundary previews (default for documents over 64 pages).
    SplitBoundaries,
    /// Shows a virtualized grid of all document pages for visual split toggling.
    #[default]
    AllPages,
}

/// Modal state backing [`ActiveDialog::ConvertToMasterPrompt`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConvertToMasterPromptDialogState {
    pub page_count: usize,
    pub chapter_count: usize,
    pub has_toc_or_index: bool,
    pub dont_ask_again: bool,
}

impl ConvertToMasterPromptDialogState {
    /// Builds prompt state from a [`MasterConversionAssessment`].
    #[must_use]
    pub fn from_assessment(assessment: &MasterConversionAssessment) -> Self {
        Self {
            page_count: assessment.page_count,
            chapter_count: assessment.suggested_splits.len(),
            has_toc_or_index: assessment.has_toc || assessment.has_index,
            dont_ask_again: false,
        }
    }

    /// Formats the localized prompt explanation message with page and chapter metrics.
    #[must_use]
    pub fn message(&self, cat: &Catalog) -> String {
        let key = if self.has_toc_or_index {
            "dialogs.convertMasterPrompt.messageWithTocIndex"
        } else {
            "dialogs.convertMasterPrompt.message"
        };
        let pages = self.page_count.to_string();
        let chapters = self.chapter_count.to_string();
        fmt_key(cat, key, &[("pages", &pages), ("chapters", &chapters)])
    }

    /// Persists `suppress_master_doc_conversion_prompt = true` when `dont_ask_again` is checked.
    pub fn persist_suppression_if_checked(
        &self,
        settings: &mut DesktopSettings,
        profile: &ProfilePaths,
    ) -> Result<(), ProfileError> {
        if !self.dont_ask_again {
            return Ok(());
        }
        settings.suppress_master_doc_conversion_prompt = true;
        settings.save(&profile.settings_path())
    }
}

mod parts;

mod split_list_box;
pub(super) use self::split_list_box::{
    build_convert_master_dialog, build_convert_master_prompt_dialog,
};
use self::split_list_box::{
    count_movable_body_blocks, default_master_filename, default_target_dir_string,
    extract_block_title, paths_refer_to_same_file,
};
pub use self::split_list_box::{
    evaluate_master_conversion_offer, execute_master_conversion_snapshot, is_template_document,
    rasterize_master_preview_thumbnail,
};

mod boundary;
use self::boundary::build_right_preview_pane;

mod convert;
pub(super) use self::convert::apply_convert_master_text_edit;
use self::convert::{build_convert_master_footer, build_output_panel};

/// Bounded LRU cache for dialog-owned `RenderImage` page thumbnails.
#[derive(Debug, Clone)]
pub struct PageThumbnailCache {
    capacity: usize,
    pub generation: u64,
    entries: HashMap<usize, Arc<RenderImage>>,
    order: VecDeque<usize>,
    in_flight: HashSet<usize>,
    failed: HashSet<usize>,
}

impl Default for PageThumbnailCache {
    fn default() -> Self {
        Self::with_capacity(MAX_THUMBNAIL_CACHE_ENTRIES)
    }
}

impl PageThumbnailCache {
    /// Creates an empty cache capped at `capacity` decoded textures.
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            generation: 0,
            entries: HashMap::new(),
            order: VecDeque::new(),
            in_flight: HashSet::new(),
            failed: HashSet::new(),
        }
    }

    /// Returns the number of cached thumbnail images.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when no thumbnails are cached.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns a cloned texture handle without mutating LRU order.
    #[must_use]
    pub fn peek(&self, page_index: usize) -> Option<Arc<RenderImage>> {
        self.entries.get(&page_index).cloned()
    }

    /// Returns `true` when `page_index` is cached, failed, or currently rasterizing.
    #[must_use]
    pub fn is_known_or_in_flight(&self, page_index: usize) -> bool {
        self.entries.contains_key(&page_index)
            || self.in_flight.contains(&page_index)
            || self.failed.contains(&page_index)
    }

    /// Marks `page_index` as in-flight if not already cached, failed, or in-flight.
    pub fn mark_in_flight(&mut self, page_index: usize) -> bool {
        if self.is_known_or_in_flight(page_index) {
            return false;
        }
        self.in_flight.insert(page_index);
        true
    }

    /// Touches `page_index` as most-recently-used and returns its image if present.
    pub fn get_and_touch(&mut self, page_index: usize) -> Option<Arc<RenderImage>> {
        let img = self.entries.get(&page_index).cloned()?;
        self.touch_order(page_index);
        Some(img)
    }

    /// Inserts a rasterization outcome, routing replaced or evicted images into `drops`.
    pub fn insert(
        &mut self,
        page_index: usize,
        image: Option<Arc<RenderImage>>,
        drops: &mut Vec<Arc<RenderImage>>,
    ) {
        self.in_flight.remove(&page_index);
        let Some(img) = image else {
            self.failed.insert(page_index);
            return;
        };
        self.failed.remove(&page_index);
        if let Some(prev) = self.entries.insert(page_index, img) {
            drops.push(prev);
            self.touch_order(page_index);
            return;
        }
        while self.entries.len() > self.capacity {
            let Some(victim) = self.order.pop_front() else {
                break;
            };
            if let Some(evicted) = self.entries.remove(&victim) {
                drops.push(evicted);
            }
        }
        self.order.push_back(page_index);
    }

    /// Clears all cached textures into `drops` and bumps `generation`.
    pub fn clear(&mut self, drops: &mut Vec<Arc<RenderImage>>) {
        self.generation = self.generation.wrapping_add(1);
        for (_, img) in self.entries.drain() {
            drops.push(img);
        }
        self.order.clear();
        self.in_flight.clear();
        self.failed.clear();
    }

    fn touch_order(&mut self, page_index: usize) {
        if let Some(pos) = self.order.iter().position(|&p| p == page_index) {
            self.order.remove(pos);
        }
        self.order.push_back(page_index);
    }
}

/// Live state backing [`ActiveDialog::ConvertToMasterDocument`].
#[derive(Clone)]
pub struct ConvertToMasterDialogState {
    pub pkg: Arc<OoxmlPackage>,
    pub layout: Option<Arc<DocumentLayout>>,
    pub fonts: Arc<FontRegistry>,
    pub source_path: Option<PathBuf>,
    pub is_already_master: bool,
    pub dark_canvas: bool,
    pub movable_len: usize,
    pub page_count: usize,
    pub page_infos: Vec<PageBlockInfo>,
    pub assessment: MasterConversionAssessment,
    pub strategy: SplitStrategy,
    pub fixed_interval_pages: usize,
    pub fixed_interval_text: String,
    pub splits: Vec<SuggestedSplit>,
    pub selected_split_index: Option<usize>,
    pub keep_preamble: bool,
    pub view_mode: PreviewViewMode,
    pub go_to_page_text: String,
    pub target_dir: String,
    pub master_filename: String,
    pub prefix: String,
    pub folder_layout: MasterFolderLayout,
    pub subfolder_name: String,
    pub open_after_create: bool,
    pub overwrite_existing: bool,
    pub planned_paths: Result<PlannedConversionPaths, String>,
    pub is_converting: bool,
    pub validation_error: Option<String>,
    pub thumbnails: PageThumbnailCache,
    pub grid_scroll_handle: UniformListScrollHandle,
    pub boundary_scroll_handle: UniformListScrollHandle,
    pub visible_grid_rows: Rc<RefCell<Option<std::ops::Range<usize>>>>,
    pub visible_boundary_rows: Rc<RefCell<Option<std::ops::Range<usize>>>>,
}

impl Default for ConvertToMasterDialogState {
    fn default() -> Self {
        let pkg = Arc::new(OoxmlPackage::new_blank());
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        Self::from_parts(pkg, None, fonts, None, false, false)
    }
}

impl AppWorkspaceView {
    /// Schedules async rasterization for visible and boundary thumbnails in `ConvertToMasterDocument`.
    pub(crate) fn schedule_convert_master_thumbnails(&mut self, cx: &mut Context<Self>) {
        let Some(layout) = self.dialog_host.convert_master.layout.clone() else {
            return;
        };
        let generation = self.dialog_host.convert_master.thumbnails.generation;
        let wanted = self.dialog_host.convert_master.wanted_thumbnail_pages();
        let mut to_spawn = Vec::new();
        for page_index in wanted {
            if self
                .dialog_host
                .convert_master
                .thumbnails
                .mark_in_flight(page_index)
            {
                to_spawn.push(page_index);
            }
        }
        if to_spawn.is_empty() {
            return;
        }

        let pkg = Arc::clone(&self.dialog_host.convert_master.pkg);
        let fonts = Arc::clone(&self.dialog_host.convert_master.fonts);
        let dark_canvas = self.dialog_host.convert_master.dark_canvas;

        for page_index in to_spawn {
            let pkg_bg = Arc::clone(&pkg);
            let layout_bg = Arc::clone(&layout);
            let fonts_bg = Arc::clone(&fonts);
            cx.spawn(async move |weak, cx| {
                let rendered = cx
                    .background_executor()
                    .spawn(async move {
                        rasterize_master_preview_thumbnail(
                            &pkg_bg,
                            &layout_bg,
                            &fonts_bg,
                            page_index,
                            dark_canvas,
                        )
                    })
                    .await;
                let _ = weak.update(cx, |view, cx| {
                    let is_current = view.state.chrome.active_dialog
                        == ActiveDialog::ConvertToMasterDocument
                        && view.dialog_host.convert_master.thumbnails.generation == generation;
                    if is_current {
                        view.dialog_host.convert_master.thumbnails.insert(
                            page_index,
                            rendered,
                            &mut view.dialog_host.pending_gpu_drops,
                        );
                        cx.notify();
                    } else if let Some(stale) = rendered {
                        view.dialog_host.pending_gpu_drops.push(stale);
                    }
                });
            })
            .detach();
        }
    }

    /// Runs Master Document conversion on the background executor without blocking the UI thread.
    pub(crate) fn start_convert_to_master_execution(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.dialog_host.convert_master.is_converting {
            return;
        }
        let cat = catalog(self.state.session.locale());
        let planned = match self.dialog_host.convert_master.validate(cat) {
            Ok(p) => p,
            Err(err) => {
                self.dialog_host.convert_master.validation_error = Some(err);
                cx.notify();
                return;
            }
        };

        self.dialog_host.convert_master.is_converting = true;
        self.dialog_host.convert_master.validation_error = None;
        cx.notify();

        let pkg = (*self.dialog_host.convert_master.pkg).clone();
        let source_path = self.dialog_host.convert_master.source_path.clone();
        let fonts = Arc::clone(&self.dialog_host.convert_master.fonts);
        let sandbox = self.state.session.sandbox().clone();
        let params = self.dialog_host.convert_master.to_command_params();
        let open_after = self.dialog_host.convert_master.open_after_create;
        let expected_master = planned.master_path;
        let _dialog_win_handle = window.window_handle();

        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    execute_master_conversion_snapshot(&pkg, source_path, fonts, sandbox, params)
                })
                .await;

            let _ = weak.update(cx, |view, cx| {
                view.dialog_host.convert_master.is_converting = false;
                match result {
                    Ok((master_path, subdoc_count)) => {
                        let summary = fmt_key(
                            catalog(view.state.session.locale()),
                            "dialogs.convertMaster.createdSummary",
                            &[("count", &subdoc_count.to_string())],
                        );
                        let target_path = if master_path.as_os_str().is_empty() {
                            expected_master
                        } else {
                            master_path
                        };
                        view.dialog_host.release_convert_master_previews();
                        view.state.chrome.active_dialog = ActiveDialog::None;
                        view.state.chrome.set_status_banner(
                            crate::state::StatusBannerKind::Success,
                            summary.clone(),
                        );
                        if let Some(ws_handle) = view.dialog_host.workspace_window_handle {
                            let weak_ws = cx.entity().downgrade();
                            cx.defer(move |app| {
                                let _ = ws_handle.update(app, |_, ws_win, app| {
                                    let _ = weak_ws.update(app, |ws, ws_cx| {
                                        ws.sync_active_dialog_to_window(ws_win, ws_cx);
                                        if open_after {
                                            ws.open_document_path(target_path, ws_win, ws_cx);
                                            if ws.state.chrome.last_status_banner.is_none() {
                                                ws.state.chrome.set_status_banner(
                                                    crate::state::StatusBannerKind::Success,
                                                    summary,
                                                );
                                            }
                                        }
                                        ws_cx.notify();
                                    });
                                });
                            });
                        } else {
                            cx.notify();
                        }
                    }
                    Err(err) => {
                        view.dialog_host.convert_master.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    /// Opens the native OS folder picker for the Target Folder field in `ConvertToMasterDocument`.
    pub(crate) fn open_native_folder_dialog_for_convert_master(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let cat = catalog(self.state.session.locale());
        let title = cat.translate("dialogs.convertMaster.targetFolder");
        let cur_dir = self.dialog_host.convert_master.target_dir.trim();
        let initial_dir = if !cur_dir.is_empty() && Path::new(cur_dir).is_dir() {
            Some(PathBuf::from(cur_dir))
        } else {
            self.dialog_host
                .convert_master
                .source_path
                .as_deref()
                .and_then(Path::parent)
                .map(Path::to_path_buf)
        };
        let mut dialog = rfd::AsyncFileDialog::new()
            .set_title(&title)
            .set_parent(window);
        if let Some(dir) = initial_dir.as_deref().filter(|p| p.is_dir()) {
            dialog = dialog.set_directory(dir);
        }
        let fut = dialog.pick_folder();
        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let picked = fut.await;
            cx.update(|app| {
                if let Some(view_entity) = weak.upgrade() {
                    view_entity.update(app, |view, _| {
                        view.async_file_dialog_active = false;
                    });
                }
                if let Some(path) = picked.map(|h| h.path().to_path_buf()) {
                    let _ = win_handle.update(app, |_, window, app| {
                        if let Some(view_entity) = weak.upgrade() {
                            view_entity.update(app, |view, cx| {
                                let dir_str = path.to_string_lossy().into_owned();
                                view.dialog_host.convert_master.target_dir = dir_str.clone();
                                view.dialog_host.convert_master.validation_error = None;
                                view.dialog_host.convert_master.refresh_derived_paths();
                                view.dialog_host.set_input_text(
                                    "convert_master.target_dir",
                                    &dir_str,
                                    window,
                                    cx,
                                );
                                cx.notify();
                            });
                        }
                    });
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests;
