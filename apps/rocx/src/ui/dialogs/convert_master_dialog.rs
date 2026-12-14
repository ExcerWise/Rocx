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
use gpui_kit::component::scroll::{ScrollableElement as _, Scrollbar, ScrollbarAxis, ScrollbarMode};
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
    MAX_MASTER_SUBDOCS, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage,
    package_has_subdocs, project_final_paragraph_text,
};
use serde_json::json;

use crate::profile::{DesktopSettings, ProfileError, ProfilePaths};
use crate::state::{ActiveDialog, DocumentWindowState};
use crate::tile_cache::rgba_tile_into_render_image;
use crate::ui::AppWorkspaceView;
use crate::ui::slot_widgets::lucide_15_icon;

use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, close_active_modal, error_banner, fmt_key, info_banner,
    input_control, input_control_full_width, option_pill, render_checkbox_line,
    render_dropdown_index_selector, render_radio_selector, run_on_workspace_window,
    section_heading,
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

/// Returns `true` when `session` represents a `.dotx`/`.dotm` template document.
#[must_use]
pub fn is_template_document(session: &EditorSession) -> bool {
    if session.package().package_kind().is_template()
        || matches!(
            session.lifecycle().opened_format,
            FormatId::Dotx | FormatId::Dotm
        )
    {
        return true;
    }
    session
        .lifecycle()
        .source_path
        .as_deref()
        .and_then(|p| p.extension())
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("dotx") || ext.eq_ignore_ascii_case("dotm"))
}

/// Evaluates whether the loaded non-template document should trigger the Master Document offer.
///
/// Each loaded [`DocumentId`](rocx_contracts::DocumentId) is evaluated at most once.
#[must_use]
pub fn evaluate_master_conversion_offer(
    state: &mut DocumentWindowState,
) -> Option<MasterConversionAssessment> {
    if state.chrome.start_screen.visible
        || state.chrome.active_dialog != ActiveDialog::None
        || state.session.lifecycle().source_path.is_none()
        || is_template_document(&state.session)
    {
        return None;
    }

    let doc_id = state.session.document_id().clone();
    if state.last_master_offer_evaluated_doc_id.as_ref() == Some(&doc_id) {
        return None;
    }
    state.last_master_offer_evaluated_doc_id = Some(doc_id);

    if !state
        .chrome
        .feature_visibility
        .is_enabled(crate::feature_groups::FeatureGroup::LargeDocuments)
        || state.settings.suppress_master_doc_conversion_prompt
    {
        return None;
    }

    let assessment = assess_document_for_master_conversion_opt(
        state.session.package(),
        state.session.cached_layout().map(Arc::as_ref),
    );
    assessment.should_offer.then_some(assessment)
}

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

impl ConvertToMasterDialogState {
    /// Initializes conversion dialog state from a read-only snapshot of `session`.
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let pkg = Arc::new(session.package().clone());
        let layout = session.cached_layout().cloned();
        let fonts = Arc::clone(session.fonts_arc());
        let source_path = session.lifecycle().source_path.clone();
        let is_already_master = package_has_subdocs(session.package()) || session.is_master_expanded();
        let dark_canvas = session.dark_canvas();
        Self::from_parts(pkg, layout, fonts, source_path, is_already_master, dark_canvas)
    }

    /// Initializes conversion dialog state from explicit package, layout, and font snapshots.
    #[must_use]
    pub fn from_parts(
        pkg: Arc<OoxmlPackage>,
        layout: Option<Arc<DocumentLayout>>,
        fonts: Arc<FontRegistry>,
        source_path: Option<PathBuf>,
        is_already_master: bool,
        dark_canvas: bool,
    ) -> Self {
        let movable_len = count_movable_body_blocks(&pkg);
        let page_infos = layout
            .as_deref()
            .map(|l| build_page_block_index(&pkg, l))
            .unwrap_or_default();
        let assessment = assess_document_for_master_conversion_opt(&pkg, layout.as_deref());
        let page_count = layout
            .as_ref()
            .map_or(assessment.page_count, |l| l.pages.len())
            .max(1);
        let strategy = assessment.recommended_strategy;
        let fixed_interval_pages = match strategy {
            SplitStrategy::PageInterval(n) => n.clamp(1, MAX_FIXED_INTERVAL_PAGES),
            _ => DEFAULT_FIXED_INTERVAL_PAGES,
        };
        let splits = assessment.suggested_splits.clone();
        let selected_split_index = (!splits.is_empty()).then_some(0);
        let view_mode = if page_count > LARGE_DOC_BOUNDARY_DEFAULT_THRESHOLD {
            PreviewViewMode::SplitBoundaries
        } else {
            PreviewViewMode::AllPages
        };
        let target_dir = default_target_dir_string(source_path.as_deref());
        let master_filename = default_master_filename(source_path.as_deref());

        let mut state = Self {
            pkg,
            layout,
            fonts,
            source_path,
            is_already_master,
            dark_canvas,
            movable_len,
            page_count,
            page_infos,
            assessment: assessment.clone(),
            strategy,
            fixed_interval_pages,
            fixed_interval_text: fixed_interval_pages.to_string(),
            splits,
            selected_split_index,
            keep_preamble: assessment.keep_preamble_default,
            view_mode,
            go_to_page_text: "1".to_owned(),
            target_dir,
            master_filename,
            prefix: String::new(),
            folder_layout: MasterFolderLayout::SubdocsInSubfolder,
            subfolder_name: DEFAULT_SUBDOCS_SUBFOLDER.to_owned(),
            open_after_create: true,
            overwrite_existing: false,
            planned_paths: Err(String::new()),
            is_converting: false,
            validation_error: None,
            thumbnails: PageThumbnailCache::default(),
            grid_scroll_handle: UniformListScrollHandle::new(),
            boundary_scroll_handle: UniformListScrollHandle::new(),
            visible_grid_rows: Rc::new(RefCell::new(None)),
            visible_boundary_rows: Rc::new(RefCell::new(None)),
        };
        state.refresh_derived_paths();
        state
    }

    /// Switches split strategy and recomputes split segments when not `Custom`.
    pub fn select_strategy(&mut self, strategy: SplitStrategy) {
        self.strategy = strategy;
        if let SplitStrategy::PageInterval(n) = strategy {
            let clamped = n.clamp(1, MAX_FIXED_INTERVAL_PAGES);
            self.fixed_interval_pages = clamped;
            self.fixed_interval_text = clamped.to_string();
        }
        if strategy != SplitStrategy::Custom {
            self.splits = compute_splits_for_strategy_opt(
                &self.pkg,
                self.layout.as_deref(),
                strategy,
            );
            self.selected_split_index = (!self.splits.is_empty()).then_some(0);
        }
        self.validation_error = None;
        self.refresh_derived_paths();
    }

    /// Updates fixed page interval `N` and recomputes splits under `PageInterval(N)`.
    pub fn set_fixed_interval_pages(&mut self, pages: usize) {
        let clamped = pages.clamp(1, MAX_FIXED_INTERVAL_PAGES);
        self.fixed_interval_pages = clamped;
        self.fixed_interval_text = clamped.to_string();
        self.select_strategy(SplitStrategy::PageInterval(clamped));
    }

    /// Restores the initial recommended splits, strategy, and preamble toggle.
    pub fn reset_to_suggested(&mut self) {
        self.strategy = self.assessment.recommended_strategy;
        self.fixed_interval_pages = match self.strategy {
            SplitStrategy::PageInterval(n) => n.clamp(1, MAX_FIXED_INTERVAL_PAGES),
            _ => DEFAULT_FIXED_INTERVAL_PAGES,
        };
        self.fixed_interval_text = self.fixed_interval_pages.to_string();
        self.splits = self.assessment.suggested_splits.clone();
        self.keep_preamble = self.assessment.keep_preamble_default;
        self.selected_split_index = (!self.splits.is_empty()).then_some(0);
        self.validation_error = None;
        self.refresh_derived_paths();
    }

    /// Updates `keep_preamble` without altering splits.
    pub fn set_keep_preamble(&mut self, keep: bool) {
        self.keep_preamble = keep;
        self.validation_error = None;
    }

    /// Updates `folder_layout` and keeps default subfolder names aligned when uncustomized.
    pub fn set_folder_layout(&mut self, layout: MasterFolderLayout) {
        self.folder_layout = layout;
        let trimmed = self.subfolder_name.trim();
        if layout == MasterFolderLayout::AllInSubfolder
            && (trimmed.is_empty() || trimmed == DEFAULT_SUBDOCS_SUBFOLDER)
        {
            self.subfolder_name = DEFAULT_ALL_SUBFOLDER.to_owned();
        } else if layout == MasterFolderLayout::SubdocsInSubfolder
            && (trimmed.is_empty() || trimmed == DEFAULT_ALL_SUBFOLDER)
        {
            self.subfolder_name = DEFAULT_SUBDOCS_SUBFOLDER.to_owned();
        }
        self.validation_error = None;
        self.refresh_derived_paths();
    }

    /// Recomputes live subdocument filenames and output directory paths.
    pub fn refresh_derived_paths(&mut self) {
        if self.target_dir.trim().is_empty() || self.splits.is_empty() {
            self.planned_paths = Err(String::new());
            return;
        }
        let headings: Vec<String> = self
            .splits
            .iter()
            .map(|s| s.heading_title.clone())
            .collect();
        self.planned_paths = derive_master_conversion_paths(
            Path::new(self.target_dir.trim()),
            self.folder_layout,
            self.subfolder_name.trim(),
            self.prefix.trim(),
            self.master_filename.trim(),
            &headings,
        )
        .map_err(|e| e.to_string());
    }

    /// Returns `true` when split `split_idx` can shift by `delta_pages` (`-1` or `+1`) to a valid non-continuation page.
    #[must_use]
    pub fn can_shift_split(&self, split_idx: usize, delta_pages: isize) -> bool {
        self.find_shift_target_page(split_idx, delta_pages).is_some()
    }

    /// Shifts split `split_idx` backward (`delta_pages < 0`) or forward (`delta_pages > 0`) to the nearest non-continuation page.
    pub fn shift_split_by_pages(&mut self, split_idx: usize, delta_pages: isize) -> bool {
        let Some(target_page) = self.find_shift_target_page(split_idx, delta_pages) else {
            return false;
        };
        let Some(info) = self.page_infos.get(target_page) else {
            return false;
        };
        let Some(block_idx) = info.first_new_block_idx else {
            return false;
        };
        let title = info
            .heading_title
            .clone()
            .unwrap_or_else(|| extract_block_title(&self.pkg, block_idx, split_idx + 1));
        let level = info.heading_level;
        if let Some(split) = self.splits.get_mut(split_idx) {
            split.start_block_idx = block_idx;
            split.page_index = target_page;
            split.heading_title = title;
            split.heading_level = level;
        }
        self.strategy = SplitStrategy::Custom;
        self.selected_split_index = Some(split_idx);
        self.validation_error = None;
        self.refresh_derived_paths();
        true
    }

    /// Removes split `split_idx` and adjusts selection.
    pub fn remove_split(&mut self, split_idx: usize) {
        if split_idx >= self.splits.len() {
            return;
        }
        self.splits.remove(split_idx);
        self.strategy = SplitStrategy::Custom;
        self.selected_split_index = if self.splits.is_empty() {
            None
        } else {
            Some(split_idx.min(self.splits.len() - 1))
        };
        self.validation_error = None;
        self.refresh_derived_paths();
    }

    /// Toggles a split boundary at zero-based `page_index`.
    ///
    /// Returns `Ok(true)` when added, `Ok(false)` when removed, or `Err` on continuation pages / 64-subdoc cap.
    pub fn toggle_split_at_page(
        &mut self,
        page_index: usize,
        cat: &Catalog,
    ) -> Result<bool, String> {
        let Some(info) = self.page_infos.get(page_index) else {
            return Err(cat.translate("dialogs.convertMaster.continuationPageHint"));
        };
        if info.is_continuation_only {
            let msg = cat.translate("dialogs.convertMaster.continuationPageHint");
            self.validation_error = Some(msg.clone());
            return Err(msg);
        }
        let Some(block_idx) = info.first_new_block_idx else {
            let msg = cat.translate("dialogs.convertMaster.continuationPageHint");
            self.validation_error = Some(msg.clone());
            return Err(msg);
        };

        if let Some(existing_idx) = self
            .splits
            .iter()
            .position(|s| s.start_block_idx == block_idx || s.page_index == page_index)
        {
            self.remove_split(existing_idx);
            return Ok(false);
        }

        if self.splits.len() >= MAX_MASTER_SUBDOCS {
            let max_str = MAX_MASTER_SUBDOCS.to_string();
            let msg = fmt_key(
                cat,
                "dialogs.convertMaster.errorMaxSubdocs",
                &[("max", &max_str)],
            );
            self.validation_error = Some(msg.clone());
            return Err(msg);
        }

        let insert_pos = self
            .splits
            .partition_point(|s| s.start_block_idx < block_idx);
        let heading_title = info
            .heading_title
            .clone()
            .unwrap_or_else(|| extract_block_title(&self.pkg, block_idx, insert_pos + 1));
        self.splits.insert(
            insert_pos,
            SuggestedSplit {
                start_block_idx: block_idx,
                page_index,
                heading_title,
                heading_level: info.heading_level,
            },
        );
        self.strategy = SplitStrategy::Custom;
        self.selected_split_index = Some(insert_pos);
        self.validation_error = None;
        self.refresh_derived_paths();
        Ok(true)
    }

    /// Returns the split index whose `page_index` matches `page_index`, if any.
    #[must_use]
    pub fn split_index_for_page(&self, page_index: usize) -> Option<usize> {
        self.splits.iter().position(|s| s.page_index == page_index)
    }

    /// Returns 1-based `(start_page, end_page, page_count)` for subdocument `split_idx`.
    #[must_use]
    pub fn subdoc_page_range(&self, split_idx: usize) -> (usize, usize, usize) {
        let Some(split) = self.splits.get(split_idx) else {
            return (1, 1, 1);
        };
        let start_page = (split.page_index + 1).min(self.page_count);
        let end_page = if let Some(next_split) = self.splits.get(split_idx + 1) {
            let next_start = (next_split.page_index + 1).min(self.page_count);
            if next_start > start_page {
                next_start - 1
            } else {
                start_page
            }
        } else {
            self.page_count.max(start_page)
        };
        let count = end_page.saturating_sub(start_page) + 1;
        (start_page, end_page, count)
    }

    /// Returns 1-based `(start_page, end_page, page_count)` for the front matter row when preamble exists.
    #[must_use]
    pub fn front_matter_page_range(&self) -> Option<(usize, usize, usize)> {
        if !self.keep_preamble {
            return None;
        }
        let first = self.splits.first()?;
        if first.start_block_idx == 0 {
            return None;
        }
        let end_page = first.page_index.max(1).min(self.page_count);
        Some((1, end_page, end_page))
    }

    /// Returns `(prev_page_index_opt, start_page_index)` for the currently selected split boundary.
    #[must_use]
    pub fn selected_boundary_pages(&self) -> Option<(Option<usize>, usize)> {
        let idx = self.selected_split_index?;
        let split = self.splits.get(idx)?;
        let prev = (split.page_index > 0).then_some(split.page_index - 1);
        Some((prev, split.page_index))
    }

    /// Returns prioritized page indices requiring thumbnail rasterization.
    #[must_use]
    pub fn wanted_thumbnail_pages(&self) -> Vec<usize> {
        let Some(layout) = self.layout.as_ref() else {
            return Vec::new();
        };
        let total = layout.pages.len();
        if total == 0 {
            return Vec::new();
        }
        let mut wanted = Vec::new();
        let mut push_unique = |p: usize| {
            if p < total && !wanted.contains(&p) {
                wanted.push(p);
            }
        };

        if let Some((prev_opt, start_p)) = self.selected_boundary_pages() {
            if let Some(prev_p) = prev_opt {
                push_unique(prev_p);
            }
            push_unique(start_p);
        }

        match self.view_mode {
            PreviewViewMode::AllPages => {
                let row_range = self
                    .visible_grid_rows
                    .borrow()
                    .clone()
                    .unwrap_or(0..3.min(total.div_ceil(GRID_COLUMNS)));
                let start_row = row_range.start;
                let end_row = row_range.end.saturating_add(1);
                for row in start_row..end_row {
                    for col in 0..GRID_COLUMNS {
                        let page = row * GRID_COLUMNS + col;
                        if page < total {
                            push_unique(page);
                        }
                    }
                }
            }
            PreviewViewMode::SplitBoundaries => {
                let row_range = self
                    .visible_boundary_rows
                    .borrow()
                    .clone()
                    .unwrap_or(0..6.min(self.splits.len()));
                let end_row = row_range.end.saturating_add(1).min(self.splits.len());
                for idx in row_range.start..end_row {
                    if let Some(split) = self.splits.get(idx) {
                        if split.page_index > 0 {
                            push_unique(split.page_index - 1);
                        }
                        push_unique(split.page_index);
                    }
                }
            }
        }
        wanted
    }

    /// Validates conversion settings, target paths, source-file collision, and overwrite rules.
    pub fn validate(&self, cat: &Catalog) -> Result<PlannedConversionPaths, String> {
        if self.is_already_master {
            return Err(cat.translate("dialogs.convertMaster.errorAlreadyMaster"));
        }
        if self.splits.is_empty() {
            return Err(cat.translate("dialogs.convertMaster.errorNoSplits"));
        }
        if self.splits.len() > MAX_MASTER_SUBDOCS {
            let max_str = MAX_MASTER_SUBDOCS.to_string();
            return Err(fmt_key(
                cat,
                "dialogs.convertMaster.errorMaxSubdocs",
                &[("max", &max_str)],
            ));
        }
        if self.target_dir.trim().is_empty() {
            return Err(cat.translate("dialogs.convertMaster.errorFolderRequired"));
        }

        let headings: Vec<String> = self
            .splits
            .iter()
            .map(|s| s.heading_title.clone())
            .collect();
        let planned = derive_master_conversion_paths(
            Path::new(self.target_dir.trim()),
            self.folder_layout,
            self.subfolder_name.trim(),
            self.prefix.trim(),
            self.master_filename.trim(),
            &headings,
        )
        .map_err(|e| e.to_string())?;

        if let Some(source_path) = self.source_path.as_deref() {
            let collides = std::iter::once(planned.master_path.as_path())
                .chain(planned.subdocs.iter().map(|s| s.full_path.as_path()))
                .any(|candidate| paths_refer_to_same_file(source_path, candidate));
            if collides {
                return Err(cat.translate("dialogs.convertMaster.errorOriginalCollision"));
            }
        }

        if !self.overwrite_existing {
            let exists_any = planned.master_path.exists()
                || planned.subdocs.iter().any(|s| s.full_path.exists());
            if exists_any {
                return Err(cat.translate("dialogs.convertMaster.errorExists"));
            }
        }

        Ok(planned)
    }

    /// Builds JSON parameters for the `master.convertToMaster` engine command.
    #[must_use]
    pub fn to_command_params(&self) -> serde_json::Value {
        let layout_str = match self.folder_layout {
            MasterFolderLayout::SameFolder => "sameFolder",
            MasterFolderLayout::AllInSubfolder => "allInSubfolder",
            MasterFolderLayout::SubdocsInSubfolder => "subdocsInSubfolder",
        };
        let split_blocks: Vec<usize> = self.splits.iter().map(|s| s.start_block_idx).collect();
        json!({
            "targetDir": self.target_dir.trim(),
            "folderLayout": layout_str,
            "subfolderName": self.subfolder_name.trim(),
            "masterFilename": self.master_filename.trim(),
            "prefix": self.prefix.trim(),
            "splitStartBlocks": split_blocks,
            "keepPreambleInMaster": self.keep_preamble,
            "overwriteExisting": self.overwrite_existing,
        })
    }

    /// Drops all cached thumbnail textures into `drops`.
    pub fn clear_thumbnails(&mut self, drops: &mut Vec<Arc<RenderImage>>) {
        self.thumbnails.clear(drops);
    }

    fn find_shift_target_page(&self, split_idx: usize, delta_pages: isize) -> Option<usize> {
        if delta_pages == 0 || self.page_infos.is_empty() {
            return None;
        }
        let split = self.splits.get(split_idx)?;
        let min_block = split_idx
            .checked_sub(1)
            .and_then(|prev| self.splits.get(prev))
            .map(|s| s.start_block_idx);
        let max_block = self.splits.get(split_idx + 1).map(|s| s.start_block_idx);

        let cur = split.page_index;
        let is_valid_page = |p: usize| -> bool {
            let Some(info) = self.page_infos.get(p) else {
                return false;
            };
            if info.is_continuation_only {
                return false;
            }
            let Some(b_idx) = info.first_new_block_idx else {
                return false;
            };
            if min_block.is_some_and(|min_b| b_idx <= min_b) {
                return false;
            }
            if max_block.is_some_and(|max_b| b_idx >= max_b) {
                return false;
            }
            true
        };

        if delta_pages < 0 {
            let start = cur.checked_sub(1)?;
            (0..=start).rev().find(|&p| is_valid_page(p))
        } else {
            let start = cur.saturating_add(1);
            (start..self.page_infos.len()).find(|&p| is_valid_page(p))
        }
    }
}

fn count_movable_body_blocks(pkg: &OoxmlPackage) -> usize {
    let Some(body) = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
    else {
        return 0;
    };
    body.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .take_while(|e| !e.is_wml("sectPr"))
        .count()
}

fn extract_block_title(pkg: &OoxmlPackage, start_block_idx: usize, fallback_num: usize) -> String {
    let Some(body) = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
    else {
        return format!("Section {fallback_num}");
    };
    let blocks: Vec<&OoxmlElement> = body
        .children
        .iter()
        .filter_map(|n| n.as_element().map(Arc::as_ref))
        .take_while(|e| !e.is_wml("sectPr"))
        .collect();
    let end = (start_block_idx + TITLE_LOOKAHEAD_BLOCKS).min(blocks.len());
    for block in blocks.get(start_block_idx..end).into_iter().flatten() {
        if let Some(txt) = first_nonempty_paragraph_text(block) {
            return txt;
        }
    }
    format!("Section {fallback_num}")
}

fn first_nonempty_paragraph_text(elem: &OoxmlElement) -> Option<String> {
    let mut stack: Vec<(&OoxmlElement, usize)> = vec![(elem, 0)];
    while let Some((cur, depth)) = stack.pop() {
        if cur.kind == NodeKind::Paragraph {
            let raw = project_final_paragraph_text(cur);
            let normalized: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
            if !normalized.is_empty() {
                if normalized.chars().count() <= MAX_BLOCK_TITLE_CHARS {
                    return Some(normalized);
                }
                let prefix: String = normalized.chars().take(MAX_BLOCK_TITLE_CHARS - 1).collect();
                return Some(format!("{}…", prefix.trim_end()));
            }
            continue;
        }
        if depth >= 32 {
            continue;
        }
        for child in cur.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push((ce, depth + 1));
            }
        }
    }
    None
}

fn default_target_dir_string(source_path: Option<&Path>) -> String {
    source_path
        .and_then(Path::parent)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn default_master_filename(source_path: Option<&Path>) -> String {
    let Some(stem) = source_path
        .and_then(Path::file_stem)
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        return "MasterDocument.docx".to_owned();
    };
    format!("{stem}_master.docx")
}

fn normalized_path_for_compare(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    if let Some(parent) = path.parent()
        && let Some(name) = path.file_name()
        && let Ok(canon_parent) = std::fs::canonicalize(parent)
    {
        return canon_parent.join(name);
    }
    path.to_path_buf()
}

fn paths_refer_to_same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    let na = normalized_path_for_compare(a);
    let nb = normalized_path_for_compare(b);
    if na == nb {
        return true;
    }
    #[cfg(windows)]
    {
        na.to_string_lossy()
            .eq_ignore_ascii_case(&nb.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Rasterizes a single page thumbnail into a dialog-owned `RenderImage` on a background thread.
#[must_use]
pub fn rasterize_master_preview_thumbnail(
    pkg: &OoxmlPackage,
    layout: &DocumentLayout,
    fonts: &FontRegistry,
    page_index: usize,
    dark_canvas: bool,
) -> Option<Arc<RenderImage>> {
    let page = layout.pages.get(page_index)?;
    let opts = PaintOptions {
        dark_canvas,
        ..PaintOptions::default()
    };
    let display_list = paint_single_page_layout(layout, page_index, pkg, fonts, &opts).ok()?;
    let w_pt = page.width_pt.max(1.0);
    let h_pt = page.height_pt.max(1.0);
    let sx = f64::from(THUMB_RASTER_MAX_W_PX) / w_pt;
    let sy = f64::from(THUMB_RASTER_MAX_H_PX) / h_pt;
    let scale = sx.min(sy).clamp(0.05, 1.5);
    let width_px = (w_pt * scale).round().clamp(16.0, 400.0) as u32;
    let height_px = (h_pt * scale).round().clamp(16.0, 560.0) as u32;
    let req = TileRequest {
        scale_factor: scale,
        origin_px: (0, 0),
        width_px,
        height_px,
    };
    let tile = rasterize_page_tile(&display_list, &req, &FontRegistryGlyphProvider(fonts)).ok()?;
    rgba_tile_into_render_image(tile).ok()
}

/// Executes non-destructive Master Document conversion against a cloned read-only `OoxmlPackage`.
pub fn execute_master_conversion_snapshot(
    pkg: &OoxmlPackage,
    source_path: Option<PathBuf>,
    fonts: Arc<FontRegistry>,
    sandbox: PathSandbox,
    params: serde_json::Value,
) -> Result<(PathBuf, usize), String> {
    let cfg = SessionConfig {
        font_registry: Some(fonts),
        discovery_mode: DiscoveryMode::BundledOnly,
        sandbox,
        ..SessionConfig::default()
    };
    let mut temp_session =
        EditorSession::from_package(pkg.clone(), source_path, cfg).map_err(|e| e.to_string())?;
    let cmd_id = CommandId::new("master.convertToMaster").map_err(|e| e.to_string())?;
    let outcome = temp_session
        .execute_command(CommandRequest::new(cmd_id, params))
        .map_err(|e| e.to_string())?;
    let master_path = outcome.data["masterPath"]
        .as_str()
        .map(PathBuf::from)
        .ok_or_else(|| "master conversion did not return `masterPath`".to_owned())?;
    let subdoc_count = outcome.data["subdocCount"].as_u64().unwrap_or(0) as usize;
    Ok((master_path, subdoc_count))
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
                        view.state.chrome.last_status_banner = Some(summary.clone());
                        if let Some(ws_handle) = view.dialog_host.workspace_window_handle {
                            let weak_ws = cx.entity().downgrade();
                            cx.defer(move |app| {
                                let _ = ws_handle.update(app, |_, ws_win, app| {
                                    let _ = weak_ws.update(app, |ws, ws_cx| {
                                        ws.sync_active_dialog_to_window(ws_win, ws_cx);
                                        if open_after {
                                            ws.open_document_path(target_path, ws_win, ws_cx);
                                            if ws.state.chrome.last_status_banner.is_none() {
                                                ws.state.chrome.last_status_banner = Some(summary);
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

/// Builds the [`ActiveDialog::ConvertToMasterPrompt`] dialog body and footer.
pub(super) fn build_convert_master_prompt_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.convert_master_prompt;
    let mut body = Vec::new();
    body.push(
        div()
            .w_full()
            .text_sm()
            .line_height(relative(1.45))
            .text_color(cx.theme().foreground)
            .child(st.message(cat))
            .into_any_element(),
    );
    body.extend(info_banner(
        Some(&cat.translate("dialogs.convertMasterPrompt.copyNote")),
        cx,
    ));

    let w_dont_ask = weak.clone();
    body.push(render_checkbox_line(
        "cm-prompt-dont-ask",
        cat.translate("dialogs.convertMasterPrompt.dontAskAgain"),
        st.dont_ask_again,
        move |checked, _, app| {
            let _ = w_dont_ask.update(app, |view, cx| {
                view.dialog_host.convert_master_prompt.dont_ask_again = *checked;
                cx.notify();
            });
        },
    ));

    let w_not_now = weak.clone();
    let w_convert = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .justify_end()
        .gap_2()
        .child(
            Button::new("cm-prompt-not-now")
                .small()
                .outline()
                .label(cat.translate("dialogs.convertMasterPrompt.notNow"))
                .on_click(move |_, window, app| {
                    let _ = w_not_now.update(app, |view, cx| {
                        let _ = view
                            .dialog_host
                            .convert_master_prompt
                            .persist_suppression_if_checked(
                                &mut view.state.settings,
                                &view.state.profile,
                            );
                        close_active_modal(view, window, cx);
                    });
                }),
        )
        .child(
            Button::new("cm-prompt-convert")
                .small()
                .primary()
                .icon(lucide_15_icon(IconName::SquareSplitVertical))
                .label(cat.translate("dialogs.convertMasterPrompt.convertButton"))
                .on_click(move |_, window, app| {
                    let _ = w_convert.update(app, |view, cx| {
                        let _ = view
                            .dialog_host
                            .convert_master_prompt
                            .persist_suppression_if_checked(
                                &mut view.state.settings,
                                &view.state.profile,
                            );
                        close_active_modal(view, window, cx);
                        run_on_workspace_window(view, cx, |ws, ws_win, ws_cx| {
                            ws.open_dialog_for_kind(
                                ActiveDialog::ConvertToMasterDocument,
                                ws_win,
                                ws_cx,
                            );
                        });
                    });
                }),
        )
        .into_any_element();

    (body, footer)
}

/// Builds the [`ActiveDialog::ConvertToMasterDocument`] dialog body and footer.
pub(super) fn build_convert_master_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.convert_master;
    let host = &ws.dialog_host;

    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.extend(info_banner(
        Some(&cat.translate("dialogs.convertMaster.copyNotice")),
        cx,
    ));

    let left_pane = build_left_split_pane(st, &weak, host, cat, cx);
    let right_pane = build_right_preview_pane(st, &weak, host, cat, cx);
    body.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .min_w_0()
            .gap_3()
            .child(left_pane)
            .child(right_pane)
            .into_any_element(),
    );

    body.push(build_output_panel(st, &weak, host, cat, cx));

    let footer = build_convert_master_footer(st, weak, cat, cx);
    (body, footer)
}

fn build_left_split_pane(
    st: &ConvertToMasterDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    host: &super::DialogHost,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let preset_labels = vec![
        cat.translate("dialogs.convertMaster.presetHeading1"),
        cat.translate("dialogs.convertMaster.presetHeading2"),
        cat.translate("dialogs.convertMaster.presetHeading3"),
        cat.translate("dialogs.convertMaster.presetSections"),
        fmt_key(
            cat,
            "dialogs.convertMaster.everyNPages",
            &[("count", &st.fixed_interval_pages.to_string())],
        ),
        cat.translate("dialogs.convertMaster.presetCustom"),
    ];
    let preset_idx = match st.strategy {
        SplitStrategy::Heading1 => Some(0),
        SplitStrategy::Heading2 => Some(1),
        SplitStrategy::Heading3 => Some(2),
        SplitStrategy::Sections => Some(3),
        SplitStrategy::PageInterval(_) => Some(4),
        SplitStrategy::Custom => Some(5),
    };
    let w_preset = weak.clone();
    let fixed_n = st.fixed_interval_pages;
    let preset_dropdown = render_dropdown_index_selector(
        "cm-preset-dd",
        &preset_labels,
        preset_idx,
        150.0,
        move |idx, _, app| {
            let _ = w_preset.update(app, |view, cx| {
                let next = match idx {
                    0 => SplitStrategy::Heading1,
                    1 => SplitStrategy::Heading2,
                    2 => SplitStrategy::Heading3,
                    3 => SplitStrategy::Sections,
                    4 => SplitStrategy::PageInterval(fixed_n),
                    _ => SplitStrategy::Custom,
                };
                view.dialog_host.convert_master.select_strategy(next);
                view.schedule_convert_master_thumbnails(cx);
                cx.notify();
            });
        },
        cx,
    );

    let w_reset = weak.clone();
    let reset_btn = Button::new("cm-reset-suggested")
        .small()
        .outline()
        .disabled(st.is_converting)
        .label(cat.translate("dialogs.convertMaster.resetSuggested"))
        .on_click(move |_, window, app| {
            let _ = w_reset.update(app, |view, cx| {
                view.dialog_host.convert_master.reset_to_suggested();
                let n_str = view.dialog_host.convert_master.fixed_interval_text.clone();
                view.dialog_host.set_input_text(
                    "convert_master.interval_pages",
                    &n_str,
                    window,
                    cx,
                );
                view.schedule_convert_master_thumbnails(cx);
                cx.notify();
            });
        });

    let preset_row = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .child(
                    div()
                        .text_xs()
                        .line_height(relative(1.4))
                        .text_color(cx.theme().muted_foreground)
                        .child(cat.translate("dialogs.convertMaster.presetLabel")),
                )
                .child(preset_dropdown),
        )
        .child(reset_btn);

    let is_interval = matches!(st.strategy, SplitStrategy::PageInterval(_));
    let w_dec = weak.clone();
    let w_inc = weak.clone();
    let interval_row = is_interval.then(|| {
        h_flex()
            .flex_row_dir(cx)
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .line_height(relative(1.4))
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("dialogs.convertMaster.presetPages")),
            )
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_1()
                    .child(
                        Button::new("cm-interval-dec")
                            .small()
                            .outline()
                            .disabled(st.fixed_interval_pages <= 1 || st.is_converting)
                            .label("−")
                            .on_click(move |_, window, app| {
                                let _ = w_dec.update(app, |view, cx| {
                                    let next = view
                                        .dialog_host
                                        .convert_master
                                        .fixed_interval_pages
                                        .saturating_sub(1)
                                        .max(1);
                                    view.dialog_host
                                        .convert_master
                                        .set_fixed_interval_pages(next);
                                    view.dialog_host.set_input_text(
                                        "convert_master.interval_pages",
                                        &next.to_string(),
                                        window,
                                        cx,
                                    );
                                    view.schedule_convert_master_thumbnails(cx);
                                    cx.notify();
                                });
                            }),
                    )
                    .child(input_control(host, "convert_master.interval_pages", 56.0))
                    .child(
                        Button::new("cm-interval-inc")
                            .small()
                            .outline()
                            .disabled(
                                st.fixed_interval_pages >= MAX_FIXED_INTERVAL_PAGES
                                    || st.is_converting,
                            )
                            .label("+")
                            .on_click(move |_, window, app| {
                                let _ = w_inc.update(app, |view, cx| {
                                    let next = (view
                                        .dialog_host
                                        .convert_master
                                        .fixed_interval_pages
                                        + 1)
                                    .min(MAX_FIXED_INTERVAL_PAGES);
                                    view.dialog_host
                                        .convert_master
                                        .set_fixed_interval_pages(next);
                                    view.dialog_host.set_input_text(
                                        "convert_master.interval_pages",
                                        &next.to_string(),
                                        window,
                                        cx,
                                    );
                                    view.schedule_convert_master_thumbnails(cx);
                                    cx.notify();
                                });
                            }),
                    ),
            )
            .into_any_element()
    });

    let w_preamble = weak.clone();
    let preamble_cb = render_checkbox_line(
        "cm-keep-preamble",
        cat.translate("dialogs.convertMaster.keepPreamble"),
        st.keep_preamble,
        move |checked, _, app| {
            let _ = w_preamble.update(app, |view, cx| {
                view.dialog_host.convert_master.set_keep_preamble(*checked);
                cx.notify();
            });
        },
    );

    let list_header = div()
        .text_xs()
        .line_height(relative(1.4))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().foreground)
        .child(fmt_key(
            cat,
            "dialogs.convertMaster.splitListHeader",
            &[("count", &st.splits.len().to_string())],
        ));

    let split_list_box = render_split_list_box(st, weak, cat, cx);

    v_flex()
        .w(px(380.0))
        .flex_shrink_0()
        .h_full()
        .min_h(px(0.0))
        .gap_2()
        .child(preset_row)
        .children(interval_row)
        .child(preamble_cb)
        .child(list_header)
        .child(split_list_box)
        .into_any_element()
}

fn render_split_list_box(
    st: &ConvertToMasterDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut list = v_flex()
        .id("cm-split-list-scroll")
        .size_full()
        .overflow_y_scrollbar()
        .p_1p5()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1();

    if let Some((start, end, count)) = st.front_matter_page_range() {
        let range_lbl = fmt_key(
            cat,
            "dialogs.convertMaster.pageRange",
            &[
                ("start", &start.to_string()),
                ("end", &end.to_string()),
                ("count", &count.to_string()),
            ],
        );
        list = list.child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_h(px(28.0))
                .items_center()
                .justify_between()
                .gap_2()
                .px_2()
                .py_1()
                .rounded_sm()
                .bg(cx.theme().secondary.opacity(0.65))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .line_height(relative(1.35))
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .child(cat.translate("dialogs.convertMaster.frontMatterRow")),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_xs()
                        .line_height(relative(1.35))
                        .text_color(cx.theme().muted_foreground)
                        .child(range_lbl),
                ),
        );
    }

    if st.splits.is_empty() {
        list = list.child(
            div()
                .p_3()
                .text_xs()
                .line_height(relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.convertMaster.errorNoSplits")),
        );
    } else {
        let planned_subdocs = st
            .planned_paths
            .as_ref()
            .ok()
            .map(|p| p.subdocs.as_slice());
        for (idx, split) in st.splits.iter().enumerate() {
            let selected = st.selected_split_index == Some(idx);
            let file_name = planned_subdocs
                .and_then(|subs| subs.get(idx))
                .map_or_else(|| format!("{:02}_subdoc.docx", idx + 1), |s| s.file_name.clone());
            let (start_p, end_p, count_p) = st.subdoc_page_range(idx);
            let range_lbl = fmt_key(
                cat,
                "dialogs.convertMaster.pageRange",
                &[
                    ("start", &start_p.to_string()),
                    ("end", &end_p.to_string()),
                    ("count", &count_p.to_string()),
                ],
            );
            let can_prev = !st.is_converting && st.can_shift_split(idx, -1);
            let can_next = !st.is_converting && st.can_shift_split(idx, 1);

            let w_sel = weak.clone();
            let w_prev = weak.clone();
            let w_next = weak.clone();
            let w_rem = weak.clone();

            list = list.child(
                v_flex()
                    .id(("cm-split-row", idx))
                    .w_full()
                    .min_h(px(46.0))
                    .px_2()
                    .py_1p5()
                    .gap_0p5()
                    .rounded_sm()
                    .cursor_pointer()
                    .border_1()
                    .border_color(if selected {
                        cx.theme().accent
                    } else {
                        cx.theme().border.opacity(0.6)
                    })
                    .bg(if selected {
                        cx.theme().accent.opacity(0.14)
                    } else {
                        cx.theme().background
                    })
                    .on_click(move |_, _, app| {
                        let _ = w_sel.update(app, |view, cx| {
                            view.dialog_host.convert_master.selected_split_index = Some(idx);
                            view.schedule_convert_master_thumbnails(cx);
                            cx.notify();
                        });
                    })
                    .child(
                        h_flex()
                            .flex_row_dir(cx)
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .justify_between()
                            .gap_1p5()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .line_height(relative(1.35))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .truncate()
                                    .child(file_name),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(cx.theme().secondary)
                                    .text_xs()
                                    .line_height(relative(1.3))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(range_lbl),
                            ),
                    )
                    .child(
                        h_flex()
                            .flex_row_dir(cx)
                            .w_full()
                            .min_w_0()
                            .items_center()
                            .justify_between()
                            .gap_1()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_xs()
                                    .line_height(relative(1.35))
                                    .text_color(cx.theme().muted_foreground)
                                    .truncate()
                                    .child(split.heading_title.clone()),
                            )
                            .child(
                                h_flex()
                                    .flex_row_dir(cx)
                                    .flex_shrink_0()
                                    .gap_0p5()
                                    .child(
                                        Button::new(("cm-shift-prev", idx))
                                            .xsmall()
                                            .outline()
                                            .disabled(!can_prev)
                                            .tooltip(cat.translate("dialogs.convertMaster.movePrevPage"))
                                            .label("−1")
                                            .on_click(move |_, _, app| {
                                                let _ = w_prev.update(app, |view, cx| {
                                                    if view
                                                        .dialog_host
                                                        .convert_master
                                                        .shift_split_by_pages(idx, -1)
                                                    {
                                                        view.schedule_convert_master_thumbnails(cx);
                                                        cx.notify();
                                                    }
                                                });
                                            }),
                                    )
                                    .child(
                                        Button::new(("cm-shift-next", idx))
                                            .xsmall()
                                            .outline()
                                            .disabled(!can_next)
                                            .tooltip(cat.translate("dialogs.convertMaster.moveNextPage"))
                                            .label("+1")
                                            .on_click(move |_, _, app| {
                                                let _ = w_next.update(app, |view, cx| {
                                                    if view
                                                        .dialog_host
                                                        .convert_master
                                                        .shift_split_by_pages(idx, 1)
                                                    {
                                                        view.schedule_convert_master_thumbnails(cx);
                                                        cx.notify();
                                                    }
                                                });
                                            }),
                                    )
                                    .child(
                                        Button::new(("cm-remove-split", idx))
                                            .xsmall()
                                            .outline()
                                            .disabled(st.is_converting)
                                            .tooltip(cat.translate("dialogs.convertMaster.removeSplit"))
                                            .icon(lucide_15_icon(IconName::X).size(px(12.0)))
                                            .on_click(move |_, _, app| {
                                                let _ = w_rem.update(app, |view, cx| {
                                                    view.dialog_host
                                                        .convert_master
                                                        .remove_split(idx);
                                                    view.schedule_convert_master_thumbnails(cx);
                                                    cx.notify();
                                                });
                                            }),
                                    ),
                            ),
                    ),
            );
        }
    }

    div()
        .w_full()
        .flex_1()
        .min_h(px(0.0))
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .overflow_hidden()
        .child(list)
        .into_any_element()
}

fn build_right_preview_pane(
    st: &ConvertToMasterDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    host: &super::DialogHost,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_boundaries = weak.clone();
    let w_all = weak.clone();
    let w_goto = weak.clone();

    let mode_bar = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .child(
                    option_pill(
                        "cm-mode-boundaries",
                        cat.translate("dialogs.convertMaster.splitBoundaries"),
                        st.view_mode == PreviewViewMode::SplitBoundaries,
                        cx,
                    )
                    .on_click(move |_, _, app| {
                        let _ = w_boundaries.update(app, |view, cx| {
                            view.dialog_host.convert_master.view_mode =
                                PreviewViewMode::SplitBoundaries;
                            view.schedule_convert_master_thumbnails(cx);
                            cx.notify();
                        });
                    }),
                )
                .child(
                    option_pill(
                        "cm-mode-all-pages",
                        cat.translate("dialogs.convertMaster.allPages"),
                        st.view_mode == PreviewViewMode::AllPages,
                        cx,
                    )
                    .on_click(move |_, _, app| {
                        let _ = w_all.update(app, |view, cx| {
                            view.dialog_host.convert_master.view_mode = PreviewViewMode::AllPages;
                            view.schedule_convert_master_thumbnails(cx);
                            cx.notify();
                        });
                    }),
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .child(input_control(host, "convert_master.go_to_page", 58.0))
                .child(
                    Button::new("cm-go-to-page-btn")
                        .small()
                        .outline()
                        .label(cat.translate("dialogs.convertMaster.goToPage"))
                        .on_click(move |_, _, app| {
                            let _ = w_goto.update(app, |view, cx| {
                                jump_convert_master_to_page(view, cx);
                            });
                        }),
                ),
        );

    let boundary_strip = build_boundary_comparison_strip(st, cat, cx);
    let preview_body = match st.view_mode {
        PreviewViewMode::AllPages => build_virtualized_page_grid(st, weak, cat, cx),
        PreviewViewMode::SplitBoundaries => build_virtualized_boundary_list(st, weak, cat, cx),
    };

    v_flex()
        .flex_1()
        .min_w_0()
        .h_full()
        .min_h(px(0.0))
        .gap_2()
        .child(mode_bar)
        .child(boundary_strip)
        .child(preview_body)
        .into_any_element()
}

pub(super) fn jump_convert_master_to_page(
    view: &mut AppWorkspaceView,
    cx: &mut Context<AppWorkspaceView>,
) {
    let st = &mut view.dialog_host.convert_master;
    let raw = st.go_to_page_text.trim();
    let Ok(one_based) = raw.parse::<usize>() else {
        return;
    };
    let page_idx = one_based.saturating_sub(1).min(st.page_count.saturating_sub(1));
    let row_idx = page_idx / GRID_COLUMNS;
    st.view_mode = PreviewViewMode::AllPages;
    st.grid_scroll_handle
        .scroll_to_item(row_idx, ScrollStrategy::Top);
    if let Some(split_idx) = st.split_index_for_page(page_idx) {
        st.selected_split_index = Some(split_idx);
    }
    view.schedule_convert_master_thumbnails(cx);
    cx.notify();
}

fn build_boundary_comparison_strip(
    st: &ConvertToMasterDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let title = div()
        .text_xs()
        .line_height(relative(1.35))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(cat.translate("dialogs.convertMaster.previewBoundaryTitle"));

    let content = if let Some(sel_idx) = st.selected_split_index
        && let Some(split) = st.splits.get(sel_idx)
    {
        let start_page_1 = (split.page_index + 1).min(st.page_count);
        let prev_card = if split.page_index > 0 {
            let prev_page_idx = split.page_index - 1;
            let prev_name = if sel_idx > 0 {
                st.splits[sel_idx - 1].heading_title.clone()
            } else {
                cat.translate("dialogs.convertMaster.frontMatterRow")
            };
            let label = fmt_key(
                cat,
                "dialogs.convertMaster.prevDocEnd",
                &[
                    ("name", &prev_name),
                    ("page", &(prev_page_idx + 1).to_string()),
                ],
            );
            render_boundary_thumb_card(
                label,
                prev_page_idx,
                st.thumbnails.peek(prev_page_idx),
                st.layout.is_some(),
                cx,
            )
        } else {
            div()
                .flex_1()
                .min_w_0()
                .h(px(94.0))
                .rounded_sm()
                .border_1()
                .border_color(cx.theme().border.opacity(0.6))
                .bg(cx.theme().muted.opacity(0.5))
                .flex()
                .items_center()
                .justify_center()
                .px_2()
                .text_xs()
                .line_height(relative(1.35))
                .text_color(cx.theme().muted_foreground)
                .child("—")
                .into_any_element()
        };

        let next_label = fmt_key(
            cat,
            "dialogs.convertMaster.nextDocStart",
            &[
                ("name", &split.heading_title),
                ("page", &start_page_1.to_string()),
            ],
        );
        let next_card = render_boundary_thumb_card(
            next_label,
            split.page_index,
            st.thumbnails.peek(split.page_index),
            st.layout.is_some(),
            cx,
        );

        h_flex()
            .flex_row_dir(cx)
            .w_full()
            .min_w_0()
            .items_center()
            .gap_2()
            .child(prev_card)
            .child(
                v_flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .px_1()
                    .child(lucide_15_icon(IconName::SquareSplitHorizontal)),
            )
            .child(next_card)
            .into_any_element()
    } else {
        div()
            .h(px(80.0))
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .line_height(relative(1.4))
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("dialogs.convertMaster.errorNoSplits"))
            .into_any_element()
    };

    v_flex()
        .w_full()
        .flex_shrink_0()
        .p_2()
        .gap_1p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted.opacity(0.45))
        .child(title)
        .child(content)
        .into_any_element()
}

fn render_boundary_thumb_card(
    label: String,
    page_index: usize,
    image: Option<Arc<RenderImage>>,
    has_layout: bool,
    cx: &App,
) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .flex_1()
        .min_w_0()
        .h(px(94.0))
        .p_1p5()
        .gap_2()
        .items_center()
        .rounded_sm()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .child(render_thumbnail_box(
            page_index,
            image,
            has_layout,
            60.0,
            78.0,
            cx,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .line_height(relative(1.35))
                .text_color(cx.theme().foreground)
                .child(label),
        )
        .into_any_element()
}

fn build_virtualized_page_grid(
    st: &ConvertToMasterDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let page_count = st.page_count;
    let row_count = page_count.div_ceil(GRID_COLUMNS);
    let has_layout = st.layout.is_some();
    let page_infos = st.page_infos.clone();
    let splits = st.splits.clone();
    let thumbs = st.thumbnails.clone();
    let visible_cell = Rc::clone(&st.visible_grid_rows);
    let scroll_handle = st.grid_scroll_handle.clone();
    let page_badge_tpl = cat.translate("dialogs.convertMaster.pageBadge");
    let split_badge_lbl = cat.translate("dialogs.convertMaster.splitBadge");
    let cont_hint = cat.translate("dialogs.convertMaster.continuationPageHint");
    let border_color = cx.theme().border;
    let accent_color = cx.theme().accent;
    let bg_color = cx.theme().background;
    let muted_color = cx.theme().muted;
    let fg_color = cx.theme().foreground;
    let muted_fg = cx.theme().muted_foreground;
    let is_converting = st.is_converting;
    let w_list = weak.clone();

    div()
        .relative()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .min_w_0()
        .rounded_md()
        .border_1()
        .border_color(border_color)
        .bg(bg_color)
        .overflow_hidden()
        .child(
            uniform_list("cm-page-grid", row_count, move |range, _window, cx| {
                *visible_cell.borrow_mut() = Some(range.clone());
                let mut needs_thumbs = false;
                let items = range
                    .map(|row_idx| {
                        let mut row = h_flex()
                            .flex_row_dir(cx)
                            .w_full()
                            .h(px(GRID_ROW_HEIGHT_PX))
                            .pb_2()
                            .gap_2();
                        for col in 0..GRID_COLUMNS {
                            let page_idx = row_idx * GRID_COLUMNS + col;
                            if page_idx >= page_count {
                                row = row.child(div().flex_1().min_w_0());
                                continue;
                            }
                            if has_layout && !thumbs.is_known_or_in_flight(page_idx) {
                                needs_thumbs = true;
                            }
                            let info = page_infos.get(page_idx);
                            let is_cont = has_layout
                                && info.is_some_and(|i| {
                                    i.is_continuation_only || i.first_new_block_idx.is_none()
                                });
                            let is_split = splits.iter().any(|s| s.page_index == page_idx);
                            let can_toggle = has_layout && !is_cont && !is_converting;
                            let page_lbl =
                                page_badge_tpl.replace("{page}", &(page_idx + 1).to_string());
                            let w_click = w_list.clone();

                            let mut tile = v_flex()
                                .id(("cm-page-tile", page_idx))
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .p_1p5()
                                .gap_1()
                                .items_center()
                                .rounded_sm()
                                .border_1()
                                .border_color(if is_split {
                                    accent_color
                                } else {
                                    border_color
                                })
                                .bg(if is_split {
                                    accent_color.opacity(0.10)
                                } else if is_cont {
                                    muted_color.opacity(0.6)
                                } else {
                                    bg_color
                                })
                                .when(is_cont, |el| {
                                    let tip = cont_hint.clone();
                                    el.opacity(0.55).tooltip(move |window, cx| {
                                        Tooltip::new(tip.clone()).build(window, cx)
                                    })
                                })
                                .when(can_toggle, |el| {
                                    el.cursor_pointer().on_click(move |_, _, app| {
                                        let _ = w_click.update(app, |view, cx| {
                                            let cat = catalog(view.state.session.locale());
                                            let _ = view
                                                .dialog_host
                                                .convert_master
                                                .toggle_split_at_page(page_idx, cat);
                                            view.schedule_convert_master_thumbnails(cx);
                                            cx.notify();
                                        });
                                    })
                                })
                                .child(render_thumbnail_box(
                                    page_idx,
                                    thumbs.peek(page_idx),
                                    has_layout,
                                    86.0,
                                    112.0,
                                    cx,
                                ))
                                .child(
                                    h_flex()
                                        .flex_row_dir(cx)
                                        .w_full()
                                        .items_center()
                                        .justify_between()
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_xs()
                                                .line_height(relative(1.35))
                                                .text_color(if is_cont {
                                                    muted_fg
                                                } else {
                                                    fg_color
                                                })
                                                .child(page_lbl),
                                        )
                                        .when(is_split, |el| {
                                            el.child(
                                                div()
                                                    .px_1()
                                                    .py_0p5()
                                                    .rounded_sm()
                                                    .bg(accent_color)
                                                    .text_xs()
                                                    .line_height(relative(1.25))
                                                    .text_color(cx.theme().accent_foreground)
                                                    .child(split_badge_lbl.clone()),
                                            )
                                        }),
                                );
                            if !has_layout {
                                tile = tile.opacity(0.8);
                            }
                            row = row.child(tile);
                        }
                        row.into_any_element()
                    })
                    .collect::<Vec<_>>();
                if needs_thumbs {
                    let w_sched = w_list.clone();
                    cx.defer(move |app| {
                        let _ = w_sched.update(app, |view, view_cx| {
                            view.schedule_convert_master_thumbnails(view_cx);
                        });
                    });
                }
                items
            })
            .size_full()
            .p_2()
            .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
            .track_scroll(&scroll_handle),
        )
        .child(
            div().absolute().inset_0().child(
                Scrollbar::new(&scroll_handle)
                    .id("cm-grid-scrollbar")
                    .axis(ScrollbarAxis::Vertical)
                    .mode(ScrollbarMode::Always)
                    .viewport_from_layout(),
            ),
        )
        .into_any_element()
}

fn build_virtualized_boundary_list(
    st: &ConvertToMasterDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let splits = st.splits.clone();
    let selected_idx = st.selected_split_index;
    let has_layout = st.layout.is_some();
    let thumbs = st.thumbnails.clone();
    let visible_cell = Rc::clone(&st.visible_boundary_rows);
    let scroll_handle = st.boundary_scroll_handle.clone();
    let page_badge_tpl = cat.translate("dialogs.convertMaster.pageBadge");
    let border_color = cx.theme().border;
    let accent_color = cx.theme().accent;
    let bg_color = cx.theme().background;
    let fg_color = cx.theme().foreground;
    let muted_fg = cx.theme().muted_foreground;
    let w_list = weak.clone();

    div()
        .relative()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .min_w_0()
        .rounded_md()
        .border_1()
        .border_color(border_color)
        .bg(bg_color)
        .overflow_hidden()
        .child(
            uniform_list("cm-boundary-list", splits.len(), move |range, _window, cx| {
                *visible_cell.borrow_mut() = Some(range.clone());
                let mut needs_thumbs = false;
                let items = range
                    .map(|idx| {
                        let split = &splits[idx];
                        if has_layout
                            && (!thumbs.is_known_or_in_flight(split.page_index)
                                || (split.page_index > 0
                                    && !thumbs.is_known_or_in_flight(split.page_index - 1)))
                        {
                            needs_thumbs = true;
                        }
                        let is_sel = selected_idx == Some(idx);
                        let page_lbl =
                            page_badge_tpl.replace("{page}", &(split.page_index + 1).to_string());
                        let w_row = w_list.clone();

                        div()
                            .w_full()
                            .h(px(BOUNDARY_ROW_HEIGHT_PX))
                            .pb_1p5()
                            .child(
                                h_flex()
                                    .id(("cm-boundary-item", idx))
                                    .flex_row_dir(cx)
                                    .size_full()
                                    .px_2()
                                    .py_1()
                                    .gap_2()
                                    .items_center()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(if is_sel {
                                        accent_color
                                    } else {
                                        border_color
                                    })
                                    .bg(if is_sel {
                                        accent_color.opacity(0.12)
                                    } else {
                                        bg_color
                                    })
                                    .on_click(move |_, _, app| {
                                        let _ = w_row.update(app, |view, cx| {
                                            view.dialog_host.convert_master.selected_split_index =
                                                Some(idx);
                                            view.schedule_convert_master_thumbnails(cx);
                                            cx.notify();
                                        });
                                    })
                                    .child(render_thumbnail_box(
                                        split.page_index,
                                        thumbs.peek(split.page_index),
                                        has_layout,
                                        40.0,
                                        52.0,
                                        cx,
                                    ))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .min_w_0()
                                            .gap_0p5()
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .line_height(relative(1.35))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(fg_color)
                                                    .truncate()
                                                    .child(split.heading_title.clone()),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .line_height(relative(1.35))
                                                    .text_color(muted_fg)
                                                    .child(page_lbl),
                                            ),
                                    ),
                            )
                            .into_any_element()
                    })
                    .collect::<Vec<_>>();
                if needs_thumbs {
                    let w_sched = w_list.clone();
                    cx.defer(move |app| {
                        let _ = w_sched.update(app, |view, view_cx| {
                            view.schedule_convert_master_thumbnails(view_cx);
                        });
                    });
                }
                items
            })
            .size_full()
            .p_2()
            .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
            .track_scroll(&scroll_handle),
        )
        .child(
            div().absolute().inset_0().child(
                Scrollbar::new(&scroll_handle)
                    .id("cm-boundary-scrollbar")
                    .axis(ScrollbarAxis::Vertical)
                    .mode(ScrollbarMode::Always)
                    .viewport_from_layout(),
            ),
        )
        .into_any_element()
}

fn render_thumbnail_box(
    page_index: usize,
    image: Option<Arc<RenderImage>>,
    has_layout: bool,
    w_px: f32,
    h_px: f32,
    cx: &App,
) -> AnyElement {
    let base = div()
        .w(px(w_px))
        .h(px(h_px))
        .flex_shrink_0()
        .rounded_xs()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .overflow_hidden();

    if let Some(img) = image {
        base.child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let _ = window.paint_image(
                        bounds,
                        bounds,
                        Corners::default(),
                        Arc::clone(&img),
                        0,
                        false,
                    );
                },
            )
            .size_full(),
        )
        .into_any_element()
    } else {
        base.bg(cx.theme().muted)
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .line_height(relative(1.35))
            .text_color(cx.theme().muted_foreground)
            .child(if has_layout {
                format!("{}", page_index + 1)
            } else {
                format!("P.{}", page_index + 1)
            })
            .into_any_element()
    }
}

fn build_output_panel(
    st: &ConvertToMasterDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    host: &super::DialogHost,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_browse = weak.clone();
    let folder_col = v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(
            div()
                .text_xs()
                .line_height(relative(1.35))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.convertMaster.targetFolder")),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .gap_1p5()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(input_control_full_width(host, "convert_master.target_dir")),
                )
                .child(
                    Button::new("cm-browse-folder")
                        .small()
                        .flex_shrink_0()
                        .outline()
                        .disabled(st.is_converting)
                        .icon(lucide_15_icon(IconName::FolderOpen))
                        .label(cat.translate("dialogs.convertMaster.browseFolder"))
                        .on_click(move |_, window, app| {
                            let _ = w_browse.update(app, |view, cx| {
                                view.open_native_folder_dialog_for_convert_master(window, cx);
                            });
                        }),
                ),
        );

    let master_col = v_flex()
        .w(px(230.0))
        .flex_shrink_0()
        .gap_1()
        .child(
            div()
                .text_xs()
                .line_height(relative(1.35))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.convertMaster.masterFilename")),
        )
        .child(input_control_full_width(host, "convert_master.master_name"));

    let prefix_col = v_flex()
        .w(px(170.0))
        .flex_shrink_0()
        .gap_1()
        .child(
            div()
                .text_xs()
                .line_height(relative(1.35))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.convertMaster.filenamePrefix")),
        )
        .child(input_control_full_width(host, "convert_master.prefix"));

    let layout_opts = [
        (
            MasterFolderLayout::SameFolder,
            cat.translate("dialogs.convertMaster.layoutSameFolder"),
        ),
        (
            MasterFolderLayout::AllInSubfolder,
            cat.translate("dialogs.convertMaster.layoutAllInSubfolder"),
        ),
        (
            MasterFolderLayout::SubdocsInSubfolder,
            cat.translate("dialogs.convertMaster.layoutSubdocsInSubfolder"),
        ),
    ];
    let w_layout = weak.clone();
    let layout_radio = render_radio_selector(
        "cm-folder-layout-radio",
        &layout_opts,
        st.folder_layout,
        false,
        move |mode, window, app| {
            let _ = w_layout.update(app, |view, cx| {
                view.dialog_host.convert_master.set_folder_layout(mode);
                let sub_name = view.dialog_host.convert_master.subfolder_name.clone();
                view.dialog_host
                    .set_input_text("convert_master.subfolder", &sub_name, window, cx);
                cx.notify();
            });
        },
        cx,
    );

    let show_subfolder = st.folder_layout != MasterFolderLayout::SameFolder;
    let subfolder_col = show_subfolder.then(|| {
        v_flex()
            .w(px(190.0))
            .flex_shrink_0()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .line_height(relative(1.35))
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("dialogs.convertMaster.subfolderName")),
            )
            .child(input_control_full_width(host, "convert_master.subfolder"))
            .into_any_element()
    });

    let path_preview = match &st.planned_paths {
        Ok(planned) => Some(format!(
            "{}  |  {}",
            planned.master_path.display(),
            planned.subdoc_dir.display()
        )),
        Err(err) if !err.is_empty() => Some(err.clone()),
        Err(_) => None,
    };

    let w_open = weak.clone();
    let open_cb = render_checkbox_line(
        "cm-open-after-create",
        cat.translate("dialogs.convertMaster.openAfterCreate"),
        st.open_after_create,
        move |checked, _, app| {
            let _ = w_open.update(app, |view, cx| {
                view.dialog_host.convert_master.open_after_create = *checked;
                cx.notify();
            });
        },
    );

    let w_overwrite = weak.clone();
    let overwrite_cb = render_checkbox_line(
        "cm-overwrite-existing",
        cat.translate("dialogs.convertMaster.overwriteExisting"),
        st.overwrite_existing,
        move |checked, _, app| {
            let _ = w_overwrite.update(app, |view, cx| {
                view.dialog_host.convert_master.overwrite_existing = *checked;
                view.dialog_host.convert_master.validation_error = None;
                cx.notify();
            });
        },
    );

    v_flex()
        .w_full()
        .flex_shrink_0()
        .p_2()
        .gap_1p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted.opacity(0.35))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .gap_2()
                .child(folder_col)
                .child(master_col)
                .child(prefix_col),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .items_start()
                .gap_3()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .child(section_heading(
                            cat.translate("dialogs.convertMaster.placementLabel"),
                            cx,
                        ))
                        .child(layout_radio),
                )
                .children(subfolder_col),
        )
        .when_some(path_preview, |el, preview| {
            el.child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_xs()
                    .line_height(relative(1.35))
                    .text_color(cx.theme().muted_foreground)
                    .truncate()
                    .child(preview),
            )
        })
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .gap_4()
                .child(open_cb)
                .child(overwrite_cb),
        )
        .into_any_element()
}

fn build_convert_master_footer(
    st: &ConvertToMasterDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let summary_text = if st.is_converting {
        cat.translate("dialogs.convertMaster.busyCreating")
    } else {
        fmt_key(
            cat,
            "dialogs.convertMaster.footerSummary",
            &[("count", &st.splits.len().to_string())],
        )
    };
    let w_cancel = weak.clone();
    let w_ok = weak;

    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .items_center()
        .justify_between()
        .gap_3()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .line_height(relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .truncate()
                .child(summary_text),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_shrink_0()
                .gap_2()
                .child(
                    Button::new("dlg-cancel")
                        .small()
                        .outline()
                        .disabled(st.is_converting)
                        .label(cat.translate("common.cancel"))
                        .on_click(move |_, window, app| {
                            let _ = w_cancel.update(app, |view, cx| {
                                if !view.dialog_host.convert_master.is_converting {
                                    close_active_modal(view, window, cx);
                                }
                            });
                        }),
                )
                .child(
                    Button::new("dlg-ok")
                        .small()
                        .primary()
                        .disabled(st.is_converting || st.splits.is_empty() || st.is_already_master)
                        .icon(lucide_15_icon(IconName::SquareSplitVertical))
                        .label(cat.translate("dialogs.convertMaster.createButton"))
                        .on_click(move |_, window, app| {
                            let _ = w_ok.update(app, |view, cx| {
                                view.start_convert_to_master_execution(window, cx);
                            });
                        }),
                ),
        )
        .into_any_element()
}

/// Applies text input edits for `convert_master.*` dialog fields.
pub(super) fn apply_convert_master_text_edit(
    st: &mut ConvertToMasterDialogState,
    key: &str,
    val: String,
) -> bool {
    match key {
        "convert_master.target_dir" => {
            st.target_dir = val;
            st.validation_error = None;
            st.refresh_derived_paths();
            true
        }
        "convert_master.master_name" => {
            st.master_filename = val;
            st.validation_error = None;
            st.refresh_derived_paths();
            true
        }
        "convert_master.prefix" => {
            st.prefix = val;
            st.validation_error = None;
            st.refresh_derived_paths();
            true
        }
        "convert_master.subfolder" => {
            st.subfolder_name = val;
            st.validation_error = None;
            st.refresh_derived_paths();
            true
        }
        "convert_master.interval_pages" => {
            st.fixed_interval_text = val.clone();
            if let Ok(n) = val.trim().parse::<usize>()
                && n >= 1
            {
                let clamped = n.min(MAX_FIXED_INTERVAL_PAGES);
                st.fixed_interval_pages = clamped;
                st.select_strategy(SplitStrategy::PageInterval(clamped));
            }
            true
        }
        "convert_master.go_to_page" => {
            st.go_to_page_text = val;
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use gpui_kit::RenderImage;
    use rocx_commands::{EditorSession, MasterFolderLayout, SessionConfig, SplitStrategy};
    use rocx_contracts::ResourceLimits;
    use rocx_fonts::{DiscoveryMode, FontRegistry};
    use rocx_i18n::{Locale, catalog};
    use rocx_layout::{BlockBox, DocumentLayout, SectionColumnBox};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        MAX_MASTER_SUBDOCS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlNode, OoxmlPackage,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, TemplateUpdateOutcome,
        WML_NS, write_zip_deterministic,
    };

    use super::{
        ConvertToMasterDialogState, ConvertToMasterPromptDialogState, PageThumbnailCache,
        PreviewViewMode, evaluate_master_conversion_offer,
    };
    use crate::feature_groups::FeatureGroup;
    use crate::profile::{ProfilePaths, ProfilePathsDesktopExt as _};
    use crate::state::{ActiveDialog, DocumentWindowState};

    fn dummy_render_image(seed: u8) -> Arc<RenderImage> {
        let mut rgba = image::RgbaImage::new(2, 2);
        for pixel in rgba.pixels_mut() {
            *pixel = image::Rgba([seed, seed, seed, 255]);
        }
        let frame = image::Frame::new(rgba);
        let ri = RenderImage::new(vec![frame]);
        Arc::new(ri)
    }

    fn build_heading_pkg(h1_count: usize, paras_per_section: usize) -> OoxmlPackage {
        let mut body = String::new();
        body.push_str("<w:p><w:r><w:t>Preamble Intro</w:t></w:r></w:p>");
        for c in 1..=h1_count {
            body.push_str(&format!(
                r#"<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter {c}</w:t></w:r></w:p>"#
            ));
            for p in 1..=paras_per_section {
                body.push_str(&format!(
                    "<w:p><w:r><w:t>Chapter {c} paragraph {p}</w:t></w:r></w:p>"
                ));
            }
        }
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let styles_xml = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
                <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
            </w:styles>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body>{body}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .unwrap();
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0
    }

    fn build_layout_for_pkg(pkg: &OoxmlPackage, continuation_page_idx: Option<usize>) -> DocumentLayout {
        let mut sess = EditorSession::from_package(
            pkg.clone(),
            None,
            SessionConfig {
                discovery_mode: DiscoveryMode::BundledOnly,
                ..SessionConfig::default()
            },
        )
        .unwrap();
        let base_layout = sess.ensure_layout().unwrap().clone();
        let base_page = (*base_layout.pages[0]).clone();
        let base_para = match &base_page.columns[0].blocks[0] {
            BlockBox::Paragraph(p) => (**p).clone(),
            _ => panic!("expected paragraph box"),
        };
        let part_id = pkg.main_part_id().clone();
        let body = pkg
            .main_part()
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("body"))
            .unwrap();
        let block_ids: Vec<_> = body
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| !e.is_wml("sectPr"))
            .map(|e| e.id)
            .collect();

        // Map one movable block per page, optionally inserting a continuation page sharing the previous block.
        let mut pages = Vec::new();
        for (idx, &id) in block_ids.iter().enumerate() {
            let mut pb = base_para.clone();
            pb.part_id = part_id.clone();
            pb.paragraph_id = id;
            let mut col = SectionColumnBox {
                rect: base_page.columns[0].rect,
                blocks: vec![BlockBox::Paragraph(Arc::new(pb.clone()))].into(),
                column_index: 0,
            };
            let mut pg = base_page.clone();
            pg.page_index = pages.len();
            pg.display_page_number = (pages.len() + 1) as u32;
            pg.columns = vec![col.clone()].into();
            pages.push(Arc::new(pg));

            if continuation_page_idx == Some(idx) {
                col.blocks = vec![BlockBox::Paragraph(Arc::new(pb))].into();
                let mut cont_pg = base_page.clone();
                cont_pg.page_index = pages.len();
                cont_pg.display_page_number = (pages.len() + 1) as u32;
                cont_pg.columns = vec![col].into();
                pages.push(Arc::new(cont_pg));
            }
        }
        let mut layout = base_layout;
        layout.pages = pages.into();
        layout
    }

    #[test]
    fn prompt_dialog_state_formats_messages_and_persists_suppression() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rocx-cm-prompt-test-{nanos}"));
        let profile = ProfilePaths::from_root(&dir);
        let mut settings = profile.ensure_initialized().unwrap();

        let cat = catalog(Locale::En);
        let mut st = ConvertToMasterPromptDialogState {
            page_count: 42,
            chapter_count: 5,
            has_toc_or_index: false,
            dont_ask_again: false,
        };
        let msg = st.message(cat);
        assert!(msg.contains("42") && msg.contains('5'));
        assert!(!msg.contains("Table of Contents"));

        st.has_toc_or_index = true;
        let msg_toc = st.message(cat);
        assert!(msg_toc.contains("42") && msg_toc.contains('5'));
        assert!(msg_toc.contains("Table of Contents"));

        // Unchecked -> does not suppress.
        st.persist_suppression_if_checked(&mut settings, &profile)
            .unwrap();
        assert!(!settings.suppress_master_doc_conversion_prompt);

        // Checked -> sets and saves suppression.
        st.dont_ask_again = true;
        st.persist_suppression_if_checked(&mut settings, &profile)
            .unwrap();
        assert!(settings.suppress_master_doc_conversion_prompt);
        let reloaded = profile.ensure_initialized().unwrap();
        assert!(reloaded.suppress_master_doc_conversion_prompt);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn thumbnail_lru_eviction_and_clear_route_textures_to_pending_gpu_drops() {
        let mut cache = PageThumbnailCache::with_capacity(2);
        let mut drops = Vec::new();
        cache.insert(0, Some(dummy_render_image(1)), &mut drops);
        cache.insert(1, Some(dummy_render_image(2)), &mut drops);
        assert!(drops.is_empty());
        assert_eq!(cache.len(), 2);

        // Touch page 0 so page 1 becomes LRU.
        assert!(cache.get_and_touch(0).is_some());
        cache.insert(2, Some(dummy_render_image(3)), &mut drops);
        assert_eq!(cache.len(), 2);
        assert_eq!(drops.len(), 1);
        assert!(cache.peek(1).is_none());
        assert!(cache.peek(0).is_some());
        assert!(cache.peek(2).is_some());

        // Replacing an existing key drops the old texture.
        cache.insert(0, Some(dummy_render_image(4)), &mut drops);
        assert_eq!(drops.len(), 2);

        // Clear drops remaining textures and increments generation.
        let gen_before = cache.generation;
        cache.clear(&mut drops);
        assert_eq!(cache.len(), 0);
        assert_eq!(drops.len(), 4);
        assert_eq!(cache.generation, gen_before + 1);
    }

    #[test]
    fn dialog_state_handles_presets_toggles_shifts_continuation_and_cap() {
        let pkg = Arc::new(build_heading_pkg(3, 2));
        let layout = Arc::new(build_layout_for_pkg(&pkg, Some(1)));
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let src = PathBuf::from(r"C:\docs\Book.docx");
        let cat = catalog(Locale::En);

        let mut st = ConvertToMasterDialogState::from_parts(
            Arc::clone(&pkg),
            Some(Arc::clone(&layout)),
            Arc::clone(&fonts),
            Some(src),
            false,
            false,
        );
        assert_eq!(st.strategy, SplitStrategy::Heading1);
        assert_eq!(st.splits.len(), 3);
        assert!(st.keep_preamble);
        assert!(st.front_matter_page_range().is_some());
        assert_eq!(st.master_filename, "Book_master.docx");
        assert_eq!(st.view_mode, PreviewViewMode::AllPages);

        // Continuation page at index 2 (inserted right after block 1) must reject split toggle.
        let cont_page_idx = st
            .page_infos
            .iter()
            .position(|p| p.is_continuation_only)
            .expect("continuation page");
        assert!(st.toggle_split_at_page(cont_page_idx, cat).is_err());

        // Valid non-continuation page toggles split on and off.
        let valid_page = st
            .page_infos
            .iter()
            .position(|p| !p.is_continuation_only && p.first_new_block_idx.is_some() && st.split_index_for_page(p.page_index).is_none())
            .expect("non-split valid page");
        assert_eq!(st.toggle_split_at_page(valid_page, cat), Ok(true));
        assert_eq!(st.strategy, SplitStrategy::Custom);
        assert_eq!(st.splits.len(), 4);
        assert_eq!(st.toggle_split_at_page(valid_page, cat), Ok(false));
        assert_eq!(st.splits.len(), 3);

        // Shift first split backward onto page 0 (preamble) and forward back.
        assert!(st.can_shift_split(0, -1));
        assert!(st.shift_split_by_pages(0, -1));
        assert_eq!(st.splits[0].start_block_idx, 0);
        assert!(st.shift_split_by_pages(0, 1));
        assert_eq!(st.splits[0].start_block_idx, 1);

        // Reset to suggested restores recommended splits and strategy.
        st.select_strategy(SplitStrategy::PageInterval(4));
        assert_eq!(st.strategy, SplitStrategy::PageInterval(4));
        st.reset_to_suggested();
        assert_eq!(st.strategy, SplitStrategy::Heading1);
        assert_eq!(st.splits.len(), 3);

        // Layout-None fallback must initialize cleanly without panicking.
        let no_layout = ConvertToMasterDialogState::from_parts(
            pkg,
            None,
            fonts,
            None,
            false,
            false,
        );
        assert_eq!(no_layout.splits.len(), 3);
        assert!(no_layout.page_infos.is_empty());
        assert_eq!(no_layout.master_filename, "MasterDocument.docx");
    }

    #[test]
    fn dialog_state_enforces_64_cap_validation_collision_and_folder_layouts() {
        let pkg = Arc::new(build_heading_pkg(65, 1));
        let layout = Arc::new(build_layout_for_pkg(&pkg, None));
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let cat = catalog(Locale::En);

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rocx-cm-validate-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let source_path = dir.join("Thesis.docx");
        std::fs::write(&source_path, b"placeholder").unwrap();

        let mut st = ConvertToMasterDialogState::from_parts(
            pkg,
            Some(layout),
            fonts,
            Some(source_path.clone()),
            false,
            false,
        );
        // Large doc (>64 pages) defaults to SplitBoundaries and thins to 64.
        assert_eq!(st.view_mode, PreviewViewMode::SplitBoundaries);
        assert_eq!(st.splits.len(), MAX_MASTER_SUBDOCS);

        // Trying to add a 65th split is rejected cleanly.
        let non_split_page = st
            .page_infos
            .iter()
            .position(|p| !p.is_continuation_only && st.split_index_for_page(p.page_index).is_none())
            .expect("extra page");
        let cap_err = st.toggle_split_at_page(non_split_page, cat).unwrap_err();
        assert!(cap_err.contains("64"));

        // Folder layout switching updates planned paths live.
        st.set_folder_layout(MasterFolderLayout::SameFolder);
        let p_same = st.planned_paths.as_ref().unwrap();
        assert_eq!(p_same.master_dir, dir);
        assert_eq!(p_same.subdoc_dir, dir);

        st.set_folder_layout(MasterFolderLayout::AllInSubfolder);
        let p_all = st.planned_paths.as_ref().unwrap();
        assert_eq!(p_all.master_dir, dir.join("master_document"));
        assert_eq!(p_all.subdoc_dir, dir.join("master_document"));

        // Source file collision must be rejected even if overwrite_existing is true.
        st.set_folder_layout(MasterFolderLayout::SameFolder);
        st.master_filename = "Thesis.docx".to_owned();
        st.overwrite_existing = true;
        assert_eq!(
            st.validate(cat),
            Err(cat.translate("dialogs.convertMaster.errorOriginalCollision"))
        );

        // Existing target file is rejected when overwrite_existing is false, allowed when true.
        st.master_filename = "Thesis_master.docx".to_owned();
        std::fs::write(dir.join("Thesis_master.docx"), b"existing").unwrap();
        st.overwrite_existing = false;
        assert_eq!(
            st.validate(cat),
            Err(cat.translate("dialogs.convertMaster.errorExists"))
        );
        st.overwrite_existing = true;
        assert!(st.validate(cat).is_ok());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn post_load_offer_evaluates_once_and_respects_template_and_suppression_guards() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rocx-cm-offer-{nanos}"));
        let profile = ProfilePaths::from_root(&dir);
        let settings = profile.ensure_initialized().unwrap();

        let pkg = build_heading_pkg(4, 200);
        let session = EditorSession::from_package(
            pkg,
            Some(dir.join("BigReport.docx")),
            SessionConfig {
                discovery_mode: DiscoveryMode::BundledOnly,
                ..SessionConfig::default()
            },
        )
        .unwrap();

        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        state.chrome.start_screen.visible = false;
        state.chrome.active_dialog = ActiveDialog::None;

        // First evaluation evaluates and marks last_master_offer_evaluated_doc_id.
        let doc_id = state.session.document_id().clone();
        let first = evaluate_master_conversion_offer(&mut state);
        assert!(first.is_some());
        assert_eq!(state.last_master_offer_evaluated_doc_id, Some(doc_id));

        // Second evaluation for same document returns None (evaluated at most once).
        assert!(evaluate_master_conversion_offer(&mut state).is_none());

        // Resetting evaluated doc id with suppression enabled returns None.
        state.last_master_offer_evaluated_doc_id = None;
        state.settings.suppress_master_doc_conversion_prompt = true;
        assert!(evaluate_master_conversion_offer(&mut state).is_none());

        // Resetting with LargeDocuments disabled returns None.
        state.last_master_offer_evaluated_doc_id = None;
        state.settings.suppress_master_doc_conversion_prompt = false;
        state
            .chrome
            .feature_visibility
            .set_enabled(FeatureGroup::LargeDocuments, false);
        assert!(evaluate_master_conversion_offer(&mut state).is_none());

        // .dotx template path is never offered conversion.
        state
            .chrome
            .feature_visibility
            .set_enabled(FeatureGroup::LargeDocuments, true);
        let tpl_pkg = build_heading_pkg(4, 200);
        let tpl_session = EditorSession::from_package(
            tpl_pkg,
            Some(dir.join("Template.dotx")),
            SessionConfig {
                discovery_mode: DiscoveryMode::BundledOnly,
                ..SessionConfig::default()
            },
        )
        .unwrap();
        let mut tpl_state = DocumentWindowState::from_startup(
            tpl_session,
            ProfilePaths::from_root(&dir),
            crate::profile::DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        tpl_state.chrome.start_screen.visible = false;
        tpl_state.chrome.active_dialog = ActiveDialog::None;
        assert!(evaluate_master_conversion_offer(&mut tpl_state).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn execute_master_conversion_snapshot_writes_copy_without_modifying_source() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rocx-cm-exec-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let source_path = dir.join("Original.docx");
        let pkg = build_heading_pkg(2, 2);
        let orig_bytes = pkg.to_bytes().unwrap();
        std::fs::write(&source_path, &orig_bytes).unwrap();

        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let st = ConvertToMasterDialogState::from_parts(
            Arc::new(pkg.clone()),
            None,
            Arc::clone(&fonts),
            Some(source_path.clone()),
            false,
            false,
        );
        let sandbox = rocx_commands::PathSandbox::unrestricted();
        let (master_path, subdoc_count) = super::execute_master_conversion_snapshot(
            &pkg,
            Some(source_path.clone()),
            fonts,
            sandbox,
            st.to_command_params(),
        )
        .expect("conversion succeeds");

        assert_eq!(subdoc_count, 2);
        assert!(master_path.is_file());
        assert_eq!(std::fs::read(&source_path).unwrap(), orig_bytes);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
