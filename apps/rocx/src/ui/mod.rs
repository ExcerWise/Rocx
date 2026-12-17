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
    ModifiersChangedEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, Pixels, Point, Render, Role, ScrollHandle, Stateful,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TitlebarOptions, Window,
    WindowBounds, WindowOptions, canvas, div, point, px, size,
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
    gallery_template_metadata_by_filename, ops::find_element_in_part, project_final_paragraph_text,
    read_tracking_settings, settings_part_id,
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
pub use crate::ui::canvas::{
    DroppedPathRejectionReason, DroppedPathsPlan, MAX_EXTERNAL_DROP_FILE_BYTES,
    RejectedDroppedPath, classify_dropped_paths, format_rejected_drops_banner,
};
use crate::ui::canvas_interaction::hit_test_subdocument_at_page_point;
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
    load_or_render_recent_thumbnail, load_or_render_template_thumbnail, probe_template_preview_key,
    render_template_first_page_rgba, template_thumbnail_into_render_image,
};
use crate::ui::theme::{ChromeUiTokens, DocumentSurfaceTokens};
pub use crate::ui::theme::{apply_ui_scale, ui_scale_rem_and_font_size_px};
use crate::ui::toolbar_layout::{
    ToolbarCustomizeCallbacks, ToolbarDragState, ToolbarItemBoundsMap, compute_drop_index,
    render_toolbar_drag_badge,
};
use crate::ui::version_pane::{VersionHistoryPaneModel, VersionHistoryPaneProps};

mod save;

mod picked_file;

mod start_download;

mod ruler;

mod spawn_tile_rasterization;

mod image_effect_sliders;

mod activate_chrome_slot;

mod spawn_template_preview;

mod library;

mod sync_task5_caches;

mod thumbnail;

mod root_key_down;

mod element;

mod workspace;

mod pane;

mod version;

mod external_drop_overlay;
pub use self::external_drop_overlay::execute_dropped_paths_on_state;
use self::external_drop_overlay::{
    append_live_regions, can_toggle_image_crop_mode, check_image_drop_permitted,
    check_session_command_enabled, collect_hf_overlays_for_pages, default_open_dir_for_kind,
    dispatch_export_path_to_window, dispatch_extract_media_path_to_window,
    dispatch_picked_file_to_window, dispatch_picked_files_to_window,
    dispatch_redacted_pdf_path_to_window, dispatch_save_path_to_window, find_cached_comment_text,
    open_dialog_title, post_save_status_banner_key, project_thread_anchors_from_layout,
    render_external_drop_overlay, resolve_primary_viewport_dimensions,
    resolve_split_bottom_dimensions, resolve_split_drag_guides,
    resolve_split_side_by_side_dimensions, resolve_viewport_dimensions,
    should_exit_image_crop_mode,
};
pub(crate) use self::external_drop_overlay::{
    launch_master_subdoc_sdi_with, reconcile_image_crop_mode, resolve_document_paper_color,
    selected_picture_node_for_sidebar, should_auto_save_docx,
};

mod sync_active_panel;

#[cfg(test)]
pub(crate) use self::sync_active_panel::handle_workspace_escape_state;
pub(crate) use self::sync_active_panel::{
    apply_chrome_activation_outcome, apply_comment_slot_activation,
    apply_redaction_preview_to_paint_options, backstage_template_card_subtitle,
    can_open_import_styles_picker, classic_menu_dismiss_focus_target,
    compute_split_ratio_from_pointer, handle_workspace_escape_with_focus, is_split_view_rendered,
    order_backstage_template_paths, page_scroll_offset, rendered_split_view_mode,
    resolve_root_workspace_shortcut_slot_with_keymap, reveal_axis_offset,
    save_start_screen_settings_state, select_outline_row_in_session, select_split_scroll_handle,
    should_activate_classic_f10, should_scroll_after_navigation_slot,
    update_collapsed_flyout_after_keytip, view_mode_slot_id,
};
use self::sync_active_panel::{
    apply_version_pane_control_effects, build_thumbnail_items_with_hashes,
    bump_version_history_epoch_fields, clear_version_pane_inline_fields,
    dismiss_start_screen_state, drain_control_bridge_into_state, is_document_switch_file_dialog,
    navigation_pane_inner_width_px, plan_missing_thumbnails, select_ribbon_tab_state,
    set_backstage_open_state, single_ascii_letter, thumbnail_overscan_rows_for_columns,
    thumbnail_raster_geometry,
};
pub use self::sync_active_panel::{compute_split_heights, request_close_all_windows_or_quit};
#[cfg(test)]
use self::sync_active_panel::{
    should_invalidate_after_control_drain, sync_active_panel_after_control_drain,
};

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
            if self.state.chrome.start_screen.visible || self.state.chrome.document_library.visible
            {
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

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct ControlDrainEffects {
    processed_change: bool,
    clear_classic_popup: bool,
    direction_changed: bool,
    invalidate_caches: bool,
    version_history_changed: bool,
    document_replaced: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackstageFocusTarget {
    WorkspaceRoot,
    Canvas,
}

#[cfg(test)]
pub(crate) fn handle_workspace_escape_action(
    state: &mut DocumentWindowState,
    nav_tab: &mut NavigationTabKind,
) -> bool {
    handle_workspace_escape_with_focus(state, nav_tab).0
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ThumbnailRasterPlan {
    page_index: usize,
    list_hash: u64,
}

#[cfg(test)]
mod tests;
