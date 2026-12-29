//! Incremental GPUI window shell (`AppWorkspaceView`) for `Rocx` (`R1`, `R2`).

pub mod banners;
pub mod canvas;
mod canvas_interaction;
pub mod classic;
pub mod dialogs;
pub mod document_library;
pub mod edition_side_pane;
pub mod help;
pub mod image_pane;
pub mod keytips;
pub mod live_preview;
pub mod mini_toolbar;
pub mod object_navigator;
pub mod outline_view;
pub mod print_preview;
pub mod redaction_pane;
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
pub mod zotero_pane;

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
    RulerTabAlignment, SplitViewMode, UiScale, UiThemePreference, WordCountMethod,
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
    ScannedLibraryRoot, add_library_folder, collect_all_scanned_paths, compile_library_matcher,
    confirmed_missing, hide_documents, reconcile_library_roots_quick, remove_library_folder,
    remove_library_section, scan_library_with_exclusions, search_library_content_batch,
    show_documents, toggle_folder_collapsed, toggle_folder_show_hidden,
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
    ActiveDialog, ActivePanel, BackstageSection, DesktopChromeState, DocumentWindowState,
    ExportLossMode, MarkdownSaveMode, OdtSaveMode, PendingLifecycleAction, SplitPaneFocus,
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
    selected_drawing_rotation_deg, selected_drawing_unrotated_rect, sync_os_clipboard_after_copy,
};
pub use crate::ui::canvas::{
    DroppedPathRejectionReason, DroppedPathsPlan, MAX_EXTERNAL_DROP_FILE_BYTES,
    RejectedDroppedPath, classify_dropped_paths, format_rejected_drops_banner,
};
use crate::ui::canvas_interaction::hit_test_subdocument_at_page_point;
use crate::ui::classic::{
    ClassicChromeProps, ClassicMenuBuildData, ClassicMenuCallbacks, ClassicMenuHostState,
    ClassicMenuWorkspaceInputs, ClassicToolbarDragState, ClassicToolbarRowCallbacks,
    MenuBarNavOutcome, apply_toolbar_move, build_classic_popup_menu, compute_toolbar_drop_target,
    default_classic_toolbar_rows, render_classic_chrome, render_classic_toolbar_drag_badge,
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
mod workspace_menu;

mod font_languages;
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
    redaction_area_draw_mode: bool,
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
    redaction_fingerprint: u64,
    print_preview_page: usize,
    print_preview_grid: PrintPreviewGrid,
    active_split_pane: SplitPaneFocus,
    split_view_active: bool,
    split_view_mode: SplitViewMode,
    split_ratio_bits: u32,
    inspector_highlights_gen: u64,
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

mod review_cache;
pub(crate) use self::review_cache::ReviewUiCache;
use self::review_cache::VersionPaneKey;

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
    classic_toolbar_drag: Option<ClassicToolbarDragState>,
    classic_toolbar_row_bounds: Rc<RefCell<Vec<(usize, Bounds<Pixels>)>>>,
    classic_toolbar_bar_bounds: Rc<RefCell<Vec<(usize, usize, String, Bounds<Pixels>)>>>,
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
    pending_edition_panel_callback: Option<(String, String)>,
    pending_docprops_external_path: Option<std::path::PathBuf>,
    zoom_slider: Entity<SliderState>,
    font_size_input: Option<Entity<InputState>>,
    mini_font_size_input: Option<Entity<InputState>>,
    syncing_font_size_input: bool,
    last_font_size_input_pt: Option<f32>,
    find_input: Option<Entity<InputState>>,
    start_screen_search_input: Option<Entity<InputState>>,
    language_search_input: Option<Entity<InputState>>,
    backstage_workspace_menu: Option<workspace_menu::WorkspaceSubmenu>,
    library_due_picker: Option<(
        Entity<gpui_kit::component::date_picker::DatePickerState>,
        gpui_kit::Subscription,
    )>,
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
        StoryScope,
        String,
        bool,
        bool,
        FindMatchMode,
        bool,
    )>,
    find_matches: Vec<FindMatch>,
    active_find_index: usize,
    system_fonts_cache: Option<Vec<String>>,
    font_catalog_key: Option<(DocumentId, RevisionId, bool)>,
    pub(crate) font_catalog: Arc<[String]>,
    package_chrome_meta_key: Option<(DocumentId, RevisionId, usize)>,
    package_chrome_meta: CachedPackageChromeMeta,
    filtered_recent_key: Option<(Vec<PathBuf>, bool)>,
    recent_list_visible: bool,
    filtered_recent_files: Vec<PathBuf>,
    last_canvas_pipeline_key: Option<CanvasPipelineKey>,
    last_workspace_props: Option<DocumentWorkspaceProps>,
    inspector_highlights: Vec<crate::launcher::EditionHighlightRange>,
    inspector_highlights_revision: Option<RevisionId>,
    inspector_highlights_doc_id: Option<DocumentId>,
    inspector_highlights_generation: u64,
    style_catalog_key: Option<(DocumentId, RevisionId)>,
    style_catalog: Vec<StyleQuickPick>,
    nav_outline_key: Option<(DocumentId, RevisionId, WordCountMethod)>,
    nav_outline: NavigationOutlineModel,
    object_navigator: ObjectNavigatorModel,
    collapsed_object_kinds: BTreeSet<NavigatorObjectKind>,
    word_count_key: Option<(
        DocumentId,
        RevisionId,
        WordCountMethod,
        bool,
        CaretPosition,
        CaretPosition,
    )>,
    word_count_doc_cache: Option<(
        DocumentId,
        RevisionId,
        WordCountMethod,
        bool,
        WordCountStats,
    )>,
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
    image_rotation_input: Option<Entity<InputState>>,
    image_alt_text_input: Option<Entity<InputState>>,
    image_opacity_slider: Entity<SliderState>,
    image_rotation_slider: Entity<SliderState>,
    image_brightness_slider: Entity<SliderState>,
    image_contrast_slider: Entity<SliderState>,
    image_saturation_slider: Entity<SliderState>,
    image_gamma_slider: Entity<SliderState>,
    image_lock_aspect: bool,
    syncing_image_controls: bool,
    opacity_drag_history_group: Option<u64>,
    rotation_drag_history_group: Option<u64>,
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
    library_task_progress: Option<rocx_app_core::edition::EditionLibraryProgress>,
    library_task_generation: u64,
    library_settings_dirty: bool,
    library_settings_persist_task: Option<Task<()>>,
    library_undo: Vec<Vec<transfers::Transfer>>,
    live_preview_ctrl: LivePreviewController,
    live_preview_debounce_task: Option<Task<()>>,
    auto_save_interval_active: Option<crate::profile::AutoSaveInterval>,
    auto_save_task: Option<Task<()>>,
    edition_scheduler_task: Option<Task<()>>,
    edition_background_in_flight: bool,
    edition_background_lifetime: Option<Arc<()>>,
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
    selected_drawing_rotation_deg: f64,
    selected_drawing_unrotated_rect: Option<kurbo::Rect>,
    image_crop_mode: bool,
    redaction_area_draw_mode: bool,
    active_table_id: Option<NodeId>,
    ruler_unit: RulerUnit,
    comment_icons: Vec<CanvasCommentIcon>,
    suppressed_crop_rect: Option<(usize, kurbo::Rect)>,
    suppress_table_handles: bool,
    suppress_textbox_badges: bool,
    inspector_highlights: Vec<canvas::CanvasInspectorHighlight>,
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
    Rotation,
    AltText,
}

struct ImagePaneInputEntities {
    width: Entity<InputState>,
    height: Entity<InputState>,
    opacity: Entity<InputState>,
    rotation: Entity<InputState>,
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

mod workspace_render;

mod announcements;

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
    image_rotation: &'a Entity<InputState>,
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

mod control_poll;
use self::control_poll::{ControlDrainEffects, ControlPollMarker};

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
