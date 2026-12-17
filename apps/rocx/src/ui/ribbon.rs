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
use crate::launcher::{EditionActionCategory, EditionActionDispatcher};
use crate::limits::MAX_RECENT_FILES;
use crate::native_io::{
    confined_templates_dir, scan_personal_templates, scan_personal_templates_for_language,
};
use crate::profile::ProfilePaths;
use crate::state::{ActiveDialog, ActivePanel, DesktopChromeState, DocumentWindowState};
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
/// Callback taking a document paragraph node ID.
pub type NodeIdCallback = Rc<dyn Fn(NodeId, &mut Window, &mut App)>;
/// Callback taking a zero-based list or page index.
pub type IndexCallback = Rc<dyn Fn(usize, &mut Window, &mut App)>;
/// Callback selecting the active family tab inside the Styles side pane.
pub type StylesFilterCallback = Rc<dyn Fn(StylesPaneFilter, &mut Window, &mut App)>;
/// Callback executing a registered engine command directly from a side pane action.
pub type PaneCommandDispatcher = Rc<dyn Fn(&'static str, Value, &mut Window, &mut App)>;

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
pub(crate) const NAV_SCROLLBAR_GUTTER_PX: f32 = 16.0;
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
#[cfg(test)]
use self::ribbon_operations::{active_strip_tab_id, selected_ribbon_tab_index};
pub use self::ribbon_operations::{
    build_style_inspector_summary, build_style_inspector_summary_with_cascade,
    render_qat_title_header, render_ribbon_tabs_and_strip,
};

mod ribbon_group;
#[cfg(test)]
use self::ribbon_group::collect_spec_referenced_slots;
use self::ribbon_group::render_ribbon_group;
#[cfg(test)]
pub(crate) use self::ribbon_group::{
    grouped_dropdown_state, ribbon_launcher_icon, split_slots_into_two_rows,
};
pub use self::ribbon_group::{
    render_full_screen_exit_pill, render_read_mode_top_bar, ribbon_group_layout_spec,
};

mod backstage_rail;
use self::backstage_rail::format_heading_stats;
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

const HOME_HISTORY_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("edit.undo")],
    bottom: &[RibbonItemSpec::Slot("edit.redo")],
}];

const HOME_CLIPBOARD_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("edit.cut"),
        RibbonItemSpec::Slot("edit.copy"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("edit.paste"),
        RibbonItemSpec::Slot("edit.formatPainter"),
    ],
}];

const HOME_FONT_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("font.family"),
        RibbonItemSpec::Slot("font.size"),
        RibbonItemSpec::Slot("text.clearFormatting"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("text.bold"),
        RibbonItemSpec::Slot("text.italic"),
        RibbonItemSpec::Slot("text.underline"),
        RibbonItemSpec::Slot("text.strike"),
        RibbonItemSpec::Slot("text.subscript"),
        RibbonItemSpec::Slot("text.superscript"),
        RibbonItemSpec::Slot("text.highlight"),
        RibbonItemSpec::Slot("text.color"),
    ],
}];

const HOME_LISTS_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("paragraph.multilevelList"),
    RibbonMenuEntry::Slot("paragraph.chapterNumbering"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("paragraph.restartNumbering"),
    RibbonMenuEntry::Slot("paragraph.continueNumbering"),
];

const HOME_PARA_MORE_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("paragraph.contextualSpacing"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("format.tabs"),
    RibbonMenuEntry::Slot("format.bordersAndShading"),
];

const HOME_PARAGRAPH_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("paragraph.listBullet"),
        RibbonItemSpec::Slot("paragraph.listOrdered"),
        RibbonItemSpec::CompactDropdown {
            id: "home-lists",
            label_key: "formattingBar.groups.listFormatting",
            icon: IconName::ListTree,
            primary_slot: Some("paragraph.multilevelList"),
            items: HOME_LISTS_DROPDOWN_ITEMS,
        },
        RibbonItemSpec::Slot("paragraph.decreaseIndent"),
        RibbonItemSpec::Slot("paragraph.increaseIndent"),
        RibbonItemSpec::CompactDropdown {
            id: "home-para-more",
            label_key: "dialogs.paragraph.title",
            icon: IconName::SlidersHorizontal,
            primary_slot: Some("format.tabs"),
            items: HOME_PARA_MORE_DROPDOWN_ITEMS,
        },
    ],
    bottom: &[
        RibbonItemSpec::Slot("paragraph.alignLeft"),
        RibbonItemSpec::Slot("paragraph.alignCenter"),
        RibbonItemSpec::Slot("paragraph.alignRight"),
        RibbonItemSpec::Slot("paragraph.alignJustify"),
        RibbonItemSpec::Slot("paragraph.lineSpacing"),
        RibbonItemSpec::Slot("paragraph.shading"),
        RibbonItemSpec::Slot("paragraph.borders"),
    ],
}];

const HOME_STYLES_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("styles.new"),
    RibbonMenuEntry::Slot("styles.modify"),
    RibbonMenuEntry::Slot("style.updateFromSelection"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("styles.manage"),
    RibbonMenuEntry::Slot("styles.inspector"),
];

const HOME_STYLES_LAYOUT: &[RibbonItemSpec] = &[
    RibbonItemSpec::Slot("styles.gallery"),
    RibbonItemSpec::Dropdown {
        id: "home-styles-actions",
        label_key: "formattingBar.groups.styles",
        icon: IconName::SwatchBook,
        primary_slot: Some("styles.manage"),
        items: HOME_STYLES_DROPDOWN_ITEMS,
    },
];

const HOME_EDITING_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("edit.find"),
        RibbonItemSpec::Slot("edit.replace"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("edit.goTo"),
        RibbonItemSpec::Slot("edit.selectAll"),
    ],
}];

const INSERT_BREAKS_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("insert.pageBreak"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("insert.sectionBreakNextPage"),
    RibbonMenuEntry::Slot("insert.sectionBreakContinuous"),
    RibbonMenuEntry::Slot("insert.sectionBreakEvenPage"),
    RibbonMenuEntry::Slot("insert.sectionBreakOddPage"),
];

const INSERT_PAGES_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::Dropdown {
    id: "insert-breaks",
    label_key: "toolbar.break",
    icon: IconName::SeparatorHorizontal,
    primary_slot: Some("insert.pageBreak"),
    items: INSERT_BREAKS_DROPDOWN_ITEMS,
}];

const INSERT_TABLES_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("insert.table")],
    bottom: &[RibbonItemSpec::Slot("table.convertTextToTable")],
}];

const INSERT_ILLUSTRATIONS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("insert.image"),
        RibbonItemSpec::Slot("insert.shape"),
        RibbonItemSpec::Slot("insert.textBox"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("insert.smartArt"),
        RibbonItemSpec::Slot("insert.barcode"),
    ],
}];

const INSERT_LINKS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("insert.hyperlink")],
    bottom: &[RibbonItemSpec::Slot("insert.bookmark")],
}];

const INSERT_HF_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("insert.header"),
    RibbonMenuEntry::Slot("insert.footer"),
    RibbonMenuEntry::Slot("insert.pageNumber"),
];

const INSERT_HEADER_FOOTER_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::Dropdown {
    id: "insert-hf",
    label_key: "desktop.headerAndFooter",
    icon: IconName::PanelTop,
    primary_slot: Some("insert.header"),
    items: INSERT_HF_DROPDOWN_ITEMS,
}];

const INSERT_SYMBOLS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("insert.equation"),
        RibbonItemSpec::Slot("insert.symbol"),
    ],
    bottom: &[RibbonItemSpec::Slot("insert.dropCap")],
}];

const INSERT_FORMS_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("insert.contentControl"),
    RibbonMenuEntry::Slot("form.properties"),
    RibbonMenuEntry::Slot("form.designMode"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("form.prevField"),
    RibbonMenuEntry::Slot("form.nextField"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("form.validateAll"),
    RibbonMenuEntry::Slot("form.removeControl"),
];

const INSERT_FORMS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::Dropdown {
    id: "insert-forms",
    label_key: "forms.group",
    icon: IconName::SquareDashedText,
    primary_slot: Some("insert.contentControl"),
    items: INSERT_FORMS_DROPDOWN_ITEMS,
}];

const INSERT_OBJECTS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("insert.oleObject")],
    bottom: &[RibbonItemSpec::Slot("insert.media")],
}];

const DESIGN_FORMATTING_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("design.themes")],
    bottom: &[
        RibbonItemSpec::Slot("design.colors"),
        RibbonItemSpec::Slot("design.fonts"),
    ],
}];

const DESIGN_BACKGROUND_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("insert.watermark"),
        RibbonItemSpec::Slot("design.pageColor"),
    ],
    bottom: &[RibbonItemSpec::Slot("design.pageBorders")],
}];

const LAYOUT_PAGE_SETUP_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("layout.margins"),
        RibbonItemSpec::Slot("layout.orientation"),
        RibbonItemSpec::Slot("layout.pageSize"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("layout.columns"),
        RibbonItemSpec::Slot("layout.lineNumbers"),
        RibbonItemSpec::Slot("layout.hyphenation"),
    ],
}];

const LAYOUT_PARAGRAPH_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("paragraph.decreaseIndent"),
        RibbonItemSpec::Slot("paragraph.increaseIndent"),
        RibbonItemSpec::Slot("paragraph.lineSpacing"),
    ],
    bottom: &[RibbonItemSpec::Slot("layout.paragraphComposer")],
}];

const REFERENCES_TOC_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::Slot("insert.toc")];

const REFERENCES_FOOTNOTES_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("insert.footnote")],
    bottom: &[RibbonItemSpec::Slot("insert.endnote")],
}];

const REFERENCES_CAPTIONS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("insert.caption"),
        RibbonItemSpec::Slot("insert.tableOfFigures"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("insert.crossReference"),
        RibbonItemSpec::Slot("fields.updateAll"),
    ],
}];

const REFERENCES_CITATIONS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("bibliography.insertCitation"),
        RibbonItemSpec::Slot("bibliography.manageSources"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("bibliography.style"),
        RibbonItemSpec::Slot("bibliography.insertBibliography"),
    ],
}];

const REFERENCES_INDEX_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("insert.markIndexEntry"),
        RibbonItemSpec::Slot("insert.markTcEntry"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("insert.index"),
        RibbonItemSpec::Slot("index.applyConcordance"),
    ],
}];

const REFERENCES_MASTER_LAYOUT: &[RibbonItemSpec] = &[
    RibbonItemSpec::Slot("master.manage"),
    RibbonItemSpec::Slot("master.convertToMaster"),
];

const REVIEW_PROOFING_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("tools.spelling"),
        RibbonItemSpec::Slot("tools.compliance"),
        RibbonItemSpec::Slot("tools.thesaurus"),
        RibbonItemSpec::Slot("tools.wordCount"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("tools.language"),
        RibbonItemSpec::Slot("tools.languagesOverview"),
        RibbonItemSpec::Slot("tools.dictionaries"),
        RibbonItemSpec::Slot("tools.fontViewer"),
        RibbonItemSpec::Slot("tools.mailMerge"),
    ],
}];

const REVIEW_COMMENTS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("comment.new"),
        RibbonItemSpec::Slot("comment.delete"),
        RibbonItemSpec::Slot("comment.show_pane"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("comment.prev"),
        RibbonItemSpec::Slot("comment.next"),
    ],
}];

const REVIEW_PROTECT_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("review.protectDocument"),
    RibbonMenuEntry::Slot("review.inspectPrivacy"),
    RibbonMenuEntry::Slot("review.redact"),
];

const REVIEW_TRACKING_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("review.track_changes"),
        RibbonItemSpec::Slot("review.markup_mode"),
        RibbonItemSpec::Slot("review.show_markup"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("review.reviewing_pane"),
        RibbonItemSpec::CompactDropdown {
            id: "review-protect",
            label_key: "protectDocument.slotLabel",
            icon: IconName::ShieldCheck,
            primary_slot: Some("review.protectDocument"),
            items: REVIEW_PROTECT_DROPDOWN_ITEMS,
        },
    ],
}];

const REVIEW_ACCEPT_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("review.accept"),
    RibbonMenuEntry::Slot("review.accept_next"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("review.accept_all"),
];

const REVIEW_REJECT_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("review.reject"),
    RibbonMenuEntry::Slot("review.reject_next"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("review.reject_all"),
];

const REVIEW_CHANGES_LAYOUT: &[RibbonItemSpec] = &[
    RibbonItemSpec::Dropdown {
        id: "review-accept",
        label_key: "review.accept",
        icon: IconName::Check,
        primary_slot: Some("review.accept"),
        items: REVIEW_ACCEPT_DROPDOWN_ITEMS,
    },
    RibbonItemSpec::Dropdown {
        id: "review-reject",
        label_key: "review.reject",
        icon: IconName::X,
        primary_slot: Some("review.reject"),
        items: REVIEW_REJECT_DROPDOWN_ITEMS,
    },
    RibbonItemSpec::TwoRows {
        top: &[RibbonItemSpec::Slot("review.prev_change")],
        bottom: &[RibbonItemSpec::Slot("review.next_change")],
    },
];

const REVIEW_COMPARE_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("compare.documents")],
    bottom: &[RibbonItemSpec::Slot("review.merge")],
}];

const REVIEW_HISTORY_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("version.history")],
    bottom: &[RibbonItemSpec::Slot("version.save_named")],
}];

const VIEW_VIEWS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("view.printLayout"),
        RibbonItemSpec::Slot("view.webLayout"),
        RibbonItemSpec::Slot("view.outlineView"),
        RibbonItemSpec::Slot("view.draftView"),
        RibbonItemSpec::Slot("view.readMode"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("view.fullScreen"),
        RibbonItemSpec::Slot("view.printPreview"),
        RibbonItemSpec::Slot("view.chrome_mode"),
        RibbonItemSpec::Slot("view.direction"),
        RibbonItemSpec::Slot("view.setLocale"),
    ],
}];

const VIEW_GRID_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("view.gridlines"),
    RibbonMenuEntry::Slot("view.snapToGrid"),
    RibbonMenuEntry::Slot("view.baselineGrid"),
    RibbonMenuEntry::Slot("view.boundaries"),
];

const VIEW_PROOFING_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("tools.spelling"),
    RibbonMenuEntry::Slot("tools.language"),
    RibbonMenuEntry::Slot("tools.languagesOverview"),
    RibbonMenuEntry::Slot("tools.wordCount"),
];

const VIEW_SHOW_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("view.ruler"),
        RibbonItemSpec::Slot("view.navigationPane"),
        RibbonItemSpec::Slot("view.paragraphMarks"),
        RibbonItemSpec::CompactDropdown {
            id: "view-grid",
            label_key: "view.gridlines",
            icon: IconName::Grid3x3,
            primary_slot: Some("view.gridlines"),
            items: VIEW_GRID_DROPDOWN_ITEMS,
        },
        RibbonItemSpec::Slot("view.gridConfig"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("view.styleSpotlight"),
        RibbonItemSpec::Slot("view.languageTags"),
        RibbonItemSpec::Slot("view.hideWhitespace"),
        RibbonItemSpec::CompactDropdown {
            id: "view-proofing",
            label_key: "ribbon.groups.proofing",
            icon: IconName::SpellCheck,
            primary_slot: Some("tools.spelling"),
            items: VIEW_PROOFING_DROPDOWN_ITEMS,
        },
    ],
}];

const VIEW_APPEARANCE_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("view.theme"),
        RibbonItemSpec::Slot("view.darkCanvas"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("view.uiScale"),
        RibbonItemSpec::Slot("view.ribbonCollapsed"),
    ],
}];

const VIEW_ZOOM_FIT_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("view.zoom_fit_width"),
    RibbonMenuEntry::Slot("view.zoom_fit_page"),
    RibbonMenuEntry::Slot("view.zoom_optimal"),
];

const VIEW_ZOOM_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("view.zoom_out"),
        RibbonItemSpec::Slot("view.zoom"),
        RibbonItemSpec::Slot("view.zoom_in"),
        RibbonItemSpec::CompactDropdown {
            id: "view-zoom-fit",
            label_key: "zoom.fitWidth",
            icon: IconName::Maximize2,
            primary_slot: Some("view.zoom_fit_width"),
            items: VIEW_ZOOM_FIT_DROPDOWN_ITEMS,
        },
    ],
    bottom: &[
        RibbonItemSpec::Slot("view.singlePage"),
        RibbonItemSpec::Slot("view.multiPage"),
        RibbonItemSpec::Slot("view.bookView"),
    ],
}];

const VIEW_WINDOW_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("view.splitView")],
    bottom: &[RibbonItemSpec::Slot("view.splitSideBySide")],
}];

const TABLE_ROWS_COLS_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("table.insertRowAbove"),
    RibbonMenuEntry::Slot("table.insertRowBelow"),
    RibbonMenuEntry::Slot("table.deleteRow"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("table.insertColumnLeft"),
    RibbonMenuEntry::Slot("table.insertColumnRight"),
    RibbonMenuEntry::Slot("table.deleteColumn"),
];

const TABLE_ROWS_COLUMNS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::Dropdown {
    id: "table-rows-cols",
    label_key: "tableSidebar.rowsAndColumns",
    icon: IconName::Table,
    primary_slot: Some("table.insertRowBelow"),
    items: TABLE_ROWS_COLS_DROPDOWN_ITEMS,
}];

const TABLE_MERGE_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("table.mergeCells")],
    bottom: &[RibbonItemSpec::Slot("table.splitCell")],
}];

const TABLE_STYLE_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("table.cellFill"),
        RibbonItemSpec::Slot("table.cellBorders"),
        RibbonItemSpec::Slot("table.cellAlign"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("table.rowHeight"),
        RibbonItemSpec::Slot("table.editTableStyle"),
    ],
}];

const TABLE_DATA_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("table.sort"),
        RibbonItemSpec::Slot("table.formula"),
    ],
    bottom: &[RibbonItemSpec::Slot("table.convertTableToText")],
}];

const PICTURE_ADJUST_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("image.colorMode")],
    bottom: &[
        RibbonItemSpec::Slot("image.compress"),
        RibbonItemSpec::Slot("image.resetEffects"),
    ],
}];

const PICTURE_ROTATE_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("image.rotateClockwise"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("image.flipHorizontal"),
    RibbonMenuEntry::Slot("image.flipVertical"),
];

const PICTURE_ARRANGE_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("image.wrap")],
    bottom: &[RibbonItemSpec::CompactDropdown {
        id: "picture-rotate",
        label_key: "imageTransform.rotateClockwise",
        icon: IconName::RotateCw,
        primary_slot: Some("image.rotateClockwise"),
        items: PICTURE_ROTATE_DROPDOWN_ITEMS,
    }],
}];

const PICTURE_SIZE_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("image.crop"),
        RibbonItemSpec::Slot("image.resize"),
    ],
    bottom: &[RibbonItemSpec::Slot("image.delete")],
}];

const HF_INSERT_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("insert.header"),
        RibbonItemSpec::Slot("insert.footer"),
        RibbonItemSpec::Slot("insert.pageNumber"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("headerFooter.totalPages"),
        RibbonItemSpec::Slot("headerFooter.insertDate"),
    ],
}];

const HF_NAVIGATION_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("headerFooter.goToHeader"),
        RibbonItemSpec::Slot("headerFooter.goToFooter"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("headerFooter.prevSection"),
        RibbonItemSpec::Slot("headerFooter.nextSection"),
    ],
}];

const HF_OPTIONS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("headerFooter.differentFirstPage"),
        RibbonItemSpec::Slot("headerFooter.differentOddEven"),
    ],
    bottom: &[RibbonItemSpec::Slot("headerFooter.linkToPrevious")],
}];

const HF_POSITION_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("headerFooter.headerDistance")],
    bottom: &[RibbonItemSpec::Slot("headerFooter.footerDistance")],
}];

const HF_CLOSE_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("headerFooter.removeHeader"),
        RibbonItemSpec::Slot("headerFooter.removeFooter"),
    ],
    bottom: &[RibbonItemSpec::Slot("headerFooter.close")],
}];

const EQUATION_TOOLS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("equation.edit"),
        RibbonItemSpec::Slot("equation.fraction"),
        RibbonItemSpec::Slot("equation.sqrt"),
        RibbonItemSpec::Slot("equation.integral"),
        RibbonItemSpec::Slot("equation.sum"),
    ],
    bottom: &[
        RibbonItemSpec::Slot("equation.matrix"),
        RibbonItemSpec::Slot("equation.brackets"),
        RibbonItemSpec::Slot("equation.superscript"),
        RibbonItemSpec::Slot("equation.subscript"),
    ],
}];

const EQUATION_SYMBOLS_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("insert.symbol")],
    bottom: &[RibbonItemSpec::Slot("equation.remove")],
}];

const SHAPE_INSERT_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("insert.shape")],
    bottom: &[RibbonItemSpec::Slot("insert.textBox")],
}];

const SHAPE_STYLE_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[
        RibbonItemSpec::Slot("shape.fillColor"),
        RibbonItemSpec::Slot("shape.outlineColor"),
    ],
    bottom: &[RibbonItemSpec::Slot("shape.outlineDash")],
}];

const SHAPE_TEXT_BOX_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("shape.editText")],
    bottom: &[
        RibbonItemSpec::Slot("shape.linkTextBox"),
        RibbonItemSpec::Slot("shape.unlinkTextBox"),
    ],
}];

const SHAPE_ROTATE_DROPDOWN_ITEMS: &[RibbonMenuEntry] = &[
    RibbonMenuEntry::Slot("shape.rotateClockwise"),
    RibbonMenuEntry::Separator,
    RibbonMenuEntry::Slot("shape.flipHorizontal"),
    RibbonMenuEntry::Slot("shape.flipVertical"),
];

const SHAPE_ARRANGE_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("shape.wrap")],
    bottom: &[RibbonItemSpec::CompactDropdown {
        id: "shape-rotate",
        label_key: "imageTransform.rotateClockwise",
        icon: IconName::RotateCw,
        primary_slot: Some("shape.rotateClockwise"),
        items: SHAPE_ROTATE_DROPDOWN_ITEMS,
    }],
}];

const SHAPE_SIZE_LAYOUT: &[RibbonItemSpec] = &[RibbonItemSpec::TwoRows {
    top: &[RibbonItemSpec::Slot("shape.resize")],
    bottom: &[RibbonItemSpec::Slot("shape.delete")],
}];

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
            | ActivePanel::TableSettings => Some(Self::Start),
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
