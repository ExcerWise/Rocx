//! Mode 1 Chrome: Quick Access Toolbar, Modern Word Ribbon, File Backstage, and Side Panes.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::{LayoutDirection, LogicalStyledExt as _, POPUP_PRIORITY};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::{
    ScrollableElement as _, Scrollbar, ScrollbarAxis, ScrollbarMode,
};
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, Bounds, Corners, Entity, FontWeight, ImageSource,
    InteractiveElement as _, IntoElement, MouseButton, ObjectFit, ParentElement as _, Pixels,
    RenderImage, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    StyledImage as _, Window, anchored, canvas, deferred, div, img, point, px,
};
use rocx_commands::{
    CommandError, EditorSession, FindMatch, FindOptions, PathSandbox, SECTION_PAGE_PRESETS,
    SectionPagePresetInfo, find_all, slot_state,
};
use rocx_contracts::{
    AuthorColorIndex, FindMatchMode, FindScope, NodeId, PageSpreadMode, PaneDockSide, PartId,
};
use rocx_i18n::{Catalog, Locale, catalog};
use rocx_layout::{
    BlockBox, CaretPosition, CompatibilityProfile, DocumentLayout, PageLayout, ParagraphAlignment,
    StyleCascade, ThemeCatalog,
};
use rocx_paint_ir::style_spotlight_color;
use rocx_store::ops::find_element_in_part;
use rocx_store::{
    OoxmlElement, OoxmlNode, OoxmlProperty, StoryScope, StyleDefinition, StyleKind,
    list_master_subdocs, list_styles, resolve_style_chain, settings_part_id,
};
use serde_json::{Value, json};

use crate::branding::{render_brand_icon, render_brand_logo, should_use_dark_branding};
use crate::chrome_router::{
    ChromeActivationResult, ChromeHostCallbacks, HostChromeRouter, ProjectedRibbonGroup,
    ProjectedRibbonTab, ProjectedSlot, RibbonTabHeader,
};
use crate::feature_groups::FeatureGroup;
use crate::launcher::{EditionActionCategory, EditionActionDescriptor, EditionActionDispatcher};
use crate::limits::MAX_RECENT_FILES;
use crate::native_io::{
    confined_templates_dir, scan_personal_templates, scan_personal_templates_for_language,
};
use crate::profile::ProfilePaths;
use crate::state::{
    ActiveDialog, ActivePanel, BackstageSection, DesktopChromeState, DocumentWindowState,
};
use crate::ui::help::{
    HELP_PRIORITY_CONTAINER, HELP_PRIORITY_CONTROL, HelpHitRegistry, HelpTarget, wrap_help_target,
};
use crate::ui::image_pane::{ImagePaneProps, render_image_settings_pane};
use crate::ui::keytips::{
    KeyTipLayer, KeyTipState, qat_keytip_entries, render_keytip_badge, ribbon_slot_keytip,
    tab_keytip_code, wrap_with_keytip_badge,
};
use crate::ui::live_preview::{LivePreviewDispatcher, LivePreviewTarget};
use crate::ui::object_navigator::{
    HeadingCountStats, NavigatorCategoryToggleCallback, NavigatorObjectJumpCallback,
    NavigatorObjectKind, ObjectNavigatorModel, render_nav_objects_body,
};
use crate::ui::review_panes::{
    CommentsPaneProps, ReviewingPaneProps, render_comments_pane, render_reviewing_pane,
};
use crate::ui::slot_widgets::{
    CustomUiDispatcher, MasterSubDocOpenCallback, RIBBON_ICON_BUTTON_PX, RIBBON_TALL_BUTTON_PX,
    SlotDispatcher, SlotRenderContext, StyleQuickPick, attach_hover_preview,
    clear_live_preview_now, default_param_for_slot, find_match_mode_icon, lucide_15_icon,
    render_crop_mode_pill, render_editor_mode_menu, render_master_subdocs_menu_button,
    render_projected_slot, slot_icon, slot_tooltip_text,
};
use crate::ui::start_screen::{
    PreviewSizeCallback, render_document_card_thumbnail, render_preview_size_selector,
    render_section_collapse_button,
};
use crate::ui::status_bar::{
    CaretResolvedFormatting, active_run_at_caret, find_wml_child, resolve_caret_formatting,
    story_part_ref,
};
use crate::ui::table_pane::{TablePaneProps, render_table_settings_pane};
use crate::ui::template_previews::TemplatePreviewEntry;
use crate::ui::theme::ChromeUiTokens;
use crate::ui::toolbar_layout::{
    ToolbarCustomizeCallbacks, build_toolbar_customize_menu_items, populate_toolbar_customize_menu,
    render_toolbar_drop_bar, reset_toolbar_bounds_slot_count, wrap_movable_toolbar_slot,
};
use crate::ui::version_pane::{VersionHistoryPaneProps, render_version_history_pane};

/// Callback taking a static ribbon tab ID.
pub type TabSelectCallback = Rc<dyn Fn(&'static str, &mut Window, &mut App)>;
/// Callback taking a static QAT slot ID to toggle on/off.
pub type QatSlotToggleCallback = Rc<dyn Fn(&'static str, &mut Window, &mut App)>;
/// Callback taking a resolved filesystem path.
pub type PathCallback = Rc<dyn Fn(PathBuf, &mut Window, &mut App)>;
/// Callback taking a navigation sub-tab kind.
pub type NavTabCallback = Rc<dyn Fn(NavigationTabKind, &mut Window, &mut App)>;
/// Callback selecting the match mode in Navigation Quick Find.
pub type FindMatchModeCallback = Rc<dyn Fn(FindMatchMode, &mut Window, &mut App)>;
/// Callback selecting a query from the shared Find history in Navigation Quick Find.
pub type FindHistorySelectCallback = Rc<dyn Fn(String, &mut Window, &mut App)>;
/// Callback taking a document paragraph node ID.
pub type NodeIdCallback = Rc<dyn Fn(NodeId, &mut Window, &mut App)>;
/// Callback taking a zero-based list or page index.
pub type IndexCallback = Rc<dyn Fn(usize, &mut Window, &mut App)>;
/// Callback selecting the active family tab inside the Styles side pane.
pub type StylesFilterCallback = Rc<dyn Fn(StylesPaneFilter, &mut Window, &mut App)>;
/// Callback executing a registered engine command directly from a side pane action.
pub type PaneCommandDispatcher = Rc<dyn Fn(&'static str, Value, &mut Window, &mut App)>;
/// Callback switching the active File Backstage section (`Overview` vs `Export`).
pub type BackstageSectionCallback = Rc<dyn Fn(BackstageSection, &mut Window, &mut App)>;

/// Active family / view filter tab inside the Styles side pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum StylesPaneFilter {
    #[default]
    All,
    Paragraph,
    Character,
    Table,
    List,
    PageLayouts,
}

/// One projected row inside the upgraded Styles side pane.
#[derive(Debug, Clone, PartialEq)]
pub struct StylesPaneRow {
    pub style: StyleQuickPick,
    pub kind: StyleKind,
    pub based_on: Option<String>,
    pub depth: usize,
}

/// Active sub-tab inside the Navigation side pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum NavigationTabKind {
    #[default]
    Headings,
    Pages,
    Objects,
    Find,
}

/// One heading item projected for the Navigation Pane's Headings outline tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavigationHeadingItem {
    pub title: String,
    pub level: u8,
    pub page_index: usize,
    pub page_number: String,
    pub target_paragraph_id: NodeId,
    pub word_count: usize,
    pub char_count: usize,
}

/// Complete Navigation Pane outline summary for Headings & Pages tabs.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NavigationOutlineModel {
    pub headings: Vec<NavigationHeadingItem>,
    pub total_pages: usize,
}

/// Cached small `vello_cpu` thumbnail metadata for one page inside Navigation -> Pages.
#[derive(Debug, Clone)]
pub struct PageThumbnailItem {
    pub page_index: usize,
    pub display_label: String,
    pub width_px: u32,
    pub height_px: u32,
    pub image: Option<Arc<RenderImage>>,
}

/// Maximum width in logical pixels for one rasterized page thumbnail preview.
pub(crate) const THUMBNAIL_MAX_PREVIEW_WIDTH_PX: f32 = 104.0;
/// Maximum height in logical pixels for one rasterized page thumbnail preview.
pub(crate) const THUMBNAIL_MAX_PREVIEW_HEIGHT_PX: f32 = 148.0;
/// Inner padding in logical pixels around each page thumbnail tile.
pub(crate) const THUMBNAIL_TILE_PAD_PX: f32 = 6.0;
/// Outer width in logical pixels of one page thumbnail tile (`preview + 2 * pad`).
pub(crate) const THUMBNAIL_TILE_WIDTH_PX: f32 =
    THUMBNAIL_MAX_PREVIEW_WIDTH_PX + THUMBNAIL_TILE_PAD_PX * 2.0;
/// Horizontal spacing in logical pixels between adjacent thumbnail tiles in a row.
pub(crate) const THUMBNAIL_COL_GAP_PX: f32 = 8.0;
/// Vertical spacing in logical pixels between adjacent thumbnail rows.
pub(crate) const THUMBNAIL_ROW_GAP_PX: f32 = 8.0;
/// Vertical scrollbar track width in logical pixels (`Scrollbar::width() == 16.0`).
pub(crate) const NAV_SCROLLBAR_GUTTER_PX: f32 =
    crate::ui::side_panes::SIDE_PANE_SCROLLBAR_GUTTER_PX;
/// Symmetric horizontal viewport padding in logical pixels inside the Pages scroll container.
pub(crate) const THUMBNAIL_VIEWPORT_PAD_X_PX: f32 = 6.0;

mod format_override_entry;
pub use self::format_override_entry::{
    apply_clear_direct_formatting, apply_style_gallery_chip, backstage_update_template_payload,
    collect_navigation_outline, collect_navigation_outline_with_stats, compute_quick_find_matches,
    filter_recent_files_for_sandbox, jump_caret_to_heading, jump_caret_to_page,
    jump_selection_to_find_match, load_backstage_personal_templates,
    load_backstage_personal_templates_for_language, visible_ribbon_tabs,
};
use self::format_override_entry::{
    collect_direct_p_overrides, collect_direct_r_overrides_elem, collect_direct_r_overrides_props,
    format_paragraph_alignment, yes_no_label,
};
pub(crate) use self::format_override_entry::{
    nav_scroll_content_padding_right_px, nav_scroll_content_width_px,
};

mod ribbon_operations;
pub(crate) use self::ribbon_operations::edition_action_icon;
#[cfg(test)]
use self::ribbon_operations::{
    active_strip_tab_id, collect_ribbon_tools_edition_actions, selected_ribbon_tab_index,
};
pub use self::ribbon_operations::{
    build_style_inspector_summary, build_style_inspector_summary_with_cascade,
    render_qat_title_header, render_ribbon_tabs_and_strip,
};

mod ribbon_group;
#[cfg(test)]
use self::ribbon_group::collect_spec_referenced_slots;
use self::ribbon_group::render_ribbon_group;
pub(crate) use self::ribbon_group::split_slots_into_two_rows;
#[cfg(test)]
pub(crate) use self::ribbon_group::{grouped_dropdown_state, ribbon_launcher_icon};
pub use self::ribbon_group::{
    render_full_screen_exit_pill, render_read_mode_top_bar, ribbon_group_layout_spec,
};

mod backstage_rail;
use self::backstage_rail::format_heading_stats;
#[cfg(test)]
pub(crate) use self::backstage_rail::{
    BACKSTAGE_PANEL_PAD_X_PX, BACKSTAGE_RAIL_PAD_X_PX, BACKSTAGE_RAIL_WIDTH_PX,
    collect_backstage_export_edition_actions, collect_backstage_export_format_slots,
    toggle_backstage_export_section,
};
pub use self::backstage_rail::{
    format_recent_menu_entry, render_active_side_pane, render_file_backstage,
};
pub(crate) use self::backstage_rail::{pane_header, render_navigation_pane_body};

mod nav_pages_body;
pub use self::nav_pages_body::section_page_layout_presets;
pub(crate) use self::nav_pages_body::thumbnail_columns_for_width;
use self::nav_pages_body::{
    filter_matches_style_kind, quick_pick_from_def, render_nav_find_body, render_nav_headings_body,
    render_nav_pages_body, render_style_spotlight_header, spotlight_rgb_hex,
    visit_style_hierarchy_dfs,
};
#[cfg(test)]
pub(crate) use self::nav_pages_body::{thumbnail_grid_width_px, virtual_thumbnail_grid_spacers};

mod pane;
pub use self::pane::{build_styles_pane_rows, build_styles_pane_rows_with_session};
use self::pane::{render_style_inspector_pane, render_styles_pane};
pub(crate) use self::pane::{render_style_inspector_pane_body, render_styles_pane_body};

/// Virtualized viewport slice for the `Navigation -> Pages` thumbnail sidebar.
pub struct PageThumbnailViewport<'a> {
    pub total_pages: usize,
    pub visible_range: Range<usize>,
    pub columns: usize,
    pub tile_width_px: f32,
    pub item_height_px: f32,
    pub column_gap_px: f32,
    pub row_gap_px: f32,
    pub items: &'a [PageThumbnailItem],
    pub scroll_handle: &'a ScrollHandle,
}

/// Style Inspector breakdown summarizing applied styles and direct overrides.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StyleInspectorSummary {
    pub paragraph_style_id: Option<String>,
    pub paragraph_style_name: Option<String>,
    pub character_style_id: Option<String>,
    pub character_style_name: Option<String>,
    pub inheritance_chain: Vec<String>,
    pub direct_paragraph_overrides: Vec<(String, String)>,
    pub direct_run_overrides: Vec<(String, String)>,
    pub effective_paragraph_summary: Vec<(String, String)>,
    pub effective_run_summary: Vec<(String, String)>,
    pub has_direct_formatting: bool,
}

/// Request parameters for Navigation Quick Find (`compute_quick_find_matches`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuickFindRequest<'a> {
    pub query: &'a str,
    pub match_case: bool,
    pub whole_word: bool,
    pub match_mode: FindMatchMode,
    pub search_comments: bool,
}

/// Props passed into [`render_qat_title_header`].
pub struct QatHeaderProps<'a> {
    pub state: &'a DocumentWindowState,
    pub keytips: &'a KeyTipState,
    pub tokens: ChromeUiTokens,
    pub on_slot: SlotDispatcher,
    pub on_toggle_qat_slot: QatSlotToggleCallback,
    pub on_reset_qat_slots: CustomUiDispatcher,
    pub toolbar_custom: Option<&'a ToolbarCustomizeCallbacks>,
    pub help_registry: Option<&'a HelpHitRegistry>,
}

/// Cached package-derived metadata passed into Ribbon / Classic chrome rendering without re-parsing XML every frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CachedPackageChromeMeta {
    pub active_color_scheme: Option<&'static str>,
    pub active_font_scheme: Option<&'static str>,
    pub citation_style: rocx_contracts::CitationStyle,
    pub hf_header_distance_twips: i32,
    pub hf_footer_distance_twips: i32,
}

impl Default for CachedPackageChromeMeta {
    fn default() -> Self {
        Self {
            active_color_scheme: None,
            active_font_scheme: None,
            citation_style: rocx_contracts::CitationStyle::Apa,
            hf_header_distance_twips: 720,
            hf_footer_distance_twips: 720,
        }
    }
}

/// Props passed into [`render_ribbon_tabs_and_strip`].
pub struct RibbonRenderProps<'a> {
    pub state: &'a DocumentWindowState,
    pub keytips: &'a KeyTipState,
    pub fonts: &'a Arc<[String]>,
    pub styles: &'a [StyleQuickPick],
    pub caret_formatting: &'a CaretResolvedFormatting,
    pub font_size_input: Option<&'a Entity<InputState>>,
    pub on_set_border_style: Option<Rc<dyn Fn(&'static str, &mut Window, &mut App)>>,
    pub reviewers: &'a [String],
    pub author_colors: &'a BTreeMap<String, AuthorColorIndex>,
    pub package_meta: CachedPackageChromeMeta,
    pub tokens: ChromeUiTokens,
    pub tab_bar_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub on_slot: SlotDispatcher,
    pub on_select_tab: TabSelectCallback,
    pub on_open_styles_pane: CustomUiDispatcher,
    pub on_live_preview: Option<LivePreviewDispatcher>,
    pub on_open_color_picker: Option<crate::ui::dialogs::color_picker::ColorPickerDispatcher>,
    pub help_registry: Option<&'a HelpHitRegistry>,
    pub on_open_master_subdoc: MasterSubDocOpenCallback,
    pub on_edition_action: EditionActionDispatcher,
}

/// Props for the slim Read / Viewer Mode top navigation bar (`L7`).
pub struct ReadModeBarProps<'a> {
    pub state: &'a DocumentWindowState,
    pub current_page: usize,
    pub total_pages: usize,
    pub tokens: ChromeUiTokens,
    pub on_slot: SlotDispatcher,
    pub on_prev_page: CustomUiDispatcher,
    pub on_next_page: CustomUiDispatcher,
    pub on_edit_document: CustomUiDispatcher,
}

/// Menu item entry inside a grouped Ribbon dropdown list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RibbonMenuEntry {
    /// Clickable slot action/toggle/dialog entry.
    Slot(&'static str),
    /// Visual separator line between grouped dropdown sections.
    Separator,
}

/// Declarative item layout node inside a Modern Word Ribbon group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RibbonItemSpec {
    /// Renders a single projected slot directly.
    Slot(&'static str),
    /// Renders a tall two-row-spanning vertical dropdown button with icon, label, and chevron.
    Dropdown {
        id: &'static str,
        label_key: &'static str,
        icon: IconName,
        primary_slot: Option<&'static str>,
        items: &'static [RibbonMenuEntry],
    },
    /// Renders a compact single-row horizontal dropdown button for use inside a two-row stack.
    CompactDropdown {
        id: &'static str,
        label_key: &'static str,
        icon: IconName,
        primary_slot: Option<&'static str>,
        items: &'static [RibbonMenuEntry],
    },
    /// Stacks `top` and `bottom` rows vertically to minimize horizontal ribbon width.
    TwoRows {
        top: &'static [RibbonItemSpec],
        bottom: &'static [RibbonItemSpec],
    },
}

mod tab_layouts;
use self::tab_layouts::{
    DESIGN_BACKGROUND_LAYOUT, DESIGN_FORMATTING_LAYOUT, HOME_CLIPBOARD_LAYOUT, HOME_EDITING_LAYOUT,
    HOME_FONT_LAYOUT, HOME_HISTORY_LAYOUT, HOME_PARAGRAPH_LAYOUT, HOME_STYLES_LAYOUT,
    INSERT_FORMS_LAYOUT, INSERT_HEADER_FOOTER_LAYOUT, INSERT_ILLUSTRATIONS_LAYOUT,
    INSERT_LINKS_LAYOUT, INSERT_OBJECTS_LAYOUT, INSERT_PAGES_LAYOUT, INSERT_SYMBOLS_LAYOUT,
    INSERT_TABLES_LAYOUT, LAYOUT_PAGE_SETUP_LAYOUT, LAYOUT_PARAGRAPH_LAYOUT,
    REFERENCES_CAPTIONS_LAYOUT, REFERENCES_CITATIONS_LAYOUT, REFERENCES_FOOTNOTES_LAYOUT,
    REFERENCES_INDEX_LAYOUT, REFERENCES_MASTER_LAYOUT, REFERENCES_TOC_LAYOUT,
    REFERENCES_ZOTERO_LAYOUT, REVIEW_CHANGES_LAYOUT, REVIEW_COMMENTS_LAYOUT, REVIEW_COMPARE_LAYOUT,
    REVIEW_HISTORY_LAYOUT, REVIEW_REDACTION_LAYOUT, REVIEW_TRACKING_LAYOUT, TOOLS_MASTER_LAYOUT,
    TOOLS_PROOFING_LAYOUT, TOOLS_SETTINGS_LAYOUT, TOOLS_UTILITIES_LAYOUT, VIEW_APPEARANCE_LAYOUT,
    VIEW_SHOW_LAYOUT, VIEW_VIEWS_LAYOUT, VIEW_WINDOW_LAYOUT, VIEW_ZOOM_LAYOUT,
};

mod contextual_layouts;
use self::contextual_layouts::{
    EQUATION_SYMBOLS_LAYOUT, EQUATION_TOOLS_LAYOUT, HF_CLOSE_LAYOUT, HF_INSERT_LAYOUT,
    HF_NAVIGATION_LAYOUT, HF_OPTIONS_LAYOUT, HF_POSITION_LAYOUT, PICTURE_ADJUST_LAYOUT,
    PICTURE_ARRANGE_LAYOUT, PICTURE_SIZE_LAYOUT, SHAPE_ARRANGE_LAYOUT, SHAPE_INSERT_LAYOUT,
    SHAPE_SIZE_LAYOUT, SHAPE_STYLE_LAYOUT, SHAPE_TEXT_BOX_LAYOUT, TABLE_DATA_LAYOUT,
    TABLE_MERGE_LAYOUT, TABLE_ROWS_COLUMNS_LAYOUT, TABLE_STYLE_LAYOUT,
};

struct RibbonGroupedDropdownSpec<'a> {
    id: &'static str,
    label_key: &'static str,
    icon: IconName,
    primary_slot: Option<&'static str>,
    entries: &'a [RibbonMenuEntry],
    compact_row: bool,
}

enum GroupedDropdownMenuItem {
    Separator,
    Action {
        label: String,
        icon: IconName,
        slot_id: &'static str,
        checked: bool,
        enabled: bool,
    },
}

/// Visual Backstage template card item combining template identity, optional path, and preview state.
#[derive(Clone)]
pub struct BackstageTemplateCard {
    pub title: String,
    pub subtitle: String,
    pub path: Option<PathBuf>,
    pub preview: Option<TemplatePreviewEntry>,
}

/// Callback bundle passed to [`render_file_backstage`].
pub struct BackstageProps<'a> {
    pub state: &'a DocumentWindowState,
    pub(super) workspace_menu: Option<super::workspace_menu::WorkspaceSubmenu>,
    pub personal_templates: &'a [PathBuf],
    pub template_cards: &'a [BackstageTemplateCard],
    pub tokens: ChromeUiTokens,
    pub on_slot: SlotDispatcher,
    pub on_close: CustomUiDispatcher,
    pub on_open_start_screen: CustomUiDispatcher,
    pub on_new_blank: CustomUiDispatcher,
    pub on_save_as_template: CustomUiDispatcher,
    pub on_new_window: CustomUiDispatcher,
    pub on_about: CustomUiDispatcher,
    pub on_open_recent: PathCallback,
    pub on_new_from_template_path: PathCallback,
    pub on_set_templates_preview_size: PreviewSizeCallback,
    pub on_toggle_templates_collapsed: CustomUiDispatcher,
    pub on_toggle_recent_collapsed: CustomUiDispatcher,
    pub on_select_section: BackstageSectionCallback,
    pub on_edition_action: EditionActionDispatcher,
    pub help_registry: Option<&'a HelpHitRegistry>,
}

/// Props for Navigation, Styles, and Style Inspector collapsible side panes.
pub struct SidePaneProps<'a> {
    pub state: &'a DocumentWindowState,
    pub nav_tab: NavigationTabKind,
    pub nav_outline: &'a NavigationOutlineModel,
    pub object_nav: &'a ObjectNavigatorModel,
    pub collapsed_object_kinds: &'a BTreeSet<NavigatorObjectKind>,
    pub thumbnails: PageThumbnailViewport<'a>,
    pub find_input: &'a Entity<InputState>,
    pub find_matches: &'a [FindMatch],
    pub active_find_index: usize,
    pub find_match_case: bool,
    pub find_whole_word: bool,
    pub find_match_mode: FindMatchMode,
    pub find_search_comments: bool,
    pub find_error: Option<&'a str>,
    pub styles: &'a [StyleQuickPick],
    pub styles_filter: StylesPaneFilter,
    pub styles_hierarchical: bool,
    pub caret_formatting: &'a CaretResolvedFormatting,
    pub inspector: &'a StyleInspectorSummary,
    pub tokens: ChromeUiTokens,
    pub comments_pane: &'a CommentsPaneProps<'a>,
    pub reviewing_pane: &'a ReviewingPaneProps<'a>,
    pub version_pane: &'a VersionHistoryPaneProps<'a>,
    pub image_pane: &'a ImagePaneProps<'a>,
    pub table_pane: &'a TablePaneProps<'a>,
    pub edition_side_pane: &'a crate::ui::edition_side_pane::EditionSidePaneProps<'a>,
    pub zotero_pane: &'a crate::ui::zotero_pane::ZoteroPaneProps<'a>,
    pub(crate) redaction_pane: &'a crate::ui::redaction_pane::RedactionPaneProps<'a>,
    pub on_slot: SlotDispatcher,
    pub on_pane_command: PaneCommandDispatcher,
    pub on_select_styles_filter: StylesFilterCallback,
    pub on_toggle_styles_hierarchical: CustomUiDispatcher,
    pub on_close: CustomUiDispatcher,
    pub on_select_nav_tab: NavTabCallback,
    pub on_jump_heading: NodeIdCallback,
    pub on_jump_page: IndexCallback,
    pub on_jump_object: NavigatorObjectJumpCallback,
    pub on_toggle_object_category: NavigatorCategoryToggleCallback,
    pub on_jump_find_match: IndexCallback,
    pub on_find_prev: CustomUiDispatcher,
    pub on_find_next: CustomUiDispatcher,
    pub on_toggle_match_case: CustomUiDispatcher,
    pub on_toggle_whole_word: CustomUiDispatcher,
    pub on_select_find_match_mode: FindMatchModeCallback,
    pub on_select_find_history: FindHistorySelectCallback,
    pub on_open_regex_help: CustomUiDispatcher,
    pub on_toggle_find_search_comments: CustomUiDispatcher,
    pub on_import_styles: CustomUiDispatcher,
    pub on_clear_direct_formatting: CustomUiDispatcher,
    pub on_live_preview: Option<LivePreviewDispatcher>,
    pub help_registry: Option<&'a HelpHitRegistry>,
}

/// Logical edge between a docked side pane and the document canvas (`border_e` / `border_s`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidePaneLogicalDividerEdge {
    /// Trailing logical edge (docked at start/left in LTR, right in RTL).
    End,
    /// Leading logical edge (docked at end/right in LTR, left in RTL).
    Start,
}

impl SidePaneLogicalDividerEdge {
    /// Returns the logical divider edge for a specific dock side (`Left` -> `End`, `Right` -> `Start`).
    #[must_use]
    pub const fn for_dock(dock: PaneDockSide) -> Self {
        match dock {
            PaneDockSide::Left => Self::End,
            PaneDockSide::Right => Self::Start,
        }
    }

    /// Returns the logical divider edge for `panel`, or `None` when no side pane is active.
    #[must_use]
    pub const fn for_panel(panel: ActivePanel) -> Option<Self> {
        match panel {
            ActivePanel::None => None,
            ActivePanel::Navigation => Some(Self::End),
            ActivePanel::Styles
            | ActivePanel::StyleInspector
            | ActivePanel::Comments
            | ActivePanel::Reviewing
            | ActivePanel::VersionHistory
            | ActivePanel::ImageSettings
            | ActivePanel::TableSettings
            | ActivePanel::EditionSidePanel
            | ActivePanel::Zotero
            | ActivePanel::Redaction => Some(Self::Start),
        }
    }

    pub(crate) fn apply_border<E: gpui_kit::Styled + Sized>(self, elem: E, cx: &App) -> E {
        match self {
            Self::End => elem.border_e(px(1.0), cx),
            Self::Start => elem.border_s(px(1.0), cx),
        }
    }
}

#[cfg(test)]
pub(crate) fn virtual_thumbnail_spacers(
    total_pages: usize,
    visible_range: &Range<usize>,
    item_height_px: f32,
) -> (f32, f32) {
    virtual_thumbnail_grid_spacers(total_pages, visible_range, item_height_px, 1)
}

enum StylesFooterVisual {
    Label(String),
    Icon(IconName),
}

#[cfg(test)]
mod tests;
