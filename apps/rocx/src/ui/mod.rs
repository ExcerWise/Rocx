//! Incremental GPUI window shell (`AppWorkspaceView`) for `Rocx` (`R1`, `R2`).

pub mod banners;
pub mod canvas;
mod canvas_interaction;
pub mod classic;
pub mod dialogs;
pub mod document_library;
pub mod help;
pub mod image_pane;
pub mod keytips;
pub mod live_preview;
pub mod mini_toolbar;
pub mod object_navigator;
pub mod outline_view;
pub mod print_preview;
pub mod regex_help;
pub mod review_panes;
pub mod ribbon;
pub mod side_panes;
pub mod slot_widgets;
pub mod splash;
pub mod start_screen;
pub mod status_bar;
pub mod table_handles;
pub mod table_pane;
pub mod template_previews;
pub mod theme;
pub mod toolbar_layout;
pub mod version_pane;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::base::{LayoutDirection, LogicalStyledExt as _};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::slider::{SliderEvent, SliderState};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Bounds, Context, CursorStyle, DismissEvent,
    DragMoveEvent, Entity, ExternalPaths, FocusHandle, FocusOutEvent, Focusable, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, KeyUpEvent, Modifiers,
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point,
    Render, Role, ScrollHandle, Stateful, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, TitlebarOptions, Window, WindowBounds, WindowOptions, canvas, div, point,
    px, size,
};
use rocx_commands::{
    ChromeMode, CommandRequest, DocumentSelection, EditorSession, FindMatch, FormatPainterState,
    KeyPlatform, SessionConfig, WordCountStats, compute_selection_word_count, compute_word_count,
};
use rocx_contracts::{
    AuthorColorIndex, CommandId, DocumentViewMode, FindMatchMode, ImageColorMode, MarkupViewMode,
    NodeId, PageSpreadMode, PaneDockSide, PrintPreviewGrid, RevisionChangeId, RevisionId,
    RulerTabAlignment, SplitViewMode, UiScale, UiThemePreference,
};
use rocx_fonts::DiscoveryMode;
use rocx_i18n::{Locale, TextDirection, catalog};
use rocx_io::FormatId;
use rocx_layout::{CaretPosition, DocumentLayout, PageCommentAnchor, PageLayout};
use rocx_paint_ir::Rgba8;
use rocx_paint_ir::painter::PaintOptions;
use rocx_recovery::{DocumentId, RecoveryHandle};
use rocx_render::{FontRegistryGlyphProvider, TileRequest, rasterize_page_tile};
use rocx_review::{CommentService, CommentThread, RevisionInventory};
use rocx_store::{
    HistoryGroup, NodeKind, OoxmlNode, OoxmlPackage, OoxmlProperty, StoryScope,
    TemplateUpdateOutcome, TransactionOptions, TreeDocOp, embedded_default_normal_dotx_for_lang,
    gallery_template_metadata_by_filename, ops::find_element_in_part,
    project_final_paragraph_text, read_tracking_settings, settings_part_id,
};
use serde_json::{Value, json};

use crate::a11y_bridge::{
    A11yLiveAnnouncer, A11yLivePriority, A11yLiveRegionElement, WorkspaceA11yAnnouncementTracker,
    WorkspaceA11yObservation, build_toggle_slot_announcement,
};
use crate::chrome_router::{
    ChromeActivationResult, ChromeHostCallbacks, HostChromeRouter, HostRequestedAction,
    localized_command_error, localized_session_command_error,
};
use crate::control_bridge::ControlBridge;
use crate::document_library::transfers;
use crate::document_library::{
    DocumentLibraryModel, DocumentLibrarySearchScope, LibraryScanProgress, LibraryTextCache,
    ScannedLibraryRoot, add_library_folder, build_document_library_model,
    collect_all_scanned_paths, compile_library_matcher, confirmed_missing, hide_documents,
    remove_library_folder, remove_library_section, scan_library_with_exclusions,
    search_library_content_batch, show_documents, toggle_folder_collapsed,
    toggle_folder_show_hidden,
};
use crate::feature_groups::FeatureGroup;
use crate::keymap_bridge::{
    KeyDispatch, current_key_platform, is_escape_key, translate_keystroke_with_keymap,
};
use crate::limits::{DEFAULT_WINDOW_HEIGHT_PX, DEFAULT_WINDOW_WIDTH_PX, MAX_LIBRARY_PREVIEWS};
use crate::measurement::MeasurementSystem;
use crate::native_io::{
    FileDialogKind, NativeIoError, SaveOutcome, SdiLaunchSpec, build_async_file_dialog,
    default_docx_save_target, default_export_target, default_save_target_for_session,
    execute_apply_concordance, execute_export, execute_import_styles, execute_insert_image,
    execute_new_blank_document, execute_new_from_template, execute_open_file,
    execute_open_file_as_copy, execute_open_file_with_retry, execute_replace_image,
    execute_save_as_detailed, execute_save_direct_detailed, is_hwpx_path, is_markdown_path,
    is_odt_path, resolve_master_subdoc_target, sdi_spec_from_state, spawn_sdi_window,
};
use crate::profile::{
    DocumentPreviewSize, sync_profile_custom_dictionary, sync_profile_proofing_settings,
    sync_profile_user_dictionaries,
};
use crate::recovery_bridge::{
    RecoveryCoordinator, discard_recoverable_draft_in_sandbox, recovery_dir_allowed_by_sandbox,
    restore_draft_as_untitled_in_sandbox, scan_recoverable_drafts_in_sandbox,
};
use crate::state::{
    ActiveDialog, ActivePanel, DesktopChromeState, DocumentWindowState, ExportLossMode,
    MarkdownSaveMode, OdtSaveMode, PendingLifecycleAction, SplitPaneFocus,
};
use crate::tile_cache::{
    PagePaintCache, PlannerPageBounds, RenderOrTileError, ScheduledTile, ThumbnailCache,
    ThumbnailKey, TileCache, TileKey, effective_raster_scale, plan_visible_tiles_with_paint_cache,
    rgba_tile_into_render_image, scale_key_milli, visible_page_indices_for_viewport,
    visible_thumbnail_grid_range,
};
use crate::ui::banners::{
    BannerKind, DocumentBanner, collect_document_banners, detect_missing_fonts,
    render_document_banners,
};
#[cfg(test)]
use crate::ui::canvas::{CanvasCommentBalloon, layout_margin_comment_balloons};
use crate::ui::canvas::{
    CanvasCommentIcon, CanvasRenderFrame, DocumentCanvasView, DocumentViewportGeometry,
    DocumentWorkspaceProps, PageDirection, PaintTileSlice, RULER_THICKNESS_PX, RulerDragGuide,
    RulerDragState, RulerState, RulerUnit, SCROLLBAR_THICKNESS_PX, ViewportLayoutConfig,
    expanded_uncropped_drawing_rect, hit_test_and_select_at_page_point,
    inject_os_clipboard_if_needed, is_canvas_read_only, is_ruler_read_only,
    layout_page_border_comment_icons, next_ruler_tab_alignment, render_document_workspace,
    resolve_pane_ruler_page_index, selected_drawing_crop_fraction, selected_drawing_rect,
    sync_os_clipboard_after_copy,
};
use crate::ui::canvas_interaction::hit_test_subdocument_at_page_point;
pub use crate::ui::canvas::{
    DroppedPathRejectionReason, DroppedPathsPlan, MAX_EXTERNAL_DROP_FILE_BYTES,
    RejectedDroppedPath, classify_dropped_paths, format_rejected_drops_banner,
};
use crate::ui::classic::{
    ClassicChromeProps, ClassicMenuBuildData, ClassicMenuCallbacks, ClassicMenuHostState,
    ClassicMenuWorkspaceInputs, MenuBarNavOutcome, build_classic_popup_menu, render_classic_chrome,
    toggle_classic_toolbar_visibility,
};
use crate::ui::document_library::{
    DocumentLibraryCallbacks, DocumentLibraryProps, LibraryLayout, render_document_library,
};
use crate::ui::help::{
    HELP_PRIORITY_CONTAINER, HELP_PRIORITY_REGION, HelpHitRegistry, HelpPickClickOutcome,
    HelpPickOverlayProps, HelpPickState, HelpTarget, WorkspaceHelpRegion, render_help_pick_overlay,
    wrap_help_flex_region, wrap_help_target,
};
use crate::ui::image_pane::{ImagePaneProps, ImageSidebarModel, ImageWrapStyle};
use crate::ui::keytips::{
    AltPressTracker, KeyTipLayer, KeyTipState, KeyTipStepOutcome, WorkspaceFocusRegion,
    WorkspaceRegionAvailability, classic_menu_index_for_mnemonic, cycle_workspace_region,
    workspace_landmark_announcement,
};
use crate::ui::live_preview::{
    LIVE_PREVIEW_DEBOUNCE_MS, LivePreviewAction, LivePreviewController, LivePreviewDispatcher,
    LivePreviewTarget, supports_live_preview_view_mode,
};
use crate::ui::mini_toolbar::{
    FloatingMiniToolbarState, MINI_TOOLBAR_SIZE_PX, MiniToolbarProps, render_floating_mini_toolbar,
};
use crate::ui::object_navigator::{
    NavigatorObjectItem, NavigatorObjectKind, ObjectNavigatorModel, collect_object_navigator,
    jump_to_navigator_object,
};
use crate::ui::outline_view::{
    OutlineWorkspaceProps, build_outline_rows_localized, compute_utf16_text_diff,
    render_outline_workspace, resolve_selected_outline_row_id,
};
use crate::ui::print_preview::{
    PrintPreviewToolbarProps, preview_viewport_config, print_preview_paint_options,
    render_print_preview_workspace, step_preview_page,
};
use crate::ui::review_panes::{
    CommentsPaneModel, CommentsPaneProps, ReviewingPaneModel, ReviewingPaneProps,
    create_comment_command, delete_comment_command, edit_comment_command, jump_to_change_group,
    jump_to_comment, reply_comment_command, resolve_comment_command,
};
use crate::ui::ribbon::{
    BackstageProps, BackstageTemplateCard, CachedPackageChromeMeta, NavigationOutlineModel,
    NavigationTabKind, PageThumbnailItem, PageThumbnailViewport, QatHeaderProps, QuickFindRequest,
    ReadModeBarProps, RibbonRenderProps, SidePaneProps, StyleInspectorSummary,
    THUMBNAIL_COL_GAP_PX, THUMBNAIL_MAX_PREVIEW_HEIGHT_PX, THUMBNAIL_MAX_PREVIEW_WIDTH_PX,
    THUMBNAIL_ROW_GAP_PX, THUMBNAIL_TILE_WIDTH_PX, backstage_update_template_payload,
    build_style_inspector_summary_with_cascade, collect_navigation_outline_with_stats,
    compute_quick_find_matches, filter_recent_files_for_sandbox, jump_caret_to_heading,
    jump_caret_to_page, jump_selection_to_find_match,
    load_backstage_personal_templates_for_language, render_file_backstage,
    render_full_screen_exit_pill, render_qat_title_header, render_read_mode_top_bar,
    render_ribbon_tabs_and_strip, thumbnail_columns_for_width,
};
use crate::ui::side_panes::{
    DEFAULT_PANE_WIDTH_PX, DetachedPaneProps, DetachedWindowBounds, DockPaneFrameProps,
    DockSplitterProps, MAX_PANE_WIDTH_PX, MIN_PANE_WIDTH_PX, PaneDockLayout,
    PaneSlotActionCallbacks, TableCaretPanelTracker, reconcile_image_selection_layout,
    reconcile_table_caret_layout, render_detached_pane, render_dock_splitter, render_docked_pane,
    splitter_width_delta,
};
use crate::ui::slot_widgets::{
    SlotDispatcher, SlotRenderContext, StyleQuickPick, active_theme_preset_ids,
    collect_font_family_catalog, collect_package_font_names,
    collect_style_quick_picks_with_cascade, lucide_15_icon,
};
use crate::ui::start_screen::{
    StartScreenCategory, StartScreenProps, build_start_screen_model_with_previews,
    render_start_screen,
};
use crate::ui::status_bar::{
    CaretFormattingCache, CaretResolvedFormatting, StatusBarModel, StatusBarRenderProps,
    render_status_bar,
};
use crate::ui::table_handles::{
    active_table_id_in_layout, extract_visible_table_handles, is_table_handles_suppressed,
};
use crate::ui::table_pane::{TablePaneProps, TableSidebarModel, active_table_node_id};
use crate::ui::template_previews::{
    MAX_TEMPLATE_PREVIEWS, TEMPLATE_THUMBNAIL_HEIGHT_PX, TEMPLATE_THUMBNAIL_WIDTH_PX,
    TemplatePreviewCache, TemplatePreviewEntry, TemplatePreviewKey,
    load_or_render_recent_thumbnail, load_or_render_template_thumbnail,
    probe_template_preview_key, render_template_first_page_rgba,
    template_thumbnail_into_render_image,
};
use crate::ui::theme::{ChromeUiTokens, DocumentSurfaceTokens};
pub use crate::ui::theme::{apply_ui_scale, ui_scale_rem_and_font_size_px};
use crate::ui::toolbar_layout::{
    ToolbarCustomizeCallbacks, ToolbarDragState, ToolbarItemBoundsMap, compute_drop_index,
    render_toolbar_drag_badge,
};
use crate::ui::version_pane::{VersionHistoryPaneModel, VersionHistoryPaneProps};

fn collect_hf_overlays_for_pages(
    session: &EditorSession,
    layout: &rocx_layout::DocumentLayout,
    vis_pages: &[usize],
) -> Vec<crate::ui::canvas::HeaderFooterCanvasOverlay> {
    if session.view_mode() != DocumentViewMode::PrintLayout {
        return Vec::new();
    }
    let active_story = session.selection().story();
    let mut by_sec = BTreeMap::new();
    vis_pages
        .iter()
        .filter_map(|&pidx| layout.pages.get(pidx))
        .map(|page| {
            let summary = by_sec.entry(page.section_index).or_insert_with(|| {
                rocx_store::read_section_hf_state(session.package(), page.section_index)
            });
            crate::ui::canvas::compute_header_footer_pill_rects(page, active_story, summary)
        })
        .collect()
}

/// Live background AutoRecover worker and loopback TCP control bridge owned by a window.
#[derive(Default)]
pub struct WorkspaceRuntime {
    pub recovery: Option<RecoveryCoordinator>,
    pub control: Option<ControlBridge>,
}

impl Drop for WorkspaceRuntime {
    fn drop(&mut self) {
        if let Some(mut control) = self.control.take() {
            control.shutdown();
        }
        if let Some(recovery) = self.recovery.take() {
            recovery.shutdown();
        }
    }
}

#[derive(Clone, PartialEq)]
struct CanvasPipelineKey {
    doc_id: DocumentId,
    revision: RevisionId,
    preview_gen: Option<u64>,
    story: rocx_store::StoryScope,
    sel_anchor: CaretPosition,
    sel_focus: CaretPosition,
    sel_drawing: Option<NodeId>,
    sel_table_cells: Vec<NodeId>,
    sel_sdt: Option<NodeId>,
    ime_preedit: Option<(NodeId, u32, u32)>,
    scroll_bits: (u32, u32),
    split_scroll_bits: (u32, u32),
    vp_bits: (u64, u64, u64, u32),
    split_vp_bits: (u64, u64),
    show_ruler: bool,
    dark_canvas: bool,
    ui_is_dark: bool,
    view_mode: DocumentViewMode,
    page_spread_mode: PageSpreadMode,
    hide_whitespace: bool,
    direction: TextDirection,
    locale: Locale,
    image_crop_mode: bool,
    ruler_drag: Option<RulerDragState>,
    ruler_tab_alignment: RulerTabAlignment,
    active_comment_id: Option<String>,
    markup_mode: MarkupViewMode,
    markup_filter_hash: u64,
    show_paragraph_marks: bool,
    show_gridlines: bool,
    show_baseline_grid: bool,
    show_boundaries: bool,
    show_style_spotlight: bool,
    show_language_tags: bool,
    form_design_mode: bool,
    grid_config: rocx_contracts::GridConfig,
    show_redaction_preview: bool,
    redaction_count: usize,
    print_preview_page: usize,
    print_preview_grid: PrintPreviewGrid,
    active_split_pane: SplitPaneFocus,
    split_view_active: bool,
    split_view_mode: SplitViewMode,
    split_ratio_bits: u32,
}

type InspectorCacheKey = (
    DocumentId,
    RevisionId,
    CaretPosition,
    CaretPosition,
    Locale,
    Option<Vec<OoxmlProperty>>,
);

type RulerCacheKey = (
    DocumentId,
    RevisionId,
    NodeId,
    Locale,
    usize,
    RulerTabAlignment,
);

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReviewUiKey {
    doc_id: DocumentId,
    revision: RevisionId,
    markup_mode: MarkupViewMode,
    markup_filter_hash: u64,
    active_change_id: Option<RevisionChangeId>,
    active_comment_id: Option<String>,
    locale: Locale,
    layout_ptr: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct VersionPaneKey {
    doc_id: DocumentId,
    source_path: Option<PathBuf>,
    locale: Locale,
    can_save_named: bool,
    can_restore: bool,
    epoch: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CommentBalloonCacheKey {
    doc_id: DocumentId,
    revision: RevisionId,
    layout_ptr: usize,
    viewport_width_bits: u64,
    zoom_bits: u64,
    scale_bits: u32,
    markup_mode: MarkupViewMode,
    markup_filter_hash: u64,
    active_comment_id: Option<String>,
    is_rtl: bool,
    viewport_config: ViewportLayoutConfig,
}

/// Unified memoized cache for revision inventory, comment threads, side-pane models, and margin balloons.
#[derive(Debug, Default)]
pub(crate) struct ReviewUiCache {
    inv_key: Option<(DocumentId, RevisionId)>,
    inventory: RevisionInventory,
    reviewers: Vec<String>,
    author_colors: BTreeMap<String, AuthorColorIndex>,
    comment_threads: Vec<CommentThread>,
    ui_key: Option<ReviewUiKey>,
    comments_model: CommentsPaneModel,
    reviewing_model: ReviewingPaneModel,
    #[cfg(test)]
    balloon_key: Option<CommentBalloonCacheKey>,
    #[cfg(test)]
    comment_balloons: Vec<CanvasCommentBalloon>,
    icon_key: Option<CommentBalloonCacheKey>,
    comment_icons: Vec<CanvasCommentIcon>,
    #[cfg(test)]
    scans: usize,
    #[cfg(test)]
    model_rebuilds: usize,
    #[cfg(test)]
    balloon_layouts: usize,
}

impl ReviewUiCache {
    /// Synchronizes cached inventory and side-pane models using `session`'s cached layout, if present.
    pub(crate) fn sync(
        &mut self,
        session: &EditorSession,
    ) -> (&[String], &BTreeMap<String, AuthorColorIndex>) {
        self.sync_with_layout(session, session.cached_layout())
    }

    /// Synchronizes cached inventory on `(DocumentId, RevisionId)` and pane models on the full UI key.
    pub(crate) fn sync_with_layout(
        &mut self,
        session: &EditorSession,
        layout: Option<&Arc<DocumentLayout>>,
    ) -> (&[String], &BTreeMap<String, AuthorColorIndex>) {
        let rev_key = (session.document_id().clone(), session.store().revision());
        if self.inv_key.as_ref() != Some(&rev_key) {
            self.rescan_inventory_and_threads(session);
            self.inv_key = Some(rev_key.clone());
            self.ui_key = None;
            #[cfg(test)]
            {
                self.balloon_key = None;
            }
            self.icon_key = None;
            #[cfg(test)]
            {
                self.scans = self.scans.saturating_add(1);
            }
        }

        let next_ui_key = ReviewUiKey {
            doc_id: rev_key.0,
            revision: rev_key.1,
            markup_mode: session.markup_mode(),
            markup_filter_hash: session.markup_filter().fingerprint(),
            active_change_id: session.active_change_id(),
            active_comment_id: session.active_comment_id().map(str::to_owned),
            locale: session.locale(),
            layout_ptr: layout.map_or(0usize, |arc| Arc::as_ptr(arc) as usize),
        };
        if self.ui_key.as_ref() != Some(&next_ui_key) {
            project_thread_anchors_from_layout(&mut self.comment_threads, layout.map(Arc::as_ref));
            self.comments_model = CommentsPaneModel::from_threads(
                session,
                &self.comment_threads,
                &self.author_colors,
            );
            self.reviewing_model = ReviewingPaneModel::from_inventory(session, &self.inventory);
            self.ui_key = Some(next_ui_key);
            #[cfg(test)]
            {
                self.model_rebuilds = self.model_rebuilds.saturating_add(1);
            }
        }
        (&self.reviewers, &self.author_colors)
    }

    /// Returns memoized laid-out margin comment balloons for `(layout, geometry)` and current view filters.
    #[cfg(test)]
    pub(crate) fn sync_balloons(
        &mut self,
        session: &EditorSession,
        layout: &Arc<DocumentLayout>,
        geometry: &DocumentViewportGeometry,
    ) -> Vec<CanvasCommentBalloon> {
        let key = CommentBalloonCacheKey {
            doc_id: session.document_id().clone(),
            revision: session.store().revision(),
            layout_ptr: Arc::as_ptr(layout) as usize,
            viewport_width_bits: geometry.total_width_px.to_bits(),
            zoom_bits: geometry.zoom.to_bits(),
            scale_bits: geometry.scale_factor.to_bits(),
            markup_mode: session.markup_mode(),
            markup_filter_hash: session.markup_filter().fingerprint(),
            active_comment_id: session.active_comment_id().map(str::to_owned),
            is_rtl: session.direction().is_rtl(),
            viewport_config: geometry.config,
        };
        if self.balloon_key.as_ref() != Some(&key) {
            let _ = self.sync_with_layout(session, Some(layout));
            let comment_anchors: Vec<(usize, PageCommentAnchor)> = layout
                .pages
                .iter()
                .flat_map(|page| {
                    page.comment_anchors
                        .iter()
                        .cloned()
                        .map(move |anchor| (page.page_index, anchor))
                })
                .collect();
            self.comment_balloons = layout_margin_comment_balloons(
                &self.comment_threads,
                &comment_anchors,
                geometry,
                session.markup_mode(),
                session.markup_filter(),
                session.active_comment_id(),
                session.direction().is_rtl(),
            );
            self.balloon_key = Some(key);
            self.balloon_layouts = self.balloon_layouts.saturating_add(1);
        }
        self.comment_balloons.clone()
    }

    /// Returns memoized right-page-border comment icons for `(layout, geometry)` and current view filters.
    pub(crate) fn sync_comment_icons(
        &mut self,
        session: &EditorSession,
        layout: &Arc<DocumentLayout>,
        geometry: &DocumentViewportGeometry,
    ) -> Vec<CanvasCommentIcon> {
        let key = CommentBalloonCacheKey {
            doc_id: session.document_id().clone(),
            revision: session.store().revision(),
            layout_ptr: Arc::as_ptr(layout) as usize,
            viewport_width_bits: geometry.total_width_px.to_bits(),
            zoom_bits: geometry.zoom.to_bits(),
            scale_bits: geometry.scale_factor.to_bits(),
            markup_mode: session.markup_mode(),
            markup_filter_hash: session.markup_filter().fingerprint(),
            active_comment_id: session.active_comment_id().map(str::to_owned),
            is_rtl: session.direction().is_rtl(),
            viewport_config: geometry.config,
        };
        if self.icon_key.as_ref() != Some(&key) {
            let _ = self.sync_with_layout(session, Some(layout));
            let comment_anchors: Vec<(usize, PageCommentAnchor)> = layout
                .pages
                .iter()
                .flat_map(|page| {
                    page.comment_anchors
                        .iter()
                        .cloned()
                        .map(move |anchor| (page.page_index, anchor))
                })
                .collect();
            self.comment_icons = layout_page_border_comment_icons(
                &self.comment_threads,
                &comment_anchors,
                geometry,
                session.markup_mode(),
                session.markup_filter(),
                session.active_comment_id(),
            );
            self.icon_key = Some(key);
        }
        self.comment_icons.clone()
    }

    fn rescan_inventory_and_threads(&mut self, session: &EditorSession) {
        match RevisionInventory::scan(session.package()) {
            Ok(inv) => {
                let mut names: BTreeSet<String> = inv
                    .author_colors
                    .keys()
                    .filter(|name| !name.trim().is_empty())
                    .cloned()
                    .collect();
                for name in &inv.reviewers {
                    if !name.trim().is_empty() {
                        names.insert(name.clone());
                    }
                }
                self.reviewers = names.into_iter().collect();
                self.author_colors = inv.author_colors.clone();
                self.inventory = inv;
            }
            Err(_) => {
                self.inventory = RevisionInventory::default();
                self.reviewers.clear();
                self.author_colors.clear();
            }
        }
        self.comment_threads =
            CommentService::list_threads(session.package(), None).unwrap_or_default();
    }

    /// Forces a fresh `RevisionInventory`, comment-thread, model, and icon scan on the next sync.
    pub(crate) fn invalidate(&mut self) {
        self.inv_key = None;
        self.ui_key = None;
        #[cfg(test)]
        {
            self.balloon_key = None;
        }
        self.icon_key = None;
    }

    #[must_use]
    pub(crate) fn reviewers(&self) -> &[String] {
        &self.reviewers
    }

    #[must_use]
    pub(crate) fn author_colors(&self) -> &BTreeMap<String, AuthorColorIndex> {
        &self.author_colors
    }

    #[must_use]
    pub(crate) fn comment_threads(&self) -> &[CommentThread] {
        &self.comment_threads
    }

    #[must_use]
    pub(crate) const fn comments_model(&self) -> &CommentsPaneModel {
        &self.comments_model
    }

    #[must_use]
    pub(crate) const fn reviewing_model(&self) -> &ReviewingPaneModel {
        &self.reviewing_model
    }

    #[cfg(test)]
    pub(crate) const fn scan_count(&self) -> usize {
        self.scans
    }

    #[cfg(test)]
    pub(crate) const fn model_rebuild_count(&self) -> usize {
        self.model_rebuilds
    }

    #[cfg(test)]
    pub(crate) const fn balloon_layout_count(&self) -> usize {
        self.balloon_layouts
    }
}

fn project_thread_anchors_from_layout(
    threads: &mut [CommentThread],
    layout: Option<&DocumentLayout>,
) {
    let mut anchors: BTreeMap<&str, (usize, f64)> = BTreeMap::new();
    if let Some(doc_layout) = layout {
        for page in doc_layout.pages.iter() {
            for anchor in &page.comment_anchors {
                anchors
                    .entry(anchor.comment_id.as_str())
                    .or_insert((page.page_index, anchor.anchor_y_pt));
            }
        }
    }
    for thread in threads {
        if let Some((page_index, y_pt)) = anchors.get(thread.root.id.as_str()).copied() {
            thread.anchor_page = Some(page_index);
            thread.anchor_y_pt = Some(y_pt);
        } else {
            thread.anchor_page = None;
            thread.anchor_y_pt = None;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct DockResizeDragState {
    dock: PaneDockSide,
    start_pointer_x_px: f32,
    start_width_px: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DetachedDragKind {
    Move,
    Resize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct DetachedPaneDragState {
    kind: DetachedDragKind,
    start_pointer_px: (f32, f32),
    start_bounds: DetachedWindowBounds,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GeometryCacheKey {
    layout_ptr: usize,
    revision: RevisionId,
    preview_gen: Option<u64>,
    page_count: usize,
    viewport_width_bits: u64,
    zoom_bits: u64,
    os_scale_bits: u32,
    config: ViewportLayoutConfig,
}

/// Returns `true` when periodic `.docx` auto-save should execute without prompting.
pub(crate) fn should_auto_save_docx(
    interval: crate::profile::AutoSaveInterval,
    dirty: bool,
    requires_save_as: bool,
    opened_format: rocx_io::FormatId,
    is_read_only: bool,
    async_file_dialog_active: bool,
) -> bool {
    interval.duration().is_some()
        && dirty
        && !requires_save_as
        && opened_format == rocx_io::FormatId::Docx
        && !is_read_only
        && !async_file_dialog_active
}

/// Root GPUI workspace view hosting one SDI document window (`R1`).
pub struct AppWorkspaceView {
    pub(crate) state: DocumentWindowState,
    runtime: WorkspaceRuntime,
    focus_handle: FocusHandle,
    chrome_focus_handle: FocusHandle,
    left_pane_focus_handle: FocusHandle,
    right_pane_focus_handle: FocusHandle,
    status_bar_focus_handle: FocusHandle,
    pub(crate) scroll_handle: ScrollHandle,
    pub(crate) split_scroll_handle: ScrollHandle,
    pub(crate) canvas_view: Entity<DocumentCanvasView>,
    pub(crate) split_canvas_view: Entity<DocumentCanvasView>,
    split_container_bounds: Rc<Cell<Bounds<Pixels>>>,
    split_drag_active: bool,
    workspace_split_bounds: Rc<Cell<Bounds<Pixels>>>,
    dock_resize_drag: Option<DockResizeDragState>,
    detached_pane_drag: Option<DetachedPaneDragState>,
    toolbar_drag: Option<ToolbarDragState>,
    toolbar_item_bounds: ToolbarItemBoundsMap,
    external_drag_active: bool,
    last_synced_full_screen: bool,
    last_applied_theme: Option<UiThemePreference>,
    pub(crate) last_applied_ui_scale: Option<UiScale>,
    pub(crate) keytips: KeyTipState,
    pub(crate) alt_tracker: AltPressTracker,
    pub(crate) classic_menu: ClassicMenuHostState,
    tile_cache: TileCache,
    paint_cache: PagePaintCache,
    geometry_cache: Option<(
        GeometryCacheKey,
        DocumentViewportGeometry,
        Arc<[PlannerPageBounds]>,
    )>,
    pub(crate) ruler_drag: Option<RulerDragState>,
    pub(crate) ruler_context_menu: Option<canvas::HorizontalRulerContextMenuState>,
    last_ruler_key: Option<RulerCacheKey>,
    last_ruler: Option<RulerState>,
    last_split_ruler: Option<RulerState>,
    horizontal_ruler_bounds: Rc<Cell<Bounds<Pixels>>>,
    vertical_ruler_bounds: Rc<Cell<Bounds<Pixels>>>,
    split_horizontal_ruler_bounds: Rc<Cell<Bounds<Pixels>>>,
    split_vertical_ruler_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(crate) ruler_tab_alignment: RulerTabAlignment,
    last_os_scale: f32,
    missing_fonts_key: Option<(DocumentId, RevisionId)>,
    missing_fonts: Vec<String>,
    smoke_exit_ms: Option<u64>,
    smoke_scheduled: bool,
    close_guard_registered: bool,
    help_pick: HelpPickState,
    help_hit_registry: HelpHitRegistry,
    help_activation_sub: Option<Subscription>,
    pub(crate) regex_help_window: Option<regex_help::RegexHelpWindowHandle>,
    initial_focus_set: bool,
    recovery_scan_started: bool,
    startup_update_check_started: bool,
    control_poller_started: bool,
    async_file_dialog_active: bool,
    zoom_slider: Entity<SliderState>,
    find_input: Option<Entity<InputState>>,
    start_screen_search_input: Option<Entity<InputState>>,
    document_library_search_input: Option<Entity<InputState>>,
    nav_tab: NavigationTabKind,
    find_query: String,
    find_match_case: bool,
    find_whole_word: bool,
    find_match_mode: FindMatchMode,
    find_search_comments: bool,
    find_error: Option<String>,
    find_key: Option<(
        DocumentId,
        RevisionId,
        String,
        bool,
        bool,
        FindMatchMode,
        bool,
    )>,
    find_matches: Vec<FindMatch>,
    active_find_index: usize,
    system_fonts_cache: Option<Vec<String>>,
    font_catalog_key: Option<(DocumentId, RevisionId)>,
    pub(crate) font_catalog: Arc<[String]>,
    package_chrome_meta_key: Option<(DocumentId, RevisionId, usize)>,
    package_chrome_meta: CachedPackageChromeMeta,
    filtered_recent_key: Option<(Vec<PathBuf>, bool)>,
    recent_list_visible: bool,
    filtered_recent_files: Vec<PathBuf>,
    last_canvas_pipeline_key: Option<CanvasPipelineKey>,
    last_workspace_props: Option<DocumentWorkspaceProps>,
    style_catalog_key: Option<(DocumentId, RevisionId)>,
    style_catalog: Vec<StyleQuickPick>,
    nav_outline_key: Option<(DocumentId, RevisionId)>,
    nav_outline: NavigationOutlineModel,
    object_navigator: ObjectNavigatorModel,
    collapsed_object_kinds: BTreeSet<NavigatorObjectKind>,
    word_count_key: Option<(DocumentId, RevisionId, CaretPosition, CaretPosition)>,
    word_count_doc_cache: Option<(DocumentId, RevisionId, WordCountStats)>,
    word_count: WordCountStats,
    caret_cache: CaretFormattingCache,
    review_ui_cache: ReviewUiCache,
    version_pane_key: Option<VersionPaneKey>,
    version_pane_model: VersionHistoryPaneModel,
    version_refresh_epoch: u64,
    version_rename_input: Option<Entity<InputState>>,
    renaming_version_id: Option<String>,
    version_status_notice: Option<String>,
    version_focus_rename: bool,
    comment_composer_input: Option<Entity<InputState>>,
    comment_reply_input: Option<Entity<InputState>>,
    comment_edit_input: Option<Entity<InputState>>,
    active_reply_comment_id: Option<String>,
    editing_comment_id: Option<String>,
    pub(crate) focus_comment_composer: bool,
    pub(crate) focus_comment_thread: bool,
    inspector_key: Option<InspectorCacheKey>,
    inspector_summary: StyleInspectorSummary,
    styles_pane_filter: ribbon::StylesPaneFilter,
    styles_pane_hierarchical: bool,
    pub(crate) pending_dialog_style_id: Option<String>,
    image_pane_key: Option<(DocumentId, RevisionId, Option<NodeId>, MeasurementSystem)>,
    image_pane_model: Option<ImageSidebarModel>,
    image_width_input: Option<Entity<InputState>>,
    image_height_input: Option<Entity<InputState>>,
    image_opacity_input: Option<Entity<InputState>>,
    image_alt_text_input: Option<Entity<InputState>>,
    image_opacity_slider: Entity<SliderState>,
    image_brightness_slider: Entity<SliderState>,
    image_contrast_slider: Entity<SliderState>,
    image_saturation_slider: Entity<SliderState>,
    image_gamma_slider: Entity<SliderState>,
    image_lock_aspect: bool,
    syncing_image_controls: bool,
    opacity_drag_history_group: Option<u64>,
    effects_drag_history_group: Option<u64>,
    last_selected_drawing: Option<NodeId>,
    panel_before_image_selection: Option<ActivePanel>,
    replace_image_preserve_size: bool,
    table_pane_key: Option<(DocumentId, RevisionId, Option<NodeId>, MeasurementSystem)>,
    table_pane_model: Option<TableSidebarModel>,
    table_caret_tracker: TableCaretPanelTracker,
    a11y_announcer: A11yLiveAnnouncer,
    a11y_tracker: WorkspaceA11yAnnouncementTracker,
    backstage_templates_loaded: bool,
    home_template_language: Option<&'static str>,
    backstage_templates_lang: Option<&'static str>,
    backstage_templates: Vec<PathBuf>,
    backstage_template_keys: BTreeMap<PathBuf, Result<TemplatePreviewKey, String>>,
    template_preview_cache: TemplatePreviewCache,
    recent_preview_keys_source: Option<(Vec<PathBuf>, bool)>,
    recent_preview_keys: BTreeMap<PathBuf, Result<TemplatePreviewKey, String>>,
    recent_preview_cache: TemplatePreviewCache,
    library_scanned_roots: Vec<ScannedLibraryRoot>,
    // Multi-root searches reuse the unique queue prepared by the scan worker.
    library_search_paths: Option<Arc<Vec<PathBuf>>>,
    library_scan_generation: u64,
    library_search_debounce_task: Option<Task<()>>,
    library_search_generation: u64,
    library_content_matches: Option<BTreeSet<PathBuf>>,
    library_text_cache: Arc<std::sync::Mutex<LibraryTextCache>>,
    library_preview_keys: BTreeMap<PathBuf, (u64, Option<TemplatePreviewKey>)>,
    library_preview_cache: TemplatePreviewCache,
    library_preview_in_flight: BTreeSet<PathBuf>,
    library_model: Option<Rc<DocumentLibraryModel>>,
    library_layout: Option<Rc<LibraryLayout>>,
    library_scroll: gpui_kit::base::VirtualListScrollHandle,
    library_scan_progress: Arc<LibraryScanProgress>,
    library_undo: Vec<Vec<transfers::Transfer>>,
    live_preview_ctrl: LivePreviewController,
    live_preview_debounce_task: Option<Task<()>>,
    auto_save_interval_active: Option<crate::profile::AutoSaveInterval>,
    auto_save_task: Option<Task<()>>,
    preview_paint_cache: PagePaintCache,
    preview_tile_cache: TileCache,
    thumb_cache: ThumbnailCache,
    thumb_scroll_handle: ScrollHandle,
    thumb_doc_id: Option<DocumentId>,
    thumb_debounce_task: Option<Task<()>>,
    thumb_debounce_generation: u64,
    syncing_zoom_slider: bool,
    outline_inline_input: Option<Entity<InputState>>,
    outline_editing_node_id: Option<NodeId>,
    outline_inline_last_synced_revision: Option<RevisionId>,
    outline_focus_inline: bool,
    syncing_outline_input: bool,
    outline_edit_history_group: Option<u64>,
    pub(crate) dialog_host: dialogs::DialogHost,
    pub(crate) mini_toolbar: FloatingMiniToolbarState,
    pub(crate) pending_mini_toolbar_show: bool,
    last_mini_scroll_offset: (f32, f32),
    canvas_area_bounds: Rc<Cell<Bounds<Pixels>>>,
    ribbon_tab_bar_bounds: Rc<Cell<Bounds<Pixels>>>,
    _chrome_subscriptions: Vec<Subscription>,
}

struct ImageEffectSliders {
    brightness: Entity<SliderState>,
    contrast: Entity<SliderState>,
    saturation: Entity<SliderState>,
    gamma: Entity<SliderState>,
    subs: Vec<Subscription>,
}

/// Resolves a linked master subdocument target and spawns a new SDI window via `spawn`.
pub(crate) fn launch_master_subdoc_sdi_with(
    state: &mut DocumentWindowState,
    target_path: &str,
    spawn: impl FnOnce(&SdiLaunchSpec) -> Result<u32, NativeIoError>,
) -> bool {
    let master_source = state.session.lifecycle().source_path.as_deref();
    match resolve_master_subdoc_target(master_source, target_path) {
        Ok(resolved) => {
            let mut spec = sdi_spec_from_state(state);
            spec.open_path = Some(resolved);
            match spawn(&spec) {
                Ok(_) => {
                    state.chrome.last_status_banner = None;
                    true
                }
                Err(err) => {
                    state.chrome.last_status_banner = Some(err.to_string());
                    false
                }
            }
        }
        Err(err) => {
            state.chrome.last_status_banner = Some(err);
            false
        }
    }
}

impl AppWorkspaceView {
    /// Constructs a workspace view wrapping initial document state and optional smoke exit delay.
    #[must_use]
    pub fn new(
        state: DocumentWindowState,
        smoke_exit_ms: Option<u64>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::new_with_runtime(state, WorkspaceRuntime::default(), smoke_exit_ms, cx)
    }

    /// Constructs a workspace view with active AutoRecover and loopback TCP control runtime.
    #[must_use]
    pub fn new_with_runtime(
        mut state: DocumentWindowState,
        runtime: WorkspaceRuntime,
        smoke_exit_ms: Option<u64>,
        cx: &mut Context<Self>,
    ) -> Self {
        state.chrome.control_badge = runtime
            .control
            .as_ref()
            .map(ControlBridge::control_badge_text);
        let initial_words = compute_word_count(&state.session);
        let initial_zoom_pct = (state.session.zoom() * 100.0).round().clamp(20.0, 600.0) as f32;
        let zoom_slider = cx.new(|_| {
            SliderState::new()
                .min(20.0)
                .max(600.0)
                .step(5.0)
                .default_value(initial_zoom_pct)
        });
        let zoom_sub = cx.subscribe(&zoom_slider, |view, _, event: &SliderEvent, cx| {
            if view.syncing_zoom_slider {
                return;
            }
            let raw_pct = match event {
                SliderEvent::Change(val) | SliderEvent::Release(val) => val.end(),
            };
            let target_zoom = f64::from(raw_pct.clamp(20.0, 600.0)) / 100.0;
            if (view.state.session.zoom() - target_zoom).abs() >= 0.005 {
                let mut cb = WindowChromeCallbacks::default();
                let _ = HostChromeRouter::activate_slot(
                    &mut view.state,
                    "view.zoom",
                    Some(json!(target_zoom)),
                    &mut cb,
                );
                cx.notify();
            }
        });
        let image_opacity_slider = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(100.0)
                .step(1.0)
                .default_value(100.0)
        });
        let image_opacity_sub =
            cx.subscribe(&image_opacity_slider, |view, _, event: &SliderEvent, cx| {
                if view.syncing_image_controls {
                    return;
                }
                let (raw_pct, is_release) = match event {
                    SliderEvent::Change(val) => (val.end(), false),
                    SliderEvent::Release(val) => (val.end(), true),
                };
                let target_pct = raw_pct.round().clamp(0.0, 100.0) as i32;
                let group = *view
                    .opacity_drag_history_group
                    .get_or_insert_with(|| HistoryGroup::fresh().0);
                if let Some(ref model) = view.image_pane_model {
                    let cmd = model.opacity_command(target_pct, Some(group));
                    if view.state.session.execute_command(cmd).is_ok() {
                        view.invalidate_document_caches();
                    }
                }
                if is_release {
                    view.opacity_drag_history_group = None;
                }
                cx.notify();
            });
        let ImageEffectSliders {
            brightness: image_brightness_slider,
            contrast: image_contrast_slider,
            saturation: image_saturation_slider,
            gamma: image_gamma_slider,
            subs: effect_subs,
        } = Self::create_image_effect_sliders(cx);
        let workspace_weak = cx.entity().downgrade();
        let canvas_view = cx.new(|cx| {
            DocumentCanvasView::new_for_pane(workspace_weak.clone(), SplitPaneFocus::Top, cx)
        });
        let split_canvas_view = cx
            .new(|cx| DocumentCanvasView::new_for_pane(workspace_weak, SplitPaneFocus::Bottom, cx));
        let classic_menu = ClassicMenuHostState::new(cx);
        let has_version_store = state.session.version_store().is_some();
        let last_synced_full_screen = state.session.full_screen();
        Self {
            state,
            runtime,
            focus_handle: cx.focus_handle(),
            chrome_focus_handle: cx.focus_handle(),
            left_pane_focus_handle: cx.focus_handle(),
            right_pane_focus_handle: cx.focus_handle(),
            status_bar_focus_handle: cx.focus_handle(),
            scroll_handle: ScrollHandle::new(),
            split_scroll_handle: ScrollHandle::new(),
            canvas_view,
            split_canvas_view,
            split_container_bounds: Rc::new(Cell::new(Bounds::default())),
            split_drag_active: false,
            workspace_split_bounds: Rc::new(Cell::new(Bounds::default())),
            dock_resize_drag: None,
            detached_pane_drag: None,
            toolbar_drag: None,
            toolbar_item_bounds: Rc::new(RefCell::new(BTreeMap::new())),
            external_drag_active: false,
            last_synced_full_screen,
            last_applied_theme: None,
            last_applied_ui_scale: None,
            keytips: KeyTipState::default(),
            alt_tracker: AltPressTracker::default(),
            classic_menu,
            tile_cache: TileCache::default(),
            paint_cache: PagePaintCache::default(),
            geometry_cache: None,
            ruler_drag: None,
            ruler_context_menu: None,
            last_ruler_key: None,
            last_ruler: None,
            last_split_ruler: None,
            horizontal_ruler_bounds: Rc::new(Cell::new(Bounds::default())),
            vertical_ruler_bounds: Rc::new(Cell::new(Bounds::default())),
            split_horizontal_ruler_bounds: Rc::new(Cell::new(Bounds::default())),
            split_vertical_ruler_bounds: Rc::new(Cell::new(Bounds::default())),
            ruler_tab_alignment: RulerTabAlignment::Left,
            last_os_scale: 1.0,
            missing_fonts_key: None,
            missing_fonts: Vec::new(),
            smoke_exit_ms,
            smoke_scheduled: false,
            close_guard_registered: false,
            help_pick: HelpPickState::default(),
            help_hit_registry: HelpHitRegistry::default(),
            help_activation_sub: None,
            regex_help_window: None,
            initial_focus_set: false,
            recovery_scan_started: false,
            startup_update_check_started: false,
            control_poller_started: false,
            async_file_dialog_active: false,
            zoom_slider,
            dialog_host: dialogs::DialogHost::default(),
            find_input: None,
            start_screen_search_input: None,
            document_library_search_input: None,
            nav_tab: NavigationTabKind::Headings,
            find_query: String::new(),
            find_match_case: false,
            find_whole_word: false,
            find_match_mode: FindMatchMode::Literal,
            find_search_comments: false,
            find_error: None,
            find_key: None,
            find_matches: Vec::new(),
            active_find_index: 0,
            system_fonts_cache: None,
            font_catalog_key: None,
            font_catalog: Arc::from(Vec::new()),
            package_chrome_meta_key: None,
            package_chrome_meta: CachedPackageChromeMeta::default(),
            filtered_recent_key: None,
            recent_list_visible: false,
            filtered_recent_files: Vec::new(),
            last_canvas_pipeline_key: None,
            last_workspace_props: None,
            style_catalog_key: None,
            style_catalog: Vec::new(),
            nav_outline_key: None,
            nav_outline: NavigationOutlineModel::default(),
            object_navigator: ObjectNavigatorModel::default(),
            collapsed_object_kinds: BTreeSet::new(),
            word_count_key: None,
            word_count_doc_cache: None,
            word_count: initial_words,
            caret_cache: CaretFormattingCache::default(),
            review_ui_cache: ReviewUiCache::default(),
            version_pane_key: None,
            version_pane_model: VersionHistoryPaneModel {
                items: Vec::new(),
                has_version_store,
                can_save_named: false,
                can_restore_into_current: false,
                disabled_reason_key: None,
                disabled_reason: None,
            },
            version_refresh_epoch: 0,
            version_rename_input: None,
            renaming_version_id: None,
            version_status_notice: None,
            version_focus_rename: false,
            comment_composer_input: None,
            comment_reply_input: None,
            comment_edit_input: None,
            active_reply_comment_id: None,
            editing_comment_id: None,
            focus_comment_composer: false,
            focus_comment_thread: false,
            inspector_key: None,
            inspector_summary: StyleInspectorSummary::default(),
            styles_pane_filter: ribbon::StylesPaneFilter::All,
            styles_pane_hierarchical: false,
            pending_dialog_style_id: None,
            image_pane_key: None,
            image_pane_model: None,
            image_width_input: None,
            image_height_input: None,
            image_opacity_input: None,
            image_alt_text_input: None,
            image_opacity_slider,
            image_brightness_slider,
            image_contrast_slider,
            image_saturation_slider,
            image_gamma_slider,
            image_lock_aspect: true,
            syncing_image_controls: false,
            opacity_drag_history_group: None,
            effects_drag_history_group: None,
            last_selected_drawing: None,
            panel_before_image_selection: None,
            replace_image_preserve_size: false,
            table_pane_key: None,
            table_pane_model: None,
            table_caret_tracker: TableCaretPanelTracker::default(),
            a11y_announcer: A11yLiveAnnouncer::new(),
            a11y_tracker: WorkspaceA11yAnnouncementTracker::new(),
            backstage_templates_loaded: false,
            home_template_language: None,
            backstage_templates_lang: None,
            backstage_templates: Vec::new(),
            backstage_template_keys: BTreeMap::new(),
            template_preview_cache: TemplatePreviewCache::default(),
            recent_preview_keys_source: None,
            recent_preview_keys: BTreeMap::new(),
            recent_preview_cache: TemplatePreviewCache::default(),
            library_scanned_roots: Vec::new(),
            library_search_paths: None,
            library_scan_generation: 0,
            library_search_debounce_task: None,
            library_search_generation: 0,
            library_content_matches: None,
            library_text_cache: Arc::new(std::sync::Mutex::new(LibraryTextCache::default())),
            library_preview_keys: BTreeMap::new(),
            library_preview_cache: TemplatePreviewCache::with_capacity(MAX_LIBRARY_PREVIEWS),
            library_preview_in_flight: BTreeSet::new(),
            library_model: None,
            library_layout: None,
            library_scroll: gpui_kit::base::VirtualListScrollHandle::new(),
            library_scan_progress: Arc::default(),
            library_undo: Vec::new(),
            live_preview_ctrl: LivePreviewController::default(),
            live_preview_debounce_task: None,
            auto_save_interval_active: None,
            auto_save_task: None,
            preview_paint_cache: PagePaintCache::default(),
            preview_tile_cache: TileCache::with_budget(32 * 1024 * 1024),
            thumb_cache: ThumbnailCache::default(),
            thumb_scroll_handle: ScrollHandle::new(),
            thumb_doc_id: None,
            thumb_debounce_task: None,
            thumb_debounce_generation: 0,
            syncing_zoom_slider: false,
            outline_inline_input: None,
            outline_editing_node_id: None,
            outline_inline_last_synced_revision: None,
            outline_focus_inline: false,
            syncing_outline_input: false,
            outline_edit_history_group: None,
            mini_toolbar: FloatingMiniToolbarState::default(),
            pending_mini_toolbar_show: false,
            last_mini_scroll_offset: (0.0, 0.0),
            canvas_area_bounds: Rc::new(Cell::new(Bounds::default())),
            ribbon_tab_bar_bounds: Rc::new(Cell::new(Bounds::default())),
            _chrome_subscriptions: {
                let mut subs = vec![zoom_sub, image_opacity_sub];
                subs.extend(effect_subs);
                subs
            },
        }
    }

    /// Returns a clone of the active AutoRecover handle when crash recovery is enabled.
    #[must_use]
    pub fn recovery_handle(&self) -> Option<RecoveryHandle> {
        self.runtime
            .recovery
            .as_ref()
            .map(RecoveryCoordinator::handle)
    }

    /// Invalidates cached display lists and missing-font scan after structural or style changes.
    pub(crate) fn invalidate_document_caches(&mut self) {
        self.paint_cache.invalidate_for_edit();
        self.geometry_cache = None;
        self.last_ruler_key = None;
        self.last_ruler = None;
        self.missing_fonts_key = None;
        self.font_catalog_key = None;
        self.package_chrome_meta_key = None;
        self.last_canvas_pipeline_key = None;
        self.last_workspace_props = None;
        self.style_catalog_key = None;
        self.nav_outline_key = None;
        self.word_count_key = None;
        self.word_count_doc_cache = None;
        self.caret_cache.invalidate();
        self.review_ui_cache.invalidate();
        self.inspector_key = None;
        self.image_pane_key = None;
        self.find_key = None;
        self.backstage_templates_loaded = false;
        self.backstage_templates_lang = None;
        self.backstage_template_keys.clear();
        self.recent_preview_keys_source = None;
        self.recent_preview_keys.clear();
        let _ = self.live_preview_ctrl.clear_all();
        self.live_preview_debounce_task = None;
        self.preview_paint_cache.clear();
        self.preview_tile_cache.clear();
    }

    /// Invalidates only visual/viewport caches when committing Settings changes (avoids expensive font/template rescans).
    pub(crate) fn invalidate_visual_settings_caches(&mut self) {
        self.paint_cache.clear();
        self.preview_paint_cache.clear();
        self.geometry_cache = None;
        self.last_ruler_key = None;
        self.last_ruler = None;
        self.last_canvas_pipeline_key = None;
        self.last_workspace_props = None;
        self.thumb_cache.clear();
        self.caret_cache.invalidate();
        self.backstage_templates_loaded = false;
        self.backstage_templates_lang = None;
    }

    fn resolve_package_chrome_meta(&mut self) -> CachedPackageChromeMeta {
        let doc_id = self.state.session.document_id().clone();
        let rev = self.state.session.store().revision();
        let hf_sec = rocx_commands::active_header_footer_section_index(&self.state.session);
        let key = (doc_id, rev, hf_sec);
        if self.package_chrome_meta_key.as_ref() != Some(&key) {
            let pkg = self.state.session.package();
            let (active_color_scheme, active_font_scheme) = active_theme_preset_ids(pkg);
            let citation_style = rocx_store::read_bibliography_from_package(pkg).selected_style;
            let hf_summary = rocx_store::read_section_hf_state(pkg, hf_sec);
            self.package_chrome_meta = CachedPackageChromeMeta {
                active_color_scheme,
                active_font_scheme,
                citation_style,
                hf_header_distance_twips: hf_summary.header_distance_twips,
                hf_footer_distance_twips: hf_summary.footer_distance_twips,
            };
            self.package_chrome_meta_key = Some(key);
        }
        self.package_chrome_meta
    }

    fn prune_missing_recents(&mut self) {
        let sandbox = self.state.session.sandbox();
        let settings = &mut self.state.settings;
        let missing: BTreeSet<_> = settings
            .recent_files
            .iter()
            .chain(&settings.pinned_recent_files)
            .filter(|path| confirmed_missing(path, sandbox))
            .cloned()
            .collect();
        if !missing.is_empty() {
            for path in missing {
                settings.remove_recent_file(&path);
                self.recent_preview_keys.remove(&path);
            }
            self.filtered_recent_key = None;
            self.recent_preview_keys_source = None;
            let _ = self.state.sync_and_persist_settings();
        }
    }

    fn resolve_filtered_recent_files(&mut self) -> Vec<PathBuf> {
        let confined = self.state.session.sandbox().is_confined();
        let key = (self.state.settings.recent_files.clone(), confined);
        if self.filtered_recent_key.as_ref() != Some(&key) {
            self.filtered_recent_files = filter_recent_files_for_sandbox(
                &self.state.settings.recent_files,
                self.state.session.sandbox(),
            );
            self.filtered_recent_key = Some(key);
        }
        self.filtered_recent_files.clone()
    }

    /// Dispatches a host-level action (`NewWindow`, `OpenFile`, `SaveAs`, `Export*`, `InsertImage`).
    pub(crate) fn trigger_host_action(
        &mut self,
        action: HostRequestedAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            HostRequestedAction::NewWindow => {
                let spec = sdi_spec_from_state(&self.state);
                match spawn_sdi_window(&spec) {
                    Ok(_) => {
                        self.state.chrome.last_status_banner = None;
                    }
                    Err(err) => {
                        self.state.chrome.last_status_banner = Some(err.to_string());
                    }
                }
                cx.notify();
            }
            HostRequestedAction::OpenFile => {
                if self
                    .state
                    .request_dirty_guard(PendingLifecycleAction::OpenDocument { path: None })
                {
                    self.open_native_multi_file_dialog(FileDialogKind::Open, window, cx);
                } else {
                    self.sync_active_dialog_to_window(window, cx);
                    cx.notify();
                }
            }
            HostRequestedAction::NewFromTemplate => {
                if self
                    .state
                    .request_dirty_guard(PendingLifecycleAction::NewFromTemplate { path: None })
                {
                    self.open_native_file_dialog(FileDialogKind::NewFromTemplate, window, cx);
                } else {
                    self.sync_active_dialog_to_window(window, cx);
                    cx.notify();
                }
            }
            HostRequestedAction::SaveAs => self.open_native_save_dialog(false, window, cx),
            HostRequestedAction::ExportMarkdown => self.open_native_export_dialog("md", window, cx),
            HostRequestedAction::ExportOdt => self.open_native_export_dialog("odt", window, cx),
            HostRequestedAction::ExportFodt => self.open_native_export_dialog("fodt", window, cx),
            HostRequestedAction::ExportHwpx => self.open_native_export_dialog("hwpx", window, cx),
            HostRequestedAction::ExportRtf => self.open_native_export_dialog("rtf", window, cx),
            HostRequestedAction::ExportTxt => self.open_native_export_dialog("txt", window, cx),
            HostRequestedAction::ExportHtml => self.open_native_export_dialog("html", window, cx),
            HostRequestedAction::ExportEpub => self.open_native_export_dialog("epub", window, cx),
            HostRequestedAction::ExportPdf => self.open_native_export_dialog("pdf", window, cx),
            HostRequestedAction::InsertImage => {
                self.open_native_file_dialog(FileDialogKind::InsertImage, window, cx);
            }
            HostRequestedAction::ApplyConcordance => {
                self.open_native_file_dialog(FileDialogKind::Concordance, window, cx);
            }
            HostRequestedAction::InsertMasterSubDocument => {
                self.open_native_multi_file_dialog(FileDialogKind::MasterSubDoc, window, cx);
            }
            HostRequestedAction::StartScreen => {
                self.trigger_open_start_screen(window, cx);
            }
            HostRequestedAction::DocumentLibrary => {
                self.open_document_library(window, cx);
            }
            HostRequestedAction::Exit => {
                self.trigger_exit_window(window, cx);
            }
            HostRequestedAction::OpenOnlineHelp => {
                cx.open_url(&crate::ui::help::online_help_url(
                    self.state.session.locale(),
                ));
            }
            HostRequestedAction::OpenHowToHelp => {
                cx.open_url(&crate::ui::help::how_to_help_url(
                    self.state.session.locale(),
                ));
            }
            HostRequestedAction::CheckForUpdates => {
                self.start_manual_update_check(window, cx);
            }
        }
    }

    /// Closes the current document and window, prompting to save first when the document is dirty.
    pub(crate) fn trigger_exit_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.chrome.backstage_open = false;
        if self.state.request_window_close() {
            crate::ui::dialogs::persist_and_close_dialog_window(self, window, cx);
            self.state.close_confirmed = true;
            window.remove_window();
        } else {
            self.sync_active_dialog_to_window(window, cx);
            cx.notify();
        }
    }

    /// Creates a new document in the current SDI window, guarding dirty edits first.
    pub(crate) fn trigger_new_blank(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self
            .state
            .request_dirty_guard(PendingLifecycleAction::NewBlankDocument)
        {
            self.sync_active_dialog_to_window(window, cx);
            cx.notify();
            return;
        }
        self.apply_new_blank_now(window, cx);
    }

    /// Persists changes to the bound path, or prompts for `Save As` on untitled/lossy documents.
    pub(crate) fn trigger_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.session.requires_save_as() {
            self.open_native_save_dialog(false, window, cx);
            return;
        }
        let staged = match &self.state.session.lifecycle().opened_format {
            FormatId::Markdown => self
                .state
                .stage_markdown_save_if_lossy(MarkdownSaveMode::DirectSave),
            FormatId::Odt | FormatId::Fodt => {
                self.state.stage_odt_save_if_lossy(OdtSaveMode::DirectSave)
            }
            FormatId::Hwpx => {
                self.state
                    .stage_lossy_export_with_mode(None, "hwpx", ExportLossMode::DirectSave)
            }
            _ => false,
        };
        if staged {
            self.schedule_dialog_sync(window, cx);
            return;
        }
        if self
            .state
            .stage_languages_overview_if_multilingual(crate::state::LanguageSaveMode::DirectSave)
        {
            self.schedule_dialog_sync(window, cx);
            return;
        }
        self.commit_direct_save(window, cx);
    }

    fn schedule_dialog_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.defer_in(window, |view, win, cx| {
            view.sync_active_dialog_to_window(win, cx);
        });
        cx.notify();
    }

    fn finish_committed_save(
        &mut self,
        outcome: &SaveOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let synced_hwpx = !outcome.stripped_categories.is_empty() && is_hwpx_path(&outcome.path);
        if let Some(banner_key) = post_save_status_banner_key(outcome) {
            self.reset_document_switch_caches();
            self.canvas_view
                .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
            self.state.chrome.last_status_banner =
                Some(catalog(self.state.session.locale()).translate(banner_key));
        } else if synced_hwpx {
            self.reset_document_switch_caches();
            self.canvas_view
                .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
            self.state.chrome.last_status_banner = None;
        } else {
            self.state.chrome.last_status_banner = None;
        }
        self.bump_version_history_epoch();
        self.finish_pending_after_save(window, cx);
    }

    fn commit_direct_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match execute_save_direct_detailed(&mut self.state) {
            Ok(outcome) => self.finish_committed_save(&outcome, window, cx),
            Err(err) => {
                self.state.chrome.last_status_banner = Some(err.to_string());
                self.state.pending_lifecycle_action = None;
            }
        }
        cx.notify();
    }

    pub(crate) fn confirm_pending_markdown_save(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.chrome.active_dialog = ActiveDialog::None;
        let dispatch = self
            .state
            .pending_markdown_save
            .take()
            .map(|p| match p.mode {
                MarkdownSaveMode::DirectSave => LossySaveDispatch::DirectSave,
                MarkdownSaveMode::SaveAs { path } => LossySaveDispatch::SaveAs(path),
                MarkdownSaveMode::Export { path } => {
                    LossySaveDispatch::Export { path, format: "md" }
                }
            });
        self.commit_lossy_save_dispatch(dispatch, window, cx);
    }

    pub(crate) fn confirm_pending_odt_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.chrome.active_dialog = ActiveDialog::None;
        let dispatch = self.state.pending_odt_save.take().map(|p| match p.mode {
            OdtSaveMode::DirectSave => LossySaveDispatch::DirectSave,
            OdtSaveMode::SaveAs { path } => LossySaveDispatch::SaveAs(path),
            OdtSaveMode::Export { path } => LossySaveDispatch::Export {
                path,
                format: "odt",
            },
        });
        self.commit_lossy_save_dispatch(dispatch, window, cx);
    }

    fn commit_lossy_save_dispatch(
        &mut self,
        dispatch: Option<LossySaveDispatch>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dispatch) = dispatch else {
            cx.notify();
            return;
        };
        match dispatch {
            LossySaveDispatch::DirectSave => self.commit_direct_save(window, cx),
            LossySaveDispatch::SaveAs(path) => self.commit_save_as_file(&path, false, window, cx),
            LossySaveDispatch::Export { path, format } => {
                self.commit_exported_file(&path, format, cx);
            }
        }
    }

    pub(crate) fn redirect_pending_markdown_save_to_docx(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.cancel_pending_markdown_save();
        self.open_native_save_dialog_with_mode(SaveDialogMode::ForceDocx, window, cx);
        cx.notify();
    }

    pub(crate) fn redirect_pending_odt_save_to_docx(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.cancel_pending_odt_save();
        self.open_native_save_dialog_with_mode(SaveDialogMode::ForceDocx, window, cx);
        cx.notify();
    }

    pub(crate) fn cancel_pending_markdown_save(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.cancel_pending_markdown_save();
        self.state.pending_lifecycle_action = None;
        cx.notify();
    }

    pub(crate) fn cancel_pending_odt_save(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        self.state.cancel_pending_odt_save();
        self.state.pending_lifecycle_action = None;
        cx.notify();
    }

    pub(crate) fn cancel_pending_language_save(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.cancel_pending_language_save();
        self.state.pending_lifecycle_action = None;
        cx.notify();
    }

    pub(crate) fn resume_save_after_languages_overview(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.chrome.active_dialog = ActiveDialog::None;
        if let Some(pending) = self.state.pending_language_save.take() {
            match pending.mode {
                crate::state::LanguageSaveMode::DirectSave => self.commit_direct_save(window, cx),
                crate::state::LanguageSaveMode::SaveAs { path, as_template } => {
                    self.commit_save_as_file(&path, as_template, window, cx);
                }
            }
        } else {
            cx.notify();
        }
    }

    pub(crate) fn confirm_pending_export_loss(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.chrome.active_dialog = ActiveDialog::None;
        if let Some(pending) = self.state.pending_export_loss.take() {
            match pending.mode {
                ExportLossMode::DirectSave => self.commit_direct_save(window, cx),
                ExportLossMode::SaveAs => {
                    self.commit_save_as_file(&pending.path, false, window, cx);
                }
                ExportLossMode::Export => {
                    self.commit_exported_file(&pending.path, &pending.format, cx);
                }
            }
        } else {
            cx.notify();
        }
    }

    pub(crate) fn redirect_pending_export_loss_to_docx(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.cancel_pending_export_loss();
        self.open_native_save_dialog_with_mode(SaveDialogMode::ForceDocx, window, cx);
        cx.notify();
    }

    pub(crate) fn cancel_pending_export_loss(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let clears_lifecycle = self
            .state
            .pending_export_loss
            .as_ref()
            .is_some_and(|p| p.mode != ExportLossMode::Export);
        self.state.cancel_pending_export_loss();
        if clears_lifecycle {
            self.state.pending_lifecycle_action = None;
        }
        cx.notify();
    }

    /// Opens native `Save As Template (.dotx)` dialog in the profile Templates directory.
    pub fn trigger_save_as_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_native_save_dialog(true, window, cx);
    }

    /// Opens native `.dotx`/`.docx` template picker for `style.importFromTemplate`.
    pub fn trigger_import_styles_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !can_open_import_styles_picker(&mut self.state) {
            cx.notify();
            return;
        }
        self.open_native_file_dialog(FileDialogKind::ImportStyles, window, cx);
    }

    fn apply_new_blank_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match execute_new_blank_document(&mut self.state) {
            Ok(()) => {
                let focus_target = dismiss_start_screen_state(&mut self.state.chrome);
                self.state.chrome.last_status_banner = None;
                self.reset_document_switch_caches();
                self.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                self.apply_backstage_focus(focus_target, window, cx);
            }
            Err(err) => {
                self.state.chrome.last_status_banner = Some(err.to_string());
            }
        }
        cx.notify();
    }

    fn finish_pending_after_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(action) = self.state.pending_lifecycle_action.take() else {
            return;
        };
        self.execute_pending_lifecycle_action(action, window, cx);
    }

    pub(crate) fn resolve_unsaved_save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.chrome.active_dialog = ActiveDialog::None;
        self.trigger_save(window, cx);
    }

    pub(crate) fn resolve_unsaved_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.recovery_handle();
        let Some(action) = self.state.confirm_discard_for_pending(handle.as_ref()) else {
            cx.notify();
            return;
        };
        self.execute_pending_lifecycle_action(action, window, cx);
    }

    fn execute_pending_lifecycle_action(
        &mut self,
        action: PendingLifecycleAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            PendingLifecycleAction::CloseWindow => {
                crate::ui::dialogs::persist_and_close_dialog_window(self, window, cx);
                self.state.close_confirmed = true;
                window.remove_window();
            }
            PendingLifecycleAction::NewBlankDocument => self.apply_new_blank_now(window, cx),
            PendingLifecycleAction::OpenDocument { path: Some(path) } => {
                self.apply_picked_file(FileDialogKind::Open, &path, window, cx);
            }
            PendingLifecycleAction::OpenAsCopy { path } => {
                self.apply_open_as_copy(&path, window, cx);
            }
            PendingLifecycleAction::OpenDocument { path: None } => {
                self.open_native_multi_file_dialog(FileDialogKind::Open, window, cx);
            }
            PendingLifecycleAction::NewFromTemplate { path: Some(path) } => {
                self.apply_picked_file(FileDialogKind::NewFromTemplate, &path, window, cx);
            }
            PendingLifecycleAction::NewFromTemplate { path: None } => {
                self.open_native_file_dialog(FileDialogKind::NewFromTemplate, window, cx);
            }
            PendingLifecycleAction::CreateMasterDocument { paths } => {
                self.apply_create_master_from_library(&paths, window, cx);
            }
            PendingLifecycleAction::ShowStartScreen => {
                if self.state.is_dirty() {
                    let _ = execute_new_blank_document(&mut self.state);
                    self.reset_document_switch_caches();
                }
                self.open_start_screen_now(window, cx);
            }
            PendingLifecycleAction::LaunchDownloadedUpdate { installer_path } => {
                self.launch_update_and_close(
                    &installer_path,
                    crate::updater::GITHUB_RELEASES_WEB_URL,
                    window,
                    cx,
                );
            }
        }
    }

    pub(crate) fn restore_recovery_draft(
        &mut self,
        doc_id: &DocumentId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let recovery_dir = self.state.profile.recovery_dir();
        let handle = self.recovery_handle();
        match restore_draft_as_untitled_in_sandbox(
            &recovery_dir,
            doc_id,
            &self.state.session,
            handle,
        ) {
            Ok((mut restored, warnings)) => {
                let _ = sync_profile_custom_dictionary(&self.state.profile, &mut restored);
                let _ = sync_profile_user_dictionaries(&self.state.profile, &mut restored);
                sync_profile_proofing_settings(&self.state.settings, &mut restored);
                self.state.session = restored;
                self.state.template_update = rocx_store::TemplateUpdateOutcome::NoAttachedTemplate;
                self.state.dismissed_banners.reset();
                self.state.close_confirmed = false;
                self.state.last_master_offer_evaluated_doc_id = None;
                self.state
                    .chrome
                    .pending_recovery_drafts
                    .retain(|draft| &draft.doc_id != doc_id);
                if self.state.chrome.pending_recovery_drafts.is_empty() {
                    self.state.chrome.active_dialog = ActiveDialog::None;
                }
                self.state.chrome.last_status_banner = if warnings.is_empty() {
                    Some("Recovered draft opened as Untitled. Save As to keep changes.".to_owned())
                } else {
                    Some(warnings.join("; "))
                };
                self.reset_document_switch_caches();
                self.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
            }
            Err(err) => {
                self.state.chrome.last_status_banner = Some(err.to_string());
            }
        }
        cx.notify();
    }

    pub(crate) fn discard_recovery_draft(&mut self, doc_id: &DocumentId, cx: &mut Context<Self>) {
        let recovery_dir = self.state.profile.recovery_dir();
        match discard_recoverable_draft_in_sandbox(
            &recovery_dir,
            doc_id,
            self.state.session.sandbox(),
        ) {
            Ok(()) => {
                self.state
                    .chrome
                    .pending_recovery_drafts
                    .retain(|draft| &draft.doc_id != doc_id);
                if self.state.chrome.pending_recovery_drafts.is_empty() {
                    self.state.chrome.active_dialog = ActiveDialog::None;
                }
            }
            Err(err) => {
                self.state.chrome.last_status_banner = Some(err.to_string());
            }
        }
        cx.notify();
    }

    pub(crate) fn dismiss_recovery_prompt(&mut self, cx: &mut Context<Self>) {
        self.state.chrome.active_dialog = ActiveDialog::None;
        cx.notify();
    }

    pub(crate) fn open_native_file_dialog(
        &mut self,
        kind: FileDialogKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let default_dir =
            if kind == FileDialogKind::NewFromTemplate && self.state.chrome.start_screen.visible {
                crate::native_io::confined_templates_dir_for_language(
                    &self.state.profile,
                    self.state.session.sandbox(),
                    self.gallery_language(),
                )
            } else {
                default_open_dir_for_kind(&self.state, kind)
            };
        let cat = rocx_i18n::catalog(self.state.session.locale());
        let title = open_dialog_title(kind, cat);
        let dialog =
            build_async_file_dialog(kind, &title, default_dir.as_deref(), None, Some(window));
        let fut = dialog.pick_file();
        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let picked = fut.await;
            cx.update(|app| {
                dispatch_picked_file_to_window(
                    &win_handle,
                    &weak,
                    kind,
                    picked.map(|h| h.path().to_path_buf()),
                    app,
                );
            });
        })
        .detach();
    }

    pub(crate) fn open_native_multi_file_dialog(
        &mut self,
        kind: FileDialogKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let default_dir = default_open_dir_for_kind(&self.state, kind);
        let cat = rocx_i18n::catalog(self.state.session.locale());
        let title = open_dialog_title(kind, cat);
        let dialog =
            build_async_file_dialog(kind, &title, default_dir.as_deref(), None, Some(window));
        let fut = dialog.pick_files();
        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let picked = fut.await;
            let paths: Vec<PathBuf> = picked
                .map(|handles| {
                    handles
                        .into_iter()
                        .map(|h| h.path().to_path_buf())
                        .collect()
                })
                .unwrap_or_default();
            cx.update(|app| {
                dispatch_picked_files_to_window(&win_handle, &weak, kind, paths, app);
            });
        })
        .detach();
    }

    pub(crate) fn open_native_folder_dialog_for_batch_export(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let cat = rocx_i18n::catalog(self.state.session.locale());
        let title = cat.translate("dialogs.batchExport.targetFolder");
        let current_dir = self.dialog_host.batch_export.output_dir.trim();
        let initial_dir = if !current_dir.is_empty() && Path::new(current_dir).is_dir() {
            Some(PathBuf::from(current_dir))
        } else {
            crate::native_io::default_batch_export_dir(&self.state.session)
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
                                view.dialog_host.batch_export.output_dir = dir_str.clone();
                                view.dialog_host.batch_export.validation_error = None;
                                view.dialog_host.set_input_text(
                                    "batch_export.dir",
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

    fn open_native_save_dialog(
        &mut self,
        as_template: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mode = if as_template {
            SaveDialogMode::Template
        } else {
            SaveDialogMode::Default
        };
        self.open_native_save_dialog_with_mode(mode, window, cx);
    }

    fn open_native_save_dialog_with_mode(
        &mut self,
        mode: SaveDialogMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let (as_template, mut target) = match mode {
            SaveDialogMode::ForceDocx => (false, default_docx_save_target(&self.state.session)),
            SaveDialogMode::Template => (
                true,
                default_save_target_for_session(&self.state.session, &self.state.profile, true),
            ),
            SaveDialogMode::Default => (
                false,
                default_save_target_for_session(&self.state.session, &self.state.profile, false),
            ),
        };
        if as_template {
            target.directory = target.directory.filter(|dir| {
                crate::native_io::prepare_template_directory(
                    &self.state.profile,
                    self.state.session.sandbox(),
                    dir,
                )
            });
        }
        let title = if as_template {
            "Save As Template"
        } else {
            "Save As"
        };
        let dialog = build_async_file_dialog(
            target.kind,
            title,
            target.directory.as_deref(),
            Some(&target.file_name),
            Some(window),
        );
        let fut = dialog.save_file();
        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let picked = fut.await;
            cx.update(|app| {
                dispatch_save_path_to_window(
                    &win_handle,
                    &weak,
                    picked.map(|h| h.path().to_path_buf()),
                    as_template,
                    app,
                );
            });
        })
        .detach();
    }

    fn open_native_export_dialog(
        &mut self,
        format: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let target = default_export_target(&self.state.session, format);
        let cat = rocx_i18n::catalog(self.state.session.locale());
        let title_key = match format {
            "pdf" => "nativeDialog.exportPdf",
            "odt" => "nativeDialog.exportOdt",
            "fodt" => "nativeDialog.exportFodt",
            "hwpx" => "nativeDialog.exportHwpx",
            "rtf" => "nativeDialog.exportRtf",
            "txt" => "nativeDialog.exportTxt",
            "html" | "htm" => "nativeDialog.exportHtml",
            "epub" => "nativeDialog.exportEpub",
            _ => "nativeDialog.exportMarkdown",
        };
        let title = cat.translate(title_key);
        let dialog = build_async_file_dialog(
            target.kind,
            &title,
            target.directory.as_deref(),
            Some(&target.file_name),
            Some(window),
        );
        let fut = dialog.save_file();
        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let picked = fut.await;
            cx.update(|app| {
                dispatch_export_path_to_window(
                    &win_handle,
                    &weak,
                    picked.map(|h| h.path().to_path_buf()),
                    format,
                    app,
                );
            });
        })
        .detach();
    }

    pub(crate) fn open_native_redacted_pdf_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let target = default_export_target(&self.state.session, "pdf");
        let stem_name = target
            .file_name
            .strip_suffix(".pdf")
            .map_or_else(|| target.file_name.clone(), |s| format!("{s}-redacted.pdf"));
        let cat = rocx_i18n::catalog(self.state.session.locale());
        let title = cat.translate("nativeDialog.exportRedactedPdf");
        let dialog = build_async_file_dialog(
            FileDialogKind::ExportRedactedPdf,
            &title,
            target.directory.as_deref(),
            Some(&stem_name),
            Some(window),
        );
        let fut = dialog.save_file();
        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let picked = fut.await;
            cx.update(|app| {
                dispatch_redacted_pdf_path_to_window(
                    &win_handle,
                    &weak,
                    picked.map(|h| h.path().to_path_buf()),
                    app,
                );
            });
        })
        .detach();
    }

    pub(crate) fn open_native_extract_media_dialog(
        &mut self,
        node_id: u64,
        default_filename: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let default_dir = default_open_dir_for_kind(&self.state, FileDialogKind::ExtractMedia);
        let dialog = build_async_file_dialog(
            FileDialogKind::ExtractMedia,
            "Extract Embedded Copy",
            default_dir.as_deref(),
            Some(default_filename),
            Some(window),
        );
        let fut = dialog.save_file();
        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let picked = fut.await;
            cx.update(|app| {
                dispatch_extract_media_path_to_window(
                    &win_handle,
                    &weak,
                    node_id,
                    picked.map(|h| h.path().to_path_buf()),
                    app,
                );
            });
        })
        .detach();
    }

    fn apply_picked_file(
        &mut self,
        kind: FileDialogKind,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if kind == FileDialogKind::CompareDocx {
            if let Some(target) = self.dialog_host.compare_browse_target.take() {
                dialogs::compare_dialog::apply_picked_compare_file(self, target, path, window, cx);
            }
            return;
        }
        if kind == FileDialogKind::MailMergeData {
            dialogs::mail_merge_dialog::apply_picked_data_source_file(self, path.to_path_buf(), window, cx);
            return;
        }
        if kind == FileDialogKind::MergeDocx {
            if let Some(target) = self.dialog_host.merge_browse_target.take() {
                dialogs::compare_dialog::apply_picked_merge_file(self, target, path, window, cx);
            }
            return;
        }
        if kind == FileDialogKind::WatermarkImage {
            dialogs::formatting_dialogs::apply_picked_watermark_image(self, path, window, cx);
            return;
        }
        if kind == FileDialogKind::MasterSubDoc {
            dialogs::formatting_dialogs::apply_picked_master_subdocs(
                self,
                &[path.to_path_buf()],
                window,
                cx,
            );
            return;
        }
        if kind == FileDialogKind::MasterTemplate {
            match self.state.session.sandbox().resolve_read_path(path) {
                Ok(resolved) => {
                    let text = resolved.to_string_lossy().into_owned();
                    self.dialog_host.master_apply_template.template_path = text.clone();
                    self.dialog_host.master_apply_template.validation_error = None;
                    self.dialog_host.master_apply_template.status_summary = None;
                    self.dialog_host
                        .set_input_text("master_template.path", &text, window, cx);
                }
                Err(err) => {
                    self.dialog_host.master_apply_template.validation_error =
                        Some(err.to_string());
                }
            }
            cx.notify();
            return;
        }
        if matches!(
            kind,
            FileDialogKind::OleAttachment
                | FileDialogKind::EmbeddedMedia
                | FileDialogKind::MediaPoster
        ) {
            dialogs::formatting_dialogs::apply_picked_media_ole_file(self, kind, path, window, cx);
            return;
        }
        if matches!(
            kind,
            FileDialogKind::InstallDictionary | FileDialogKind::InstallDictionaryDic
        ) {
            dialogs::shell_dialogs::apply_picked_dictionary_file(self, kind, path, window, cx);
            return;
        }
        if kind == FileDialogKind::InstallCompliancePack {
            dialogs::compliance_dialog::apply_picked_compliance_pack_file(self, path, window, cx);
            return;
        }
        if kind == FileDialogKind::ImportEditionLicense {
            dialogs::proofing_templates::apply_picked_edition_license_file(self, path, window, cx);
            return;
        }
        if kind == FileDialogKind::Concordance {
            match execute_apply_concordance(&mut self.state, path) {
                Ok(()) => {
                    self.state.chrome.last_status_banner = None;
                    self.invalidate_document_caches();
                    if self.state.chrome.active_dialog == ActiveDialog::InsertIndex {
                        self.dialog_host
                            .insert_index
                            .refresh_from_session(&mut self.state.session);
                    }
                    self.canvas_view
                        .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                }
                Err(err) => {
                    if self.state.chrome.active_dialog == ActiveDialog::InsertIndex {
                        self.dialog_host.insert_index.validation_error = Some(err.to_string());
                    } else {
                        self.state.chrome.last_status_banner = Some(err.to_string());
                    }
                }
            }
            cx.notify();
            return;
        }
        let result = match kind {
            FileDialogKind::Open => execute_open_file(&mut self.state, path).map(|_| ()),
            FileDialogKind::NewFromTemplate => execute_new_from_template(&mut self.state, path),
            FileDialogKind::InsertImage => execute_insert_image(&mut self.state, path),
            FileDialogKind::ReplaceImage => {
                execute_replace_image(&mut self.state, path, self.replace_image_preserve_size)
            }
            FileDialogKind::ImportStyles => execute_import_styles(&mut self.state, path),
            _ => Ok(()),
        };
        match result {
            Ok(()) => {
                self.state.chrome.last_status_banner = None;
                let focus_target = if is_document_switch_file_dialog(kind) {
                    let target = dismiss_start_screen_state(&mut self.state.chrome);
                    self.reset_document_switch_caches();
                    target
                } else {
                    self.invalidate_document_caches();
                    None
                };
                self.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                self.apply_backstage_focus(focus_target, window, cx);
            }
            Err(err) => {
                self.state.chrome.last_status_banner = Some(err.to_string());
            }
        }
        cx.notify();
    }

    fn launch_paths_in_new_editors(&mut self, paths: &[PathBuf]) {
        self.launch_paths_in_new_editors_with_mode(paths, false);
    }

    fn launch_copy_paths_in_new_editors(&mut self, paths: &[PathBuf]) {
        self.launch_paths_in_new_editors_with_mode(paths, true);
    }

    fn launch_paths_in_new_editors_with_mode(&mut self, paths: &[PathBuf], as_copy: bool) {
        let (opened, errors) = if as_copy {
            dialogs::multi_open_dialog::open_files_as_copy_in_new_editors(
                &self.state,
                paths,
                spawn_sdi_window,
            )
        } else {
            dialogs::multi_open_dialog::open_files_in_new_editors(
                &self.state,
                paths,
                spawn_sdi_window,
            )
        };
        self.state.chrome.last_status_banner =
            Some(dialogs::multi_open_dialog::format_opened_editors_banner(
                self.state.session.locale(),
                opened,
                &errors,
            ));
    }

    pub(crate) fn handle_multi_open_selection(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = dialogs::multi_open_dialog::dedup_paths_preserving_order(paths);
        if paths.is_empty() {
            cx.notify();
            return;
        }
        if paths.len() == 1 {
            self.apply_picked_file(FileDialogKind::Open, &paths[0], window, cx);
            return;
        }
        if self
            .state
            .chrome
            .feature_visibility
            .is_enabled(crate::feature_groups::FeatureGroup::LargeDocuments)
        {
            self.dialog_host.multi_open_prompt =
                dialogs::multi_open_dialog::MultiOpenPromptDialogState::from_paths(paths);
            self.state.chrome.active_dialog = ActiveDialog::MultiOpenPrompt;
            self.sync_active_dialog_to_window(window, cx);
            cx.notify();
        } else {
            self.launch_paths_in_new_editors(&paths);
            if self.state.chrome.backstage_open {
                self.close_backstage(window, cx);
            }
            cx.notify();
        }
    }

    pub(crate) fn confirm_multi_open_create_master(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = self.dialog_host.multi_open_prompt.paths.clone();
        match dialogs::multi_open_dialog::create_master_document_from_files(
            &mut self.state,
            &paths,
        ) {
            Ok((count, master_state)) => {
                self.dialog_host.master_document = master_state;
                self.state.chrome.backstage_open = false;
                let focus_target = dismiss_start_screen_state(&mut self.state.chrome);
                self.reset_document_switch_caches();
                self.state.sync_chrome_from_session();
                self.state.chrome.active_dialog = ActiveDialog::None;
                self.sync_active_dialog_to_window(window, cx);
                if let Some(ws_handle) = self
                    .dialog_host
                    .workspace_window_handle
                    .filter(|h| *h != window.window_handle())
                {
                    let weak = cx.entity().downgrade();
                    cx.defer(move |app| {
                        let _ = ws_handle.update(app, |_, ws_win, app| {
                            let _ = weak.update(app, |view, ws_cx| {
                                view.canvas_view.update(ws_cx, |cv, cv_cx| {
                                    cv.notify_ime_and_selection(ws_win, cv_cx);
                                });
                                view.apply_backstage_focus(focus_target, ws_win, ws_cx);
                            });
                        });
                    });
                } else {
                    self.canvas_view
                        .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                    self.apply_backstage_focus(focus_target, window, cx);
                }
                self.state.chrome.last_status_banner = Some(
                    dialogs::multi_open_dialog::format_created_master_banner(
                        self.state.session.locale(),
                        count,
                    ),
                );
                cx.notify();
            }
            Err(err) => {
                self.dialog_host.multi_open_prompt.validation_error = Some(err);
                cx.notify();
            }
        }
    }

    pub(crate) fn confirm_multi_open_in_new_editors(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = self.dialog_host.multi_open_prompt.paths.clone();
        self.launch_paths_in_new_editors(&paths);
        self.state.chrome.active_dialog = ActiveDialog::None;
        self.sync_active_dialog_to_window(window, cx);
        cx.notify();
    }

    pub(crate) fn retry_pending_sandbox_open(
        &mut self,
        tier: rocx_sandbox::RetryTier,
        skip_embedded_media: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(path) = self
            .state
            .pending_sandbox_retry
            .as_ref()
            .map(|pending| pending.path.clone())
        else {
            return;
        };
        match execute_open_file_with_retry(&mut self.state, &path, tier, skip_embedded_media) {
            Ok(_) => {
                self.state.chrome.last_status_banner = None;
                self.state.chrome.backstage_open = false;
                let focus_target = dismiss_start_screen_state(&mut self.state.chrome);
                self.reset_document_switch_caches();
                self.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                self.apply_backstage_focus(focus_target, window, cx);
            }
            Err(err) => {
                self.state.chrome.last_status_banner = Some(err.to_string());
            }
        }
        cx.notify();
    }

    fn apply_saved_file(
        &mut self,
        path: &Path,
        as_template: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !as_template {
            let staged = if is_markdown_path(path) {
                self.state
                    .stage_markdown_save_if_lossy(MarkdownSaveMode::SaveAs {
                        path: path.to_path_buf(),
                    })
            } else if is_odt_path(path) || crate::native_io::is_fodt_path(path) {
                self.state.stage_odt_save_if_lossy(OdtSaveMode::SaveAs {
                    path: path.to_path_buf(),
                })
            } else if is_hwpx_path(path) {
                self.state.stage_lossy_export_with_mode(
                    Some(path),
                    "hwpx",
                    ExportLossMode::SaveAs,
                )
            } else {
                false
            };
            if staged {
                self.schedule_dialog_sync(window, cx);
                return;
            }
        }
        if self.state.stage_languages_overview_if_multilingual(
            crate::state::LanguageSaveMode::SaveAs {
                path: path.to_path_buf(),
                as_template,
            },
        ) {
            self.schedule_dialog_sync(window, cx);
            return;
        }
        self.commit_save_as_file(path, as_template, window, cx);
    }

    fn commit_save_as_file(
        &mut self,
        path: &Path,
        as_template: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match execute_save_as_detailed(&mut self.state, path, as_template) {
            Ok(outcome) => self.finish_committed_save(&outcome, window, cx),
            Err(err) => {
                self.state.chrome.last_status_banner = Some(err.to_string());
                self.state.pending_lifecycle_action = None;
            }
        }
        cx.notify();
    }

    fn apply_exported_file(
        &mut self,
        path: &Path,
        format: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_md_export =
            format.eq_ignore_ascii_case("md") || format.eq_ignore_ascii_case("markdown");
        let is_odt_export =
            format.eq_ignore_ascii_case("odt") || format.eq_ignore_ascii_case("fodt");
        let staged = if is_md_export {
            self.state
                .stage_markdown_save_if_lossy(MarkdownSaveMode::Export {
                    path: path.to_path_buf(),
                })
        } else if is_odt_export {
            self.state.stage_odt_save_if_lossy(OdtSaveMode::Export {
                path: path.to_path_buf(),
            })
        } else {
            self.state.stage_export_loss_if_lossy(path, format)
        };
        if staged {
            self.schedule_dialog_sync(window, cx);
            return;
        }
        self.commit_exported_file(path, format, cx);
    }

    fn commit_exported_file(&mut self, path: &Path, format: &str, cx: &mut Context<Self>) {
        match execute_export(&mut self.state, path, format) {
            Ok(written) => {
                self.state.chrome.last_status_banner =
                    Some(format!("Exported to {}", written.display()));
            }
            Err(err) => {
                self.state.chrome.last_status_banner = Some(err.to_string());
            }
        }
        cx.notify();
    }

    fn maybe_start_background_tasks(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.restart_auto_save_task(cx);
        if !self.recovery_scan_started {
            self.recovery_scan_started = true;
            let recovery_dir = self.state.profile.recovery_dir();
            let sandbox = self.state.session.sandbox().clone();
            if recovery_dir_allowed_by_sandbox(&sandbox, &recovery_dir) {
                let win_handle = window.window_handle();
                let weak = cx.entity().downgrade();
                cx.spawn(async move |_, cx| {
                    let drafts = cx
                        .background_executor()
                        .spawn(async move {
                            scan_recoverable_drafts_in_sandbox(&recovery_dir, &sandbox)
                        })
                        .await;
                    if let Ok(found) = drafts
                        && !found.is_empty()
                    {
                        cx.update(|app| {
                            let _ = win_handle.update(app, |_, win, app| {
                                let _ = weak.update(app, |view, cx| {
                                    if view.state.chrome.active_dialog == ActiveDialog::None {
                                        view.state.chrome.pending_recovery_drafts = found;
                                        view.open_dialog_for_kind(
                                            ActiveDialog::RecoveryPrompt,
                                            win,
                                            cx,
                                        );
                                    }
                                });
                            });
                        });
                    }
                })
                .detach();
            }
        }

        if !self.control_poller_started && self.runtime.control.is_some() {
            self.control_poller_started = true;
            let weak = cx.entity().downgrade();
            cx.spawn(async move |_, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(16))
                        .await;
                    let keep_running = cx.update(|app| {
                        weak.update(app, |view, cx| view.poll_control_bridge(cx))
                            .unwrap_or(false)
                    });
                    if !keep_running {
                        break;
                    }
                }
            })
            .detach();
        }
        self.maybe_start_startup_update_check(window, cx);
    }

    fn maybe_start_startup_update_check(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.startup_update_check_started || !self.state.check_updates_on_startup {
            return;
        }
        self.startup_update_check_started = true;
        let Some(os) = crate::updater::TargetOs::current() else {
            return;
        };
        let generation = self.dialog_host.update.check_generation;
        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let client = crate::updater::UreqUpdateClient::new();
                    crate::updater::check_for_updates(
                        &client,
                        env!("CARGO_PKG_VERSION"),
                        os,
                        std::env::consts::ARCH,
                    )
                })
                .await;
            cx.update(|app| {
                let _ = win_handle.update(app, |_, win, app| {
                    let _ = weak.update(app, |view, cx| {
                        let dismissed = view.state.settings.dismissed_update_version.clone();
                        if let Some(update) = view
                            .dialog_host
                            .update
                            .evaluate_startup_check_result(generation, res, dismissed.as_deref())
                        {
                            if view.state.chrome.active_dialog == ActiveDialog::None {
                                view.dialog_host.update.phase =
                                    dialogs::update_dialog::UpdateDialogPhase::Available(update);
                                view.dialog_host.update.triggered_manually = false;
                                view.open_dialog_for_kind(ActiveDialog::UpdateCheck, win, cx);
                            } else {
                                view.dialog_host.update.pending_startup_update = Some(update);
                            }
                        }
                    });
                });
            });
        })
        .detach();
    }

    pub(crate) fn start_manual_update_check(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.state.chrome.updates_enabled {
            return;
        }
        if self.state.chrome.backstage_open {
            self.close_backstage(window, cx);
        }
        let Some(os) = crate::updater::TargetOs::current() else {
            return;
        };
        let generation = self.dialog_host.update.begin_manual_check();
        self.open_dialog_for_kind(ActiveDialog::UpdateCheck, window, cx);

        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let client = crate::updater::UreqUpdateClient::new();
                    crate::updater::check_for_updates(
                        &client,
                        env!("CARGO_PKG_VERSION"),
                        os,
                        std::env::consts::ARCH,
                    )
                })
                .await;
            cx.update(|app| {
                let _ = win_handle.update(app, |_, _win, app| {
                    let _ = weak.update(app, |view, cx| {
                        let cat = catalog(view.state.session.locale());
                        if view
                            .dialog_host
                            .update
                            .apply_manual_check_result(generation, res, cat)
                        {
                            cx.notify();
                        }
                    });
                });
            });
        })
        .detach();
    }

    pub(crate) fn skip_available_update(
        &mut self,
        version: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.settings.dismissed_update_version =
            crate::profile::sanitize_dismissed_update_version(Some(version));
        self.dialog_host.update.pending_startup_update = None;
        self.dialog_host.update.phase = dialogs::update_dialog::UpdateDialogPhase::Idle;
        let _ = self.state.sync_and_persist_settings();
        dialogs::close_active_modal(self, window, cx);
    }

    pub(crate) fn start_update_download(
        &mut self,
        update: crate::updater::AvailableUpdate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let updates_dir = match self.state.profile.ensure_updates_dir() {
            Ok(dir) => dir,
            Err(err) => {
                let cat = catalog(self.state.session.locale());
                let msg = cat
                    .format("update.downloadError", &[("reason", &err.to_string())])
                    .unwrap_or_else(|_| err.to_string());
                self.dialog_host.update.phase = dialogs::update_dialog::UpdateDialogPhase::Error {
                    message: msg,
                    release_url: update.html_url,
                };
                cx.notify();
                return;
            }
        };
        let total_bytes = update.installer_asset.as_ref().map_or(0, |a| a.size_bytes);
        let progress = crate::updater::DownloadProgress::new(total_bytes);
        self.dialog_host.update.active_download = Some(progress.clone());
        self.dialog_host.update.phase = dialogs::update_dialog::UpdateDialogPhase::Downloading {
            update: update.clone(),
            downloaded_bytes: 0,
            total_bytes,
        };
        cx.notify();

        let weak_poll = cx.entity().downgrade();
        let poll_progress = progress.clone();
        cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let keep = cx.update(|app| {
                    weak_poll
                        .update(app, |view, cx| {
                            if view.dialog_host.update.active_download.is_none()
                                || poll_progress.is_cancelled()
                            {
                                return false;
                            }
                            if let dialogs::update_dialog::UpdateDialogPhase::Downloading {
                                downloaded_bytes,
                                total_bytes,
                                ..
                            } = &mut view.dialog_host.update.phase
                            {
                                let (dl, tot) = poll_progress.snapshot();
                                *downloaded_bytes = dl;
                                if tot > 0 {
                                    *total_bytes = tot;
                                }
                                cx.notify();
                            }
                            true
                        })
                        .unwrap_or(false)
                });
                if !keep {
                    break;
                }
            }
        })
        .detach();

        let win_handle = window.window_handle();
        let weak = cx.entity().downgrade();
        let dl_update = update.clone();
        cx.spawn(async move |_, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let client = crate::updater::UreqUpdateClient::new();
                    crate::updater::download_and_verify_update(
                        &client,
                        &updates_dir,
                        &dl_update,
                        &progress,
                    )
                })
                .await;
            cx.update(|app| {
                let _ = win_handle.update(app, |_, win, app| {
                    let _ = weak.update(app, |view, cx| {
                        view.dialog_host.update.active_download = None;
                        match res {
                            Ok(installer_path) => {
                                view.proceed_with_downloaded_update(
                                    update,
                                    installer_path,
                                    win,
                                    cx,
                                );
                            }
                            Err(crate::updater::UpdateError::Cancelled) => {
                                view.dialog_host.update.phase =
                                    dialogs::update_dialog::UpdateDialogPhase::Available(update);
                                cx.notify();
                            }
                            Err(err) => {
                                let cat = catalog(view.state.session.locale());
                                let msg = cat
                                    .format("update.downloadError", &[("reason", &err.to_string())])
                                    .unwrap_or_else(|_| err.to_string());
                                view.dialog_host.update.phase =
                                    dialogs::update_dialog::UpdateDialogPhase::Error {
                                        message: msg,
                                        release_url: update.html_url,
                                    };
                                cx.notify();
                            }
                        }
                    });
                });
            });
        })
        .detach();
    }

    pub(crate) fn proceed_with_downloaded_update(
        &mut self,
        update: crate::updater::AvailableUpdate,
        installer_path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self
            .state
            .request_dirty_guard(PendingLifecycleAction::LaunchDownloadedUpdate {
                installer_path: installer_path.clone(),
            })
        {
            self.launch_update_and_close(&installer_path, &update.html_url, window, cx);
        } else {
            self.dialog_host.update.phase =
                dialogs::update_dialog::UpdateDialogPhase::ReadyToInstall {
                    update,
                    installer_path,
                };
            self.sync_active_dialog_to_window(window, cx);
            cx.notify();
        }
    }

    pub(crate) fn launch_update_and_close(
        &mut self,
        installer_path: &Path,
        release_url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match crate::updater::launch_downloaded_update(installer_path) {
            Ok(()) => {
                dialogs::persist_and_close_dialog_window(self, window, cx);
                self.state.close_confirmed = true;
                window.remove_window();
            }
            Err(err) => {
                let cat = catalog(self.state.session.locale());
                let msg = cat
                    .format("update.launchError", &[("reason", &err.to_string())])
                    .unwrap_or_else(|_| err.to_string());
                self.dialog_host.update.phase = dialogs::update_dialog::UpdateDialogPhase::Error {
                    message: msg,
                    release_url: release_url.to_owned(),
                };
                self.open_dialog_for_kind(ActiveDialog::UpdateCheck, window, cx);
                cx.notify();
            }
        }
    }

    pub(crate) fn restart_auto_save_task(&mut self, cx: &mut Context<Self>) {
        let interval = self.state.settings.auto_save_interval;
        if self.auto_save_interval_active == Some(interval) {
            return;
        }
        self.auto_save_interval_active = Some(interval);
        self.auto_save_task = None;
        let Some(period) = interval.duration() else {
            return;
        };
        let weak = cx.entity().downgrade();
        self.auto_save_task = Some(cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor().timer(period).await;
                let keep_running = cx.update(|app| {
                    weak.update(app, |view, cx| {
                        view.run_auto_save_tick(cx);
                        true
                    })
                    .unwrap_or(false)
                });
                if !keep_running {
                    break;
                }
            }
        }));
    }

    fn run_auto_save_tick(&mut self, cx: &mut Context<Self>) {
        let lc = self.state.session.lifecycle();
        if !should_auto_save_docx(
            self.state.settings.auto_save_interval,
            lc.dirty,
            lc.requires_save_as(),
            lc.opened_format.clone(),
            is_canvas_read_only(&self.state.session),
            self.async_file_dialog_active,
        ) {
            return;
        }
        match execute_save_direct_detailed(&mut self.state) {
            Ok(_) => {
                self.bump_version_history_epoch();
                cx.notify();
            }
            Err(err) => {
                self.state.chrome.last_status_banner = Some(err.to_string());
                cx.notify();
            }
        }
    }

    fn poll_control_bridge(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(control) = self.runtime.control.as_mut() else {
            return false;
        };
        let effects = drain_control_bridge_into_state(control, &mut self.state);
        apply_version_pane_control_effects(
            effects,
            &mut self.version_refresh_epoch,
            &mut self.version_pane_key,
            &mut self.renaming_version_id,
            &mut self.version_focus_rename,
            &mut self.version_status_notice,
        );
        if effects.processed_change {
            if !self.state.chrome.is_panel_open(ActivePanel::Comments) {
                self.clear_comment_focus_and_inline_state();
            }
            self.drain_pending_compare_into_window(cx);
            if effects.clear_classic_popup {
                self.classic_menu.clear_popup();
            }
            if effects.direction_changed {
                self.sync_layout_direction(cx);
            }
            if effects.invalidate_caches {
                self.invalidate_document_caches();
            }
        }
        if effects.processed_change || effects.version_history_changed {
            cx.notify();
        }
        true
    }

    pub(crate) fn cycle_ruler_tab_alignment(&mut self, cx: &mut Context<Self>) {
        if is_ruler_read_only(&self.state.session) {
            return;
        }
        self.ruler_tab_alignment = next_ruler_tab_alignment(self.ruler_tab_alignment);
        if let Some(ruler) = self.last_ruler.as_mut() {
            ruler.active_tab_alignment = self.ruler_tab_alignment;
        }
        self.last_ruler_key = None;
        cx.notify();
    }

    fn horizontal_ruler_origin_x(&self, pane: SplitPaneFocus) -> Pixels {
        let recorded = if pane.is_secondary() {
            self.split_horizontal_ruler_bounds.get()
        } else {
            self.horizontal_ruler_bounds.get()
        };
        if f32::from(recorded.size.width) > 1.0 {
            recorded.origin.x
        } else if pane.is_secondary() {
            self.split_scroll_handle.bounds().origin.x
        } else {
            self.scroll_handle.bounds().origin.x
        }
    }

    fn vertical_ruler_origin_y(&self, pane: SplitPaneFocus) -> Pixels {
        let recorded = if pane.is_secondary() {
            self.split_vertical_ruler_bounds.get()
        } else {
            self.vertical_ruler_bounds.get()
        };
        if f32::from(recorded.size.height) > 1.0 {
            recorded.origin.y
        } else if pane.is_secondary() {
            self.split_scroll_handle.bounds().origin.y
        } else {
            self.scroll_handle.bounds().origin.y
        }
    }

    fn ruler_drag_pointer_x_pt(&self, window_x: Pixels, drag: RulerDragState) -> f64 {
        let local_x = f64::from(f32::from(window_x - self.horizontal_ruler_origin_x(drag.pane)));
        (local_x - drag.page_screen_left_px) / drag.zoom
    }

    fn ruler_drag_pointer_y_pt(&self, window_y: Pixels, drag: RulerDragState) -> f64 {
        let local_y = f64::from(f32::from(window_y - self.vertical_ruler_origin_y(drag.pane)));
        (local_y - drag.page_screen_top_px) / drag.zoom
    }

    fn active_drag_ruler(&self, pane: SplitPaneFocus) -> Option<&RulerState> {
        if pane.is_secondary() {
            self.last_split_ruler.as_ref().or(self.last_ruler.as_ref())
        } else {
            self.last_workspace_props
                .as_ref()
                .and_then(|p| p.ruler.as_ref())
                .or(self.last_ruler.as_ref())
        }
    }

    fn update_ruler_drag(
        &mut self,
        window_pos: Point<Pixels>,
        alt_bypass: bool,
        cx: &mut Context<Self>,
    ) {
        if is_ruler_read_only(&self.state.session) {
            self.ruler_drag = None;
            cx.notify();
            return;
        }
        let Some(mut drag) = self.ruler_drag else {
            return;
        };
        let Some(ruler) = self.active_drag_ruler(drag.pane) else {
            return;
        };
        let grid_spacing = f64::from(self.state.session.grid_config().sanitized().grid_spacing_pt);
        let snap = self.state.session.snap_to_grid();
        if drag.handle.is_vertical() {
            let raw_y_pt = self.ruler_drag_pointer_y_pt(window_pos.y, drag);
            let y_pt = ruler.snap_pointer_y_for_handle(
                drag.handle,
                raw_y_pt,
                grid_spacing,
                snap,
                alt_bypass,
            );
            drag.current_offset_pt = ruler.drag_offset_for_vertical_pointer(drag.handle, y_pt);
            drag.current_page_pos_pt = ruler.drag_page_pos_for_vertical_pointer(drag.handle, y_pt);
        } else {
            let raw_x_pt = self.ruler_drag_pointer_x_pt(window_pos.x, drag);
            let x_pt = ruler.snap_pointer_x_for_handle(
                drag.handle,
                raw_x_pt,
                grid_spacing,
                snap,
                alt_bypass,
            );
            drag.delta_y_px = f64::from(f32::from(window_pos.y)) - drag.start_window_y_px;
            drag.current_offset_pt = ruler.drag_offset_for_pointer(drag.handle, x_pt);
            drag.current_page_pos_pt = ruler.drag_page_pos_for_pointer(drag.handle, x_pt);
        }
        self.ruler_drag = Some(drag);
        cx.notify();
    }

    fn finish_ruler_drag(
        &mut self,
        window_pos: Point<Pixels>,
        alt_bypass: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(mut drag) = self.ruler_drag.take() else {
            return;
        };
        if is_ruler_read_only(&self.state.session) {
            cx.notify();
            return;
        }
        let move_dx = (f64::from(f32::from(window_pos.x)) - drag.start_window_x_px).abs();
        let move_dy = (f64::from(f32::from(window_pos.y)) - drag.start_window_y_px).abs();
        if move_dx < 2.0 && move_dy < 2.0 {
            cx.notify();
            return;
        }
        if let Some(ruler) = self.active_drag_ruler(drag.pane) {
            let grid_spacing =
                f64::from(self.state.session.grid_config().sanitized().grid_spacing_pt);
            let snap = self.state.session.snap_to_grid();
            let coord_pt = if drag.handle.is_vertical() {
                let raw_y_pt = self.ruler_drag_pointer_y_pt(window_pos.y, drag);
                ruler.snap_pointer_y_for_handle(
                    drag.handle,
                    raw_y_pt,
                    grid_spacing,
                    snap,
                    alt_bypass,
                )
            } else {
                drag.delta_y_px = f64::from(f32::from(window_pos.y)) - drag.start_window_y_px;
                let raw_x_pt = self.ruler_drag_pointer_x_pt(window_pos.x, drag);
                ruler.snap_pointer_x_for_handle(
                    drag.handle,
                    raw_x_pt,
                    grid_spacing,
                    snap,
                    alt_bypass,
                )
            };
            if let Some((cmd_name, params)) = ruler.command_for_drag(&drag, coord_pt)
                && let Ok(cmd) = CommandId::new(cmd_name)
            {
                let _ = self
                    .state
                    .session
                    .execute_command(CommandRequest::new(cmd, params));
                self.invalidate_document_caches();
            }
        }
        cx.notify();
    }

    fn ensure_close_guard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_guard_registered {
            return;
        }
        self.close_guard_registered = true;
        self.help_activation_sub =
            Some(cx.observe_window_activation(window, move |view, win, cx| {
                if !win.is_window_active() && view.help_pick.cancel() {
                    cx.notify();
                }
            }));
        if self.state.chrome.active_dialog != self.dialog_host.mounted_dialog {
            let weak_init = cx.entity().downgrade();
            window.defer(cx, move |win, app| {
                let _ =
                    weak_init.update(app, |view, cx| view.sync_active_dialog_to_window(win, cx));
            });
        }
        let weak = cx.entity().downgrade();
        window.on_window_should_close(cx, move |win, cx| {
            let weak_dlg = weak.clone();
            weak.update(cx, |view, cx| {
                let allow = view.state.request_window_close();
                if allow {
                    crate::ui::dialogs::persist_and_close_dialog_window(view, win, cx);
                    if let Some(handle) = view.regex_help_window.take() {
                        let _ = handle.window.update(cx, |_, w, _| w.remove_window());
                    }
                } else {
                    win.defer(cx, move |win, app| {
                        let _ = weak_dlg.update(app, |view, cx| {
                            view.sync_active_dialog_to_window(win, cx);
                        });
                    });
                    cx.notify();
                }
                allow
            })
            .unwrap_or(true)
        });
    }

    fn maybe_schedule_smoke_exit(&mut self, cx: &mut Context<Self>) {
        let Some(exit_ms) = self.smoke_exit_ms else {
            return;
        };
        if self.smoke_scheduled {
            return;
        }
        self.smoke_scheduled = true;
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(exit_ms))
                .await;
            cx.update(|app| {
                let _ = weak.update(app, |view, _| {
                    view.state.confirm_discard_and_close();
                });
                app.quit();
            });
        })
        .detach();
    }

    fn effective_show_ruler(&self) -> bool {
        self.state.chrome.show_ruler
            && !matches!(
                self.state.session.view_mode(),
                DocumentViewMode::ReadMode
                    | DocumentViewMode::PrintPreview
                    | DocumentViewMode::Outline
            )
    }

    fn drain_pipeline_gpu_drops(&mut self, window: &mut Window) {
        self.tile_cache.drain_gpu_drops(window);
        self.preview_tile_cache.drain_gpu_drops(window);
    }

    fn active_preview_generation(&self) -> Option<u64> {
        self.live_preview_ctrl
            .active_preview_generation(self.state.session.view_mode())
    }

    fn visible_pages_for_scroll(
        planner: &[PlannerPageBounds],
        scroll: &ScrollHandle,
        viewport: (f64, f64, f64),
        os_scale: f32,
    ) -> Vec<usize> {
        let offset = scroll.offset();
        let content_vx = (-f64::from(f32::from(offset.x))).max(0.0);
        let content_vy = (-f64::from(f32::from(offset.y))).max(0.0);
        visible_page_indices_for_viewport(
            planner,
            (content_vx, content_vy, viewport.0, viewport.1),
            viewport.2,
            os_scale,
        )
    }

    fn resolve_cached_geometry(
        &mut self,
        layout: &Arc<DocumentLayout>,
        revision: RevisionId,
        preview_gen: Option<u64>,
        viewport: (f64, f64, f32),
    ) -> (DocumentViewportGeometry, Arc<[PlannerPageBounds]>) {
        let (vp_w, zoom, os_scale) = viewport;
        let config = self.viewport_layout_config();
        let key = GeometryCacheKey {
            layout_ptr: Arc::as_ptr(layout) as usize,
            revision,
            preview_gen,
            page_count: layout.pages.len(),
            viewport_width_bits: vp_w.to_bits(),
            zoom_bits: zoom.to_bits(),
            os_scale_bits: os_scale.to_bits(),
            config,
        };
        if let Some((cached_key, cached_geom, cached_planner)) = self.geometry_cache.as_ref()
            && *cached_key == key
        {
            return (cached_geom.clone(), Arc::clone(cached_planner));
        }
        let geom =
            DocumentViewportGeometry::from_layout_with_config(layout, vp_w, zoom, os_scale, config);
        let planner: Arc<[PlannerPageBounds]> = Arc::from(geom.planner_pages());
        self.geometry_cache = Some((key, geom.clone(), Arc::clone(&planner)));
        (geom, planner)
    }

    fn plan_pane_tiles(
        &mut self,
        planner_pages: &[PlannerPageBounds],
        scroll: &ScrollHandle,
        viewport: (f64, f64, f64),
        os_scale: f32,
        cx: &mut Context<Self>,
    ) -> (Vec<usize>, Vec<PaintTileSlice>) {
        let (vp_w, vp_h, zoom) = viewport;
        let offset = scroll.offset();
        let content_vx = (-f64::from(f32::from(offset.x))).max(0.0);
        let content_vy = (-f64::from(f32::from(offset.y))).max(0.0);
        let preview_gen = self.active_preview_generation();
        let scheduled = if preview_gen.is_some() {
            let s = plan_visible_tiles_with_paint_cache(
                planner_pages,
                &self.preview_paint_cache,
                (content_vx, content_vy, vp_w, vp_h),
                zoom,
                os_scale,
            );
            self.preview_tile_cache.record_expected_slots(&s);
            s
        } else {
            let s = plan_visible_tiles_with_paint_cache(
                planner_pages,
                &self.paint_cache,
                (content_vx, content_vy, vp_w, vp_h),
                zoom,
                os_scale,
            );
            self.tile_cache.record_expected_slots(&s);
            s
        };
        let visible_pages: Vec<usize> = scheduled
            .iter()
            .map(|t| t.key.page_index)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let tiles = self.resolve_or_schedule_tiles(scheduled, preview_gen, cx);
        (visible_pages, tiles)
    }

    fn resolve_committed_layout_and_overlays(
        &mut self,
        window: &mut Window,
        is_print_preview: bool,
    ) -> Option<(
        Arc<DocumentLayout>,
        Vec<rocx_layout::SelectionRect>,
        Option<rocx_layout::CaretRect>,
    )> {
        let (selection_rects, caret_rect) = if is_print_preview {
            if self.state.session.ensure_layout().is_err() {
                self.drain_pipeline_gpu_drops(window);
                return None;
            }
            (Vec::new(), None)
        } else {
            let Ok(rects) = self.state.session.selection_rects() else {
                self.drain_pipeline_gpu_drops(window);
                return None;
            };
            let caret = self.state.session.caret_rect().ok().flatten();
            (rects, caret)
        };
        let Some(layout) = self.state.session.cached_layout().cloned() else {
            self.drain_pipeline_gpu_drops(window);
            return None;
        };
        Some((layout, selection_rects, caret_rect))
    }

    fn resolve_preview_selection_and_caret(
        &self,
        layout: &DocumentLayout,
    ) -> (
        Vec<rocx_layout::SelectionRect>,
        Option<rocx_layout::CaretRect>,
    ) {
        let sel = self.state.session.selection();
        let rects = if sel.is_collapsed() {
            Vec::new()
        } else {
            rocx_layout::selection_rects(layout, &sel.anchor(), &sel.focus())
        };
        let caret = rocx_layout::caret_at(layout, &sel.focus());
        (rects, caret)
    }

    fn sync_document_pipeline(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<DocumentWorkspaceProps> {
        let zoom = self.state.session.zoom();
        let os_scale = window.scale_factor();
        self.last_os_scale = os_scale;
        let show_ruler = self.effective_show_ruler();
        let split_mode = rendered_split_view_mode(&self.state.session);
        let split_ratio = self.state.chrome.split_ratio;
        let container_bounds = self.split_container_bounds.get();
        let (vp_w, vp_h) = resolve_primary_viewport_dimensions(
            window,
            &self.scroll_handle,
            show_ruler,
            split_mode,
            split_ratio,
            container_bounds,
        );
        let viewport_width_pt = (vp_w / zoom.max(0.1)).floor();
        self.state
            .session
            .set_viewport_width_pt(Some(viewport_width_pt));
        if self.state.session.cached_layout().is_none() {
            self.invalidate_document_caches();
        }
        let revision = self.state.session.store().revision();
        let preview_gen = self.active_preview_generation();
        let split_view_active = split_mode.is_active();
        let scroll_off = self.scroll_handle.offset();
        let split_off = self.split_scroll_handle.offset();
        let split_bounds_size = self.split_scroll_handle.bounds().size;
        let sel = self.state.session.selection();
        let ime_preedit = self
            .state
            .session
            .ime()
            .active()
            .map(|a| (a.paragraph_id, a.start_utf16, a.preedit_utf16_len));
        let grid_cfg = self.state.session.grid_config().sanitized();
        let pipeline_key = CanvasPipelineKey {
            doc_id: self.state.session.document_id().clone(),
            revision,
            preview_gen,
            story: sel.story().clone(),
            sel_anchor: sel.anchor(),
            sel_focus: sel.focus(),
            sel_drawing: sel.selected_drawing(),
            sel_table_cells: sel.table_cells().to_vec(),
            sel_sdt: sel.selected_sdt(),
            ime_preedit,
            scroll_bits: (
                f32::from(scroll_off.x).to_bits(),
                f32::from(scroll_off.y).to_bits(),
            ),
            split_scroll_bits: (
                f32::from(split_off.x).to_bits(),
                f32::from(split_off.y).to_bits(),
            ),
            vp_bits: (
                vp_w.to_bits(),
                vp_h.to_bits(),
                zoom.to_bits(),
                os_scale.to_bits(),
            ),
            split_vp_bits: (
                f64::from(f32::from(split_bounds_size.width)).to_bits(),
                f64::from(f32::from(split_bounds_size.height)).to_bits(),
            ),
            show_ruler,
            dark_canvas: self.state.session.dark_canvas(),
            ui_is_dark: cx.theme().is_dark(),
            view_mode: self.state.session.view_mode(),
            page_spread_mode: self.state.session.page_spread_mode(),
            hide_whitespace: self.state.session.hide_whitespace(),
            direction: self.state.session.direction(),
            locale: self.state.session.locale(),
            image_crop_mode: self.state.chrome.image_crop_mode,
            ruler_drag: self.ruler_drag,
            ruler_tab_alignment: self.ruler_tab_alignment,
            active_comment_id: self.state.session.active_comment_id().map(str::to_owned),
            markup_mode: self.state.session.markup_mode(),
            markup_filter_hash: self.state.session.markup_filter().fingerprint(),
            show_paragraph_marks: self.state.chrome.show_paragraph_marks,
            show_gridlines: self.state.session.show_gridlines(),
            show_baseline_grid: self.state.session.show_baseline_grid(),
            show_boundaries: self.state.session.show_boundaries(),
            show_style_spotlight: self.state.session.show_style_spotlight(),
            show_language_tags: self.state.session.show_language_tags(),
            form_design_mode: self.state.session.form_design_mode(),
            grid_config: grid_cfg,
            show_redaction_preview: self.dialog_host.redaction.show_preview,
            redaction_count: self.state.session.redaction_marks().len(),
            print_preview_page: self.state.chrome.print_preview.current_page_index,
            print_preview_grid: self.state.chrome.print_preview.grid,
            active_split_pane: self.state.chrome.active_split_pane,
            split_view_active,
            split_view_mode: split_mode,
            split_ratio_bits: split_ratio.to_bits(),
        };
        if self.last_canvas_pipeline_key.as_ref() == Some(&pipeline_key)
            && let Some(cached_props) = self.last_workspace_props.clone()
        {
            self.drain_pipeline_gpu_drops(window);
            return Some(cached_props);
        }
        let is_print_preview = self.state.session.view_mode() == DocumentViewMode::PrintPreview;

        let (committed_layout, committed_sel, committed_caret) =
            self.resolve_committed_layout_and_overlays(window, is_print_preview)?;
        let (layout, selection_rects, caret_rect) = if preview_gen.is_some()
            && let Some(prev_layout) = self
                .live_preview_ctrl
                .state
                .preview_layout
                .as_ref()
                .cloned()
        {
            let (rects, caret) = self.resolve_preview_selection_and_caret(&prev_layout);
            (prev_layout, rects, caret)
        } else {
            (committed_layout, committed_sel, committed_caret)
        };

        let doc_id = self.state.session.document_id().clone();
        let rev_key = (doc_id.clone(), revision);
        if preview_gen.is_none() && self.missing_fonts_key.as_ref() != Some(&rev_key) {
            self.missing_fonts = detect_missing_fonts(
                self.state.session.package(),
                &layout,
                self.state.session.fonts(),
            );
            self.missing_fonts_key = Some(rev_key);
        }

        let (geometry, planner_pages) =
            self.resolve_cached_geometry(&layout, revision, preview_gen, (vp_w, zoom, os_scale));
        let split_bot = if split_mode.is_active() {
            let bot_scroll = self.split_scroll_handle.clone();
            let (bot_w, bot_h) = match split_mode {
                SplitViewMode::SideBySide => resolve_split_side_by_side_dimensions(
                    &bot_scroll,
                    SideBySideFallbackDims {
                        container_w_px: f32::from(container_bounds.size.width),
                        split_ratio,
                        splitter_px: 6.0,
                        primary_vp_w: vp_w,
                        primary_vp_h: vp_h,
                        show_ruler,
                    },
                ),
                SplitViewMode::TopBottom | SplitViewMode::None => {
                    resolve_split_bottom_dimensions(&bot_scroll, vp_w, vp_h, show_ruler)
                }
            };
            let (bot_geometry, bot_planner) = if (bot_w - vp_w).abs() < 0.5 {
                (geometry.clone(), Arc::clone(&planner_pages))
            } else {
                let g = DocumentViewportGeometry::from_layout_with_config(
                    &layout,
                    bot_w,
                    zoom,
                    os_scale,
                    self.viewport_layout_config(),
                );
                let p: Arc<[PlannerPageBounds]> = Arc::from(g.planner_pages());
                (g, p)
            };
            Some((bot_geometry, bot_planner, bot_scroll, bot_w, bot_h))
        } else {
            None
        };

        let mut visible_indices = Self::visible_pages_for_scroll(
            &planner_pages,
            &self.scroll_handle,
            (vp_w, vp_h, zoom),
            os_scale,
        );
        if let Some((_, ref bot_planner, ref bot_scroll, bot_w, bot_h)) = split_bot {
            visible_indices.extend(Self::visible_pages_for_scroll(
                bot_planner,
                bot_scroll,
                (bot_w, bot_h, zoom),
                os_scale,
            ));
            visible_indices.sort_unstable();
            visible_indices.dedup();
        }

        // Keep selection highlights out of PagePaintCache so 120 FPS overlay quads paint
        // caret blinks and drag selections without forcing vello_cpu tile re-rasterization.
        let active_pkg: &OoxmlPackage = if preview_gen.is_some()
            && let Some(prev_pkg) = self.live_preview_ctrl.state.preview_package.as_ref()
        {
            prev_pkg.as_ref()
        } else {
            self.state.session.package()
        };
        let mut paint_options = canvas_paint_options_for_package(&self.state, active_pkg);
        apply_redaction_preview_to_paint_options(
            &mut paint_options,
            &self.state,
            &layout,
            active_pkg,
            self.dialog_host.redaction.show_preview,
        );
        let paint_res = if let Some(preview_id) = preview_gen {
            self.preview_paint_cache.sync_revision_arc(
                RevisionId(preview_id),
                &layout,
                &paint_options,
            );
            let res = self.preview_paint_cache.ensure_pages_painted(
                &visible_indices,
                &layout,
                active_pkg,
                self.state.session.fonts(),
                &paint_options,
            );
            if res.is_ok() {
                self.preview_tile_cache
                    .prune_deleted_pages(layout.pages.len());
            }
            res
        } else {
            self.paint_cache
                .sync_revision_arc(revision, &layout, &paint_options);
            let res = self.paint_cache.ensure_pages_painted(
                &visible_indices,
                &layout,
                active_pkg,
                self.state.session.fonts(),
                &paint_options,
            );
            if res.is_ok() {
                self.tile_cache.prune_deleted_pages(layout.pages.len());
            }
            res
        };
        if paint_res.is_err() {
            self.drain_pipeline_gpu_drops(window);
            return None;
        }
        if preview_gen.is_none() {
            let ruler_key = (
                doc_id,
                revision,
                self.state.session.ordered_selection().start.paragraph_id,
                self.state.session.locale(),
                Arc::as_ptr(&layout) as usize,
                self.ruler_tab_alignment,
            );
            if self.last_ruler_key.as_ref() != Some(&ruler_key) {
                let (cascade, _) = self.caret_cache.sync(&self.state.session);
                let mut built = RulerState::from_state_with_cascade(&self.state, &layout, cascade);
                if let Some(r) = built.as_mut() {
                    r.active_tab_alignment = self.ruler_tab_alignment;
                }
                self.last_ruler = built;
                self.last_ruler_key = Some(ruler_key);
            }
        }
        let base_ruler = self.last_ruler.clone();
        let caret_page_index = self.resolve_pipeline_active_page_index(
            is_print_preview,
            &layout,
            base_ruler.as_ref(),
        );
        let (active_page_index, primary_ruler, split_secondary_page_index, split_secondary_ruler) =
            self.resolve_split_pane_rulers(
                split_mode,
                base_ruler,
                &layout,
                &geometry,
                split_bot.as_ref().map(|(g, _, _, _, h)| (g, *h)),
                (
                    f64::from(f32::from(scroll_off.y)),
                    vp_h,
                    f64::from(f32::from(split_off.y)),
                    caret_page_index,
                ),
            );
        self.last_split_ruler = split_secondary_ruler.clone();
        let (top_drag_guide, bot_drag_guide) = resolve_split_drag_guides(
            self.ruler_drag,
            primary_ruler.as_ref(),
            split_secondary_ruler.as_ref(),
        );
        let (ime_rects, selected_drawing) = if is_print_preview {
            (Vec::new(), None)
        } else {
            let ime = self
                .state
                .session
                .ime()
                .active()
                .map(|active| {
                    let start = CaretPosition {
                        part_id: active.part_id.clone(),
                        paragraph_id: active.paragraph_id,
                        utf16_offset: active.start_utf16,
                    };
                    let end = CaretPosition {
                        part_id: active.part_id.clone(),
                        paragraph_id: active.paragraph_id,
                        utf16_offset: active.start_utf16.saturating_add(active.preedit_utf16_len),
                    };
                    rocx_layout::selection_rects(&layout, &start, &end)
                })
                .unwrap_or_default();
            let drawing = if is_canvas_read_only(&self.state.session) {
                None
            } else {
                self.state
                    .session
                    .selection()
                    .selected_drawing()
                    .and_then(|id| {
                        selected_drawing_rect(&layout, id).map(|(p, r, f)| (id, p, r, f))
                    })
            };
            (ime, drawing)
        };
        if should_exit_image_crop_mode(&self.state.session) {
            self.state.chrome.image_crop_mode = false;
        }
        let selected_drawing_is_shape = selected_drawing.is_some()
            && rocx_commands::selected_drawing_is_shape(&self.state.session);
        let selected_drawing_is_embedded_object = selected_drawing.is_some()
            && rocx_commands::selected_drawing_is_embedded_object(&self.state.session);
        let selected_drawing_crop = selected_drawing
            .map(|(id, _, _, _)| selected_drawing_crop_fraction(&self.state.session, id))
            .unwrap_or_default();
        let image_crop_mode = self.state.chrome.image_crop_mode
            && selected_drawing.is_some()
            && !selected_drawing_is_shape
            && !rocx_commands::selected_drawing_is_smartart(&self.state.session)
            && !rocx_commands::selected_drawing_is_media_or_ole(&self.state.session);
        let comment_icons = if preview_gen.is_some() {
            Vec::new()
        } else {
            self.review_ui_cache
                .sync_comment_icons(&self.state.session, &layout, &geometry)
        };
        let mut tokens =
            DocumentSurfaceTokens::for_surface(cx.theme().is_dark(), paint_options.dark_canvas);
        if paint_options.paper_color != Rgba8::WHITE {
            let eff_bg = rocx_paint_ir::adapt_paper_color_for_dark_canvas(
                paint_options.paper_color,
                paint_options.dark_canvas,
            );
            let bg_rgb =
                (u32::from(eff_bg.r) << 16) | (u32::from(eff_bg.g) << 8) | u32::from(eff_bg.b);
            tokens.paper_bg = gpui_kit::rgb(bg_rgb).into();
        }

        let top_scroll = self.scroll_handle.clone();
        let (visible_pages, tiles) = self.plan_pane_tiles(
            &planner_pages,
            &top_scroll,
            (vp_w, vp_h, zoom),
            os_scale,
            cx,
        );
        let ruler_unit = primary_ruler.as_ref().map_or_else(
            || RulerUnit::for_locale(self.state.session.locale()),
            |r| r.unit,
        );
        let suppressed_crop_rect = if image_crop_mode {
            selected_drawing.map(|(_, d_page, d_rect, _)| {
                (
                    d_page,
                    expanded_uncropped_drawing_rect(d_rect, selected_drawing_crop),
                )
            })
        } else {
            None
        };
        let active_table_id = if preview_gen.is_some()
            || is_print_preview
            || is_table_handles_suppressed(&self.state.session)
        {
            None
        } else {
            active_table_id_in_layout(
                &layout,
                self.state.session.ordered_selection().start.paragraph_id,
            )
        };
        let suppress_table_handles = preview_gen.is_some() || is_print_preview;
        let suppress_textbox_badges =
            preview_gen.is_some() || is_print_preview || is_canvas_read_only(&self.state.session);
        let shared = SharedPaneFrameInputs {
            layout: &layout,
            active_page_index,
            selection_rects,
            caret_rect,
            ime_rects,
            selected_drawing,
            selected_drawing_is_shape,
            selected_drawing_is_embedded_object,
            selected_drawing_crop,
            image_crop_mode,
            active_table_id,
            ruler_unit,
            comment_icons,
            suppressed_crop_rect,
            suppress_table_handles,
            suppress_textbox_badges,
            tokens,
            os_scale,
        };
        let top_frame = self.build_pane_canvas_frame(
            geometry.clone(),
            visible_pages,
            tiles,
            top_drag_guide,
            &shared,
        );
        self.canvas_view
            .update(cx, |cv, _| cv.sync_frame(top_frame));

        let split_bottom_geometry = split_bot.map(
            |(bot_geometry, bot_planner, bot_scroll, bot_w, bot_h)| {
                self.sync_secondary_split_frame(
                    SplitSecondaryPaneSync {
                        geometry: bot_geometry,
                        planner: bot_planner,
                        scroll: bot_scroll,
                        vp_w: bot_w,
                        vp_h: bot_h,
                        zoom,
                        os_scale,
                        is_preview: preview_gen.is_some(),
                        drag_guide: bot_drag_guide,
                        active_page_index: split_secondary_page_index,
                    },
                    &shared,
                    cx,
                )
            },
        );

        let props = DocumentWorkspaceProps {
            geometry,
            canvas_view: self.canvas_view.clone(),
            ruler: primary_ruler,
            drag_state: self.ruler_drag,
            horizontal_ruler_bounds: Rc::clone(&self.horizontal_ruler_bounds),
            vertical_ruler_bounds: Rc::clone(&self.vertical_ruler_bounds),
            active_tab_alignment: self.ruler_tab_alignment,
            locale: self.state.session.locale(),
            read_only: is_ruler_read_only(&self.state.session),
            show_ruler,
            active_page_index,
            pane: SplitPaneFocus::Top,
            tokens,
            split_bottom_geometry,
            split_secondary_ruler,
            split_secondary_page_index,
            split_secondary_show_ruler: split_mode.is_side_by_side() && show_ruler,
            help_registry: None,
        };
        self.last_canvas_pipeline_key = Some(pipeline_key);
        self.last_workspace_props = Some(props.clone());
        self.drain_pipeline_gpu_drops(window);
        Some(props)
    }

    fn resolve_pipeline_active_page_index(
        &mut self,
        is_print_preview: bool,
        layout: &DocumentLayout,
        base_ruler: Option<&RulerState>,
    ) -> usize {
        if is_print_preview {
            let total_pages = layout.pages.len().max(1);
            let clamped = self
                .state
                .chrome
                .print_preview
                .current_page_index
                .min(total_pages - 1);
            self.state.chrome.print_preview.current_page_index = clamped;
            clamped
        } else {
            base_ruler.map_or(0, |r| r.page_index)
        }
    }

    fn resolve_split_pane_rulers(
        &self,
        split_mode: SplitViewMode,
        base_ruler: Option<RulerState>,
        layout: &DocumentLayout,
        primary_geom: &DocumentViewportGeometry,
        secondary_geom: Option<(&DocumentViewportGeometry, f64)>,
        scroll_args: (f64, f64, f64, usize),
    ) -> (usize, Option<RulerState>, usize, Option<RulerState>) {
        let (primary_scroll_y, primary_vp_h, sec_scroll_y, caret_page) = scroll_args;
        if !split_mode.is_side_by_side() {
            return (caret_page, base_ruler, caret_page, None);
        }
        let primary_page = resolve_pane_ruler_page_index(
            primary_geom,
            primary_scroll_y,
            primary_vp_h,
            caret_page,
        );
        let primary_ruler = base_ruler.as_ref().map(|r| r.for_page(layout, primary_page));
        let (sec_page, sec_ruler) = if let Some((sec_geom, sec_h)) = secondary_geom {
            let page = resolve_pane_ruler_page_index(sec_geom, sec_scroll_y, sec_h, caret_page);
            let ruler = base_ruler.as_ref().map(|r| r.for_page(layout, page));
            (page, ruler)
        } else {
            (caret_page, base_ruler)
        };
        (primary_page, primary_ruler, sec_page, sec_ruler)
    }

    fn sync_secondary_split_frame(
        &mut self,
        sec: SplitSecondaryPaneSync,
        shared: &SharedPaneFrameInputs<'_>,
        cx: &mut Context<Self>,
    ) -> DocumentViewportGeometry {
        let (bot_visible, bot_tiles) = self.plan_pane_tiles(
            &sec.planner,
            &sec.scroll,
            (sec.vp_w, sec.vp_h, sec.zoom),
            sec.os_scale,
            cx,
        );
        let mut bot_frame = self.build_pane_canvas_frame(
            sec.geometry.clone(),
            bot_visible,
            bot_tiles,
            sec.drag_guide,
            shared,
        );
        bot_frame.active_page_index = sec.active_page_index;
        if !sec.is_preview {
            bot_frame.comment_icons =
                self.compute_comment_icons_for_geometry(shared.layout, &sec.geometry);
        }
        self.split_canvas_view
            .update(cx, |cv, _| cv.sync_frame(bot_frame));
        sec.geometry
    }

    fn compute_comment_icons_for_geometry(
        &mut self,
        layout: &Arc<DocumentLayout>,
        geometry: &DocumentViewportGeometry,
    ) -> Vec<CanvasCommentIcon> {
        let _ = self.review_ui_cache.sync_with_layout(&self.state.session, Some(layout));
        let anchors: Vec<(usize, PageCommentAnchor)> = layout
            .pages
            .iter()
            .flat_map(|page| {
                page.comment_anchors
                    .iter()
                    .cloned()
                    .map(move |anchor| (page.page_index, anchor))
            })
            .collect();
        layout_page_border_comment_icons(
            &self.review_ui_cache.comment_threads,
            &anchors,
            geometry,
            self.state.session.markup_mode(),
            self.state.session.markup_filter(),
            self.state.session.active_comment_id(),
        )
    }

    fn build_pane_canvas_frame(
        &self,
        geometry: DocumentViewportGeometry,
        visible_pages: Vec<usize>,
        tiles: Vec<PaintTileSlice>,
        ruler_drag_guide: Option<RulerDragGuide>,
        shared: &SharedPaneFrameInputs<'_>,
    ) -> CanvasRenderFrame {
        let band_by_page: BTreeMap<usize, (f64, f64)> = visible_pages
            .iter()
            .filter_map(|&idx| {
                geometry
                    .page_screen_rect(idx)
                    .map(|p| (idx, (p.visible_y_min_pt, p.visible_y_max_pt)))
            })
            .collect();
        let table_handles = if shared.suppress_table_handles {
            Vec::new()
        } else {
            extract_visible_table_handles(
                &self.state.session,
                shared.layout,
                &visible_pages,
                &band_by_page,
                geometry.zoom,
                shared.suppressed_crop_rect,
            )
        };
        let header_footer_overlays =
            collect_hf_overlays_for_pages(&self.state.session, shared.layout, &visible_pages);
        let textbox_badges = if shared.suppress_textbox_badges {
            Vec::new()
        } else {
            crate::ui::canvas_interaction::extract_visible_textbox_badges(
                shared.layout,
                &visible_pages,
                &band_by_page,
                geometry.zoom,
            )
        };
        CanvasRenderFrame {
            geometry,
            tiles,
            active_page_index: shared.active_page_index,
            visible_pages,
            selection_rects: shared.selection_rects.clone(),
            caret_rect: shared.caret_rect,
            ime_rects: shared.ime_rects.clone(),
            selected_drawing: shared.selected_drawing,
            selected_drawing_is_shape: shared.selected_drawing_is_shape,
            selected_drawing_is_embedded_object: shared.selected_drawing_is_embedded_object,
            selected_drawing_crop: shared.selected_drawing_crop,
            image_crop_mode: shared.image_crop_mode,
            table_handles,
            active_table_id: shared.active_table_id,
            ruler_unit: shared.ruler_unit,
            ruler_drag_guide,
            comment_icons: shared.comment_icons.clone(),
            header_footer_overlays,
            textbox_badges,
            tokens: shared.tokens,
            os_scale: shared.os_scale,
        }
    }

    fn resolve_or_schedule_tiles(
        &mut self,
        scheduled: Vec<ScheduledTile>,
        preview_gen: Option<u64>,
        cx: &mut Context<Self>,
    ) -> Vec<PaintTileSlice> {
        let miss_count = scheduled
            .iter()
            .filter(|tile| {
                if preview_gen.is_some() {
                    !self.preview_tile_cache.contains(&tile.key)
                } else {
                    !self.tile_cache.contains(&tile.key)
                }
            })
            .count();
        let allow_sync_fast_path = miss_count > 0 && miss_count <= 2;
        let sync_start = std::time::Instant::now();
        let sync_budget = std::time::Duration::from_millis(8);
        let fonts = self.state.session.fonts_arc().clone();
        let mut slices = Vec::with_capacity(scheduled.len());

        for tile in scheduled {
            let (image, is_exact) = if preview_gen.is_some() {
                self.preview_tile_cache.get_or_stale(&tile.key)
            } else {
                self.tile_cache.get_or_stale(&tile.key)
            };
            if is_exact && let Some(exact_img) = image {
                slices.push(PaintTileSlice {
                    scheduled: tile,
                    image: Some(exact_img),
                });
                continue;
            }
            let page_list = if preview_gen.is_some() {
                self.preview_paint_cache.page(tile.key.page_index)
            } else {
                self.paint_cache.page(tile.key.page_index)
            };
            let mut resolved_img = image;
            if let Some((page_list, _)) = page_list {
                if allow_sync_fast_path && sync_start.elapsed() < sync_budget {
                    let sync_res = if preview_gen.is_some() {
                        self.preview_tile_cache
                            .rasterize_sync_if_missing(&page_list, &tile, &fonts)
                    } else {
                        self.tile_cache
                            .rasterize_sync_if_missing(&page_list, &tile, &fonts)
                    };
                    if let Ok(fresh) = sync_res {
                        resolved_img = Some(fresh);
                    } else {
                        self.spawn_tile_rasterization(&tile, page_list, preview_gen, cx);
                    }
                } else {
                    self.spawn_tile_rasterization(&tile, page_list, preview_gen, cx);
                }
            }
            slices.push(PaintTileSlice {
                scheduled: tile,
                image: resolved_img,
            });
        }
        slices
    }

    fn notify_tile_updated(
        &mut self,
        key: TileKey,
        img: Arc<gpui_kit::RenderImage>,
        cx: &mut Context<Self>,
    ) {
        let mut patched = self.canvas_view.update(cx, |cv, cv_cx| {
            if cv.update_tile_image(key, Arc::clone(&img)) {
                cv_cx.notify();
                true
            } else {
                false
            }
        });
        if is_split_view_rendered(&self.state.session) {
            patched |= self.split_canvas_view.update(cx, |cv, cv_cx| {
                if cv.update_tile_image(key, Arc::clone(&img)) {
                    cv_cx.notify();
                    true
                } else {
                    false
                }
            });
        }
        if !patched {
            cx.notify();
        }
    }

    fn spawn_tile_rasterization(
        &mut self,
        scheduled: &ScheduledTile,
        page_list: Arc<rocx_paint_ir::PageDisplayList>,
        preview_gen: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let marked = if preview_gen.is_some() {
            self.preview_tile_cache.mark_in_flight(scheduled.key)
        } else {
            self.tile_cache.mark_in_flight(scheduled.key)
        };
        if !marked {
            return;
        }
        let key = scheduled.key;
        let req = scheduled.request;
        let fonts = self.state.session.fonts_arc().clone();
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let rendered =
                        rasterize_page_tile(&page_list, &req, &FontRegistryGlyphProvider(&fonts))
                            .map_err(RenderOrTileError::Render)?;
                    let byte_size = rendered.pixels.len();
                    let img = rgba_tile_into_render_image(rendered)?;
                    Ok::<_, RenderOrTileError>((byte_size, img))
                })
                .await;

            cx.update(|app| {
                let _ = weak.update(app, |view, cx| {
                    let current_scale_milli = scale_key_milli(effective_raster_scale(
                        view.state.session.zoom(),
                        view.last_os_scale,
                    ));
                    if let Some(preview_id) = preview_gen {
                        let Ok((byte_size, img)) = result else {
                            view.preview_tile_cache.clear_in_flight(&key);
                            return;
                        };
                        if view.active_preview_generation() != Some(preview_id) {
                            view.preview_tile_cache.clear_in_flight(&key);
                            return;
                        }
                        if view.preview_tile_cache.accept_rasterized_tile_for_slot(
                            key,
                            byte_size,
                            Arc::clone(&img),
                            current_scale_milli,
                        ) {
                            view.notify_tile_updated(key, img, cx);
                        }
                        return;
                    }

                    let Ok((byte_size, img)) = result else {
                        view.tile_cache.clear_in_flight(&key);
                        return;
                    };
                    if view.tile_cache.accept_rasterized_tile_for_slot(
                        key,
                        byte_size,
                        Arc::clone(&img),
                        current_scale_milli,
                    ) {
                        view.notify_tile_updated(key, img, cx);
                    }
                });
            });
        })
        .detach();
    }
}

struct SharedPaneFrameInputs<'a> {
    layout: &'a Arc<DocumentLayout>,
    active_page_index: usize,
    selection_rects: Vec<rocx_layout::SelectionRect>,
    caret_rect: Option<rocx_layout::CaretRect>,
    ime_rects: Vec<rocx_layout::SelectionRect>,
    selected_drawing: Option<(NodeId, usize, kurbo::Rect, bool)>,
    selected_drawing_is_shape: bool,
    selected_drawing_is_embedded_object: bool,
    selected_drawing_crop: rocx_layout::CropRectFraction,
    image_crop_mode: bool,
    active_table_id: Option<NodeId>,
    ruler_unit: RulerUnit,
    comment_icons: Vec<CanvasCommentIcon>,
    suppressed_crop_rect: Option<(usize, kurbo::Rect)>,
    suppress_table_handles: bool,
    suppress_textbox_badges: bool,
    tokens: DocumentSurfaceTokens,
    os_scale: f32,
}

struct SplitSecondaryPaneSync {
    geometry: DocumentViewportGeometry,
    planner: Arc<[PlannerPageBounds]>,
    scroll: ScrollHandle,
    vp_w: f64,
    vp_h: f64,
    zoom: f64,
    os_scale: f32,
    is_preview: bool,
    drag_guide: Option<RulerDragGuide>,
    active_page_index: usize,
}

#[derive(Debug, Clone, Copy)]
struct SideBySideFallbackDims {
    container_w_px: f32,
    split_ratio: f32,
    splitter_px: f32,
    primary_vp_w: f64,
    primary_vp_h: f64,
    show_ruler: bool,
}

fn resolve_split_side_by_side_dimensions(
    sec_scroll: &ScrollHandle,
    fallback: SideBySideFallbackDims,
) -> (f64, f64) {
    let bounds = sec_scroll.bounds();
    let raw_w = f64::from(f32::from(bounds.size.width));
    let raw_h = f64::from(f32::from(bounds.size.height));
    if raw_w > 1.0 && raw_h > 1.0 {
        return subtract_scrollbar_dimensions(raw_w, raw_h);
    }
    let ruler_pad = if fallback.show_ruler {
        RULER_THICKNESS_PX
    } else {
        0.0
    };
    let total_w = if fallback.container_w_px > 1.0 {
        fallback.container_w_px
    } else {
        (fallback.primary_vp_w + ruler_pad + SCROLLBAR_THICKNESS_PX) as f32 * 2.0
            + fallback.splitter_px
    };
    let (_, right_w) =
        compute_split_heights(total_w, fallback.split_ratio, fallback.splitter_px);
    let sec_w = (f64::from(right_w) - ruler_pad - SCROLLBAR_THICKNESS_PX).max(1.0);
    let sec_h = fallback.primary_vp_h.max(1.0);
    (sec_w, sec_h)
}

fn resolve_primary_viewport_dimensions(
    window: &Window,
    scroll_handle: &ScrollHandle,
    show_ruler: bool,
    split_mode: SplitViewMode,
    split_ratio: f32,
    split_container_bounds: Bounds<Pixels>,
) -> (f64, f64) {
    let bounds = scroll_handle.bounds();
    let w = f64::from(f32::from(bounds.size.width));
    let h = f64::from(f32::from(bounds.size.height));
    if w > 1.0 && h > 1.0 {
        return subtract_scrollbar_dimensions(w, h);
    }
    let win_size = window.viewport_size();
    let ruler_pad = if show_ruler { RULER_THICKNESS_PX } else { 0.0 };
    let container_w = f64::from(f32::from(split_container_bounds.size.width));
    let fallback_raw_w = if split_mode.is_side_by_side() {
        let total_w = if container_w > 1.0 {
            container_w
        } else {
            f64::from(f32::from(win_size.width))
        };
        let (left_w, _) = compute_split_heights(total_w as f32, split_ratio, 6.0);
        f64::from(left_w)
    } else {
        f64::from(f32::from(win_size.width))
    };
    let fallback_w = (fallback_raw_w - ruler_pad - SCROLLBAR_THICKNESS_PX).max(200.0);
    let fallback_h =
        (f64::from(f32::from(win_size.height)) - ruler_pad - SCROLLBAR_THICKNESS_PX - 64.0)
            .max(240.0);
    (fallback_w, fallback_h)
}

fn resolve_split_drag_guides(
    drag_state: Option<RulerDragState>,
    primary_ruler: Option<&RulerState>,
    secondary_ruler: Option<&RulerState>,
) -> (Option<RulerDragGuide>, Option<RulerDragGuide>) {
    let Some(drag) = drag_state else {
        return (None, None);
    };
    if drag.pane.is_secondary() {
        let guide = secondary_ruler.or(primary_ruler).map(|r| r.drag_guide_for_state(drag));
        (None, guide)
    } else {
        let guide = primary_ruler.map(|r| r.drag_guide_for_state(drag));
        (guide, None)
    }
}

fn subtract_scrollbar_dimensions(raw_w: f64, raw_h: f64) -> (f64, f64) {
    (
        (raw_w - SCROLLBAR_THICKNESS_PX).max(1.0),
        (raw_h - SCROLLBAR_THICKNESS_PX).max(1.0),
    )
}

fn resolve_split_bottom_dimensions(
    bot_scroll: &ScrollHandle,
    top_vp_w: f64,
    top_vp_h: f64,
    top_show_ruler: bool,
) -> (f64, f64) {
    let bounds = bot_scroll.bounds();
    let raw_w = f64::from(f32::from(bounds.size.width));
    let raw_h = f64::from(f32::from(bounds.size.height));
    let bot_w = if raw_w > 1.0 {
        (raw_w - SCROLLBAR_THICKNESS_PX).max(1.0)
    } else {
        top_vp_w
            + if top_show_ruler {
                RULER_THICKNESS_PX
            } else {
                0.0
            }
    };
    let bot_h = if raw_h > 1.0 {
        (raw_h - SCROLLBAR_THICKNESS_PX).max(top_vp_h * 0.5)
    } else {
        top_vp_h * 0.5
    };
    (bot_w, bot_h)
}

fn resolve_viewport_dimensions(
    window: &Window,
    scroll_handle: &ScrollHandle,
    show_ruler: bool,
) -> (f64, f64) {
    let bounds = scroll_handle.bounds();
    let w = f64::from(f32::from(bounds.size.width));
    let h = f64::from(f32::from(bounds.size.height));
    if w > 1.0 && h > 1.0 {
        return subtract_scrollbar_dimensions(w, h);
    }
    let win_size = window.viewport_size();
    let ruler_pad = if show_ruler { RULER_THICKNESS_PX } else { 0.0 };
    let fallback_w =
        (f64::from(f32::from(win_size.width)) - ruler_pad - SCROLLBAR_THICKNESS_PX).max(320.0);
    let fallback_h =
        (f64::from(f32::from(win_size.height)) - ruler_pad - SCROLLBAR_THICKNESS_PX - 64.0)
            .max(240.0);
    (fallback_w, fallback_h)
}

fn dispatch_picked_file_to_window(
    win_handle: &AnyWindowHandle,
    weak: &gpui_kit::WeakEntity<AppWorkspaceView>,
    kind: FileDialogKind,
    picked: Option<PathBuf>,
    app: &mut App,
) {
    let _ = win_handle.update(app, |_, window, app| {
        let _ = weak.update(app, |view, cx| {
            view.async_file_dialog_active = false;
            if let Some(path) = picked {
                view.apply_picked_file(kind, &path, window, cx);
            } else {
                cx.notify();
            }
        });
    });
}

fn dispatch_picked_files_to_window(
    win_handle: &AnyWindowHandle,
    weak: &gpui_kit::WeakEntity<AppWorkspaceView>,
    kind: FileDialogKind,
    paths: Vec<PathBuf>,
    app: &mut App,
) {
    let _ = win_handle.update(app, |_, window, app| {
        let _ = weak.update(app, |view, cx| {
            view.async_file_dialog_active = false;
            if paths.is_empty() {
                cx.notify();
                return;
            }
            if kind == FileDialogKind::MasterSubDoc {
                dialogs::formatting_dialogs::apply_picked_master_subdocs(view, &paths, window, cx);
            } else if kind == FileDialogKind::Open {
                let deduped = dialogs::multi_open_dialog::dedup_paths_preserving_order(paths);
                if deduped.is_empty() {
                    cx.notify();
                    return;
                }
                if deduped.len() == 1 {
                    view.apply_picked_file(FileDialogKind::Open, &deduped[0], window, cx);
                } else {
                    view.handle_multi_open_selection(deduped, window, cx);
                }
            } else if let Some(first) = paths.first() {
                view.apply_picked_file(kind, first, window, cx);
            }
        });
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SaveDialogMode {
    Default,
    Template,
    ForceDocx,
}

enum LossySaveDispatch {
    DirectSave,
    SaveAs(PathBuf),
    Export { path: PathBuf, format: &'static str },
}

const fn post_save_status_banner_key(outcome: &SaveOutcome) -> Option<&'static str> {
    if outcome.synced_from_markdown {
        Some("markdownSave.savedStrippedBanner")
    } else if outcome.synced_from_odt {
        Some("odtSave.savedStrippedBanner")
    } else {
        None
    }
}

fn dispatch_save_path_to_window(
    win_handle: &AnyWindowHandle,
    weak: &gpui_kit::WeakEntity<AppWorkspaceView>,
    picked: Option<PathBuf>,
    as_template: bool,
    app: &mut App,
) {
    let _ = win_handle.update(app, |_, window, app| {
        let _ = weak.update(app, |view, cx| {
            view.async_file_dialog_active = false;
            if let Some(path) = picked {
                view.apply_saved_file(&path, as_template, window, cx);
            } else {
                view.state.pending_lifecycle_action = None;
                cx.notify();
            }
        });
    });
}

fn dispatch_export_path_to_window(
    win_handle: &AnyWindowHandle,
    weak: &gpui_kit::WeakEntity<AppWorkspaceView>,
    picked: Option<PathBuf>,
    format: &str,
    app: &mut App,
) {
    let _ = win_handle.update(app, |_, window, app| {
        let _ = weak.update(app, |view, cx| {
            view.async_file_dialog_active = false;
            if let Some(path) = picked {
                view.apply_exported_file(&path, format, window, cx);
            } else {
                cx.notify();
            }
        });
    });
}

fn dispatch_redacted_pdf_path_to_window(
    win_handle: &AnyWindowHandle,
    weak: &gpui_kit::WeakEntity<AppWorkspaceView>,
    picked: Option<PathBuf>,
    app: &mut App,
) {
    let _ = win_handle.update(app, |_, _, app| {
        let _ = weak.update(app, |view, cx| {
            view.async_file_dialog_active = false;
            if let Some(path) = picked {
                dialogs::privacy_dialogs::apply_picked_redacted_pdf_path(view, &path, cx);
            } else {
                cx.notify();
            }
        });
    });
}

fn dispatch_extract_media_path_to_window(
    win_handle: &AnyWindowHandle,
    weak: &gpui_kit::WeakEntity<AppWorkspaceView>,
    node_id: u64,
    picked: Option<PathBuf>,
    app: &mut App,
) {
    let _ = win_handle.update(app, |_, _, app| {
        let _ = weak.update(app, |view, cx| {
            view.async_file_dialog_active = false;
            if let Some(path) = picked {
                let res = CommandId::new("media.extract")
                    .map_err(|e| rocx_commands::CommandError::BadRequest(e.to_string()))
                    .and_then(|cmd| {
                        view.state.session.execute_command(CommandRequest::new(
                            cmd,
                            serde_json::json!({
                                "nodeId": node_id,
                                "outputPath": path.to_string_lossy(),
                            }),
                        ))
                    });
                match res {
                    Ok(_) => {
                        view.dialog_host.media_ole.validation_error = None;
                        view.state.chrome.last_status_banner = None;
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        if view.state.chrome.active_dialog == ActiveDialog::InsertMediaOle {
                            view.dialog_host.media_ole.validation_error = Some(msg);
                        } else {
                            view.state.chrome.last_status_banner = Some(msg);
                        }
                    }
                }
            }
            cx.notify();
        });
    });
}

fn default_open_dir_for_kind(state: &DocumentWindowState, kind: FileDialogKind) -> Option<PathBuf> {
    match kind {
        FileDialogKind::NewFromTemplate | FileDialogKind::ImportStyles => {
            let lang_tag = state.effective_template_lang_tag();
            let lang_dir = state.profile.locale_templates_dir(lang_tag);
            if lang_dir.is_dir() {
                Some(lang_dir)
            } else {
                let dir = state.profile.templates_dir();
                dir.is_dir().then_some(dir)
            }
        }
        FileDialogKind::MasterTemplate => {
            let lang_tag = state.effective_template_lang_tag();
            let lang_dir = state.profile.locale_templates_dir(lang_tag);
            if lang_dir.is_dir() {
                Some(lang_dir)
            } else {
                let tpl_dir = state.profile.templates_dir();
                if tpl_dir.is_dir() {
                    Some(tpl_dir)
                } else {
                    state
                        .session
                        .lifecycle()
                        .source_path
                        .as_deref()
                        .and_then(Path::parent)
                        .map(Path::to_path_buf)
                }
            }
        }
        FileDialogKind::InstallDictionary | FileDialogKind::InstallDictionaryDic => {
            let dir = state.profile.dictionaries_dir();
            dir.is_dir().then_some(dir)
        }
        FileDialogKind::InstallCompliancePack => {
            let dir = state.profile.compliance_dir();
            dir.is_dir().then_some(dir)
        }
        FileDialogKind::Open
        | FileDialogKind::CompareDocx
        | FileDialogKind::MergeDocx
        | FileDialogKind::ExportRedactedPdf
        | FileDialogKind::MasterSubDoc
        | FileDialogKind::ExtractMedia => state
            .session
            .lifecycle()
            .source_path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf),
        _ => None,
    }
}

fn open_dialog_title(kind: FileDialogKind, cat: &rocx_i18n::Catalog) -> String {
    match kind {
        FileDialogKind::Open => "Open Document".to_owned(),
        FileDialogKind::NewFromTemplate => "New from Template".to_owned(),
        FileDialogKind::InsertImage | FileDialogKind::WatermarkImage => "Insert Picture".to_owned(),
        FileDialogKind::ReplaceImage => "Replace Picture".to_owned(),
        FileDialogKind::ImportStyles => "Import Styles from Template".to_owned(),
        FileDialogKind::CompareDocx => "Compare Documents".to_owned(),
        FileDialogKind::MergeDocx => cat.translate("nativeDialog.mergeDocx"),
        FileDialogKind::ExportRedactedPdf => cat.translate("nativeDialog.exportRedactedPdf"),
        FileDialogKind::Concordance => "Select Concordance File".to_owned(),
        FileDialogKind::MailMergeData => cat.translate("nativeDialog.mailMergeData"),
        FileDialogKind::MasterSubDoc => "Add Chapter (.docx)".to_owned(),
        FileDialogKind::MasterTemplate => cat.translate("dialogs.masterTemplate.title"),
        FileDialogKind::OleAttachment => "Choose Inert Attachment".to_owned(),
        FileDialogKind::EmbeddedMedia => "Choose Audio / Video File".to_owned(),
        FileDialogKind::MediaPoster => "Choose Poster Image".to_owned(),
        FileDialogKind::InstallDictionary => "Select Hunspell Affix (.aff)".to_owned(),
        FileDialogKind::InstallDictionaryDic => "Select Hunspell Wordlist (.dic)".to_owned(),
        FileDialogKind::InstallCompliancePack => {
            "Select Compliance Rule Package (.json)".to_owned()
        }
        FileDialogKind::ImportEditionLicense => "Select License File (.rocxlic)".to_owned(),
        _ => "Choose File".to_owned(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImagePaneInputRole {
    Width,
    Height,
    Opacity,
    AltText,
}

struct ImagePaneInputEntities {
    width: Entity<InputState>,
    height: Entity<InputState>,
    opacity: Entity<InputState>,
    alt_text: Entity<InputState>,
}

fn can_toggle_image_crop_mode(session: &EditorSession) -> bool {
    let crop_enabled = CommandId::new("image.crop")
        .ok()
        .is_some_and(|id| session.can_execute(&id).enabled);
    crop_enabled
        && !is_canvas_read_only(session)
        && session.view_mode() != DocumentViewMode::Outline
}

fn should_exit_image_crop_mode(session: &EditorSession) -> bool {
    !can_toggle_image_crop_mode(session)
}

pub(crate) fn reconcile_image_crop_mode(
    crop_mode: &mut bool,
    prev_selected: Option<NodeId>,
    current_selected: Option<NodeId>,
    session: &EditorSession,
) {
    if prev_selected != current_selected || should_exit_image_crop_mode(session) {
        *crop_mode = false;
    }
}

#[cfg(test)]
fn reconcile_image_selection_panel(
    active_panel: ActivePanel,
    last_selected: &mut Option<NodeId>,
    panel_before: &mut Option<ActivePanel>,
    current_selected: Option<NodeId>,
) -> Option<ActivePanel> {
    if *last_selected == current_selected {
        return None;
    }
    let prev = *last_selected;
    *last_selected = current_selected;
    match (prev, current_selected) {
        (None, Some(_)) => {
            if active_panel != ActivePanel::ImageSettings {
                *panel_before = Some(active_panel);
            }
            Some(ActivePanel::ImageSettings)
        }
        (Some(_), Some(_)) => Some(ActivePanel::ImageSettings),
        (Some(_), None) => {
            let restore = panel_before.take().unwrap_or(ActivePanel::None);
            (active_panel == ActivePanel::ImageSettings).then_some(restore)
        }
        (None, None) => None,
    }
}

pub(crate) fn selected_picture_node_for_sidebar(session: &EditorSession) -> Option<NodeId> {
    let node_id = session.selection().selected_drawing()?;
    if rocx_commands::selected_drawing_is_shape(session)
        || rocx_commands::selected_drawing_is_smartart(session)
        || rocx_commands::selected_drawing_is_media_or_ole(session)
    {
        return None;
    }
    Some(node_id)
}

impl AppWorkspaceView {
    /// Opens the contextual Image Settings sidebar on the Right dock when a drawing is selected,
    /// preserving any open Left dock pane (such as `Navigation`).
    pub(crate) fn open_image_sidebar_for_selection(&mut self) {
        if selected_picture_node_for_sidebar(&self.state.session).is_none()
            || self.state.chrome.is_panel_open(ActivePanel::ImageSettings)
        {
            return;
        }
        if self.panel_before_image_selection.is_none() {
            self.panel_before_image_selection = Some(self.state.chrome.pane_layout.right);
        }
        self.open_workspace_panel_in_dock(ActivePanel::ImageSettings, PaneDockSide::Right);
    }

    fn create_image_pane_input(
        &mut self,
        role: ImagePaneInputRole,
        initial: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let input = cx.new(|cx| InputState::new(window, cx));
        self.syncing_image_controls = true;
        input.update(cx, |inp, cx| inp.set_value(initial, window, cx));
        self.syncing_image_controls = false;
        let sub = cx.subscribe_in(
            &input,
            window,
            move |view, entity, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    if view.syncing_image_controls {
                        return;
                    }
                    let raw = entity.read(cx).value().to_string();
                    view.commit_image_pane_input(role, entity, &raw, window, cx);
                }
                _ => {}
            },
        );
        self._chrome_subscriptions.push(sub);
        input
    }

    fn ensure_image_pane_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ImagePaneInputEntities {
        let model = self.image_pane_model.clone();
        let w = match self.image_width_input.clone() {
            Some(existing) => existing,
            None => {
                let init = model
                    .as_ref()
                    .map_or_else(String::new, ImageSidebarModel::formatted_width);
                let created =
                    self.create_image_pane_input(ImagePaneInputRole::Width, init, window, cx);
                self.image_width_input = Some(created.clone());
                created
            }
        };
        let h = match self.image_height_input.clone() {
            Some(existing) => existing,
            None => {
                let init = model
                    .as_ref()
                    .map_or_else(String::new, ImageSidebarModel::formatted_height);
                let created =
                    self.create_image_pane_input(ImagePaneInputRole::Height, init, window, cx);
                self.image_height_input = Some(created.clone());
                created
            }
        };
        let op = match self.image_opacity_input.clone() {
            Some(existing) => existing,
            None => {
                let init = model
                    .as_ref()
                    .map_or_else(String::new, ImageSidebarModel::formatted_opacity);
                let created =
                    self.create_image_pane_input(ImagePaneInputRole::Opacity, init, window, cx);
                self.image_opacity_input = Some(created.clone());
                created
            }
        };
        let alt = match self.image_alt_text_input.clone() {
            Some(existing) => existing,
            None => {
                let init = model
                    .as_ref()
                    .map_or_else(String::new, |m| m.alt_text.clone());
                let created =
                    self.create_image_pane_input(ImagePaneInputRole::AltText, init, window, cx);
                let placeholder = catalog(self.state.session.locale())
                    .translate("dialogs.imageProperties.altTextPlaceholder");
                created.update(cx, |inp, cx| inp.set_placeholder(placeholder, window, cx));
                self.image_alt_text_input = Some(created.clone());
                created
            }
        };
        ImagePaneInputEntities {
            width: w,
            height: h,
            opacity: op,
            alt_text: alt,
        }
    }

    fn commit_image_pane_input(
        &mut self,
        role: ImagePaneInputRole,
        entity: &Entity<InputState>,
        raw: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(model) = self.image_pane_model.clone() else {
            return;
        };
        let cmd = match role {
            ImagePaneInputRole::Width => {
                model.dimension_change_command(true, raw, self.image_lock_aspect)
            }
            ImagePaneInputRole::Height => {
                model.dimension_change_command(false, raw, self.image_lock_aspect)
            }
            ImagePaneInputRole::Opacity => ImageSidebarModel::parse_opacity_input(raw)
                .map(|pct| model.opacity_command(pct, None)),
            ImagePaneInputRole::AltText => {
                if raw.trim() == model.alt_text.trim() {
                    return;
                }
                Some(model.alt_text_command(raw))
            }
        };
        if let Some(req) = cmd {
            match self.state.session.execute_command(req) {
                Ok(_) => {
                    self.invalidate_document_caches();
                    cx.notify();
                    return;
                }
                Err(err) => {
                    self.state.chrome.last_status_banner =
                        Some(localized_command_error(self.state.session.locale(), &err));
                }
            }
        }
        let revert = match role {
            ImagePaneInputRole::Width => model.formatted_width(),
            ImagePaneInputRole::Height => model.formatted_height(),
            ImagePaneInputRole::Opacity => model.formatted_opacity(),
            ImagePaneInputRole::AltText => model.alt_text,
        };
        self.syncing_image_controls = true;
        entity.update(cx, |inp, cx| inp.set_value(revert, window, cx));
        self.syncing_image_controls = false;
        cx.notify();
    }

    fn sync_image_input_if_unfocused(
        &mut self,
        entity_opt: Option<&Entity<InputState>>,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entity) = entity_opt else {
            return;
        };
        if entity.read(cx).focus_handle(cx).is_focused(window) {
            return;
        }
        if entity.read(cx).value().as_ref() != value {
            entity.update(cx, |inp, cx| inp.set_value(value, window, cx));
        }
    }

    fn sync_image_sidebar_for_selection(
        &mut self,
        doc_id: DocumentId,
        rev: RevisionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current_selected = selected_picture_node_for_sidebar(&self.state.session);
        reconcile_image_crop_mode(
            &mut self.state.chrome.image_crop_mode,
            self.last_selected_drawing,
            current_selected,
            &self.state.session,
        );
        let was_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        if reconcile_image_selection_layout(
            &mut self.state.chrome.pane_layout,
            &mut self.last_selected_drawing,
            &mut self.panel_before_image_selection,
            current_selected,
        ) {
            self.state.reconcile_pane_docks();
            self.reconcile_pane_ephemeral_ui_state(was_version);
        }

        let next_key = (doc_id, rev, current_selected, self.state.measurement_system);
        if self.image_pane_key.as_ref() == Some(&next_key) {
            return;
        }
        self.image_pane_key = Some(next_key);
        self.image_pane_model = current_selected.and_then(|_| {
            ImageSidebarModel::from_session(&self.state.session, self.state.measurement_system)
        });

        let Some(model) = self.image_pane_model.clone() else {
            return;
        };
        let w_ent = self.image_width_input.clone();
        let h_ent = self.image_height_input.clone();
        let op_ent = self.image_opacity_input.clone();
        let alt_ent = self.image_alt_text_input.clone();
        self.syncing_image_controls = true;
        self.sync_image_input_if_unfocused(w_ent.as_ref(), model.formatted_width(), window, cx);
        self.sync_image_input_if_unfocused(h_ent.as_ref(), model.formatted_height(), window, cx);
        self.sync_image_input_if_unfocused(op_ent.as_ref(), model.formatted_opacity(), window, cx);
        self.sync_image_input_if_unfocused(alt_ent.as_ref(), model.alt_text.clone(), window, cx);
        let slider_val = model.opacity_pct as f32;
        if (self.image_opacity_slider.read(cx).value().end() - slider_val).abs() >= 1.0 {
            self.image_opacity_slider
                .update(cx, |s, cx| s.set_value(slider_val, window, cx));
        }
        Self::sync_effect_slider(
            &self.image_brightness_slider,
            f32::from(model.effects.brightness),
            1.0,
            window,
            cx,
        );
        Self::sync_effect_slider(
            &self.image_contrast_slider,
            f32::from(model.effects.contrast),
            1.0,
            window,
            cx,
        );
        Self::sync_effect_slider(
            &self.image_saturation_slider,
            f32::from(model.effects.saturation),
            1.0,
            window,
            cx,
        );
        Self::sync_effect_slider(
            &self.image_gamma_slider,
            model.effects.gamma,
            0.02,
            window,
            cx,
        );
        self.syncing_image_controls = false;
    }

    fn sync_table_sidebar_for_caret(&mut self, doc_id: DocumentId, rev: RevisionId) {
        let current_table = active_table_node_id(&self.state.session);
        let has_selected_image = selected_picture_node_for_sidebar(&self.state.session).is_some();
        let was_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        if reconcile_table_caret_layout(
            &mut self.state.chrome.pane_layout,
            &mut self.table_caret_tracker,
            current_table,
            has_selected_image,
        ) {
            self.state.reconcile_pane_docks();
            self.reconcile_pane_ephemeral_ui_state(was_version);
        }

        let sel_para = self.state.session.ordered_selection().start.paragraph_id;
        let next_key = (
            doc_id,
            rev,
            current_table.map(|_| sel_para),
            self.state.measurement_system,
        );
        if self.table_pane_key.as_ref() == Some(&next_key) {
            return;
        }
        self.table_pane_key = Some(next_key);
        self.table_pane_model = TableSidebarModel::from_session(&self.state.session);
    }

    fn sync_effect_slider(
        slider: &Entity<SliderState>,
        target: f32,
        eps: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if (slider.read(cx).value().end() - target).abs() >= eps {
            slider.update(cx, |s, cx| s.set_value(target, window, cx));
        }
    }

    fn create_image_effect_sliders(cx: &mut Context<Self>) -> ImageEffectSliders {
        let make_offset_slider = |cx: &mut Context<Self>| {
            cx.new(|_| {
                SliderState::new()
                    .min(-100.0)
                    .max(100.0)
                    .step(1.0)
                    .default_value(0.0)
            })
        };
        let brightness = make_offset_slider(cx);
        let contrast = make_offset_slider(cx);
        let saturation = make_offset_slider(cx);
        let gamma = cx.new(|_| {
            SliderState::new()
                .min(0.10)
                .max(10.0)
                .step(0.05)
                .default_value(1.0)
        });
        let sub_offset =
            |cx: &mut Context<Self>, slider: &Entity<SliderState>, key: &'static str| {
                cx.subscribe(slider, move |view, _, event: &SliderEvent, cx| {
                    if view.syncing_image_controls {
                        return;
                    }
                    let (raw, is_release) = match event {
                        SliderEvent::Change(val) => (val.end(), false),
                        SliderEvent::Release(val) => (val.end(), true),
                    };
                    let val_i16 = raw.round().clamp(-100.0, 100.0) as i16;
                    let group = *view
                        .effects_drag_history_group
                        .get_or_insert_with(|| HistoryGroup::fresh().0);
                    if let Some(ref model) = view.image_pane_model {
                        let mut patch = serde_json::Map::new();
                        patch.insert(key.to_owned(), json!(val_i16));
                        let cmd = model.effect_patch_command(patch, Some(group));
                        if view.state.session.execute_command(cmd).is_ok() {
                            view.invalidate_document_caches();
                        }
                    }
                    if is_release {
                        view.effects_drag_history_group = None;
                    }
                    cx.notify();
                })
            };
        let sub_gamma = cx.subscribe(&gamma, |view, _, event: &SliderEvent, cx| {
            if view.syncing_image_controls {
                return;
            }
            let (raw, is_release) = match event {
                SliderEvent::Change(val) => (val.end(), false),
                SliderEvent::Release(val) => (val.end(), true),
            };
            let g_val = ((raw * 100.0).round() / 100.0).clamp(0.10, 10.0);
            let group = *view
                .effects_drag_history_group
                .get_or_insert_with(|| HistoryGroup::fresh().0);
            if let Some(ref model) = view.image_pane_model {
                let mut patch = serde_json::Map::new();
                patch.insert("gamma".to_owned(), json!(g_val));
                let cmd = model.effect_patch_command(patch, Some(group));
                if view.state.session.execute_command(cmd).is_ok() {
                    view.invalidate_document_caches();
                }
            }
            if is_release {
                view.effects_drag_history_group = None;
            }
            cx.notify();
        });
        let subs = vec![
            sub_offset(cx, &brightness, "brightness"),
            sub_offset(cx, &contrast, "contrast"),
            sub_offset(cx, &saturation, "saturation"),
            sub_gamma,
        ];
        ImageEffectSliders {
            brightness,
            contrast,
            saturation,
            gamma,
            subs,
        }
    }

    fn execute_image_sidebar_commands(
        &mut self,
        cmds: impl IntoIterator<Item = CommandRequest>,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        for req in cmds {
            match self.state.session.execute_command(req) {
                Ok(_) => changed = true,
                Err(err) => {
                    self.state.chrome.last_status_banner =
                        Some(localized_command_error(self.state.session.locale(), &err));
                    break;
                }
            }
        }
        if changed {
            self.invalidate_document_caches();
        }
        cx.notify();
    }

    fn ensure_find_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(ref existing) = self.find_input {
            return existing.clone();
        }
        let placeholder =
            catalog(self.state.session.locale()).translate("navigation.find.placeholder");
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let sub =
            cx.subscribe_in(
                &input,
                window,
                |view, entity, event: &InputEvent, _, cx| match event {
                    InputEvent::Change => {
                        view.find_query = entity.read(cx).value().to_string();
                        view.find_key = None;
                        view.active_find_index = 0;
                        cx.notify();
                    }
                    InputEvent::PressEnter { shift, .. } => {
                        if *shift {
                            view.step_find_match(-1, cx);
                        } else {
                            view.step_find_match(1, cx);
                        }
                    }
                    _ => {}
                },
            );
        self._chrome_subscriptions.push(sub);
        self.find_input = Some(input.clone());
        input
    }

    fn ensure_start_screen_search_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(ref existing) = self.start_screen_search_input {
            return existing.clone();
        }
        let placeholder =
            catalog(self.state.session.locale()).translate("startScreen.searchPlaceholder");
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let initial_query = self.state.chrome.start_screen.search_query.clone();
        if !initial_query.is_empty() {
            input.update(cx, |inp, cx| inp.set_value(initial_query, window, cx));
        }
        let sub = cx.subscribe_in(&input, window, |view, entity, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                view.state.chrome.start_screen.search_query = entity.read(cx).value().to_string();
                if view.state.chrome.start_screen.selected_category == StartScreenCategory::Settings
                {
                    view.state.chrome.start_screen.selected_category = StartScreenCategory::All;
                }
                cx.notify();
            }
        });
        self._chrome_subscriptions.push(sub);
        self.start_screen_search_input = Some(input.clone());
        input
    }

    pub(crate) fn trigger_open_start_screen(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_backstage(window, cx);
        if self
            .state
            .request_dirty_guard(PendingLifecycleAction::ShowStartScreen)
        {
            self.open_start_screen_now(window, cx);
        } else {
            self.sync_active_dialog_to_window(window, cx);
            cx.notify();
        }
    }

    fn open_start_screen_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.chrome.backstage_open = false;
        self.state.chrome.start_screen.visible = true;
        self.state.chrome.start_screen.selected_category = StartScreenCategory::All;
        self.home_template_language = None;
        self.backstage_templates_loaded = false;
        self.backstage_templates_lang = None;
        self.recent_preview_keys_source = None;
        self.recent_preview_keys.clear();
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn close_start_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = dismiss_start_screen_state(&mut self.state.chrome);
        self.apply_backstage_focus(Some(BackstageFocusTarget::Canvas), window, cx);
        cx.notify();
    }

    fn toggle_start_screen_on_startup(&mut self, cx: &mut Context<Self>) {
        self.state.settings.show_start_screen = !self.state.settings.show_start_screen;
        let _ = self.state.sync_and_persist_settings();
        cx.notify();
    }

    fn save_start_screen_settings(&mut self, cx: &mut Context<Self>) {
        let _ = save_start_screen_settings_state(&mut self.state);
        cx.notify();
    }

    fn toggle_pin_recent_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        let _ = self.state.settings.toggle_pin_recent_file(path);
        let _ = self.state.sync_and_persist_settings();
        cx.notify();
    }

    fn remove_recent_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        self.state.settings.remove_recent_file(path);
        let _ = self.state.sync_and_persist_settings();
        cx.notify();
    }

    fn ensure_comment_inputs(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<InputState>, Entity<InputState>, Entity<InputState>) {
        let locale = self.state.session.locale();
        let cat = catalog(locale);
        let composer = self.ensure_single_comment_input(
            CommentInputRole::Composer,
            cat.translate("comments.addComment"),
            window,
            cx,
        );
        let reply = self.ensure_single_comment_input(
            CommentInputRole::Reply,
            cat.translate("comments.replyPlaceholder"),
            window,
            cx,
        );
        let edit = self.ensure_single_comment_input(
            CommentInputRole::Edit,
            cat.translate("comments.editText"),
            window,
            cx,
        );
        (composer, reply, edit)
    }

    fn ensure_single_comment_input(
        &mut self,
        role: CommentInputRole,
        placeholder: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let slot = match role {
            CommentInputRole::Composer => &self.comment_composer_input,
            CommentInputRole::Reply => &self.comment_reply_input,
            CommentInputRole::Edit => &self.comment_edit_input,
        };
        if let Some(existing) = slot {
            return existing.clone();
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let sub = cx.subscribe_in(
            &input,
            window,
            move |view, entity, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { shift: false, .. } = event {
                    let text = entity.read(cx).value().to_string();
                    match role {
                        CommentInputRole::Composer => {
                            view.submit_new_comment_from_pane(text, window, cx)
                        }
                        CommentInputRole::Reply => {
                            if let Some(pid) = view.active_reply_comment_id.clone() {
                                view.submit_reply_from_pane(pid, text, window, cx);
                            }
                        }
                        CommentInputRole::Edit => {
                            if let Some(cid) = view.editing_comment_id.clone() {
                                view.submit_edit_from_pane(cid, text, window, cx);
                            }
                        }
                    }
                }
            },
        );
        self._chrome_subscriptions.push(sub);
        match role {
            CommentInputRole::Composer => self.comment_composer_input = Some(input.clone()),
            CommentInputRole::Reply => self.comment_reply_input = Some(input.clone()),
            CommentInputRole::Edit => self.comment_edit_input = Some(input.clone()),
        }
        input
    }

    fn clear_comment_focus_and_inline_state(&mut self) {
        self.focus_comment_composer = false;
        self.focus_comment_thread = false;
        self.active_reply_comment_id = None;
        self.editing_comment_id = None;
    }

    fn reconcile_pane_ephemeral_ui_state(&mut self, was_version: bool) {
        if !self.state.chrome.is_panel_open(ActivePanel::Comments) {
            self.clear_comment_focus_and_inline_state();
        }
        let is_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        if is_version && !was_version {
            self.bump_version_history_epoch();
        } else if !is_version {
            self.clear_version_pane_inline_state();
        }
    }

    fn current_workspace_split_size(&self, window: Option<&Window>) -> (f32, f32) {
        let bounds = self.workspace_split_bounds.get();
        let bw = f32::from(bounds.size.width);
        let bh = f32::from(bounds.size.height);
        if bw > 1.0 && bh > 1.0 {
            return (bw, bh);
        }
        if let Some(win) = window {
            let vp = win.viewport_size();
            return (
                f32::from(vp.width),
                (f32::from(vp.height) - 180.0).max(240.0),
            );
        }
        (DEFAULT_WINDOW_WIDTH_PX, DEFAULT_WINDOW_HEIGHT_PX - 180.0)
    }

    fn open_workspace_panel_in_dock(&mut self, panel: ActivePanel, dock: PaneDockSide) {
        let was_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        self.state.open_panel_in_dock(panel, dock);
        self.reconcile_pane_ephemeral_ui_state(was_version);
    }

    fn open_workspace_panel_preserving_slot(&mut self, panel: ActivePanel) {
        let was_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        self.state.open_panel_preserving_existing_slot(panel);
        self.reconcile_pane_ephemeral_ui_state(was_version);
    }

    fn toggle_workspace_panel_in_default_dock(&mut self, panel: ActivePanel) {
        let was_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        let _ = self.state.toggle_panel_in_dock(panel, None);
        self.reconcile_pane_ephemeral_ui_state(was_version);
        let _ = self.state.sync_and_persist_settings();
    }

    fn close_workspace_dock(&mut self, dock: PaneDockSide, cx: &mut Context<Self>) {
        let was_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        let was_table = self.state.chrome.is_panel_open(ActivePanel::TableSettings);
        let _ = self.state.close_dock(dock);
        if was_table && !self.state.chrome.is_panel_open(ActivePanel::TableSettings) {
            self.table_caret_tracker.dismissed_table_id = active_table_node_id(&self.state.session);
            self.table_caret_tracker.panel_before = None;
        }
        self.reconcile_pane_ephemeral_ui_state(was_version);
        let _ = self.state.sync_and_persist_settings();
        cx.notify();
    }

    fn close_workspace_detached(&mut self, cx: &mut Context<Self>) {
        let was_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        let was_table = self.state.chrome.is_panel_open(ActivePanel::TableSettings);
        let _ = self.state.close_detached_pane();
        self.detached_pane_drag = None;
        if was_table && !self.state.chrome.is_panel_open(ActivePanel::TableSettings) {
            self.table_caret_tracker.dismissed_table_id = active_table_node_id(&self.state.session);
            self.table_caret_tracker.panel_before = None;
        }
        self.reconcile_pane_ephemeral_ui_state(was_version);
        let _ = self.state.sync_and_persist_settings();
        cx.notify();
    }

    fn move_workspace_panel_to_dock(
        &mut self,
        panel: ActivePanel,
        target_dock: PaneDockSide,
        cx: &mut Context<Self>,
    ) {
        let was_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        if self.state.move_panel_to_dock(panel, target_dock) {
            self.detached_pane_drag = None;
            self.reconcile_pane_ephemeral_ui_state(was_version);
            let _ = self.state.sync_and_persist_settings();
            cx.notify();
        }
    }

    fn detach_workspace_dock(
        &mut self,
        dock: PaneDockSide,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let was_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        let vp_size = self.current_workspace_split_size(Some(window));
        if self.state.detach_dock_panel(dock, vp_size) {
            self.dock_resize_drag = None;
            self.reconcile_pane_ephemeral_ui_state(was_version);
            let _ = self.state.sync_and_persist_settings();
            cx.notify();
        }
    }

    fn redock_workspace_detached(&mut self, cx: &mut Context<Self>) {
        let was_version = self.state.chrome.is_panel_open(ActivePanel::VersionHistory);
        if self.state.redock_detached_pane(None) {
            self.detached_pane_drag = None;
            self.reconcile_pane_ephemeral_ui_state(was_version);
            let _ = self.state.sync_and_persist_settings();
            cx.notify();
        }
    }

    fn reset_workspace_dock_width(&mut self, dock: PaneDockSide, cx: &mut Context<Self>) {
        self.state.chrome.pane_layout.reset_dock_width(dock);
        let _ = self.state.sync_and_persist_settings();
        cx.notify();
    }

    fn start_dock_resize_drag(&mut self, dock: PaneDockSide, pointer_x_px: f32, window: &Window) {
        let (vp_w, _) = self.current_workspace_split_size(Some(window));
        let (eff_l, eff_r) = self.state.chrome.pane_layout.effective_widths(vp_w);
        let start_width_px = match dock {
            PaneDockSide::Left => eff_l,
            PaneDockSide::Right => eff_r,
        };
        self.dock_resize_drag = Some(DockResizeDragState {
            dock,
            start_pointer_x_px: pointer_x_px,
            start_width_px,
        });
    }

    fn update_dock_resize_drag(
        &mut self,
        pointer_x: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.dock_resize_drag else {
            return;
        };
        let is_rtl = LayoutDirection::global(cx).is_rtl();
        let delta = splitter_width_delta(
            drag.dock,
            f32::from(pointer_x) - drag.start_pointer_x_px,
            is_rtl,
        );
        let (vp_w, _) = self.current_workspace_split_size(Some(window));
        self.state
            .chrome
            .pane_layout
            .resize_dock(drag.dock, drag.start_width_px + delta, vp_w);
        cx.notify();
    }

    fn finish_dock_resize_drag(&mut self, cx: &mut Context<Self>) {
        if self.dock_resize_drag.take().is_some() {
            let _ = self.state.sync_and_persist_settings();
            cx.notify();
        }
    }

    fn start_detached_pane_drag(
        &mut self,
        kind: DetachedDragKind,
        pointer: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(detached) = self.state.chrome.pane_layout.detached else {
            return;
        };
        self.detached_pane_drag = Some(DetachedPaneDragState {
            kind,
            start_pointer_px: (f32::from(pointer.x), f32::from(pointer.y)),
            start_bounds: detached.bounds,
        });
        cx.notify();
    }

    fn update_detached_pane_drag(
        &mut self,
        pointer: Point<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.detached_pane_drag else {
            return;
        };
        let vp_size = self.current_workspace_split_size(Some(window));
        let Some(detached) = self.state.chrome.pane_layout.detached.as_mut() else {
            self.detached_pane_drag = None;
            return;
        };
        let dx = f32::from(pointer.x) - drag.start_pointer_px.0;
        let dy = f32::from(pointer.y) - drag.start_pointer_px.1;
        match drag.kind {
            DetachedDragKind::Move => {
                detached.bounds = DetachedWindowBounds::new(
                    drag.start_bounds.x_px + dx,
                    drag.start_bounds.y_px + dy,
                    drag.start_bounds.width_px,
                    drag.start_bounds.height_px,
                )
                .clamp_to_viewport(vp_size);
            }
            DetachedDragKind::Resize => {
                let is_rtl = LayoutDirection::global(cx).is_rtl();
                if is_rtl {
                    let next_w = (drag.start_bounds.width_px - dx).clamp(
                        crate::ui::side_panes::MIN_PANE_WIDTH_PX,
                        crate::ui::side_panes::MAX_PANE_WIDTH_PX,
                    );
                    let width_delta = next_w - drag.start_bounds.width_px;
                    detached.bounds = DetachedWindowBounds::new(
                        drag.start_bounds.x_px - width_delta,
                        drag.start_bounds.y_px,
                        next_w,
                        drag.start_bounds.height_px + dy,
                    )
                    .clamp_to_viewport(vp_size);
                } else {
                    detached.bounds = DetachedWindowBounds::new(
                        drag.start_bounds.x_px,
                        drag.start_bounds.y_px,
                        drag.start_bounds.width_px + dx,
                        drag.start_bounds.height_px + dy,
                    )
                    .clamp_to_viewport(vp_size);
                }
            }
        }
        self.state.chrome.last_detached_bounds = Some(detached.bounds);
        cx.notify();
    }

    fn finish_detached_pane_drag(&mut self, cx: &mut Context<Self>) {
        if self.detached_pane_drag.take().is_some() {
            if let Some(det) = self.state.chrome.pane_layout.detached {
                self.state.chrome.last_detached_bounds = Some(det.bounds);
            }
            let _ = self.state.sync_and_persist_settings();
            cx.notify();
        }
    }

    fn consume_comment_focus_requests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.state.chrome.is_panel_open(ActivePanel::Comments) {
            self.clear_comment_focus_and_inline_state();
            return;
        }
        if self.focus_comment_composer {
            self.focus_comment_composer = false;
            self.focus_comment_thread = false;
            if let Some(ref composer) = self.comment_composer_input {
                composer.update(cx, |input, cx| input.focus(window, cx));
            }
        } else if self.focus_comment_thread {
            self.focus_comment_thread = false;
            if self.editing_comment_id.is_some()
                && let Some(ref edit_input) = self.comment_edit_input
            {
                edit_input.update(cx, |input, cx| input.focus(window, cx));
            } else if self.active_reply_comment_id.is_some()
                && let Some(ref reply_input) = self.comment_reply_input
            {
                reply_input.update(cx, |input, cx| input.focus(window, cx));
            }
        }
    }

    fn apply_backstage_focus(
        &self,
        target: Option<BackstageFocusTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            Some(BackstageFocusTarget::WorkspaceRoot) => window.focus(&self.focus_handle, cx),
            Some(BackstageFocusTarget::Canvas) => {
                let canvas_focus = self.canvas_view.read(cx).focus_handle(cx);
                window.focus(&canvas_focus, cx);
            }
            None => {}
        }
    }

    fn close_backstage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = set_backstage_open_state(
            &mut self.state.chrome,
            false,
            &mut self.backstage_templates_loaded,
        );
        self.apply_backstage_focus(target, window, cx);
    }

    /// Opens `ActivePanel::Comments` and requests composer input focus when comment creation is enabled.
    pub(crate) fn trigger_new_comment_composer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_chrome_slot("comment.new", None, window, cx);
    }

    /// Selects `comment_id`, opens `ActivePanel::Comments`, scrolls to its anchor, and requests thread focus.
    pub(crate) fn select_comment_and_open_pane(
        &mut self,
        comment_id: &str,
        cx: &mut Context<Self>,
    ) {
        self.open_workspace_panel_preserving_slot(ActivePanel::Comments);
        if let Some((page_index, y_pt)) = jump_to_comment(&mut self.state.session, comment_id)
            && let Some(layout) = self.state.session.cached_layout().cloned()
        {
            self.scroll_to_page_anchor_y(&layout, page_index, y_pt);
        }
        self.focus_comment_composer = false;
        self.focus_comment_thread = self.state.chrome.active_dialog == ActiveDialog::None;
        cx.notify();
    }

    fn execute_comment_pane_command(
        &mut self,
        req: CommandRequest,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match self.state.session.execute_command(req) {
            Ok(_) => {
                self.state.chrome.last_status_banner = None;
                self.invalidate_document_caches();
                window.refresh();
                cx.notify();
                true
            }
            Err(err) => {
                self.state.chrome.last_status_banner =
                    Some(localized_command_error(self.state.session.locale(), &err));
                cx.notify();
                false
            }
        }
    }

    fn submit_new_comment_from_pane(
        &mut self,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if text.trim().is_empty() {
            self.state.chrome.last_status_banner =
                Some(catalog(self.state.session.locale()).translate("comments.editEmpty"));
            cx.notify();
            return;
        }
        let Ok(req) = create_comment_command(&text) else {
            return;
        };
        if self.execute_comment_pane_command(req, window, cx) {
            if let Some(ref input) = self.comment_composer_input {
                input.update(cx, |inp, cx| inp.set_value(String::new(), window, cx));
            }
            self.scroll_to_caret_after_navigation();
        }
    }

    fn start_reply_from_pane(
        &mut self,
        comment_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.editing_comment_id = None;
        self.active_reply_comment_id = Some(comment_id);
        let (_, reply_input, _) = self.ensure_comment_inputs(window, cx);
        reply_input.update(cx, |inp, cx| {
            inp.set_value(String::new(), window, cx);
            inp.focus(window, cx);
        });
        cx.notify();
    }

    fn submit_reply_from_pane(
        &mut self,
        parent_comment_id: String,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if text.trim().is_empty() {
            self.state.chrome.last_status_banner =
                Some(catalog(self.state.session.locale()).translate("comments.editEmpty"));
            cx.notify();
            return;
        }
        let Ok(req) = reply_comment_command(&parent_comment_id, &text) else {
            return;
        };
        if self.execute_comment_pane_command(req, window, cx) {
            self.active_reply_comment_id = None;
            if let Some(ref input) = self.comment_reply_input {
                input.update(cx, |inp, cx| inp.set_value(String::new(), window, cx));
            }
        }
    }

    fn start_edit_from_pane(
        &mut self,
        comment_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial_text =
            find_cached_comment_text(self.review_ui_cache.comment_threads(), &comment_id);
        self.active_reply_comment_id = None;
        self.editing_comment_id = Some(comment_id);
        let (_, _, edit_input) = self.ensure_comment_inputs(window, cx);
        edit_input.update(cx, |inp, cx| {
            inp.set_value(initial_text, window, cx);
            inp.focus(window, cx);
        });
        cx.notify();
    }

    fn submit_edit_from_pane(
        &mut self,
        comment_id: String,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if text.trim().is_empty() {
            self.state.chrome.last_status_banner =
                Some(catalog(self.state.session.locale()).translate("comments.editEmpty"));
            cx.notify();
            return;
        }
        let Ok(req) = edit_comment_command(&comment_id, &text) else {
            return;
        };
        if self.execute_comment_pane_command(req, window, cx) {
            self.editing_comment_id = None;
            if let Some(ref input) = self.comment_edit_input {
                input.update(cx, |inp, cx| inp.set_value(String::new(), window, cx));
            }
        }
    }

    fn cancel_inline_comment_from_pane(&mut self, cx: &mut Context<Self>) {
        self.active_reply_comment_id = None;
        self.editing_comment_id = None;
        cx.notify();
    }

    fn toggle_resolve_comment_from_pane(
        &mut self,
        comment_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_done = self
            .review_ui_cache
            .comments_model()
            .threads
            .iter()
            .find(|t| t.comment_id == comment_id)
            .is_some_and(|t| t.done);
        let Ok(req) = resolve_comment_command(&comment_id, !is_done) else {
            return;
        };
        let _ = self.execute_comment_pane_command(req, window, cx);
    }

    /// Selects `comment_id`, opens the Comments side pane, and switches its card into inline edit mode.
    pub(crate) fn open_and_edit_comment(
        &mut self,
        comment_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_comment_and_open_pane(comment_id, cx);
        let layout = self.state.session.cached_layout().cloned();
        let _ = self
            .review_ui_cache
            .sync_with_layout(&self.state.session, layout.as_ref());
        self.start_edit_from_pane(comment_id.to_owned(), window, cx);
    }

    pub(crate) fn delete_comment_from_pane(
        &mut self,
        comment_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(req) = delete_comment_command(&comment_id) else {
            return;
        };
        if self.execute_comment_pane_command(req, window, cx) {
            if self.active_reply_comment_id.as_deref() == Some(comment_id.as_str()) {
                self.active_reply_comment_id = None;
            }
            if self.editing_comment_id.as_deref() == Some(comment_id.as_str()) {
                self.editing_comment_id = None;
            }
        }
    }

    fn jump_to_comment_from_pane(
        &mut self,
        comment_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((page_index, y_pt)) = jump_to_comment(&mut self.state.session, &comment_id)
            && let Some(layout) = self.state.session.cached_layout().cloned()
        {
            self.scroll_to_page_anchor_y(&layout, page_index, y_pt);
        }
        window.refresh();
        cx.notify();
    }

    fn jump_to_change_from_pane(
        &mut self,
        group_id: RevisionChangeId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((page_index, y_pt)) = jump_to_change_group(&mut self.state.session, group_id)
            && let Some(layout) = self.state.session.cached_layout().cloned()
        {
            self.scroll_to_page_anchor_y(&layout, page_index, y_pt);
        }
        window.refresh();
        cx.notify();
    }

    /// Dispatches a Ribbon/StatusBar/Classic/Pane slot through `HostChromeRouter` with host callbacks.
    pub(crate) fn activate_chrome_slot(
        &mut self,
        slot_id: &'static str,
        value: Option<Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.clear_live_preview(cx);
        self.state.chrome.ribbon_flyout_tab = None;
        if self.try_handle_immediate_chrome_slot(slot_id, &value, window, cx) {
            return;
        }
        let Ok(prepared_value) = self.prepare_slot_value(slot_id, value, window, cx) else {
            cx.notify();
            return;
        };
        if slot_id == "master.insertSubDocument"
            && prepared_value
                .as_ref()
                .is_none_or(|v| v.get("targetPath").is_none())
        {
            if let Some(after_id) = prepared_value
                .as_ref()
                .and_then(|v| v.get("insertAfterBlockId"))
                .and_then(Value::as_u64)
                .map(NodeId)
            {
                self.dialog_host.master_document.insert_after_block_id = Some(after_id);
            } else {
                self.dialog_host
                    .master_document
                    .capture_insert_anchor_from_session(&self.state.session);
            }
        }

        let preload_style_id = Self::extract_preload_style_id(slot_id, prepared_value.as_ref());
        let mut callbacks = WindowChromeCallbacks::default();
        let res = HostChromeRouter::activate_slot(
            &mut self.state,
            slot_id,
            prepared_value,
            &mut callbacks,
        );
        self.state.chrome.chrome_mode = self.state.session.chrome_mode();

        let should_invalidate = apply_comment_slot_activation(
            &mut self.state,
            slot_id,
            &res,
            &mut self.focus_comment_composer,
            &mut self.focus_comment_thread,
        );
        self.sync_panels_after_chrome_slot(slot_id, callbacks.host_actions, window, cx);
        if self.state.close_confirmed {
            return;
        }
        self.open_dialog_from_chrome_result(&res, preload_style_id, window, cx);
        self.finalize_chrome_activation(slot_id, &res, should_invalidate, window, cx);
        cx.notify();
    }

    fn try_handle_immediate_chrome_slot(
        &mut self,
        slot_id: &'static str,
        value: &Option<Value>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match slot_id {
            "file.new" => {
                self.close_backstage(window, cx);
                self.trigger_new_blank(window, cx);
                true
            }
            "file.save" => {
                self.close_backstage(window, cx);
                self.trigger_save(window, cx);
                true
            }
            "image.cropApply" | "image.cropCancel" => {
                self.state.chrome.image_crop_mode = false;
                cx.notify();
                true
            }
            "image.crop" => {
                let open_dialog = value
                    .as_ref()
                    .and_then(|v| v.get("dialog").and_then(Value::as_bool))
                    == Some(true);
                if open_dialog && can_toggle_image_crop_mode(&self.state.session) {
                    self.state.chrome.image_crop_mode = false;
                    self.open_dialog_for_kind(ActiveDialog::ImageCrop, window, cx);
                    cx.notify();
                    return true;
                }
                if value.is_none() && can_toggle_image_crop_mode(&self.state.session) {
                    self.state.chrome.image_crop_mode = !self.state.chrome.image_crop_mode;
                    cx.notify();
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    fn sync_panels_after_chrome_slot(
        &mut self,
        slot_id: &'static str,
        host_actions: Vec<HostRequestedAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.state.chrome.is_panel_open(ActivePanel::Comments) {
            self.active_reply_comment_id = None;
            self.editing_comment_id = None;
        }
        if slot_id == "version.history"
            && self.state.chrome.is_panel_open(ActivePanel::VersionHistory)
        {
            self.bump_version_history_epoch();
        } else if !self.state.chrome.is_panel_open(ActivePanel::VersionHistory) {
            self.clear_version_pane_inline_state();
        }
        for action in host_actions {
            self.trigger_host_action(action, window, cx);
        }
    }

    fn open_dialog_from_chrome_result(
        &mut self,
        res: &ChromeActivationResult,
        preload_style_id: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let ChromeActivationResult::DialogOpened {
            slot_id: opened_slot,
            dialog,
        } = *res
        {
            self.pending_dialog_style_id = preload_style_id;
            if dialog == ActiveDialog::Equation {
                self.dialog_host.pending_equation_id = None;
                self.dialog_host.pending_equation_slot = Some(opened_slot);
            }
            if dialog == ActiveDialog::InsertMediaOle {
                self.dialog_host.pending_media_ole_tab = match opened_slot {
                    "insert.media" => Some(dialogs::formatting_dialogs::MediaOleTab::Media),
                    _ => Some(dialogs::formatting_dialogs::MediaOleTab::Ole),
                };
            }
            if dialog == ActiveDialog::ContentControl {
                self.dialog_host.pending_content_control_insert =
                    opened_slot == "insert.contentControl";
            }
            if dialog == ActiveDialog::Settings {
                self.dialog_host.pending_settings_tab = (opened_slot == "tools.dictionaries")
                    .then_some(dialogs::shell_dialogs::SettingsTab::Proofing);
                if opened_slot == "tools.dictionaries"
                    && self.dialog_host.mounted_dialog == ActiveDialog::Settings
                {
                    self.dialog_host.mounted_dialog = ActiveDialog::None;
                }
            }
            self.open_dialog_for_kind(dialog, window, cx);
        }
    }

    fn finalize_chrome_activation(
        &mut self,
        slot_id: &'static str,
        res: &ChromeActivationResult,
        should_invalidate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if (slot_id.starts_with("file.")
            && !matches!(slot_id, "file.updateAttachedTemplate" | "file.exit"))
            || slot_id == "app.settings"
        {
            self.close_backstage(window, cx);
        }
        self.finalize_slot_side_effects(slot_id, res, window, cx);
        if matches!(
            res,
            ChromeActivationResult::Executed { .. }
                | ChromeActivationResult::HostViewToggled { .. }
        ) {
            self.announce_toggle_slot_state(slot_id);
        }
        if should_invalidate || self.state.session.cached_layout().is_none() {
            self.invalidate_document_caches();
        }
        if should_scroll_after_navigation_slot(slot_id)
            && matches!(res, ChromeActivationResult::Executed { .. })
        {
            self.scroll_to_caret_after_navigation();
        } else if matches!(
            slot_id,
            "view.singlePage"
                | "view.multiPage"
                | "view.bookView"
                | "view.hideWhitespace"
                | "view.printLayout"
                | "view.webLayout"
                | "view.draftView"
        ) && matches!(res, ChromeActivationResult::Executed { .. })
        {
            self.ensure_caret_visible();
        }
    }

    fn extract_preload_style_id(slot_id: &str, prepared_value: Option<&Value>) -> Option<String> {
        if matches!(
            slot_id,
            "styles.modify" | "table.editTableStyle" | "table.style"
        ) {
            prepared_value
                .and_then(|v| v.get("styleId"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        } else {
            None
        }
    }

    fn prepare_slot_value(
        &mut self,
        slot_id: &str,
        value: Option<Value>,
        window: &Window,
        cx: &App,
    ) -> Result<Option<Value>, ()> {
        if value.is_some() {
            return Ok(value);
        }
        match slot_id {
            "view.zoom_fit_width" | "view.zoom_fit_page" | "view.zoom_optimal" => {
                let (vp_w, vp_h) = resolve_viewport_dimensions(
                    window,
                    self.active_scroll_handle(),
                    self.effective_show_ruler(),
                );
                Ok(Some(json!({
                    "viewportWidthPt": vp_w,
                    "viewportHeightPt": vp_h,
                })))
            }
            "file.updateAttachedTemplate" => Ok(Some(backstage_update_template_payload(
                &self.state.profile,
                self.state.session.sandbox(),
            ))),
            "edit.paste" | "edit.pastePlain" => {
                let Some(cmd_id) = CommandId::new("edit.paste").ok() else {
                    return Ok(None);
                };
                let mode = if slot_id == "edit.pastePlain" {
                    "keepTextOnly"
                } else {
                    self.state.settings.default_paste_mode.as_command_mode()
                };
                let mut req = CommandRequest::new(cmd_id, json!({ "mode": mode }));
                if !inject_os_clipboard_if_needed(self, &mut req, cx) {
                    return Err(());
                }
                if req
                    .params
                    .as_object()
                    .is_some_and(serde_json::Map::is_empty)
                {
                    Ok(None)
                } else {
                    Ok(Some(req.params))
                }
            }
            _ => Ok(None),
        }
    }

    fn finalize_slot_side_effects(
        &mut self,
        slot_id: &str,
        res: &ChromeActivationResult,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(slot_id, "edit.cut" | "edit.copy")
            && matches!(res, ChromeActivationResult::Executed { .. })
        {
            sync_os_clipboard_after_copy(self, cx);
        }
        self.sync_layout_direction(cx);
        if self.state.chrome.chrome_mode != ChromeMode::ClassicMenus
            || self.state.chrome.backstage_open
        {
            self.classic_menu.clear_popup();
        }
        let was_preview = self.state.chrome.view_mode == DocumentViewMode::PrintPreview;
        self.state.sync_chrome_from_session();
        if self.state.chrome.chrome_mode != ChromeMode::ModernRibbon {
            self.keytips.reset();
        }
        if should_exit_image_crop_mode(&self.state.session) {
            self.state.chrome.image_crop_mode = false;
        }
        if !was_preview && self.state.session.view_mode() == DocumentViewMode::PrintPreview {
            self.state.chrome.print_preview.current_page_index =
                self.last_ruler.as_ref().map_or(0, |r| r.page_index);
        }
        if matches!(
            slot_id,
            "view.chrome_mode"
                | "view.setLocale"
                | "view.theme"
                | "view.darkCanvas"
                | "view.gridlines"
                | "view.snapToGrid"
                | "view.baselineGrid"
                | "view.boundaries"
                | "view.gridConfig"
                | "view.printLayout"
                | "view.webLayout"
                | "view.draftView"
                | "view.outlineView"
                | "view.readMode"
                | "view.singlePage"
                | "view.multiPage"
                | "view.bookView"
                | "view.hideWhitespace"
                | "view.ruler"
                | "view.paragraphMarks"
                | "view.navigationPane"
                | "view.uiScale"
                | "view.styleSpotlight"
                | "view.languageTags"
                | "view.ribbonCollapsed"
                | "styles.manage"
                | "styles.inspector"
                | "comment.show_pane"
                | "review.reviewing_pane"
                | "version.history"
        ) {
            let _ = self.state.sync_and_persist_settings();
        }
        if slot_id == "view.theme" {
            let pref = self.state.session.ui_theme_preference();
            if self.last_applied_theme != Some(pref) {
                self.last_applied_theme = Some(pref);
                self.last_applied_ui_scale = None;
                crate::ui::theme::apply_ui_theme_preference(pref, cx);
            }
        }
        self.sync_ui_scale(window, cx);
    }

    pub(crate) fn sync_ui_scale(&mut self, window: &mut Window, cx: &mut App) {
        let scale = self.state.session.ui_scale().sanitized();
        if self.last_applied_ui_scale != Some(scale) {
            self.last_applied_ui_scale = Some(scale);
            crate::ui::theme::apply_ui_scale(scale, window, cx);
        }
    }

    pub(crate) fn sync_layout_direction(&self, cx: &mut App) {
        let target_dir = match self.state.session.direction() {
            TextDirection::Rtl => LayoutDirection::Rtl,
            TextDirection::Ltr => LayoutDirection::Ltr,
        };
        if LayoutDirection::global(cx) != target_dir {
            target_dir.set_global(cx);
        }
    }

    fn gallery_language(&self) -> &'static str {
        if self.state.chrome.start_screen.visible
            && self
                .state
                .chrome
                .feature_visibility
                .is_enabled(FeatureGroup::MultiLanguage)
            && let Some(tag) = self.home_template_language
        {
            return tag;
        }
        self.state.effective_template_lang_tag()
    }

    fn ensure_personal_templates_loaded(&mut self) {
        let lang_tag = self.gallery_language();
        if !self.backstage_templates_loaded || self.backstage_templates_lang != Some(lang_tag) {
            self.backstage_templates = load_backstage_personal_templates_for_language(
                &self.state.profile,
                self.state.session.sandbox(),
                lang_tag,
            );
            self.backstage_template_keys.clear();
            let sandbox = self.state.session.sandbox();
            for path in &self.backstage_templates {
                self.backstage_template_keys
                    .insert(path.clone(), probe_template_preview_key(path, sandbox));
            }
            self.backstage_templates_loaded = true;
            self.backstage_templates_lang = Some(lang_tag);
        }
    }

    fn embedded_normal_preview_key(lang_tag: &str) -> TemplatePreviewKey {
        TemplatePreviewKey::new(
            PathBuf::from(format!("<embedded:{lang_tag}:Normal.dotx>")),
            0,
            0,
        )
    }

    fn ordered_backstage_template_paths(&self) -> Vec<Option<PathBuf>> {
        order_backstage_template_paths(&self.backstage_templates)
    }

    fn sync_backstage_template_previews(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.template_preview_cache.drain_gpu_drops(window);
        if !self.state.chrome.backstage_open && !self.state.chrome.start_screen.visible {
            return;
        }
        let lang_tag = self.gallery_language();
        for path_opt in self.ordered_backstage_template_paths() {
            match path_opt {
                Some(path) => {
                    let key_res = self
                        .backstage_template_keys
                        .get(&path)
                        .cloned()
                        .unwrap_or_else(|| {
                            probe_template_preview_key(&path, self.state.session.sandbox())
                        });
                    let Ok(key) = key_res else {
                        continue;
                    };
                    if self.template_preview_cache.get_and_touch(&key).is_none()
                        && !self.template_preview_cache.is_in_flight(&key)
                    {
                        self.spawn_template_preview_load(key, Some(path), lang_tag, cx);
                    }
                }
                None => {
                    let key = Self::embedded_normal_preview_key(lang_tag);
                    if self.template_preview_cache.get_and_touch(&key).is_none()
                        && !self.template_preview_cache.is_in_flight(&key)
                    {
                        self.spawn_template_preview_load(key, None, lang_tag, cx);
                    }
                }
            }
        }
    }

    fn spawn_template_preview_load(
        &mut self,
        key: TemplatePreviewKey,
        disk_path: Option<PathBuf>,
        lang_tag: &'static str,
        cx: &mut Context<Self>,
    ) {
        if !self.template_preview_cache.mark_in_flight(key.clone()) {
            return;
        }
        let sandbox = self.state.session.sandbox().clone();
        let fonts = self.state.session.fonts_arc().clone();
        let cache_dir = self.state.profile.recent_thumbnails_dir();
        let weak = cx.entity().downgrade();
        let bg_key = key.clone();
        let bg_disk_path = disk_path.clone();

        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match bg_disk_path {
                        Some(path) => {
                            let (fresh_key, rgba) = load_or_render_template_thumbnail(
                                &path, &bg_key, &cache_dir, &sandbox, &fonts,
                            )?;
                            let img = template_thumbnail_into_render_image(rgba)?;
                            Ok::<_, String>((fresh_key, img))
                        }
                        None => {
                            let bytes = embedded_default_normal_dotx_for_lang(lang_tag)
                                .to_bytes()
                                .map_err(|e| e.to_string())?;
                            let rgba = render_template_first_page_rgba(
                                &bytes,
                                &fonts,
                                TEMPLATE_THUMBNAIL_WIDTH_PX,
                                TEMPLATE_THUMBNAIL_HEIGHT_PX,
                            )?;
                            let img = template_thumbnail_into_render_image(rgba)?;
                            Ok::<_, String>((bg_key, img))
                        }
                    }
                })
                .await;

            cx.update(|app| {
                let _ = weak.update(app, |view, cx| {
                    match result {
                        Ok((fresh_key, img)) => {
                            if fresh_key != key {
                                view.template_preview_cache.clear_in_flight(&key);
                                if let Some(ref path) = disk_path
                                    && matches!(
                                        view.backstage_template_keys.get(path),
                                        Some(Ok(cur)) if cur == &key
                                    )
                                {
                                    view.backstage_template_keys
                                        .insert(path.clone(), Ok(fresh_key.clone()));
                                }
                            }
                            view.template_preview_cache
                                .insert(fresh_key, TemplatePreviewEntry::Ready(img));
                        }
                        Err(_) => {
                            view.template_preview_cache
                                .insert(key, TemplatePreviewEntry::Failed);
                        }
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    fn sync_start_screen_recent_previews(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let visible = self.state.chrome.start_screen.visible || self.state.chrome.backstage_open;
        if visible && !self.recent_list_visible {
            self.prune_missing_recents();
        }
        self.recent_list_visible = visible;
        self.recent_preview_cache.drain_gpu_drops(window);
        if !self.state.chrome.start_screen.visible {
            return;
        }
        let recent_paths = self.resolve_filtered_recent_files();
        let source_key = (
            recent_paths.clone(),
            self.state.session.sandbox().is_confined(),
        );
        if self.recent_preview_keys_source.as_ref() != Some(&source_key) {
            self.recent_preview_keys.clear();
            let sandbox = self.state.session.sandbox();
            for path in &recent_paths {
                self.recent_preview_keys
                    .insert(path.clone(), probe_template_preview_key(path, sandbox));
            }
            self.recent_preview_keys_source = Some(source_key);
        }

        for path in recent_paths {
            let Some(Ok(key)) = self.recent_preview_keys.get(&path).cloned() else {
                continue;
            };
            if self.recent_preview_cache.get_and_touch(&key).is_none()
                && !self.recent_preview_cache.is_in_flight(&key)
            {
                self.spawn_recent_preview_load(key, path, cx);
            }
        }
    }

    fn spawn_recent_preview_load(
        &mut self,
        key: TemplatePreviewKey,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if !self.recent_preview_cache.mark_in_flight(key.clone()) {
            return;
        }
        let sandbox = self.state.session.sandbox().clone();
        let fonts = self.state.session.fonts_arc().clone();
        let cache_dir = self.state.profile.recent_thumbnails_dir();
        let weak = cx.entity().downgrade();

        let bg_key = key.clone();
        let bg_path = path.clone();

        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let (fresh_key, rgba) = load_or_render_recent_thumbnail(
                        &bg_path, &bg_key, &cache_dir, &sandbox, &fonts,
                    )?;
                    let img = template_thumbnail_into_render_image(rgba)?;
                    Ok::<_, String>((fresh_key, img))
                })
                .await;

            cx.update(|app| {
                let _ = weak.update(app, |view, cx| {
                    match result {
                        Ok((fresh_key, img)) => {
                            if fresh_key != key {
                                view.recent_preview_cache.clear_in_flight(&key);
                                if matches!(
                                    view.recent_preview_keys.get(&path),
                                    Some(Ok(cur)) if cur == &key
                                ) {
                                    view.recent_preview_keys.insert(path, Ok(fresh_key.clone()));
                                }
                            }
                            view.recent_preview_cache
                                .insert(fresh_key, TemplatePreviewEntry::Ready(img));
                        }
                        Err(_) => {
                            view.recent_preview_cache
                                .insert(key, TemplatePreviewEntry::Failed);
                        }
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    fn build_start_screen_recent_previews(&self) -> BTreeMap<PathBuf, TemplatePreviewEntry> {
        let mut previews = BTreeMap::new();
        for (path, key_res) in &self.recent_preview_keys {
            let entry = match key_res {
                Ok(key) => self.recent_preview_cache.peek(key),
                Err(_) => Some(TemplatePreviewEntry::Failed),
            };
            if let Some(preview) = entry {
                previews.insert(path.clone(), preview);
            }
        }
        previews
    }

    fn build_backstage_template_cards(&self) -> Vec<BackstageTemplateCard> {
        let lang_tag = self.gallery_language();
        let normal_subtitle = catalog(self.state.session.locale()).translate("desktop.fileNew");
        self.ordered_backstage_template_paths()
            .into_iter()
            .map(|path_opt| match path_opt {
                Some(path) => {
                    let title = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("Template")
                        .to_owned();
                    let subtitle = backstage_template_card_subtitle(&path, lang_tag);
                    let preview = match self.backstage_template_keys.get(&path) {
                        Some(Ok(key)) => self.template_preview_cache.peek(key),
                        Some(Err(_)) => Some(TemplatePreviewEntry::Failed),
                        None => None,
                    };
                    BackstageTemplateCard {
                        title,
                        subtitle,
                        path: Some(path),
                        preview,
                    }
                }
                None => BackstageTemplateCard {
                    title: "Normal".to_owned(),
                    subtitle: normal_subtitle.clone(),
                    path: None,
                    preview: self
                        .template_preview_cache
                        .peek(&Self::embedded_normal_preview_key(self.gallery_language())),
                },
            })
            .collect()
    }

    /// Arms or clears the debounced (~40 ms) non-destructive live hover preview.
    pub(crate) fn set_live_preview(
        &mut self,
        target: Option<LivePreviewTarget>,
        cx: &mut Context<Self>,
    ) {
        let Some(next_target) = target else {
            self.clear_live_preview(cx);
            return;
        };
        let view_mode = self.state.session.view_mode();
        if !supports_live_preview_view_mode(view_mode) {
            self.clear_live_preview(cx);
            return;
        }
        let Some(seq) = self
            .live_preview_ctrl
            .arm_hover(next_target.clone(), view_mode)
        else {
            return;
        };
        self.live_preview_debounce_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(LIVE_PREVIEW_DEBOUNCE_MS))
                .await;
            cx.update(|app| {
                let _ = weak.update(app, |view, cx| {
                    let was_active = view.live_preview_ctrl.state.is_active();
                    let committed = view.live_preview_ctrl.commit_debounced(
                        seq,
                        &view.state.session,
                        next_target,
                    );
                    if view.live_preview_ctrl.pending_target.is_none() {
                        view.live_preview_debounce_task = None;
                    }
                    if committed || (was_active && !view.live_preview_ctrl.state.is_active()) {
                        view.preview_paint_cache.clear();
                        view.preview_tile_cache.clear();
                        cx.notify();
                    }
                });
            });
        }));
    }

    /// Cancels any pending hover preview and restores the committed document canvas immediately.
    pub(crate) fn clear_live_preview(&mut self, cx: &mut Context<Self>) {
        let (_, cleared_active) = self.live_preview_ctrl.clear_all();
        self.live_preview_debounce_task = None;
        if cleared_active {
            self.preview_paint_cache.clear();
            self.preview_tile_cache.clear();
            cx.notify();
        }
    }

    pub(crate) fn clear_live_preview_if_target(
        &mut self,
        target: &LivePreviewTarget,
        cx: &mut Context<Self>,
    ) {
        let (cancelled_pending, cleared_active) = self.live_preview_ctrl.clear_if_target(target);
        if cancelled_pending {
            self.live_preview_debounce_task = None;
        }
        if cleared_active {
            self.preview_paint_cache.clear();
            self.preview_tile_cache.clear();
            cx.notify();
        }
    }

    fn handle_live_preview_action(&mut self, action: LivePreviewAction, cx: &mut Context<Self>) {
        match action {
            LivePreviewAction::HoverEnter(target) => self.set_live_preview(Some(target), cx),
            LivePreviewAction::HoverLeave(target) => {
                self.clear_live_preview_if_target(&target, cx);
            }
            LivePreviewAction::Clear => self.clear_live_preview(cx),
        }
    }

    fn live_preview_dispatcher_for_weak(
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> LivePreviewDispatcher {
        let w_preview = weak.clone();
        Rc::new(move |action, _, app| {
            let _ = w_preview.update(app, |view, cx| {
                view.handle_live_preview_action(action, cx);
            });
        })
    }

    fn color_picker_dispatcher_for_weak(
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> crate::ui::dialogs::color_picker::ColorPickerDispatcher {
        let w_picker = weak.clone();
        Rc::new(move |target, initial_color, window, app| {
            let _ = w_picker.update(app, |view, cx| {
                view.open_color_picker_dialog(target, initial_color, window, cx);
            });
        })
    }

    pub(crate) fn close_classic_menu_to_canvas(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.classic_menu.clear_popup();
        if self.state.chrome.active_dialog == ActiveDialog::None
            && !self.state.chrome.backstage_open
        {
            let canvas_focus = self.canvas_view.read(cx).focus_handle(cx);
            window.focus(&canvas_focus, cx);
        }
        cx.notify();
    }

    pub(crate) fn toggle_classic_menu_at(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.classic_menu.suppressed_reopen_menu.take() == Some(idx) {
            self.classic_menu.clear_popup();
            cx.notify();
            return;
        }
        match self.classic_menu.bar.toggle_at(idx) {
            MenuBarNavOutcome::OpenMenu(target) => self.open_classic_menu_at(target, window, cx),
            MenuBarNavOutcome::RestoreCanvasFocus => self.close_classic_menu_to_canvas(window, cx),
            MenuBarNavOutcome::FocusMenu(_) | MenuBarNavOutcome::Noop => {}
        }
    }

    pub(crate) fn hover_classic_menu_at(
        &mut self,
        idx: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(target) = self.classic_menu.bar.hover_at(idx) {
            self.open_classic_menu_at(target, window, cx);
        }
    }

    fn sync_classic_menu_count(&mut self) {
        let count = HostChromeRouter::visible_classic_menu_headers_for_chrome(
            &self.state.session,
            &self.state.chrome,
        )
        .len();
        self.classic_menu.bar.set_menu_count(count);
    }

    pub(crate) fn handle_classic_menu_action(
        &mut self,
        visual_delta_ltr: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_classic_menu_count();
        let rtl = LayoutDirection::global(cx).is_rtl();
        let outcome = self.classic_menu.bar.move_horizontal(visual_delta_ltr, rtl);
        self.apply_menu_bar_nav(outcome, window, cx);
    }

    pub(crate) fn handle_classic_menu_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sync_classic_menu_count();
        self.classic_menu.sync_live_focus_in_window(window);
        let rtl = LayoutDirection::global(cx).is_rtl();
        let outcome = self
            .classic_menu
            .bar
            .handle_key(event.keystroke.key.as_str(), rtl);
        if outcome != MenuBarNavOutcome::Noop {
            cx.stop_propagation();
            self.apply_menu_bar_nav(outcome, window, cx);
        }
    }

    fn apply_menu_bar_nav(
        &mut self,
        outcome: MenuBarNavOutcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            MenuBarNavOutcome::OpenMenu(idx) => self.open_classic_menu_at(idx, window, cx),
            MenuBarNavOutcome::FocusMenu(idx) => {
                if let Some(handle) = self.classic_menu.trigger_focus_handles.get(idx) {
                    window.focus(handle, cx);
                    cx.notify();
                }
            }
            MenuBarNavOutcome::RestoreCanvasFocus => self.close_classic_menu_to_canvas(window, cx),
            MenuBarNavOutcome::Noop => {}
        }
    }

    fn open_classic_menu_at(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        if idx == 0 {
            self.ensure_personal_templates_loaded();
        }
        let menu_count = HostChromeRouter::visible_classic_menu_headers_for_chrome(
            &self.state.session,
            &self.state.chrome,
        )
        .len();
        self.classic_menu.bar.set_menu_count(menu_count);
        let Some(menu) =
            HostChromeRouter::project_classic_menu_at(&self.state.session, &self.state.chrome, idx)
        else {
            return;
        };
        let active_style_id = self
            .caret_cache
            .formatting()
            .and_then(|fmt| fmt.paragraph_style.style_id.as_deref())
            .map(str::to_owned);
        let callbacks = self.build_classic_menu_callbacks(cx);
        self.prune_missing_recents();
        let filtered_recent = self.resolve_filtered_recent_files();
        let (reviewers, author_colors) = self.review_ui_cache.sync(&self.state.session);
        let build_data = ClassicMenuBuildData::from_workspace(
            ClassicMenuWorkspaceInputs {
                state: &self.state,
                styles: &self.style_catalog,
                active_style_id: active_style_id.as_deref(),
                recent_files: Some(&filtered_recent),
                personal_templates: &self.backstage_templates,
                reviewers,
                author_colors,
            },
            callbacks,
        );
        let canvas_focus = self.canvas_view.read(cx).focus_handle(cx);
        let trigger_bottom_px = self.classic_menu.trigger_bottom_px(idx);
        self.classic_menu.clear_popup();
        let popup = build_classic_popup_menu(
            menu,
            build_data,
            canvas_focus,
            trigger_bottom_px,
            window,
            cx,
        );
        let popup_focus = popup.read(cx).focus_handle(cx);
        let sub = cx.subscribe_in(&popup, window, |view, _, _: &DismissEvent, window, cx| {
            view.handle_classic_menu_dismissed(window, cx);
        });
        self.classic_menu.bar.open_menu(idx);
        self.classic_menu.open_popup = Some(popup);
        self.classic_menu.popup_subscription = Some(sub);
        window.focus(&popup_focus, cx);
        cx.notify();
    }

    fn build_classic_menu_callbacks(&self, cx: &Context<Self>) -> ClassicMenuCallbacks {
        let w_slot = cx.weak_entity();
        let w_tpl = cx.weak_entity();
        let w_rec = cx.weak_entity();
        let w_tpl_path = cx.weak_entity();
        let w_tb = cx.weak_entity();
        let color_picker_cb = Self::color_picker_dispatcher_for_weak(&cx.weak_entity());
        ClassicMenuCallbacks {
            on_slot: Rc::new(move |slot_id, value, window, app| {
                let _ = w_slot.update(app, |view, cx| {
                    view.activate_chrome_slot(slot_id, value, window, cx);
                });
            }),
            on_save_as_template: Rc::new(move |window, app| {
                let _ = w_tpl.update(app, |view, cx| {
                    view.trigger_save_as_template(window, cx);
                });
            }),
            on_open_recent: Rc::new(move |path, window, app| {
                let _ = w_rec.update(app, |view, cx| {
                    view.open_recent_path(path, window, cx);
                });
            }),
            on_new_from_template_path: Rc::new(move |path, window, app| {
                let _ = w_tpl_path.update(app, |view, cx| {
                    view.new_from_template_path(path, window, cx);
                });
            }),
            on_toggle_toolbar: Rc::new(move |kind, _window, app| {
                let _ = w_tb.update(app, |view, cx| {
                    toggle_classic_toolbar_visibility(&mut view.state, kind);
                    cx.notify();
                });
            }),
            on_open_color_picker: Some(color_picker_cb),
        }
    }

    fn handle_classic_menu_dismissed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open_idx) = self.classic_menu.bar.active_menu
            && self.classic_menu.trigger_contains_mouse(open_idx, window)
        {
            self.classic_menu.suppressed_reopen_menu = Some(open_idx);
            let weak = cx.weak_entity();
            window.defer(cx, move |_, app| {
                let _ = weak.update(app, |view, _| {
                    view.classic_menu.suppressed_reopen_menu = None;
                });
            });
        }
        self.classic_menu.clear_popup();
        let find_has_focus = self
            .find_input
            .as_ref()
            .is_some_and(|input| input.read(cx).focus_handle(cx).is_focused(window));
        let target = classic_menu_dismiss_focus_target(
            &self.state.chrome,
            find_has_focus,
            window.focused(cx).is_some(),
        );
        self.apply_backstage_focus(target, window, cx);
        cx.notify();
    }

    fn ensure_classic_menu_focus_subscription(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.classic_menu.bar_focus_subscription.is_some() {
            return;
        }
        let bar_focus = self.classic_menu.bar_focus_handle.clone();
        let sub = cx.on_focus_out(
            &bar_focus,
            window,
            |view, _event: FocusOutEvent, window, cx| {
                view.handle_classic_menu_bar_focus_out(window, cx);
            },
        );
        self.classic_menu.bar_focus_subscription = Some(sub);
    }

    fn handle_classic_menu_bar_focus_out(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.classic_menu.clear_stale_focus_on_blur(window) {
            cx.notify();
        }
    }

    /// Routes host dialog triggers cleanly through `AppWorkspaceView` and persistent `WindowExt` hosts.
    pub(crate) fn open_dialog_for_kind(
        &mut self,
        dialog: ActiveDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if dialog != ActiveDialog::None
            && !self
                .state
                .chrome
                .feature_visibility
                .is_dialog_visible(dialog)
        {
            return;
        }
        self.state.chrome.ribbon_flyout_tab = None;
        self.mini_toolbar.dismiss();
        self.pending_mini_toolbar_show = false;
        if dialog == (ActiveDialog::FindReplace { replace: false }) {
            self.open_workspace_panel_preserving_slot(ActivePanel::Navigation);
            self.nav_tab = NavigationTabKind::Find;
            self.state.chrome.active_dialog = ActiveDialog::None;
            let find_entity = self.ensure_find_input(window, cx);
            find_entity.update(cx, |input, cx| input.focus(window, cx));
            cx.notify();
            return;
        }
        self.state.chrome.active_dialog = dialog;
        self.mount_active_dialog(dialog, window, cx);
        cx.notify();
    }

    fn maybe_evaluate_master_conversion_offer(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(assessment) =
            crate::ui::dialogs::convert_master_dialog::evaluate_master_conversion_offer(
                &mut self.state,
            )
        else {
            return;
        };
        self.dialog_host.convert_master_prompt =
            crate::ui::dialogs::convert_master_dialog::ConvertToMasterPromptDialogState::from_assessment(
                &assessment,
            );
        self.open_dialog_for_kind(ActiveDialog::ConvertToMasterPrompt, window, cx);
    }

    /// Opens an interactive modal dialog for the edition action matching `action_id`.
    pub(crate) fn open_edition_action(
        &mut self,
        action_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(descriptor) = self
            .state
            .edition_hooks
            .ui_actions(&self.state.session, &self.state.profile)
            .into_iter()
            .find(|a| a.id == action_id)
        else {
            self.state.chrome.last_status_banner =
                Some(format!("Action '{action_id}' is not available."));
            cx.notify();
            return;
        };
        self.close_backstage(window, cx);
        self.dialog_host.edition_action.open(descriptor);
        self.open_dialog_for_kind(ActiveDialog::EditionAction, window, cx);
    }

    /// Executes the active [`ActiveDialog::EditionAction`] form against [`EditionHooks`].
    pub(crate) fn execute_active_edition_action(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut dialog_state = self.dialog_host.edition_action.clone();
        let res = crate::ui::dialogs::edition_action_dialog::execute_edition_action_state(
            &mut self.state,
            &mut dialog_state,
        );
        self.dialog_host.edition_action = dialog_state;
        if let Ok(outcome) = res
            && let Some(bytes) = outcome.updated_docx_bytes
        {
            match OoxmlPackage::from_bytes(&bytes, &rocx_contracts::ResourceLimits::DEFAULT) {
                Ok((pkg, _warnings)) => {
                    let source_path = self.state.session.lifecycle().source_path.clone();
                    let locale = self.state.session.locale();
                    let chrome_mode = self.state.session.chrome_mode();
                    let view_mode = self.state.session.view_mode();
                    let page_spread_mode = self.state.session.page_spread_mode();
                    let cfg = SessionConfig {
                        font_registry: Some(Arc::clone(self.state.session.fonts_arc())),
                        format_registry: Some(
                            crate::launcher::build_format_registry_with_hooks(
                                self.state.edition_hooks.as_ref(),
                            ),
                        ),
                        locale,
                        chrome_mode,
                        view_mode,
                        page_spread_mode,
                        sandbox: self.state.session.sandbox().clone(),
                        ..SessionConfig::default()
                    };
                    match EditorSession::from_package(pkg, source_path, cfg) {
                        Ok(mut refreshed) => {
                            let _ =
                                sync_profile_custom_dictionary(&self.state.profile, &mut refreshed);
                            let _ =
                                sync_profile_user_dictionaries(&self.state.profile, &mut refreshed);
                            sync_profile_proofing_settings(&self.state.settings, &mut refreshed);
                            self.state.edition_hooks.configure_session(&mut refreshed);
                            self.state.session = refreshed;
                            self.state.sync_chrome_from_session();
                            self.reset_document_switch_caches();
                            self.canvas_view
                                .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                        }
                        Err(err) => {
                            self.dialog_host.edition_action.validation_error =
                                Some(format!("Updated document applied, but session reload failed: {err}"));
                        }
                    }
                }
                Err(err) => {
                    self.dialog_host.edition_action.validation_error =
                        Some(format!("Updated document bytes invalid: {err}"));
                }
            }
        }
        cx.notify();
    }

    fn select_ribbon_tab(
        &mut self,
        tab_id: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let focus_target = select_ribbon_tab_state(
            &mut self.state.chrome,
            tab_id,
            &mut self.backstage_templates_loaded,
        );
        self.apply_backstage_focus(focus_target, window, cx);
        cx.notify();
    }

    fn toggle_styles_pane(&mut self, cx: &mut Context<Self>) {
        self.toggle_workspace_panel_in_default_dock(ActivePanel::Styles);
        cx.notify();
    }

    fn open_document_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            self.state.chrome.last_status_banner =
                Some(catalog(self.state.session.locale()).translate("canvas.dropReasonSymlink"));
            cx.notify();
            return;
        }
        if let Err(err) = self.state.session.sandbox().resolve_read_path(&path) {
            self.state.chrome.last_status_banner = Some(err.to_string());
            cx.notify();
            return;
        }
        self.close_backstage(window, cx);
        let action = PendingLifecycleAction::OpenDocument { path: Some(path) };
        if self.state.request_dirty_guard(action.clone()) {
            self.execute_pending_lifecycle_action(action, window, cx);
        } else {
            self.sync_active_dialog_to_window(window, cx);
            cx.notify();
        }
    }

    fn open_recent_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if confirmed_missing(&path, self.state.session.sandbox()) {
            self.remove_recent_file(&path, cx);
            return;
        }
        self.open_document_path(path, window, cx);
    }

    pub(crate) fn open_document_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_backstage(window, cx);
        let from_start = self.state.chrome.start_screen.visible;
        self.state.chrome.start_screen.visible = false;
        self.state.chrome.document_library.visible = true;
        self.state.chrome.document_library.return_to_start_screen = from_start;
        self.state.chrome.document_library.selected_paths.clear();
        self.state.chrome.document_library.anchor_path = None;
        if !self.state.chrome.document_library.scanning {
            self.trigger_library_folder_scan(cx);
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn close_document_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.library_preview_cache.drain_gpu_drops(window);
        let return_to_start = self.state.chrome.document_library.return_to_start_screen;
        self.state.chrome.document_library.visible = false;
        self.state.chrome.document_library.return_to_start_screen = false;
        self.state.chrome.document_library.selected_paths.clear();
        self.state.chrome.document_library.anchor_path = None;
        if return_to_start {
            self.state.chrome.start_screen.visible = true;
            window.focus(&self.focus_handle, cx);
        } else {
            self.apply_backstage_focus(Some(BackstageFocusTarget::Canvas), window, cx);
        }
        cx.notify();
    }

    fn ensure_document_library_search_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(ref existing) = self.document_library_search_input {
            return existing.clone();
        }
        let placeholder =
            catalog(self.state.session.locale()).translate("documentLibrary.searchPlaceholder");
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let initial_query = self.state.chrome.document_library.search_query.clone();
        if !initial_query.is_empty() {
            input.update(cx, |inp, cx| inp.set_value(initial_query, window, cx));
        }
        let sub = cx.subscribe_in(&input, window, |view, entity, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                let query = entity.read(cx).value().to_string();
                view.schedule_library_search(query, cx);
            }
        });
        self._chrome_subscriptions.push(sub);
        self.document_library_search_input = Some(input.clone());
        input
    }

    fn schedule_library_search(&mut self, query: String, cx: &mut Context<Self>) {
        // Dropping the previous GPUI task cancels its timer. Invalidate in-flight
        // content batches immediately, even while the old results are still visible.
        self.library_search_debounce_task = None;
        self.library_search_generation = self.library_search_generation.wrapping_add(1);
        let lib = &mut self.state.chrome.document_library;
        if let Some(delay) = lib.stage_search_query(query) {
            self.library_search_debounce_task = Some(cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(delay).await;
                cx.update(|app| {
                    let _ = weak.update(app, |view, cx| {
                        view.library_search_debounce_task = None;
                        if view.state.chrome.document_library.apply_pending_search_query() {
                            view.update_library_search_filter(cx);
                            cx.notify();
                        }
                    });
                });
            }));
        } else {
            self.update_library_search_filter(cx);
        }
        cx.notify();
    }

    fn trigger_library_folder_scan(&mut self, cx: &mut Context<Self>) {
        use std::sync::atomic::Ordering;
        self.library_scan_progress
            .cancelled
            .store(true, Ordering::Relaxed);
        self.library_scan_generation = self.library_scan_generation.wrapping_add(1);
        let generation = self.library_scan_generation;
        let folders = self.state.settings.document_library.folders.clone();
        let excluded = self
            .state
            .settings
            .document_library
            .excluded_subfolders
            .clone();
        let lib = &mut self.state.chrome.document_library;
        lib.scan_folders = 0;
        lib.scan_documents = 0;
        lib.scanning = !folders.is_empty();
        let before = self.library_scanned_roots.len();
        self.library_scanned_roots
            .retain(|root| folders.contains(&root.root_path));
        if self.library_scanned_roots.len() != before {
            self.library_search_paths = None;
            self.library_model = None;
        }
        if folders.is_empty() {
            self.library_preview_keys.clear();
            self.library_search_generation = self.library_search_generation.wrapping_add(1);
            self.library_content_matches = None;
            lib.reset_content_search_progress();
            return;
        }

        let progress = Arc::new(LibraryScanProgress::default());
        self.library_scan_progress = progress.clone();
        let weak = cx.entity().downgrade();
        let counter = progress.clone();
        cx.spawn(async move |_, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                let active = cx.update(|app| {
                    weak.update(app, |view, cx| {
                        let lib = &mut view.state.chrome.document_library;
                        if generation != view.library_scan_generation || !lib.scanning {
                            return false;
                        }
                        lib.scan_documents = counter.documents.load(Ordering::Relaxed);
                        lib.scan_folders = counter.folders.load(Ordering::Relaxed);
                        if lib.visible {
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false)
                });
                if !active {
                    counter.cancelled.store(true, Ordering::Relaxed);
                    break;
                }
            }
        })
        .detach();

        let sandbox = self.state.session.sandbox().clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let (scanned, missing, search_paths) = cx
                .background_executor()
                .spawn(async move {
                    let mut scanned =
                        scan_library_with_exclusions(&folders, &excluded, &sandbox, &progress);
                    let mut missing = Vec::new();
                    scanned.retain(|root| {
                        if root.unavailable && confirmed_missing(&root.root_path, &sandbox) {
                            missing.push(root.root_path.clone());
                            return false;
                        }
                        true
                    });
                    let search_paths = (scanned.len() > 1)
                        .then(|| Arc::new(collect_all_scanned_paths(&scanned)));
                    (scanned, missing, search_paths)
                })
                .await;
            cx.update(|app| {
                let _ = weak.update(app, |view, cx| {
                    if view.library_scan_generation != generation {
                        return;
                    }
                    if !missing.is_empty() {
                        for path in missing {
                            remove_library_folder(&mut view.state.settings.document_library, &path);
                        }
                        let _ = view.state.sync_and_persist_settings();
                    }
                    view.state.chrome.document_library.scanning = false;
                    view.library_scanned_roots = scanned;
                    view.library_search_paths = search_paths;
                    view.library_model = None;
                    view.update_library_search_filter(cx);
                    if !view.state.chrome.document_library.selected_paths.is_empty() {
                        let model = view.build_projected_library_model();
                        view.state
                            .chrome
                            .document_library
                            .prune_selection_to_visible(&model.visible_paths_order);
                    }
                    cx.notify();
                });
            });
        })
        .detach();
    }

    fn update_library_search_filter(&mut self, cx: &mut Context<Self>) {
        // A scan completion or scope change must not bypass the typing pause.
        if self.state.chrome.document_library.pending_search_query.is_some() {
            return;
        }
        self.library_model = None;
        let lib = &mut self.state.chrome.document_library;
        let query = lib.search_query.clone();
        let use_regex = lib.use_regex;
        match compile_library_matcher(&query, use_regex) {
            Ok(Some(_)) => {
                lib.regex_error = None;
                if lib.search_scope == DocumentLibrarySearchScope::Contents {
                    self.spawn_library_content_search(cx);
                } else {
                    self.library_search_generation = self.library_search_generation.wrapping_add(1);
                    self.state
                        .chrome
                        .document_library
                        .reset_content_search_progress();
                    self.library_content_matches = None;
                }
            }
            Ok(None) => {
                lib.regex_error = None;
                lib.reset_content_search_progress();
                self.library_search_generation = self.library_search_generation.wrapping_add(1);
                self.library_content_matches = None;
            }
            Err(err) => {
                lib.regex_error = Some(err);
                lib.reset_content_search_progress();
                self.library_search_generation = self.library_search_generation.wrapping_add(1);
                self.library_content_matches = None;
            }
        }
    }

    fn spawn_library_content_search(&mut self, cx: &mut Context<Self>) {
        const LIBRARY_CONTENT_SEARCH_BATCH_BUDGET: Duration = Duration::from_millis(40);

        self.library_search_generation = self.library_search_generation.wrapping_add(1);
        let generation = self.library_search_generation;
        let query = self.state.chrome.document_library.search_query.clone();
        let use_regex = self.state.chrome.document_library.use_regex;
        let Ok(Some(mut matcher)) = compile_library_matcher(&query, use_regex) else {
            self.state
                .chrome
                .document_library
                .reset_content_search_progress();
            self.library_content_matches = None;
            return;
        };
        let mut paths = self
            .library_search_paths
            .clone()
            .unwrap_or_else(|| Arc::new(collect_all_scanned_paths(&self.library_scanned_roots)));
        if paths.is_empty() {
            self.state
                .chrome
                .document_library
                .reset_content_search_progress();
            self.library_content_matches = Some(BTreeSet::new());
            return;
        }
        let total = paths.len();
        self.state
            .chrome
            .document_library
            .begin_content_search(total);
        self.library_content_matches = Some(BTreeSet::new());
        cx.notify();

        let mut sandbox = self.state.session.sandbox().clone();
        let mut text_cache = Arc::clone(&self.library_text_cache);
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let mut cursor = 0usize;
            while cursor < total {
                let (ret_paths, next_cursor, batch_matches, ret_matcher, ret_sandbox, ret_cache) =
                    cx.background_executor()
                        .spawn(async move {
                            let (next_cursor, batch_matches) = search_library_content_batch(
                                &paths,
                                cursor,
                                &matcher,
                                &sandbox,
                                &text_cache,
                                LIBRARY_CONTENT_SEARCH_BATCH_BUDGET,
                            );
                            (
                                paths,
                                next_cursor,
                                batch_matches,
                                matcher,
                                sandbox,
                                text_cache,
                            )
                        })
                        .await;
                paths = ret_paths;
                matcher = ret_matcher;
                sandbox = ret_sandbox;
                text_cache = ret_cache;
                let finished = next_cursor >= total;

                let keep_going = cx.update(|app| {
                    weak.update(app, |view, cx| {
                        if view.library_search_generation != generation {
                            return false;
                        }
                        view.state
                            .chrome
                            .document_library
                            .update_content_search_progress(next_cursor, total);
                        if !batch_matches.is_empty() {
                            view.library_model = None;
                        }
                        view.library_content_matches
                            .get_or_insert_with(BTreeSet::new)
                            .extend(batch_matches);
                        if finished {
                            view.state
                                .chrome
                                .document_library
                                .reset_content_search_progress();
                        }
                        cx.notify();
                        !finished
                    })
                    .unwrap_or(false)
                });
                if !keep_going {
                    break;
                }
                cursor = next_cursor;
            }
        })
        .detach();
    }

    fn build_projected_library_model(&mut self) -> Rc<DocumentLibraryModel> {
        self.library_model
            .get_or_insert_with(|| {
                Rc::new(build_document_library_model(
                    &self.library_scanned_roots,
                    &self.state.settings.document_library,
                    &self.state.chrome.document_library,
                    self.library_content_matches.as_ref(),
                ))
            })
            .clone()
    }

    // Only the virtual list's current range requests images. Each completion triggers
    // another paint, so scrolling never leaves a queue of obsolete offscreen jobs.
    fn library_preview(
        &mut self,
        path: &Path,
        cx: &mut Context<Self>,
    ) -> Option<TemplatePreviewEntry> {
        let generation = self.library_scan_generation;
        let mut previous = None;
        if let Some((checked, key)) = self.library_preview_keys.get(path) {
            let entry = key
                .as_ref()
                .and_then(|k| self.library_preview_cache.get_and_touch(k));
            if *checked == generation && (entry.is_some() || key.is_none()) {
                return entry.or(Some(TemplatePreviewEntry::Failed));
            }
            // Keep the last good image on screen while the next scan checks its version.
            previous = entry;
        }
        if self.library_preview_in_flight.len() >= 4
            || !self.library_preview_in_flight.insert(path.to_owned())
        {
            return previous;
        }
        let sandbox = self.state.session.sandbox().clone();
        let fonts = self.state.session.fonts_arc().clone();
        let cache_dir = self.state.profile.recent_thumbnails_dir();
        let path = path.to_owned();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let bg_path = path.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let key = probe_template_preview_key(&bg_path, &sandbox)?;
                    let (fresh_key, rgba) = load_or_render_recent_thumbnail(
                        &bg_path, &key, &cache_dir, &sandbox, &fonts,
                    )?;
                    Ok::<_, String>((fresh_key, template_thumbnail_into_render_image(rgba)?))
                })
                .await;
            cx.update(|app| {
                let _ = weak.update(app, |view, cx| {
                    view.library_preview_in_flight.remove(&path);
                    if generation == view.library_scan_generation {
                        let key = result
                            .ok()
                            .map(|(key, img)| {
                                view.library_preview_cache
                                    .insert(key.clone(), TemplatePreviewEntry::Ready(img));
                                key
                            })
                            .or_else(|| {
                                let (_, key) = view.library_preview_keys.get(&path)?;
                                key.as_ref()
                                    .filter(|k| view.library_preview_cache.contains(k))
                                    .cloned()
                            });
                        view.library_preview_keys.insert(path, (generation, key));
                    }
                    cx.notify();
                });
            });
        })
        .detach();
        previous
    }

    fn pick_and_add_library_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.async_file_dialog_active {
            return;
        }
        self.async_file_dialog_active = true;
        let title =
            catalog(self.state.session.locale()).translate("documentLibrary.pickFolderTitle");
        let dialog = rfd::AsyncFileDialog::new()
            .set_title(&title)
            .set_parent(window);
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
                    let _ = win_handle.update(app, |_, _, app| {
                        if let Some(view_entity) = weak.upgrade() {
                            view_entity.update(app, |view, cx| {
                                view.add_library_folder_path(path, cx);
                            });
                        }
                    });
                }
            });
        })
        .detach();
    }

    fn add_library_folder_path(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        if std::fs::symlink_metadata(&folder).is_ok_and(|meta| meta.file_type().is_symlink()) {
            self.state.chrome.last_status_banner =
                Some(catalog(self.state.session.locale()).translate("canvas.dropReasonSymlink"));
            cx.notify();
            return;
        }
        if let Err(err) = self.state.session.sandbox().resolve_read_dir(&folder) {
            self.state.chrome.last_status_banner = Some(err.to_string());
            cx.notify();
            return;
        }
        if add_library_folder(&mut self.state.settings.document_library, folder) {
            self.state.chrome.last_status_banner = None;
            let _ = self.state.sync_and_persist_settings();
            self.trigger_library_folder_scan(cx);
            cx.notify();
        }
    }

    fn remove_library_folder_path(&mut self, root: &Path, folder: &Path, cx: &mut Context<Self>) {
        if remove_library_section(&mut self.state.settings.document_library, root, folder) {
            let _ = self.state.sync_and_persist_settings();
            if let Some(snapshot) = self
                .library_scanned_roots
                .iter_mut()
                .find(|r| r.root_path == root)
            {
                snapshot.exclude_subtree(folder);
                self.library_search_paths = None;
                self.library_model = None;
            }
            self.trigger_library_folder_scan(cx);
            let model = self.build_projected_library_model();
            self.state
                .chrome
                .document_library
                .prune_selection_to_visible(&model.visible_paths_order);
            cx.notify();
        }
    }

    fn toggle_library_show_hidden(&mut self, folder: &Path, cx: &mut Context<Self>) {
        let _ = toggle_folder_show_hidden(&mut self.state.settings.document_library, folder);
        let _ = self.state.sync_and_persist_settings();
        self.library_model = None;
        let model = self.build_projected_library_model();
        self.state
            .chrome
            .document_library
            .prune_selection_to_visible(&model.visible_paths_order);
        cx.notify();
    }

    fn toggle_library_section_collapsed(&mut self, folder: &Path, cx: &mut Context<Self>) {
        let _ = toggle_folder_collapsed(&mut self.state.settings.document_library, folder);
        let _ = self.state.sync_and_persist_settings();
        self.library_model = None;
        let model = self.build_projected_library_model();
        self.state
            .chrome
            .document_library
            .prune_selection_to_visible(&model.visible_paths_order);
        cx.notify();
    }

    fn toggle_recent_section_collapsed(&mut self, cx: &mut Context<Self>) {
        self.state.settings.recent_section_collapsed =
            !self.state.settings.recent_section_collapsed;
        let _ = self.state.sync_and_persist_settings();
        cx.notify();
    }

    fn toggle_templates_section_collapsed(&mut self, cx: &mut Context<Self>) {
        self.state.settings.templates_section_collapsed =
            !self.state.settings.templates_section_collapsed;
        let _ = self.state.sync_and_persist_settings();
        cx.notify();
    }

    fn set_recent_preview_size(&mut self, size: DocumentPreviewSize, cx: &mut Context<Self>) {
        if self.state.settings.recent_preview_size != size {
            self.state.settings.recent_preview_size = size;
            let _ = self.state.sync_and_persist_settings();
            cx.notify();
        }
    }

    fn set_templates_preview_size(&mut self, size: DocumentPreviewSize, cx: &mut Context<Self>) {
        if self.state.settings.templates_preview_size != size {
            self.state.settings.templates_preview_size = size;
            let _ = self.state.sync_and_persist_settings();
            cx.notify();
        }
    }

    fn set_document_library_preview_size(
        &mut self,
        size: DocumentPreviewSize,
        cx: &mut Context<Self>,
    ) {
        if self.state.settings.document_library.preview_size != size {
            self.state.settings.document_library.preview_size = size;
            let _ = self.state.sync_and_persist_settings();
            cx.notify();
        }
    }

    fn handle_library_card_click(
        &mut self,
        path: PathBuf,
        modifiers: Modifiers,
        click_count: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if click_count >= 2 {
            self.state.chrome.document_library.select_single(path.clone());
            self.document_library_open_paths(vec![path], window, cx);
            return;
        }
        if modifiers.secondary(cx) {
            self.state.chrome.document_library.toggle_select(path);
        } else if modifiers.shift {
            let model = self.build_projected_library_model();
            self.state
                .chrome
                .document_library
                .select_range(&model.visible_paths_order, &path);
        } else {
            self.state.chrome.document_library.select_single(path);
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn can_replace_current_window_silently(&self) -> bool {
        !self.state.is_dirty()
            && self.state.session.lifecycle().source_path.is_none()
            && rocx_commands::compute_package_text_summary(self.state.session.package()).char_count
                == 0
    }

    fn validate_library_open_path(&mut self, path: &Path, cx: &mut Context<Self>) -> bool {
        if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            self.state.chrome.last_status_banner =
                Some(catalog(self.state.session.locale()).translate("canvas.dropReasonSymlink"));
            cx.notify();
            return false;
        }
        if let Err(err) = self.state.session.sandbox().resolve_read_path(path) {
            self.state.chrome.last_status_banner = Some(err.to_string());
            cx.notify();
            return false;
        }
        true
    }

    fn document_library_open_paths(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = dialogs::multi_open_dialog::dedup_paths_preserving_order(paths);
        if paths.is_empty() {
            return;
        }
        if paths.len() == 1 {
            self.open_document_path(paths[0].clone(), window, cx);
            return;
        }
        if self.can_replace_current_window_silently() {
            let first = paths[0].clone();
            let rest = &paths[1..];
            if !rest.is_empty() {
                self.launch_paths_in_new_editors(rest);
            }
            self.open_document_path(first, window, cx);
        } else {
            self.launch_paths_in_new_editors(&paths);
            self.close_document_library(window, cx);
        }
    }

    fn document_library_open_as_copy_paths(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = dialogs::multi_open_dialog::dedup_paths_preserving_order(paths);
        if paths.is_empty() {
            return;
        }
        if paths.len() == 1 {
            self.open_document_as_copy_path(paths[0].clone(), window, cx);
            return;
        }
        if self.can_replace_current_window_silently() {
            let first = paths[0].clone();
            let rest = &paths[1..];
            if !rest.is_empty() {
                self.launch_copy_paths_in_new_editors(rest);
            }
            self.open_document_as_copy_path(first, window, cx);
        } else {
            self.launch_copy_paths_in_new_editors(&paths);
            self.close_document_library(window, cx);
        }
    }

    fn open_document_as_copy_path(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.validate_library_open_path(&path, cx) {
            return;
        }
        self.close_backstage(window, cx);
        let action = PendingLifecycleAction::OpenAsCopy { path };
        if self.state.request_dirty_guard(action.clone()) {
            self.execute_pending_lifecycle_action(action, window, cx);
        } else {
            self.sync_active_dialog_to_window(window, cx);
            cx.notify();
        }
    }

    fn apply_open_as_copy(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match execute_open_file_as_copy(&mut self.state, path) {
            Ok(_) => {
                self.state.chrome.last_status_banner = None;
                let focus_target = dismiss_start_screen_state(&mut self.state.chrome);
                self.state.chrome.document_library.return_to_start_screen = false;
                self.reset_document_switch_caches();
                self.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                self.apply_backstage_focus(focus_target, window, cx);
            }
            Err(err) => {
                self.state.chrome.last_status_banner = Some(err.to_string());
            }
        }
        cx.notify();
    }

    fn document_library_create_master_paths(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let paths = dialogs::multi_open_dialog::dedup_paths_preserving_order(paths);
        if paths.len() <= 1 {
            return;
        }
        let has_docx = paths.iter().any(|p| {
            p.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("docx"))
        });
        if !has_docx {
            self.state.chrome.last_status_banner = Some(
                catalog(self.state.session.locale())
                    .translate("documentLibrary.createMasterNoDocx"),
            );
            cx.notify();
            return;
        }
        let action = PendingLifecycleAction::CreateMasterDocument { paths };
        if self.state.request_dirty_guard(action.clone()) {
            self.execute_pending_lifecycle_action(action, window, cx);
        } else {
            self.sync_active_dialog_to_window(window, cx);
            cx.notify();
        }
    }

    fn apply_create_master_from_library(
        &mut self,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match dialogs::multi_open_dialog::create_master_document_from_files(
            &mut self.state,
            paths,
        ) {
            Ok((count, master_state)) => {
                self.dialog_host.master_document = master_state;
                self.state.chrome.backstage_open = false;
                let focus_target = dismiss_start_screen_state(&mut self.state.chrome);
                self.state.chrome.document_library.return_to_start_screen = false;
                self.reset_document_switch_caches();
                self.state.sync_chrome_from_session();
                self.state.chrome.active_dialog = ActiveDialog::MasterDocument;
                self.sync_active_dialog_to_window(window, cx);
                self.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                self.apply_backstage_focus(focus_target, window, cx);
                self.state.chrome.last_status_banner = Some(
                    dialogs::multi_open_dialog::format_created_master_banner(
                        self.state.session.locale(),
                        count,
                    ),
                );
            }
            Err(err) => {
                self.state.chrome.last_status_banner = Some(err);
            }
        }
        cx.notify();
    }

    fn document_library_hide_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if hide_documents(&mut self.state.settings.document_library, &paths) > 0 {
            let _ = self.state.sync_and_persist_settings();
            self.library_model = None;
            let model = self.build_projected_library_model();
            self.state
                .chrome
                .document_library
                .prune_selection_to_visible(&model.visible_paths_order);
            cx.notify();
        }
    }

    fn document_library_show_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if show_documents(&mut self.state.settings.document_library, &paths) > 0 {
            let _ = self.state.sync_and_persist_settings();
            self.library_model = None;
            cx.notify();
        }
    }

    fn new_from_template_path(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            self.state.chrome.last_status_banner =
                Some(catalog(self.state.session.locale()).translate("canvas.dropReasonSymlink"));
            cx.notify();
            return;
        }
        if let Err(err) = self.state.session.sandbox().resolve_read_path(&path) {
            self.state.chrome.last_status_banner = Some(err.to_string());
            cx.notify();
            return;
        }
        self.close_backstage(window, cx);
        let action = PendingLifecycleAction::NewFromTemplate { path: Some(path) };
        if self.state.request_dirty_guard(action.clone()) {
            self.execute_pending_lifecycle_action(action, window, cx);
        } else {
            self.sync_active_dialog_to_window(window, cx);
            cx.notify();
        }
    }

    fn jump_to_heading_id(&mut self, para_id: NodeId, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(err) = jump_caret_to_heading(&mut self.state.session, para_id) {
            self.state.chrome.last_status_banner = Some(err.to_string());
            cx.notify();
            return;
        }
        if let Some(layout) = self.state.session.cached_layout().cloned()
            && let Some(entry) = layout
                .toc_entries
                .iter()
                .find(|e| e.target_paragraph_id == para_id)
        {
            self.scroll_to_page_index(&layout, entry.page_index);
        }
        window.refresh();
        cx.notify();
    }

    fn jump_to_page_index(
        &mut self,
        page_index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(layout) = self.state.session.cached_layout().cloned() else {
            return;
        };
        match jump_caret_to_page(&mut self.state.session, &layout, page_index) {
            Ok(_) => self.scroll_to_page_index(&layout, page_index),
            Err(err) => self.state.chrome.last_status_banner = Some(err.to_string()),
        }
        window.refresh();
        cx.notify();
    }

    fn jump_to_object_item(
        &mut self,
        item: NavigatorObjectItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match jump_to_navigator_object(&mut self.state.session, &item) {
            Ok(page_opt) => {
                self.state.sync_chrome_from_session();
                self.invalidate_document_caches();
                if let Some(page_idx) = page_opt
                    && let Some(layout) = self.state.session.cached_layout().cloned()
                {
                    self.scroll_to_page_index(&layout, page_idx);
                }
            }
            Err(err) => self.state.chrome.last_status_banner = Some(err.to_string()),
        }
        window.refresh();
        cx.notify();
    }

    fn active_scroll_handle(&self) -> &ScrollHandle {
        select_split_scroll_handle(
            is_split_view_rendered(&self.state.session),
            self.state.chrome.active_split_pane,
            &self.scroll_handle,
            &self.split_scroll_handle,
        )
    }

    fn viewport_layout_config(&self) -> ViewportLayoutConfig {
        let mode = self.state.session.view_mode();
        if mode == DocumentViewMode::PrintPreview {
            return preview_viewport_config(
                self.state.chrome.print_preview.grid,
                self.state.session.direction().is_rtl(),
            );
        }
        let spread_mode = match mode {
            DocumentViewMode::PrintLayout => self.state.session.page_spread_mode(),
            DocumentViewMode::ReadMode => {
                if self.state.session.page_spread_mode() == PageSpreadMode::BookView {
                    PageSpreadMode::BookView
                } else {
                    PageSpreadMode::SinglePage
                }
            }
            _ => PageSpreadMode::SinglePage,
        };
        ViewportLayoutConfig {
            spread_mode,
            hide_whitespace: mode == DocumentViewMode::PrintLayout
                && self.state.session.hide_whitespace(),
            is_rtl: self.state.session.direction().is_rtl(),
            forced_columns: None,
        }
    }

    fn scroll_to_page_index(&self, layout: &DocumentLayout, page_index: usize) {
        let handle = self.active_scroll_handle();
        let raw_w = f64::from(f32::from(handle.bounds().size.width));
        let vp_w = if raw_w > 1.0 {
            (raw_w - SCROLLBAR_THICKNESS_PX).max(1.0)
        } else {
            900.0
        };
        let geom = DocumentViewportGeometry::from_layout_with_config(
            layout,
            vp_w,
            self.state.session.zoom(),
            self.last_os_scale,
            self.viewport_layout_config(),
        );
        if let Some(rect) = geom.page_screen_rect(page_index) {
            let cur_x = (-f64::from(f32::from(handle.offset().x))).max(0.0);
            let max_x = (geom.total_width_px - vp_w).max(0.0);
            let next_x = reveal_axis_offset(
                cur_x,
                vp_w,
                rect.screen_x_px,
                rect.screen_x_px + rect.screen_width_px,
                16.0,
                max_x,
            )
            .unwrap_or(cur_x);
            handle.set_offset(point(
                px(-(next_x as f32)),
                px(-(rect.screen_y_px.max(0.0) as f32)),
            ));
        }
    }

    fn scroll_to_page_anchor_y(&self, layout: &DocumentLayout, page_index: usize, y_pt: f64) {
        let handle = self.active_scroll_handle();
        let raw_w = f64::from(f32::from(handle.bounds().size.width));
        let vp_w = if raw_w > 1.0 {
            (raw_w - SCROLLBAR_THICKNESS_PX).max(1.0)
        } else {
            900.0
        };
        let geom = DocumentViewportGeometry::from_layout_with_config(
            layout,
            vp_w,
            self.state.session.zoom(),
            self.last_os_scale,
            self.viewport_layout_config(),
        );
        if let Some(rect) = geom.page_screen_rect(page_index) {
            let safe_y_pt = if y_pt.is_finite() { y_pt.max(0.0) } else { 0.0 };
            let target_y_px = (rect.screen_y_px
                + (safe_y_pt - rect.visible_y_min_pt).max(0.0) * geom.zoom
                - 72.0)
                .max(0.0);
            let cur_x = (-f64::from(f32::from(handle.offset().x))).max(0.0);
            let max_x = (geom.total_width_px - vp_w).max(0.0);
            let next_x = reveal_axis_offset(
                cur_x,
                vp_w,
                rect.screen_x_px,
                rect.screen_x_px + rect.screen_width_px,
                16.0,
                max_x,
            )
            .unwrap_or(cur_x);
            handle.set_offset(point(px(-(next_x as f32)), px(-(target_y_px as f32))));
        }
    }

    pub(crate) fn resolve_selection_scroll_target(
        session: &mut EditorSession,
    ) -> Option<(Arc<DocumentLayout>, usize, f64)> {
        let _ = session.ensure_layout();
        let layout = session.cached_layout().cloned()?;
        if let Ok(rects) = session.selection_rects()
            && let Some(first) = rects.into_iter().next()
        {
            return Some((layout, first.page_index, first.rect.y0));
        }
        let caret = session.caret_rect().ok().flatten()?;
        Some((layout, caret.page_index, caret.top_pt))
    }

    pub(crate) fn scroll_to_selection_after_navigation(&mut self) -> Option<usize> {
        let (layout, page_index, y_pt) =
            Self::resolve_selection_scroll_target(&mut self.state.session)?;
        self.scroll_to_page_anchor_y(&layout, page_index, y_pt);
        Some(page_index)
    }

    fn scroll_to_caret_after_navigation(&mut self) {
        let _ = self.state.session.ensure_layout();
        let Some(layout) = self.state.session.cached_layout().cloned() else {
            return;
        };
        if let Ok(Some(caret)) = self.state.session.caret_rect() {
            self.scroll_to_page_anchor_y(&layout, caret.page_index, caret.top_pt);
        }
    }

    fn current_viewport_geometry(
        &self,
        layout: &DocumentLayout,
    ) -> Option<DocumentViewportGeometry> {
        let bounds = self.active_scroll_handle().bounds();
        let vp_w = f64::from(f32::from(bounds.size.width));
        let vp_h = f64::from(f32::from(bounds.size.height));
        if vp_w <= 1.0 || vp_h <= 1.0 {
            return None;
        }
        Some(DocumentViewportGeometry::from_layout_with_config(
            layout,
            vp_w,
            self.state.session.zoom(),
            self.last_os_scale,
            self.viewport_layout_config(),
        ))
    }

    /// Scrolls the document viewport minimally so the active caret stays visible.
    pub(crate) fn ensure_caret_visible(&mut self) {
        let _ = self.state.session.ensure_layout();
        let Some(layout) = self.state.session.cached_layout().cloned() else {
            return;
        };
        let Ok(Some(caret)) = self.state.session.caret_rect() else {
            return;
        };
        let Some(geom) = self.current_viewport_geometry(&layout) else {
            return;
        };
        let Some(page) = geom.page_screen_rect(caret.page_index) else {
            return;
        };

        let handle = self.active_scroll_handle();
        let bounds = handle.bounds();
        let vp_w = f64::from(f32::from(bounds.size.width));
        let vp_h = f64::from(f32::from(bounds.size.height));
        let offset = handle.offset();
        let cur_x = (-f64::from(f32::from(offset.x))).max(0.0);
        let cur_y = (-f64::from(f32::from(offset.y))).max(0.0);
        let max_x = (geom.total_width_px - vp_w).max(0.0);
        let max_y = (geom.total_height_px - vp_h).max(0.0);

        let top = page.screen_y_px + (caret.top_pt - page.visible_y_min_pt) * geom.zoom;
        let bottom = top + caret.height_pt * geom.zoom;
        let x = page.screen_x_px + caret.x_pt * geom.zoom;

        const CARET_MARGIN_PX: f64 = 24.0;
        let next_x = reveal_axis_offset(cur_x, vp_w, x, x + 2.0, CARET_MARGIN_PX, max_x);
        let next_y = reveal_axis_offset(cur_y, vp_h, top, bottom, CARET_MARGIN_PX, max_y);
        if next_x.is_some() || next_y.is_some() {
            let final_x = next_x.map_or(offset.x, |v| px(-(v as f32)));
            let final_y = next_y.map_or(offset.y, |v| px(-(v as f32)));
            handle.set_offset(point(final_x, final_y));
        }
    }

    /// Scrolls the viewport by one page step and moves the caret proportionally.
    pub(crate) fn page_scroll_and_move_caret(
        &mut self,
        direction: PageDirection,
        extend: bool,
    ) -> bool {
        let _ = self.state.session.ensure_layout();
        let Some(layout) = self.state.session.cached_layout().cloned() else {
            return false;
        };
        let Some(geom) = self.current_viewport_geometry(&layout) else {
            return false;
        };
        let handle = self.active_scroll_handle();
        let vp_h = f64::from(f32::from(handle.bounds().size.height));
        let offset = handle.offset();
        let cur_y = (-f64::from(f32::from(offset.y))).max(0.0);
        let max_y = (geom.total_height_px - vp_h).max(0.0);
        let new_y = page_scroll_offset(cur_y, vp_h, direction, max_y);
        let applied = new_y - cur_y;
        handle.set_offset(point(offset.x, px(-(new_y as f32))));

        if applied.abs() < 0.5 {
            self.move_caret_to_document_edge(direction, extend);
        } else {
            self.move_caret_by_page_delta(&geom, applied, extend);
        }
        true
    }

    fn move_caret_to_document_edge(&mut self, direction: PageDirection, extend: bool) {
        let edge = match direction {
            PageDirection::Up => "start",
            PageDirection::Down => "end",
        };
        if let Ok(cmd) = CommandId::new("edit.moveCaret") {
            let _ = self.state.session.execute_command(CommandRequest::new(
                cmd,
                json!({ "unit": "document", "direction": edge, "extend": extend }),
            ));
            self.ensure_caret_visible();
        }
    }

    fn move_caret_by_page_delta(
        &mut self,
        geom: &DocumentViewportGeometry,
        delta_y_px: f64,
        extend: bool,
    ) {
        let Ok(Some(caret)) = self.state.session.caret_rect() else {
            return;
        };
        let Some(page) = geom.page_screen_rect(caret.page_index) else {
            return;
        };
        let target_x = page.screen_x_px + caret.x_pt * geom.zoom;
        let target_y = page.screen_y_px
            + (caret.top_pt - page.visible_y_min_pt + caret.height_pt * 0.5) * geom.zoom
            + delta_y_px;
        if let Some((page_idx, page_pt)) =
            geom.window_to_nearest_page_point((0.0, 0.0), (0.0, 0.0), (target_x, target_y))
        {
            let _ = crate::ui::canvas_interaction::hit_test_and_select_at_page_point(
                &mut self.state.session,
                page_idx,
                page_pt,
                extend,
            );
        }
    }

    fn step_find_match(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.find_matches.is_empty() {
            return;
        }
        let len = self.find_matches.len() as isize;
        let next = ((self.active_find_index as isize) + delta).rem_euclid(len) as usize;
        self.jump_to_find_index(next, cx);
    }

    fn jump_to_find_index(&mut self, idx: usize, cx: &mut Context<Self>) {
        let Some(hit) = self.find_matches.get(idx).cloned() else {
            return;
        };
        self.active_find_index = idx;
        if let Some(cid) = hit.comment_id.as_deref() {
            self.select_comment_and_open_pane(cid, cx);
            return;
        }
        match jump_selection_to_find_match(&mut self.state.session, &hit) {
            Ok(()) => {
                if let Some(layout) = self.state.session.cached_layout().cloned()
                    && let Ok(rects) = self.state.session.selection_rects()
                    && let Some(first) = rects.first()
                {
                    self.scroll_to_page_index(&layout, first.page_index);
                }
            }
            Err(err) => {
                self.state.chrome.last_status_banner = Some(err.to_string());
            }
        }
        cx.notify();
    }

    pub(crate) fn system_fonts_slice(&mut self, cx: &App) -> Vec<String> {
        if self.system_fonts_cache.is_none() {
            self.system_fonts_cache = Some(cx.text_system().all_font_names());
        }
        self.system_fonts_cache.clone().unwrap_or_default()
    }

    fn sync_task5_caches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_layout_direction(cx);

        let rev = self.state.session.store().revision();
        let doc_id = self.state.session.document_id().clone();

        let rev_key = (doc_id.clone(), rev);
        if self.font_catalog_key.as_ref() != Some(&rev_key) {
            if self.system_fonts_cache.is_none() {
                self.system_fonts_cache = Some(cx.text_system().all_font_names());
            }
            let sys = self.system_fonts_cache.as_deref().unwrap_or(&[]);
            let doc_fonts = collect_package_font_names(self.state.session.package());
            self.font_catalog = Arc::from(collect_font_family_catalog(sys, &doc_fonts));
            self.font_catalog_key = Some(rev_key.clone());
        }

        if self.state.chrome.chrome_mode == ChromeMode::ModernRibbon
            || self.state.chrome.backstage_open
        {
            let visible_tab_ids = HostChromeRouter::visible_ribbon_tab_ids_for_chrome(
                &self.state.session,
                &self.state.chrome,
            );
            if !visible_tab_ids.contains(&self.state.chrome.active_ribbon_tab) {
                self.state.chrome.active_ribbon_tab = "home";
            }
        }
        let style_needs_sync = self.style_catalog_key.as_ref() != Some(&rev_key);
        let ordered = self.state.session.ordered_selection();
        let locale = self.state.session.locale();
        let pending_props = self
            .state
            .session
            .pending_run_props()
            .map(ToOwned::to_owned);
        let insp_key = (
            doc_id.clone(),
            rev,
            self.state.session.selection().anchor(),
            self.state.session.selection().focus(),
            locale,
            pending_props,
        );
        let insp_needs_sync = self.state.chrome.is_panel_open(ActivePanel::StyleInspector)
            && self.inspector_key.as_ref() != Some(&insp_key);

        let (style_picks, inspector_summary) = {
            let (cascade, caret_fmt) = self.caret_cache.sync(&self.state.session);
            let picks = style_needs_sync
                .then(|| collect_style_quick_picks_with_cascade(&self.state.session, cascade));
            let insp = insp_needs_sync.then(|| {
                build_style_inspector_summary_with_cascade(&self.state.session, caret_fmt)
            });
            (picks, insp)
        };
        if let Some(picks) = style_picks {
            self.style_catalog = picks;
            self.style_catalog_key = Some(rev_key.clone());
        }
        if let Some(summary) = inspector_summary {
            self.inspector_summary = summary;
            self.inspector_key = Some(insp_key);
        }

        if self.nav_outline_key.as_ref() != Some(&rev_key) {
            let layout_opt = self.state.session.cached_layout().cloned();
            if let Some(ref layout) = layout_opt {
                self.object_navigator =
                    collect_object_navigator(&mut self.state.session, Some(layout));
                self.nav_outline = collect_navigation_outline_with_stats(
                    layout,
                    &self.object_navigator.heading_stats,
                );
                self.nav_outline_key = Some(rev_key);
            }
        }

        let sel_key = (doc_id.clone(), rev, ordered.start, ordered.end);
        if self.word_count_key.as_ref() != Some(&sel_key) {
            self.word_count = match self.word_count_doc_cache.as_ref() {
                Some((cached_doc, cached_rev, base))
                    if *cached_doc == doc_id && *cached_rev == rev =>
                {
                    compute_selection_word_count(&self.state.session, base)
                }
                _ => {
                    let full = compute_word_count(&self.state.session);
                    self.word_count_doc_cache = Some((doc_id.clone(), rev, full));
                    full
                }
            };
            self.word_count_key = Some(sel_key);
        }

        let _ = self.review_ui_cache.sync(&self.state.session);
        self.prune_stale_inline_comment_ids();
        self.sync_version_history_cache();
        self.sync_image_sidebar_for_selection(doc_id.clone(), rev, window, cx);
        self.sync_table_sidebar_for_caret(doc_id.clone(), rev);

        if !self
            .state
            .chrome
            .feature_visibility
            .is_enabled(FeatureGroup::MultiLanguage)
        {
            self.home_template_language = None;
        }
        let active_lang = self.gallery_language();
        if (self.state.chrome.backstage_open
            || self.state.chrome.start_screen.visible
            || self.state.chrome.chrome_mode == ChromeMode::ClassicMenus)
            && (!self.backstage_templates_loaded
                || self.backstage_templates_lang != Some(active_lang))
        {
            self.ensure_personal_templates_loaded();
        }
        self.sync_backstage_template_previews(window, cx);
        self.sync_start_screen_recent_previews(window, cx);

        let slider_pct = (self.state.session.zoom() * 100.0)
            .round()
            .clamp(20.0, 600.0) as f32;
        if (self.zoom_slider.read(cx).value().end() - slider_pct).abs() >= 1.0 {
            self.syncing_zoom_slider = true;
            self.zoom_slider
                .update(cx, |s, cx| s.set_value(slider_pct, window, cx));
            self.syncing_zoom_slider = false;
        }

        self.sync_find_and_thumbnail_caches(doc_id, rev, window, cx);
        self.thumb_cache.drain_gpu_drops(window);
    }

    fn visible_thumbnail_window(
        &self,
        total_pages: usize,
        window: &Window,
    ) -> (usize, Range<usize>) {
        let viewport_size = self.current_workspace_split_size(Some(window));
        let pane_inner_w =
            navigation_pane_inner_width_px(&self.state.chrome.pane_layout, viewport_size);
        let columns = thumbnail_columns_for_width(pane_inner_w);
        let scroll_y = (-f32::from(self.thumb_scroll_handle.offset().y)).max(0.0);
        let raw_h = f32::from(self.thumb_scroll_handle.bounds().size.height);
        let viewport_h = if raw_h > 1.0 {
            raw_h
        } else {
            DEFAULT_THUMBNAIL_VIEWPORT_HEIGHT_PX
        };
        let range = visible_thumbnail_grid_range(
            total_pages,
            scroll_y,
            viewport_h,
            THUMBNAIL_ITEM_HEIGHT_PX + THUMBNAIL_ROW_GAP_PX,
            thumbnail_overscan_rows_for_columns(columns),
            columns,
        );
        (columns, range)
    }

    fn sync_find_and_thumbnail_caches(
        &mut self,
        doc_id: DocumentId,
        rev: RevisionId,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.state.chrome.is_panel_open(ActivePanel::Navigation) {
            return;
        }
        match self.nav_tab {
            NavigationTabKind::Find => self.sync_find_matches(doc_id, rev),
            NavigationTabKind::Pages => self.sync_page_thumbnails(doc_id, window, cx),
            NavigationTabKind::Headings | NavigationTabKind::Objects => {}
        }
    }

    fn sync_find_matches(&mut self, doc_id: DocumentId, rev: RevisionId) {
        let q = self.find_query.clone();
        let key = (
            doc_id,
            rev,
            q.clone(),
            self.find_match_case,
            self.find_whole_word,
            self.find_match_mode,
            self.find_search_comments,
        );
        if self.find_key.as_ref() != Some(&key) {
            let req = QuickFindRequest {
                query: &q,
                match_case: self.find_match_case,
                whole_word: self.find_whole_word,
                match_mode: self.find_match_mode,
                search_comments: self.find_search_comments,
            };
            match compute_quick_find_matches(&self.state.session, &req) {
                Ok(hits) => {
                    self.find_matches = hits;
                    self.find_error = None;
                }
                Err(err) => {
                    self.find_matches.clear();
                    self.find_error = Some(err);
                }
            }
            if self.active_find_index >= self.find_matches.len() {
                self.active_find_index = 0;
            }
            self.find_key = Some(key);
        }
    }

    fn sync_page_thumbnails(
        &mut self,
        doc_id: DocumentId,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.thumb_doc_id.as_ref() != Some(&doc_id) {
            self.thumb_doc_id = Some(doc_id);
            self.thumb_cache.clear();
            self.thumb_debounce_task = None;
            self.thumb_debounce_generation = self.thumb_debounce_generation.wrapping_add(1);
            self.thumb_scroll_handle.set_offset(point(px(0.0), px(0.0)));
        }
        let Some(layout) = self.state.session.cached_layout().cloned() else {
            return;
        };
        let (_, visible_range) = self.visible_thumbnail_window(layout.pages.len(), window);
        let pkg = self.state.session.package();
        let mut paint_options = canvas_paint_options_for_package(&self.state, pkg);
        apply_redaction_preview_to_paint_options(
            &mut paint_options,
            &self.state,
            &layout,
            pkg,
            self.dialog_host.redaction.show_preview,
        );
        let rev = self.state.session.store().revision();
        self.paint_cache
            .sync_revision_arc(rev, &layout, &paint_options);
        let visible_indices: Vec<usize> = visible_range.clone().collect();
        let _ = self.paint_cache.ensure_pages_painted(
            &visible_indices,
            &layout,
            pkg,
            self.state.session.fonts(),
            &paint_options,
        );
        let show_marks = self.state.chrome.show_paragraph_marks;
        self.thumb_cache.prune_deleted_pages(layout.pages.len());
        for page_index in visible_range.clone() {
            if let Some(&list_hash) = self.paint_cache.page_hashes().get(page_index)
                && list_hash != 0
            {
                let key = ThumbnailKey::new(page_index, list_hash, show_marks);
                let _ = self.thumb_cache.get_and_touch(&key);
            }
        }
        let plans = plan_missing_thumbnails(
            visible_range,
            self.paint_cache.page_hashes(),
            &self.thumb_cache,
            show_marks,
        );
        let mut dirty_cached_jobs = Vec::new();
        for plan in plans {
            if let Some((page_list, list_hash)) = self.paint_cache.page(plan.page_index)
                && list_hash == plan.list_hash
                && let Some(page_layout) = layout.pages.get(plan.page_index)
            {
                let key = ThumbnailKey::new(plan.page_index, list_hash, show_marks);
                if self.thumb_cache.has_cached_page(plan.page_index) {
                    dirty_cached_jobs.push((key, Arc::clone(page_layout), page_list));
                } else {
                    self.spawn_thumbnail_rasterization(key, Arc::clone(page_layout), page_list, cx);
                }
            }
        }
        if dirty_cached_jobs.is_empty() {
            self.thumb_debounce_task = None;
            self.thumb_debounce_generation = self.thumb_debounce_generation.wrapping_add(1);
        } else {
            self.schedule_debounced_thumbnail_rasterization(dirty_cached_jobs, cx);
        }
    }

    fn schedule_debounced_thumbnail_rasterization(
        &mut self,
        jobs: Vec<(
            ThumbnailKey,
            Arc<PageLayout>,
            Arc<rocx_paint_ir::PageDisplayList>,
        )>,
        cx: &mut Context<Self>,
    ) {
        const THUMBNAIL_TYPING_DEBOUNCE_MS: u64 = 180;
        self.thumb_debounce_generation = self.thumb_debounce_generation.wrapping_add(1);
        let debounce_gen = self.thumb_debounce_generation;
        self.thumb_debounce_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(THUMBNAIL_TYPING_DEBOUNCE_MS))
                .await;
            cx.update(|app| {
                let _ = weak.update(app, |view, cx| {
                    if view.thumb_debounce_generation != debounce_gen {
                        return;
                    }
                    view.thumb_debounce_task = None;
                    for (key, page_layout, page_list) in jobs {
                        if view.paint_cache.page_hashes().get(key.page_index)
                            == Some(&key.display_list_hash)
                            && key.show_formatting_marks == view.state.chrome.show_paragraph_marks
                        {
                            view.spawn_thumbnail_rasterization(key, page_layout, page_list, cx);
                        }
                    }
                });
            });
        }));
    }

    fn spawn_thumbnail_rasterization(
        &mut self,
        key: ThumbnailKey,
        page_layout: Arc<PageLayout>,
        page_list: Arc<rocx_paint_ir::PageDisplayList>,
        cx: &mut Context<Self>,
    ) {
        if !self.thumb_cache.mark_in_flight(key) {
            return;
        }
        let (scale, width_px, height_px) = thumbnail_raster_geometry(&page_layout);
        let req = TileRequest {
            scale_factor: scale,
            origin_px: (0, 0),
            width_px,
            height_px,
        };
        let fonts = self.state.session.fonts_arc().clone();
        let weak = cx.entity().downgrade();

        cx.spawn(async move |_, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let rendered =
                        rasterize_page_tile(&page_list, &req, &FontRegistryGlyphProvider(&fonts))
                            .ok()?;
                    rgba_tile_into_render_image(rendered).ok()
                })
                .await;
            cx.update(|app| {
                let _ = weak.update(app, |view, cx| {
                    if view.thumb_cache.accept_rasterized(
                        key,
                        result,
                        view.paint_cache.page_hashes(),
                        view.state.chrome.show_paragraph_marks,
                    ) {
                        cx.notify();
                    }
                });
            });
        })
        .detach();
    }

    fn build_thumbnail_items(
        &self,
        layout: Option<&DocumentLayout>,
        visible_range: Range<usize>,
    ) -> Vec<PageThumbnailItem> {
        let Some(layout) = layout else {
            return Vec::new();
        };
        build_thumbnail_items_with_hashes(
            layout,
            visible_range,
            self.paint_cache.page_hashes(),
            &self.thumb_cache,
            self.state.chrome.show_paragraph_marks,
        )
    }

    fn make_slot_dispatcher(&self, cx: &Context<Self>) -> crate::ui::slot_widgets::SlotDispatcher {
        let weak = cx.entity().downgrade();
        Rc::new(move |slot_id, val, window, app| {
            let _ = weak.update(app, |view, cx| {
                view.activate_chrome_slot(slot_id, val, window, cx);
            });
        })
    }
}

#[derive(Default)]
struct WindowChromeCallbacks {
    host_actions: Vec<HostRequestedAction>,
}

impl ChromeHostCallbacks for WindowChromeCallbacks {
    fn on_host_action(&mut self, _slot_id: &'static str, action: HostRequestedAction) {
        self.host_actions.push(action);
    }
}

impl Focusable for AppWorkspaceView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for AppWorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.dialog_host.workspace_window_handle = Some(window.window_handle());
        self.dialog_host.workspace_window_bounds = Some(window.bounds());
        self.ensure_close_guard(window, cx);
        self.maybe_schedule_smoke_exit(cx);
        self.maybe_start_background_tasks(window, cx);
        self.sync_window_fullscreen_edge(window);
        if self.external_drag_active && !cx.has_active_drag() {
            self.external_drag_active = false;
        }
        let theme_pref = self.state.session.ui_theme_preference();
        if self.last_applied_theme != Some(theme_pref) {
            self.last_applied_theme = Some(theme_pref);
            self.last_applied_ui_scale = None;
            crate::ui::theme::apply_ui_theme_preference(theme_pref, cx);
        }
        self.sync_ui_scale(window, cx);
        if !self.initial_focus_set {
            self.initial_focus_set = true;
            if self.state.chrome.start_screen.visible || self.state.chrome.document_library.visible {
                window.focus(&self.focus_handle, cx);
            } else {
                let canvas_focus = self.canvas_view.read(cx).focus_handle(cx);
                window.focus(&canvas_focus, cx);
            }
        }

        let workspace_props = self.sync_document_pipeline(window, cx);
        self.maybe_evaluate_master_conversion_offer(window, cx);
        self.sync_mini_toolbar_after_pipeline(window, cx);
        self.sync_task5_caches(window, cx);
        let caret_formatting: CaretResolvedFormatting =
            self.caret_cache.formatting().cloned().unwrap_or_default();
        let banners = collect_document_banners(&self.state, &self.missing_fonts);
        self.sync_a11y_live_announcements(&banners);
        let chrome_tokens = ChromeUiTokens::for_theme(
            cx.theme().is_dark(),
            theme_pref == UiThemePreference::HighContrastDark,
        );
        let dispatch_slot = self.make_slot_dispatcher(cx);
        let weak = cx.entity().downgrade();
        let is_full_screen = self.state.chrome.full_screen && !self.state.chrome.backstage_open;
        let is_print_preview = self.state.session.view_mode() == DocumentViewMode::PrintPreview
            && !self.state.chrome.backstage_open;
        let is_read_mode = self.state.session.view_mode() == DocumentViewMode::ReadMode
            && !self.state.chrome.backstage_open;
        let current_page = workspace_props
            .as_ref()
            .map_or(1, |p| p.active_page_index + 1);
        let total_pages = workspace_props
            .as_ref()
            .map_or(1, |p| p.geometry.pages.len().max(1));

        let title = self.state.window_title();
        let mut root = v_flex()
            .id("rocx-root")
            .relative()
            .role(Role::Application)
            .aria_label(title)
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .capture_key_down(cx.listener(Self::handle_root_capture_key_down))
            .on_key_down(cx.listener(Self::handle_root_key_down))
            .on_key_up(cx.listener(Self::handle_root_key_up))
            .on_modifiers_changed(cx.listener(Self::handle_root_modifiers_changed))
            .when(
                self.state.chrome.ribbon_flyout_tab.is_some() || self.keytips.active,
                |root| {
                    root.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|view, _, _, cx| {
                            view.alt_tracker.cancel();
                            let mut changed = view.state.chrome.ribbon_flyout_tab.take().is_some();
                            if view.keytips.reset() {
                                changed = true;
                            }
                            if changed {
                                cx.notify();
                            }
                        }),
                    )
                },
            )
            .when(self.ruler_drag.is_some(), |root| {
                let cursor = if self.ruler_drag.is_some_and(|d| d.handle.is_vertical()) {
                    CursorStyle::ResizeUpDown
                } else {
                    CursorStyle::ResizeLeftRight
                };
                root.cursor(cursor)
                    .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _window, cx| {
                        view.update_ruler_drag(event.position, event.modifiers.alt, cx);
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|view, event: &MouseUpEvent, _window, cx| {
                            view.finish_ruler_drag(event.position, event.modifiers.alt, cx);
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|view, event: &MouseUpEvent, _window, cx| {
                            view.finish_ruler_drag(event.position, event.modifiers.alt, cx);
                        }),
                    )
            })
            .when(self.split_drag_active, |root| {
                let cursor = if self.state.chrome.split_view_mode.is_side_by_side() {
                    CursorStyle::ResizeLeftRight
                } else {
                    CursorStyle::ResizeUpDown
                };
                root.cursor(cursor)
                    .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _window, cx| {
                        view.update_split_drag(event.position, cx);
                    }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|view, _event: &MouseUpEvent, _window, cx| {
                        view.finish_split_drag(cx);
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|view, _event: &MouseUpEvent, _window, cx| {
                        view.finish_split_drag(cx);
                    }),
                )
            })
            .when(self.dock_resize_drag.is_some(), |root| {
                root.cursor(CursorStyle::ResizeColumn)
                    .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, window, cx| {
                        view.update_dock_resize_drag(event.position.x, window, cx);
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|view, _event: &MouseUpEvent, _window, cx| {
                            view.finish_dock_resize_drag(cx);
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|view, _event: &MouseUpEvent, _window, cx| {
                            view.finish_dock_resize_drag(cx);
                        }),
                    )
            })
            .when_some(self.detached_pane_drag, |root, drag| {
                let cursor = match drag.kind {
                    DetachedDragKind::Move => CursorStyle::ClosedHand,
                    DetachedDragKind::Resize => {
                        if LayoutDirection::global(cx).is_rtl() {
                            CursorStyle::ResizeUpLeftDownRight
                        } else {
                            CursorStyle::ResizeUpRightDownLeft
                        }
                    }
                };
                root.cursor(cursor)
                    .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, window, cx| {
                        view.update_detached_pane_drag(event.position, window, cx);
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|view, _event: &MouseUpEvent, _window, cx| {
                            view.finish_detached_pane_drag(cx);
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|view, _event: &MouseUpEvent, _window, cx| {
                            view.finish_detached_pane_drag(cx);
                        }),
                    )
            })
            .when(self.toolbar_drag.is_some(), |root| {
                root.cursor(CursorStyle::ClosedHand)
                    .on_mouse_move(cx.listener(|view, event: &MouseMoveEvent, _window, cx| {
                        view.update_toolbar_drag(event.position, cx);
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|view, _event: &MouseUpEvent, _window, cx| {
                            view.finish_toolbar_drag(cx);
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|view, _event: &MouseUpEvent, _window, cx| {
                            view.finish_toolbar_drag(cx);
                        }),
                    )
            });

        self.help_hit_registry.clear();
        let help_reg = self.help_registry_if_active();
        let cat = catalog(self.state.session.locale());
        if self.state.chrome.document_library.visible {
            let search_input = self.ensure_document_library_search_input(window, cx);
            self.library_preview_cache.drain_gpu_drops(window);
            let model = self.build_projected_library_model();
            let layout = LibraryLayout::resolve(
                &mut self.library_layout,
                model,
                self.state.settings.document_library.preview_size,
                f32::from(window.viewport_size().width),
            );
            let library_view = wrap_help_flex_region(
                self.build_document_library_element(
                    chrome_tokens,
                    &layout,
                    &weak,
                    &search_input,
                    cx,
                ),
                help_reg.as_ref(),
                HelpTarget::Workspace(WorkspaceHelpRegion::DocumentLibrary),
                HELP_PRIORITY_REGION,
                cat.translate("file.documentLibrary"),
            );
            root = root
                .child(library_view)
                .children(self.maybe_help_pick_overlay(window, cx));
            self.drain_dialog_gpu_drops(window);
            return append_live_regions(root, &self.a11y_announcer);
        } else {
            self.library_preview_cache.drain_gpu_drops(window);
        }
        if self.state.chrome.start_screen.visible {
            let sandbox_banners: Vec<DocumentBanner> = banners
                .into_iter()
                .filter(|b| b.kind == BannerKind::SandboxLoadFailed)
                .collect();
            if !sandbox_banners.is_empty() {
                root = root.child(wrap_help_target(
                    render_document_banners(sandbox_banners, self.state.session.locale(), cx)
                        .into_any_element(),
                    help_reg.as_ref(),
                    HelpTarget::Workspace(WorkspaceHelpRegion::Banners),
                    HELP_PRIORITY_CONTAINER,
                    cat.translate("banners.importWarningSingle"),
                ));
            }
            let search_input = self.ensure_start_screen_search_input(window, cx);
            let start_hub = wrap_help_flex_region(
                self.build_start_screen_element(
                    chrome_tokens,
                    dispatch_slot,
                    &weak,
                    &search_input,
                    cx,
                ),
                help_reg.as_ref(),
                HelpTarget::Workspace(WorkspaceHelpRegion::StartScreen),
                HELP_PRIORITY_REGION,
                cat.translate("file.startScreen"),
            );
            root = root
                .child(start_hub)
                .children(self.maybe_help_pick_overlay(window, cx));
            self.drain_dialog_gpu_drops(window);
            return append_live_regions(root, &self.a11y_announcer);
        }

        if !is_full_screen {
            let top_args = TopChromeRenderArgs {
                is_print_preview,
                is_read_mode,
                current_page,
                total_pages,
                caret_formatting: &caret_formatting,
                chrome_tokens,
                dispatch_slot: &dispatch_slot,
                weak: &weak,
            };
            root = self.append_top_chrome(root, &top_args, window, cx);
        }

        if self.state.chrome.backstage_open {
            let sandbox_banners: Vec<DocumentBanner> = banners
                .into_iter()
                .filter(|b| b.kind == BannerKind::SandboxLoadFailed)
                .collect();
            if !sandbox_banners.is_empty() {
                root = root.child(wrap_help_target(
                    render_document_banners(sandbox_banners, self.state.session.locale(), cx)
                        .into_any_element(),
                    help_reg.as_ref(),
                    HelpTarget::Workspace(WorkspaceHelpRegion::Banners),
                    HELP_PRIORITY_CONTAINER,
                    cat.translate("banners.importWarningSingle"),
                ));
            }
            root = root.child(wrap_help_flex_region(
                self.build_backstage_element(chrome_tokens, Rc::clone(&dispatch_slot), &weak, cx),
                help_reg.as_ref(),
                HelpTarget::Workspace(WorkspaceHelpRegion::FileBackstage),
                HELP_PRIORITY_REGION,
                cat.translate("ribbon.file"),
            ));
        } else {
            if !banners.is_empty() {
                root = root.child(wrap_help_target(
                    render_document_banners(banners, self.state.session.locale(), cx)
                        .into_any_element(),
                    help_reg.as_ref(),
                    HelpTarget::Workspace(WorkspaceHelpRegion::Banners),
                    HELP_PRIORITY_CONTAINER,
                    cat.translate("banners.importWarningSingle"),
                ));
            }
            let side_panes = self.prepare_and_build_side_panes(
                &caret_formatting,
                chrome_tokens,
                Rc::clone(&dispatch_slot),
                &weak,
                window,
                cx,
            );
            let overlay_args = CanvasAreaOverlayArgs {
                caret_formatting: &caret_formatting,
                chrome_tokens,
                dispatch_slot: Rc::clone(&dispatch_slot),
                weak: weak.clone(),
            };
            let canvas_area = self.render_workspace_canvas_area(
                workspace_props.as_ref(),
                &overlay_args,
                window,
                cx,
            );
            root = root.child(self.compose_workspace_split(side_panes, canvas_area, cx));
        }

        if !is_full_screen {
            let status_model = StatusBarModel::from_state(
                &self.state,
                &self.word_count,
                &caret_formatting,
                current_page,
                total_pages,
            );
            let w_open_pages = weak.clone();
            let w_edition_sb = weak;
            root = root.child(render_status_bar(
                &StatusBarRenderProps {
                    state: &self.state,
                    enlarged: status_bar::enlarge_for_display(window, cx),
                    model: &status_model,
                    zoom_slider: &self.zoom_slider,
                    focus_handle: Some(&self.status_bar_focus_handle),
                    tokens: chrome_tokens,
                    on_slot: dispatch_slot,
                    on_click_page: Rc::new(move |_, app| {
                        let _ = w_open_pages.update(app, |view, cx| {
                            view.open_workspace_panel_preserving_slot(ActivePanel::Navigation);
                            view.nav_tab = NavigationTabKind::Pages;
                            cx.notify();
                        });
                    }),
                    on_edition_action: Rc::new(move |action_id, window, app| {
                        let _ = w_edition_sb.update(app, |view, cx| {
                            view.open_edition_action(&action_id, window, cx);
                        });
                    }),
                    help_registry: help_reg.as_ref(),
                },
                cx,
            ));
        } else {
            root = root.child(render_full_screen_exit_pill(
                self.state.session.locale(),
                dispatch_slot,
                cx,
            ));
        }

        if let Some(ref drag) = self.toolbar_drag {
            root = root.child(render_toolbar_drag_badge(
                drag,
                self.state.session.locale(),
                cx,
            ));
        }

        root = root.children(self.maybe_help_pick_overlay(window, cx));
        self.drain_dialog_gpu_drops(window);
        append_live_regions(root, &self.a11y_announcer)
    }
}

fn append_live_regions<E: gpui_kit::ParentElement>(el: E, announcer: &A11yLiveAnnouncer) -> E {
    el.child(A11yLiveRegionElement::new(
        A11yLivePriority::Polite,
        announcer
            .active_text(A11yLivePriority::Polite)
            .unwrap_or(""),
    ))
    .child(A11yLiveRegionElement::new(
        A11yLivePriority::Assertive,
        announcer
            .active_text(A11yLivePriority::Assertive)
            .unwrap_or(""),
    ))
}

impl AppWorkspaceView {
    pub(crate) fn announce_toggle_slot_state(&mut self, slot_or_cmd_id: &str) {
        if let Some(msg) =
            build_toggle_slot_announcement(&self.state.session, &self.state.chrome, slot_or_cmd_id)
        {
            self.a11y_announcer.announce(A11yLivePriority::Polite, msg);
        }
    }

    pub(crate) fn announce_command_error(&mut self, msg: impl AsRef<str>) {
        self.a11y_announcer
            .announce(A11yLivePriority::Assertive, msg);
    }

    fn sync_a11y_live_announcements(&mut self, banners: &[DocumentBanner]) {
        let visible_banners: Vec<(u8, String)> = if self.state.chrome.start_screen.visible
            || self.state.chrome.document_library.visible
            || self.state.chrome.backstage_open
        {
            Vec::new()
        } else {
                banners
                    .iter()
                    .map(|b| (b.kind as u8, b.message.clone()))
                    .collect()
            };
        let find_dlg_active = matches!(
            self.state.chrome.active_dialog,
            ActiveDialog::FindReplace { .. }
        );
        let find_dialog_status = find_dlg_active
            .then_some(self.dialog_host.find_replace.status_message.as_deref())
            .flatten();
        let find_dialog_error = find_dlg_active
            .then_some(self.dialog_host.find_replace.error_message.as_deref())
            .flatten();
        let nav_find = if self.state.chrome.is_panel_open(ActivePanel::Navigation)
            && self.nav_tab == NavigationTabKind::Find
            && !self.find_query.trim().is_empty()
        {
            Some((
                self.find_query.as_str(),
                self.active_find_index,
                self.find_matches.len(),
            ))
        } else {
            None
        };
        let track_revisions = read_tracking_settings(self.state.session.package()).track_revisions;
        let obs = WorkspaceA11yObservation {
            doc_id: self.state.session.document_id(),
            locale: self.state.session.locale(),
            view_mode: self.state.session.view_mode(),
            full_screen: self.state.chrome.full_screen,
            track_revisions,
            banners: &visible_banners,
            status_banner: self.state.chrome.last_status_banner.as_deref(),
            find_dialog_status,
            find_dialog_error,
            nav_find,
        };
        self.a11y_tracker.sync(&obs, &mut self.a11y_announcer);
    }
}

struct CanvasAreaOverlayArgs<'a> {
    caret_formatting: &'a CaretResolvedFormatting,
    chrome_tokens: ChromeUiTokens,
    dispatch_slot: SlotDispatcher,
    weak: gpui_kit::WeakEntity<AppWorkspaceView>,
}

struct TopChromeRenderArgs<'a> {
    is_print_preview: bool,
    is_read_mode: bool,
    current_page: usize,
    total_pages: usize,
    caret_formatting: &'a CaretResolvedFormatting,
    chrome_tokens: ChromeUiTokens,
    dispatch_slot: &'a SlotDispatcher,
    weak: &'a gpui_kit::WeakEntity<AppWorkspaceView>,
}

impl AppWorkspaceView {
    fn current_canvas_scroll_pair(&self) -> (f32, f32) {
        let active_scroll = if is_split_view_rendered(&self.state.session)
            && self.state.chrome.active_split_pane == SplitPaneFocus::Bottom
        {
            self.split_scroll_handle.offset()
        } else {
            self.scroll_handle.offset()
        };
        (f32::from(active_scroll.x), f32::from(active_scroll.y))
    }

    fn sync_mini_toolbar_after_pipeline(&mut self, window: &Window, cx: &App) {
        let cur_scroll = self.current_canvas_scroll_pair();
        if (cur_scroll.0 - self.last_mini_scroll_offset.0).abs() > 0.5
            || (cur_scroll.1 - self.last_mini_scroll_offset.1).abs() > 0.5
        {
            self.last_mini_scroll_offset = cur_scroll;
            self.mini_toolbar.on_scroll();
            self.pending_mini_toolbar_show = false;
        }
        self.mini_toolbar
            .sync_context(&self.state.session, &self.state.chrome);
        if !self.pending_mini_toolbar_show {
            return;
        }
        self.pending_mini_toolbar_show = false;
        let area = self.canvas_area_bounds.get();
        let vp_size = if area.size.width > px(0.0) && area.size.height > px(0.0) {
            size(f32::from(area.size.width), f32::from(area.size.height))
        } else {
            let win_vp = window.viewport_size();
            size(f32::from(win_vp.width), f32::from(win_vp.height))
        };
        let active_canvas = if is_split_view_rendered(&self.state.session)
            && self.state.chrome.active_split_pane == SplitPaneFocus::Bottom
        {
            &self.split_canvas_view
        } else {
            &self.canvas_view
        };
        let sel_rect = if let Some(win_bounds) = active_canvas.read(cx).selection_window_bounds() {
            Bounds {
                origin: point(
                    f32::from(win_bounds.origin.x - area.origin.x),
                    f32::from(win_bounds.origin.y - area.origin.y),
                ),
                size: size(
                    f32::from(win_bounds.size.width),
                    f32::from(win_bounds.size.height),
                ),
            }
        } else {
            Bounds {
                origin: point(vp_size.width * 0.5, vp_size.height * 0.4),
                size: size(80.0, 18.0),
            }
        };
        self.mini_toolbar.show_for_selection(
            &self.state.session,
            &self.state.chrome,
            sel_rect,
            vp_size,
            MINI_TOOLBAR_SIZE_PX,
        );
    }

    fn sync_window_fullscreen_edge(&mut self, window: &mut Window) {
        let desired = self.state.session.full_screen();
        if self.last_synced_full_screen != desired {
            self.last_synced_full_screen = desired;
            if window.is_fullscreen() != desired {
                window.toggle_fullscreen();
            }
        }
    }

    fn is_keyboard_chrome_overlay_suppressed(&self) -> bool {
        self.state.session.ime().is_active()
            || self.state.chrome.start_screen.visible
            || self.state.chrome.document_library.visible
            || self.state.chrome.active_dialog != ActiveDialog::None
            || self.state.chrome.backstage_open
            || matches!(
                self.state.session.view_mode(),
                DocumentViewMode::PrintPreview | DocumentViewMode::ReadMode
            )
    }

    fn handle_root_modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let suppressed = self.is_keyboard_chrome_overlay_suppressed()
            || self.classic_menu.bar.active_menu.is_some();
        let prev_held = self.alt_tracker.is_clean_alt_held();
        let tr = self.alt_tracker.on_modifiers_changed(
            &event.modifiers,
            current_key_platform(),
            suppressed,
        );
        if tr.lone_alt_released {
            self.handle_lone_alt_release(window, cx);
        } else if prev_held != tr.alt_held {
            cx.notify();
        }
    }

    fn handle_root_key_up(
        &mut self,
        event: &KeyUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let suppressed = self.is_keyboard_chrome_overlay_suppressed()
            || self.classic_menu.bar.active_menu.is_some();
        if self.alt_tracker.on_key_up(&event.keystroke.key, suppressed) {
            self.handle_lone_alt_release(window, cx);
        }
    }

    fn handle_lone_alt_release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_keyboard_chrome_overlay_suppressed() {
            return;
        }
        if self.state.chrome.chrome_mode == ChromeMode::ModernRibbon {
            let active = self.keytips.toggle_top_bar();
            if !active && self.state.chrome.ribbon_collapsed {
                self.state.chrome.ribbon_flyout_tab = None;
            }
            cx.notify();
            return;
        }
        self.sync_classic_menu_count();
        self.classic_menu.sync_live_focus_in_window(window);
        let rtl = LayoutDirection::global(cx).is_rtl();
        let outcome = self.classic_menu.bar.handle_key("f10", rtl);
        self.apply_menu_bar_nav(outcome, window, cx);
        cx.notify();
    }

    fn try_handle_active_keytips_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.keytips.active {
            return false;
        }
        let mods = &event.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform {
            return false;
        }
        let visible_tab_ids = HostChromeRouter::visible_ribbon_tab_ids_for_chrome(
            &self.state.session,
            &self.state.chrome,
        );
        let outcome = keytips::resolve_keytip_step_for_visibility(
            &mut self.keytips,
            &event.keystroke.key,
            &self.state.chrome.qat_slots,
            &visible_tab_ids,
            &self.state.chrome.feature_visibility,
        );
        self.apply_keytip_outcome(outcome, &event.keystroke.key, window, cx)
    }

    fn apply_keytip_outcome(
        &mut self,
        outcome: KeyTipStepOutcome,
        raw_key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match outcome {
            KeyTipStepOutcome::SelectTab(tab_id) => {
                self.select_ribbon_tab(tab_id, window, cx);
                update_collapsed_flyout_after_keytip(
                    &mut self.state.chrome,
                    &self.keytips,
                    &outcome,
                );
            }
            KeyTipStepOutcome::ActivateSlot(slot_id) => {
                update_collapsed_flyout_after_keytip(
                    &mut self.state.chrome,
                    &self.keytips,
                    &outcome,
                );
                self.activate_chrome_slot(slot_id, None, window, cx);
            }
            KeyTipStepOutcome::SteppedBack
            | KeyTipStepOutcome::Buffering
            | KeyTipStepOutcome::Exited => {
                update_collapsed_flyout_after_keytip(
                    &mut self.state.chrome,
                    &self.keytips,
                    &outcome,
                );
                cx.notify();
            }
            KeyTipStepOutcome::NoMatch => {
                if raw_key.trim().len() != 1 {
                    return false;
                }
            }
        }
        cx.stop_propagation();
        window.prevent_default();
        true
    }

    fn try_handle_classic_mnemonic_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.state.chrome.chrome_mode != ChromeMode::ClassicMenus
            || self.is_keyboard_chrome_overlay_suppressed()
        {
            return false;
        }
        let mods = &event.keystroke.modifiers;
        let alt_combo = mods.alt && !mods.control && !mods.platform;
        let focused_bar_plain = self.classic_menu.bar.focused_menu.is_some()
            && self.classic_menu.bar.active_menu.is_none()
            && !mods.control
            && !mods.alt
            && !mods.platform;
        if !alt_combo && !focused_bar_plain {
            return false;
        }
        if alt_combo
            && resolve_root_workspace_shortcut_slot_with_keymap(
                &self.state.chrome,
                &event.keystroke,
                current_key_platform(),
                &self.state.settings.custom_shortcuts,
            )
            .is_some()
        {
            return false;
        }
        let Some(ch) = single_ascii_letter(&event.keystroke.key) else {
            return false;
        };
        let menus = HostChromeRouter::visible_classic_menu_headers_for_chrome(
            &self.state.session,
            &self.state.chrome,
        );
        let menu_ids: Vec<&str> = menus.iter().map(|m| m.id).collect();
        let Some(idx) = classic_menu_index_for_mnemonic(&menu_ids, ch) else {
            return false;
        };
        self.alt_tracker.cancel();
        self.open_classic_menu_at(idx, window, cx);
        cx.stop_propagation();
        window.prevent_default();
        true
    }

    fn current_focus_region(&self, window: &Window, cx: &App) -> WorkspaceFocusRegion {
        if self.chrome_focus_handle.contains_focused(window, cx)
            || self
                .classic_menu
                .bar_focus_handle
                .contains_focused(window, cx)
            || self.classic_menu.live_focused_trigger(window).is_some()
        {
            return WorkspaceFocusRegion::Chrome;
        }
        if self.left_pane_focus_handle.contains_focused(window, cx) {
            return WorkspaceFocusRegion::LeftPane;
        }
        if self.right_pane_focus_handle.contains_focused(window, cx) {
            return WorkspaceFocusRegion::RightPane;
        }
        if self.status_bar_focus_handle.contains_focused(window, cx) {
            return WorkspaceFocusRegion::StatusBar;
        }
        WorkspaceFocusRegion::Canvas
    }

    fn focus_workspace_region(
        &mut self,
        region: WorkspaceFocusRegion,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match region {
            WorkspaceFocusRegion::Chrome => {
                let is_classic = self.state.chrome.chrome_mode == ChromeMode::ClassicMenus
                    && !self.state.chrome.backstage_open
                    && !matches!(
                        self.state.session.view_mode(),
                        DocumentViewMode::PrintPreview | DocumentViewMode::ReadMode
                    );
                if is_classic && let Some(first) = self.classic_menu.trigger_focus_handles.first() {
                    window.focus(first, cx);
                    self.classic_menu.sync_live_focus_in_window(window);
                } else {
                    window.focus(&self.chrome_focus_handle, cx);
                }
            }
            WorkspaceFocusRegion::LeftPane => window.focus(&self.left_pane_focus_handle, cx),
            WorkspaceFocusRegion::Canvas => {
                let canvas_focus = if is_split_view_rendered(&self.state.session)
                    && self.state.chrome.active_split_pane == SplitPaneFocus::Bottom
                {
                    self.split_canvas_view.read(cx).focus_handle(cx)
                } else {
                    self.canvas_view.read(cx).focus_handle(cx)
                };
                window.focus(&canvas_focus, cx);
            }
            WorkspaceFocusRegion::RightPane => window.focus(&self.right_pane_focus_handle, cx),
            WorkspaceFocusRegion::StatusBar => window.focus(&self.status_bar_focus_handle, cx),
        }
        let msg = workspace_landmark_announcement(self.state.session.locale(), region);
        self.a11y_announcer.announce(A11yLivePriority::Polite, msg);
    }

    fn try_handle_f6_landmark_traversal(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let mods = &event.keystroke.modifiers;
        if !event.keystroke.key.eq_ignore_ascii_case("f6")
            || mods.control
            || mods.alt
            || mods.platform
        {
            return false;
        }
        let avail = WorkspaceRegionAvailability::from_chrome(&self.state.chrome);
        let cur = self.current_focus_region(window, cx);
        let next = cycle_workspace_region(cur, mods.shift, avail);
        if !avail.is_available(next) {
            return false;
        }
        self.classic_menu.clear_popup();
        self.keytips.reset();
        self.focus_workspace_region(next, window, cx);
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
        true
    }

    fn help_registry_if_active(&self) -> Option<HelpHitRegistry> {
        self.help_pick
            .active
            .then(|| self.help_hit_registry.clone())
    }

    fn maybe_help_pick_overlay(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.help_pick.active {
            return None;
        }
        let weak_move = cx.entity().downgrade();
        let weak_down = cx.entity().downgrade();
        Some(render_help_pick_overlay(
            &HelpPickOverlayProps {
                state: &self.help_pick,
                locale: self.state.session.locale(),
                viewport_size: window.viewport_size(),
                on_mouse_move: Rc::new(move |pos, app| {
                    let _ = weak_move.update(app, |view, cx| {
                        view.help_pick.update_pointer(pos, &view.help_hit_registry);
                        cx.notify();
                    });
                }),
                on_mouse_down: Rc::new(move |button, pos, app| {
                    let _ = weak_down.update(app, |view, cx| {
                        let locale = view.state.session.locale();
                        match view.help_pick.handle_mouse_down(
                            button,
                            pos,
                            &view.help_hit_registry,
                            locale,
                        ) {
                            HelpPickClickOutcome::OpenUrl(url) => cx.open_url(&url),
                            HelpPickClickOutcome::Cancelled => {}
                        }
                        cx.notify();
                    });
                }),
            },
            cx,
        ))
    }

    fn handle_root_capture_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.alt_tracker.on_key_down(&event.keystroke.key);
        if self.state.session.ime().is_active()
            || self.state.chrome.active_dialog != ActiveDialog::None
        {
            return;
        }
        let bare_f1 = event.keystroke.key.eq_ignore_ascii_case("f1")
            && !event.keystroke.modifiers.shift
            && !event.keystroke.modifiers.control
            && !event.keystroke.modifiers.alt
            && !event.keystroke.modifiers.platform;
        if self.help_pick.active {
            if is_escape_key(&event.keystroke.key) || bare_f1 {
                self.help_pick.cancel();
                cx.stop_propagation();
                window.prevent_default();
                cx.notify();
            }
            return;
        }
        if bare_f1 {
            self.classic_menu.clear_popup();
            self.keytips.reset();
            self.help_pick.enter(window.mouse_position());
            let hint = catalog(self.state.session.locale()).translate("help.pickModeHint");
            self.a11y_announcer.announce(A11yLivePriority::Polite, hint);
            cx.stop_propagation();
            window.prevent_default();
            cx.notify();
            return;
        }
        if self.state.chrome.start_screen.visible || self.state.chrome.document_library.visible {
            return;
        }
        if self.try_handle_active_keytips_key(event, window, cx) {
            return;
        }
        if self.try_handle_f6_landmark_traversal(event, window, cx) {
            return;
        }
        let _ = self.try_handle_classic_mnemonic_key(event, window, cx);
    }

    fn handle_root_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if is_escape_key(&event.keystroke.key) {
            if self.toolbar_drag.take().is_some() {
                cx.stop_propagation();
                window.prevent_default();
                cx.notify();
                return;
            }
            if self.external_drag_active {
                self.external_drag_active = false;
                let _ = cx.stop_active_drag(window);
                cx.stop_propagation();
                window.prevent_default();
                cx.notify();
                return;
            }
            if self.live_preview_ctrl.state.is_active()
                || self.live_preview_ctrl.pending_target.is_some()
            {
                self.clear_live_preview(cx);
                cx.stop_propagation();
                return;
            }
            if self.mini_toolbar.on_escape() {
                cx.stop_propagation();
                window.prevent_default();
                cx.notify();
                return;
            }
            self.classic_menu.sync_live_focus_in_window(window);
            if self.classic_menu.bar.focused_or_active_index().is_some() {
                self.close_classic_menu_to_canvas(window, cx);
                return;
            }
            let (changed, focus_target) =
                handle_workspace_escape_with_focus(&mut self.state, &mut self.nav_tab);
            if changed {
                self.sync_active_dialog_to_window(window, cx);
                self.apply_backstage_focus(focus_target, window, cx);
                self.sync_window_fullscreen_edge(window);
                let _ = self.state.sync_and_persist_settings();
                cx.notify();
            }
            return;
        }
        if self.try_handle_document_library_key_down(event, window, cx) {
            return;
        }
        if let Some(slot_id) = resolve_root_workspace_shortcut_slot_with_keymap(
            &self.state.chrome,
            &event.keystroke,
            current_key_platform(),
            &self.state.settings.custom_shortcuts,
        ) {
            self.activate_chrome_slot(slot_id, None, window, cx);
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        if event.keystroke.key.eq_ignore_ascii_case("f10")
            && should_activate_classic_f10(&self.state.chrome)
        {
            self.sync_classic_menu_count();
            self.classic_menu.sync_live_focus_in_window(window);
            let rtl = LayoutDirection::global(cx).is_rtl();
            let outcome = self.classic_menu.bar.handle_key("f10", rtl);
            self.apply_menu_bar_nav(outcome, window, cx);
        }
    }

    fn update_split_drag(&mut self, pointer_pos: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.split_drag_active {
            return;
        }
        let bounds = self.split_container_bounds.get();
        let ratio = if rendered_split_view_mode(&self.state.session).is_side_by_side() {
            compute_split_ratio_from_pointer(
                f32::from(bounds.origin.x),
                f32::from(bounds.size.width),
                f32::from(pointer_pos.x),
            )
        } else {
            compute_split_ratio_from_pointer(
                f32::from(bounds.origin.y),
                f32::from(bounds.size.height),
                f32::from(pointer_pos.y),
            )
        };
        if let Ok(cmd) = CommandId::new("view.setSplitRatio") {
            let _ = self.state.session.execute_command(CommandRequest::new(
                cmd,
                json!({ "ratio": f64::from(ratio) }),
            ));
            self.state.sync_chrome_from_session();
            cx.notify();
        }
    }

    fn finish_split_drag(&mut self, cx: &mut Context<Self>) {
        if self.split_drag_active {
            self.split_drag_active = false;
            cx.notify();
        }
    }

    fn build_toolbar_customize_callbacks(
        &self,
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> ToolbarCustomizeCallbacks {
        let w_start = weak.clone();
        let w_toggle = weak.clone();
        let w_reset = weak.clone();
        ToolbarCustomizeCallbacks {
            alt_held: self.alt_tracker.is_clean_alt_held(),
            drag_state: self.toolbar_drag.clone(),
            item_bounds: Rc::clone(&self.toolbar_item_bounds),
            on_start_drag: Rc::new(move |tb_id, slot_id, idx, pos, _, app| {
                let _ = w_start.update(app, |view, cx| {
                    view.start_toolbar_drag(tb_id, slot_id, idx, pos, cx);
                });
            }),
            on_toggle_slot: Rc::new(move |tb_id, slot_id, _, app| {
                let _ = w_toggle.update(app, |view, cx| {
                    if view.state.toggle_toolbar_slot(tb_id, slot_id) {
                        cx.notify();
                    }
                });
            }),
            on_reset_toolbar: Rc::new(move |tb_id, _, app| {
                let _ = w_reset.update(app, |view, cx| {
                    view.state.reset_toolbar_layout(tb_id);
                    cx.notify();
                });
            }),
        }
    }

    fn start_toolbar_drag(
        &mut self,
        toolbar_id: &'static str,
        source_slot_id: &'static str,
        source_index: usize,
        pointer_pos: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.alt_tracker.cancel();
        self.toolbar_drag = Some(ToolbarDragState {
            toolbar_id,
            source_slot_id,
            source_index,
            hover_index: source_index,
            pointer_pos,
        });
        cx.notify();
    }

    fn update_toolbar_drag(&mut self, pointer_pos: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(ref mut drag) = self.toolbar_drag else {
            return;
        };
        drag.pointer_pos = pointer_pos;
        let rtl = LayoutDirection::global(cx).is_rtl();
        if let Ok(guard) = self.toolbar_item_bounds.try_borrow()
            && let Some(bounds) = guard.get(drag.toolbar_id)
        {
            drag.hover_index = compute_drop_index(bounds, pointer_pos.x, rtl);
        }
        cx.notify();
    }

    fn finish_toolbar_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.toolbar_drag.take() else {
            return;
        };
        let _ = self.state.reorder_visible_toolbar_slot(
            drag.toolbar_id,
            drag.source_index,
            drag.hover_index,
        );
        cx.notify();
    }

    fn exit_read_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let slot_id = view_mode_slot_id(self.state.chrome.pre_read_view_mode);
        self.activate_chrome_slot(slot_id, None, window, cx);
        let canvas_focus = self.canvas_view.read(cx).focus_handle(cx);
        window.focus(&canvas_focus, cx);
    }

    fn step_read_mode_page(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let total = self
            .state
            .session
            .cached_layout()
            .map_or(1, |l| l.pages.len().max(1));
        let current = self.last_ruler.as_ref().map_or(0, |r| r.page_index);
        let next = if delta < 0 {
            current.saturating_sub(delta.unsigned_abs())
        } else {
            current.saturating_add(delta as usize).min(total - 1)
        };
        self.jump_to_page_index(next, window, cx);
    }

    fn exit_print_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let slot_id = view_mode_slot_id(self.state.chrome.print_preview.close_target_view_mode());
        self.activate_chrome_slot(slot_id, None, window, cx);
        let canvas_focus = self.canvas_view.read(cx).focus_handle(cx);
        window.focus(&canvas_focus, cx);
    }

    fn go_print_preview_page(
        &mut self,
        target: Option<usize>,
        delta: isize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(layout) = self.state.session.cached_layout().cloned() else {
            return;
        };
        let total = layout.pages.len().max(1);
        let next = match target {
            Some(idx) => idx.min(total - 1),
            None => step_preview_page(
                self.state.chrome.print_preview.current_page_index,
                delta,
                total,
            ),
        };
        self.state.chrome.print_preview.current_page_index = next;
        self.scroll_to_page_index(&layout, next);
        window.refresh();
        cx.notify();
    }

    fn select_print_preview_grid(
        &mut self,
        grid: PrintPreviewGrid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let grid_str = match grid {
            PrintPreviewGrid::Single => "single",
            PrintPreviewGrid::TwoUp => "twoUp",
            PrintPreviewGrid::FourUp => "fourUp",
            PrintPreviewGrid::SixUp => "sixUp",
            PrintPreviewGrid::BookSpread => "bookSpread",
        };
        if let Ok(cmd) = CommandId::new("view.setPrintPreviewGrid") {
            let _ = self
                .state
                .session
                .execute_command(CommandRequest::new(cmd, json!({ "grid": grid_str })));
            self.state.sync_chrome_from_session();
            if let Some(layout) = self.state.session.cached_layout().cloned() {
                let page_idx = self
                    .state
                    .chrome
                    .print_preview
                    .current_page_index
                    .min(layout.pages.len().saturating_sub(1));
                self.scroll_to_page_index(&layout, page_idx);
            }
            window.refresh();
            cx.notify();
        }
    }

    fn build_print_preview_toolbar(&self, args: &TopChromeRenderArgs<'_>, cx: &App) -> AnyElement {
        let w_first = args.weak.clone();
        let w_prev = args.weak.clone();
        let w_next = args.weak.clone();
        let w_last = args.weak.clone();
        let w_grid = args.weak.clone();
        let w_close = args.weak.clone();
        render_print_preview_workspace(
            &PrintPreviewToolbarProps {
                state: &self.state,
                current_page: args.current_page,
                total_pages: args.total_pages,
                tokens: args.chrome_tokens,
                on_slot: Rc::clone(args.dispatch_slot),
                on_first_page: Rc::new(move |window, app| {
                    let _ = w_first.update(app, |view, cx| {
                        view.go_print_preview_page(Some(0), 0, window, cx);
                    });
                }),
                on_prev_page: Rc::new(move |window, app| {
                    let _ = w_prev.update(app, |view, cx| {
                        view.go_print_preview_page(None, -1, window, cx);
                    });
                }),
                on_next_page: Rc::new(move |window, app| {
                    let _ = w_next.update(app, |view, cx| {
                        view.go_print_preview_page(None, 1, window, cx);
                    });
                }),
                on_last_page: Rc::new(move |window, app| {
                    let _ = w_last.update(app, |view, cx| {
                        view.go_print_preview_page(Some(usize::MAX), 0, window, cx);
                    });
                }),
                on_select_grid: Rc::new(move |grid, window, app| {
                    let _ = w_grid.update(app, |view, cx| {
                        view.select_print_preview_grid(grid, window, cx);
                    });
                }),
                on_close_preview: Rc::new(move |window, app| {
                    let _ = w_close.update(app, |view, cx| {
                        view.exit_print_preview(window, cx);
                    });
                }),
            },
            cx,
        )
    }

    fn append_top_chrome(
        &mut self,
        mut root: Stateful<gpui_kit::Div>,
        args: &TopChromeRenderArgs<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Stateful<gpui_kit::Div> {
        if args.is_print_preview {
            let help_reg = self.help_registry_if_active();
            let pp_label = catalog(self.state.session.locale()).translate("view.printPreview");
            return root.child(
                div()
                    .id("workspace-chrome-landmark")
                    .flex_none()
                    .w_full()
                    .track_focus(&self.chrome_focus_handle)
                    .child(wrap_help_target(
                        self.build_print_preview_toolbar(args, cx),
                        help_reg.as_ref(),
                        HelpTarget::Workspace(WorkspaceHelpRegion::PrintPreview),
                        HELP_PRIORITY_CONTAINER,
                        pp_label,
                    )),
            );
        }
        if args.is_read_mode {
            let w_prev = args.weak.clone();
            let w_next = args.weak.clone();
            let w_edit = args.weak.clone();
            return root.child(
                div()
                    .id("workspace-chrome-landmark")
                    .flex_none()
                    .w_full()
                    .track_focus(&self.chrome_focus_handle)
                    .child(render_read_mode_top_bar(
                        &ReadModeBarProps {
                            state: &self.state,
                            current_page: args.current_page,
                            total_pages: args.total_pages,
                            tokens: args.chrome_tokens,
                            on_slot: Rc::clone(args.dispatch_slot),
                            on_prev_page: Rc::new(move |window, app| {
                                let _ = w_prev.update(app, |view, cx| {
                                    view.step_read_mode_page(-1, window, cx);
                                });
                            }),
                            on_next_page: Rc::new(move |window, app| {
                                let _ = w_next.update(app, |view, cx| {
                                    view.step_read_mode_page(1, window, cx);
                                });
                            }),
                            on_edit_document: Rc::new(move |window, app| {
                                let _ = w_edit.update(app, |view, cx| {
                                    view.exit_read_mode(window, cx);
                                });
                            }),
                        },
                        cx,
                    )),
            );
        }

        let w_qat_toggle = args.weak.clone();
        let w_qat_reset = args.weak.clone();
        let toolbar_custom = self.build_toolbar_customize_callbacks(args.weak);
        let help_reg = self.help_registry_if_active();
        root = root.child(render_qat_title_header(
            &QatHeaderProps {
                state: &self.state,
                keytips: &self.keytips,
                tokens: args.chrome_tokens,
                on_slot: Rc::clone(args.dispatch_slot),
                on_toggle_qat_slot: Rc::new(move |slot_id, _, app| {
                    let _ = w_qat_toggle.update(app, |view, cx| {
                        if view.state.toggle_qat_slot(slot_id) {
                            cx.notify();
                        }
                    });
                }),
                on_reset_qat_slots: Rc::new(move |_, app| {
                    let _ = w_qat_reset.update(app, |view, cx| {
                        view.state.reset_qat_slots();
                        cx.notify();
                    });
                }),
                toolbar_custom: Some(&toolbar_custom),
                help_registry: help_reg.as_ref(),
            },
            cx,
        ));
        let package_meta = self.resolve_package_chrome_meta();
        let w_master = args.weak.clone();
        let on_open_master_subdoc: crate::ui::slot_widgets::MasterSubDocOpenCallback =
            Rc::new(move |target_path, _, app| {
                let _ = w_master.update(app, |view, cx| {
                    let _ = launch_master_subdoc_sdi_with(
                        &mut view.state,
                        &target_path,
                        spawn_sdi_window,
                    );
                    cx.notify();
                });
            });
        if self.state.chrome.chrome_mode == ChromeMode::ModernRibbon
            || self.state.chrome.backstage_open
        {
            let w_tab = args.weak.clone();
            let w_styles = args.weak.clone();
            let live_preview_cb = Self::live_preview_dispatcher_for_weak(args.weak);
            root.child(
                div()
                    .id("workspace-chrome-landmark")
                    .flex_none()
                    .w_full()
                    .track_focus(&self.chrome_focus_handle)
                    .child(render_ribbon_tabs_and_strip(
                        &RibbonRenderProps {
                            state: &self.state,
                            keytips: &self.keytips,
                            fonts: &self.font_catalog,
                            styles: &self.style_catalog,
                            caret_formatting: args.caret_formatting,
                            reviewers: self.review_ui_cache.reviewers(),
                            author_colors: self.review_ui_cache.author_colors(),
                            package_meta,
                            tokens: args.chrome_tokens,
                            tab_bar_bounds: Rc::clone(&self.ribbon_tab_bar_bounds),
                            on_slot: Rc::clone(args.dispatch_slot),
                            on_select_tab: Rc::new(move |tab_id, window, app| {
                                let _ = w_tab.update(app, |view, cx| {
                                    view.select_ribbon_tab(tab_id, window, cx);
                                });
                            }),
                            on_open_styles_pane: Rc::new(move |_, app| {
                                let _ =
                                    w_styles.update(app, |view, cx| view.toggle_styles_pane(cx));
                            }),
                            on_live_preview: Some(live_preview_cb),
                            on_open_color_picker: Some(Self::color_picker_dispatcher_for_weak(
                                args.weak,
                            )),
                            help_registry: help_reg.as_ref(),
                            on_open_master_subdoc: Rc::clone(&on_open_master_subdoc),
                        },
                        cx,
                    )),
            )
        } else {
            self.sync_classic_menu_count();
            self.ensure_classic_menu_focus_subscription(window, cx);
            self.classic_menu.sync_live_focus_in_window(window);
            let show_mnemonics = self.alt_tracker.is_clean_alt_held()
                || self.classic_menu.bar.focused_or_active_index().is_some();
            let w_styles = args.weak.clone();
            let live_preview_cb = Self::live_preview_dispatcher_for_weak(args.weak);
            let classic_slot_ctx = SlotRenderContext {
                id_prefix: "classic",
                locale: self.state.session.locale(),
                compact: true,
                fonts: &self.font_catalog,
                styles: &self.style_catalog,
                active_style_id: args.caret_formatting.paragraph_style.style_id.as_deref(),
                citation_style: package_meta.citation_style,
                active_color_scheme: package_meta.active_color_scheme,
                active_font_scheme: package_meta.active_font_scheme,
                current_font_family: &args.caret_formatting.font_family,
                current_font_size_pt: args.caret_formatting.font_size_pt,
                current_line_spacing_multiple:
                    crate::ui::slot_widgets::line_spacing_multiple_from_style(
                        args.caret_formatting.paragraph_style.line_spacing,
                    ),
                current_zoom: self.state.session.zoom(),
                markup_mode: self.state.session.markup_mode(),
                markup_filter: self.state.session.markup_filter(),
                ui_theme_preference: self.state.session.ui_theme_preference(),
                ui_scale: self.state.session.ui_scale(),
                grid_config: self.state.session.grid_config().sanitized(),
                reviewers: self.review_ui_cache.reviewers(),
                author_colors: self.review_ui_cache.author_colors(),
                image_crop_mode: self.state.chrome.image_crop_mode,
                hf_header_distance_twips: package_meta.hf_header_distance_twips,
                hf_footer_distance_twips: package_meta.hf_footer_distance_twips,
                tokens: args.chrome_tokens,
                on_slot: Rc::clone(args.dispatch_slot),
                on_open_styles_pane: Some(Rc::new(move |_, app| {
                    let _ = w_styles.update(app, |view, cx| view.toggle_styles_pane(cx));
                })),
                on_live_preview: Some(live_preview_cb),
                on_open_color_picker: Some(Self::color_picker_dispatcher_for_weak(args.weak)),
                help_registry: help_reg.as_ref(),
            };
            root.child(render_classic_chrome(
                &ClassicChromeProps {
                    state: &self.state,
                    menu_host: &self.classic_menu,
                    slot_ctx: &classic_slot_ctx,
                    tokens: args.chrome_tokens,
                    show_mnemonics,
                    toolbar_custom: Some(&toolbar_custom),
                    help_registry: help_reg.as_ref(),
                    on_open_master_subdoc,
                },
                cx,
            ))
        }
    }

    fn build_backstage_element(
        &self,
        chrome_tokens: ChromeUiTokens,
        dispatch_slot: SlotDispatcher,
        weak: &gpui_kit::WeakEntity<Self>,
        cx: &App,
    ) -> AnyElement {
        let w_close = weak.clone();
        let w_start = weak.clone();
        let w_new = weak.clone();
        let w_tpl = weak.clone();
        let w_win = weak.clone();
        let w_abt = weak.clone();
        let w_rec = weak.clone();
        let w_tpl_path = weak.clone();
        let w_tpl_size = weak.clone();
        let w_tpl_collapse = weak.clone();
        let w_rec_collapse = weak.clone();
        let w_edition_bs = weak.clone();
        let template_cards = self.build_backstage_template_cards();
        let help_reg = self.help_registry_if_active();
        render_file_backstage(
            &BackstageProps {
                state: &self.state,
                personal_templates: &self.backstage_templates,
                template_cards: &template_cards,
                tokens: chrome_tokens,
                on_slot: dispatch_slot,
                on_close: Rc::new(move |window, app| {
                    let _ = w_close.update(app, |view, cx| {
                        view.close_backstage(window, cx);
                        cx.notify();
                    });
                }),
                on_open_start_screen: Rc::new(move |window, app| {
                    let _ = w_start.update(app, |view, cx| {
                        view.trigger_open_start_screen(window, cx);
                    });
                }),
                on_new_blank: Rc::new(move |window, app| {
                    let _ = w_new.update(app, |view, cx| {
                        view.close_backstage(window, cx);
                        view.trigger_new_blank(window, cx);
                    });
                }),
                on_save_as_template: Rc::new(move |window, app| {
                    let _ = w_tpl.update(app, |view, cx| {
                        view.close_backstage(window, cx);
                        view.trigger_save_as_template(window, cx);
                    });
                }),
                on_new_window: Rc::new(move |window, app| {
                    let _ = w_win.update(app, |view, cx| {
                        view.close_backstage(window, cx);
                        view.trigger_host_action(HostRequestedAction::NewWindow, window, cx);
                    });
                }),
                on_about: Rc::new(move |window, app| {
                    let _ = w_abt.update(app, |view, cx| {
                        view.close_backstage(window, cx);
                        view.open_dialog_for_kind(ActiveDialog::About, window, cx);
                    });
                }),
                on_open_recent: Rc::new(move |path, window, app| {
                    let _ = w_rec.update(app, |view, cx| {
                        view.open_recent_path(path, window, cx);
                    });
                }),
                on_new_from_template_path: Rc::new(move |path, window, app| {
                    let _ = w_tpl_path.update(app, |view, cx| {
                        view.new_from_template_path(path, window, cx);
                    });
                }),
                on_set_templates_preview_size: Rc::new(move |size, _, app| {
                    let _ = w_tpl_size.update(app, |view, cx| {
                        view.set_templates_preview_size(size, cx);
                    });
                }),
                on_toggle_templates_collapsed: Rc::new(move |_, app| {
                    let _ = w_tpl_collapse.update(app, |view, cx| {
                        view.toggle_templates_section_collapsed(cx);
                    });
                }),
                on_toggle_recent_collapsed: Rc::new(move |_, app| {
                    let _ = w_rec_collapse.update(app, |view, cx| {
                        view.toggle_recent_section_collapsed(cx);
                    });
                }),
                on_edition_action: Rc::new(move |action_id, window, app| {
                    let _ = w_edition_bs.update(app, |view, cx| {
                        view.open_edition_action(&action_id, window, cx);
                    });
                }),
                help_registry: help_reg.as_ref(),
            },
            cx,
        )
    }

    fn build_start_screen_element(
        &self,
        chrome_tokens: ChromeUiTokens,
        dispatch_slot: SlotDispatcher,
        weak: &gpui_kit::WeakEntity<Self>,
        search_input: &Entity<InputState>,
        cx: &App,
    ) -> AnyElement {
        let template_cards = self.build_backstage_template_cards();
        let recent_previews = self.build_start_screen_recent_previews();
        let model = build_start_screen_model_with_previews(
            &self.state.settings.recent_files,
            &self.state.settings.pinned_recent_files,
            &recent_previews,
            &template_cards,
            self.state.session.sandbox(),
            &self.state.chrome.start_screen.search_query,
        );
        let w_new = weak.clone();
        let w_open = weak.clone();
        let w_tpl = weak.clone();
        let w_doc_lib = weak.clone();
        let w_settings = weak.clone();
        let w_save_settings = weak.clone();
        let w_cat = weak.clone();
        let w_startup = weak.clone();
        let w_rec = weak.clone();
        let w_pin = weak.clone();
        let w_rem = weak.clone();
        let w_tpl_path = weak.clone();
        let w_close = weak.clone();

        let w_qat_toggle = weak.clone();
        let w_qat_reset = weak.clone();
        let w_classic_tb = weak.clone();
        let w_feat_settings = weak.clone();
        let w_wizard = weak.clone();
        let w_rec_size = weak.clone();
        let w_tpl_size = weak.clone();
        let w_rec_collapse = weak.clone();
        let w_tpl_collapse = weak.clone();
        let w_lang = weak.clone();
        render_start_screen(
            &StartScreenProps {
                state: &self.state,
                model: &model,
                template_language: self.gallery_language(),
                on_template_language: Rc::new(move |tag, _, app| {
                    let _ = w_lang.update(app, |view, cx| {
                        view.home_template_language = Some(tag);
                        cx.notify();
                    });
                }),
                search_input,
                tokens: chrome_tokens,
                on_new_blank: Rc::new(move |window, app| {
                    let _ = w_new.update(app, |view, cx| {
                        view.trigger_new_blank(window, cx);
                    });
                }),
                on_open_document: Rc::new(move |window, app| {
                    let _ = w_open.update(app, |view, cx| {
                        view.trigger_host_action(HostRequestedAction::OpenFile, window, cx);
                    });
                }),
                on_new_from_template: Rc::new(move |window, app| {
                    let _ = w_tpl.update(app, |view, cx| {
                        view.trigger_host_action(HostRequestedAction::NewFromTemplate, window, cx);
                    });
                }),
                on_open_settings: Rc::new(move |_, app| {
                    let _ = w_settings.update(app, |view, cx| {
                        let next = if view.state.chrome.start_screen.selected_category
                            == StartScreenCategory::Settings
                        {
                            StartScreenCategory::All
                        } else {
                            StartScreenCategory::Settings
                        };
                        view.state.chrome.start_screen.selected_category = next;
                        cx.notify();
                    });
                }),
                on_open_document_library: Rc::new(move |window, app| {
                    let _ = w_doc_lib.update(app, |view, cx| {
                        view.open_document_library(window, cx);
                    });
                }),
                on_save_settings: Rc::new(move |_, app| {
                    let _ = w_save_settings.update(app, |view, cx| {
                        view.save_start_screen_settings(cx);
                    });
                }),
                on_select_category: Rc::new(move |category, _, app| {
                    let _ = w_cat.update(app, |view, cx| {
                        view.state.chrome.start_screen.selected_category = category;
                        cx.notify();
                    });
                }),
                on_toggle_show_on_startup: Rc::new(move |_, app| {
                    let _ = w_startup.update(app, |view, cx| {
                        view.toggle_start_screen_on_startup(cx);
                    });
                }),
                on_open_recent: Rc::new(move |path, window, app| {
                    let _ = w_rec.update(app, |view, cx| {
                        view.open_recent_path(path, window, cx);
                    });
                }),
                on_toggle_pin_recent: Rc::new(move |path, _, app| {
                    let _ = w_pin.update(app, |view, cx| {
                        view.toggle_pin_recent_file(&path, cx);
                    });
                }),
                on_remove_recent: Rc::new(move |path, _, app| {
                    let _ = w_rem.update(app, |view, cx| {
                        view.remove_recent_file(&path, cx);
                    });
                }),
                on_new_from_template_path: Rc::new(move |path, window, app| {
                    let _ = w_tpl_path.update(app, |view, cx| {
                        view.new_from_template_path(path, window, cx);
                    });
                }),
                on_slot: dispatch_slot,
                on_toggle_qat_slot: Rc::new(move |slot_id, _, app| {
                    let _ = w_qat_toggle.update(app, |view, cx| {
                        if view.state.toggle_qat_slot(slot_id) {
                            cx.notify();
                        }
                    });
                }),
                on_reset_qat_slots: Rc::new(move |_, app| {
                    let _ = w_qat_reset.update(app, |view, cx| {
                        view.state.reset_qat_slots();
                        cx.notify();
                    });
                }),
                on_toggle_classic_toolbar: Rc::new(move |kind, _, app| {
                    let _ = w_classic_tb.update(app, |view, cx| {
                        toggle_classic_toolbar_visibility(&mut view.state, kind);
                        cx.notify();
                    });
                }),
                on_open_features_settings: Rc::new(move |window, app| {
                    let _ = w_feat_settings.update(app, |view, cx| {
                        view.dialog_host.pending_settings_tab =
                            Some(crate::ui::dialogs::shell_dialogs::SettingsTab::Features);
                        view.open_dialog_for_kind(ActiveDialog::Settings, window, cx);
                    });
                }),
                on_run_setup_wizard: Rc::new(move |window, app| {
                    let _ = w_wizard.update(app, |view, cx| {
                        view.dialog_host.onboarding = crate::ui::dialogs::onboarding_dialog::OnboardingWizardDialogState::from_visibility(
                            view.state.chrome.feature_visibility,
                            view.state.session.locale(),
                            false,
                        );
                        view.dialog_host.pending_preserve_dialog =
                            Some(ActiveDialog::OnboardingWizard);
                        view.open_dialog_for_kind(ActiveDialog::OnboardingWizard, window, cx);
                    });
                }),
                on_set_recent_preview_size: Rc::new(move |size, _, app| {
                    let _ = w_rec_size.update(app, |view, cx| {
                        view.set_recent_preview_size(size, cx);
                    });
                }),
                on_set_templates_preview_size: Rc::new(move |size, _, app| {
                    let _ = w_tpl_size.update(app, |view, cx| {
                        view.set_templates_preview_size(size, cx);
                    });
                }),
                on_toggle_recent_collapsed: Rc::new(move |_, app| {
                    let _ = w_rec_collapse.update(app, |view, cx| {
                        view.toggle_recent_section_collapsed(cx);
                    });
                }),
                on_toggle_templates_collapsed: Rc::new(move |_, app| {
                    let _ = w_tpl_collapse.update(app, |view, cx| {
                        view.toggle_templates_section_collapsed(cx);
                    });
                }),
                on_close: Rc::new(move |window, app| {
                    let _ = w_close.update(app, |view, cx| {
                        view.close_start_screen(window, cx);
                    });
                }),
            },
            cx,
        )
    }

    fn build_document_library_element(
        &self,
        chrome_tokens: ChromeUiTokens,
        layout: &Rc<LibraryLayout>,
        weak: &gpui_kit::WeakEntity<Self>,
        search_input: &Entity<InputState>,
        cx: &App,
    ) -> AnyElement {
        let w_close = weak.clone();
        let w_add = weak.clone();
        let w_refresh = weak.clone();
        let w_remove = weak.clone();
        let w_hidden = weak.clone();
        let w_lib_collapse = weak.clone();
        let w_clear = weak.clone();
        let w_scope = weak.clone();
        let w_regex = weak.clone();
        let w_click = weak.clone();
        let w_right = weak.clone();
        let w_open = weak.clone();
        let w_copy = weak.clone();
        let w_master = weak.clone();
        let w_hide = weak.clone();
        let w_show = weak.clone();
        let w_lib_size = weak.clone();
        let search_ent = search_input.clone();

        render_document_library(
            &DocumentLibraryProps {
                state: &self.state,
                layout,
                scroll: &self.library_scroll,
                search_input,
                workspace_weak: weak,
                tokens: chrome_tokens,
                callbacks: DocumentLibraryCallbacks {
                    on_close: Rc::new(move |window, app| {
                        let _ = w_close.update(app, |view, cx| {
                            view.close_document_library(window, cx);
                        });
                    }),
                    on_add_folder: Rc::new(move |window, app| {
                        let _ = w_add.update(app, |view, cx| {
                            view.pick_and_add_library_folder(window, cx);
                        });
                    }),
                    on_refresh: Rc::new(move |_, app| {
                        let _ = w_refresh.update(app, |view, cx| {
                            view.trigger_library_folder_scan(cx);
                            cx.notify();
                        });
                    }),
                    on_remove_folder: Rc::new(move |root, folder, _, app| {
                        let _ = w_remove.update(app, |view, cx| {
                            view.remove_library_folder_path(&root, &folder, cx);
                        });
                    }),
                    on_toggle_show_hidden: Rc::new(move |folder, _, app| {
                        let _ = w_hidden.update(app, |view, cx| {
                            view.toggle_library_show_hidden(&folder, cx);
                        });
                    }),
                    on_toggle_collapsed: Rc::new(move |folder, _, app| {
                        let _ = w_lib_collapse.update(app, |view, cx| {
                            view.toggle_library_section_collapsed(&folder, cx);
                        });
                    }),
                    on_clear_search: Rc::new(move |window, app| {
                        let _ = w_clear.update(app, |view, cx| {
                            search_ent.update(cx, |inp, inp_cx| {
                                inp.set_value(String::new(), window, inp_cx);
                            });
                            view.schedule_library_search(String::new(), cx);
                        });
                    }),
                    on_set_search_scope: Rc::new(move |scope, _, app| {
                        let _ = w_scope.update(app, |view, cx| {
                            if view.state.chrome.document_library.search_scope != scope {
                                view.state.chrome.document_library.search_scope = scope;
                                view.update_library_search_filter(cx);
                                cx.notify();
                            }
                        });
                    }),
                    on_toggle_regex: Rc::new(move |_, app| {
                        let _ = w_regex.update(app, |view, cx| {
                            view.state.chrome.document_library.use_regex =
                                !view.state.chrome.document_library.use_regex;
                            view.update_library_search_filter(cx);
                            cx.notify();
                        });
                    }),
                    on_card_click: Rc::new(move |path, modifiers, click_count, window, app| {
                        let _ = w_click.update(app, |view, cx| {
                            view.handle_library_card_click(
                                path,
                                modifiers,
                                click_count,
                                window,
                                cx,
                            );
                        });
                    }),
                    on_card_right_click: Rc::new(move |path, _, app| {
                        let _ = w_right.update(app, |view, cx| {
                            view.state
                                .chrome
                                .document_library
                                .prepare_context_menu_selection(&path);
                            cx.notify();
                        });
                    }),
                    on_context_open: Rc::new(move |paths, window, app| {
                        let _ = w_open.update(app, |view, cx| {
                            view.document_library_open_paths(paths, window, cx);
                        });
                    }),
                    on_context_open_as_copy: Rc::new(move |paths, window, app| {
                        let _ = w_copy.update(app, |view, cx| {
                            view.document_library_open_as_copy_paths(paths, window, cx);
                        });
                    }),
                    on_context_create_master: Rc::new(move |paths, window, app| {
                        let _ = w_master.update(app, |view, cx| {
                            view.document_library_create_master_paths(paths, window, cx);
                        });
                    }),
                    on_context_hide: Rc::new(move |paths, _, app| {
                        let _ = w_hide.update(app, |view, cx| {
                            view.document_library_hide_paths(paths, cx);
                        });
                    }),
                    on_context_show: Rc::new(move |paths, _, app| {
                        let _ = w_show.update(app, |view, cx| {
                            view.document_library_show_paths(paths, cx);
                        });
                    }),
                    on_set_preview_size: Rc::new(move |size, _, app| {
                        let _ = w_lib_size.update(app, |view, cx| {
                            view.set_document_library_preview_size(size, cx);
                        });
                    }),
                },
            },
            cx,
        )
    }

    fn run_library_transfer(&mut self, action: transfers::Action, cx: &mut Context<Self>) {
        if self.state.chrome.document_library.transferring {
            return;
        }
        self.state.chrome.document_library.transferring = true;
        self.state.chrome.last_status_banner = None;
        let sandbox = self.state.session.sandbox().clone();
        let open = self.state.session.lifecycle().source_path.clone();
        let weak = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move { transfers::perform(action, &sandbox, open.as_deref()) })
                .await;
            cx.update(|app| {
                let _ = weak.update(app, |view, cx| {
                    view.state.chrome.document_library.transferring = false;
                    if !outcome.history.is_empty() {
                        if view.library_undo.len() >= 32 {
                            view.library_undo.remove(0);
                        }
                        view.library_undo.push(outcome.history);
                    }
                    if !outcome.changes.is_empty() {
                        let settings = &mut view.state.settings;
                        transfers::update_paths(&mut settings.recent_files, &outcome.changes);
                        transfers::update_paths(
                            &mut settings.pinned_recent_files,
                            &outcome.changes,
                        );
                        transfers::update_paths(
                            &mut settings.document_library.hidden_documents,
                            &outcome.changes,
                        );
                        let _ = view.state.sync_and_persist_settings();
                    }
                    let lib = &mut view.state.chrome.document_library;
                    lib.selected_paths.clear();
                    lib.anchor_path = None;
                    view.state.chrome.last_status_banner = outcome
                        .first_error
                        .map(|error| format!("⚠ {} · {error}", outcome.failures));
                    view.trigger_library_folder_scan(cx);
                    cx.notify();
                });
            });
        })
        .detach();
        cx.notify();
    }

    fn try_handle_document_library_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.state.chrome.document_library.visible
            || self.state.chrome.active_dialog != ActiveDialog::None
        {
            return false;
        }
        let search_focused = self
            .document_library_search_input
            .as_ref()
            .is_some_and(|inp| inp.read(cx).focus_handle(cx).is_focused(window));
        if search_focused {
            return false;
        }
        let mods = event.keystroke.modifiers;
        if event.keystroke.key.eq_ignore_ascii_case("z")
            && (mods.secondary(cx) || mods.control)
            && !mods.alt
            && !mods.shift
        {
            if !self.state.chrome.document_library.transferring
                && let Some(batch) = self.library_undo.pop()
            {
                self.run_library_transfer(transfers::Action::Undo(batch), cx);
            }
            cx.stop_propagation();
            window.prevent_default();
            return true;
        }
        let is_select_all = event.keystroke.key.eq_ignore_ascii_case("a")
            && (mods.secondary(cx) || mods.control)
            && !mods.alt
            && !mods.shift;
        if is_select_all {
            let model = self.build_projected_library_model();
            self.state
                .chrome
                .document_library
                .select_all_visible(&model.visible_paths_order);
            cx.stop_propagation();
            window.prevent_default();
            cx.notify();
            return true;
        }
        if event.keystroke.key.eq_ignore_ascii_case("enter")
            && !self.state.chrome.document_library.selected_paths.is_empty()
        {
            let selected = self.state.chrome.document_library.selected_paths.clone();
            self.document_library_open_paths(selected, window, cx);
            cx.stop_propagation();
            window.prevent_default();
            return true;
        }
        false
    }

    fn prepare_and_build_side_panes(
        &mut self,
        caret_formatting: &CaretResolvedFormatting,
        chrome_tokens: ChromeUiTokens,
        dispatch_slot: SlotDispatcher,
        weak: &gpui_kit::WeakEntity<Self>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> WorkspaceSidePanes {
        let layout_opt = self.state.session.cached_layout().cloned();
        let thumb_total_pages = layout_opt.as_ref().map_or(0, |l| l.pages.len());
        let (thumb_columns, thumb_range, thumbs) =
            if self.state.chrome.is_panel_open(ActivePanel::Navigation)
                && self.nav_tab == NavigationTabKind::Pages
            {
                let (columns, range) = self.visible_thumbnail_window(thumb_total_pages, window);
                let items = self.build_thumbnail_items(layout_opt.as_deref(), range.clone());
                (columns, range, items)
            } else {
                (1, 0..0, Vec::new())
            };
        let find_entity = self.ensure_find_input(window, cx);
        let (comment_composer_entity, comment_reply_entity, comment_edit_entity) =
            self.ensure_comment_inputs(window, cx);
        let version_rename_entity = self.ensure_version_rename_input(window, cx);
        let img_inputs = self.ensure_image_pane_inputs(window, cx);
        self.consume_comment_focus_requests(window, cx);
        self.consume_version_rename_focus_request(window, cx);
        let side_pane_inputs = SidePaneRenderInputs {
            find_input: &find_entity,
            thumbs: &thumbs,
            thumb_total_pages,
            thumb_range,
            thumb_columns,
            caret_formatting,
            tokens: chrome_tokens,
            on_slot: dispatch_slot,
            comment_composer: &comment_composer_entity,
            comment_reply: &comment_reply_entity,
            comment_edit: &comment_edit_entity,
            version_rename: &version_rename_entity,
            image_width: &img_inputs.width,
            image_height: &img_inputs.height,
            image_opacity: &img_inputs.opacity,
            image_alt_text: &img_inputs.alt_text,
        };
        self.build_workspace_side_panes(&side_pane_inputs, weak, window, cx)
    }

    fn render_workspace_canvas_area(
        &mut self,
        workspace_props: Option<&DocumentWorkspaceProps>,
        overlay_args: &CanvasAreaOverlayArgs<'_>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let content = self.render_workspace_canvas_content(workspace_props, window, cx);
        let read_only_images = check_image_drop_permitted(&self.state).is_err();
        let drop_overlay = self.external_drag_active.then(|| {
            render_external_drop_overlay(self.state.session.locale(), read_only_images, cx)
        });
        let help_reg = self.help_registry_if_active();
        let mini_overlay = if self.mini_toolbar.visible {
            let w_styles = overlay_args.weak.clone();
            let live_preview_cb = Self::live_preview_dispatcher_for_weak(&overlay_args.weak);
            Some(render_floating_mini_toolbar(
                &MiniToolbarProps {
                    state: &self.state,
                    mini: &self.mini_toolbar,
                    fonts: &self.font_catalog,
                    styles: &self.style_catalog,
                    caret_formatting: overlay_args.caret_formatting,
                    reviewers: self.review_ui_cache.reviewers(),
                    author_colors: self.review_ui_cache.author_colors(),
                    tokens: overlay_args.chrome_tokens,
                    on_slot: Rc::clone(&overlay_args.dispatch_slot),
                    on_open_styles_pane: Rc::new(move |_, app| {
                        let _ = w_styles.update(app, |view, cx| view.toggle_styles_pane(cx));
                    }),
                    on_live_preview: Some(live_preview_cb),
                    on_open_color_picker: Some(Self::color_picker_dispatcher_for_weak(
                        &overlay_args.weak,
                    )),
                    help_registry: help_reg.as_ref(),
                },
                cx,
            ))
        } else {
            None
        };
        let area_bounds_cell = Rc::clone(&self.canvas_area_bounds);
        div()
            .id("workspace-canvas-drop-zone")
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .flex()
            .flex_col()
            .on_drag_move::<ExternalPaths>(cx.listener(
                |view, event: &DragMoveEvent<ExternalPaths>, _window, cx| {
                    let inside = event.bounds.contains(&event.event.position);
                    if view.external_drag_active != inside {
                        view.external_drag_active = inside;
                        cx.notify();
                    }
                },
            ))
            .on_file_drop_exit(cx.listener(|view, _event, _window, cx| {
                if view.external_drag_active {
                    view.external_drag_active = false;
                    cx.notify();
                }
            }))
            .on_drop::<ExternalPaths>(cx.listener(|view, paths: &ExternalPaths, window, cx| {
                view.external_drag_active = false;
                let drop_pos = window.mouse_position();
                view.handle_external_paths_drop(paths.paths(), drop_pos, window, cx);
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, event: &MouseDownEvent, _window, cx| {
                    if event.click_count == 2
                        && view.state.session.view_mode() != DocumentViewMode::Outline
                        && let Some((page_idx, page_pt)) =
                            view.project_drop_point_to_page(event.position, cx)
                        && let Some(hit) = view.state.session.cached_layout().and_then(|layout| {
                            hit_test_subdocument_at_page_point(layout, page_idx, page_pt)
                        })
                    {
                        let _ = launch_master_subdoc_sdi_with(
                            &mut view.state,
                            &hit.target_path,
                            spawn_sdi_window,
                        );
                        cx.notify();
                        cx.stop_propagation();
                    }
                }),
            )
            .child(content)
            .child(
                canvas(
                    move |bounds, _, _| area_bounds_cell.set(bounds),
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
            .children(mini_overlay)
            .children(drop_overlay)
            .into_any_element()
    }

    fn render_workspace_canvas_content(
        &mut self,
        workspace_props: Option<&DocumentWorkspaceProps>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.state.session.view_mode() == DocumentViewMode::Outline {
            return self.render_outline_view_area(window, cx);
        }
        let Some(props) = workspace_props else {
            return div()
                .flex_1()
                .p_4()
                .text_sm()
                .child(catalog(self.state.session.locale()).translate("desktop.layoutUnavailable"))
                .into_any_element();
        };
        if is_split_view_rendered(&self.state.session) {
            return self.render_split_document_workspace(props, window, cx);
        }
        let props_cloned = DocumentWorkspaceProps {
            geometry: props.geometry.clone(),
            canvas_view: props.canvas_view.clone(),
            ruler: props.ruler.clone(),
            drag_state: props.drag_state,
            horizontal_ruler_bounds: Rc::clone(&props.horizontal_ruler_bounds),
            vertical_ruler_bounds: Rc::clone(&props.vertical_ruler_bounds),
            active_tab_alignment: props.active_tab_alignment,
            locale: props.locale,
            read_only: props.read_only,
            show_ruler: props.show_ruler,
            active_page_index: props.active_page_index,
            pane: SplitPaneFocus::Top,
            tokens: props.tokens,
            split_bottom_geometry: None,
            split_secondary_ruler: None,
            split_secondary_page_index: props.active_page_index,
            split_secondary_show_ruler: false,
            help_registry: self.help_registry_if_active(),
        };
        render_document_workspace(props_cloned, &self.scroll_handle, cx).into_any_element()
    }

    fn project_drop_point_to_page(
        &self,
        drop_pos: Point<Pixels>,
        cx: &App,
    ) -> Option<(usize, (f64, f64))> {
        if self.state.session.view_mode() == DocumentViewMode::Outline {
            return None;
        }
        if is_split_view_rendered(&self.state.session)
            && self.split_scroll_handle.bounds().contains(&drop_pos)
        {
            return self
                .split_canvas_view
                .read(cx)
                .window_point_to_page(drop_pos);
        }
        self.canvas_view.read(cx).window_point_to_page(drop_pos)
    }

    fn handle_external_paths_drop(
        &mut self,
        paths: &[PathBuf],
        drop_pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let drop_hit = self.project_drop_point_to_page(drop_pos, cx);
        match execute_dropped_paths_on_state(&mut self.state, paths, drop_hit) {
            DroppedPathsExecOutcome::OpenDocument {
                path: doc_path,
                rejected_banner,
            } => {
                self.open_document_path(doc_path, window, cx);
                if self.state.chrome.last_status_banner.is_none() {
                    self.state.chrome.last_status_banner = rejected_banner;
                }
            }
            DroppedPathsExecOutcome::InsertedImages => {
                self.invalidate_document_caches();
                self.state.sync_chrome_from_session();
                self.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                if is_split_view_rendered(&self.state.session) {
                    self.split_canvas_view
                        .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
                }
                self.ensure_caret_visible();
                cx.notify();
            }
            DroppedPathsExecOutcome::NoOp => {
                cx.notify();
            }
        }
    }

    fn build_split_divider(
        &self,
        is_side_by_side: bool,
        tokens: DocumentSurfaceTokens,
        help_reg: Option<&HelpHitRegistry>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const SPLITTER_PX: f32 = 6.0;
        let tip = catalog(self.state.session.locale()).translate("view.splitDividerTooltip");
        let slot_id = if is_side_by_side {
            "view.splitSideBySide"
        } else {
            "view.splitView"
        };
        let mut bar = div()
            .id("split-view-divider")
            .flex_none()
            .bg(tokens.workspace_bg)
            .border_color(cx.theme().border)
            .flex()
            .items_center()
            .justify_center()
            .aria_label(tip.clone())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, event: &MouseDownEvent, window, cx| {
                    if event.click_count >= 2 {
                        view.split_drag_active = false;
                        view.activate_chrome_slot(slot_id, Some(json!(false)), window, cx);
                    } else {
                        view.split_drag_active = true;
                        cx.notify();
                    }
                }),
            );
        bar = if is_side_by_side {
            bar.h_full()
                .w(px(SPLITTER_PX))
                .cursor(CursorStyle::ResizeLeftRight)
                .border_l_1()
                .border_r_1()
                .child(
                    div()
                        .w(px(2.0))
                        .h(px(36.0))
                        .rounded_full()
                        .bg(cx.theme().muted_foreground),
                )
        } else {
            bar.w_full()
                .h(px(SPLITTER_PX))
                .cursor(CursorStyle::ResizeUpDown)
                .border_t_1()
                .border_b_1()
                .child(
                    div()
                        .w(px(36.0))
                        .h(px(2.0))
                        .rounded_full()
                        .bg(cx.theme().muted_foreground),
                )
        };
        wrap_help_target(
            bar.into_any_element(),
            help_reg,
            HelpTarget::Workspace(WorkspaceHelpRegion::SplitView),
            HELP_PRIORITY_CONTAINER,
            tip,
        )
    }

    fn render_split_document_workspace(
        &mut self,
        props: &DocumentWorkspaceProps,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const SPLITTER_PX: f32 = 6.0;
        let split_mode = rendered_split_view_mode(&self.state.session);
        let is_side_by_side = split_mode.is_side_by_side();
        let recorded = self.split_container_bounds.get().size;
        let total_axis_px = if is_side_by_side {
            let w = f32::from(recorded.width);
            if w > 1.0 {
                w
            } else {
                f32::from(window.viewport_size().width).max(320.0)
            }
        } else {
            let h = f32::from(recorded.height);
            if h > 1.0 {
                h
            } else {
                (f32::from(window.viewport_size().height) - 180.0).max(200.0)
            }
        };
        let (primary_extent, _) =
            compute_split_heights(total_axis_px, self.state.chrome.split_ratio, SPLITTER_PX);
        let help_reg = self.help_registry_if_active();
        let primary_props = DocumentWorkspaceProps {
            geometry: props.geometry.clone(),
            canvas_view: self.canvas_view.clone(),
            ruler: props.ruler.clone(),
            drag_state: props.drag_state.filter(|d| !d.pane.is_secondary()),
            horizontal_ruler_bounds: Rc::clone(&self.horizontal_ruler_bounds),
            vertical_ruler_bounds: Rc::clone(&self.vertical_ruler_bounds),
            active_tab_alignment: props.active_tab_alignment,
            locale: props.locale,
            read_only: props.read_only,
            show_ruler: props.show_ruler,
            active_page_index: props.active_page_index,
            pane: SplitPaneFocus::Top,
            tokens: props.tokens,
            split_bottom_geometry: None,
            split_secondary_ruler: None,
            split_secondary_page_index: props.active_page_index,
            split_secondary_show_ruler: false,
            help_registry: help_reg.clone(),
        };
        let secondary_props = DocumentWorkspaceProps {
            geometry: props
                .split_bottom_geometry
                .clone()
                .unwrap_or_else(|| props.geometry.clone()),
            canvas_view: self.split_canvas_view.clone(),
            ruler: if is_side_by_side {
                props.split_secondary_ruler.clone()
            } else {
                None
            },
            drag_state: if is_side_by_side {
                props.drag_state.filter(|d| d.pane.is_secondary())
            } else {
                None
            },
            horizontal_ruler_bounds: if is_side_by_side {
                Rc::clone(&self.split_horizontal_ruler_bounds)
            } else {
                Rc::clone(&props.horizontal_ruler_bounds)
            },
            vertical_ruler_bounds: if is_side_by_side {
                Rc::clone(&self.split_vertical_ruler_bounds)
            } else {
                Rc::clone(&props.vertical_ruler_bounds)
            },
            active_tab_alignment: props.active_tab_alignment,
            locale: props.locale,
            read_only: props.read_only,
            show_ruler: is_side_by_side && props.split_secondary_show_ruler,
            active_page_index: if is_side_by_side {
                props.split_secondary_page_index
            } else {
                props.active_page_index
            },
            pane: SplitPaneFocus::Bottom,
            tokens: props.tokens,
            split_bottom_geometry: None,
            split_secondary_ruler: None,
            split_secondary_page_index: props.split_secondary_page_index,
            split_secondary_show_ruler: false,
            help_registry: help_reg.clone(),
        };
        let bounds_cell = Rc::clone(&self.split_container_bounds);
        let splitter =
            self.build_split_divider(is_side_by_side, props.tokens, help_reg.as_ref(), cx);
        let bounds_recorder = div().absolute().inset_0().child(canvas(
            move |bounds, _window, _cx| {
                bounds_cell.set(bounds);
            },
            |_, (), _window, _cx| {},
        ));
        if is_side_by_side {
            return h_flex()
                .id("split-document-workspace")
                .relative()
                .flex_1()
                .w_full()
                .min_w_0()
                .min_h_0()
                .items_stretch()
                .child(bounds_recorder)
                .child(
                    div()
                        .id("split-pane-left")
                        .flex_none()
                        .h_full()
                        .w(px(primary_extent))
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .child(render_document_workspace(
                            primary_props,
                            &self.scroll_handle,
                            cx,
                        )),
                )
                .child(splitter)
                .child(
                    div()
                        .id("split-pane-right")
                        .flex_1()
                        .h_full()
                        .min_w_0()
                        .min_h_0()
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .child(render_document_workspace(
                            secondary_props,
                            &self.split_scroll_handle,
                            cx,
                        )),
                )
                .into_any_element();
        }
        v_flex()
            .id("split-document-workspace")
            .relative()
            .flex_1()
            .w_full()
            .min_w_0()
            .min_h_0()
            .child(bounds_recorder)
            .child(
                div()
                    .id("split-pane-top")
                    .flex_none()
                    .w_full()
                    .h(px(primary_extent))
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(render_document_workspace(
                        primary_props,
                        &self.scroll_handle,
                        cx,
                    )),
            )
            .child(splitter)
            .child(
                div()
                    .id("split-pane-bottom")
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(render_document_workspace(
                        secondary_props,
                        &self.split_scroll_handle,
                        cx,
                    )),
            )
            .into_any_element()
    }

    fn compose_workspace_split(
        &self,
        panes: WorkspaceSidePanes,
        canvas_area: AnyElement,
        cx: &App,
    ) -> AnyElement {
        // h_flex centers on the cross axis; the canvas column must stretch to the
        // available height so the scroll viewport is bounded and never overlaps the chrome.
        let split_bounds_cell = Rc::clone(&self.workspace_split_bounds);
        let workspace_split = h_flex()
            .flex_row_dir(cx)
            .flex_1()
            .w_full()
            .min_h_0()
            .items_stretch()
            .children(panes.left_dock)
            .children(panes.left_splitter)
            .child(canvas_area)
            .children(panes.right_splitter)
            .children(panes.right_dock);

        div()
            .id("workspace-dock-split-container")
            .relative()
            .flex_1()
            .w_full()
            .min_h_0()
            .flex()
            .flex_col()
            .child(div().absolute().inset_0().child(canvas(
                move |bounds, _window, _cx| {
                    split_bounds_cell.set(bounds);
                },
                |_, (), _window, _cx| {},
            )))
            .child(workspace_split)
            .children(panes.detached)
            .into_any_element()
    }
}

/// Result of executing externally dropped OS paths against a [`DocumentWindowState`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DroppedPathsExecOutcome {
    NoOp,
    InsertedImages,
    OpenDocument {
        path: PathBuf,
        rejected_banner: Option<String>,
    },
}

fn check_image_drop_permitted(state: &DocumentWindowState) -> Result<(), String> {
    if is_canvas_read_only(&state.session) || state.session.view_mode() == DocumentViewMode::Outline
    {
        return Err(catalog(state.session.locale()).translate("canvas.dropImageReadOnly"));
    }
    if let Ok(cmd_id) = CommandId::new("image.insert") {
        let can = state.session.can_execute(&cmd_id);
        if !can.enabled {
            return Err(if can.reason.is_empty() {
                catalog(state.session.locale()).translate("canvas.dropImageReadOnly")
            } else {
                can.reason
            });
        }
    }
    Ok(())
}

fn insert_dropped_images(
    state: &mut DocumentWindowState,
    images: &[PathBuf],
) -> (bool, Option<String>) {
    let mut inserted_any = false;
    let mut insert_error: Option<String> = None;
    for img_path in images {
        match execute_insert_image(state, img_path) {
            Ok(()) => inserted_any = true,
            Err(err) => {
                insert_error = Some(err.to_string());
                break;
            }
        }
    }
    (inserted_any, insert_error)
}

/// Validates and executes externally dropped OS `paths` against `state` without discarding
/// unsaved edits or performing partial mutations on rejected files.
pub fn execute_dropped_paths_on_state(
    state: &mut DocumentWindowState,
    paths: &[PathBuf],
    drop_page_hit: Option<(usize, (f64, f64))>,
) -> DroppedPathsExecOutcome {
    let plan = classify_dropped_paths(paths, state.session.sandbox());
    let rejected_banner = (!plan.rejected.is_empty())
        .then(|| format_rejected_drops_banner(&plan.rejected, state.session.locale()));

    if let Some(doc_path) = plan.documents.into_iter().next() {
        state.chrome.last_status_banner = rejected_banner.clone();
        return DroppedPathsExecOutcome::OpenDocument {
            path: doc_path,
            rejected_banner,
        };
    }
    if plan.images.is_empty() {
        if let Some(msg) = rejected_banner {
            state.chrome.last_status_banner = Some(msg);
        }
        return DroppedPathsExecOutcome::NoOp;
    }
    if let Err(reason) = check_image_drop_permitted(state) {
        state.chrome.last_status_banner = Some(reason);
        return DroppedPathsExecOutcome::NoOp;
    }

    let prev_selection = state.session.selection().clone();
    if let Some((page_idx, page_pt)) = drop_page_hit {
        let _ = hit_test_and_select_at_page_point(&mut state.session, page_idx, page_pt, false);
        if let Err(reason) = check_image_drop_permitted(state) {
            let _ = state.session.set_selection(prev_selection);
            state.chrome.last_status_banner = Some(reason);
            return DroppedPathsExecOutcome::NoOp;
        }
    }

    let (inserted_any, insert_error) = insert_dropped_images(state, &plan.images);
    if !inserted_any {
        let _ = state.session.set_selection(prev_selection);
    }
    state.chrome.last_status_banner = insert_error.or(rejected_banner);
    if inserted_any {
        DroppedPathsExecOutcome::InsertedImages
    } else {
        DroppedPathsExecOutcome::NoOp
    }
}

fn render_external_drop_overlay(locale: Locale, read_only_images: bool, cx: &App) -> AnyElement {
    let cat = catalog(locale);
    let title = cat.translate("canvas.dropFilesTitle");
    let subtitle = if read_only_images {
        cat.translate("canvas.dropFilesReadOnly")
    } else {
        cat.translate("canvas.dropFilesSubtitle")
    };
    let mut backdrop = cx.theme().accent;
    backdrop.a = 0.12;
    let mut card_bg = cx.theme().background;
    card_bg.a = 0.94;

    div()
        .id("workspace-external-drop-overlay")
        .absolute()
        .inset_0()
        .bg(backdrop)
        .border_2()
        .border_color(cx.theme().primary)
        .flex()
        .items_center()
        .justify_center()
        .p_6()
        .child(
            v_flex()
                .items_center()
                .gap_2()
                .px_6()
                .py_4()
                .rounded_lg()
                .bg(card_bg)
                .border_1()
                .border_color(cx.theme().primary)
                .shadow_md()
                .child(
                    lucide_15_icon(IconName::FilePlus)
                        .size(px(28.0))
                        .text_color(cx.theme().primary),
                )
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().foreground)
                        .child(title),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(subtitle),
                ),
        )
        .into_any_element()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommentInputRole {
    Composer,
    Reply,
    Edit,
}

struct WorkspaceSidePanes {
    left_dock: Option<AnyElement>,
    left_splitter: Option<AnyElement>,
    right_splitter: Option<AnyElement>,
    right_dock: Option<AnyElement>,
    detached: Option<AnyElement>,
}

struct SidePaneRenderInputs<'a> {
    find_input: &'a Entity<InputState>,
    thumbs: &'a [PageThumbnailItem],
    thumb_total_pages: usize,
    thumb_range: Range<usize>,
    thumb_columns: usize,
    caret_formatting: &'a CaretResolvedFormatting,
    tokens: ChromeUiTokens,
    on_slot: SlotDispatcher,
    comment_composer: &'a Entity<InputState>,
    comment_reply: &'a Entity<InputState>,
    comment_edit: &'a Entity<InputState>,
    version_rename: &'a Entity<InputState>,
    image_width: &'a Entity<InputState>,
    image_height: &'a Entity<InputState>,
    image_opacity: &'a Entity<InputState>,
    image_alt_text: &'a Entity<InputState>,
}

impl AppWorkspaceView {
    fn prune_stale_inline_comment_ids(&mut self) {
        let threads = self.review_ui_cache.comment_threads();
        if let Some(ref reply_cid) = self.active_reply_comment_id
            && !threads.iter().any(|t| t.root.id == *reply_cid)
        {
            self.active_reply_comment_id = None;
        }
        if let Some(ref edit_cid) = self.editing_comment_id
            && !threads
                .iter()
                .any(|t| t.root.id == *edit_cid || t.replies.iter().any(|r| r.id == *edit_cid))
        {
            self.editing_comment_id = None;
        }
    }

    fn execute_pane_command(
        &mut self,
        cmd_str: &'static str,
        params: serde_json::Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(cmd_id) = CommandId::new(cmd_str) else {
            return;
        };
        if let Ok(outcome) = self
            .state
            .session
            .execute_command(CommandRequest::new(cmd_id, params))
        {
            self.state.sync_chrome_from_session();
            if outcome.changed {
                self.invalidate_document_caches();
            }
            if matches!(cmd_str, "style.selectAllInstances" | "section.applyPreset") {
                self.scroll_to_caret_after_navigation();
                self.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
            }
            cx.notify();
        }
    }

    fn build_workspace_side_panes(
        &self,
        inputs: &SidePaneRenderInputs<'_>,
        weak: &gpui_kit::WeakEntity<Self>,
        window: &Window,
        cx: &App,
    ) -> WorkspaceSidePanes {
        let on_close = Self::make_pane_close_cb(weak);
        let comments_props = self.build_comments_pane_props(inputs, Rc::clone(&on_close), weak);
        let reviewing_props = self.build_reviewing_pane_props(inputs, Rc::clone(&on_close), weak);
        let version_props = self.build_version_pane_props(inputs, Rc::clone(&on_close), weak);
        let image_props = self.build_image_pane_props(inputs, Rc::clone(&on_close), weak);
        let table_props = self.build_table_pane_props(inputs, Rc::clone(&on_close), weak);
        let w_nav_tab = weak.clone();
        let w_jump_h = weak.clone();
        let w_jump_p = weak.clone();
        let w_jump_obj = weak.clone();
        let w_toggle_obj = weak.clone();
        let w_jump_f = weak.clone();
        let w_f_prev = weak.clone();
        let w_f_next = weak.clone();
        let w_case = weak.clone();
        let w_word = weak.clone();
        let w_mode = weak.clone();
        let w_regex_help = weak.clone();
        let w_comments = weak.clone();
        let w_imp = weak.clone();
        let w_clr = weak.clone();
        let w_pane_cmd = weak.clone();
        let w_st_filter = weak.clone();
        let w_st_hier = weak.clone();

        let help_reg = self.help_registry_if_active();
        let side_props = SidePaneProps {
            state: &self.state,
            nav_tab: self.nav_tab,
            nav_outline: &self.nav_outline,
            object_nav: &self.object_navigator,
            collapsed_object_kinds: &self.collapsed_object_kinds,
            thumbnails: PageThumbnailViewport {
                total_pages: inputs.thumb_total_pages,
                visible_range: inputs.thumb_range.clone(),
                columns: inputs.thumb_columns,
                tile_width_px: THUMBNAIL_TILE_WIDTH_PX,
                item_height_px: THUMBNAIL_ITEM_HEIGHT_PX,
                column_gap_px: THUMBNAIL_COL_GAP_PX,
                row_gap_px: THUMBNAIL_ROW_GAP_PX,
                items: inputs.thumbs,
                scroll_handle: &self.thumb_scroll_handle,
            },
            find_input: inputs.find_input,
            find_matches: &self.find_matches,
            active_find_index: self.active_find_index,
            find_match_case: self.find_match_case,
            find_whole_word: self.find_whole_word,
            find_match_mode: self.find_match_mode,
            find_search_comments: self.find_search_comments,
            find_error: self.find_error.as_deref(),
            styles: &self.style_catalog,
            styles_filter: self.styles_pane_filter,
            styles_hierarchical: self.styles_pane_hierarchical,
            caret_formatting: inputs.caret_formatting,
            inspector: &self.inspector_summary,
            tokens: inputs.tokens,
            comments_pane: &comments_props,
            reviewing_pane: &reviewing_props,
            version_pane: &version_props,
            image_pane: &image_props,
            table_pane: &table_props,
            on_slot: Rc::clone(&inputs.on_slot),
            on_pane_command: Rc::new(move |cmd_str, params, window, app| {
                let _ = w_pane_cmd.update(app, |view, cx| {
                    view.execute_pane_command(cmd_str, params, window, cx);
                });
            }),
            on_select_styles_filter: Rc::new(move |filter, _, app| {
                let _ = w_st_filter.update(app, |view, cx| {
                    view.styles_pane_filter = filter;
                    cx.notify();
                });
            }),
            on_toggle_styles_hierarchical: Rc::new(move |_, app| {
                let _ = w_st_hier.update(app, |view, cx| {
                    view.styles_pane_hierarchical = !view.styles_pane_hierarchical;
                    cx.notify();
                });
            }),
            on_close,
            on_select_nav_tab: Rc::new(move |tab, _, app| {
                let _ = w_nav_tab.update(app, |view, cx| {
                    view.nav_tab = tab;
                    cx.notify();
                });
            }),
            on_jump_heading: Rc::new(move |pid, window, app| {
                let _ = w_jump_h.update(app, |view, cx| {
                    view.jump_to_heading_id(pid, window, cx);
                });
            }),
            on_jump_page: Rc::new(move |pidx, window, app| {
                let _ = w_jump_p.update(app, |view, cx| {
                    view.jump_to_page_index(pidx, window, cx);
                });
            }),
            on_jump_object: Rc::new(move |item, window, app| {
                let _ = w_jump_obj.update(app, |view, cx| {
                    view.jump_to_object_item(item.clone(), window, cx);
                });
            }),
            on_toggle_object_category: Rc::new(move |kind, _, app| {
                let _ = w_toggle_obj.update(app, |view, cx| {
                    if !view.collapsed_object_kinds.remove(&kind) {
                        view.collapsed_object_kinds.insert(kind);
                    }
                    cx.notify();
                });
            }),
            on_jump_find_match: Rc::new(move |fidx, _, app| {
                let _ = w_jump_f.update(app, |view, cx| {
                    view.jump_to_find_index(fidx, cx);
                });
            }),
            on_find_prev: Rc::new(move |_, app| {
                let _ = w_f_prev.update(app, |view, cx| view.step_find_match(-1, cx));
            }),
            on_find_next: Rc::new(move |_, app| {
                let _ = w_f_next.update(app, |view, cx| view.step_find_match(1, cx));
            }),
            on_toggle_match_case: Rc::new(move |_, app| {
                let _ = w_case.update(app, |view, cx| {
                    view.find_match_case = !view.find_match_case;
                    view.find_key = None;
                    cx.notify();
                });
            }),
            on_toggle_whole_word: Rc::new(move |_, app| {
                let _ = w_word.update(app, |view, cx| {
                    view.find_whole_word = !view.find_whole_word;
                    view.find_key = None;
                    cx.notify();
                });
            }),
            on_select_find_match_mode: Rc::new(move |mode, _, app| {
                let _ = w_mode.update(app, |view, cx| {
                    view.find_match_mode = mode;
                    view.find_key = None;
                    cx.notify();
                });
            }),
            on_open_regex_help: Rc::new(move |window, app| {
                let _ = w_regex_help.update(app, |view, cx| {
                    view.open_regex_help_window(
                        regex_help::RegexHelpContext::QuickFind,
                        window,
                        cx,
                    );
                });
            }),
            on_toggle_find_search_comments: Rc::new(move |_, app| {
                let _ = w_comments.update(app, |view, cx| {
                    view.find_search_comments = !view.find_search_comments;
                    view.find_key = None;
                    cx.notify();
                });
            }),
            on_import_styles: Rc::new(move |window, app| {
                let _ = w_imp.update(app, |view, cx| {
                    view.trigger_import_styles_dialog(window, cx);
                });
            }),
            on_clear_direct_formatting: Rc::new(move |window, app| {
                let _ = w_clr.update(app, |view, cx| {
                    view.activate_chrome_slot("text.clearFormatting", None, window, cx);
                });
            }),
            on_live_preview: Some(Self::live_preview_dispatcher_for_weak(weak)),
            help_registry: help_reg.as_ref(),
        };

        let actions = Self::build_pane_slot_actions(weak);
        let viewport_size = self.current_workspace_split_size(Some(window));
        let is_rtl = LayoutDirection::global(cx).is_rtl();
        let layout = &self.state.chrome.pane_layout;
        let (left_w_px, right_w_px) = layout.effective_widths(viewport_size.0);

        let left_dock = render_docked_pane(
            &DockPaneFrameProps {
                panel: layout.left,
                dock: PaneDockSide::Left,
                width_px: left_w_px,
                is_rtl,
                focus_handle: Some(&self.left_pane_focus_handle),
                pane_props: &side_props,
                actions: &actions,
            },
            cx,
        );
        let right_dock = render_docked_pane(
            &DockPaneFrameProps {
                panel: layout.right,
                dock: PaneDockSide::Right,
                width_px: right_w_px,
                is_rtl,
                focus_handle: Some(&self.right_pane_focus_handle),
                pane_props: &side_props,
                actions: &actions,
            },
            cx,
        );
        let left_splitter = left_dock
            .as_ref()
            .map(|_| self.build_dock_splitter_elem(PaneDockSide::Left, inputs.tokens, weak, cx));
        let right_splitter = right_dock
            .as_ref()
            .map(|_| self.build_dock_splitter_elem(PaneDockSide::Right, inputs.tokens, weak, cx));
        let detached = layout.detached.and_then(|det| {
            render_detached_pane(
                &DetachedPaneProps {
                    detached: det,
                    viewport_size,
                    is_rtl,
                    pane_props: &side_props,
                    actions: &actions,
                },
                cx,
            )
        });

        WorkspaceSidePanes {
            left_dock,
            left_splitter,
            right_splitter,
            right_dock,
            detached,
        }
    }

    fn build_dock_splitter_elem(
        &self,
        dock: PaneDockSide,
        tokens: ChromeUiTokens,
        weak: &gpui_kit::WeakEntity<Self>,
        cx: &App,
    ) -> AnyElement {
        let w_drag = weak.clone();
        let w_reset = weak.clone();
        let tooltip = catalog(self.state.session.locale()).translate("paneDock.splitterTooltip");
        render_dock_splitter(
            DockSplitterProps {
                dock,
                border_color: tokens.ribbon_border,
                hover_color: cx.theme().primary,
                tooltip,
                on_drag_start: Rc::new(move |dock, pointer_x, window, app| {
                    let _ = w_drag.update(app, |view, cx| {
                        view.start_dock_resize_drag(dock, pointer_x, window);
                        cx.notify();
                    });
                }),
                on_reset: Rc::new(move |dock, _, app| {
                    let _ = w_reset.update(app, |view, cx| {
                        view.reset_workspace_dock_width(dock, cx);
                    });
                }),
            },
            cx,
        )
    }

    fn build_pane_slot_actions(weak: &gpui_kit::WeakEntity<Self>) -> PaneSlotActionCallbacks {
        let w_dock = weak.clone();
        let w_detach = weak.clone();
        let w_redock = weak.clone();
        let w_close_dock = weak.clone();
        let w_close_det = weak.clone();
        let w_drag = weak.clone();
        let w_resize = weak.clone();
        PaneSlotActionCallbacks {
            on_dock_at: Rc::new(move |panel, target, _, app| {
                let _ = w_dock.update(app, |view, cx| {
                    view.move_workspace_panel_to_dock(panel, target, cx);
                });
            }),
            on_detach: Rc::new(move |dock, window, app| {
                let _ = w_detach.update(app, |view, cx| {
                    view.detach_workspace_dock(dock, window, cx);
                });
            }),
            on_redock: Rc::new(move |_, app| {
                let _ = w_redock.update(app, |view, cx| {
                    view.redock_workspace_detached(cx);
                });
            }),
            on_close_dock: Rc::new(move |dock, _, app| {
                let _ = w_close_dock.update(app, |view, cx| {
                    view.close_workspace_dock(dock, cx);
                });
            }),
            on_close_detached: Rc::new(move |_, app| {
                let _ = w_close_det.update(app, |view, cx| {
                    view.close_workspace_detached(cx);
                });
            }),
            on_start_detached_drag: Rc::new(move |pos, _, app| {
                let _ = w_drag.update(app, |view, cx| {
                    view.start_detached_pane_drag(DetachedDragKind::Move, pos, cx);
                });
            }),
            on_start_detached_resize: Rc::new(move |pos, _, app| {
                let _ = w_resize.update(app, |view, cx| {
                    view.start_detached_pane_drag(DetachedDragKind::Resize, pos, cx);
                });
            }),
        }
    }

    fn make_pane_close_cb(
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> crate::ui::slot_widgets::CustomUiDispatcher {
        let w_close = weak.clone();
        Rc::new(move |_, app| {
            let _ = w_close.update(app, |view, cx| {
                let was_version = view.state.chrome.is_panel_open(ActivePanel::VersionHistory);
                view.state.set_active_panel(ActivePanel::None);
                view.reconcile_pane_ephemeral_ui_state(was_version);
                let _ = view.state.sync_and_persist_settings();
                cx.notify();
            });
        })
    }

    fn build_comments_pane_props<'a>(
        &'a self,
        inputs: &'a SidePaneRenderInputs<'a>,
        on_close: crate::ui::slot_widgets::CustomUiDispatcher,
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> CommentsPaneProps<'a> {
        let w_create = weak.clone();
        let w_start_reply = weak.clone();
        let w_submit_reply = weak.clone();
        let w_start_edit = weak.clone();
        let w_submit_edit = weak.clone();
        let w_cancel = weak.clone();
        let w_resolve = weak.clone();
        let w_delete = weak.clone();
        let w_jump = weak.clone();

        CommentsPaneProps {
            state: &self.state,
            model: self.review_ui_cache.comments_model(),
            composer_input: inputs.comment_composer,
            reply_input: inputs.comment_reply,
            edit_input: inputs.comment_edit,
            active_reply_comment_id: self.active_reply_comment_id.as_deref(),
            editing_comment_id: self.editing_comment_id.as_deref(),
            tokens: inputs.tokens,
            on_slot: Rc::clone(&inputs.on_slot),
            on_close,
            on_create_comment: Rc::new(move |_, text, window, app| {
                let _ = w_create.update(app, |view, cx| {
                    view.submit_new_comment_from_pane(text, window, cx);
                });
            }),
            on_start_reply: Rc::new(move |cid, window, app| {
                let _ = w_start_reply.update(app, |view, cx| {
                    view.start_reply_from_pane(cid, window, cx);
                });
            }),
            on_submit_reply: Rc::new(move |pid, text, window, app| {
                if let Some(parent_id) = pid {
                    let _ = w_submit_reply.update(app, |view, cx| {
                        view.submit_reply_from_pane(parent_id, text, window, cx);
                    });
                }
            }),
            on_start_edit: Rc::new(move |cid, window, app| {
                let _ = w_start_edit.update(app, |view, cx| {
                    view.start_edit_from_pane(cid, window, cx);
                });
            }),
            on_submit_edit: Rc::new(move |cid, text, window, app| {
                if let Some(comment_id) = cid {
                    let _ = w_submit_edit.update(app, |view, cx| {
                        view.submit_edit_from_pane(comment_id, text, window, cx);
                    });
                }
            }),
            on_cancel_inline: Rc::new(move |_, app| {
                let _ = w_cancel.update(app, |view, cx| view.cancel_inline_comment_from_pane(cx));
            }),
            on_toggle_resolve: Rc::new(move |cid, window, app| {
                let _ = w_resolve.update(app, |view, cx| {
                    view.toggle_resolve_comment_from_pane(cid, window, cx);
                });
            }),
            on_delete_comment: Rc::new(move |cid, window, app| {
                let _ = w_delete.update(app, |view, cx| {
                    view.delete_comment_from_pane(cid, window, cx);
                });
            }),
            on_jump_comment: Rc::new(move |cid, window, app| {
                let _ = w_jump.update(app, |view, cx| {
                    view.jump_to_comment_from_pane(cid, window, cx);
                });
            }),
        }
    }

    fn build_reviewing_pane_props<'a>(
        &'a self,
        inputs: &'a SidePaneRenderInputs<'a>,
        on_close: crate::ui::slot_widgets::CustomUiDispatcher,
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> ReviewingPaneProps<'a> {
        let w_jump = weak.clone();
        ReviewingPaneProps {
            state: &self.state,
            model: self.review_ui_cache.reviewing_model(),
            tokens: inputs.tokens,
            on_slot: Rc::clone(&inputs.on_slot),
            on_close,
            on_jump_change: Rc::new(move |gid, window, app| {
                let _ = w_jump.update(app, |view, cx| {
                    view.jump_to_change_from_pane(gid, window, cx);
                });
            }),
        }
    }

    fn build_table_pane_props<'a>(
        &'a self,
        inputs: &'a SidePaneRenderInputs<'a>,
        on_close: crate::ui::slot_widgets::CustomUiDispatcher,
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> TablePaneProps<'a> {
        let w_cmd = weak.clone();
        let w_style = weak.clone();
        let w_dlg = weak.clone();
        let border_style = if self.dialog_host.table_pane_border_style.is_empty() {
            "single"
        } else {
            self.dialog_host.table_pane_border_style.as_str()
        };
        let border_color_hex = if self.dialog_host.table_pane_border_color_hex.is_empty() {
            "000000"
        } else {
            self.dialog_host.table_pane_border_color_hex.as_str()
        };
        let cell_fill_hex = if self.dialog_host.table_pane_cell_fill_hex.is_empty() {
            "clear"
        } else {
            self.dialog_host.table_pane_cell_fill_hex.as_str()
        };
        TablePaneProps {
            locale: self.state.session.locale(),
            measurement_system: self.state.measurement_system,
            model: self.table_pane_model.as_ref(),
            border_style,
            border_color_hex,
            cell_fill_hex,
            show_advanced_tables: self
                .state
                .chrome
                .feature_visibility
                .is_enabled(FeatureGroup::AdvancedTables),
            tokens: inputs.tokens,
            on_slot: Rc::clone(&inputs.on_slot),
            on_pane_command: Rc::new(move |cmd_str, params, window, app| {
                let _ = w_cmd.update(app, |view, cx| {
                    view.execute_pane_command(cmd_str, params, window, cx);
                });
            }),
            on_open_color_picker: Some(Self::color_picker_dispatcher_for_weak(weak)),
            on_set_border_style: Rc::new(move |style, _, app| {
                let _ = w_style.update(app, |view, cx| {
                    view.dialog_host.table_pane_border_style = style;
                    cx.notify();
                });
            }),
            on_open_dialog: Rc::new(move |dlg, window, app| {
                let _ = w_dlg.update(app, |view, cx| {
                    view.open_dialog_for_kind(dlg, window, cx);
                });
            }),
            on_close,
        }
    }

    fn build_image_pane_props<'a>(
        &'a self,
        inputs: &'a SidePaneRenderInputs<'a>,
        on_close: crate::ui::slot_widgets::CustomUiDispatcher,
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> ImagePaneProps<'a> {
        let w_lock = weak.clone();
        let w_actual = weak.clone();
        let w_fit = weak.clone();
        let w_crop_toggle = weak.clone();
        let w_crop_apply = weak.clone();
        let w_crop_cancel = weak.clone();
        let w_crop_dlg = weak.clone();
        let w_crop_ratio = weak.clone();
        let w_crop_reset = weak.clone();
        let w_step_op = weak.clone();
        let w_color_mode = weak.clone();
        let w_reset_fx = weak.clone();
        let w_rot = weak.clone();
        let w_flip = weak.clone();
        let w_wrap = weak.clone();
        let w_deco = weak.clone();
        let w_replace = weak.clone();
        let w_adv = weak.clone();

        ImagePaneProps {
            locale: self.state.session.locale(),
            tokens: inputs.tokens,
            model: self.image_pane_model.as_ref(),
            width_input: inputs.image_width,
            height_input: inputs.image_height,
            opacity_input: inputs.image_opacity,
            alt_text_input: inputs.image_alt_text,
            opacity_slider: &self.image_opacity_slider,
            brightness_slider: &self.image_brightness_slider,
            contrast_slider: &self.image_contrast_slider,
            saturation_slider: &self.image_saturation_slider,
            gamma_slider: &self.image_gamma_slider,
            lock_aspect: self.image_lock_aspect,
            crop_mode: self.state.chrome.image_crop_mode,
            on_close,
            on_toggle_lock_aspect: Rc::new(move |_, app| {
                let _ = w_lock.update(app, |view, cx| {
                    view.image_lock_aspect = !view.image_lock_aspect;
                    cx.notify();
                });
            }),
            on_actual_size: Rc::new(move |_, app| {
                let _ = w_actual.update(app, |view, cx| {
                    if let Some(cmd) = view
                        .image_pane_model
                        .as_ref()
                        .and_then(ImageSidebarModel::actual_size_command)
                    {
                        view.execute_image_sidebar_commands([cmd], cx);
                    }
                });
            }),
            on_fit_to_margin: Rc::new(move |_, app| {
                let _ = w_fit.update(app, |view, cx| {
                    if let Some(cmd) = view
                        .image_pane_model
                        .as_ref()
                        .map(ImageSidebarModel::fit_to_margin_command)
                    {
                        view.execute_image_sidebar_commands([cmd], cx);
                    }
                });
            }),
            on_toggle_crop_mode: Rc::new(move |window, app| {
                let _ = w_crop_toggle.update(app, |view, cx| {
                    view.activate_chrome_slot("image.crop", None, window, cx);
                });
            }),
            on_apply_crop: Rc::new(move |window, app| {
                let _ = w_crop_apply.update(app, |view, cx| {
                    view.activate_chrome_slot("image.cropApply", None, window, cx);
                });
            }),
            on_cancel_crop: Rc::new(move |window, app| {
                let _ = w_crop_cancel.update(app, |view, cx| {
                    view.activate_chrome_slot("image.cropCancel", None, window, cx);
                });
            }),
            on_open_crop_dialog: Rc::new(move |window, app| {
                let _ = w_crop_dlg.update(app, |view, cx| {
                    view.state.chrome.image_crop_mode = false;
                    view.open_dialog_for_kind(ActiveDialog::ImageCrop, window, cx);
                });
            }),
            on_crop_aspect: Rc::new(move |rw, rh, _, app| {
                let _ = w_crop_ratio.update(app, |view, cx| {
                    if let Some(cmds) = view
                        .image_pane_model
                        .as_ref()
                        .map(|m| m.crop_aspect_commands(rw, rh))
                    {
                        view.execute_image_sidebar_commands(cmds, cx);
                    }
                });
            }),
            on_reset_crop: Rc::new(move |_, app| {
                let _ = w_crop_reset.update(app, |view, cx| {
                    if let Some(cmds) = view
                        .image_pane_model
                        .as_ref()
                        .map(ImageSidebarModel::reset_crop_commands)
                    {
                        view.execute_image_sidebar_commands(cmds, cx);
                    }
                });
            }),
            on_step_opacity: Rc::new(move |delta, _, app| {
                let _ = w_step_op.update(app, |view, cx| {
                    if let Some(cmd) = view
                        .image_pane_model
                        .as_ref()
                        .map(|m| m.opacity_command(m.opacity_pct + delta, None))
                    {
                        view.execute_image_sidebar_commands([cmd], cx);
                    }
                });
            }),
            on_select_color_mode: Rc::new(move |mode: ImageColorMode, _, app| {
                let _ = w_color_mode.update(app, |view, cx| {
                    if let Some(cmd) = view
                        .image_pane_model
                        .as_ref()
                        .map(|m| m.color_mode_command(mode))
                    {
                        view.execute_image_sidebar_commands([cmd], cx);
                    }
                });
            }),
            on_reset_effects: Rc::new(move |_, app| {
                let _ = w_reset_fx.update(app, |view, cx| {
                    if let Some(cmd) = view
                        .image_pane_model
                        .as_ref()
                        .map(ImageSidebarModel::reset_effects_command)
                    {
                        view.execute_image_sidebar_commands([cmd], cx);
                    }
                });
            }),
            on_rotate_90: Rc::new(move |clockwise, _, app| {
                let _ = w_rot.update(app, |view, cx| {
                    if let Some(cmd) = view
                        .image_pane_model
                        .as_ref()
                        .map(|m| m.rotate_90_command(clockwise))
                    {
                        view.execute_image_sidebar_commands([cmd], cx);
                    }
                });
            }),
            on_flip: Rc::new(move |horizontal, _, app| {
                let _ = w_flip.update(app, |view, cx| {
                    if let Some(cmd) = view
                        .image_pane_model
                        .as_ref()
                        .map(|m| m.flip_command(horizontal))
                    {
                        view.execute_image_sidebar_commands([cmd], cx);
                    }
                });
            }),
            on_select_wrap: Rc::new(move |style: ImageWrapStyle, _, app| {
                let _ = w_wrap.update(app, |view, cx| {
                    if let Some(cmd) = view
                        .image_pane_model
                        .as_ref()
                        .map(|m| m.wrap_command(style))
                    {
                        view.execute_image_sidebar_commands([cmd], cx);
                    }
                });
            }),
            on_toggle_decorative: Rc::new(move |decorative: bool, _, app| {
                let _ = w_deco.update(app, |view, cx| {
                    if let Some(cmd) = view
                        .image_pane_model
                        .as_ref()
                        .map(|m| m.decorative_command(decorative))
                    {
                        view.execute_image_sidebar_commands([cmd], cx);
                    }
                });
            }),
            on_replace_image: Rc::new(move |preserve_size, window, app| {
                let _ = w_replace.update(app, |view, cx| {
                    view.replace_image_preserve_size = preserve_size;
                    view.open_native_file_dialog(FileDialogKind::ReplaceImage, window, cx);
                });
            }),
            on_show_advanced: Rc::new(move |window, app| {
                let _ = w_adv.update(app, |view, cx| {
                    view.open_dialog_for_kind(ActiveDialog::ImageProperties, window, cx);
                });
            }),
        }
    }

    /// Opens an in-process untitled GPUI document window (`source_path: None`, zero temp files).
    pub fn open_untitled_package_window(
        &mut self,
        pkg: OoxmlPackage,
        display_name: String,
        initial_markup_mode: MarkupViewMode,
        cx: &mut Context<Self>,
    ) {
        let profile = self.state.profile.clone();
        let settings = self.state.settings.clone();
        let sandbox_active = self.state.sandbox_active;
        let fonts = Arc::clone(self.state.session.fonts_arc());
        let config = SessionConfig {
            document_id: None,
            font_registry: Some(fonts),
            discovery_mode: DiscoveryMode::BundledAndSystem,
            format_registry: None,
            locale: self.state.session.locale(),
            chrome_mode: self.state.session.chrome_mode(),
            view_mode: self.state.session.view_mode(),
            page_spread_mode: self.state.session.page_spread_mode(),
            hide_whitespace: self.state.session.hide_whitespace(),
            ui_theme_preference: self.state.session.ui_theme_preference(),
            dark_canvas: self.state.session.dark_canvas(),
            show_gridlines: self.state.session.show_gridlines(),
            snap_to_grid: self.state.session.snap_to_grid(),
            show_baseline_grid: self.state.session.show_baseline_grid(),
            show_boundaries: self.state.session.show_boundaries(),
            grid_config: self.state.session.grid_config(),
            zoom: self.state.session.zoom(),
            ui_scale: self.state.session.ui_scale(),
            show_style_spotlight: self.state.session.show_style_spotlight(),
            show_language_tags: self.state.session.show_language_tags(),
            ribbon_collapsed: self.state.session.ribbon_collapsed(),
            allow_autorecover: self.state.session.lifecycle().allow_autorecover,
            recovery: self.recovery_handle(),
            reference_datetime: None,
            resource_limits: *self.state.session.resource_limits(),
            sandbox: self.state.session.sandbox().clone(),
            author: self.state.session.author().clone(),
            date_override: None,
            markup_mode: initial_markup_mode,
            markup_filter: self.state.session.markup_filter().clone(),
            version_store: self.state.session.version_store().cloned(),
            sandbox_loader: Some(Arc::clone(self.state.session.sandbox_loader())),
            security_providers: Some(self.state.session.security_providers().clone()),
        };

        let mut new_session = match EditorSession::from_package(pkg, None, config) {
            Ok(session) => session,
            Err(err) => {
                self.state.chrome.last_status_banner = Some(err.to_string());
                cx.notify();
                return;
            }
        };
        new_session.lifecycle_mut().display_name = Some(display_name.clone());
        let _ = sync_profile_custom_dictionary(&profile, &mut new_session);
        let _ = sync_profile_user_dictionaries(&profile, &mut new_session);
        sync_profile_proofing_settings(&settings, &mut new_session);

        let new_state = DocumentWindowState::from_startup(
            new_session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            sandbox_active,
        );
        // Secondary windows share `RecoveryHandle` via `SessionConfig` and never own `ControlBridge`
        // or the primary `RecoveryCoordinator` (whose `Drop` shuts down the shared recovery worker).
        let new_runtime = WorkspaceRuntime {
            recovery: None,
            control: None,
        };
        let bounds = Bounds::centered(
            None,
            size(px(DEFAULT_WINDOW_WIDTH_PX), px(DEFAULT_WINDOW_HEIGHT_PX)),
            cx,
        );
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(display_name.into()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let smoke_ms = self.smoke_exit_ms;
        let weak = cx.entity().downgrade();
        // Defer secondary OS window creation so parent focus-out handlers cannot double-lease
        // `AppWorkspaceView` while `self` is still borrowed.
        cx.defer(move |app| {
            if let Err(err) = gpui_kit::open_window(options, app, move |_, cx| {
                cx.new(|cx| {
                    AppWorkspaceView::new_with_runtime(new_state, new_runtime, smoke_ms, cx)
                })
            }) {
                let _ = weak.update(app, |ws, ws_cx| {
                    ws.state.chrome.last_status_banner = Some(err.to_string());
                    ws_cx.notify();
                });
            }
        });
    }

    pub(crate) fn bump_version_history_epoch(&mut self) {
        bump_version_history_epoch_fields(
            &mut self.version_refresh_epoch,
            &mut self.version_pane_key,
        );
    }

    fn clear_version_pane_inline_state(&mut self) {
        clear_version_pane_inline_fields(
            &mut self.renaming_version_id,
            &mut self.version_focus_rename,
            &mut self.version_status_notice,
        );
    }

    fn reset_document_switch_caches(&mut self) {
        self.clear_version_pane_inline_state();
        self.bump_version_history_epoch();
        self.image_pane_key = None;
        self.image_pane_model = None;
        self.last_selected_drawing = None;
        self.panel_before_image_selection = None;
        self.table_pane_key = None;
        self.table_pane_model = None;
        self.table_caret_tracker = TableCaretPanelTracker::default();
        self.state.chrome.image_crop_mode = false;
        self.opacity_drag_history_group = None;
        self.state.chrome.outline_view.clear_collapsed();
        self.outline_editing_node_id = None;
        self.outline_inline_last_synced_revision = None;
        self.outline_focus_inline = false;
        self.outline_edit_history_group = None;
        self.invalidate_document_caches();
        self.paint_cache.clear();
        self.preview_paint_cache.clear();
        self.tile_cache.clear();
    }

    fn drain_pending_compare_into_window(&mut self, cx: &mut Context<Self>) {
        let Some(pkg) = self.state.session.take_pending_compare_package() else {
            return;
        };
        let cat = catalog(self.state.session.locale());
        let is_redline = read_tracking_settings(&pkg).track_revisions
            || RevisionInventory::scan(&pkg).is_ok_and(|inv| !inv.groups.is_empty());
        let (title, mode) = if is_redline {
            (cat.translate("compare.title"), MarkupViewMode::AllMarkup)
        } else {
            (
                cat.translate("versionHistory.restoreAsCopy"),
                MarkupViewMode::NoMarkup,
            )
        };
        self.open_untitled_package_window(pkg, title, mode, cx);
    }

    fn sync_version_history_cache(&mut self) {
        if !self.state.chrome.is_panel_open(ActivePanel::VersionHistory) {
            self.clear_version_pane_inline_state();
            return;
        }
        let doc_id = self.state.session.document_id().clone();
        let source_path = self.state.session.lifecycle().source_path.clone();
        let locale = self.state.session.locale();
        let can_save_named =
            check_session_command_enabled(&self.state.session, "version.saveNamed");
        let can_restore =
            check_session_command_enabled(&self.state.session, "version.restoreIntoCurrent");
        let key = VersionPaneKey {
            doc_id,
            source_path,
            locale,
            can_save_named,
            can_restore,
            epoch: self.version_refresh_epoch,
        };
        if self.version_pane_key.as_ref() != Some(&key) {
            self.version_pane_model = VersionHistoryPaneModel::from_session(&self.state.session);
            if let Some(control) = self.runtime.control.as_mut()
                && let Ok(doc_key) = self.state.session.version_doc_key()
            {
                let digest = crate::control_bridge::digest_version_metadata(
                    doc_key.as_str(),
                    self.version_pane_model.items.iter().map(|item| {
                        crate::control_bridge::VersionDigestFields {
                            version_id: &item.version_id,
                            byte_len: item.byte_len,
                            kind: item.kind,
                            pinned: item.pinned,
                            label: item.label.as_deref(),
                            author: &item.author,
                            created_epoch_secs: item.created_epoch_secs,
                        }
                    }),
                );
                control.record_version_digest(doc_key.as_str().to_owned(), digest);
            }
            self.version_pane_key = Some(key);
        }
        if let Some(ref ren_id) = self.renaming_version_id
            && !self
                .version_pane_model
                .items
                .iter()
                .any(|item| item.version_id == *ren_id)
        {
            self.renaming_version_id = None;
            self.version_focus_rename = false;
        }
    }

    fn ensure_version_rename_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(existing) = &self.version_rename_input {
            return existing.clone();
        }
        let placeholder =
            catalog(self.state.session.locale()).translate("versionHistory.labelPlaceholder");
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let sub = cx.subscribe_in(
            &input,
            window,
            |view, entity, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { shift: false, .. } = event
                    && let Some(version_id) = view.renaming_version_id.clone()
                {
                    let label = entity.read(cx).value().to_string();
                    view.submit_version_rename_with_label(version_id, label, window, cx);
                }
            },
        );
        self._chrome_subscriptions.push(sub);
        self.version_rename_input = Some(input.clone());
        input
    }

    fn consume_version_rename_focus_request(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.state.chrome.is_panel_open(ActivePanel::VersionHistory) {
            self.version_focus_rename = false;
            return;
        }
        if self.version_focus_rename {
            self.version_focus_rename = false;
            if let Some(ref input) = self.version_rename_input {
                input.update(cx, |state, cx| state.focus(window, cx));
            }
        }
    }

    fn build_version_pane_props<'a>(
        &'a self,
        inputs: &'a SidePaneRenderInputs<'a>,
        on_close: crate::ui::slot_widgets::CustomUiDispatcher,
        weak: &gpui_kit::WeakEntity<Self>,
    ) -> VersionHistoryPaneProps<'a> {
        let cat = catalog(self.state.session.locale());
        let w_save = weak.clone();
        let w_start_ren = weak.clone();
        let w_sub_ren = weak.clone();
        let w_can_ren = weak.clone();
        let w_pin = weak.clone();
        let w_cmp = weak.clone();
        let w_copy = weak.clone();
        let w_restore = weak.clone();
        let w_del = weak.clone();

        VersionHistoryPaneProps {
            model: &self.version_pane_model,
            catalog: cat,
            tokens: inputs.tokens,
            renaming_version_id: self.renaming_version_id.as_deref(),
            rename_input: Some(inputs.version_rename),
            status_notice: self.version_status_notice.as_deref(),
            on_save_named: Rc::new(move |window, app| {
                let _ = w_save.update(app, |view, cx| {
                    view.activate_chrome_slot("version.save_named", None, window, cx);
                });
            }),
            on_start_rename: Rc::new(move |id, window, app| {
                let _ = w_start_ren.update(app, |view, cx| {
                    view.start_version_rename_from_pane(id, window, cx);
                });
            }),
            on_submit_rename: Rc::new(move |id, window, app| {
                let _ = w_sub_ren.update(app, |view, cx| {
                    view.submit_version_rename_from_pane(id, window, cx);
                });
            }),
            on_cancel_rename: Rc::new(move |_, app| {
                let _ = w_can_ren.update(app, |view, cx| {
                    view.renaming_version_id = None;
                    view.version_focus_rename = false;
                    cx.notify();
                });
            }),
            on_toggle_pin: Rc::new(move |id, next_pinned, _, app| {
                let _ = w_pin.update(app, |view, cx| {
                    view.toggle_version_pin_from_pane(id, next_pinned, cx);
                });
            }),
            on_compare_with_current: Rc::new(move |id, _, app| {
                let _ = w_cmp.update(app, |view, cx| {
                    view.compare_version_with_current_from_pane(id, cx);
                });
            }),
            on_restore_as_copy: Rc::new(move |id, _, app| {
                let _ = w_copy.update(app, |view, cx| {
                    view.restore_version_as_copy_from_pane(id, cx);
                });
            }),
            on_restore_into_current: Rc::new(move |id, window, app| {
                let _ = w_restore.update(app, |view, cx| {
                    view.restore_version_into_current_from_pane(id, window, cx);
                });
            }),
            on_delete: Rc::new(move |id, _, app| {
                let _ = w_del.update(app, |view, cx| {
                    view.delete_version_from_pane(id, cx);
                });
            }),
            on_close,
        }
    }

    fn start_version_rename_from_pane(
        &mut self,
        version_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let initial = self
            .version_pane_model
            .items
            .iter()
            .find(|i| i.version_id == version_id)
            .and_then(|i| i.label.clone())
            .unwrap_or_default();
        self.renaming_version_id = Some(version_id);
        self.version_focus_rename = true;
        let input = self.ensure_version_rename_input(window, cx);
        input.update(cx, |state, cx| state.set_value(initial, window, cx));
        cx.notify();
    }

    fn submit_version_rename_from_pane(
        &mut self,
        version_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = self
            .version_rename_input
            .as_ref()
            .map(|e| e.read(cx).value().to_string())
            .unwrap_or_default();
        self.submit_version_rename_with_label(version_id, label, window, cx);
    }

    fn submit_version_rename_with_label(
        &mut self,
        version_id: String,
        label: String,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cat = catalog(self.state.session.locale());
        let trimmed = label.trim();
        if trimmed.is_empty()
            || label.len() > rocx_versioning::MAX_VERSION_LABEL_BYTES
            || trimmed.len() > rocx_versioning::MAX_VERSION_LABEL_BYTES
            || rocx_versioning::validate_version_label(&label).is_err()
        {
            self.state.chrome.last_status_banner =
                Some(cat.translate("versionHistory.labelInvalid"));
            cx.notify();
            return;
        }
        let Ok(cmd_id) = CommandId::new("version.rename") else {
            return;
        };
        let req = CommandRequest::new(cmd_id, json!({ "versionId": version_id, "label": trimmed }));
        match self.state.session.execute_command(req) {
            Ok(_) => {
                self.renaming_version_id = None;
                self.version_focus_rename = false;
                self.state.chrome.last_status_banner = None;
                self.bump_version_history_epoch();
            }
            Err(err) => {
                self.state.chrome.last_status_banner =
                    Some(localized_command_error(self.state.session.locale(), &err));
            }
        }
        cx.notify();
    }

    fn toggle_version_pin_from_pane(
        &mut self,
        version_id: String,
        next_pinned: bool,
        cx: &mut Context<Self>,
    ) {
        let Ok(cmd_id) = CommandId::new("version.setPinned") else {
            return;
        };
        let req = CommandRequest::new(
            cmd_id,
            json!({ "versionId": version_id, "pinned": next_pinned }),
        );
        match self.state.session.execute_command(req) {
            Ok(_) => {
                self.state.chrome.last_status_banner = None;
                self.bump_version_history_epoch();
            }
            Err(err) => {
                self.state.chrome.last_status_banner =
                    Some(localized_command_error(self.state.session.locale(), &err));
            }
        }
        cx.notify();
    }

    fn compare_version_with_current_from_pane(
        &mut self,
        version_id: String,
        cx: &mut Context<Self>,
    ) {
        let Ok(cmd_id) = CommandId::new("version.compareWithCurrent") else {
            return;
        };
        let req = CommandRequest::new(cmd_id, json!({ "versionId": version_id }));
        match self.state.session.execute_command(req) {
            Ok(out) => {
                self.state.chrome.last_status_banner = None;
                let cat = catalog(self.state.session.locale());
                if out.data.get("identical").and_then(Value::as_bool) == Some(true) {
                    let _ = self.state.session.take_pending_compare_package();
                    self.version_status_notice = Some(cat.translate("compare.identicalDocuments"));
                } else if let Some(pkg) = self.state.session.take_pending_compare_package() {
                    self.version_status_notice = None;
                    let title = format!(
                        "{} — {}",
                        cat.translate("compare.title"),
                        cat.translate("versionHistory.title")
                    );
                    self.open_untitled_package_window(pkg, title, MarkupViewMode::AllMarkup, cx);
                }
            }
            Err(err) => {
                self.state.chrome.last_status_banner =
                    Some(localized_command_error(self.state.session.locale(), &err));
            }
        }
        cx.notify();
    }

    fn restore_version_as_copy_from_pane(&mut self, version_id: String, cx: &mut Context<Self>) {
        let Ok(cmd_id) = CommandId::new("version.restoreAsCopy") else {
            return;
        };
        let req = CommandRequest::new(cmd_id, json!({ "versionId": version_id }));
        match self.state.session.execute_command(req) {
            Ok(_) => {
                self.state.chrome.last_status_banner = None;
                let cat = catalog(self.state.session.locale());
                if let Some(pkg) = self.state.session.take_pending_compare_package() {
                    self.open_untitled_package_window(
                        pkg,
                        cat.translate("versionHistory.restoreAsCopy"),
                        MarkupViewMode::NoMarkup,
                        cx,
                    );
                }
            }
            Err(err) => {
                self.state.chrome.last_status_banner =
                    Some(localized_command_error(self.state.session.locale(), &err));
            }
        }
        cx.notify();
    }

    fn restore_version_into_current_from_pane(
        &mut self,
        version_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Ok(cmd_id) = CommandId::new("version.restoreIntoCurrent") else {
            return;
        };
        let req = CommandRequest::new(cmd_id, json!({ "versionId": version_id }));
        match self.state.session.execute_command(req) {
            Ok(_) => {
                self.renaming_version_id = None;
                self.version_focus_rename = false;
                self.state.chrome.last_status_banner = None;
                self.version_status_notice = Some(
                    catalog(self.state.session.locale()).translate("versionHistory.restoredNotice"),
                );
                self.bump_version_history_epoch();
                self.invalidate_document_caches();
                self.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
            }
            Err(err) => {
                self.state.chrome.last_status_banner =
                    Some(localized_command_error(self.state.session.locale(), &err));
            }
        }
        cx.notify();
    }

    fn delete_version_from_pane(&mut self, version_id: String, cx: &mut Context<Self>) {
        let Ok(cmd_id) = CommandId::new("version.delete") else {
            return;
        };
        let req = CommandRequest::new(cmd_id, json!({ "versionId": version_id.clone() }));
        match self.state.session.execute_command(req) {
            Ok(_) => {
                if self.renaming_version_id.as_deref() == Some(version_id.as_str()) {
                    self.renaming_version_id = None;
                    self.version_focus_rename = false;
                }
                self.state.chrome.last_status_banner = None;
                self.bump_version_history_epoch();
            }
            Err(err) => {
                self.state.chrome.last_status_banner =
                    Some(localized_command_error(self.state.session.locale(), &err));
            }
        }
        cx.notify();
    }

    fn ensure_outline_inline_input(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        if let Some(existing) = &self.outline_inline_input {
            return existing.clone();
        }
        let placeholder = catalog(self.state.session.locale()).translate("outline.emptyParagraph");
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let sub = cx.subscribe_in(
            &input,
            window,
            |view, entity, event: &InputEvent, window, cx| match event {
                InputEvent::Change
                    if !view.syncing_outline_input
                        && view.state.session.view_mode() == DocumentViewMode::Outline =>
                {
                    let text = entity.read(cx).value().to_string();
                    view.apply_outline_inline_text_edit(text, cx);
                }
                InputEvent::PressEnter { shift: false, .. }
                    if view.state.session.view_mode() == DocumentViewMode::Outline =>
                {
                    view.split_outline_paragraph_on_enter(window, cx);
                }
                _ => {}
            },
        );
        self._chrome_subscriptions.push(sub);
        self.outline_inline_input = Some(input.clone());
        input
    }

    fn sync_outline_inline_input(
        &mut self,
        rows: &[crate::ui::outline_view::OutlineRow],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Option<NodeId>, Entity<InputState>) {
        let input = self.ensure_outline_inline_input(window, cx);
        let selected_id = resolve_selected_outline_row_id(&self.state.session, rows);
        let rev = self.state.session.snapshot().revision;
        let needs_sync = self.outline_editing_node_id != selected_id
            || self.outline_inline_last_synced_revision != Some(rev);

        if needs_sync {
            let text = selected_id
                .and_then(|nid| find_element_in_part(self.state.session.package().main_part(), nid))
                .filter(|elem| elem.kind == NodeKind::Paragraph)
                .map(project_final_paragraph_text)
                .unwrap_or_default();
            self.syncing_outline_input = true;
            input.update(cx, |state, cx| state.set_value(text, window, cx));
            self.syncing_outline_input = false;
            self.outline_editing_node_id = selected_id;
            self.outline_inline_last_synced_revision = Some(rev);
            self.outline_edit_history_group = None;
        }
        if self.outline_focus_inline {
            self.outline_focus_inline = false;
            input.update(cx, |state, cx| state.focus(window, cx));
        }
        (selected_id, input)
    }

    fn apply_outline_inline_text_edit(&mut self, new_text: String, cx: &mut Context<Self>) {
        let Some(para_id) = self.outline_editing_node_id else {
            return;
        };
        let Some(para) = find_element_in_part(self.state.session.package().main_part(), para_id)
        else {
            return;
        };
        if para.kind != NodeKind::Paragraph {
            return;
        }
        let old_text = project_final_paragraph_text(para);
        let (del_start, del_end, ins_text) = compute_utf16_text_diff(&old_text, &new_text);
        if del_start == del_end && ins_text.is_empty() {
            return;
        }
        let mut ops = Vec::new();
        if del_start < del_end {
            ops.push(TreeDocOp::DeleteText {
                paragraph_id: para_id,
                start: del_start,
                end: del_end,
            });
        }
        if !ins_text.is_empty() {
            ops.push(TreeDocOp::InsertText {
                paragraph_id: para_id,
                offset: del_start,
                text: ins_text.clone(),
            });
        }
        let group = *self
            .outline_edit_history_group
            .get_or_insert_with(|| HistoryGroup::fresh().0);
        let mut opts = TransactionOptions::interactive();
        opts.history_group = Some(HistoryGroup(group));
        let next_caret_utf16 =
            u32::try_from(del_start.saturating_add(ins_text.encode_utf16().count())).unwrap_or(0);
        match self
            .state
            .session
            .transact_story(StoryScope::Body, ops, opts)
        {
            Ok(_) => {
                let part_id = self.state.session.package().main_part_id().clone();
                let pos = CaretPosition {
                    part_id,
                    paragraph_id: para_id,
                    utf16_offset: next_caret_utf16,
                };
                let _ = self
                    .state
                    .session
                    .set_selection(DocumentSelection::collapsed(StoryScope::Body, pos));
                self.outline_inline_last_synced_revision =
                    Some(self.state.session.snapshot().revision);
                self.invalidate_document_caches();
            }
            Err(err) => {
                self.state.chrome.last_status_banner = Some(localized_session_command_error(
                    &self.state.session,
                    "edit",
                    &err,
                ));
                self.outline_inline_last_synced_revision = None;
            }
        }
        cx.notify();
    }

    fn split_outline_paragraph_on_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(cmd_id) = CommandId::new("edit.splitParagraph") else {
            return;
        };
        self.outline_edit_history_group = None;
        let req = CommandRequest::new(cmd_id, json!({}));
        match self.state.session.execute_command(req) {
            Ok(_) => {
                self.outline_editing_node_id = None;
                self.outline_inline_last_synced_revision = None;
                self.outline_focus_inline = true;
                self.invalidate_document_caches();
                window.refresh();
            }
            Err(err) => {
                self.state.chrome.last_status_banner = Some(localized_session_command_error(
                    &self.state.session,
                    "edit.splitParagraph",
                    &err,
                ));
            }
        }
        cx.notify();
    }

    fn select_outline_row(
        &mut self,
        node_id: NodeId,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_para_row = find_element_in_part(self.state.session.package().main_part(), node_id)
            .is_some_and(|elem| elem.kind == NodeKind::Paragraph || elem.is_wml("p"));
        let _ = select_outline_row_in_session(&mut self.state.session, node_id);
        self.outline_editing_node_id = None;
        self.outline_inline_last_synced_revision = None;
        self.outline_focus_inline = is_para_row;
        self.outline_edit_history_group = None;
        cx.notify();
    }

    fn close_outline_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let slot_id = view_mode_slot_id(self.state.chrome.previous_non_outline_view);
        self.activate_chrome_slot(slot_id, None, window, cx);
    }

    fn render_outline_view_area(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = build_outline_rows_localized(
            self.state.session.package(),
            &self.state.chrome.outline_view,
            self.state.session.locale(),
        );
        let (selected_node_id, inline_input) = self.sync_outline_inline_input(&rows, window, cx);
        let can_edit_inline = check_session_command_enabled(&self.state.session, "edit.insertText");
        let chrome_tokens = ChromeUiTokens::for_dark_mode(cx.theme().is_dark());
        let dispatch_slot = self.make_slot_dispatcher(cx);
        let weak = cx.entity().downgrade();

        let w_toggle = weak.clone();
        let w_expand = weak.clone();
        let w_collapse = weak.clone();
        let w_select = weak.clone();
        let w_level = weak.clone();
        let w_first_line = weak.clone();
        let w_fmt = weak.clone();
        let w_sub_sel = weak.clone();
        let w_sub_open = weak.clone();
        let w_close = weak;

        let help_reg = self.help_registry_if_active();
        let outline_el = render_outline_workspace(
            &OutlineWorkspaceProps {
                session: &self.state.session,
                state: &self.state.chrome.outline_view,
                rows: &rows,
                selected_node_id,
                can_edit_inline,
                inline_input: Some(&inline_input),
                tokens: chrome_tokens,
                on_slot: dispatch_slot,
                on_toggle_collapse: Rc::new(move |node_id, _, app| {
                    let _ = w_toggle.update(app, |view, cx| {
                        view.state.chrome.outline_view.toggle_collapsed(node_id);
                        cx.notify();
                    });
                }),
                on_expand_selected: Rc::new(move |_, app| {
                    let _ = w_expand.update(app, |view, cx| {
                        if let Some(id) = view.outline_editing_node_id {
                            view.state.chrome.outline_view.expand_heading(id);
                            cx.notify();
                        }
                    });
                }),
                on_collapse_selected: Rc::new(move |_, app| {
                    let _ = w_collapse.update(app, |view, cx| {
                        if let Some(id) = view.outline_editing_node_id {
                            view.state.chrome.outline_view.collapse_heading(id);
                            cx.notify();
                        }
                    });
                }),
                on_select_row: Rc::new(move |node_id, window, app| {
                    let _ = w_select.update(app, |view, cx| {
                        view.select_outline_row(node_id, window, cx);
                    });
                }),
                on_set_show_level: Rc::new(move |lvl, _, app| {
                    let _ = w_level.update(app, |view, cx| {
                        view.state.chrome.outline_view.set_show_level(lvl);
                        cx.notify();
                    });
                }),
                on_toggle_first_line_only: Rc::new(move |_, app| {
                    let _ = w_first_line.update(app, |view, cx| {
                        let flag = &mut view.state.chrome.outline_view.show_first_line_only;
                        *flag = !*flag;
                        cx.notify();
                    });
                }),
                on_toggle_text_formatting: Rc::new(move |_, app| {
                    let _ = w_fmt.update(app, |view, cx| {
                        let flag = &mut view.state.chrome.outline_view.show_text_formatting;
                        *flag = !*flag;
                        cx.notify();
                    });
                }),
                on_close_outline: Rc::new(move |window, app| {
                    let _ = w_close.update(app, |view, cx| {
                        view.close_outline_view(window, cx);
                    });
                }),
                on_select_subdoc: Rc::new(move |rel_id, multi, shift, _, app| {
                    let _ = w_sub_sel.update(app, |view, cx| {
                        let ordered: Vec<String> = if view.state.session.is_master_expanded() {
                            view.state
                                .session
                                .master_expansion_state()
                                .entries
                                .iter()
                                .map(|e| e.rel_id.clone())
                                .collect()
                        } else {
                            rocx_store::list_master_subdocs(view.state.session.package())
                                .into_iter()
                                .map(|e| e.rel_id)
                                .collect()
                        };
                        view.state
                            .chrome
                            .outline_view
                            .select_subdoc(&rel_id, multi, shift, &ordered);
                        cx.notify();
                    });
                }),
                on_open_subdoc: Rc::new(move |target_path, _, app| {
                    let _ = w_sub_open.update(app, |view, cx| {
                        let _ = launch_master_subdoc_sdi_with(
                            &mut view.state,
                            &target_path,
                            spawn_sdi_window,
                        );
                        cx.notify();
                    });
                }),
            },
            cx,
        );
        wrap_help_flex_region(
            outline_el,
            help_reg.as_ref(),
            HelpTarget::Workspace(WorkspaceHelpRegion::OutlineView),
            HELP_PRIORITY_REGION,
            catalog(self.state.session.locale()).translate("view.outline"),
        )
    }
}

fn check_session_command_enabled(session: &EditorSession, id: &'static str) -> bool {
    let Ok(cmd_id) = CommandId::new(id) else {
        return false;
    };
    session.can_execute(&cmd_id).enabled
}

fn find_cached_comment_text(threads: &[CommentThread], comment_id: &str) -> String {
    for thread in threads {
        if thread.root.id == comment_id {
            return thread.root.text.clone();
        }
        if let Some(reply) = thread.replies.iter().find(|r| r.id == comment_id) {
            return reply.text.clone();
        }
    }
    String::new()
}

pub(crate) fn resolve_document_paper_color(pkg: &OoxmlPackage) -> Rgba8 {
    let display_bg = settings_part_id(pkg)
        .and_then(|sid| pkg.part(&sid))
        .and_then(|part| {
            part.root
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("displayBackgroundShape"))
        })
        .is_some_and(|e| !matches!(e.wml_attr("val"), Some("0" | "false" | "off")));
    if !display_bg {
        return Rgba8::WHITE;
    }
    let Some(raw) = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("background"))
        .and_then(|e| e.wml_attr("color"))
    else {
        return Rgba8::WHITE;
    };
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Rgba8::WHITE;
    }
    let Ok(r) = u8::from_str_radix(&hex[0..2], 16) else {
        return Rgba8::WHITE;
    };
    let Ok(g) = u8::from_str_radix(&hex[2..4], 16) else {
        return Rgba8::WHITE;
    };
    let Ok(b) = u8::from_str_radix(&hex[4..6], 16) else {
        return Rgba8::WHITE;
    };
    Rgba8::rgb(r, g, b)
}

pub(crate) fn backstage_template_card_subtitle(path: &Path, lang_tag: &str) -> String {
    if let Some(file_name) = path.file_name().and_then(|s| s.to_str())
        && let Some(meta) = gallery_template_metadata_by_filename(lang_tag, file_name)
    {
        return format!("{} · {}", meta.category, meta.format_label);
    }
    path.display().to_string()
}

pub(crate) fn order_backstage_template_paths(templates: &[PathBuf]) -> Vec<Option<PathBuf>> {
    let mut out = Vec::new();
    let mut normal_disk: Option<PathBuf> = None;
    let mut others = Vec::new();
    for path in templates {
        let is_normal = path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("Normal.dotx"));
        if is_normal && normal_disk.is_none() {
            normal_disk = Some(path.clone());
        } else {
            others.push(path.clone());
        }
    }
    out.push(normal_disk);
    for path in others {
        if out.len() >= MAX_TEMPLATE_PREVIEWS {
            break;
        }
        out.push(Some(path));
    }
    out
}

#[cfg(test)]
pub(crate) fn canvas_paint_options(state: &DocumentWindowState) -> PaintOptions {
    canvas_paint_options_for_package(state, state.session.package())
}

pub(crate) fn canvas_paint_options_for_package(
    state: &DocumentWindowState,
    pkg: &OoxmlPackage,
) -> PaintOptions {
    let paper_color = resolve_document_paper_color(pkg);
    if state.session.view_mode() == DocumentViewMode::PrintPreview {
        let mut opts = print_preview_paint_options(paper_color);
        opts.markup_mode = state.session.markup_mode();
        opts.show_comment_highlights = state.session.markup_filter().show_comments;
        state
            .session
            .apply_sandbox_media_to_paint_options(&mut opts);
        return opts;
    }
    let grid = state.session.grid_config().sanitized();
    let show_boundaries = state.session.show_boundaries();
    let mut opts = PaintOptions {
        include_proofing_squiggles: true,
        include_selection_highlights: Vec::new(),
        paper_color,
        markup_mode: state.session.markup_mode(),
        show_comment_highlights: state.session.markup_filter().show_comments,
        show_comment_balloons: false,
        active_comment_id: state.session.active_comment_id().map(str::to_owned),
        show_formatting_marks: state.chrome.show_paragraph_marks,
        dark_canvas: state.session.dark_canvas(),
        visual_aids: rocx_paint_ir::VisualAidPaintConfig {
            show_gridlines: state.session.show_gridlines(),
            grid_spacing_pt: grid.grid_spacing_pt,
            show_baseline_grid: state.session.show_baseline_grid(),
            baseline_step_pt: grid.baseline_step_pt,
            show_text_boundaries: show_boundaries,
            show_table_boundaries: show_boundaries,
            show_break_labels: show_boundaries,
            show_style_spotlight: state.session.show_style_spotlight(),
            show_language_tags: state.session.show_language_tags(),
        },
        show_form_chrome: true,
        form_design_mode: state.session.form_design_mode(),
        focused_sdt_id: state.session.selection().selected_sdt(),
        redaction_rects: Vec::new(),
        redaction_preview_mode: false,
        predecoded_media: None,
        strict_predecoded_media: false,
    };
    state
        .session
        .apply_sandbox_media_to_paint_options(&mut opts);
    opts
}

pub(crate) fn apply_redaction_preview_to_paint_options(
    opts: &mut PaintOptions,
    state: &DocumentWindowState,
    layout: &rocx_layout::DocumentLayout,
    pkg: &OoxmlPackage,
    dialog_show_preview: bool,
) {
    let preview_active = if state.chrome.active_dialog == ActiveDialog::Redaction {
        state.chrome.show_redaction_preview && dialog_show_preview
    } else {
        state.chrome.show_redaction_preview
    };
    let marks = state.session.redaction_marks();
    if preview_active
        && !marks.is_empty()
        && state.session.view_mode() != DocumentViewMode::PrintPreview
    {
        opts.redaction_rects = canvas::resolve_redaction_preview_rects(layout, pkg, marks);
        opts.redaction_preview_mode = !opts.redaction_rects.is_empty();
    } else {
        opts.redaction_rects.clear();
        opts.redaction_preview_mode = false;
    }
}

#[derive(Debug, Clone, PartialEq)]
struct ControlPollMarker {
    revision: RevisionId,
    zoom_bits: u64,
    chrome_mode: ChromeMode,
    view_mode: DocumentViewMode,
    locale: Locale,
    direction: TextDirection,
    dirty: bool,
    requires_save_as: bool,
    format_painter_active: bool,
    has_clipboard: bool,
    is_composing: bool,
    selection: (CaretPosition, CaretPosition),
    pending_run_props: Option<Vec<OoxmlProperty>>,
    pending_run_opentype: Option<rocx_contracts::OpenTypeFeatureSettings>,
    pending_run_variations: Option<Vec<rocx_contracts::FontVariationCoord>>,
    source_path: Option<PathBuf>,
    display_name: Option<String>,
    document_id: DocumentId,
    layout_ptr: Option<usize>,
    saved_revision: RevisionId,
    main_part_ptr: usize,
    track_revisions: bool,
    markup_mode: MarkupViewMode,
    markup_filter_hash: u64,
    active_change_id: Option<RevisionChangeId>,
    active_comment_id: Option<String>,
    reviewing_pane_open: bool,
    comments_pane_open: bool,
    version_history_pane_open: bool,
    has_pending_compare: bool,
    ui_theme_preference: UiThemePreference,
    dark_canvas: bool,
    show_gridlines: bool,
    snap_to_grid: bool,
    show_baseline_grid: bool,
    show_boundaries: bool,
    grid_spacing_bits: u32,
    baseline_step_bits: u32,
    redaction_marks_len: usize,
}

impl ControlPollMarker {
    fn capture(session: &EditorSession) -> Self {
        let snap = session.snapshot();
        let ordered = session.ordered_selection();
        Self {
            revision: snap.revision,
            zoom_bits: snap.zoom.to_bits(),
            chrome_mode: snap.chrome_mode,
            view_mode: snap.view_mode,
            locale: snap.locale,
            direction: snap.direction,
            dirty: snap.dirty,
            requires_save_as: snap.requires_save_as,
            format_painter_active: snap.format_painter_active,
            has_clipboard: session.last_clipboard().is_some(),
            is_composing: snap.is_composing,
            selection: (ordered.start, ordered.end),
            pending_run_props: session.pending_run_props().map(ToOwned::to_owned),
            pending_run_opentype: session.pending_run_opentype().copied(),
            pending_run_variations: session.pending_run_variations().map(ToOwned::to_owned),
            source_path: snap.source_path,
            display_name: session.lifecycle().display_name.clone(),
            document_id: session.document_id().clone(),
            layout_ptr: session.cached_layout().map(|arc| Arc::as_ptr(arc) as usize),
            saved_revision: session.lifecycle().saved_revision,
            main_part_ptr: std::ptr::from_ref(session.package().main_part()) as usize,
            track_revisions: snap.track_revisions,
            markup_mode: snap.markup_mode,
            markup_filter_hash: session.markup_filter().fingerprint(),
            active_change_id: snap.active_change_id,
            active_comment_id: snap.active_comment_id,
            reviewing_pane_open: snap.reviewing_pane_open,
            comments_pane_open: snap.comments_pane_open,
            version_history_pane_open: snap.version_history_pane_open,
            has_pending_compare: session.pending_compare_package().is_some(),
            ui_theme_preference: session.ui_theme_preference(),
            dark_canvas: session.dark_canvas(),
            show_gridlines: session.show_gridlines(),
            snap_to_grid: session.snap_to_grid(),
            show_baseline_grid: session.show_baseline_grid(),
            show_boundaries: session.show_boundaries(),
            grid_spacing_bits: session.grid_config().grid_spacing_pt.to_bits(),
            baseline_step_bits: session.grid_config().baseline_step_pt.to_bits(),
            redaction_marks_len: session.redaction_marks().len(),
        }
    }
}

fn document_identity_changed(before: &ControlPollMarker, after: &ControlPollMarker) -> bool {
    after.revision != before.revision
        || after.view_mode != before.view_mode
        || (f64::from_bits(after.zoom_bits) - f64::from_bits(before.zoom_bits)).abs() > f64::EPSILON
        || after.source_path != before.source_path
        || after.display_name != before.display_name
        || after.document_id != before.document_id
        || after.layout_ptr != before.layout_ptr
}

fn document_replaced(before: &ControlPollMarker, after: &ControlPollMarker) -> bool {
    if after.document_id != before.document_id {
        return true;
    }
    if after.saved_revision == RevisionId(u64::MAX) {
        return false;
    }
    if after.revision < before.revision || after.saved_revision < before.saved_revision {
        return true;
    }
    !after.dirty
        && after.revision == RevisionId(0)
        && after.saved_revision == RevisionId(0)
        && after.layout_ptr.is_none()
        && after.main_part_ptr != before.main_part_ptr
}

const fn is_document_switch_file_dialog(kind: FileDialogKind) -> bool {
    matches!(kind, FileDialogKind::Open | FileDialogKind::NewFromTemplate)
}

fn bump_version_history_epoch_fields(
    version_refresh_epoch: &mut u64,
    version_pane_key: &mut Option<VersionPaneKey>,
) {
    *version_refresh_epoch = version_refresh_epoch.wrapping_add(1);
    *version_pane_key = None;
}

fn clear_version_pane_inline_fields(
    renaming_version_id: &mut Option<String>,
    version_focus_rename: &mut bool,
    version_status_notice: &mut Option<String>,
) {
    *renaming_version_id = None;
    *version_focus_rename = false;
    *version_status_notice = None;
}

fn apply_version_pane_control_effects(
    effects: ControlDrainEffects,
    version_refresh_epoch: &mut u64,
    version_pane_key: &mut Option<VersionPaneKey>,
    renaming_version_id: &mut Option<String>,
    version_focus_rename: &mut bool,
    version_status_notice: &mut Option<String>,
) {
    if effects.processed_change || effects.version_history_changed {
        bump_version_history_epoch_fields(version_refresh_epoch, version_pane_key);
    }
    if effects.processed_change && effects.document_replaced {
        clear_version_pane_inline_fields(
            renaming_version_id,
            version_focus_rename,
            version_status_notice,
        );
    }
}

fn review_state_changed(before: &ControlPollMarker, after: &ControlPollMarker) -> bool {
    after.track_revisions != before.track_revisions
        || after.markup_mode != before.markup_mode
        || after.markup_filter_hash != before.markup_filter_hash
        || after.active_change_id != before.active_change_id
        || after.active_comment_id != before.active_comment_id
        || after.reviewing_pane_open != before.reviewing_pane_open
        || after.comments_pane_open != before.comments_pane_open
        || after.version_history_pane_open != before.version_history_pane_open
        || after.has_pending_compare != before.has_pending_compare
        || after.dark_canvas != before.dark_canvas
        || after.show_gridlines != before.show_gridlines
        || after.snap_to_grid != before.snap_to_grid
        || after.show_baseline_grid != before.show_baseline_grid
        || after.show_boundaries != before.show_boundaries
        || after.grid_spacing_bits != before.grid_spacing_bits
        || after.baseline_step_bits != before.baseline_step_bits
}

fn should_invalidate_after_control_drain(
    before: &ControlPollMarker,
    session: &EditorSession,
) -> bool {
    if session.cached_layout().is_none() {
        return true;
    }
    let after = ControlPollMarker::capture(session);
    document_identity_changed(before, &after) || review_state_changed(before, &after)
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct ControlDrainEffects {
    processed_change: bool,
    clear_classic_popup: bool,
    direction_changed: bool,
    invalidate_caches: bool,
    version_history_changed: bool,
    document_replaced: bool,
}

fn drain_control_bridge_into_state(
    control: &mut ControlBridge,
    state: &mut DocumentWindowState,
) -> ControlDrainEffects {
    state.chrome.sync_from_legacy_active_panel_if_diverged();
    crate::state::sync_session_review_panes_to_docks(&mut state.session, &state.chrome.pane_layout);
    let before = ControlPollMarker::capture(&state.session);
    let before_dir = state.session.direction();
    let processed = control.drain_pending(&mut state.session);
    if processed == 0 {
        return ControlDrainEffects::default();
    }
    let after_drain = ControlPollMarker::capture(&state.session);
    let version_history_changed = control.check_version_store_changed(&state.session);
    if after_drain == before {
        return ControlDrainEffects {
            version_history_changed,
            ..ControlDrainEffects::default()
        };
    }
    state.sync_chrome_from_session();
    sync_active_panel_after_control_drain(
        &before,
        &after_drain,
        &mut state.chrome,
        &mut state.session,
    );
    let after = ControlPollMarker::capture(&state.session);
    if after.chrome_mode != before.chrome_mode || after.locale != before.locale {
        let _ = state.sync_and_persist_settings();
    }
    ControlDrainEffects {
        processed_change: true,
        clear_classic_popup: state.chrome.chrome_mode != ChromeMode::ClassicMenus,
        direction_changed: state.session.direction() != before_dir,
        invalidate_caches: should_invalidate_after_control_drain(&before, &state.session),
        version_history_changed,
        document_replaced: document_replaced(&before, &after),
    }
}

fn sync_active_panel_after_control_drain(
    before: &ControlPollMarker,
    after: &ControlPollMarker,
    chrome: &mut DesktopChromeState,
    session: &mut EditorSession,
) {
    chrome.sync_from_legacy_active_panel_if_diverged();
    let panes = [
        (
            before.comments_pane_open,
            after.comments_pane_open,
            ActivePanel::Comments,
        ),
        (
            before.reviewing_pane_open,
            after.reviewing_pane_open,
            ActivePanel::Reviewing,
        ),
        (
            before.version_history_pane_open,
            after.version_history_pane_open,
            ActivePanel::VersionHistory,
        ),
    ];
    let mut changed = false;
    for &(was_open, is_open, panel) in &panes {
        if was_open
            && !is_open
            && crate::ui::side_panes::close_panel_in_layout(&mut chrome.pane_layout, panel)
        {
            changed = true;
        }
    }
    for &(was_open, is_open, panel) in &panes {
        if !was_open && is_open && !chrome.pane_layout.contains(panel) {
            let dock = crate::ui::side_panes::default_dock_for_panel(panel);
            crate::ui::side_panes::open_panel_in_dock(&mut chrome.pane_layout, panel, dock);
            changed = true;
        }
    }
    chrome.sync_primary_active_panel();
    let matches_active = after.comments_pane_open
        == chrome.pane_layout.contains(ActivePanel::Comments)
        && after.reviewing_pane_open == chrome.pane_layout.contains(ActivePanel::Reviewing)
        && after.version_history_pane_open
            == chrome.pane_layout.contains(ActivePanel::VersionHistory);
    if changed || !matches_active {
        crate::state::sync_session_review_panes_to_docks(session, &chrome.pane_layout);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackstageFocusTarget {
    WorkspaceRoot,
    Canvas,
}

fn set_backstage_open_state(
    chrome: &mut DesktopChromeState,
    open: bool,
    backstage_templates_loaded: &mut bool,
) -> Option<BackstageFocusTarget> {
    if open {
        chrome.backstage_open = true;
        chrome.ribbon_flyout_tab = None;
        *backstage_templates_loaded = false;
        Some(BackstageFocusTarget::WorkspaceRoot)
    } else if chrome.backstage_open {
        chrome.backstage_open = false;
        Some(BackstageFocusTarget::Canvas)
    } else {
        None
    }
}

fn dismiss_start_screen_state(chrome: &mut DesktopChromeState) -> Option<BackstageFocusTarget> {
    let mut dismissed = false;
    if chrome.start_screen.visible {
        chrome.start_screen.visible = false;
        dismissed = true;
    }
    if chrome.document_library.visible {
        chrome.document_library.visible = false;
        chrome.document_library.return_to_start_screen = false;
        chrome.document_library.selected_paths.clear();
        chrome.document_library.anchor_path = None;
        dismissed = true;
    }
    dismissed.then_some(BackstageFocusTarget::Canvas)
}

pub(crate) fn save_start_screen_settings_state(
    state: &mut DocumentWindowState,
) -> Result<(), crate::profile::ProfileError> {
    let res = state.sync_and_persist_settings();
    state.chrome.start_screen.selected_category = StartScreenCategory::All;
    res
}

fn select_ribbon_tab_state(
    chrome: &mut DesktopChromeState,
    tab_id: &'static str,
    backstage_templates_loaded: &mut bool,
) -> Option<BackstageFocusTarget> {
    if tab_id == "file" {
        set_backstage_open_state(chrome, !chrome.backstage_open, backstage_templates_loaded)
    } else if chrome.ribbon_collapsed {
        if chrome.ribbon_flyout_tab == Some(tab_id) {
            chrome.ribbon_flyout_tab = None;
        } else {
            chrome.active_ribbon_tab = tab_id;
            chrome.ribbon_flyout_tab = Some(tab_id);
        }
        set_backstage_open_state(chrome, false, backstage_templates_loaded)
    } else {
        chrome.active_ribbon_tab = tab_id;
        chrome.ribbon_flyout_tab = None;
        set_backstage_open_state(chrome, false, backstage_templates_loaded)
    }
}

pub(crate) const fn view_mode_slot_id(mode: DocumentViewMode) -> &'static str {
    match mode {
        DocumentViewMode::PrintLayout => "view.printLayout",
        DocumentViewMode::WebLayout => "view.webLayout",
        DocumentViewMode::Draft => "view.draftView",
        DocumentViewMode::Outline => "view.outlineView",
        DocumentViewMode::ReadMode => "view.readMode",
        DocumentViewMode::PrintPreview => "view.printPreview",
    }
}

/// Computes non-negative `(top_height_px, bottom_height_px)` for Word-style horizontal split view.
///
/// Clamps `ratio` to `0.20..=0.80` (defaulting non-finite or non-positive values to `0.50`),
/// subtracts `divider_px.max(0.0)` safely, and guarantees `top + bottom <= total_h_px.max(0.0)`.
#[must_use]
pub fn compute_split_heights(total_h_px: f32, ratio: f32, divider_px: f32) -> (f32, f32) {
    if !total_h_px.is_finite() || total_h_px <= 0.0 {
        return (0.0, 0.0);
    }
    let safe_div = if divider_px.is_finite() && divider_px > 0.0 {
        divider_px.min(total_h_px)
    } else {
        0.0
    };
    let avail = (total_h_px - safe_div).max(0.0);
    if avail <= 0.0 {
        return (0.0, 0.0);
    }
    let safe_ratio = if ratio.is_finite() && ratio > 0.0 {
        ratio.clamp(0.20, 0.80)
    } else {
        0.50
    };
    let top = (avail * safe_ratio).floor().clamp(0.0, avail);
    let bottom = (avail - top).max(0.0);
    (top, bottom)
}

#[must_use]
pub(crate) fn compute_split_ratio_from_pointer(
    top_y_px: f32,
    total_h_px: f32,
    pointer_y_px: f32,
) -> f32 {
    if !top_y_px.is_finite()
        || !total_h_px.is_finite()
        || !pointer_y_px.is_finite()
        || total_h_px <= 1.0
    {
        return 0.50;
    }
    ((pointer_y_px - top_y_px) / total_h_px).clamp(0.20, 0.80)
}

#[must_use]
pub(crate) fn select_split_scroll_handle<'a>(
    split_active: bool,
    active_pane: SplitPaneFocus,
    top: &'a ScrollHandle,
    bottom: &'a ScrollHandle,
) -> &'a ScrollHandle {
    if split_active && active_pane == SplitPaneFocus::Bottom {
        bottom
    } else {
        top
    }
}

#[must_use]
pub(crate) const fn rendered_split_view_mode(session: &EditorSession) -> SplitViewMode {
    if matches!(
        session.view_mode(),
        DocumentViewMode::ReadMode | DocumentViewMode::PrintPreview | DocumentViewMode::Outline
    ) {
        SplitViewMode::None
    } else {
        session.split_view_mode()
    }
}

#[must_use]
pub(crate) const fn is_split_view_rendered(session: &EditorSession) -> bool {
    rendered_split_view_mode(session).is_active()
}

pub(crate) fn handle_workspace_escape_state(
    chrome: &mut DesktopChromeState,
) -> (bool, Option<BackstageFocusTarget>) {
    if !matches!(
        chrome.active_dialog,
        ActiveDialog::None
            | ActiveDialog::RecoveryPrompt
            | ActiveDialog::UnsavedChangesPrompt
            | ActiveDialog::MarkdownSaveLossPrompt
            | ActiveDialog::OdtSaveLossPrompt
            | ActiveDialog::ExportLossPrompt
    ) {
        chrome.active_dialog = ActiveDialog::None;
        return (true, None);
    }
    if chrome.backstage_open {
        chrome.backstage_open = false;
        return (true, Some(BackstageFocusTarget::Canvas));
    }
    if chrome.document_library.visible {
        chrome.document_library.visible = false;
        chrome.document_library.selected_paths.clear();
        chrome.document_library.anchor_path = None;
        if chrome.document_library.return_to_start_screen {
            chrome.document_library.return_to_start_screen = false;
            chrome.start_screen.visible = true;
            return (true, Some(BackstageFocusTarget::WorkspaceRoot));
        }
        return (true, Some(BackstageFocusTarget::Canvas));
    }
    if chrome.start_screen.visible {
        if chrome.start_screen.selected_category == StartScreenCategory::Settings {
            chrome.start_screen.selected_category = StartScreenCategory::All;
            return (true, Some(BackstageFocusTarget::WorkspaceRoot));
        }
        chrome.start_screen.visible = false;
        return (true, Some(BackstageFocusTarget::Canvas));
    }
    if chrome.ribbon_flyout_tab.take().is_some() {
        return (true, Some(BackstageFocusTarget::Canvas));
    }
    (false, None)
}

pub(crate) fn handle_workspace_escape_with_focus(
    state: &mut DocumentWindowState,
    nav_tab: &mut NavigationTabKind,
) -> (bool, Option<BackstageFocusTarget>) {
    let (handled_chrome, focus_target) = handle_workspace_escape_state(&mut state.chrome);
    if handled_chrome {
        return (true, focus_target);
    }
    if state.chrome.image_crop_mode {
        state.chrome.image_crop_mode = false;
        return (true, Some(BackstageFocusTarget::Canvas));
    }
    if state.session.format_painter().active {
        if let Ok(cmd_id) = CommandId::new("edit.formatPainterToggle") {
            let _ = state
                .session
                .execute_command(CommandRequest::new(cmd_id, serde_json::json!({})));
        } else {
            *state.session.format_painter_mut() = FormatPainterState::default();
        }
        state.sync_chrome_from_session();
        return (true, Some(BackstageFocusTarget::Canvas));
    }
    state.chrome.sync_from_legacy_active_panel_if_diverged();
    if state.chrome.is_panel_open(ActivePanel::Navigation) && *nav_tab == NavigationTabKind::Find {
        let _ = state.close_panel(ActivePanel::Navigation);
        *nav_tab = NavigationTabKind::Headings;
        return (true, Some(BackstageFocusTarget::Canvas));
    }
    if state.session.full_screen() {
        state.session.set_full_screen(false);
        state.sync_chrome_from_session();
        return (true, Some(BackstageFocusTarget::Canvas));
    }
    if state.session.view_mode() == DocumentViewMode::PrintPreview {
        let restore_mode = state.chrome.print_preview.close_target_view_mode();
        state.session.set_view_mode(restore_mode);
        state.sync_chrome_from_session();
        return (true, Some(BackstageFocusTarget::Canvas));
    }
    if state.session.view_mode() == DocumentViewMode::ReadMode {
        let restore_mode = state.chrome.pre_read_view_mode;
        state.session.set_view_mode(restore_mode);
        state.sync_chrome_from_session();
        return (true, Some(BackstageFocusTarget::Canvas));
    }
    (false, None)
}

#[cfg(test)]
pub(crate) fn handle_workspace_escape_action(
    state: &mut DocumentWindowState,
    nav_tab: &mut NavigationTabKind,
) -> bool {
    handle_workspace_escape_with_focus(state, nav_tab).0
}

pub(crate) fn classic_menu_dismiss_focus_target(
    chrome: &DesktopChromeState,
    find_has_focus: bool,
    has_window_focus: bool,
) -> Option<BackstageFocusTarget> {
    if chrome.active_dialog != ActiveDialog::None
        || chrome.backstage_open
        || find_has_focus
        || has_window_focus
    {
        return None;
    }
    if !chrome.start_screen.visible && !chrome.document_library.visible {
        Some(BackstageFocusTarget::Canvas)
    } else {
        Some(BackstageFocusTarget::WorkspaceRoot)
    }
}

pub(crate) fn should_activate_classic_f10(chrome: &DesktopChromeState) -> bool {
    chrome.chrome_mode == ChromeMode::ClassicMenus
        && !chrome.backstage_open
        && !chrome.start_screen.visible
        && !chrome.document_library.visible
        && !chrome.full_screen
        && !matches!(
            chrome.view_mode,
            DocumentViewMode::ReadMode | DocumentViewMode::PrintPreview
        )
        && chrome.active_dialog == ActiveDialog::None
}

fn single_ascii_letter(key: &str) -> Option<char> {
    let mut chars = key.trim().chars();
    let ch = chars.next()?;
    if chars.next().is_some() || !ch.is_ascii_alphabetic() {
        return None;
    }
    Some(ch.to_ascii_uppercase())
}

pub(crate) fn update_collapsed_flyout_after_keytip(
    chrome: &mut DesktopChromeState,
    keytips: &KeyTipState,
    outcome: &KeyTipStepOutcome,
) {
    if !chrome.ribbon_collapsed {
        return;
    }
    match outcome {
        KeyTipStepOutcome::SelectTab(tab_id) => {
            chrome.ribbon_flyout_tab = (*tab_id != "file").then_some(*tab_id);
        }
        KeyTipStepOutcome::Buffering | KeyTipStepOutcome::NoMatch => {}
        KeyTipStepOutcome::SteppedBack => {
            if keytips.layer == KeyTipLayer::TopBar {
                chrome.ribbon_flyout_tab = None;
            }
        }
        KeyTipStepOutcome::ActivateSlot(_) | KeyTipStepOutcome::Exited => {
            chrome.ribbon_flyout_tab = None;
        }
    }
}

pub(crate) fn resolve_root_workspace_shortcut_slot_with_keymap(
    chrome: &DesktopChromeState,
    keystroke: &gpui_kit::Keystroke,
    platform: KeyPlatform,
    custom: &rocx_commands::CustomKeymap,
) -> Option<&'static str> {
    if chrome.backstage_open
        || chrome.start_screen.visible
        || chrome.document_library.visible
        || chrome.active_dialog != ActiveDialog::None
    {
        return None;
    }
    let slot = match translate_keystroke_with_keymap(keystroke, platform, false, custom) {
        KeyDispatch::Shortcut(req) => match req.command.as_str() {
            "view.toggleFullScreen" => Some("view.fullScreen"),
            "view.printPreview" => Some("view.printPreview"),
            "view.toggleRibbonCollapsed" => Some("view.ribbonCollapsed"),
            "proof.checkDocument" => Some("tools.spelling"),
            "proof.thesaurusLookup" => Some("tools.thesaurus"),
            _ => None,
        },
        KeyDispatch::HostDialog {
            trigger: "ui.openGoTo",
            ..
        } => Some("edit.goTo"),
        KeyDispatch::HostDialog {
            trigger: "ui.openSettings",
            ..
        } => Some("app.settings"),
        _ => None,
    }?;
    chrome
        .feature_visibility
        .is_slot_visible(slot)
        .then_some(slot)
}

#[cfg(test)]
pub(crate) fn resolve_root_workspace_shortcut_slot(
    chrome: &DesktopChromeState,
    keystroke: &gpui_kit::Keystroke,
    platform: KeyPlatform,
) -> Option<&'static str> {
    resolve_root_workspace_shortcut_slot_with_keymap(
        chrome,
        keystroke,
        platform,
        &rocx_commands::CustomKeymap::default(),
    )
}

fn first_descendant_paragraph(
    root: &rocx_store::OoxmlElement,
) -> Option<&rocx_store::OoxmlElement> {
    let mut stack = vec![root];
    while let Some(elem) = stack.pop() {
        if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            return Some(elem);
        }
        for child in elem.children.iter().rev() {
            if let Some(child_elem) = child.as_element() {
                stack.push(child_elem);
            }
        }
    }
    None
}

pub(crate) fn select_outline_row_in_session(session: &mut EditorSession, node_id: NodeId) -> bool {
    let part = session.package().main_part();
    let body_idx = session.store().body().index();
    let target_para = find_element_in_part(part, node_id).and_then(|elem| {
        let para = if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            Some(elem)
        } else if elem.kind == NodeKind::Table || elem.is_wml("tbl") {
            first_descendant_paragraph(elem)
        } else if elem.kind == NodeKind::SubDoc || elem.is_wml("subDoc") {
            let mut cur = body_idx.parent_of(elem.id);
            let mut found = None;
            for _ in 0..32 {
                let Some(id) = cur else {
                    break;
                };
                if let Some(anc) = find_element_in_part(part, id)
                    && (anc.kind == NodeKind::Paragraph || anc.is_wml("p"))
                {
                    found = Some(anc);
                    break;
                }
                cur = body_idx.parent_of(id);
            }
            found
        } else {
            None
        }?;
        Some((
            para.id,
            project_final_paragraph_text(para).encode_utf16().count(),
        ))
    });
    let Some((para_id, utf16_len)) = target_para else {
        return false;
    };
    let part_id = session.package().main_part_id().clone();
    let pos = CaretPosition {
        part_id,
        paragraph_id: para_id,
        utf16_offset: u32::try_from(utf16_len).unwrap_or(0),
    };
    session
        .set_selection(DocumentSelection::collapsed(StoryScope::Body, pos))
        .is_ok()
}

pub(crate) fn can_open_import_styles_picker(state: &mut DocumentWindowState) -> bool {
    let st = HostChromeRouter::import_styles_state(&state.session);
    if !st.enabled {
        state.chrome.last_status_banner = Some(st.disabled_reason);
        return false;
    }
    true
}

pub(crate) fn should_scroll_after_navigation_slot(slot_id: &str) -> bool {
    matches!(
        slot_id,
        "comment.next"
            | "comment.prev"
            | "review.next_change"
            | "review.prev_change"
            | "review.accept_next"
            | "review.reject_next"
            | "form.nextField"
            | "form.prevField"
    )
}

pub(crate) fn apply_chrome_activation_outcome(
    state: &mut DocumentWindowState,
    slot_id: &str,
    res: &ChromeActivationResult,
) -> bool {
    match res {
        ChromeActivationResult::Executed { changed, .. } => {
            if slot_id != "form.validateAll" {
                state.chrome.last_status_banner = None;
            }
            if slot_id == "file.updateAttachedTemplate" {
                state.template_update = TemplateUpdateOutcome::NoAttachedTemplate;
                state.dismissed_banners.template_consent = true;
                return true;
            }
            *changed && state.session.cached_layout().is_none()
        }
        ChromeActivationResult::Error { message, .. } => {
            state.chrome.last_status_banner = Some(message.clone());
            false
        }
        ChromeActivationResult::Disabled {
            reason, reason_key, ..
        } => {
            let msg = if reason.is_empty() {
                catalog(state.session.locale()).translate(reason_key)
            } else {
                reason.clone()
            };
            state.chrome.last_status_banner = Some(msg);
            false
        }
        ChromeActivationResult::DialogOpened { .. }
        | ChromeActivationResult::HostViewToggled { .. } => {
            state.chrome.last_status_banner = None;
            false
        }
        ChromeActivationResult::HostActionRequested { .. } => false,
    }
}

pub(crate) fn apply_comment_slot_activation(
    state: &mut DocumentWindowState,
    slot_id: &str,
    res: &ChromeActivationResult,
    focus_comment_composer: &mut bool,
    focus_comment_thread: &mut bool,
) -> bool {
    let should_invalidate = apply_chrome_activation_outcome(state, slot_id, res);
    if slot_id == "comment.new"
        && matches!(
            res,
            ChromeActivationResult::HostViewToggled { active: true, .. }
        )
    {
        *focus_comment_composer = true;
        *focus_comment_thread = false;
    } else if !state.chrome.is_panel_open(ActivePanel::Comments) {
        *focus_comment_composer = false;
        *focus_comment_thread = false;
    }
    should_invalidate
}

#[cfg(test)]
pub(crate) fn apply_canvas_comment_shortcut(
    state: &mut DocumentWindowState,
    focus_comment_composer: &mut bool,
    focus_comment_thread: &mut bool,
) -> ChromeActivationResult {
    let mut cb = crate::chrome_router::NoopChromeCallbacks;
    let res = HostChromeRouter::activate_slot(state, "comment.new", None, &mut cb);
    let _ = apply_comment_slot_activation(
        state,
        "comment.new",
        &res,
        focus_comment_composer,
        focus_comment_thread,
    );
    res
}

pub(crate) const THUMBNAIL_ITEM_HEIGHT_PX: f32 = 184.0;
pub(crate) const THUMBNAIL_OVERSCAN_ROWS: usize = 4;
const DEFAULT_THUMBNAIL_VIEWPORT_HEIGHT_PX: f32 = 600.0;

#[must_use]
fn navigation_pane_inner_width_px(layout: &PaneDockLayout, viewport_size: (f32, f32)) -> f32 {
    let (left_w, right_w) = layout.effective_widths(viewport_size.0);
    if layout.left == ActivePanel::Navigation {
        (left_w.clamp(MIN_PANE_WIDTH_PX, MAX_PANE_WIDTH_PX) - 1.0).max(0.0)
    } else if layout.right == ActivePanel::Navigation {
        (right_w.clamp(MIN_PANE_WIDTH_PX, MAX_PANE_WIDTH_PX) - 1.0).max(0.0)
    } else if let Some(det) = layout.detached
        && det.panel == ActivePanel::Navigation
    {
        (det.bounds.clamp_to_viewport(viewport_size).width_px - 2.0).max(0.0)
    } else {
        (DEFAULT_PANE_WIDTH_PX - 1.0).max(0.0)
    }
}

#[must_use]
fn thumbnail_overscan_rows_for_columns(columns: usize) -> usize {
    THUMBNAIL_OVERSCAN_ROWS.div_ceil(columns.max(1))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ThumbnailRasterPlan {
    page_index: usize,
    list_hash: u64,
}

fn thumbnail_raster_geometry(page: &PageLayout) -> (f64, u32, u32) {
    let max_w = f64::from(THUMBNAIL_MAX_PREVIEW_WIDTH_PX);
    let max_h = f64::from(THUMBNAIL_MAX_PREVIEW_HEIGHT_PX);
    let w_pt = page.width_pt.max(1.0);
    let h_pt = page.height_pt.max(1.0);
    let scale = (max_w / w_pt).min(max_h / h_pt).clamp(0.05, 1.0);
    let width_px = (w_pt * scale).round().clamp(16.0, max_w) as u32;
    let height_px = (h_pt * scale).round().clamp(16.0, max_h) as u32;
    (scale, width_px, height_px)
}

fn plan_missing_thumbnails(
    visible_range: Range<usize>,
    page_hashes: &[u64],
    thumb_cache: &ThumbnailCache,
    show_formatting_marks: bool,
) -> Vec<ThumbnailRasterPlan> {
    let mut planned = Vec::new();
    for page_index in visible_range {
        let Some(&list_hash) = page_hashes.get(page_index) else {
            continue;
        };
        if list_hash == 0 {
            continue;
        }
        let key = ThumbnailKey::new(page_index, list_hash, show_formatting_marks);
        if thumb_cache.contains(&key) || thumb_cache.is_in_flight(&key) {
            continue;
        }
        planned.push(ThumbnailRasterPlan {
            page_index,
            list_hash,
        });
    }
    planned
}

fn build_thumbnail_items_with_hashes(
    layout: &DocumentLayout,
    visible_range: Range<usize>,
    page_hashes: &[u64],
    thumb_cache: &ThumbnailCache,
    show_formatting_marks: bool,
) -> Vec<PageThumbnailItem> {
    let clamped_start = visible_range.start.min(layout.pages.len());
    let clamped_end = visible_range.end.clamp(clamped_start, layout.pages.len());
    (clamped_start..clamped_end)
        .filter_map(|page_index| {
            let page = layout.pages.get(page_index)?;
            let (_, width_px, height_px) = thumbnail_raster_geometry(page);
            let list_hash = page_hashes.get(page_index).copied();
            let image = list_hash
                .and_then(|hash| {
                    let key = ThumbnailKey::new(page_index, hash, show_formatting_marks);
                    thumb_cache.peek_or_stale(&key)
                })
                .or_else(|| thumb_cache.peek_latest_for_page(page_index));
            Some(PageThumbnailItem {
                page_index,
                display_label: page.formatted_page_number.to_string(),
                width_px,
                height_px,
                image,
            })
        })
        .collect()
}

/// Computes a clamped scroll offset along one axis so `[item_start, item_end]` sits inside `margin`.
pub(crate) fn reveal_axis_offset(
    view_start: f64,
    view_len: f64,
    item_start: f64,
    item_end: f64,
    margin: f64,
    max_start: f64,
) -> Option<f64> {
    if view_len <= 1.0 {
        return None;
    }
    let raw_target = if item_start < view_start + margin {
        item_start - margin
    } else if item_end > view_start + view_len - margin {
        item_end + margin - view_len
    } else {
        return None;
    };
    let clamped = raw_target.clamp(0.0, max_start.max(0.0));
    ((clamped - view_start).abs() >= 0.5).then_some(clamped)
}

/// Computes the clamped vertical scroll offset for a viewport-relative `PageUp` or `PageDown` step.
pub(crate) fn page_scroll_offset(
    current: f64,
    viewport_len: f64,
    direction: PageDirection,
    max_start: f64,
) -> f64 {
    let step = (viewport_len * 0.9).max(1.0);
    let target = match direction {
        PageDirection::Down => current + step,
        PageDirection::Up => current - step,
    };
    target.clamp(0.0, max_start.max(0.0))
}

/// Requests orderly close-guard evaluation across every open desktop window before quitting.
pub fn request_close_all_windows_or_quit(cx: &mut App) {
    let windows = cx.windows();
    if windows.is_empty() {
        cx.quit();
        return;
    }
    for handle in windows {
        if let Some(ws_win) = handle.downcast::<AppWorkspaceView>() {
            let _ = ws_win.update(cx, |view, window, cx| {
                if view.state.request_window_close() {
                    window.remove_window();
                } else {
                    view.sync_active_dialog_to_window(window, cx);
                    cx.notify();
                }
            });
        } else {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{SystemTime, UNIX_EPOCH};

    use gpui_kit::RenderImage;
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::CommandId;
    use rocx_paint_ir::Rgba8;
    use rocx_paint_ir::painter::PaintOptions;
    use rocx_render::{FontRegistryGlyphProvider, TileRequest, rasterize_page_tile};
    use rocx_store::TemplateUpdateOutcome;
    use serde_json::json;

    use super::{
        BackstageFocusTarget, ControlPollMarker, PageDirection, ReviewUiCache,
        THUMBNAIL_ITEM_HEIGHT_PX, THUMBNAIL_OVERSCAN_ROWS, ThumbnailRasterPlan,
        apply_chrome_activation_outcome, build_thumbnail_items_with_hashes,
        handle_workspace_escape_state, navigation_pane_inner_width_px, page_scroll_offset,
        plan_missing_thumbnails, reveal_axis_offset, select_ribbon_tab_state,
        should_invalidate_after_control_drain, thumbnail_overscan_rows_for_columns,
    };
    use crate::chrome_router::{
        ChromeActivationResult, HostChromeRouter, NoopChromeCallbacks, localized_command_error,
    };
    use crate::profile::{DesktopSettings, ProfilePaths, ProfilePathsDesktopExt as _};
    use crate::state::{ActiveDialog, DesktopChromeState, DocumentWindowState};
    use crate::tile_cache::{
        MAX_CACHED_THUMBNAILS, PagePaintCache, ThumbnailCache, ThumbnailKey,
        rgba_tile_into_render_image, visible_thumbnail_grid_range, visible_thumbnail_range,
    };
    use crate::ui::ribbon::{
        THUMBNAIL_ROW_GAP_PX, backstage_update_template_payload, thumbnail_columns_for_width,
        virtual_thumbnail_grid_spacers, virtual_thumbnail_spacers,
    };

    #[test]
    fn control_drain_invalidates_caches_when_revision_zero_document_replaced() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rocx-ui-inv-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let doc_b = dir.join("b.docx");

        let mut writer = EditorSession::new_blank(SessionConfig::default()).unwrap();
        writer
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Opened Page B" }),
            ))
            .unwrap();
        writer
            .execute_command(CommandRequest::new(
                CommandId::new("file.saveAs").unwrap(),
                json!({ "path": doc_b.to_string_lossy(), "format": "docx" }),
            ))
            .unwrap();

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let rev_a = session.snapshot().revision;
        let layout_a = session.ensure_layout().unwrap().clone();
        let mut paint_cache = PagePaintCache::default();
        let opts = PaintOptions {
            include_proofing_squiggles: true,
            include_selection_highlights: Vec::new(),
            paper_color: Rgba8::WHITE,
            ..PaintOptions::default()
        };
        paint_cache
            .ensure_painted(rev_a, &layout_a, session.package(), session.fonts(), &opts)
            .unwrap();
        let before_hashes = paint_cache.page_hashes().to_vec();

        let before = ControlPollMarker::capture(&session);
        session
            .execute_command(CommandRequest::new(
                CommandId::new("file.open").unwrap(),
                json!({ "path": doc_b.to_string_lossy() }),
            ))
            .unwrap();
        assert_eq!(session.snapshot().revision, rev_a);
        assert!(should_invalidate_after_control_drain(&before, &session));

        paint_cache.clear();
        let rev_b = session.snapshot().revision;
        let layout_b = session.ensure_layout().unwrap().clone();
        paint_cache
            .ensure_painted(rev_b, &layout_b, session.package(), session.fonts(), &opts)
            .unwrap();
        assert_ne!(paint_cache.page_hashes(), before_hashes.as_slice());

        let before_new = ControlPollMarker::capture(&session);
        session
            .execute_command(CommandRequest::new(
                CommandId::new("file.newBlank").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert_eq!(session.snapshot().revision, rev_b);
        assert!(should_invalidate_after_control_drain(&before_new, &session));

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn make_synthetic_thumb(fill: u8) -> Arc<RenderImage> {
        let bytes = vec![fill; 16 * 16 * 4];
        let buffer = image::RgbaImage::from_raw(16, 16, bytes).expect("rgba buffer");
        Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
    }

    #[test]
    fn thumbnail_planning_and_lookup_use_paint_list_hash_and_drop_stale_images() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Thumbnail Test" }),
            ))
            .unwrap();
        let rev = session.snapshot().revision;
        let layout = session.ensure_layout().unwrap().clone();
        let mut paint_cache = PagePaintCache::default();
        let opts = PaintOptions {
            include_proofing_squiggles: true,
            include_selection_highlights: Vec::new(),
            paper_color: Rgba8::WHITE,
            ..PaintOptions::default()
        };
        paint_cache
            .ensure_painted(rev, &layout, session.package(), session.fonts(), &opts)
            .unwrap();

        let layout_hash = layout.pages[0].content_hash();
        let (page_list, list_hash) = paint_cache.page(0).expect("painted page");
        assert_ne!(
            layout_hash, list_hash,
            "PageLayout::content_hash and PageDisplayList::content_hash differ"
        );

        let mut thumb_cache = ThumbnailCache::default();
        let show_marks = false;

        // Planning schedules page 0 with `list_hash` even though `layout_hash != list_hash`.
        let plans = plan_missing_thumbnails(
            0..layout.pages.len(),
            paint_cache.page_hashes(),
            &thumb_cache,
            show_marks,
        );
        assert_eq!(
            plans,
            vec![ThumbnailRasterPlan {
                page_index: 0,
                list_hash
            }]
        );

        // Rasterize real vello_cpu thumbnail and accept under `list_hash`.
        let key = ThumbnailKey::new(0, list_hash, show_marks);
        assert!(thumb_cache.mark_in_flight(key));
        let req = TileRequest {
            scale_factor: 0.2,
            origin_px: (0, 0),
            width_px: 32,
            height_px: 44,
        };
        let rendered = rasterize_page_tile(
            &page_list,
            &req,
            &FontRegistryGlyphProvider(session.fonts()),
        )
        .expect("rasterize thumbnail");
        let img = rgba_tile_into_render_image(rendered).expect("convert thumbnail");
        assert!(thumb_cache.accept_rasterized(
            key,
            Some(Arc::clone(&img)),
            paint_cache.page_hashes(),
            show_marks,
        ));
        assert!(!thumb_cache.is_in_flight(&key));

        let items = build_thumbnail_items_with_hashes(
            &layout,
            0..layout.pages.len(),
            paint_cache.page_hashes(),
            &thumb_cache,
            show_marks,
        );
        assert_eq!(items.len(), 1);
        assert!(items[0].image.is_some());

        // Stale completion for an outdated hash is rejected cleanly.
        let stale_key = ThumbnailKey::new(0, list_hash ^ 0xFF, show_marks);
        thumb_cache.mark_in_flight(stale_key);
        assert!(!thumb_cache.accept_rasterized(
            stale_key,
            Some(make_synthetic_thumb(7)),
            paint_cache.page_hashes(),
            show_marks,
        ));
        assert!(!thumb_cache.is_in_flight(&stale_key));
        assert!(thumb_cache.take_pending_gpu_drops().is_empty());

        // Pruning drops replaced/stale images into pending GPU drops for `window.drop_image`.
        let replaced = make_synthetic_thumb(99);
        assert!(thumb_cache.accept_rasterized(
            key,
            Some(Arc::clone(&replaced)),
            paint_cache.page_hashes(),
            show_marks,
        ));
        let drops = thumb_cache.take_pending_gpu_drops();
        assert_eq!(drops.len(), 1);
        assert!(Arc::ptr_eq(&drops[0], &img));

        thumb_cache.prune_stale(&[list_hash + 1], show_marks);
        assert!(thumb_cache.is_empty());
        let pruned = thumb_cache.take_pending_gpu_drops();
        assert_eq!(pruned.len(), 1);
        assert!(Arc::ptr_eq(&pruned[0], &replaced));
    }

    #[test]
    fn thumbnail_sidebar_uncapped_virtualizes_pages_past_32_and_distinguishes_formatting_marks() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let base_layout = session.ensure_layout().unwrap().clone();
        let template_page = Arc::clone(&base_layout.pages[0]);
        let layout_200 = rocx_layout::DocumentLayout {
            pages: Arc::from(vec![template_page; 200]),
            ..base_layout.clone()
        };
        let hashes: Vec<u64> = (0..200).map(|i| 5000 + i as u64).collect();

        // Scroll to page 150 (well past the former 32-page cap).
        let scroll_y = 150.0_f32 * THUMBNAIL_ITEM_HEIGHT_PX;
        let range = visible_thumbnail_range(
            layout_200.pages.len(),
            scroll_y,
            736.0,
            THUMBNAIL_ITEM_HEIGHT_PX,
            THUMBNAIL_OVERSCAN_ROWS,
        );
        assert!(range.contains(&150));
        assert!(range.start >= 146 && range.end <= 158);

        let mut thumb_cache = ThumbnailCache::default();
        let key_150_off = ThumbnailKey::new(150, hashes[150], false);
        let key_150_on = ThumbnailKey::new(150, hashes[150], true);
        let img_off = make_synthetic_thumb(11);
        let img_on = make_synthetic_thumb(22);
        thumb_cache.insert(key_150_off, Arc::clone(&img_off));
        thumb_cache.insert(key_150_on, Arc::clone(&img_on));

        // Only missing pages inside `range` are planned for rasterization.
        let plans = plan_missing_thumbnails(range.clone(), &hashes, &thumb_cache, false);
        assert!(!plans.is_empty());
        assert!(plans.iter().all(|p| range.contains(&p.page_index)));
        assert!(!plans.iter().any(|p| p.page_index == 150));

        // Items built for `range` include page 150 with its `show_formatting_marks = false` image.
        let items_off = build_thumbnail_items_with_hashes(
            &layout_200,
            range.clone(),
            &hashes,
            &thumb_cache,
            false,
        );
        assert_eq!(items_off.len(), range.len());
        let item_150_off = items_off
            .iter()
            .find(|item| item.page_index == 150)
            .expect("page 150 item");
        assert!(Arc::ptr_eq(
            item_150_off.image.as_ref().expect("cached img off"),
            &img_off
        ));

        // Switching `show_formatting_marks = true` picks the distinct cached image.
        let items_on = build_thumbnail_items_with_hashes(
            &layout_200,
            range.clone(),
            &hashes,
            &thumb_cache,
            true,
        );
        let item_150_on = items_on
            .iter()
            .find(|item| item.page_index == 150)
            .expect("page 150 item");
        assert!(Arc::ptr_eq(
            item_150_on.image.as_ref().expect("cached img on"),
            &img_on
        ));

        // Virtual spacer geometry keeps exact total height for all 200 pages.
        let (top_px, bottom_px) = virtual_thumbnail_spacers(200, &range, THUMBNAIL_ITEM_HEIGHT_PX);
        let rendered_px = (range.len() as f32) * THUMBNAIL_ITEM_HEIGHT_PX;
        assert!((top_px + rendered_px + bottom_px - 200.0 * THUMBNAIL_ITEM_HEIGHT_PX).abs() < 0.1);
    }

    #[test]
    fn navigation_pane_inner_width_and_overscan_respect_dock_detached_and_cache_cap() {
        use rocx_contracts::PaneDockSide;

        use crate::state::ActivePanel;
        use crate::ui::side_panes::{
            DEFAULT_PANE_WIDTH_PX, DetachedPaneState, DetachedWindowBounds, PaneDockLayout,
        };

        let mut layout = PaneDockLayout::default();
        assert!(
            (navigation_pane_inner_width_px(&layout, (1400.0, 900.0))
                - (DEFAULT_PANE_WIDTH_PX - 1.0))
                .abs()
                < 0.01
        );

        layout.left = ActivePanel::Navigation;
        layout.left_width_px = 400.0;
        assert!((navigation_pane_inner_width_px(&layout, (1400.0, 900.0)) - 399.0).abs() < 0.01);
        assert_eq!(thumbnail_columns_for_width(389.0), 2);
        assert_eq!(thumbnail_columns_for_width(399.0), 3);

        // Dual-pane viewport clamping narrows Navigation dock when opposite dock also takes budget.
        layout.right = ActivePanel::Styles;
        layout.right_width_px = 520.0;
        let clamped_left = navigation_pane_inner_width_px(&layout, (1000.0, 900.0));
        assert!(clamped_left < 399.0);

        // Docked right & detached navigation widths.
        layout = PaneDockLayout {
            right: ActivePanel::Navigation,
            right_width_px: 520.0,
            ..PaneDockLayout::default()
        };
        assert!((navigation_pane_inner_width_px(&layout, (1400.0, 900.0)) - 519.0).abs() < 0.01);
        assert_eq!(thumbnail_columns_for_width(519.0), 4);

        layout = PaneDockLayout {
            detached: Some(DetachedPaneState {
                panel: ActivePanel::Navigation,
                bounds: DetachedWindowBounds::new(20.0, 20.0, 420.0, 600.0),
                previous_dock: PaneDockSide::Left,
            }),
            ..PaneDockLayout::default()
        };
        assert!((navigation_pane_inner_width_px(&layout, (1400.0, 900.0)) - 418.0).abs() < 0.01);

        // Verify overscan scaling keeps visible + overscan window <= MAX_CACHED_THUMBNAILS (64)
        // even on a 1400px tall viewport across 1..=4 columns.
        let stride = THUMBNAIL_ITEM_HEIGHT_PX + THUMBNAIL_ROW_GAP_PX;
        for cols in 1..=4 {
            let overscan = thumbnail_overscan_rows_for_columns(cols);
            let win = visible_thumbnail_grid_range(200, 1000.0, 1400.0, stride, overscan, cols);
            assert!(
                win.len() <= MAX_CACHED_THUMBNAILS,
                "cols={cols}: window len {} exceeded cache cap {MAX_CACHED_THUMBNAILS}",
                win.len()
            );
        }
    }

    #[test]
    fn thumbnail_sidebar_multi_column_virtualization_aligns_rows_and_spacers() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let base_layout = session.ensure_layout().unwrap().clone();
        let template_page = Arc::clone(&base_layout.pages[0]);
        let layout_200 = rocx_layout::DocumentLayout {
            pages: Arc::from(vec![template_page; 200]),
            ..base_layout
        };
        let hashes: Vec<u64> = (0..200).map(|i| 8000 + i as u64).collect();
        let mut thumb_cache = ThumbnailCache::default();
        thumb_cache.insert(
            ThumbnailKey::new(150, hashes[150], false),
            make_synthetic_thumb(33),
        );

        let row_stride = THUMBNAIL_ITEM_HEIGHT_PX + THUMBNAIL_ROW_GAP_PX;
        for cols in [2_usize, 3, 4] {
            let target_row = 150 / cols;
            let scroll_y = (target_row as f32) * row_stride;
            let overscan = thumbnail_overscan_rows_for_columns(cols);
            let range = visible_thumbnail_grid_range(
                layout_200.pages.len(),
                scroll_y,
                576.0,
                row_stride,
                overscan,
                cols,
            );
            assert!(range.contains(&150));
            assert_eq!(range.start % cols, 0);

            let items = build_thumbnail_items_with_hashes(
                &layout_200,
                range.clone(),
                &hashes,
                &thumb_cache,
                false,
            );
            assert_eq!(items.len(), range.len());
            assert!(
                items
                    .iter()
                    .any(|it| it.page_index == 150 && it.image.is_some())
            );

            let total_rows = layout_200.pages.len().div_ceil(cols);
            let start_row = range.start / cols;
            let end_row = range.end.div_ceil(cols);
            let (top_px, bottom_px) =
                virtual_thumbnail_grid_spacers(layout_200.pages.len(), &range, row_stride, cols);
            let rendered_px = ((end_row - start_row) as f32) * row_stride;
            assert!(
                (top_px + rendered_px + bottom_px - (total_rows as f32) * row_stride).abs() < 0.1
            );
        }
    }

    #[test]
    fn chrome_activation_updates_template_state_and_surfaces_error_and_disabled_banners() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rocx-activate-tpl-{nanos}"));
        let profile_dir = dir.join("profile");
        std::fs::create_dir_all(&profile_dir).unwrap();
        let profile = ProfilePaths::from_root(profile_dir);
        std::fs::create_dir_all(profile.templates_dir()).unwrap();

        // Write an updated .dotx template outside trusted templates_dir (PromptUserLocal).
        let outside_tpl = dir.join("Outside.dotx");
        let tpl_base = rocx_store::embedded_default_normal_dotx();
        let tpl_updated = {
            let mut tpl_store = rocx_store::TreePackageStore::new(tpl_base.clone());
            let mut custom_style = rocx_store::StyleDefinition::new(
                rocx_store::StyleKind::Paragraph,
                "CustomBannerStyle",
                "Custom Banner Style",
            );
            custom_style.based_on = Some("Normal".to_owned());
            tpl_store
                .apply_style_op(rocx_store::StyleOp::CreateStyle(custom_style))
                .unwrap();
            tpl_store.package().clone()
        };
        std::fs::write(&outside_tpl, tpl_updated.to_bytes().unwrap()).unwrap();

        // Create document attached to `outside_tpl` via `new_document_from_template`.
        let doc_pkg =
            rocx_store::new_document_from_template(&tpl_base, Some(&outside_tpl), false).unwrap();
        let session = EditorSession::from_package(doc_pkg, None, SessionConfig::default()).unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile.clone(),
            DesktopSettings::default(),
            TemplateUpdateOutcome::RequiresUserConsent {
                raw_target: outside_tpl.to_string_lossy().into_owned(),
                local_path: outside_tpl.clone(),
            },
            false,
        );

        let mut cb = NoopChromeCallbacks;

        // Without `confirm: true`, `HostChromeRouter::activate_slot` returns Error and surfaces banner.
        let unconfirmed_res = HostChromeRouter::activate_slot(
            &mut state,
            "file.updateAttachedTemplate",
            None,
            &mut cb,
        );
        assert!(matches!(
            unconfirmed_res,
            ChromeActivationResult::Error { .. }
        ));
        assert!(!apply_chrome_activation_outcome(
            &mut state,
            "file.updateAttachedTemplate",
            &unconfirmed_res
        ));
        assert!(state.chrome.last_status_banner.is_some());

        // Disabled slot surfaces localized disabled banner.
        let disabled_res =
            HostChromeRouter::activate_slot(&mut state, "table.deleteRow", None, &mut cb);
        assert!(matches!(
            disabled_res,
            ChromeActivationResult::Disabled { .. }
        ));
        apply_chrome_activation_outcome(&mut state, "table.deleteRow", &disabled_res);
        assert!(state.chrome.last_status_banner.is_some());

        // Wired design.themes slot activates cleanly.
        let theme_res = HostChromeRouter::activate_slot(
            &mut state,
            "design.themes",
            Some(json!("Facet")),
            &mut cb,
        );
        assert!(matches!(
            theme_res,
            ChromeActivationResult::Executed { changed: true, .. }
        ));

        // Backstage payload passes `confirm: true` (+ `templatesDir`), succeeds, clears consent & banner.
        let payload = backstage_update_template_payload(&profile, state.session.sandbox());
        assert_eq!(payload["confirm"], json!(true));
        let ok_res = HostChromeRouter::activate_slot(
            &mut state,
            "file.updateAttachedTemplate",
            Some(payload),
            &mut cb,
        );
        assert!(matches!(
            ok_res,
            ChromeActivationResult::Executed { changed: true, .. }
        ));
        assert!(apply_chrome_activation_outcome(
            &mut state,
            "file.updateAttachedTemplate",
            &ok_res
        ));
        assert_eq!(
            state.template_update,
            TemplateUpdateOutcome::NoAttachedTemplate
        );
        assert!(state.dismissed_banners.template_consent);
        assert!(state.chrome.last_status_banner.is_none());
        assert!(rocx_store::get_style(state.session.package(), "CustomBannerStyle").is_some());

        // F10 activates Classic menus only when no modal dialog or Backstage is open.
        state.chrome.chrome_mode = rocx_commands::ChromeMode::ClassicMenus;
        state.chrome.backstage_open = false;
        state.chrome.active_dialog = ActiveDialog::None;
        assert!(super::should_activate_classic_f10(&state.chrome));
        state.chrome.active_dialog = ActiveDialog::Print;
        assert!(!super::should_activate_classic_f10(&state.chrome));
        state.chrome.active_dialog = ActiveDialog::None;
        state.chrome.backstage_open = true;
        assert!(!super::should_activate_classic_f10(&state.chrome));

        // Disabled import stays blocked without launching file picker and records reason.
        let mut ro_pkg = state.session.package().clone();
        rocx_store::ensure_settings_part(&mut ro_pkg).unwrap();
        let prot = rocx_store::OoxmlElement {
            id: rocx_contracts::NodeId(0),
            kind: rocx_store::NodeKind::Generic,
            prefix_tag: rocx_store::PrefixTag::W,
            namespace: rocx_store::XmlNamespace::Wml,
            local_name: Arc::from("documentProtection"),
            meta: None,
            attributes: Box::new([
                rocx_store::OoxmlAttribute::new(
                    rocx_store::XmlNamespace::Wml,
                    Arc::from("edit"),
                    Some(Arc::from("w")),
                    "readOnly",
                ),
                rocx_store::OoxmlAttribute::new(
                    rocx_store::XmlNamespace::Wml,
                    Arc::from("enforcement"),
                    Some(Arc::from("w")),
                    "1",
                ),
            ]),
            children: Box::new([]),
        };
        rocx_store::upsert_settings_element(&mut ro_pkg, "documentProtection", Some(prot)).unwrap();
        let ro_bytes = ro_pkg.to_bytes().unwrap();
        let (ro_reloaded, _) = rocx_store::OoxmlPackage::from_bytes(
            &ro_bytes,
            &rocx_contracts::ResourceLimits::DEFAULT,
        )
        .unwrap();
        let ro_session =
            EditorSession::from_package(ro_reloaded, None, SessionConfig::default()).unwrap();
        let mut ro_state = DocumentWindowState::from_startup(
            ro_session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        assert!(!super::can_open_import_styles_picker(&mut ro_state));
        assert!(ro_state.chrome.last_status_banner.is_some());

        for locale in rocx_i18n::Locale::ALL {
            let cat = rocx_i18n::catalog(locale);
            let msg = cat.translate("desktop.layoutUnavailable");
            assert!(cat.get("desktop.layoutUnavailable").is_some() && !msg.starts_with("??"));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn form_validate_all_slot_sets_status_banner_and_keeps_it_through_activation_outcome() {
        let dir = std::env::temp_dir().join("rocx-validate-all-banner-test");
        let _ = std::fs::remove_dir_all(&dir);
        let profile = ProfilePaths::from_root(&dir);
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.contentControl").unwrap(),
                json!({
                    "kind": "plainText",
                    "alias": "ContactEmail",
                    "required": true,
                    "validation": { "type": "email" },
                    "inline": false
                }),
            ))
            .unwrap();

        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut cb = NoopChromeCallbacks;
        let res = HostChromeRouter::activate_slot(&mut state, "form.validateAll", None, &mut cb);
        assert!(matches!(
            res,
            ChromeActivationResult::Executed {
                slot_id: "form.validateAll",
                changed: false
            }
        ));
        let err_banner = state
            .chrome
            .last_status_banner
            .clone()
            .expect("form.validateAll must surface error status banner");
        assert!(err_banner.contains('1') && err_banner.contains("ContactEmail"));

        let _ = super::apply_chrome_activation_outcome(&mut state, "form.validateAll", &res);
        assert_eq!(
            state.chrome.last_status_banner.as_deref(),
            Some(err_banner.as_str())
        );

        let sdt_id = rocx_store::list_document_content_controls(state.session.package())[0].sdt_id;
        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.setContentControlValue").unwrap(),
                json!({ "sdtId": sdt_id.0, "value": "alice@example.org" }),
            ))
            .unwrap();
        let ok_res = HostChromeRouter::activate_slot(&mut state, "form.validateAll", None, &mut cb);
        let ok_banner = state
            .chrome
            .last_status_banner
            .clone()
            .expect("valid form.validateAll must surface passed status banner");
        assert!(ok_banner.contains('1') && ok_banner != err_banner);
        let _ = super::apply_chrome_activation_outcome(&mut state, "form.validateAll", &ok_res);
        assert_eq!(
            state.chrome.last_status_banner.as_deref(),
            Some(ok_banner.as_str())
        );
        assert!(super::should_scroll_after_navigation_slot("form.nextField"));
        assert!(super::should_scroll_after_navigation_slot("form.prevField"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backstage_open_close_focus_transitions_focus_root_on_open_and_canvas_on_close() {
        let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
        let mut loaded = true;

        // Clicking File opens Backstage and requests root focus so Esc arrives reliably.
        let on_open = select_ribbon_tab_state(&mut chrome, "file", &mut loaded);
        assert!(chrome.backstage_open);
        assert!(!loaded);
        assert_eq!(on_open, Some(BackstageFocusTarget::WorkspaceRoot));

        // Pressing Esc closes Backstage and restores canvas focus.
        let (handled_esc, on_esc) = handle_workspace_escape_state(&mut chrome);
        assert!(handled_esc);
        assert!(!chrome.backstage_open);
        assert_eq!(on_esc, Some(BackstageFocusTarget::Canvas));

        // Re-open via File, then close by selecting another Ribbon tab -> restores canvas focus.
        let _ = select_ribbon_tab_state(&mut chrome, "file", &mut loaded);
        assert!(chrome.backstage_open);
        let on_tab_click = select_ribbon_tab_state(&mut chrome, "insert", &mut loaded);
        assert!(!chrome.backstage_open);
        assert_eq!(chrome.active_ribbon_tab, "insert");
        assert_eq!(on_tab_click, Some(BackstageFocusTarget::Canvas));

        // Selecting another tab when Backstage is already closed returns no forced focus switch.
        assert_eq!(
            select_ribbon_tab_state(&mut chrome, "home", &mut loaded),
            None
        );

        // Esc still dismisses transient non-recovery/non-unsaved dialogs when Backstage is closed.
        chrome.active_dialog = ActiveDialog::About;
        let (handled_dlg, dlg_focus) = handle_workspace_escape_state(&mut chrome);
        assert!(handled_dlg);
        assert_eq!(chrome.active_dialog, ActiveDialog::None);
        assert_eq!(dlg_focus, None);

        // Save-loss prompts own their own Esc/on_close cleanup so workspace Esc leaves them active.
        for loss_dlg in [
            ActiveDialog::MarkdownSaveLossPrompt,
            ActiveDialog::OdtSaveLossPrompt,
        ] {
            chrome.active_dialog = loss_dlg;
            let (handled_loss, _) = handle_workspace_escape_state(&mut chrome);
            assert!(!handled_loss);
            assert_eq!(chrome.active_dialog, loss_dlg);
        }

        let clean_save = super::SaveOutcome {
            path: std::path::PathBuf::from("clean.odt"),
            synced_from_markdown: false,
            synced_from_odt: false,
            stripped_categories: Vec::new(),
        };
        assert_eq!(super::post_save_status_banner_key(&clean_save), None);

        let odt_synced = super::SaveOutcome {
            path: std::path::PathBuf::from("stripped.odt"),
            synced_from_markdown: false,
            synced_from_odt: true,
            stripped_categories: vec!["mathEquations".to_owned()],
        };
        assert_eq!(
            super::post_save_status_banner_key(&odt_synced),
            Some("odtSave.savedStrippedBanner")
        );

        let md_synced = super::SaveOutcome {
            path: std::path::PathBuf::from("stripped.md"),
            synced_from_markdown: true,
            synced_from_odt: false,
            stripped_categories: vec!["colorsAndHighlighting".to_owned()],
        };
        assert_eq!(
            super::post_save_status_banner_key(&md_synced),
            Some("markdownSave.savedStrippedBanner")
        );
    }

    #[test]
    fn control_poll_marker_skips_unchanged_polls_and_tracks_pending_props_and_locale() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let baseline = ControlPollMarker::capture(&session);
        assert!(baseline.requires_save_as);

        // Read-only wordCount command must leave ControlPollMarker identical (no spurious redraw).
        let _ = session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.wordCount").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert_eq!(ControlPollMarker::capture(&session), baseline);

        // Collapsed bold toggle updates pending_run_props without moving RevisionId -> marker changes.
        let _ = session
            .execute_command(CommandRequest::new(
                CommandId::new("text.bold").unwrap(),
                json!({}),
            ))
            .unwrap();
        let after_bold = ControlPollMarker::capture(&session);
        assert_ne!(after_bold, baseline);

        // Locale switch changes marker even though revision did not increment.
        let _ = session
            .execute_command(CommandRequest::new(
                CommandId::new("view.set_locale").unwrap(),
                json!({ "locale": "ar" }),
            ))
            .unwrap();
        let after_ar = ControlPollMarker::capture(&session);
        assert_ne!(after_ar, after_bold);

        // `view.direction` override changes direction without changing revision or locale.
        let _ = session
            .execute_command(CommandRequest::new(
                CommandId::new("view.direction").unwrap(),
                json!({ "direction": "ltr" }),
            ))
            .unwrap();
        let after_dir = ControlPollMarker::capture(&session);
        assert_eq!(after_dir.revision, after_ar.revision);
        assert_ne!(after_dir.direction, after_ar.direction);
        assert_ne!(after_dir, after_ar);

        // Author and select text so Format Painter and Copy can toggle non-revision state.
        let _ = session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "MarkerProbe" }),
            ))
            .unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part_id().clone();
        session
            .set_selection(
                rocx_commands::DocumentSelection::new(
                    rocx_store::StoryScope::Body,
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 0,
                    },
                    rocx_layout::CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 6,
                    },
                )
                .unwrap(),
            )
            .unwrap();

        let before_painter = ControlPollMarker::capture(&session);
        assert!(!before_painter.format_painter_active);
        let _ = session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.formatPainterToggle").unwrap(),
                json!({}),
            ))
            .unwrap();
        let after_painter = ControlPollMarker::capture(&session);
        assert!(after_painter.format_painter_active);
        assert_eq!(after_painter.revision, before_painter.revision);
        assert_ne!(after_painter, before_painter);

        assert!(!after_painter.has_clipboard);
        let _ = session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.copy").unwrap(),
                json!({}),
            ))
            .unwrap();
        let after_copy = ControlPollMarker::capture(&session);
        assert!(after_copy.has_clipboard);
        assert_ne!(after_copy, after_painter);

        session
            .set_selection(rocx_commands::DocumentSelection::collapsed(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 11,
                },
            ))
            .unwrap();
        let before_ime = ControlPollMarker::capture(&session);
        assert!(!before_ime.is_composing);
        let _ = session
            .execute_command(CommandRequest::new(
                CommandId::new("ime.start").unwrap(),
                json!({}),
            ))
            .unwrap();
        let _ = session
            .execute_command(CommandRequest::new(
                CommandId::new("ime.update").unwrap(),
                json!({ "text": "あ" }),
            ))
            .unwrap();
        let during_ime = ControlPollMarker::capture(&session);
        assert!(during_ime.is_composing);
        assert_ne!(during_ime, before_ime);
        let _ = session
            .execute_command(CommandRequest::new(
                CommandId::new("ime.cancel").unwrap(),
                json!({}),
            ))
            .unwrap();
        let after_ime_cancel = ControlPollMarker::capture(&session);
        assert!(!after_ime_cancel.is_composing);

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rocx-poll-marker-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let out_docx = dir.join("saved.docx");
        let _ = session
            .execute_command(CommandRequest::new(
                CommandId::new("file.saveAs").unwrap(),
                json!({ "path": out_docx.to_string_lossy(), "format": "docx" }),
            ))
            .unwrap();
        let after_save = ControlPollMarker::capture(&session);
        assert!(!after_save.requires_save_as);
        assert_ne!(after_save, after_ime_cancel);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn assert_initial_review_marker(marker: &ControlPollMarker) {
        use rocx_contracts::MarkupViewMode;

        assert!(!marker.track_revisions);
        assert_eq!(marker.markup_mode, MarkupViewMode::NoMarkup);
        assert_eq!(marker.active_change_id, None);
        assert_eq!(marker.active_comment_id, None);
        assert!(!marker.reviewing_pane_open);
        assert!(!marker.comments_pane_open);
        assert!(!marker.version_history_pane_open);
        assert!(!marker.has_pending_compare);
    }

    fn assert_pane_toggle_syncs_panel(
        session: &mut EditorSession,
        chrome: &mut DesktopChromeState,
        prev: &ControlPollMarker,
        command: &str,
        params: serde_json::Value,
        expected_panel: crate::state::ActivePanel,
    ) -> ControlPollMarker {
        use crate::state::ActivePanel;

        session
            .execute_command(CommandRequest::new(
                CommandId::new(command).unwrap(),
                params,
            ))
            .unwrap();
        let next = ControlPollMarker::capture(session);
        super::sync_active_panel_after_control_drain(prev, &next, chrome, session);
        assert!(should_invalidate_after_control_drain(prev, session));
        assert_eq!(chrome.active_panel, expected_panel);
        assert_eq!(
            session.comments_pane_open(),
            expected_panel == ActivePanel::Comments
        );
        assert_eq!(
            session.reviewing_pane_open(),
            expected_panel == ActivePanel::Reviewing
        );
        assert_eq!(
            session.version_history_pane_open(),
            expected_panel == ActivePanel::VersionHistory
        );
        ControlPollMarker::capture(session)
    }

    #[test]
    fn control_poll_marker_detects_markup_filter_pane_and_pending_compare_changes() {
        use rocx_contracts::{MarkupViewMode, RevisionChangeId};
        use rocx_store::OoxmlPackage;

        use crate::state::ActivePanel;

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let _ = session.ensure_layout().unwrap();
        let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());

        let m0 = ControlPollMarker::capture(&session);
        assert_initial_review_marker(&m0);

        // 1) Track changes toggle.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("review.toggleTrackChanges").unwrap(),
                json!({ "enabled": true }),
            ))
            .unwrap();
        let _ = session.ensure_layout().unwrap();
        let m_track = ControlPollMarker::capture(&session);
        assert!(m_track.track_revisions);
        assert!(should_invalidate_after_control_drain(&m0, &session));

        // 2) Markup mode switch.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("review.setMarkupMode").unwrap(),
                json!({ "mode": "allMarkup" }),
            ))
            .unwrap();
        let _ = session.ensure_layout().unwrap();
        let m_mode = ControlPollMarker::capture(&session);
        assert_eq!(m_mode.markup_mode, MarkupViewMode::AllMarkup);
        assert!(should_invalidate_after_control_drain(&m_track, &session));

        // 3) Markup filter update without revision change.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("review.setMarkupFilter").unwrap(),
                json!({ "hiddenAuthors": ["Bob"] }),
            ))
            .unwrap();
        let _ = session.ensure_layout().unwrap();
        let m_filter = ControlPollMarker::capture(&session);
        assert_ne!(m_filter.markup_filter_hash, m_mode.markup_filter_hash);
        assert!(should_invalidate_after_control_drain(&m_mode, &session));

        // 4) Active change and active comment updates (layout pointer intact).
        session.set_active_change_id(Some(RevisionChangeId(42)));
        let m_change = ControlPollMarker::capture(&session);
        assert_eq!(m_change.active_change_id, Some(RevisionChangeId(42)));
        assert!(should_invalidate_after_control_drain(&m_filter, &session));

        session.set_active_comment_id(Some("9".to_owned()));
        let m_comment = ControlPollMarker::capture(&session);
        assert_eq!(m_comment.active_comment_id.as_deref(), Some("9"));
        assert!(should_invalidate_after_control_drain(&m_change, &session));

        // 5) Pane toggles trigger invalidation, reconcile displaced flags, and sync `ActivePanel`.
        let m_comments = assert_pane_toggle_syncs_panel(
            &mut session,
            &mut chrome,
            &m_comment,
            "comment.togglePane",
            json!({ "open": true }),
            ActivePanel::Comments,
        );
        let m_reviewing = assert_pane_toggle_syncs_panel(
            &mut session,
            &mut chrome,
            &m_comments,
            "review.toggleReviewingPane",
            json!({ "open": true }),
            ActivePanel::Reviewing,
        );
        let m_version = assert_pane_toggle_syncs_panel(
            &mut session,
            &mut chrome,
            &m_reviewing,
            "version.togglePane",
            json!({ "open": true }),
            ActivePanel::VersionHistory,
        );
        let m_version_closed = assert_pane_toggle_syncs_panel(
            &mut session,
            &mut chrome,
            &m_version,
            "version.togglePane",
            json!({ "open": false }),
            ActivePanel::None,
        );

        // Re-opening Comments via explicit `{"open": true}` and via toggle `{}` after displacement.
        let m_reopened = assert_pane_toggle_syncs_panel(
            &mut session,
            &mut chrome,
            &m_version_closed,
            "comment.togglePane",
            json!({ "open": true }),
            ActivePanel::Comments,
        );
        let m_reviewing_2 = assert_pane_toggle_syncs_panel(
            &mut session,
            &mut chrome,
            &m_reopened,
            "review.toggleReviewingPane",
            json!({ "open": true }),
            ActivePanel::Reviewing,
        );
        let m_reopened_toggle = assert_pane_toggle_syncs_panel(
            &mut session,
            &mut chrome,
            &m_reviewing_2,
            "comment.togglePane",
            json!({}),
            ActivePanel::Comments,
        );

        // 6) Pending compare package flag triggers marker & invalidation.
        session.set_pending_compare_package(Some(OoxmlPackage::new_blank()));
        let m_compare = ControlPollMarker::capture(&session);
        assert!(m_compare.has_pending_compare);
        assert!(should_invalidate_after_control_drain(
            &m_reopened_toggle,
            &session
        ));
    }

    struct ControlPaneHarness {
        bridge: crate::control_bridge::ControlBridge,
        state: DocumentWindowState,
        cmd_tx: Option<std::sync::mpsc::Sender<(String, serde_json::Value)>>,
        done_rx: std::sync::mpsc::Receiver<bool>,
        worker: Option<std::thread::JoinHandle<()>>,
    }

    impl ControlPaneHarness {
        fn send_and_drain(
            &mut self,
            command: &str,
            params: serde_json::Value,
            expected_panel: crate::state::ActivePanel,
        ) {
            use crate::state::ActivePanel;

            self.cmd_tx
                .as_ref()
                .unwrap()
                .send((command.to_owned(), params))
                .unwrap();
            let mut last_effects = super::ControlDrainEffects::default();
            let mut completed = None;
            for _ in 0..80 {
                let eff = super::drain_control_bridge_into_state(&mut self.bridge, &mut self.state);
                if eff.processed_change {
                    last_effects = eff;
                }
                if let Ok(changed) = self.done_rx.try_recv() {
                    completed = Some(changed);
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert_eq!(
                completed,
                Some(true),
                "control command {command} should change state"
            );
            assert!(last_effects.processed_change);
            assert!(last_effects.invalidate_caches);
            assert_eq!(self.state.chrome.active_panel, expected_panel);
            assert_eq!(
                self.state.session.comments_pane_open(),
                expected_panel == ActivePanel::Comments
            );
            assert_eq!(
                self.state.session.reviewing_pane_open(),
                expected_panel == ActivePanel::Reviewing
            );
            assert_eq!(
                self.state.session.version_history_pane_open(),
                expected_panel == ActivePanel::VersionHistory
            );
        }

        fn shutdown(mut self) {
            self.cmd_tx.take();
            if let Some(worker) = self.worker.take() {
                worker.join().unwrap();
            }
            self.bridge.shutdown();
        }
    }

    #[test]
    fn control_bridge_pane_switch_and_reopen_reconciles_displaced_session_flags() {
        use std::sync::mpsc;
        use std::time::{SystemTime, UNIX_EPOCH};

        use rocx_commands::ControlClient;
        use rocx_store::TemplateUpdateOutcome;

        use crate::chrome_router::{ChromeHostCallbacks, HostChromeRouter};
        use crate::control_bridge::ControlBridge;
        use crate::profile::ProfilePaths;
        use crate::state::ActivePanel;

        struct NoopCallbacks;
        impl ChromeHostCallbacks for NoopCallbacks {}

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-pane-sync-{nanos}"));
        let profile = ProfilePaths::from_root(&root);
        let settings = profile.ensure_initialized().unwrap();
        let bridge = ControlBridge::start(root.clone(), 0, "pane-sync".to_owned()).unwrap();
        let addr = bridge.local_addr();

        let (cmd_tx, cmd_rx) = mpsc::channel::<(String, serde_json::Value)>();
        let (done_tx, done_rx) = mpsc::channel::<bool>();
        let key_dir = root.clone();
        let worker = std::thread::spawn(move || {
            let mut client =
                ControlClient::connect_from_profile(addr, &key_dir, "pane-sync").unwrap();
            while let Ok((cmd, params)) = cmd_rx.recv() {
                let res = client
                    .execute(CommandRequest::new(CommandId::new(&cmd).unwrap(), params))
                    .unwrap();
                done_tx.send(res.changed).unwrap();
            }
        });

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let _ = session.ensure_layout().unwrap();
        let state = DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut harness = ControlPaneHarness {
            bridge,
            state,
            cmd_tx: Some(cmd_tx),
            done_rx,
            worker: Some(worker),
        };

        // Repro chain: Comments -> Reviewing -> VersionHistory -> None -> Comments (open: true & {}).
        harness.send_and_drain(
            "comment.togglePane",
            json!({ "open": true }),
            ActivePanel::Comments,
        );
        harness.send_and_drain(
            "review.toggleReviewingPane",
            json!({ "open": true }),
            ActivePanel::Reviewing,
        );
        harness.send_and_drain(
            "version.togglePane",
            json!({ "open": true }),
            ActivePanel::VersionHistory,
        );
        harness.send_and_drain(
            "version.togglePane",
            json!({ "open": false }),
            ActivePanel::None,
        );
        harness.send_and_drain(
            "comment.togglePane",
            json!({ "open": true }),
            ActivePanel::Comments,
        );
        harness.send_and_drain(
            "review.toggleReviewingPane",
            json!({ "open": true }),
            ActivePanel::Reviewing,
        );
        harness.send_and_drain("comment.togglePane", json!({}), ActivePanel::Comments);

        // Opening Left Navigation preserves Right Comments simultaneously; switching Right
        // dock to StyleInspector displaces Comments and reconciles `comments_pane_open` to false.
        let mut cb = NoopCallbacks;
        let _ = HostChromeRouter::activate_slot(
            &mut harness.state,
            "view.navigationPane",
            None,
            &mut cb,
        );
        assert!(harness.state.chrome.is_panel_open(ActivePanel::Navigation));
        assert!(harness.state.session.comments_pane_open());
        let _ =
            HostChromeRouter::activate_slot(&mut harness.state, "styles.inspector", None, &mut cb);
        assert_eq!(
            harness.state.chrome.active_panel,
            ActivePanel::StyleInspector
        );
        assert!(!harness.state.session.comments_pane_open());
        harness.send_and_drain("comment.togglePane", json!({}), ActivePanel::Comments);

        // Explicit `set_active_panel(None)` and untracked direct `active_panel = None` both reopen cleanly.
        harness.state.set_active_panel(ActivePanel::None);
        assert!(!harness.state.session.comments_pane_open());
        harness.send_and_drain(
            "comment.togglePane",
            json!({ "open": true }),
            ActivePanel::Comments,
        );
        harness.state.chrome.active_panel = ActivePanel::None;
        harness.send_and_drain("comment.togglePane", json!({}), ActivePanel::Comments);

        harness.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn review_inventory_cache_memoizes_reviewers_and_colors_per_doc_and_revision() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut cache = ReviewUiCache::default();

        assert!(cache.sync(&session).0.is_empty());
        assert_eq!(cache.scan_count(), 1);
        assert!(cache.sync(&session).0.is_empty());
        assert_eq!(cache.scan_count(), 1);

        rocx_commands::execute_slot(&mut session, "review.track_changes", Some(json!(true)))
            .expect("enable track changes");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Tracked" }),
            ))
            .expect("tracked insert");

        let (reviewers, colors) = cache.sync(&session);
        assert_eq!(reviewers, &[session.author().name.clone()]);
        assert!(colors.contains_key(&session.author().name));
        assert_eq!(cache.scan_count(), 2);

        // Idle frame at unchanged (DocumentId, RevisionId) must skip inventory scan.
        let _ = cache.sync(&session);
        assert_eq!(cache.scan_count(), 2);

        // Explicit cache invalidation (e.g. document replacement at same revision) forces re-scan.
        cache.invalidate();
        let _ = cache.sync(&session);
        assert_eq!(cache.scan_count(), 3);
    }

    #[test]
    fn review_inventory_cache_memoizes_comment_threads_per_doc_and_revision() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut cache = ReviewUiCache::default();

        let _ = cache.sync(&session);
        assert!(cache.comment_threads().is_empty());
        assert_eq!(cache.scan_count(), 1);

        session
            .execute_command(CommandRequest::new(
                CommandId::new("comment.create").unwrap(),
                json!({ "text": "Memoized note" }),
            ))
            .expect("create comment");

        let _ = cache.sync(&session);
        assert_eq!(cache.scan_count(), 2);
        assert_eq!(cache.comment_threads().len(), 1);
        assert_eq!(cache.comment_threads()[0].root.text, "Memoized note");

        // Idle frame at unchanged (DocumentId, RevisionId) must skip thread scan.
        let _ = cache.sync(&session);
        assert_eq!(cache.scan_count(), 2);
    }

    #[test]
    fn review_ui_cache_memoizes_models_and_balloons_and_invalidates_on_view_key_changes() {
        use std::sync::Arc;

        use rocx_contracts::{AuthorIdentity, MarkupFilter, MarkupViewMode};
        use rocx_i18n::Locale;

        use crate::ui::canvas::DocumentViewportGeometry;

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session.set_markup_mode(MarkupViewMode::AllMarkup);
        rocx_commands::execute_slot(&mut session, "review.track_changes", Some(json!(true)))
            .expect("enable track changes");
        session.set_author(AuthorIdentity {
            name: "Alice".to_owned(),
            initials: "AL".to_owned(),
        });
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Tracked" }),
            ))
            .expect("tracked insert");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("comment.create").unwrap(),
                json!({ "text": "Anchored comment" }),
            ))
            .expect("create comment");
        let layout: Arc<rocx_layout::DocumentLayout> =
            Arc::new(session.ensure_layout().expect("layout").clone());
        let geom = DocumentViewportGeometry::from_layout(&layout, 1280.0, 1.0, 1.0);

        let mut cache = ReviewUiCache::default();
        let balloons_1 = cache.sync_balloons(&session, &layout, &geom);
        assert_eq!(balloons_1.len(), 1);
        assert_eq!(cache.scan_count(), 1);
        assert_eq!(cache.model_rebuild_count(), 1);
        assert_eq!(cache.balloon_layout_count(), 1);

        // Idle frame with unchanged document, revision, layout, geometry, mode, filter, active IDs, and locale.
        let balloons_2 = cache.sync_balloons(&session, &layout, &geom);
        let _ = cache.sync_with_layout(&session, Some(&layout));
        assert_eq!(balloons_1, balloons_2);
        assert_eq!(cache.scan_count(), 1);
        assert_eq!(cache.model_rebuild_count(), 1);
        assert_eq!(cache.balloon_layout_count(), 1);

        // View-key changes (filter, active comment, active change, markup mode, locale) rebuild models without rescanning XML.
        let comment_id = cache.comments_model().threads[0].comment_id.clone();
        let change_id = cache.reviewing_model().items[0].group_id;

        session.set_active_comment_id(None);
        let _ = cache.sync_with_layout(&session, Some(&layout));
        assert_eq!(cache.scan_count(), 1);
        assert_eq!(cache.model_rebuild_count(), 2);
        assert!(!cache.comments_model().threads[0].active);

        session.set_active_comment_id(Some(comment_id));
        let _ = cache.sync_with_layout(&session, Some(&layout));
        assert_eq!(cache.scan_count(), 1);
        assert_eq!(cache.model_rebuild_count(), 3);
        assert!(cache.comments_model().threads[0].active);

        session.set_active_change_id(Some(change_id));
        let _ = cache.sync_with_layout(&session, Some(&layout));
        assert_eq!(cache.scan_count(), 1);
        assert_eq!(cache.model_rebuild_count(), 4);
        assert!(cache.reviewing_model().items[0].active);

        let mut filter = MarkupFilter::default();
        filter.hidden_authors.insert("Alice".to_owned());
        session.set_markup_filter(filter);
        let _ = cache.sync_with_layout(&session, Some(&layout));
        assert_eq!(cache.scan_count(), 1);
        assert_eq!(cache.model_rebuild_count(), 5);
        assert_eq!(cache.reviewing_model().visible_count, 0);

        session.set_markup_mode(MarkupViewMode::NoMarkup);
        let _ = cache.sync_with_layout(&session, Some(&layout));
        assert_eq!(cache.scan_count(), 1);
        assert_eq!(cache.model_rebuild_count(), 6);

        session.set_locale(Locale::De);
        let _ = cache.sync_with_layout(&session, Some(&layout));
        assert_eq!(cache.scan_count(), 1);
        assert_eq!(cache.model_rebuild_count(), 7);
    }

    #[test]
    fn review_ui_cache_invalidates_balloons_on_viewport_layout_config_change() {
        use std::sync::Arc;

        use rocx_contracts::MarkupViewMode;

        use crate::ui::canvas::{DocumentViewportGeometry, ViewportLayoutConfig};

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session.set_markup_mode(MarkupViewMode::AllMarkup);
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Commented text" }),
            ))
            .expect("insert");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("comment.create").unwrap(),
                json!({ "text": "Balloon note" }),
            ))
            .expect("create comment");
        let layout: Arc<rocx_layout::DocumentLayout> =
            Arc::new(session.ensure_layout().expect("layout").clone());
        let mut cache = ReviewUiCache::default();

        let geom_normal = DocumentViewportGeometry::from_layout(&layout, 1280.0, 1.0, 1.0);
        let b_normal = cache.sync_balloons(&session, &layout, &geom_normal);
        assert_eq!(b_normal.len(), 1);
        let count_after_normal = cache.balloon_layout_count();

        let geom_hide = DocumentViewportGeometry::from_layout_with_config(
            &layout,
            1280.0,
            1.0,
            1.0,
            ViewportLayoutConfig {
                spread_mode: rocx_contracts::PageSpreadMode::SinglePage,
                hide_whitespace: true,
                is_rtl: false,
                forced_columns: None,
            },
        );
        let b_hide = cache.sync_balloons(&session, &layout, &geom_hide);
        assert!(cache.balloon_layout_count() > count_after_normal);
        assert_eq!(b_hide.len(), 1);
        assert!(b_hide[0].anchor_y_px < b_normal[0].anchor_y_px);
    }

    #[test]
    fn comment_focus_flags_stay_mutually_exclusive_and_clear_on_panel_switches() {
        use crate::state::ActivePanel;

        let dir = std::env::temp_dir().join(format!("rocx-focus-excl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let profile = ProfilePaths::from_root(dir.clone());
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            true,
        );
        let mut cb = NoopChromeCallbacks;

        // Simulate prior thread focus when invoking `comment.new` shortcut -> composer wins and clears thread focus.
        let mut focus_composer = false;
        let mut focus_thread = true;
        let res = super::apply_canvas_comment_shortcut(
            &mut state,
            &mut focus_composer,
            &mut focus_thread,
        );
        assert!(matches!(
            res,
            ChromeActivationResult::HostViewToggled {
                slot_id: "comment.new",
                active: true
            }
        ));
        assert!(focus_composer);
        assert!(!focus_thread);

        // Switching to Styles or Navigation clears both focus flags cleanly.
        let styles_res =
            HostChromeRouter::activate_slot(&mut state, "styles.manage", None, &mut cb);
        let _ = super::apply_comment_slot_activation(
            &mut state,
            "styles.manage",
            &styles_res,
            &mut focus_composer,
            &mut focus_thread,
        );
        state.set_active_panel(ActivePanel::Styles);
        let _ = super::apply_comment_slot_activation(
            &mut state,
            "styles.manage",
            &styles_res,
            &mut focus_composer,
            &mut focus_thread,
        );
        assert!(!focus_composer);
        assert!(!focus_thread);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refused_incomplete_group_and_locked_errors_surface_localized_banners() {
        use rocx_commands::CommandError;
        use rocx_i18n::{Locale, catalog};
        use rocx_review::{ReviewError, RevisionInventory};

        let dir = std::env::temp_dir().join(format!("rocx-refused-banner-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let profile = ProfilePaths::from_root(dir.clone());
        let pkg = build_paired_move_package();
        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        let inv = RevisionInventory::scan(session.package()).expect("scan");
        let paired_group_id = inv
            .groups
            .iter()
            .find(|g| g.atoms.len() >= 2)
            .expect("paired multi-atom move group")
            .group_id;
        rocx_commands::execute_slot(
            &mut session,
            "review.show_markup",
            Some(json!({ "hiddenAuthors": ["Bob"] })),
        )
        .expect("hide Bob");

        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            true,
        );
        let mut cb = NoopChromeCallbacks;
        let res = HostChromeRouter::activate_slot(
            &mut state,
            "review.accept",
            Some(json!({ "groupId": paired_group_id.0 })),
            &mut cb,
        );
        assert!(matches!(res, ChromeActivationResult::Error { .. }));
        let _ = apply_chrome_activation_outcome(&mut state, "review.accept", &res);
        assert_eq!(
            state.chrome.last_status_banner.as_deref(),
            Some(
                catalog(Locale::En)
                    .translate("review.refusedIncompleteGroup")
                    .as_str()
            )
        );

        let locked_msg = localized_command_error(
            Locale::En,
            &CommandError::Review(ReviewError::LockedContent),
        );
        assert_eq!(
            locked_msg,
            catalog(Locale::En).translate("disabledReason.reviewLockedChanges")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn build_paired_move_package() -> rocx_store::OoxmlPackage {
        use rocx_contracts::ResourceLimits;
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };

        let body_xml = r#"
            <w:p><w:moveFromRangeStart w:id="2" w:name="mv1" w:author="Alice"/><w:moveFrom w:id="3" w:author="Alice"><w:r><w:delText>moved</w:delText></w:r></w:moveFrom><w:moveFromRangeEnd w:id="2"/></w:p>
            <w:p><w:moveToRangeStart w:id="4" w:name="mv1" w:author="Bob"/><w:moveTo w:id="5" w:author="Bob"><w:r><w:t>moved</w:t></w:r></w:moveTo><w:moveToRangeEnd w:id="4"/></w:p>
        "#;
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let doc_xml =
            format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}</w:body></w:document>"#);
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .expect("zip");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("parse paired move pkg")
            .0
    }

    #[test]
    fn canvas_comment_shortcut_opens_comments_panel_and_requests_composer_focus() {
        use crate::keymap_bridge::{KeyDispatch, translate_keystroke};
        use crate::state::{ActivePanel, DocumentWindowState};
        use crate::ui::apply_canvas_comment_shortcut;

        let ctrl_alt_m = gpui_kit::Keystroke {
            modifiers: gpui_kit::Modifiers {
                control: true,
                alt: true,
                ..gpui_kit::Modifiers::default()
            },
            key: "m".to_owned(),
            key_char: None,
        };
        let cmd_alt_m = gpui_kit::Keystroke {
            modifiers: gpui_kit::Modifiers {
                platform: true,
                alt: true,
                ..gpui_kit::Modifiers::default()
            },
            key: "m".to_owned(),
            key_char: None,
        };
        for (ks, platform) in [
            (ctrl_alt_m, rocx_commands::KeyPlatform::Windows),
            (cmd_alt_m, rocx_commands::KeyPlatform::MacOs),
        ] {
            match translate_keystroke(&ks, platform, false) {
                KeyDispatch::Shortcut(req) => {
                    assert_eq!(req.command.as_str(), "comment.create");
                    assert_eq!(req.params["text"], json!(""));
                }
                other => panic!("expected comment.create shortcut, got {other:?}"),
            }
        }

        let dir =
            std::env::temp_dir().join(format!("rocx-comment-shortcut-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let profile = ProfilePaths::from_root(dir.clone());
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut state = DocumentWindowState::from_startup(
            session,
            profile.clone(),
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            true,
        );
        let mut focus_composer = false;
        let mut focus_thread = false;

        let res = apply_canvas_comment_shortcut(&mut state, &mut focus_composer, &mut focus_thread);
        assert!(matches!(
            res,
            ChromeActivationResult::HostViewToggled {
                slot_id: "comment.new",
                active: true
            }
        ));
        assert_eq!(state.chrome.active_panel, ActivePanel::Comments);
        assert!(state.session.comments_pane_open());
        assert!(focus_composer);

        // Switching to another panel clears the composer focus flag cleanly.
        let mut cb = crate::chrome_router::NoopChromeCallbacks;
        let switch_res =
            HostChromeRouter::activate_slot(&mut state, "review.reviewing_pane", None, &mut cb);
        let _ = super::apply_comment_slot_activation(
            &mut state,
            "review.reviewing_pane",
            &switch_res,
            &mut focus_composer,
            &mut focus_thread,
        );
        assert_eq!(state.chrome.active_panel, ActivePanel::Reviewing);
        assert!(!focus_composer);

        // ReadOnly protection disables comment creation without opening Comments pane.
        let mut ro_pkg = state.session.package().clone();
        rocx_store::ensure_settings_part(&mut ro_pkg).unwrap();
        let prot = rocx_store::OoxmlElement {
            id: rocx_contracts::NodeId(0),
            kind: rocx_store::NodeKind::Generic,
            prefix_tag: rocx_store::PrefixTag::W,
            namespace: rocx_store::XmlNamespace::Wml,
            local_name: Arc::from("documentProtection"),
            meta: None,
            attributes: Box::new([
                rocx_store::OoxmlAttribute::new(
                    rocx_store::XmlNamespace::Wml,
                    Arc::from("edit"),
                    Some(Arc::from("w")),
                    "readOnly",
                ),
                rocx_store::OoxmlAttribute::new(
                    rocx_store::XmlNamespace::Wml,
                    Arc::from("enforcement"),
                    Some(Arc::from("w")),
                    "1",
                ),
            ]),
            children: Box::new([]),
        };
        rocx_store::upsert_settings_element(&mut ro_pkg, "documentProtection", Some(prot)).unwrap();
        let ro_bytes = ro_pkg.to_bytes().unwrap();
        let (ro_reloaded, _) = rocx_store::OoxmlPackage::from_bytes(
            &ro_bytes,
            &rocx_contracts::ResourceLimits::DEFAULT,
        )
        .unwrap();
        let ro_session =
            EditorSession::from_package(ro_reloaded, None, SessionConfig::default()).unwrap();
        let mut ro_state = DocumentWindowState::from_startup(
            ro_session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            true,
        );
        let mut ro_focus_composer = false;
        let mut ro_focus_thread = false;
        let ro_res = apply_canvas_comment_shortcut(
            &mut ro_state,
            &mut ro_focus_composer,
            &mut ro_focus_thread,
        );
        assert!(matches!(ro_res, ChromeActivationResult::Disabled { .. }));
        assert_eq!(ro_state.chrome.active_panel, ActivePanel::None);
        assert!(!ro_state.session.comments_pane_open());
        assert!(!ro_focus_composer);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn drain_remote_command(
        bridge: &mut crate::control_bridge::ControlBridge,
        state: &mut DocumentWindowState,
        cmd_tx: &std::sync::mpsc::Sender<(String, serde_json::Value)>,
        done_rx: &std::sync::mpsc::Receiver<serde_json::Value>,
        command: &str,
        params: serde_json::Value,
    ) -> (super::ControlDrainEffects, serde_json::Value) {
        cmd_tx.send((command.to_owned(), params)).unwrap();
        let mut combined = super::ControlDrainEffects::default();
        let mut data = None;
        for _ in 0..80 {
            let eff = super::drain_control_bridge_into_state(bridge, state);
            combined.processed_change |= eff.processed_change;
            combined.clear_classic_popup |= eff.clear_classic_popup;
            combined.direction_changed |= eff.direction_changed;
            combined.invalidate_caches |= eff.invalidate_caches;
            combined.version_history_changed |= eff.version_history_changed;
            combined.document_replaced |= eff.document_replaced;
            if let Ok(payload) = done_rx.try_recv() {
                data = Some(payload);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        (
            combined,
            data.unwrap_or_else(|| panic!("timed out waiting for `{command}`")),
        )
    }

    #[test]
    fn control_bridge_remote_version_mutations_signal_epoch_without_false_list_invalidation() {
        use std::sync::mpsc;
        use std::time::{SystemTime, UNIX_EPOCH};

        use rocx_commands::ControlClient;
        use rocx_store::TemplateUpdateOutcome;

        use crate::control_bridge::ControlBridge;
        use crate::profile::{ProfilePaths, resolve_version_store};

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-remote-ver-{nanos}"));
        let profile = ProfilePaths::from_root(&root);
        let settings = profile.ensure_initialized().unwrap();
        let sandbox = rocx_commands::PathSandbox::unrestricted();
        let vstore = resolve_version_store(&profile, &sandbox);
        let mut bridge = ControlBridge::start(root.clone(), 0, "remote-ver".to_owned()).unwrap();
        let addr = bridge.local_addr();

        let (cmd_tx, cmd_rx) = mpsc::channel::<(String, serde_json::Value)>();
        let (done_tx, done_rx) = mpsc::channel::<serde_json::Value>();
        let key_dir = root.clone();
        let worker = std::thread::spawn(move || {
            let mut client =
                ControlClient::connect_from_profile(addr, &key_dir, "remote-ver").unwrap();
            while let Ok((cmd, params)) = cmd_rx.recv() {
                let res = client
                    .execute(CommandRequest::new(CommandId::new(&cmd).unwrap(), params))
                    .unwrap();
                done_tx.send(res.data).unwrap();
            }
        });

        let mut session = EditorSession::new_blank(SessionConfig {
            version_store: vstore,
            ..SessionConfig::default()
        })
        .unwrap();
        let _ = session.ensure_layout().unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );

        let (list_empty, _) = drain_remote_command(
            &mut bridge,
            &mut state,
            &cmd_tx,
            &done_rx,
            "version.list",
            json!({}),
        );
        assert!(!list_empty.processed_change);
        assert!(!list_empty.version_history_changed);

        let (save_eff, save_data) = drain_remote_command(
            &mut bridge,
            &mut state,
            &cmd_tx,
            &done_rx,
            "version.saveNamed",
            json!({ "label": "Remote Milestone" }),
        );
        assert!(!save_eff.processed_change);
        assert!(save_eff.version_history_changed);
        let version_id = save_data["version"]["versionId"]
            .as_str()
            .unwrap()
            .to_owned();

        let (list_after_save, _) = drain_remote_command(
            &mut bridge,
            &mut state,
            &cmd_tx,
            &done_rx,
            "version.list",
            json!({}),
        );
        assert!(!list_after_save.processed_change);
        assert!(!list_after_save.version_history_changed);

        let (rename_eff, _) = drain_remote_command(
            &mut bridge,
            &mut state,
            &cmd_tx,
            &done_rx,
            "version.rename",
            json!({ "versionId": version_id, "label": "Renamed Remote" }),
        );
        assert!(!rename_eff.processed_change);
        assert!(rename_eff.version_history_changed);

        let (pin_eff, _) = drain_remote_command(
            &mut bridge,
            &mut state,
            &cmd_tx,
            &done_rx,
            "version.setPinned",
            json!({ "versionId": version_id, "pinned": false }),
        );
        assert!(!pin_eff.processed_change);
        assert!(pin_eff.version_history_changed);

        let (list_after_pin, _) = drain_remote_command(
            &mut bridge,
            &mut state,
            &cmd_tx,
            &done_rx,
            "version.list",
            json!({}),
        );
        assert!(!list_after_pin.processed_change);
        assert!(!list_after_pin.version_history_changed);

        let (del_eff, _) = drain_remote_command(
            &mut bridge,
            &mut state,
            &cmd_tx,
            &done_rx,
            "version.delete",
            json!({ "versionId": version_id }),
        );
        assert!(!del_eff.processed_change);
        assert!(del_eff.version_history_changed);

        let (list_after_del, _) = drain_remote_command(
            &mut bridge,
            &mut state,
            &cmd_tx,
            &done_rx,
            "version.list",
            json!({}),
        );
        assert!(!list_after_del.processed_change);
        assert!(!list_after_del.version_history_changed);

        drop(cmd_tx);
        worker.join().unwrap();
        bridge.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }

    fn dummy_version_pane_key(
        state: &DocumentWindowState,
        epoch: u64,
    ) -> Option<super::VersionPaneKey> {
        Some(super::VersionPaneKey {
            doc_id: state.session.document_id().clone(),
            source_path: state.session.lifecycle().source_path.clone(),
            locale: state.session.locale(),
            can_save_named: true,
            can_restore: true,
            epoch,
        })
    }

    fn write_sample_switch_docs(
        doc_a: &std::path::Path,
        doc_b: &std::path::Path,
        tpl_c: &std::path::Path,
    ) {
        let mut w = EditorSession::new_blank(SessionConfig::default()).unwrap();
        w.execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Doc A" }),
        ))
        .unwrap();
        w.execute_command(CommandRequest::new(
            CommandId::new("file.saveAs").unwrap(),
            json!({ "path": doc_a.to_string_lossy(), "format": "docx" }),
        ))
        .unwrap();
        w.execute_command(CommandRequest::new(
            CommandId::new("file.newBlank").unwrap(),
            json!({}),
        ))
        .unwrap();
        w.execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Doc B" }),
        ))
        .unwrap();
        w.execute_command(CommandRequest::new(
            CommandId::new("file.saveAs").unwrap(),
            json!({ "path": doc_b.to_string_lossy(), "format": "docx" }),
        ))
        .unwrap();
        w.execute_command(CommandRequest::new(
            CommandId::new("file.newBlank").unwrap(),
            json!({}),
        ))
        .unwrap();
        w.execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Template C" }),
        ))
        .unwrap();
        w.execute_command(CommandRequest::new(
            CommandId::new("file.saveAs").unwrap(),
            json!({ "path": tpl_c.to_string_lossy(), "format": "dotx" }),
        ))
        .unwrap();
    }

    struct VersionInlineTestHarness {
        bridge: crate::control_bridge::ControlBridge,
        state: DocumentWindowState,
        cmd_tx: Option<std::sync::mpsc::Sender<(String, serde_json::Value)>>,
        done_rx: std::sync::mpsc::Receiver<serde_json::Value>,
        worker: Option<std::thread::JoinHandle<()>>,
        epoch: u64,
        pane_key: Option<super::VersionPaneKey>,
        renaming_id: Option<String>,
        focus_rename: bool,
        status_notice: Option<String>,
    }

    impl VersionInlineTestHarness {
        fn run_and_apply(
            &mut self,
            command: &str,
            params: serde_json::Value,
        ) -> (super::ControlDrainEffects, serde_json::Value) {
            let tx = self.cmd_tx.as_ref().unwrap();
            let (eff, data) = drain_remote_command(
                &mut self.bridge,
                &mut self.state,
                tx,
                &self.done_rx,
                command,
                params,
            );
            super::apply_version_pane_control_effects(
                eff,
                &mut self.epoch,
                &mut self.pane_key,
                &mut self.renaming_id,
                &mut self.focus_rename,
                &mut self.status_notice,
            );
            (eff, data)
        }

        fn seed_inline_state(&mut self, rename_id: &str, notice: &str) {
            self.pane_key = dummy_version_pane_key(&self.state, self.epoch);
            self.renaming_id = Some(rename_id.to_owned());
            self.focus_rename = true;
            self.status_notice = Some(notice.to_owned());
        }

        fn assert_inline_preserved(&self, expected_rename: &str, expected_notice: &str) {
            assert_eq!(self.renaming_id.as_deref(), Some(expected_rename));
            assert!(self.focus_rename);
            assert_eq!(self.status_notice.as_deref(), Some(expected_notice));
        }

        fn assert_inline_cleared(&self) {
            assert!(self.pane_key.is_none());
            assert!(self.renaming_id.is_none());
            assert!(!self.focus_rename);
            assert!(self.status_notice.is_none());
        }

        fn assert_same_doc_flows(&mut self, doc_a: &std::path::Path) {
            self.seed_inline_state("v1", "Restored snapshot");
            let (edit_eff, _) = self.run_and_apply("edit.insertText", json!({ "text": "Hello" }));
            assert!(!edit_eff.document_replaced);
            assert_eq!(self.epoch, 1);
            assert!(self.pane_key.is_none());
            self.assert_inline_preserved("v1", "Restored snapshot");

            self.pane_key = dummy_version_pane_key(&self.state, self.epoch);
            let (save_as_eff, _) = self.run_and_apply(
                "file.saveAs",
                json!({ "path": doc_a.to_string_lossy(), "format": "docx" }),
            );
            assert!(!save_as_eff.document_replaced && save_as_eff.version_history_changed);
            assert_eq!(self.epoch, 2);
            assert!(self.pane_key.is_none());
            self.assert_inline_preserved("v1", "Restored snapshot");

            let (edit2_eff, _) = self.run_and_apply("edit.insertText", json!({ "text": " world" }));
            assert!(!edit2_eff.document_replaced);
            let (save_eff, _) = self.run_and_apply("file.save", json!({}));
            assert!(!save_eff.document_replaced && save_eff.version_history_changed);
            self.assert_inline_preserved("v1", "Restored snapshot");

            let (_, ver_data) =
                self.run_and_apply("version.saveNamed", json!({ "label": "Checkpoint" }));
            let ver_id = ver_data["version"]["versionId"]
                .as_str()
                .unwrap()
                .to_owned();
            self.renaming_id = Some(ver_id.clone());
            let (ren_eff, _) = self.run_and_apply(
                "version.rename",
                json!({ "versionId": ver_id, "label": "Checkpoint Renamed" }),
            );
            assert!(!ren_eff.document_replaced && ren_eff.version_history_changed);
            self.assert_inline_preserved(&ver_id, "Restored snapshot");

            let (mode_eff, _) =
                self.run_and_apply("review.setMarkupMode", json!({ "mode": "allMarkup" }));
            assert!(!mode_eff.document_replaced);
            self.assert_inline_preserved(&ver_id, "Restored snapshot");
        }

        fn assert_doc_switch_flows(&mut self, doc_b: &std::path::Path, tpl_c: &std::path::Path) {
            self.pane_key = dummy_version_pane_key(&self.state, self.epoch);
            let prev_epoch = self.epoch;
            let (open_eff, _) =
                self.run_and_apply("file.open", json!({ "path": doc_b.to_string_lossy() }));
            assert!(open_eff.processed_change && open_eff.document_replaced);
            assert!(open_eff.invalidate_caches);
            assert_eq!(self.epoch, prev_epoch + 1);
            self.assert_inline_cleared();

            let _ = self.state.session.ensure_layout().unwrap();
            self.seed_inline_state("stale", "Documents are identical");
            let (blank_eff, _) = self.run_and_apply("file.newBlank", json!({}));
            assert!(blank_eff.document_replaced);
            self.assert_inline_cleared();

            self.seed_inline_state("stale-2", "Restored snapshot");
            let (tpl_eff, _) = self.run_and_apply(
                "file.newFromTemplate",
                json!({ "path": tpl_c.to_string_lossy() }),
            );
            assert!(tpl_eff.document_replaced);
            self.assert_inline_cleared();
        }

        fn shutdown(mut self) {
            self.cmd_tx.take();
            if let Some(worker) = self.worker.take() {
                worker.join().unwrap();
            }
            self.bridge.shutdown();
        }
    }

    #[test]
    fn document_switch_resets_version_inline_state_without_disturbing_same_doc_flows() {
        use std::sync::mpsc;
        use std::time::{SystemTime, UNIX_EPOCH};

        use rocx_commands::ControlClient;
        use rocx_store::TemplateUpdateOutcome;

        use crate::control_bridge::ControlBridge;
        use crate::profile::{ProfilePaths, resolve_version_store};

        assert!(super::is_document_switch_file_dialog(
            super::FileDialogKind::Open
        ));
        assert!(super::is_document_switch_file_dialog(
            super::FileDialogKind::NewFromTemplate
        ));
        assert!(!super::is_document_switch_file_dialog(
            super::FileDialogKind::InsertImage
        ));
        assert!(!super::is_document_switch_file_dialog(
            super::FileDialogKind::ReplaceImage
        ));
        assert!(!super::is_document_switch_file_dialog(
            super::FileDialogKind::WatermarkImage
        ));
        assert!(!super::is_document_switch_file_dialog(
            super::FileDialogKind::ImportStyles
        ));
        assert!(!super::is_document_switch_file_dialog(
            super::FileDialogKind::CompareDocx
        ));
        assert!(!super::is_document_switch_file_dialog(
            super::FileDialogKind::MergeDocx
        ));
        assert!(!super::is_document_switch_file_dialog(
            super::FileDialogKind::ExportRedactedPdf
        ));
        assert!(!super::is_document_switch_file_dialog(
            super::FileDialogKind::Concordance
        ));
        assert!(!super::is_document_switch_file_dialog(
            super::FileDialogKind::MasterSubDoc
        ));
        assert!(!super::is_document_switch_file_dialog(
            super::FileDialogKind::MasterTemplate
        ));

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-doc-switch-ver-{nanos}"));
        let profile = ProfilePaths::from_root(&root);
        let settings = profile.ensure_initialized().unwrap();
        let sandbox = rocx_commands::PathSandbox::unrestricted();
        let vstore = resolve_version_store(&profile, &sandbox);

        let doc_a = root.join("doc-a.docx");
        let doc_b = root.join("doc-b.docx");
        let tpl_c = root.join("tpl-c.dotx");
        write_sample_switch_docs(&doc_a, &doc_b, &tpl_c);

        let bridge = ControlBridge::start(root.clone(), 0, "doc-switch".to_owned()).unwrap();
        let addr = bridge.local_addr();
        let (cmd_tx, cmd_rx) = mpsc::channel::<(String, serde_json::Value)>();
        let (done_tx, done_rx) = mpsc::channel::<serde_json::Value>();
        let key_dir = root.clone();
        let worker = std::thread::spawn(move || {
            let mut client =
                ControlClient::connect_from_profile(addr, &key_dir, "doc-switch").unwrap();
            while let Ok((cmd, params)) = cmd_rx.recv() {
                let res = client
                    .execute(CommandRequest::new(CommandId::new(&cmd).unwrap(), params))
                    .unwrap();
                done_tx.send(res.data).unwrap();
            }
        });

        let mut session = EditorSession::new_blank(SessionConfig {
            version_store: vstore,
            ..SessionConfig::default()
        })
        .unwrap();
        let _ = session.ensure_layout().unwrap();
        let state = DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );

        let mut harness = VersionInlineTestHarness {
            bridge,
            state,
            cmd_tx: Some(cmd_tx),
            done_rx,
            worker: Some(worker),
            epoch: 0,
            pane_key: None,
            renaming_id: None,
            focus_rename: false,
            status_notice: None,
        };
        harness.assert_same_doc_flows(&doc_a);
        harness.assert_doc_switch_flows(&doc_b, &tpl_c);
        harness.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reveal_axis_offset_keeps_margin_and_clamps_to_bounds() {
        assert_eq!(
            reveal_axis_offset(100.0, 400.0, 150.0, 170.0, 24.0, 1000.0),
            None
        );
        assert_eq!(
            reveal_axis_offset(100.0, 400.0, 80.0, 100.0, 24.0, 1000.0),
            Some(56.0)
        );
        assert_eq!(
            reveal_axis_offset(100.0, 400.0, 500.0, 520.0, 24.0, 1000.0),
            Some(144.0)
        );
        assert_eq!(
            reveal_axis_offset(10.0, 400.0, 5.0, 20.0, 24.0, 1000.0),
            Some(0.0)
        );
        assert_eq!(
            reveal_axis_offset(600.0, 400.0, 1380.0, 1400.0, 24.0, 1000.0),
            Some(1000.0)
        );
        assert_eq!(reveal_axis_offset(0.0, 1.0, 50.0, 70.0, 24.0, 500.0), None);
        assert_eq!(
            reveal_axis_offset(100.0, 400.0, 123.7, 140.0, 24.0, 1000.0),
            None
        );
    }

    #[test]
    fn page_scroll_offset_steps_and_clamps_cleanly() {
        assert_eq!(
            page_scroll_offset(0.0, 500.0, PageDirection::Down, 2000.0),
            450.0
        );
        assert_eq!(
            page_scroll_offset(1800.0, 500.0, PageDirection::Down, 2000.0),
            2000.0
        );
        assert_eq!(
            page_scroll_offset(1000.0, 500.0, PageDirection::Up, 2000.0),
            550.0
        );
        assert_eq!(
            page_scroll_offset(100.0, 500.0, PageDirection::Up, 2000.0),
            0.0
        );
        assert_eq!(
            page_scroll_offset(0.0, 500.0, PageDirection::Down, 0.0),
            0.0
        );
    }

    #[test]
    fn reconcile_image_selection_panel_opens_restores_and_respects_manual_close() {
        use crate::state::ActivePanel;

        let img1 = Some(rocx_contracts::NodeId(101));
        let img2 = Some(rocx_contracts::NodeId(202));
        let mut last_selected = None;
        let mut panel_before = None;

        // Selecting an image when Styles panel was open remembers Styles and opens ImageSettings.
        assert_eq!(
            super::reconcile_image_selection_panel(
                ActivePanel::Styles,
                &mut last_selected,
                &mut panel_before,
                img1,
            ),
            Some(ActivePanel::ImageSettings)
        );
        assert_eq!(last_selected, img1);
        assert_eq!(panel_before, Some(ActivePanel::Styles));

        // Staying on img1 after user closes sidebar (`ActivePanel::None`) keeps it closed.
        assert_eq!(
            super::reconcile_image_selection_panel(
                ActivePanel::None,
                &mut last_selected,
                &mut panel_before,
                img1,
            ),
            None
        );

        // Selecting a different image re-opens ImageSettings.
        assert_eq!(
            super::reconcile_image_selection_panel(
                ActivePanel::None,
                &mut last_selected,
                &mut panel_before,
                img2,
            ),
            Some(ActivePanel::ImageSettings)
        );

        // Clearing selection when ImageSettings is open restores the remembered Styles panel.
        assert_eq!(
            super::reconcile_image_selection_panel(
                ActivePanel::ImageSettings,
                &mut last_selected,
                &mut panel_before,
                None,
            ),
            Some(ActivePanel::Styles)
        );
        assert_eq!(last_selected, None);
        assert_eq!(panel_before, None);

        // If user switched manually to Navigation while image was selected, deselecting keeps Navigation.
        assert_eq!(
            super::reconcile_image_selection_panel(
                ActivePanel::None,
                &mut last_selected,
                &mut panel_before,
                img1,
            ),
            Some(ActivePanel::ImageSettings)
        );
        assert_eq!(
            super::reconcile_image_selection_panel(
                ActivePanel::Navigation,
                &mut last_selected,
                &mut panel_before,
                None,
            ),
            None
        );
        assert_eq!(panel_before, None);
    }

    #[test]
    fn selected_picture_node_for_sidebar_and_picture_tab_exclude_ole_and_media_cards() {
        use rocx_commands::{ContextKind, RIBBON_TABS, SessionConfig};
        use rocx_contracts::NodeId;

        let pic_tab = RIBBON_TABS
            .iter()
            .find(|t| t.context == Some(ContextKind::Picture))
            .expect("Picture ribbon tab");
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        let img = session
            .execute_command(CommandRequest::new(
                CommandId::new("image.insert").unwrap(),
                json!({ "bytesBase64": png_b64, "contentType": "image/png" }),
            ))
            .expect("insert image");
        let pic_id = NodeId(img.data["drawingId"].as_u64().unwrap());
        let mut sel = session.selection().clone();
        sel.set_selected_drawing(Some(pic_id));
        session.set_selection(sel).unwrap();
        assert_eq!(
            super::selected_picture_node_for_sidebar(&session),
            Some(pic_id)
        );
        assert!(crate::chrome_router::ribbon_tab_visible(pic_tab, &session));

        // Selecting an inert <w:object> must suppress ImageSettings sidebar and Picture tab.
        let p0 = session.ordered_selection().start.paragraph_id;
        let ole = session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.oleObject").unwrap(),
                json!({
                    "filename": "memo.pdf",
                    "bytesBase64": "JVBERi0xLjQK",
                    "paragraphId": p0.0,
                    "offset": 0,
                }),
            ))
            .expect("insert ole");
        let ole_id = NodeId(ole.data["nodeId"].as_u64().unwrap());
        let mut ole_sel = session.selection().clone();
        ole_sel.set_selected_drawing(Some(ole_id));
        session.set_selection(ole_sel).unwrap();
        assert_eq!(super::selected_picture_node_for_sidebar(&session), None);
        assert!(!crate::chrome_router::ribbon_tab_visible(pic_tab, &session));

        // Selecting an online media card must also suppress ImageSettings sidebar and Picture tab.
        let online = session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.media").unwrap(),
                json!({ "url": "https://example.com/clip.mp4", "title": "Clip" }),
            ))
            .expect("insert online media");
        let media_id = NodeId(online.data["nodeId"].as_u64().unwrap());
        let mut media_sel = session.selection().clone();
        media_sel.set_selected_drawing(Some(media_id));
        session.set_selection(media_sel).unwrap();
        assert_eq!(super::selected_picture_node_for_sidebar(&session), None);
        assert!(!crate::chrome_router::ribbon_tab_visible(pic_tab, &session));
    }

    #[test]
    fn reconcile_image_selection_layout_and_escape_preserve_opposite_dock() {
        use rocx_contracts::{NodeId, PaneDockSide};

        use crate::state::ActivePanel;
        use crate::ui::ribbon::NavigationTabKind;
        use crate::ui::side_panes::{PaneDockLayout, open_panel_in_dock};

        let mut layout = PaneDockLayout::default();
        open_panel_in_dock(&mut layout, ActivePanel::Navigation, PaneDockSide::Left);
        open_panel_in_dock(&mut layout, ActivePanel::Comments, PaneDockSide::Right);

        let mut last_selected = None;
        let mut panel_before = None;
        assert!(super::reconcile_image_selection_layout(
            &mut layout,
            &mut last_selected,
            &mut panel_before,
            Some(NodeId(10)),
        ));
        assert_eq!(layout.left, ActivePanel::Navigation);
        assert_eq!(layout.right, ActivePanel::ImageSettings);
        assert_eq!(panel_before, Some(ActivePanel::Comments));

        assert!(super::reconcile_image_selection_layout(
            &mut layout,
            &mut last_selected,
            &mut panel_before,
            None,
        ));
        assert_eq!(layout.left, ActivePanel::Navigation);
        assert_eq!(layout.right, ActivePanel::Comments);
        assert_eq!(panel_before, None);

        // Escape in Find mode closes only Left Navigation while keeping Right Comments open.
        let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-dual-esc-test"));
        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        state.open_panel_in_dock(ActivePanel::Navigation, PaneDockSide::Left);
        state.open_panel_in_dock(ActivePanel::Comments, PaneDockSide::Right);
        let mut nav_tab = NavigationTabKind::Find;
        assert!(super::handle_workspace_escape_action(
            &mut state,
            &mut nav_tab
        ));
        assert_eq!(state.chrome.pane_layout.left, ActivePanel::None);
        assert_eq!(state.chrome.pane_layout.right, ActivePanel::Comments);
        assert!(state.session.comments_pane_open());
        assert_eq!(nav_tab, NavigationTabKind::Headings);
    }

    #[test]
    fn canvas_paint_options_forwards_show_paragraph_marks() {
        let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-canvas-marks-test"));
        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        assert!(!state.chrome.show_paragraph_marks);
        assert!(!super::canvas_paint_options(&state).show_formatting_marks);

        state.chrome.show_paragraph_marks = true;
        assert!(super::canvas_paint_options(&state).show_formatting_marks);
    }

    #[test]
    fn canvas_paint_options_resolves_document_page_background_color() {
        let profile =
            ProfilePaths::from_root(std::env::temp_dir().join("rocx-canvas-bgcolor-test"));
        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        assert_eq!(
            super::canvas_paint_options(&state).paper_color,
            super::Rgba8::WHITE
        );

        state
            .session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("design.pageColor").unwrap(),
                serde_json::json!({ "color": "#DDEBF7" }),
            ))
            .unwrap();
        assert_eq!(
            super::canvas_paint_options(&state).paper_color,
            super::Rgba8::rgb(0xDD, 0xEB, 0xF7)
        );

        state
            .session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("design.pageColor").unwrap(),
                serde_json::json!({ "color": "clear" }),
            ))
            .unwrap();
        assert_eq!(
            super::canvas_paint_options(&state).paper_color,
            super::Rgba8::WHITE
        );
    }

    #[test]
    fn split_view_heights_clamp_ratios_and_route_active_pane_focus() {
        use crate::state::SplitPaneFocus;

        // 0.0 and NaN safely default to 0.50; 0.20..=0.80 clamp; small/zero viewports stay non-negative.
        assert_eq!(
            super::compute_split_heights(806.0, 0.0, 6.0),
            (400.0, 400.0)
        );
        assert_eq!(
            super::compute_split_heights(806.0, f32::NAN, 6.0),
            (400.0, 400.0)
        );
        assert_eq!(
            super::compute_split_heights(806.0, 0.20, 6.0),
            (160.0, 640.0)
        );
        assert_eq!(
            super::compute_split_heights(806.0, 0.50, 6.0),
            (400.0, 400.0)
        );
        assert_eq!(
            super::compute_split_heights(806.0, 0.80, 6.0),
            (640.0, 160.0)
        );
        assert_eq!(
            super::compute_split_heights(806.0, 1.0, 6.0),
            (640.0, 160.0)
        );
        assert_eq!(super::compute_split_heights(4.0, 0.50, 6.0), (0.0, 0.0));
        assert_eq!(super::compute_split_heights(0.0, 0.50, 6.0), (0.0, 0.0));

        // Scroll handle routing switches active pane without disturbing opposite pane offset.
        let top_scroll = gpui_kit::ScrollHandle::new();
        let bottom_scroll = gpui_kit::ScrollHandle::new();
        top_scroll.set_offset(gpui_kit::point(gpui_kit::px(0.0), gpui_kit::px(-120.0)));
        bottom_scroll.set_offset(gpui_kit::point(gpui_kit::px(0.0), gpui_kit::px(-480.0)));

        let routed_top = super::select_split_scroll_handle(
            true,
            SplitPaneFocus::Top,
            &top_scroll,
            &bottom_scroll,
        );
        assert_eq!(f32::from(routed_top.offset().y), -120.0);

        let routed_bottom = super::select_split_scroll_handle(
            true,
            SplitPaneFocus::Bottom,
            &top_scroll,
            &bottom_scroll,
        );
        assert_eq!(f32::from(routed_bottom.offset().y), -480.0);
        routed_bottom.set_offset(gpui_kit::point(gpui_kit::px(0.0), gpui_kit::px(-600.0)));
        assert_eq!(f32::from(top_scroll.offset().y), -120.0);
        assert_eq!(f32::from(bottom_scroll.offset().y), -600.0);
    }

    #[test]
    fn split_bottom_pane_geometry_and_textbox_badges_respect_bottom_dimensions_and_bands() {
        use std::collections::BTreeMap;

        use rocx_contracts::PageSpreadMode;

        use crate::ui::canvas::{
            DocumentViewportGeometry, RULER_THICKNESS_PX, ViewportLayoutConfig,
        };
        use crate::ui::canvas_interaction::extract_visible_textbox_badges;

        let bot_scroll = gpui_kit::ScrollHandle::new();
        assert_eq!(
            super::resolve_split_bottom_dimensions(&bot_scroll, 980.0, 600.0, true),
            (980.0 + RULER_THICKNESS_PX, 300.0)
        );
        assert_eq!(
            super::resolve_split_bottom_dimensions(&bot_scroll, 980.0, 600.0, false),
            (980.0, 300.0)
        );

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let header_p = session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("insert.headerFooter").unwrap(),
                serde_json::json!({
                    "action": "enter",
                    "kind": "header",
                    "type": "default",
                    "sectionIndex": 0,
                    "createIfMissing": true
                }),
            ))
            .is_ok();
        assert!(header_p);
        let h_tb1 = session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("insert.textBox").unwrap(),
                serde_json::json!({ "widthEmu": 914_400, "heightEmu": 228_600, "text": "Header box" }),
            ))
            .unwrap();
        let h_tb2 = session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("insert.textBox").unwrap(),
                serde_json::json!({ "widthEmu": 914_400, "heightEmu": 228_600 }),
            ))
            .unwrap();
        let h_id1 = h_tb1.data["drawingId"].as_u64().unwrap();
        let h_id2 = h_tb2.data["drawingId"].as_u64().unwrap();
        session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("shape.linkTextBox").unwrap(),
                serde_json::json!({ "sourceDrawingId": h_id1, "targetDrawingId": h_id2 }),
            ))
            .unwrap();
        session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("insert.headerFooter").unwrap(),
                serde_json::json!({ "action": "close" }),
            ))
            .unwrap();
        let b_tb1 = session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("insert.textBox").unwrap(),
                serde_json::json!({ "widthEmu": 914_400, "heightEmu": 457_200, "text": "Body box" }),
            ))
            .unwrap();
        let b_tb2 = session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("insert.textBox").unwrap(),
                serde_json::json!({ "widthEmu": 914_400, "heightEmu": 457_200 }),
            ))
            .unwrap();
        let b_id1 = b_tb1.data["drawingId"].as_u64().unwrap();
        let b_id2 = b_tb2.data["drawingId"].as_u64().unwrap();
        session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("shape.linkTextBox").unwrap(),
                serde_json::json!({ "sourceDrawingId": b_id1, "targetDrawingId": b_id2 }),
            ))
            .unwrap();

        let layout = session.ensure_layout().unwrap().clone();
        let full_geom = DocumentViewportGeometry::from_layout(&layout, 1000.0, 1.0, 1.0);
        let full_band: BTreeMap<usize, (f64, f64)> = full_geom
            .pages
            .iter()
            .map(|p| (p.page_index, (p.visible_y_min_pt, p.visible_y_max_pt)))
            .collect();
        let full_badges = extract_visible_textbox_badges(&layout, &[0], &full_band, 1.0);
        assert!(full_badges.iter().any(|b| b.drawing_id.0 == h_id1));
        assert!(full_badges.iter().any(|b| b.drawing_id.0 == b_id1));

        // Simulate Hide Whitespace / banded bottom-pane geometry clipping header margin out.
        let hide_cfg = ViewportLayoutConfig {
            spread_mode: PageSpreadMode::SinglePage,
            hide_whitespace: true,
            is_rtl: false,
            forced_columns: None,
        };
        let bot_geom =
            DocumentViewportGeometry::from_layout_with_config(&layout, 1020.0, 1.0, 1.0, hide_cfg);
        assert!((bot_geom.total_width_px - 1020.0).abs() < 1e-6);
        let bot_band: BTreeMap<usize, (f64, f64)> = bot_geom
            .pages
            .iter()
            .map(|p| (p.page_index, (p.visible_y_min_pt, p.visible_y_max_pt)))
            .collect();
        let bot_badges = extract_visible_textbox_badges(&layout, &[0], &bot_band, 1.0);
        assert!(
            !bot_badges
                .iter()
                .any(|b| b.drawing_id.0 == h_id1 || b.drawing_id.0 == h_id2),
            "off-band header linked textbox badges must be excluded when header margin is clipped"
        );
        assert!(
            bot_badges.iter().any(|b| b.drawing_id.0 == b_id1),
            "in-band body linked textbox badge must be retained"
        );
    }

    #[test]
    fn read_mode_blocks_canvas_editing_and_escape_exits_full_screen() {
        let profile =
            ProfilePaths::from_root(std::env::temp_dir().join("rocx-read-mode-escape-test"));
        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );

        assert!(!super::canvas_interaction::is_canvas_read_only(
            &state.session
        ));
        assert!(super::canvas::canvas_accepts_text_input(&state.session));

        state
            .session
            .set_view_mode(rocx_contracts::DocumentViewMode::WebLayout);
        state.sync_chrome_from_session();

        state
            .session
            .set_view_mode(rocx_contracts::DocumentViewMode::ReadMode);
        state.sync_chrome_from_session();
        assert!(super::canvas_interaction::is_canvas_read_only(
            &state.session
        ));
        assert!(!super::canvas::canvas_accepts_text_input(&state.session));
        assert_eq!(
            state.chrome.pre_read_view_mode,
            rocx_contracts::DocumentViewMode::WebLayout
        );

        state
            .session
            .set_view_mode(rocx_contracts::DocumentViewMode::PrintPreview);
        state.sync_chrome_from_session();
        assert!(super::canvas_interaction::is_canvas_read_only(
            &state.session
        ));
        assert!(!super::canvas::canvas_accepts_text_input(&state.session));

        // Escape exits Full-Screen first, then ReadMode/PrintPreview restoring pre_read_view_mode.
        state
            .session
            .set_view_mode(rocx_contracts::DocumentViewMode::ReadMode);
        state.session.set_full_screen(true);
        state.sync_chrome_from_session();
        let mut nav_tab = crate::ui::ribbon::NavigationTabKind::Headings;

        assert!(super::handle_workspace_escape_action(
            &mut state,
            &mut nav_tab
        ));
        assert!(!state.session.full_screen());
        assert!(!state.chrome.full_screen);
        assert_eq!(
            state.session.view_mode(),
            rocx_contracts::DocumentViewMode::ReadMode
        );

        assert!(super::handle_workspace_escape_action(
            &mut state,
            &mut nav_tab
        ));
        assert_eq!(
            state.session.view_mode(),
            rocx_contracts::DocumentViewMode::WebLayout
        );
    }

    #[test]
    fn split_view_suspends_in_read_and_preview_and_restores_in_edit_modes() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert!(!super::is_split_view_rendered(&session));

        session.set_split_view(true);
        assert!(super::is_split_view_rendered(&session));

        for suspended in [
            rocx_contracts::DocumentViewMode::ReadMode,
            rocx_contracts::DocumentViewMode::PrintPreview,
            rocx_contracts::DocumentViewMode::Outline,
        ] {
            session.set_view_mode(suspended);
            assert!(session.split_view());
            assert!(!super::is_split_view_rendered(&session), "{suspended:?}");
        }

        for editable in [
            rocx_contracts::DocumentViewMode::PrintLayout,
            rocx_contracts::DocumentViewMode::WebLayout,
            rocx_contracts::DocumentViewMode::Draft,
        ] {
            session.set_view_mode(editable);
            assert!(session.split_view());
            assert!(super::is_split_view_rendered(&session), "{editable:?}");
        }

        assert!((super::compute_split_ratio_from_pointer(100.0, 800.0, 500.0) - 0.50).abs() < 1e-6);
        assert!((super::compute_split_ratio_from_pointer(100.0, 800.0, 50.0) - 0.20).abs() < 1e-6);
        assert!(
            (super::compute_split_ratio_from_pointer(100.0, 800.0, 1200.0) - 0.80).abs() < 1e-6
        );
        assert!((super::compute_split_ratio_from_pointer(100.0, 0.0, 500.0) - 0.50).abs() < 1e-6);
        assert!(
            (super::compute_split_ratio_from_pointer(100.0, 800.0, f32::NAN) - 0.50).abs() < 1e-6
        );

        // Side-by-side split suspends in Read/Preview/Outline and restores in editable modes.
        let mut sbs_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert_eq!(
            super::rendered_split_view_mode(&sbs_session),
            rocx_contracts::SplitViewMode::None
        );
        sbs_session.set_split_view_mode(rocx_contracts::SplitViewMode::SideBySide);
        assert_eq!(
            super::rendered_split_view_mode(&sbs_session),
            rocx_contracts::SplitViewMode::SideBySide
        );
        for suspended in [
            rocx_contracts::DocumentViewMode::ReadMode,
            rocx_contracts::DocumentViewMode::PrintPreview,
            rocx_contracts::DocumentViewMode::Outline,
        ] {
            sbs_session.set_view_mode(suspended);
            assert_eq!(
                super::rendered_split_view_mode(&sbs_session),
                rocx_contracts::SplitViewMode::None
            );
        }
        sbs_session.set_view_mode(rocx_contracts::DocumentViewMode::PrintLayout);
        assert_eq!(
            super::rendered_split_view_mode(&sbs_session),
            rocx_contracts::SplitViewMode::SideBySide
        );

        let sec_scroll = gpui_kit::ScrollHandle::new();
        assert_eq!(
            super::resolve_split_side_by_side_dimensions(
                &sec_scroll,
                super::SideBySideFallbackDims {
                    container_w_px: 1006.0,
                    split_ratio: 0.50,
                    splitter_px: 6.0,
                    primary_vp_w: 462.0,
                    primary_vp_h: 700.0,
                    show_ruler: true,
                },
            ),
            (
                500.0 - crate::ui::canvas::RULER_THICKNESS_PX - crate::ui::canvas::SCROLLBAR_THICKNESS_PX,
                700.0
            )
        );
        assert_eq!(
            super::resolve_split_side_by_side_dimensions(
                &sec_scroll,
                super::SideBySideFallbackDims {
                    container_w_px: 1006.0,
                    split_ratio: 0.30,
                    splitter_px: 6.0,
                    primary_vp_w: 280.0,
                    primary_vp_h: 700.0,
                    show_ruler: false,
                },
            ),
            (700.0 - crate::ui::canvas::SCROLLBAR_THICKNESS_PX, 700.0)
        );
        assert_eq!(
            super::resolve_split_side_by_side_dimensions(
                &sec_scroll,
                super::SideBySideFallbackDims {
                    container_w_px: 0.0,
                    split_ratio: 0.50,
                    splitter_px: 6.0,
                    primary_vp_w: 400.0,
                    primary_vp_h: 0.0,
                    show_ruler: true,
                },
            ),
            (400.0, 1.0)
        );

        // Disabling DesktopPublishing closes SideBySide split mode cleanly.
        let profile = ProfilePaths::from_root(
            std::env::temp_dir().join("rocx-sbs-feature-visibility-test"),
        );
        let mut sbs_state = DocumentWindowState::from_startup(
            sbs_session,
            profile,
            DesktopSettings::default(),
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            true,
        );
        sbs_state.chrome.feature_visibility = crate::feature_groups::FeatureVisibility::minimal();
        sbs_state.reconcile_hidden_features();
        assert_eq!(
            sbs_state.session.split_view_mode(),
            rocx_contracts::SplitViewMode::None
        );
        assert!(!sbs_state.chrome.split_view);
    }

    #[test]
    fn escape_priority_closes_dialog_find_fullscreen_readmode_in_order() {
        use crate::state::ActivePanel;
        use crate::ui::ribbon::NavigationTabKind;

        let profile =
            ProfilePaths::from_root(std::env::temp_dir().join("rocx-escape-priority-test"));
        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        state
            .session
            .set_chrome_mode(rocx_commands::ChromeMode::ClassicMenus);
        state.sync_chrome_from_session();
        assert!(super::should_activate_classic_f10(&state.chrome));

        state
            .session
            .set_view_mode(rocx_contracts::DocumentViewMode::Draft);
        state.sync_chrome_from_session();
        state
            .session
            .set_view_mode(rocx_contracts::DocumentViewMode::ReadMode);
        state.session.set_full_screen(true);
        state.sync_chrome_from_session();
        assert!(!super::should_activate_classic_f10(&state.chrome));

        state.chrome.active_panel = ActivePanel::Navigation;
        let mut nav_tab = NavigationTabKind::Find;
        state.chrome.active_dialog = ActiveDialog::About;

        // 1. Modal dialog closes first.
        assert!(super::handle_workspace_escape_action(
            &mut state,
            &mut nav_tab
        ));
        assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
        assert_eq!(state.chrome.active_panel, ActivePanel::Navigation);
        assert!(state.session.full_screen());

        // 2. Find navigation pane closes second.
        assert!(super::handle_workspace_escape_action(
            &mut state,
            &mut nav_tab
        ));
        assert_eq!(state.chrome.active_panel, ActivePanel::None);
        assert!(state.session.full_screen());

        // 3. Full-Screen exits third.
        assert!(super::handle_workspace_escape_action(
            &mut state,
            &mut nav_tab
        ));
        assert!(!state.session.full_screen());
        assert_eq!(
            state.session.view_mode(),
            rocx_contracts::DocumentViewMode::ReadMode
        );

        // 4. ReadMode exits fourth, restoring Draft.
        assert!(super::handle_workspace_escape_action(
            &mut state,
            &mut nav_tab
        ));
        assert_eq!(
            state.session.view_mode(),
            rocx_contracts::DocumentViewMode::Draft
        );
        assert!(super::should_activate_classic_f10(&state.chrome));

        // 5. Nothing left to exit -> returns false.
        assert!(!super::handle_workspace_escape_action(
            &mut state,
            &mut nav_tab
        ));
    }

    #[test]
    fn print_preview_enforces_print_layout_strips_marks_restores_prior_view_and_skips_persisting() {
        let root = std::env::temp_dir().join("rocx-print-preview-state-test");
        let _ = std::fs::remove_dir_all(&root);
        let profile = ProfilePaths::from_root(root.clone());
        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );

        state.chrome.show_paragraph_marks = true;
        state
            .session
            .set_view_mode(rocx_contracts::DocumentViewMode::WebLayout);
        state.sync_chrome_from_session();

        // Normal mode preserves paragraph marks.
        assert!(super::canvas_paint_options(&state).show_formatting_marks);

        // Enter PrintPreview from WebLayout.
        state
            .session
            .set_view_mode(rocx_contracts::DocumentViewMode::PrintPreview);
        state.sync_chrome_from_session();
        assert_eq!(
            state.chrome.print_preview.previous_view_mode,
            rocx_contracts::DocumentViewMode::WebLayout
        );
        assert!(!super::should_activate_classic_f10(&state.chrome));

        // PaintOptions strip formatting marks, squiggles, and selection.
        let opts = super::canvas_paint_options(&state);
        assert!(!opts.show_formatting_marks);
        assert!(!opts.include_proofing_squiggles);
        assert!(opts.include_selection_highlights.is_empty());

        // Persisting settings while in PrintPreview must NOT save PrintPreview as startup view_mode.
        state.sync_and_persist_settings().unwrap();
        assert_eq!(
            state.settings.view_mode,
            rocx_contracts::DocumentViewMode::WebLayout
        );
        let reloaded = DesktopSettings::load(&state.profile.settings_path()).unwrap();
        assert_eq!(
            reloaded.view_mode,
            rocx_contracts::DocumentViewMode::WebLayout
        );

        // Escape exits PrintPreview and restores WebLayout.
        let mut nav_tab = crate::ui::ribbon::NavigationTabKind::Headings;
        assert!(super::handle_workspace_escape_action(
            &mut state,
            &mut nav_tab
        ));
        assert_eq!(
            state.session.view_mode(),
            rocx_contracts::DocumentViewMode::WebLayout
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn backstage_template_paths_places_normal_first_and_synthesizes_embedded_fallback_when_absent()
    {
        use std::path::PathBuf;

        let absent = super::order_backstage_template_paths(&[
            PathBuf::from("Alpha.dotx"),
            PathBuf::from("Beta.dotx"),
        ]);
        assert_eq!(
            absent,
            vec![
                None,
                Some(PathBuf::from("Alpha.dotx")),
                Some(PathBuf::from("Beta.dotx")),
            ]
        );

        let with_normal = super::order_backstage_template_paths(&[
            PathBuf::from("Alpha.dotx"),
            PathBuf::from("Normal.dotx"),
            PathBuf::from("Zeta.dotx"),
        ]);
        assert_eq!(
            with_normal,
            vec![
                Some(PathBuf::from("Normal.dotx")),
                Some(PathBuf::from("Alpha.dotx")),
                Some(PathBuf::from("Zeta.dotx")),
            ]
        );
    }

    #[test]
    fn backstage_template_card_subtitle_formats_builtin_gallery_metadata_and_preserves_custom_paths() {
        use std::path::PathBuf;

        let en_resume = PathBuf::from(r"C:\Profile\Templates\en\Modern-Resume.dotx");
        assert_eq!(
            super::backstage_template_card_subtitle(&en_resume, "en"),
            "Career · Letter"
        );

        let de_resume = PathBuf::from(r"C:\Profile\Templates\de\Moderner-Lebenslauf.dotx");
        assert_eq!(
            super::backstage_template_card_subtitle(&de_resume, "de"),
            "Karriere · A4"
        );

        let ja_cert = PathBuf::from(r"C:\Profile\Templates\ja\表彰状.dotx");
        assert_eq!(
            super::backstage_template_card_subtitle(&ja_cert, "ja"),
            "表彰 · A4 横"
        );

        let custom = PathBuf::from(r"C:\Profile\Templates\en\MyCustom.dotx");
        assert_eq!(
            super::backstage_template_card_subtitle(&custom, "en"),
            custom.display().to_string()
        );
    }

    #[test]
    fn live_preview_paint_and_tile_caches_remain_isolated_from_committed_tiles() {
        use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
        use rocx_contracts::{CommandId, RevisionId};

        use crate::tile_cache::{PagePaintCache, TileCache, TileKey};
        use crate::ui::live_preview::{LivePreviewState, LivePreviewTarget};

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").expect("cmd"),
                serde_json::json!({ "text": "Live preview cache isolation" }),
            ))
            .expect("insert text");
        session.ensure_layout().expect("layout");

        let committed_rev = session.snapshot().revision;
        let committed_layout = session.cached_layout().cloned().expect("layout");
        let mut committed_paint = PagePaintCache::default();
        let paint_opts = crate::ui::print_preview::print_preview_paint_options(super::Rgba8::WHITE);
        committed_paint
            .ensure_painted(
                committed_rev,
                &committed_layout,
                session.package(),
                session.fonts(),
                &paint_opts,
            )
            .expect("paint committed");
        let committed_hash = committed_paint.page_hashes()[0];
        let mut committed_tiles = TileCache::default();
        let committed_key = TileKey {
            page_index: 0,
            content_hash: committed_hash,
            scale_key_milli: 1000,
            col: 0,
            row: 0,
            clip_y_band_px: (0, 0),
        };
        let dummy_rgba = image::RgbaImage::from_raw(2, 2, vec![255; 16]).expect("rgba");
        let dummy_img = std::sync::Arc::new(gpui_kit::RenderImage::new(vec![image::Frame::new(
            dummy_rgba,
        )]));
        committed_tiles.insert_image(committed_key, 16, dummy_img);

        let mut live_preview = LivePreviewState::default();
        assert!(live_preview.apply(
            &session,
            LivePreviewTarget::TextColor {
                hex: Some("C00000".to_owned()),
            },
        ));
        let prev_pkg = live_preview.preview_package.as_ref().expect("preview pkg");
        let prev_layout = live_preview
            .preview_layout
            .as_ref()
            .expect("preview layout");
        let mut preview_paint = PagePaintCache::default();
        preview_paint
            .ensure_painted(
                RevisionId(live_preview.preview_generation),
                prev_layout,
                prev_pkg,
                session.fonts(),
                &paint_opts,
            )
            .expect("paint preview");
        assert_ne!(preview_paint.page_hashes()[0], committed_hash);

        let mut preview_tiles = TileCache::with_budget(16 * 1024 * 1024);
        assert!(live_preview.clear());
        preview_paint.clear();
        preview_tiles.clear();

        // Committed tiles and hashes stay completely warm for instant restoration.
        assert!(committed_tiles.contains(&committed_key));
        assert_eq!(committed_paint.page_hashes()[0], committed_hash);
    }

    #[test]
    fn root_workspace_view_shortcuts_ignore_open_backstage_and_dialogs() {
        use gpui_kit::{Keystroke, Modifiers};
        use rocx_commands::KeyPlatform;

        let profile =
            ProfilePaths::from_root(std::env::temp_dir().join("rocx-root-shortcut-guard-test"));
        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let ctrl_shift = Modifiers {
            control: true,
            shift: true,
            ..Modifiers::default()
        };
        let ks_fullscreen = Keystroke {
            modifiers: ctrl_shift,
            key: "j".to_owned(),
            key_char: None,
        };
        let ks_print_preview = Keystroke {
            modifiers: ctrl_shift,
            key: "o".to_owned(),
            key_char: None,
        };

        // Closed Backstage & no dialog -> both workspace shortcuts resolve.
        assert_eq!(
            super::resolve_root_workspace_shortcut_slot(
                &state.chrome,
                &ks_fullscreen,
                KeyPlatform::Windows
            ),
            Some("view.fullScreen")
        );
        assert_eq!(
            super::resolve_root_workspace_shortcut_slot(
                &state.chrome,
                &ks_print_preview,
                KeyPlatform::Windows
            ),
            Some("view.printPreview")
        );

        // Open Backstage -> both blocked.
        state.chrome.backstage_open = true;
        assert_eq!(
            super::resolve_root_workspace_shortcut_slot(
                &state.chrome,
                &ks_fullscreen,
                KeyPlatform::Windows
            ),
            None
        );
        assert_eq!(
            super::resolve_root_workspace_shortcut_slot(
                &state.chrome,
                &ks_print_preview,
                KeyPlatform::Windows
            ),
            None
        );

        // Closed Backstage + open modal dialog -> both blocked.
        state.chrome.backstage_open = false;
        state.chrome.active_dialog = ActiveDialog::About;
        assert_eq!(
            super::resolve_root_workspace_shortcut_slot(
                &state.chrome,
                &ks_fullscreen,
                KeyPlatform::Windows
            ),
            None
        );
        assert_eq!(
            super::resolve_root_workspace_shortcut_slot(
                &state.chrome,
                &ks_print_preview,
                KeyPlatform::Windows
            ),
            None
        );
        state.chrome.active_dialog = ActiveDialog::FindReplace { replace: false };
        assert_eq!(
            super::resolve_root_workspace_shortcut_slot(
                &state.chrome,
                &ks_print_preview,
                KeyPlatform::Windows
            ),
            None
        );

        // Non-root shortcuts (e.g., Ctrl+B) are ignored regardless of dialog state.
        state.chrome.active_dialog = ActiveDialog::None;
        let ks_bold = Keystroke {
            modifiers: Modifiers {
                control: true,
                ..Modifiers::default()
            },
            key: "b".to_owned(),
            key_char: None,
        };
        assert_eq!(
            super::resolve_root_workspace_shortcut_slot(
                &state.chrome,
                &ks_bold,
                KeyPlatform::Windows
            ),
            None
        );
    }

    #[test]
    fn select_outline_row_selects_table_first_paragraph_and_enables_move() {
        use rocx_commands::{EditorSession, SessionConfig, execute_slot};

        use crate::ui::outline_view::{
            OutlineViewState, build_outline_rows_localized, resolve_selected_outline_row_id,
        };

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").expect("cmd"),
                serde_json::json!({ "text": "Intro paragraph" }),
            ))
            .expect("insert text");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("table.insert").expect("cmd"),
                serde_json::json!({ "rows": 2, "cols": 2 }),
            ))
            .expect("insert table");
        // Move caret back to first body paragraph so table is NOT initially selected.
        let body = session
            .package()
            .main_part()
            .root
            .children
            .iter()
            .find_map(|n| n.as_element().filter(|e| e.is_wml("body")))
            .expect("body");
        let first_para_id = body
            .children
            .iter()
            .find_map(|n| {
                n.as_element()
                    .filter(|e| e.kind == rocx_store::NodeKind::Paragraph)
            })
            .expect("first para")
            .id;
        assert!(super::select_outline_row_in_session(
            &mut session,
            first_para_id
        ));
        assert!(!super::select_outline_row_in_session(
            &mut session,
            rocx_contracts::NodeId(999_999)
        ));

        let rows = build_outline_rows_localized(
            session.package(),
            &OutlineViewState::default(),
            session.locale(),
        );
        let tbl_row = rows.iter().find(|r| r.is_table).expect("table outline row");
        let tbl_id = tbl_row.node_id;

        // Selecting the <w:tbl> outline row must select its first cell paragraph and project back to tbl_id.
        assert!(
            super::select_outline_row_in_session(&mut session, tbl_id),
            "select_outline_row_in_session must accept NodeKind::Table"
        );
        assert_ne!(
            session.ordered_selection().start.paragraph_id,
            first_para_id
        );
        assert_eq!(
            resolve_selected_outline_row_id(&session, &rows),
            Some(tbl_id)
        );

        // Consecutive outline.moveUp and outline.moveDown must move <w:tbl> and keep tbl_id selected.
        let move_res = execute_slot(&mut session, "outline.moveUp", None).expect("moveUp table");
        assert!(move_res.changed);
        let rows_after = build_outline_rows_localized(
            session.package(),
            &OutlineViewState::default(),
            session.locale(),
        );
        assert!(rows_after[0].is_table);
        assert_eq!(rows_after[0].node_id, tbl_id);
        assert_eq!(
            resolve_selected_outline_row_id(&session, &rows_after),
            Some(tbl_id)
        );

        let down_res =
            execute_slot(&mut session, "outline.moveDown", None).expect("moveDown table");
        assert!(down_res.changed);
        let rows_restored = build_outline_rows_localized(
            session.package(),
            &OutlineViewState::default(),
            session.locale(),
        );
        assert!(rows_restored[1].is_table);
        assert_eq!(rows_restored[1].node_id, tbl_id);
        assert_eq!(
            resolve_selected_outline_row_id(&session, &rows_restored),
            Some(tbl_id)
        );
    }

    #[test]
    fn ui_theme_preference_resolves_light_dark_and_contrast_dark_tokens() {
        use gpui_kit::component::Theme;
        use rocx_contracts::DocumentViewMode;

        use super::canvas_paint_options_for_package;
        use crate::ui::print_preview::print_preview_paint_options;
        use crate::ui::theme::{DocumentSurfaceTokens, euro_office_theme_palette};

        let (light, dark, contrast_dark) = euro_office_theme_palette();
        assert_eq!(light.name.as_ref(), "Euro-Office Light");
        assert_eq!(dark.name.as_ref(), "Euro-Office Dark");
        assert_eq!(contrast_dark.name.as_ref(), "Euro-Office Contrast Dark");
        assert!(!light.mode.is_dark());
        assert!(dark.mode.is_dark());
        assert!(contrast_dark.mode.is_dark());

        let mut hc_theme = Theme::default();
        hc_theme.apply_config(&contrast_dark);
        let mut soft_dark_theme = Theme::default();
        soft_dark_theme.apply_config(&dark);
        assert!(hc_theme.background.l < soft_dark_theme.background.l);
        assert!(hc_theme.foreground.l > soft_dark_theme.foreground.l);

        let light_surface = DocumentSurfaceTokens::for_surface(false, false);
        assert!(light_surface.paper_bg.l > 0.99);
        let dark_chrome_white_paper = DocumentSurfaceTokens::for_surface(true, false);
        assert!(dark_chrome_white_paper.paper_bg.l > 0.99);

        let dark_canvas_surface = DocumentSurfaceTokens::for_surface(true, true);
        let rgb_paper = dark_canvas_surface.paper_bg.to_rgb();
        assert!((rgb_paper.r - f32::from(0x1E_u8) / 255.0).abs() < 0.02);
        assert!((rgb_paper.g - f32::from(0x1E_u8) / 255.0).abs() < 0.02);
        assert!((rgb_paper.b - f32::from(0x1E_u8) / 255.0).abs() < 0.02);
        assert!(dark_canvas_surface.caret.l > 0.85);

        let mut state = DocumentWindowState::from_startup(
            EditorSession::new_blank(SessionConfig::default()).unwrap(),
            ProfilePaths::from_root(std::env::temp_dir().join("rocx-ui-theme-dark-canvas")),
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        state.session.set_dark_canvas(true);
        state.sync_chrome_from_session();

        let canvas_opts = canvas_paint_options_for_package(&state, state.session.package());
        assert!(canvas_opts.dark_canvas);

        rocx_commands::execute_slot(&mut state.session, "view.printPreview", None).unwrap();
        assert_eq!(state.session.view_mode(), DocumentViewMode::PrintPreview);
        let preview_opts = canvas_paint_options_for_package(&state, state.session.package());
        assert!(!preview_opts.dark_canvas);
        assert!(!print_preview_paint_options(Rgba8::WHITE).dark_canvas);
    }

    #[test]
    fn canvas_paint_options_forward_visual_aids_and_isolate_print_preview() {
        use rocx_contracts::{DocumentViewMode, GridConfig};
        use rocx_paint_ir::{Rgba8, VisualAidPaintConfig};
        use rocx_store::TemplateUpdateOutcome;

        use crate::profile::{DesktopSettings, ProfilePaths};
        use crate::state::DocumentWindowState;
        use crate::ui::canvas_paint_options_for_package;
        use crate::ui::print_preview::print_preview_paint_options;

        let mut state = DocumentWindowState::from_startup(
            EditorSession::new_blank(SessionConfig::default()).unwrap(),
            ProfilePaths::from_root(std::env::temp_dir().join("rocx-ui-visual-aids-isolation")),
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        state.session.set_show_gridlines(true);
        state.session.set_show_baseline_grid(true);
        state.session.set_show_boundaries(true);
        state.session.set_show_style_spotlight(true);
        let _ = state
            .session
            .set_grid_config(GridConfig::new(24.0, 16.0).unwrap())
            .unwrap();
        state.sync_chrome_from_session();

        let canvas_opts = canvas_paint_options_for_package(&state, state.session.package());
        assert!(canvas_opts.visual_aids.show_gridlines);
        assert!(canvas_opts.visual_aids.show_baseline_grid);
        assert!(canvas_opts.visual_aids.show_text_boundaries);
        assert!(canvas_opts.visual_aids.show_table_boundaries);
        assert!(canvas_opts.visual_aids.show_break_labels);
        assert!(canvas_opts.visual_aids.show_style_spotlight);
        assert_eq!(canvas_opts.visual_aids.grid_spacing_pt, 24.0);
        assert_eq!(canvas_opts.visual_aids.baseline_step_pt, 16.0);

        rocx_commands::execute_slot(&mut state.session, "view.printPreview", None).unwrap();
        assert_eq!(state.session.view_mode(), DocumentViewMode::PrintPreview);
        let preview_opts = canvas_paint_options_for_package(&state, state.session.package());
        assert_eq!(preview_opts.visual_aids, VisualAidPaintConfig::default());
        assert_eq!(
            print_preview_paint_options(Rgba8::WHITE).visual_aids,
            VisualAidPaintConfig::default()
        );
    }

    #[test]
    fn canvas_redaction_preview_injects_paint_options() {
        use rocx_contracts::CommandId;
        use rocx_paint_ir::{Rgba8, paint_document_layout};
        use rocx_store::TemplateUpdateOutcome;

        use crate::state::DocumentWindowState;
        use crate::ui::{
            apply_redaction_preview_to_paint_options, canvas_paint_options_for_package,
        };

        let mut state = DocumentWindowState::from_startup(
            EditorSession::new_blank(SessionConfig::default()).unwrap(),
            ProfilePaths::from_root(std::env::temp_dir().join("rocx-ui-redact-preview")),
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                serde_json::json!({ "text": "Confidential salary $120,000" }),
            ))
            .unwrap();
        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("redact.findAndMark").unwrap(),
                serde_json::json!({ "query": "$120,000", "style": "black" }),
            ))
            .unwrap();
        let layout = state.session.ensure_layout().unwrap().clone();
        let pkg = state.session.package().clone();

        let mut opts_off = canvas_paint_options_for_package(&state, &pkg);
        apply_redaction_preview_to_paint_options(&mut opts_off, &state, &layout, &pkg, false);
        assert!(!opts_off.redaction_preview_mode);
        assert!(opts_off.redaction_rects.is_empty());

        state.chrome.show_redaction_preview = true;
        let mut opts_on = canvas_paint_options_for_package(&state, &pkg);
        apply_redaction_preview_to_paint_options(&mut opts_on, &state, &layout, &pkg, true);
        assert!(opts_on.redaction_preview_mode);
        assert_eq!(opts_on.redaction_rects.len(), 1);

        let base_pages = paint_document_layout(&layout, &pkg, state.session.fonts(), &opts_off)
            .expect("paint baseline");
        let redacted_pages = paint_document_layout(&layout, &pkg, state.session.fonts(), &opts_on)
            .expect("paint redacted preview");
        assert!(
            redacted_pages[0].commands.len() > base_pages[0].commands.len(),
            "redaction preview overlay should append hatched overlay display commands"
        );
        let _ = Rgba8::WHITE;
    }

    #[test]
    fn image_crop_mode_exits_on_escape_before_fullscreen_and_on_deselection_or_readonly() {
        use rocx_contracts::{CommandId, DocumentViewMode, NodeId};
        use rocx_store::TemplateUpdateOutcome;

        use crate::profile::{DesktopSettings, ProfilePaths};
        use crate::state::DocumentWindowState;

        let mut state = DocumentWindowState::from_startup(
            EditorSession::new_blank(SessionConfig::default()).unwrap(),
            ProfilePaths::from_root(std::env::temp_dir().join("rocx-ui-image-crop-mode")),
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        let img = state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("image.insert").unwrap(),
                json!({
                    "bytesBase64": png_b64,
                    "contentType": "image/png",
                    "widthEmu": 914_400,
                    "heightEmu": 914_400,
                }),
            ))
            .unwrap();
        let did = NodeId(img.data["drawingId"].as_u64().unwrap());
        let mut sel = state.session.selection().clone();
        sel.set_selected_drawing(Some(did));
        state.session.set_selection(sel).unwrap();
        assert!(super::can_toggle_image_crop_mode(&state.session));

        // Escape exits image_crop_mode BEFORE Full-Screen and ReadMode.
        state.session.set_view_mode(DocumentViewMode::PrintLayout);
        state.session.set_full_screen(true);
        state.sync_chrome_from_session();
        state.chrome.image_crop_mode = true;
        let mut nav_tab = crate::ui::ribbon::NavigationTabKind::Headings;

        assert!(super::handle_workspace_escape_action(
            &mut state,
            &mut nav_tab
        ));
        assert!(!state.chrome.image_crop_mode);
        assert!(state.session.full_screen());

        assert!(super::handle_workspace_escape_action(
            &mut state,
            &mut nav_tab
        ));
        assert!(!state.session.full_screen());

        // Selection change or deselection clears image_crop_mode.
        state.chrome.image_crop_mode = true;
        super::reconcile_image_crop_mode(
            &mut state.chrome.image_crop_mode,
            Some(did),
            Some(NodeId(did.0 + 1)),
            &state.session,
        );
        assert!(!state.chrome.image_crop_mode);

        state.chrome.image_crop_mode = true;
        let mut cleared = state.session.selection().clone();
        cleared.set_selected_drawing(None);
        state.session.set_selection(cleared).unwrap();
        super::reconcile_image_crop_mode(
            &mut state.chrome.image_crop_mode,
            Some(did),
            None,
            &state.session,
        );
        assert!(!state.chrome.image_crop_mode);

        // ReadMode / PrintPreview / Outline / ReadOnly protection force-exit crop mode.
        let mut resel = state.session.selection().clone();
        resel.set_selected_drawing(Some(did));
        state.session.set_selection(resel).unwrap();
        for blocked in [
            DocumentViewMode::ReadMode,
            DocumentViewMode::PrintPreview,
            DocumentViewMode::Outline,
        ] {
            state.session.set_view_mode(blocked);
            assert!(
                super::should_exit_image_crop_mode(&state.session),
                "{blocked:?}"
            );
        }
        state.session.set_view_mode(DocumentViewMode::PrintLayout);
        assert!(!super::should_exit_image_crop_mode(&state.session));
        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("review.setDocumentProtection").unwrap(),
                json!({ "edit": "readOnly", "enforced": true }),
            ))
            .unwrap();
        assert!(super::should_exit_image_crop_mode(&state.session));
    }

    #[test]
    fn start_screen_escape_closes_settings_then_exits_to_canvas() {
        use crate::ui::start_screen::StartScreenCategory;

        let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
        chrome.start_screen.visible = true;
        chrome.start_screen.selected_category = StartScreenCategory::Settings;

        let (handled_settings, focus_settings) = super::handle_workspace_escape_state(&mut chrome);
        assert!(handled_settings);
        assert_eq!(
            focus_settings,
            Some(super::BackstageFocusTarget::WorkspaceRoot)
        );
        assert!(chrome.start_screen.visible);
        assert_eq!(
            chrome.start_screen.selected_category,
            StartScreenCategory::All
        );

        let (handled_exit, focus_exit) = super::handle_workspace_escape_state(&mut chrome);
        assert!(handled_exit);
        assert_eq!(focus_exit, Some(super::BackstageFocusTarget::Canvas));
        assert!(!chrome.start_screen.visible);
    }

    #[test]
    fn start_screen_blocks_classic_f10_and_root_workspace_shortcuts() {
        use gpui_kit::{Keystroke, Modifiers};
        use rocx_commands::KeyPlatform;

        let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
        chrome.chrome_mode = rocx_commands::ChromeMode::ClassicMenus;
        chrome.backstage_open = false;
        chrome.active_dialog = ActiveDialog::None;
        chrome.start_screen.visible = false;

        let ctrl_shift = Modifiers {
            control: true,
            shift: true,
            ..Modifiers::default()
        };
        let ks_fullscreen = Keystroke {
            modifiers: ctrl_shift,
            key: "j".to_owned(),
            key_char: None,
        };
        let ks_print_preview = Keystroke {
            modifiers: ctrl_shift,
            key: "o".to_owned(),
            key_char: None,
        };

        assert!(super::should_activate_classic_f10(&chrome));
        assert_eq!(
            super::resolve_root_workspace_shortcut_slot(
                &chrome,
                &ks_fullscreen,
                KeyPlatform::Windows,
            ),
            Some("view.fullScreen")
        );
        assert_eq!(
            super::resolve_root_workspace_shortcut_slot(
                &chrome,
                &ks_print_preview,
                KeyPlatform::Windows,
            ),
            Some("view.printPreview")
        );

        chrome.start_screen.visible = true;
        assert!(!super::should_activate_classic_f10(&chrome));
        assert_eq!(
            super::resolve_root_workspace_shortcut_slot(
                &chrome,
                &ks_fullscreen,
                KeyPlatform::Windows,
            ),
            None
        );
        assert_eq!(
            super::resolve_root_workspace_shortcut_slot(
                &chrome,
                &ks_print_preview,
                KeyPlatform::Windows,
            ),
            None
        );
    }

    #[test]
    fn start_screen_classic_menu_dismiss_focuses_workspace_root_not_canvas() {
        let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
        chrome.active_dialog = ActiveDialog::None;
        chrome.backstage_open = false;
        chrome.start_screen.visible = false;

        assert_eq!(
            super::classic_menu_dismiss_focus_target(&chrome, false, false),
            Some(super::BackstageFocusTarget::Canvas)
        );

        chrome.start_screen.visible = true;
        assert_eq!(
            super::classic_menu_dismiss_focus_target(&chrome, false, false),
            Some(super::BackstageFocusTarget::WorkspaceRoot)
        );
        assert_eq!(
            super::classic_menu_dismiss_focus_target(&chrome, false, true),
            None
        );
        assert_eq!(
            super::classic_menu_dismiss_focus_target(&chrome, true, false),
            None
        );
        chrome.active_dialog = ActiveDialog::About;
        assert_eq!(
            super::classic_menu_dismiss_focus_target(&chrome, false, false),
            None
        );
    }

    #[test]
    fn ribbon_collapse_flyout_opens_toggles_and_dismisses_on_escape_and_ctrl_f1() {
        use gpui_kit::{Keystroke, Modifiers};
        use rocx_commands::KeyPlatform;

        let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
        chrome.start_screen.visible = false;
        chrome.ribbon_collapsed = true;
        let mut loaded = false;

        // Clicking a tab opens its transient flyout; clicking again toggles it closed.
        let _ = super::select_ribbon_tab_state(&mut chrome, "insert", &mut loaded);
        assert_eq!(chrome.active_ribbon_tab, "insert");
        assert_eq!(chrome.ribbon_flyout_tab, Some("insert"));

        let _ = super::select_ribbon_tab_state(&mut chrome, "insert", &mut loaded);
        assert_eq!(chrome.ribbon_flyout_tab, None);

        // Clicking another tab switches flyout, and Escape dismisses it to Canvas.
        let _ = super::select_ribbon_tab_state(&mut chrome, "layout", &mut loaded);
        assert_eq!(chrome.ribbon_flyout_tab, Some("layout"));
        let (handled, focus) = super::handle_workspace_escape_state(&mut chrome);
        assert!(handled);
        assert_eq!(focus, Some(super::BackstageFocusTarget::Canvas));
        assert_eq!(chrome.ribbon_flyout_tab, None);

        // Ctrl+F1 maps to view.ribbonCollapsed when Start Screen is closed, and is suppressed when open.
        let ctrl_f1 = Keystroke {
            modifiers: Modifiers {
                control: true,
                ..Modifiers::default()
            },
            key: "f1".to_owned(),
            key_char: None,
        };
        assert_eq!(
            super::resolve_root_workspace_shortcut_slot(&chrome, &ctrl_f1, KeyPlatform::Windows),
            Some("view.ribbonCollapsed")
        );
        chrome.start_screen.visible = true;
        assert_eq!(
            super::resolve_root_workspace_shortcut_slot(&chrome, &ctrl_f1, KeyPlatform::Windows),
            None
        );
    }

    #[test]
    fn toggle_qat_slot_and_reset_persist_and_reject_unknown() {
        let root = std::env::temp_dir().join(format!("rocx-qat-toggle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let profile = ProfilePaths::from_root(&root);
        let settings = profile.ensure_initialized().expect("init profile");
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut state = DocumentWindowState::from_startup(
            session,
            profile.clone(),
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );

        assert_eq!(state.chrome.qat_slots.len(), 5);
        assert!(!state.toggle_qat_slot("bogus.nonexistent"));
        assert!(state.toggle_qat_slot("text.bold"));
        assert!(state.chrome.qat_slots.iter().any(|s| s == "text.bold"));

        let reloaded = DesktopSettings::load(&profile.settings_path()).expect("reload");
        assert!(reloaded.qat_slots.iter().any(|s| s == "text.bold"));

        assert!(state.toggle_qat_slot("text.bold"));
        assert!(!state.chrome.qat_slots.iter().any(|s| s == "text.bold"));

        state.reset_qat_slots();
        assert_eq!(state.chrome.qat_slots, crate::profile::default_qat_slots());
        let reloaded_reset = DesktopSettings::load(&profile.settings_path()).expect("reload reset");
        assert_eq!(
            reloaded_reset.qat_slots,
            crate::profile::default_qat_slots()
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn object_navigator_lists_all_categories_computes_heading_counts_and_jumps_accurately() {
        use rocx_contracts::ResourceLimits;
        use rocx_store::{
            CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_FOOTNOTES,
            CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS,
            OPC_RELS_NS, OoxmlPackage, REL_TYPE_COMMENTS, REL_TYPE_FOOTNOTES, REL_TYPE_HYPERLINK,
            REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };

        use crate::ui::object_navigator::{
            NavigatorObjectKind, collect_object_navigator, jump_to_navigator_object,
        };

        let styles_xml = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
              <w:style w:type="paragraph" w:styleId="Heading2"><w:name w:val="heading 2"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
            </w:styles>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Intro</w:t></w:r></w:p>
                <w:p><w:r><w:t>Alpha beta gamma</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Sub</w:t></w:r></w:p>
                <w:p><w:r><w:t>Delta epsilon</w:t></w:r></w:p>
                <w:p><w:bookmarkStart w:id="0" w:name="TargetMark"/><w:r><w:t>Marked text</w:t></w:r><w:bookmarkEnd w:id="0"/></w:p>
                <w:p><w:hyperlink r:id="rLink1"><w:r><w:t>Example Link</w:t></w:r></w:hyperlink></w:p>
                <w:p><w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="1" name="SamplePic" descr="Sample Alt"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="SamplePic"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rImg1"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
                <w:tbl><w:tr><w:tc><w:p><w:r><w:t>Cell A</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Cell B</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p><w:r><w:t>Note host</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p>
                <w:p><w:commentRangeStart w:id="10"/><w:r><w:t>Commented text</w:t></w:r><w:commentRangeEnd w:id="10"/><w:r><w:commentReference w:id="10"/></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let footnotes_xml = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}">
              <w:footnote w:id="1"><w:p><w:r><w:t>Footnote body text</w:t></w:r></w:p></w:footnote>
            </w:footnotes>"#
        );
        let comments_xml = format!(
            r#"<w:comments xmlns:w="{WML_NS}">
              <w:comment w:id="10" w:author="Reviewer"><w:p><w:r><w:t>Review note</w:t></w:r></w:p></w:comment>
            </w:comments>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let tiny_png: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="r3" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="r4" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/><Relationship Id="rLink1" Type="{REL_TYPE_HYPERLINK}" Target="https://example.com" TargetMode="External"/><Relationship Id="rImg1" Type="{REL_TYPE_IMAGE}" Target="media/img1.png"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ("word/footnotes.xml".to_owned(), footnotes_xml.as_bytes()),
            ("word/comments.xml".to_owned(), comments_xml.as_bytes()),
            ("word/media/img1.png".to_owned(), tiny_png),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        let layout = session.ensure_layout().unwrap().clone();

        let model = collect_object_navigator(&mut session, Some(&layout));

        assert_eq!(model.count(NavigatorObjectKind::Tables), 1);
        assert_eq!(model.count(NavigatorObjectKind::Images), 1);
        assert_eq!(model.count(NavigatorObjectKind::Bookmarks), 1);
        assert_eq!(model.count(NavigatorObjectKind::Sections), 1);
        assert_eq!(model.count(NavigatorObjectKind::Hyperlinks), 1);
        assert_eq!(model.count(NavigatorObjectKind::Footnotes), 1);
        assert_eq!(model.count(NavigatorObjectKind::Endnotes), 0);
        assert_eq!(model.count(NavigatorObjectKind::Comments), 1);
        assert_eq!(model.count(NavigatorObjectKind::Fields), 0);

        // Verify LibreOffice v25.8 per-heading word & char counts.
        assert_eq!(model.heading_stats.len(), 2);
        // Heading 1 ("Intro") spans until end of doc (since Heading 2 is a child level).
        assert!(model.heading_stats[0].word_count > model.heading_stats[1].word_count);
        assert!(model.heading_stats[1].word_count >= 3);
        assert!(model.heading_stats[1].char_count >= "SubDelta epsilon".len());

        // Verify one-click jump moves caret to exact target paragraph for each object category.
        for kind in [
            NavigatorObjectKind::Tables,
            NavigatorObjectKind::Images,
            NavigatorObjectKind::Bookmarks,
            NavigatorObjectKind::Hyperlinks,
            NavigatorObjectKind::Footnotes,
            NavigatorObjectKind::Comments,
        ] {
            let item = &model.items(kind)[0];
            let expected_pid = item
                .target_paragraph_id
                .expect("object item must resolve target paragraph");
            jump_to_navigator_object(&mut session, item).expect("jump must succeed");
            assert_eq!(
                session.selection().focus().paragraph_id,
                expected_pid,
                "caret paragraph mismatch after jumping to {kind:?}"
            );
        }
    }

    #[test]
    fn root_workspace_shortcuts_route_ctrl_g_and_ctrl_comma_to_goto_and_settings() {
        use gpui_kit::{Keystroke, Modifiers};
        use rocx_commands::KeyPlatform;

        let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
        chrome.start_screen.visible = false;
        let ctrl = Modifiers {
            control: true,
            ..Modifiers::default()
        };
        let ctrl_g = Keystroke {
            modifiers: ctrl,
            key: "g".to_owned(),
            key_char: None,
        };
        let ctrl_comma = Keystroke {
            modifiers: ctrl,
            key: ",".to_owned(),
            key_char: Some(",".to_owned()),
        };
        assert_eq!(
            super::resolve_root_workspace_shortcut_slot(&chrome, &ctrl_g, KeyPlatform::Windows),
            Some("edit.goTo")
        );
        assert_eq!(
            super::resolve_root_workspace_shortcut_slot(&chrome, &ctrl_comma, KeyPlatform::Windows),
            Some("app.settings")
        );
    }

    #[test]
    fn root_workspace_shortcuts_route_f7_and_ctrl_f7_to_proofing_slots() {
        use gpui_kit::{Keystroke, Modifiers};
        use rocx_commands::KeyPlatform;

        let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
        chrome.start_screen.visible = false;
        let f7 = Keystroke {
            modifiers: Modifiers::default(),
            key: "f7".to_owned(),
            key_char: None,
        };
        let ctrl_f7 = Keystroke {
            modifiers: Modifiers {
                control: true,
                ..Modifiers::default()
            },
            key: "f7".to_owned(),
            key_char: None,
        };
        assert_eq!(
            super::resolve_root_workspace_shortcut_slot(&chrome, &f7, KeyPlatform::Windows),
            Some("tools.spelling")
        );
        assert_eq!(
            super::resolve_root_workspace_shortcut_slot(&chrome, &ctrl_f7, KeyPlatform::Windows),
            Some("tools.thesaurus")
        );
    }

    #[test]
    fn keytips_classic_mnemonics_and_f6_landmark_traversal_work_across_modes() {
        use std::collections::BTreeSet;

        use rocx_commands::{CLASSIC_MENUS, DEFAULT_QAT_SLOTS, RIBBON_TABS};

        use super::keytips::{
            KeyTipLayer, KeyTipState, KeyTipStepOutcome, WorkspaceFocusRegion,
            WorkspaceRegionAvailability, classic_menu_index_for_mnemonic, cycle_workspace_region,
            parse_mnemonic, resolve_keytip_step, tab_keytip_entries, tab_slot_keytip_entries,
        };

        let qat: Vec<String> = DEFAULT_QAT_SLOTS.iter().map(|s| (*s).to_owned()).collect();
        let all_tab_ids: Vec<&'static str> = RIBBON_TABS.iter().map(|t| t.id).collect();
        let top_tabs = tab_keytip_entries(&all_tab_ids);
        let top_codes: BTreeSet<&str> = top_tabs.iter().map(|e| e.code).collect();
        assert_eq!(top_codes.len(), top_tabs.len());

        for tab in RIBBON_TABS {
            let entries = tab_slot_keytip_entries(tab.id);
            let codes: BTreeSet<&str> = entries.iter().map(|e| e.code).collect();
            assert_eq!(codes.len(), entries.len(), "duplicate code in {}", tab.id);
        }

        let mut kt = KeyTipState::default();
        assert!(kt.toggle_top_bar());
        assert_eq!(kt.layer, KeyTipLayer::TopBar);
        assert_eq!(
            resolve_keytip_step(&mut kt, "h", &qat, &all_tab_ids),
            KeyTipStepOutcome::SelectTab("home")
        );
        assert_eq!(kt.layer, KeyTipLayer::TabCommands("home"));
        assert_eq!(
            resolve_keytip_step(&mut kt, "escape", &qat, &all_tab_ids),
            KeyTipStepOutcome::SteppedBack
        );
        assert_eq!(kt.layer, KeyTipLayer::TopBar);
        assert_eq!(
            resolve_keytip_step(&mut kt, "h", &qat, &all_tab_ids),
            KeyTipStepOutcome::SelectTab("home")
        );
        assert_eq!(
            resolve_keytip_step(&mut kt, "b", &qat, &all_tab_ids),
            KeyTipStepOutcome::ActivateSlot("text.bold")
        );
        assert!(!kt.active);

        assert_eq!(parse_mnemonic("&File"), ("File".to_owned(), Some((0, 'F'))));
        assert_eq!(
            parse_mnemonic("F&ormat"),
            ("Format".to_owned(), Some((1, 'O')))
        );
        let menu_ids: Vec<&str> = CLASSIC_MENUS.iter().map(|m| m.id).collect();
        assert_eq!(classic_menu_index_for_mnemonic(&menu_ids, 'f'), Some(0));
        assert_eq!(classic_menu_index_for_mnemonic(&menu_ids, 'r'), Some(7));

        let all_avail = WorkspaceRegionAvailability {
            chrome: true,
            left_pane: true,
            canvas: true,
            right_pane: true,
            status_bar: true,
        };
        assert_eq!(
            cycle_workspace_region(WorkspaceFocusRegion::Chrome, false, all_avail),
            WorkspaceFocusRegion::LeftPane
        );
        assert_eq!(
            cycle_workspace_region(WorkspaceFocusRegion::StatusBar, false, all_avail),
            WorkspaceFocusRegion::Chrome
        );
        assert_eq!(
            cycle_workspace_region(WorkspaceFocusRegion::Chrome, true, all_avail),
            WorkspaceFocusRegion::StatusBar
        );

        let full_screen_avail = WorkspaceRegionAvailability {
            chrome: false,
            left_pane: false,
            canvas: true,
            right_pane: true,
            status_bar: false,
        };
        assert_eq!(
            cycle_workspace_region(WorkspaceFocusRegion::Canvas, false, full_screen_avail),
            WorkspaceFocusRegion::RightPane
        );
        assert_eq!(
            cycle_workspace_region(WorkspaceFocusRegion::RightPane, false, full_screen_avail),
            WorkspaceFocusRegion::Canvas
        );
    }

    #[test]
    fn collapsed_ribbon_flyout_stays_open_while_buffering_keytips_and_unwinds_cleanly() {
        use rocx_commands::{DEFAULT_QAT_SLOTS, RIBBON_TABS};

        use super::keytips::{KeyTipLayer, KeyTipState, KeyTipStepOutcome, resolve_keytip_step};

        let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
        chrome.start_screen.visible = false;
        chrome.ribbon_collapsed = true;
        let qat: Vec<String> = DEFAULT_QAT_SLOTS.iter().map(|s| (*s).to_owned()).collect();
        let tab_ids: Vec<&'static str> = RIBBON_TABS.iter().map(|t| t.id).collect();

        let mut kt = KeyTipState::default();
        assert!(kt.toggle_top_bar());

        // Alt -> H opens Home tab flyout.
        let out_h = resolve_keytip_step(&mut kt, "h", &qat, &tab_ids);
        assert_eq!(out_h, KeyTipStepOutcome::SelectTab("home"));
        super::update_collapsed_flyout_after_keytip(&mut chrome, &kt, &out_h);
        assert_eq!(chrome.ribbon_flyout_tab, Some("home"));

        // Typing 'P' buffers "P" (for "PB") and MUST keep the collapsed flyout open.
        let out_p = resolve_keytip_step(&mut kt, "p", &qat, &tab_ids);
        assert_eq!(out_p, KeyTipStepOutcome::Buffering);
        super::update_collapsed_flyout_after_keytip(&mut chrome, &kt, &out_p);
        assert_eq!(chrome.ribbon_flyout_tab, Some("home"));

        // First Escape clears buffer "P" while staying in TabCommands("home"): flyout stays open.
        let out_esc1 = resolve_keytip_step(&mut kt, "escape", &qat, &tab_ids);
        assert_eq!(out_esc1, KeyTipStepOutcome::SteppedBack);
        assert_eq!(kt.layer, KeyTipLayer::TabCommands("home"));
        super::update_collapsed_flyout_after_keytip(&mut chrome, &kt, &out_esc1);
        assert_eq!(chrome.ribbon_flyout_tab, Some("home"));

        // Second Escape steps back to TopBar: flyout closes cleanly.
        let out_esc2 = resolve_keytip_step(&mut kt, "escape", &qat, &tab_ids);
        assert_eq!(out_esc2, KeyTipStepOutcome::SteppedBack);
        assert_eq!(kt.layer, KeyTipLayer::TopBar);
        super::update_collapsed_flyout_after_keytip(&mut chrome, &kt, &out_esc2);
        assert_eq!(chrome.ribbon_flyout_tab, None);
    }

    #[test]
    fn start_screen_dismissal_transitions_focus_to_canvas_only_when_closing() {
        let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
        chrome.start_screen.visible = true;
        assert_eq!(
            super::dismiss_start_screen_state(&mut chrome),
            Some(super::BackstageFocusTarget::Canvas)
        );
        assert!(!chrome.start_screen.visible);

        // Dismissing again while already hidden returns None without stealing focus.
        assert_eq!(super::dismiss_start_screen_state(&mut chrome), None);

        // Escape on Document Library returns to Start Screen when opened from Start Screen,
        // or to Canvas when opened during active editing.
        chrome.document_library.visible = true;
        chrome.document_library.return_to_start_screen = true;
        assert_eq!(
            super::handle_workspace_escape_state(&mut chrome),
            (true, Some(super::BackstageFocusTarget::WorkspaceRoot))
        );
        assert!(!chrome.document_library.visible);
        assert!(chrome.start_screen.visible);

        chrome.start_screen.visible = false;
        chrome.document_library.visible = true;
        chrome.document_library.return_to_start_screen = false;
        assert_eq!(
            super::handle_workspace_escape_state(&mut chrome),
            (true, Some(super::BackstageFocusTarget::Canvas))
        );
        assert!(!chrome.document_library.visible);
        assert!(!chrome.start_screen.visible);
    }

    #[test]
    fn save_start_screen_settings_state_persists_settings_and_returns_to_all() {
        let dir =
            std::env::temp_dir().join(format!("rocx-save-start-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let profile = ProfilePaths::from_root(dir.clone());
        let settings = profile.ensure_initialized().expect("init profile");
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank session");
        let mut state = DocumentWindowState::from_startup(
            session,
            profile.clone(),
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        state.chrome.start_screen.visible = true;
        state.chrome.start_screen.selected_category = super::StartScreenCategory::Settings;
        state.settings.show_start_screen = false;

        super::save_start_screen_settings_state(&mut state).expect("save settings");
        assert_eq!(
            state.chrome.start_screen.selected_category,
            super::StartScreenCategory::All
        );
        let reloaded = DesktopSettings::load(&profile.settings_path()).expect("reload settings");
        assert!(!reloaded.show_start_screen);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn image_sidebar_command_errors_localize_across_all_14_locales() {
        use rocx_commands::CommandError;
        use rocx_i18n::Locale;
        use rocx_store::StoreRejection;

        let err = CommandError::Rejected(StoreRejection::DocumentProtected);
        let raw = err.to_string();
        let en_msg = super::localized_command_error(Locale::En, &err);
        assert!(!en_msg.trim().is_empty() && !en_msg.contains("??"));
        assert_ne!(en_msg, raw);

        for locale in Locale::ALL {
            let msg = super::localized_command_error(locale, &err);
            assert!(
                !msg.trim().is_empty() && !msg.contains("??"),
                "broken image error localization in {locale:?}: {msg}"
            );
            if locale != Locale::En {
                assert_ne!(
                    msg, raw,
                    "image command error stayed raw English in {locale:?}: {msg}"
                );
                assert_ne!(
                    msg, en_msg,
                    "image command error matched English in {locale:?}: {msg}"
                );
            }
        }
    }

    #[test]
    fn escape_action_cancels_sticky_format_painter() {
        let root = std::env::temp_dir().join("rocx-sticky-painter-escape-test");
        let _ = std::fs::remove_dir_all(&root);
        let profile = ProfilePaths::from_root(root.clone());
        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut nav_tab = super::NavigationTabKind::Headings;

        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.formatPainterToggle").unwrap(),
                serde_json::json!({ "sticky": true }),
            ))
            .unwrap();
        assert!(state.session.format_painter().active);
        assert!(state.session.format_painter().sticky);

        assert!(super::handle_workspace_escape_action(
            &mut state,
            &mut nav_tab
        ));
        assert!(!state.session.format_painter().active);
        assert!(!state.session.format_painter().sticky);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn form_canvas_interaction_dialog_and_object_navigator_m18_round_trip() {
        use rocx_i18n::{Locale, catalog};
        use rocx_store::{
            ContentControlListItem, ContentControlLock, list_document_content_controls,
        };

        use super::{NavigatorObjectKind, collect_object_navigator, jump_to_navigator_object};

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

        // 1) ActiveDialog::ContentControl inserts checkbox (tabIndex 1) and dropdown (tabIndex 2) and email text (tabIndex 3).
        let mut cc_chk =
            super::dialogs::formatting_dialogs::ContentControlDialogState::from_session(
                &session, None,
            );
        cc_chk.kind = super::dialogs::formatting_dialogs::ContentControlDialogKind::Checkbox;
        cc_chk.alias = "Agree".to_owned();
        cc_chk.tag = "agree".to_owned();
        cc_chk.tab_index_text = "1".to_owned();
        cc_chk.checked = false;
        let chk_cmds = cc_chk.to_commands(catalog(Locale::En)).unwrap();
        for cmd in chk_cmds {
            session.execute_command(cmd).unwrap();
        }

        let mut cc_dd = super::dialogs::formatting_dialogs::ContentControlDialogState::from_session(
            &session, None,
        );
        cc_dd.kind = super::dialogs::formatting_dialogs::ContentControlDialogKind::DropDownList;
        cc_dd.alias = "Role".to_owned();
        cc_dd.tag = "role".to_owned();
        cc_dd.tab_index_text = "2".to_owned();
        cc_dd.items = vec![
            ContentControlListItem {
                display_text: "Editor".to_owned(),
                value: "editor".to_owned(),
            },
            ContentControlListItem {
                display_text: "Reviewer".to_owned(),
                value: "reviewer".to_owned(),
            },
        ];
        for cmd in cc_dd.to_commands(catalog(Locale::En)).unwrap() {
            session.execute_command(cmd).unwrap();
        }

        let mut cc_txt =
            super::dialogs::formatting_dialogs::ContentControlDialogState::from_session(
                &session, None,
            );
        cc_txt.kind = super::dialogs::formatting_dialogs::ContentControlDialogKind::PlainText;
        cc_txt.alias = "Email".to_owned();
        cc_txt.tag = "email".to_owned();
        cc_txt.tab_index_text = "3".to_owned();
        cc_txt.required = true;
        cc_txt.validation_kind =
            super::dialogs::formatting_dialogs::ContentControlValidationKind::Email;
        cc_txt.sample_value = "invalid".to_owned();
        assert!(cc_txt.live_validation_error().is_some());
        cc_txt.sample_value = "ada@rocx.dev".to_owned();
        assert!(cc_txt.live_validation_error().is_none());
        for cmd in cc_txt.to_commands(catalog(Locale::En)).unwrap() {
            session.execute_command(cmd).unwrap();
        }

        // 2) Canvas direct click toggles checkbox & opens dropdown inline picker dispatching insert.setContentControlValue.
        let controls = list_document_content_controls(session.package());
        let chk_id = controls[0].sdt_id;
        let dd_id = controls[1].sdt_id;
        let layout = session.ensure_layout().unwrap().clone();
        let (chk_page, chk_pt) =
            super::canvas_interaction::sdt_control_center_on_page(&layout, chk_id)
                .expect("checkbox layout rect");
        let chk_outcome =
            super::canvas_interaction::apply_canvas_form_click(&mut session, chk_page, chk_pt);
        assert!(matches!(
            chk_outcome,
            Some(
                super::canvas_interaction::CanvasFormClickOutcome::CheckboxToggled {
                    checked: true,
                    ..
                }
            )
        ));

        let layout2 = session.ensure_layout().unwrap().clone();
        let (dd_page, dd_pt) =
            super::canvas_interaction::sdt_control_center_on_page(&layout2, dd_id)
                .expect("dropdown layout rect");
        let dd_outcome =
            super::canvas_interaction::apply_canvas_form_click(&mut session, dd_page, dd_pt);
        let Some(super::canvas_interaction::CanvasFormClickOutcome::OpenPicker(picker)) =
            dd_outcome
        else {
            panic!("expected inline dropdown picker, got {dd_outcome:?}");
        };
        assert_eq!(picker.sdt_id, dd_id);
        super::canvas_interaction::apply_inline_form_picker_choice(
            &mut session,
            &picker,
            "reviewer",
        )
        .unwrap();
        assert_eq!(
            list_document_content_controls(session.package())[1].current_value,
            "Reviewer"
        );

        // 3) Tab / Shift+Tab navigates in tabIndex order (dd_id -> txt_id -> dd_id).
        assert!(super::canvas_interaction::try_handle_form_tab_key(&mut session, true).unwrap());
        assert_eq!(session.selection().selected_sdt(), Some(controls[2].sdt_id));
        assert!(super::canvas_interaction::try_handle_form_tab_key(&mut session, false).unwrap());
        assert_eq!(session.selection().selected_sdt(), Some(dd_id));

        // 4) Edit existing control properties via ContentControlDialogState (set lock & validation).
        let mut cc_edit =
            super::dialogs::formatting_dialogs::ContentControlDialogState::from_session(
                &session,
                Some(chk_id),
            );
        assert_eq!(cc_edit.editing_sdt_id, Some(chk_id));
        cc_edit.lock = ContentControlLock::ContentLocked;
        cc_edit.alias = "Locked Agree".to_owned();
        for cmd in cc_edit.to_commands(catalog(Locale::En)).unwrap() {
            session.execute_command(cmd).unwrap();
        }
        assert_eq!(
            list_document_content_controls(session.package())[0].lock,
            ContentControlLock::ContentLocked
        );
        assert_eq!(
            crate::chrome_router::dialog_for_slot("form.properties"),
            Some(ActiveDialog::ContentControl)
        );
        assert_eq!(
            crate::chrome_router::dialog_for_slot("insert.contentControl"),
            Some(ActiveDialog::ContentControl)
        );

        // 5) Object Navigator lists Shapes/Text Boxes, SmartArt, Equations, Media/OLE, and Form Controls + click navigation.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.shape").unwrap(),
                serde_json::json!({ "preset": "star5" }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.smartArt").unwrap(),
                serde_json::json!({ "layout": "basicProcess" }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.equation").unwrap(),
                serde_json::json!({ "latex": "\\frac{a}{b}" }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.media").unwrap(),
                serde_json::json!({ "url": "https://example.com/clip.mp4", "label": "Clip" }),
            ))
            .unwrap();

        let nav_layout = session.ensure_layout().unwrap().clone();
        let nav_model = collect_object_navigator(&mut session, Some(&nav_layout));
        assert!(nav_model.count(NavigatorObjectKind::ShapesAndTextBoxes) >= 1);
        assert!(nav_model.count(NavigatorObjectKind::SmartArt) >= 1);
        assert!(nav_model.count(NavigatorObjectKind::Equations) >= 1);
        assert!(nav_model.count(NavigatorObjectKind::MediaOle) >= 1);
        assert!(nav_model.count(NavigatorObjectKind::FormControls) >= 3);

        for kind in [
            NavigatorObjectKind::ShapesAndTextBoxes,
            NavigatorObjectKind::SmartArt,
            NavigatorObjectKind::Equations,
            NavigatorObjectKind::MediaOle,
            NavigatorObjectKind::FormControls,
        ] {
            let item = &nav_model.items(kind)[0];
            jump_to_navigator_object(&mut session, item).expect("jump succeeds");
        }
    }

    #[test]
    fn issue6_dropped_images_insert_in_forward_order() {
        let dir = std::env::temp_dir().join(format!(
            "rocx-issue6-drop-order-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let make_png = |w: u32, h: u32, path: std::path::PathBuf| {
            let mut img = image::RgbaImage::new(w, h);
            for p in img.pixels_mut() {
                *p = image::Rgba([20, 80, 160, 255]);
            }
            img.save(&path).unwrap();
            path
        };
        let p1 = make_png(16, 16, dir.join("01-first.png"));
        let p2 = make_png(32, 16, dir.join("02-second.png"));
        let p3 = make_png(48, 16, dir.join("03-third.png"));

        let profile = crate::profile::ProfilePaths::from_root(dir.join("profile"));
        let settings = profile.ensure_initialized().unwrap();
        let session = EditorSession::new_blank(rocx_commands::SessionConfig::default()).unwrap();
        let mut state = crate::state::DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let outcome = super::execute_dropped_paths_on_state(&mut state, &[p1, p2, p3], None);
        assert_eq!(outcome, super::DroppedPathsExecOutcome::InsertedImages);

        let list = state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("doc.listObjects").unwrap(),
                serde_json::json!({}),
            ))
            .unwrap();
        let images = list.data["images"].as_array().expect("images array");
        assert_eq!(images.len(), 3);
        let node_ids: Vec<u64> = images
            .iter()
            .map(|e| e["nodeId"].as_u64().unwrap_or(0))
            .collect();
        assert!(
            node_ids[0] > 0 && node_ids[0] < node_ids[1] && node_ids[1] < node_ids[2],
            "expected document pre-order nodeIds to match forward drop order [img1, img2, img3], got {node_ids:?}"
        );
        fn find_extent_cx(elem: &rocx_store::OoxmlElement) -> Option<u64> {
            if elem.local_name.as_ref() == "extent"
                && let Some(cx) = elem
                    .attributes
                    .iter()
                    .find(|a| a.local_name.as_ref() == "cx")
                    .and_then(|a| a.value.parse::<u64>().ok())
            {
                return Some(cx);
            }
            for child in &elem.children {
                if let rocx_store::OoxmlNode::Element(ce) = child
                    && let Some(cx) = find_extent_cx(ce)
                {
                    return Some(cx);
                }
            }
            None
        }

        let part = state.session.package().main_part();
        let mut cxs = Vec::with_capacity(3);
        for nid in node_ids {
            let drawing = rocx_store::ops::find_element_in_part(part, rocx_contracts::NodeId(nid))
                .expect("drawing element in main part");
            cxs.push(find_extent_cx(drawing).expect("wp:extent cx on drawing"));
        }
        assert!(
            cxs[0] > 0 && cxs[0] < cxs[1] && cxs[1] < cxs[2],
            "expected strictly increasing extent cx for [16px, 32px, 48px] in forward order, got {cxs:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn should_auto_save_docx_guards_non_docx_clean_unsaved_read_only_and_off() {
        use crate::profile::AutoSaveInterval;
        use rocx_io::FormatId;

        assert!(super::should_auto_save_docx(
            AutoSaveInterval::Seconds10,
            true,
            false,
            FormatId::Docx,
            false,
            false
        ));
        assert!(!super::should_auto_save_docx(
            AutoSaveInterval::Off,
            true,
            false,
            FormatId::Docx,
            false,
            false
        ));
        assert!(!super::should_auto_save_docx(
            AutoSaveInterval::Seconds10,
            false,
            false,
            FormatId::Docx,
            false,
            false
        ));
        assert!(!super::should_auto_save_docx(
            AutoSaveInterval::Seconds10,
            true,
            true,
            FormatId::Docx,
            false,
            false
        ));
        assert!(!super::should_auto_save_docx(
            AutoSaveInterval::Seconds10,
            true,
            false,
            FormatId::Odt,
            false,
            false
        ));
        assert!(!super::should_auto_save_docx(
            AutoSaveInterval::Seconds10,
            true,
            false,
            FormatId::Pdf,
            false,
            false
        ));
        assert!(!super::should_auto_save_docx(
            AutoSaveInterval::Seconds10,
            true,
            false,
            FormatId::Rtf,
            false,
            false
        ));
        assert!(!super::should_auto_save_docx(
            AutoSaveInterval::Seconds10,
            true,
            false,
            FormatId::Docx,
            true,
            false
        ));
        assert!(!super::should_auto_save_docx(
            AutoSaveInterval::Seconds10,
            true,
            false,
            FormatId::Docx,
            false,
            true
        ));
    }

    #[test]
    fn file_exit_slot_routes_to_host_exit_and_respects_unsaved_changes_guard() {
        use crate::chrome_router::HostRequestedAction;
        use crate::state::PendingLifecycleAction;

        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-ui-exit-test"));
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );

        let mut cb = NoopChromeCallbacks;
        let res = HostChromeRouter::activate_slot(&mut state, "file.exit", None, &mut cb);
        assert_eq!(
            res,
            ChromeActivationResult::HostActionRequested {
                slot_id: "file.exit",
                action: HostRequestedAction::Exit,
            }
        );

        assert!(state.request_window_close());
        assert_eq!(state.chrome.active_dialog, ActiveDialog::None);

        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "unsaved" }),
            ))
            .expect("insert text");
        assert!(state.is_dirty());
        assert!(!state.request_window_close());
        assert_eq!(
            state.chrome.active_dialog,
            ActiveDialog::UnsavedChangesPrompt
        );
        assert_eq!(
            state.pending_lifecycle_action,
            Some(PendingLifecycleAction::CloseWindow)
        );

        assert_eq!(
            state.confirm_discard_for_pending(None),
            Some(PendingLifecycleAction::CloseWindow)
        );
        assert!(state.close_confirmed);
        assert!(state.request_window_close());
    }

    #[test]
    fn launch_master_subdoc_sdi_sets_open_path_and_reports_errors() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-ui-master-launch-{nanos}"));
        let chapters = root.join("chapters");
        std::fs::create_dir_all(&chapters).unwrap();
        let master_path = root.join("master.docx");
        let ch1_path = chapters.join("ch1.docx");
        std::fs::write(&master_path, b"master").unwrap();
        std::fs::write(&ch1_path, b"ch1").unwrap();

        let session = EditorSession::from_package(
            rocx_store::OoxmlPackage::new_blank(),
            Some(master_path),
            SessionConfig::default(),
        )
        .expect("from_package");
        let profile = ProfilePaths::from_root(root.join("profile"));
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        state.chrome.last_status_banner = Some("stale notice".to_owned());

        let mut captured_spec = None;
        let launched =
            super::launch_master_subdoc_sdi_with(&mut state, "chapters/ch1.docx", |spec| {
                captured_spec = Some(spec.clone());
                Ok(42)
            });
        assert!(launched);
        assert_eq!(
            captured_spec.as_ref().and_then(|s| s.open_path.as_ref()),
            Some(&ch1_path)
        );
        assert!(state.chrome.last_status_banner.is_none());

        // Missing file reports descriptive non-fatal banner without calling spawner.
        let mut spawn_called = false;
        let missing =
            super::launch_master_subdoc_sdi_with(&mut state, "chapters/missing.docx", |_| {
                spawn_called = true;
                Ok(1)
            });
        assert!(!missing);
        assert!(!spawn_called);
        assert!(state.chrome.last_status_banner.is_some());

        // Spawn error reports banner cleanly.
        let spawn_err =
            super::launch_master_subdoc_sdi_with(&mut state, "chapters/ch1.docx", |_| {
                Err(crate::native_io::NativeIoError::SpawnFailed(
                    "denied".to_owned(),
                ))
            });
        assert!(!spawn_err);
        assert!(
            state
                .chrome
                .last_status_banner
                .as_deref()
                .is_some_and(|msg| msg.contains("denied"))
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
