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

/// Returns the scrollable content width inside a Navigation viewport after reserving the scrollbar gutter.
#[must_use]
pub(crate) fn nav_scroll_content_width_px(viewport_width_px: f32) -> f32 {
    if !viewport_width_px.is_finite() {
        return 0.0;
    }
    (viewport_width_px - NAV_SCROLLBAR_GUTTER_PX).max(0.0)
}

/// Returns total right padding in logical pixels needed to keep scrollable row text clear of the overlay scrollbar.
#[must_use]
pub(crate) fn nav_scroll_content_padding_right_px(base_pad_px: f32) -> f32 {
    if !base_pad_px.is_finite() {
        return NAV_SCROLLBAR_GUTTER_PX;
    }
    base_pad_px.max(0.0) + NAV_SCROLLBAR_GUTTER_PX
}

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

/// Returns visible Ribbon tabs ordered by `RIBBON_TABS`, hiding contextual tabs unless active.
#[must_use]
pub fn visible_ribbon_tabs(
    session: &EditorSession,
    chrome: &DesktopChromeState,
) -> Vec<ProjectedRibbonTab> {
    HostChromeRouter::project_ribbon_tabs(session, chrome)
}

/// Applies one Style Gallery chip (`"styles.gallery"` -> `"style.apply"` command) through the host router.
pub fn apply_style_gallery_chip(
    state: &mut DocumentWindowState,
    style_id: &str,
    callbacks: &mut dyn ChromeHostCallbacks,
) -> ChromeActivationResult {
    HostChromeRouter::activate_slot(
        state,
        "styles.gallery",
        Some(Value::String(style_id.to_owned())),
        callbacks,
    )
}

/// Clears direct formatting through `"text.clearFormatting"` via the host chrome router.
pub fn apply_clear_direct_formatting(
    state: &mut DocumentWindowState,
    callbacks: &mut dyn ChromeHostCallbacks,
) -> ChromeActivationResult {
    HostChromeRouter::activate_slot(state, "text.clearFormatting", None, callbacks)
}

/// Filters recent files so symlinks and out-of-root paths in confined sandboxes are never exposed.
#[must_use]
pub fn filter_recent_files_for_sandbox(
    recent_files: &[PathBuf],
    sandbox: &PathSandbox,
) -> Vec<PathBuf> {
    let mut visible = Vec::new();
    for path in recent_files.iter().take(MAX_RECENT_FILES) {
        if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            continue;
        }
        if !sandbox.is_confined() || sandbox.resolve_read_path(path).is_ok() {
            visible.push(path.clone());
        }
    }
    visible
}

/// Scans personal `.dotx` templates inside `profile.templates_dir()`, gated by `PathSandbox`.
#[must_use]
pub fn load_backstage_personal_templates(
    profile: &ProfilePaths,
    sandbox: &PathSandbox,
) -> Vec<PathBuf> {
    scan_personal_templates(profile, sandbox)
}

/// Scans personal `.dotx` templates inside `profile.locale_templates_dir(lang_tag)`, gated by `PathSandbox`.
#[must_use]
pub fn load_backstage_personal_templates_for_language(
    profile: &ProfilePaths,
    sandbox: &PathSandbox,
    lang_tag: &str,
) -> Vec<PathBuf> {
    scan_personal_templates_for_language(profile, sandbox, lang_tag)
}

/// Collects Navigation Pane headings (`Heading 1`..`Heading 6` / `w:outlineLvl`) and page count.
#[must_use]
pub fn collect_navigation_outline(layout: &DocumentLayout) -> NavigationOutlineModel {
    collect_navigation_outline_with_stats(layout, &[])
}

/// Collects Navigation Pane headings with precomputed per-heading word and character counts.
#[must_use]
pub fn collect_navigation_outline_with_stats(
    layout: &DocumentLayout,
    stats: &[HeadingCountStats],
) -> NavigationOutlineModel {
    let headings = layout
        .toc_entries
        .iter()
        .filter(|entry| entry.tc_identifier.is_none() && (1..=9).contains(&entry.level))
        .map(|entry| {
            let (word_count, char_count) = stats
                .iter()
                .find(|s| s.target_paragraph_id == entry.target_paragraph_id)
                .map_or((0, 0), |s| (s.word_count, s.char_count));
            NavigationHeadingItem {
                title: entry.title.clone(),
                level: entry.level,
                page_index: entry.page_index,
                page_number: entry.page_number.clone(),
                target_paragraph_id: entry.target_paragraph_id,
                word_count,
                char_count,
            }
        })
        .collect();

    NavigationOutlineModel {
        headings,
        total_pages: layout.pages.len().max(1),
    }
}

/// Moves the editor caret to the start of `target_paragraph_id` in the body story.
pub fn jump_caret_to_heading(
    session: &mut EditorSession,
    target_paragraph_id: NodeId,
) -> Result<(), CommandError> {
    if find_element_in_part(session.package().main_part(), target_paragraph_id).is_none() {
        return Err(CommandError::BadRequest(format!(
            "heading paragraph `{target_paragraph_id:?}` no longer exists"
        )));
    }
    let pos = CaretPosition {
        part_id: session.package().main_part_id().clone(),
        paragraph_id: target_paragraph_id,
        utf16_offset: 0,
    };
    session.set_selection(rocx_commands::DocumentSelection::collapsed(
        StoryScope::Body,
        pos,
    ))?;
    Ok(())
}

fn first_body_paragraph_on_page(page: &PageLayout, main_part_id: &PartId) -> Option<NodeId> {
    for col in page.columns.iter() {
        for block in col.blocks.iter() {
            if let BlockBox::Paragraph(para) = block
                && &para.part_id == main_part_id
            {
                return Some(para.paragraph_id);
            }
        }
    }
    None
}

/// Jumps caret to the first paragraph of `page_index` (when present) and returns target page Y offset in pt.
pub fn jump_caret_to_page(
    session: &mut EditorSession,
    layout: &DocumentLayout,
    page_index: usize,
) -> Result<f64, CommandError> {
    let page = layout.pages.get(page_index).ok_or_else(|| {
        CommandError::BadRequest(format!("page index `{page_index}` out of range"))
    })?;
    let main_id = session.package().main_part_id().clone();
    if let Some(para_id) = first_body_paragraph_on_page(page, &main_id) {
        let _ = jump_caret_to_heading(session, para_id);
    }
    let mut y_pt = 0.0f64;
    for prev in layout.pages.iter().take(page_index) {
        y_pt += prev.height_pt + 20.0;
    }
    Ok(y_pt)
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

/// Executes Navigation Quick Find and returns matched story/comment hits or a user-facing error.
pub fn compute_quick_find_matches(
    session: &EditorSession,
    req: &QuickFindRequest<'_>,
) -> Result<Vec<FindMatch>, String> {
    if req.query.is_empty() {
        return Ok(Vec::new());
    }
    let scope = if req.search_comments {
        FindScope::DocumentAndComments
    } else {
        FindScope::ActiveStory
    };
    find_all(
        session,
        req.query,
        &FindOptions {
            match_case: req.match_case,
            whole_word: req.whole_word,
            wrap: true,
            story: None,
            match_mode: req.match_mode,
            scope,
            ..Default::default()
        },
    )
    .map_err(|err| err.to_string())
}

/// Moves selection in `session` to highlight a [`FindMatch`] hit precisely by UTF-16 offset,
/// or activates the matched comment and selects its document anchor when `hit.comment_id` is set.
pub fn jump_selection_to_find_match(
    session: &mut EditorSession,
    hit: &FindMatch,
) -> Result<(), CommandError> {
    if let Some(comment_id) = hit.comment_id.as_deref() {
        let _ = crate::ui::review_panes::jump_to_comment(session, comment_id);
        return Ok(());
    }
    session.set_active_comment_id(None);
    let start_utf16 = u32::try_from(hit.start_utf16).unwrap_or(0);
    let end_utf16 = u32::try_from(hit.end_utf16).unwrap_or(start_utf16);
    let anchor = CaretPosition {
        part_id: hit.part_id.clone(),
        paragraph_id: hit.paragraph_id,
        utf16_offset: start_utf16,
    };
    let focus = CaretPosition {
        part_id: hit.part_id.clone(),
        paragraph_id: hit.paragraph_id,
        utf16_offset: end_utf16,
    };
    let sel = rocx_commands::DocumentSelection::new(hit.story.clone(), anchor, focus)?;
    session.set_selection(sel)
}

/// Builds the explicit user-confirmation payload for Backstage's `Update Attached Template` action.
#[must_use]
pub fn backstage_update_template_payload(profile: &ProfilePaths, sandbox: &PathSandbox) -> Value {
    let mut map = serde_json::Map::new();
    map.insert("confirm".to_owned(), Value::Bool(true));
    if let Some(tpl_dir) = confined_templates_dir(profile, sandbox) {
        map.insert(
            "templatesDir".to_owned(),
            Value::String(tpl_dir.to_string_lossy().into_owned()),
        );
    }
    Value::Object(map)
}

fn yes_no_label(on: bool, cat: &Catalog) -> String {
    if on {
        cat.translate("contentControl.inspectorPanel.yes")
    } else {
        cat.translate("contentControl.inspectorPanel.no")
    }
}

fn attr_bool_on(val: Option<&str>) -> bool {
    val.is_none_or(|v| v != "0" && v != "false")
}

fn format_pt_from_twips(raw: &str, pt_unit: &str) -> String {
    raw.parse::<f64>()
        .map_or_else(|_| raw.to_owned(), |v| format!("{:.1} {pt_unit}", v / 20.0))
}

fn format_pt_from_half_pt(raw: &str, pt_unit: &str) -> String {
    raw.parse::<f64>()
        .map_or_else(|_| raw.to_owned(), |v| format!("{:.1} {pt_unit}", v / 2.0))
}

fn format_jc_label(raw: &str, cat: &Catalog) -> String {
    match raw {
        "left" | "start" => cat.translate("revisions.formattingDetails.left"),
        "center" => cat.translate("revisions.formattingDetails.center"),
        "right" | "end" => cat.translate("revisions.formattingDetails.right"),
        "both" => cat.translate("revisions.formattingDetails.both"),
        "distribute" => cat.translate("styleInspector.alignDistribute"),
        "lowKashida" => cat.translate("styleInspector.alignKashidaLow"),
        "mediumKashida" => cat.translate("styleInspector.alignKashidaMedium"),
        "highKashida" => cat.translate("styleInspector.alignKashidaHigh"),
        "thaiDistribute" => cat.translate("styleInspector.alignThaiDistribute"),
        _ => raw.to_owned(),
    }
}

fn format_paragraph_alignment(align: ParagraphAlignment, cat: &Catalog) -> String {
    match align {
        ParagraphAlignment::Left => cat.translate("revisions.formattingDetails.left"),
        ParagraphAlignment::Center => cat.translate("revisions.formattingDetails.center"),
        ParagraphAlignment::Right => cat.translate("revisions.formattingDetails.right"),
        ParagraphAlignment::Both => cat.translate("revisions.formattingDetails.both"),
        ParagraphAlignment::Distribute => cat.translate("styleInspector.alignDistribute"),
        ParagraphAlignment::LowKashida => cat.translate("styleInspector.alignKashidaLow"),
        ParagraphAlignment::MediumKashida => cat.translate("styleInspector.alignKashidaMedium"),
        ParagraphAlignment::HighKashida => cat.translate("styleInspector.alignKashidaHigh"),
        ParagraphAlignment::ThaiDistribute => cat.translate("styleInspector.alignThaiDistribute"),
    }
}

fn format_color_hex(raw: &str, cat: &Catalog) -> String {
    if raw.eq_ignore_ascii_case("auto") {
        cat.translate("revisions.formattingDetails.auto")
    } else if raw.eq_ignore_ascii_case("clear") || raw.eq_ignore_ascii_case("none") {
        cat.translate("colorPicker.noColor")
    } else if raw.len() == 6 && raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        format!("#{raw}")
    } else {
        raw.to_owned()
    }
}

fn format_line_spacing_value(el: &OoxmlElement, raw: &str, cat: &Catalog, pt_unit: &str) -> String {
    let Ok(val) = raw.parse::<f64>() else {
        return raw.to_owned();
    };
    match el.wml_attr("lineRule") {
        Some("exact") => {
            let pt = format!("{:.1}", val / 20.0);
            cat.format("lineSpacing.exactlyPoints", &[("value", pt.as_str())])
                .unwrap_or_else(|_| format!("{pt} {pt_unit}"))
        }
        Some("atLeast") => {
            let pt = format!("{:.1}", val / 20.0);
            cat.format("lineSpacing.atLeastPoints", &[("value", pt.as_str())])
                .unwrap_or_else(|_| format!("{pt} {pt_unit}"))
        }
        _ => format!("{:.2}x", val / 240.0),
    }
}

fn append_spacing_overrides(
    el: &OoxmlElement,
    cat: &Catalog,
    pt_unit: &str,
    out: &mut Vec<(String, String)>,
) {
    if let Some(before) = el.wml_attr("before") {
        out.push((
            cat.translate("revisions.formattingDetails.spaceBefore"),
            format_pt_from_twips(before, pt_unit),
        ));
    } else if el
        .wml_attr("beforeAutospacing")
        .is_some_and(|v| attr_bool_on(Some(v)))
    {
        out.push((
            cat.translate("revisions.formattingDetails.spaceBefore"),
            cat.translate("revisions.formattingDetails.auto"),
        ));
    }
    if let Some(after) = el.wml_attr("after") {
        out.push((
            cat.translate("revisions.formattingDetails.spaceAfter"),
            format_pt_from_twips(after, pt_unit),
        ));
    } else if el
        .wml_attr("afterAutospacing")
        .is_some_and(|v| attr_bool_on(Some(v)))
    {
        out.push((
            cat.translate("revisions.formattingDetails.spaceAfter"),
            cat.translate("revisions.formattingDetails.auto"),
        ));
    }
    if let Some(line) = el.wml_attr("line") {
        out.push((
            cat.translate("dialogs.paragraph.lineSpacing"),
            format_line_spacing_value(el, line, cat, pt_unit),
        ));
    }
}

fn append_indent_overrides(
    el: &OoxmlElement,
    cat: &Catalog,
    pt_unit: &str,
    out: &mut Vec<(String, String)>,
) {
    if let Some(left) = el.wml_attr("left").or_else(|| el.wml_attr("start")) {
        out.push((
            cat.translate("revisions.formattingDetails.leftIndent"),
            format_pt_from_twips(left, pt_unit),
        ));
    }
    if let Some(right) = el.wml_attr("right").or_else(|| el.wml_attr("end")) {
        out.push((
            cat.translate("revisions.formattingDetails.rightIndent"),
            format_pt_from_twips(right, pt_unit),
        ));
    }
    if let Some(first) = el.wml_attr("firstLine") {
        out.push((
            cat.translate("revisions.formattingDetails.firstLineIndent"),
            format_pt_from_twips(first, pt_unit),
        ));
    }
    if let Some(hanging) = el.wml_attr("hanging") {
        out.push((
            cat.translate("revisions.formattingDetails.hangingIndent"),
            format_pt_from_twips(hanging, pt_unit),
        ));
    }
}

fn format_pbdr_summary(el: &OoxmlElement, cat: &Catalog) -> String {
    let mut edges = Vec::new();
    for child in &el.children {
        let Some(edge_el) = child.as_element() else {
            continue;
        };
        if matches!(edge_el.wml_attr("val"), Some("none" | "nil")) {
            continue;
        }
        let label = match edge_el.local_name.as_ref() {
            "top" => cat.translate("table.borders.top"),
            "bottom" => cat.translate("table.borders.bottom"),
            "left" => cat.translate("table.borders.left"),
            "right" => cat.translate("table.borders.right"),
            other => other.to_owned(),
        };
        edges.push(label);
    }
    if edges.is_empty() {
        cat.translate("table.borders.none")
    } else {
        edges.join(", ")
    }
}

fn format_tabs_summary(el: &OoxmlElement, pt_unit: &str) -> String {
    let positions: Vec<String> = el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|c| c.is_wml("tab"))
        .filter_map(|t| t.wml_attr("pos"))
        .map(|pos| format_pt_from_twips(pos, pt_unit))
        .collect();
    positions.join(", ")
}

fn push_simple_p_override(
    tag: &str,
    el: &OoxmlElement,
    cat: &Catalog,
    out: &mut Vec<(String, String)>,
) {
    let on = attr_bool_on(el.wml_attr("val"));
    let pair = match tag {
        "jc" => (
            cat.translate("revisions.formattingDetails.alignment"),
            el.wml_attr("val")
                .map_or_else(String::new, |v| format_jc_label(v, cat)),
        ),
        "shd" => (
            cat.translate("desktop.paragraphShading"),
            format_color_hex(el.wml_attr("fill").unwrap_or("auto"), cat),
        ),
        "bidi" => (
            cat.translate("revisions.formattingDetails.direction"),
            if on {
                cat.translate("revisions.formattingDetails.rtl")
            } else {
                cat.translate("revisions.formattingDetails.ltr")
            },
        ),
        "contextualSpacing" => (
            cat.translate("dialogs.paragraph.contextualSpacing"),
            yes_no_label(on, cat),
        ),
        "keepNext" => (
            cat.translate("dialogs.paragraph.keepNext"),
            yes_no_label(on, cat),
        ),
        "keepLines" => (
            cat.translate("dialogs.paragraph.keepLines"),
            yes_no_label(on, cat),
        ),
        "widowControl" => (
            cat.translate("dialogs.paragraph.widowControl"),
            yes_no_label(on, cat),
        ),
        "pageBreakBefore" => (
            cat.translate("dialogs.paragraph.pageBreakBefore"),
            yes_no_label(on, cat),
        ),
        "pBdr" => (
            cat.translate("table.borders.tooltip"),
            format_pbdr_summary(el, cat),
        ),
        "numPr" => (
            cat.translate("formattingBar.groups.listFormatting"),
            yes_no_label(true, cat),
        ),
        "outlineLvl" => (
            cat.translate("styleInspector.outlineLevel"),
            el.wml_attr("val")
                .and_then(|v| v.parse::<u8>().ok())
                .map_or_else(|| "1".to_owned(), |l| (u16::from(l) + 1).to_string()),
        ),
        other => (
            other.to_owned(),
            el.wml_attr("val")
                .map(str::to_owned)
                .unwrap_or_else(|| yes_no_label(true, cat)),
        ),
    };
    out.push(pair);
}

fn collect_direct_p_overrides(ppr: &OoxmlElement, cat: &Catalog) -> Vec<(String, String)> {
    let pt_unit = cat.translate("revisions.formattingDetails.points");
    let mut out = Vec::new();
    for node in &ppr.children {
        let OoxmlNode::Element(el) = node else {
            continue;
        };
        let tag = el.local_name.as_ref();
        match tag {
            "pStyle" | "rPr" | "pPrChange" => {}
            "spacing" => append_spacing_overrides(el, cat, &pt_unit, &mut out),
            "ind" => append_indent_overrides(el, cat, &pt_unit, &mut out),
            "tabs" => {
                let summary = format_tabs_summary(el, &pt_unit);
                if !summary.is_empty() {
                    out.push((cat.translate("dialogs.paragraph.tabStops"), summary));
                }
            }
            _ => push_simple_p_override(tag, el, cat, &mut out),
        }
    }
    out
}

fn format_underline_val(val: &str, cat: &Catalog) -> String {
    match val {
        "none" => cat.translate("revisions.formattingDetails.none"),
        "single" => cat.translate("revisions.formattingDetails.single"),
        "double" => cat.translate("revisions.formattingDetails.double"),
        other => other.to_owned(),
    }
}

fn format_vert_align_val(val: &str, cat: &Catalog) -> String {
    match val {
        "superscript" => cat.translate("formattingBar.superscript"),
        "subscript" => cat.translate("formattingBar.subscript"),
        "baseline" => cat.translate("revisions.formattingDetails.default"),
        other => other.to_owned(),
    }
}

fn format_run_override_entry<'a, F, H>(
    tag: &str,
    attr: F,
    has_sibling: H,
    cat: &Catalog,
    pt_unit: &str,
) -> Option<(String, String)>
where
    F: Fn(&str) -> Option<&'a str>,
    H: Fn(&str) -> bool,
{
    match tag {
        "rStyle" | "rPrChange" => None,
        "szCs" if has_sibling("sz") => None,
        "bCs" if has_sibling("b") => None,
        "iCs" if has_sibling("i") => None,
        "rFonts" => {
            let fam = attr("ascii")
                .or_else(|| attr("hAnsi"))
                .or_else(|| attr("cs"))
                .or_else(|| attr("eastAsia"))
                .or_else(|| attr("asciiTheme"))?;
            Some((
                cat.translate("revisions.formattingDetails.fontFamily"),
                fam.to_owned(),
            ))
        }
        "sz" | "szCs" => Some((
            cat.translate("revisions.formattingDetails.fontSize"),
            format_pt_from_half_pt(attr("val")?, pt_unit),
        )),
        "b" | "bCs" => Some((
            cat.translate("revisions.formattingDetails.bold"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "i" | "iCs" => Some((
            cat.translate("revisions.formattingDetails.italic"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "u" => Some((
            cat.translate("revisions.formattingDetails.underline"),
            format_underline_val(attr("val").unwrap_or("single"), cat),
        )),
        "strike" => Some((
            cat.translate("revisions.formattingDetails.strike"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "dstrike" => Some((
            cat.translate("revisionMarkup.values.doubleStrikethrough"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "color" => Some((
            cat.translate("revisions.formattingDetails.color"),
            format_color_hex(attr("val").unwrap_or("auto"), cat),
        )),
        "highlight" => Some((
            cat.translate("revisions.formattingDetails.highlight"),
            format_color_hex(attr("val").unwrap_or("none"), cat),
        )),
        "vertAlign" => Some((
            cat.translate("formattingBar.groups.script"),
            format_vert_align_val(attr("val").unwrap_or("baseline"), cat),
        )),
        "caps" => Some((
            cat.translate("styleInspector.allCaps"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "smallCaps" => Some((
            cat.translate("styleInspector.smallCaps"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "spacing" => Some((
            cat.translate("styleInspector.characterSpacing"),
            format_pt_from_twips(attr("val")?, pt_unit),
        )),
        "w" => Some((
            cat.translate("styleInspector.horizontalScale"),
            format!("{}%", attr("val")?),
        )),
        "position" => Some((
            cat.translate("styleInspector.baselineShift"),
            format_pt_from_half_pt(attr("val")?, pt_unit),
        )),
        "kern" => Some((
            cat.translate("styleInspector.kerning"),
            format_pt_from_half_pt(attr("val")?, pt_unit),
        )),
        "rtl" => Some((
            cat.translate("revisions.formattingDetails.direction"),
            if attr_bool_on(attr("val")) {
                cat.translate("revisions.formattingDetails.rtl")
            } else {
                cat.translate("revisions.formattingDetails.ltr")
            },
        )),
        "lang" => {
            let lang = attr("val")
                .or_else(|| attr("eastAsia"))
                .or_else(|| attr("bidi"))?;
            Some((cat.translate("styleInspector.language"), lang.to_owned()))
        }
        "vanish" => Some((
            cat.translate("revisionMarkup.values.hidden"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "emboss" => Some((
            cat.translate("styleInspector.emboss"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "imprint" => Some((
            cat.translate("styleInspector.imprint"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "outline" => Some((
            cat.translate("shape.pane.outline"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "shadow" => Some((
            cat.translate("styleInspector.shadow"),
            yes_no_label(attr_bool_on(attr("val")), cat),
        )),
        "shd" => Some((
            cat.translate("desktop.paragraphShading"),
            format_color_hex(attr("fill").unwrap_or("auto"), cat),
        )),
        other => Some((
            other.to_owned(),
            attr("val")
                .map(str::to_owned)
                .unwrap_or_else(|| yes_no_label(true, cat)),
        )),
    }
}

fn collect_direct_r_overrides_elem(rpr: &OoxmlElement, cat: &Catalog) -> Vec<(String, String)> {
    let pt_unit = cat.translate("revisions.formattingDetails.points");
    let has_sibling = |name: &str| find_wml_child(rpr, name).is_some();
    let mut out = Vec::new();
    for node in &rpr.children {
        let OoxmlNode::Element(el) = node else {
            continue;
        };
        let attr = |key: &str| el.wml_attr(key);
        if let Some(entry) =
            format_run_override_entry(el.local_name.as_ref(), attr, has_sibling, cat, &pt_unit)
        {
            out.push(entry);
        }
    }
    out
}

fn collect_direct_r_overrides_props(
    props: &[OoxmlProperty],
    cat: &Catalog,
) -> Vec<(String, String)> {
    let pt_unit = cat.translate("revisions.formattingDetails.points");
    let has_sibling = |name: &str| props.iter().any(|p| p.local_name == name);
    let mut out = Vec::new();
    for prop in props {
        let attr = |key: &str| prop.attributes.get(key).map(String::as_str);
        if let Some(entry) =
            format_run_override_entry(&prop.local_name, attr, has_sibling, cat, &pt_unit)
        {
            out.push(entry);
        }
    }
    out
}

/// Summarizes applied styles and direct overrides using pre-resolved [`CaretResolvedFormatting`].
#[must_use]
pub fn build_style_inspector_summary_with_cascade(
    session: &EditorSession,
    caret_fmt: &CaretResolvedFormatting,
) -> StyleInspectorSummary {
    let pkg = session.package();
    let cat = catalog(session.locale());
    let pt_unit = cat.translate("revisions.formattingDetails.points");
    let caret = session.selection().focus();
    let story = session.selection().story();
    let para_opt =
        story_part_ref(pkg, story).and_then(|part| find_element_in_part(part, caret.paragraph_id));
    let ppr_opt = para_opt.and_then(|p| find_wml_child(p, "pPr"));
    let direct_p_style = ppr_opt
        .and_then(|ppr| find_wml_child(ppr, "pStyle"))
        .and_then(|el| el.wml_attr("val"))
        .map(str::to_owned);

    let effective_p_style_id = direct_p_style.or_else(|| {
        caret_fmt
            .paragraph_style
            .style_id
            .as_deref()
            .map(str::to_owned)
    });

    let chain_defs = effective_p_style_id
        .as_deref()
        .map(|sid| resolve_style_chain(pkg, sid))
        .unwrap_or_default();
    let paragraph_style_name = chain_defs
        .last()
        .map(|d| {
            if d.name.trim().is_empty() {
                d.style_id.clone()
            } else {
                d.name.clone()
            }
        })
        .or_else(|| effective_p_style_id.clone());
    let inheritance_chain = chain_defs
        .iter()
        .map(|d| {
            if d.name.trim().is_empty() {
                d.style_id.clone()
            } else {
                d.name.clone()
            }
        })
        .collect();

    let run_opt = para_opt.and_then(|p| active_run_at_caret(p, caret.utf16_offset));
    let rpr_opt = run_opt.and_then(|r| find_wml_child(r, "rPr")).or_else(|| {
        if run_opt.is_none() {
            ppr_opt.and_then(|ppr| find_wml_child(ppr, "rPr"))
        } else {
            None
        }
    });

    let (character_style_id, direct_run_overrides) = if session.selection().is_collapsed()
        && let Some(pending) = session.pending_run_props()
    {
        let char_style = pending
            .iter()
            .find(|p| p.local_name == "rStyle")
            .and_then(|p| p.attributes.get("val"))
            .cloned()
            .or_else(|| {
                rpr_opt
                    .and_then(|rpr| find_wml_child(rpr, "rStyle"))
                    .and_then(|el| el.wml_attr("val"))
                    .map(str::to_owned)
            });
        (char_style, collect_direct_r_overrides_props(pending, cat))
    } else {
        let char_style = rpr_opt
            .and_then(|rpr| find_wml_child(rpr, "rStyle"))
            .and_then(|el| el.wml_attr("val"))
            .map(str::to_owned);
        let overrides = rpr_opt
            .map(|rpr| collect_direct_r_overrides_elem(rpr, cat))
            .unwrap_or_default();
        (char_style, overrides)
    };

    let direct_paragraph_overrides = ppr_opt
        .map(|ppr| collect_direct_p_overrides(ppr, cat))
        .unwrap_or_default();
    let has_direct_formatting =
        !direct_paragraph_overrides.is_empty() || !direct_run_overrides.is_empty();

    let p = &caret_fmt.paragraph_style;
    let effective_paragraph_summary = vec![
        (
            cat.translate("revisions.formattingDetails.alignment"),
            format_paragraph_alignment(p.alignment, cat),
        ),
        (
            cat.translate("revisions.formattingDetails.spaceBefore"),
            format!("{:.1} {pt_unit}", p.space_before_pt),
        ),
        (
            cat.translate("revisions.formattingDetails.spaceAfter"),
            format!("{:.1} {pt_unit}", p.space_after_pt),
        ),
        (
            cat.translate("revisions.formattingDetails.leftIndent"),
            format!("{:.1} {pt_unit}", p.indent_left_pt),
        ),
    ];

    let r = &caret_fmt.run_style;
    let effective_run_summary = vec![
        (
            cat.translate("revisions.formattingDetails.fontFamily"),
            caret_fmt.font_family.clone(),
        ),
        (
            cat.translate("revisions.formattingDetails.fontSize"),
            format!("{:.1} {pt_unit}", caret_fmt.font_size_pt),
        ),
        (
            cat.translate("revisions.formattingDetails.bold"),
            yes_no_label(r.is_bold(), cat),
        ),
        (
            cat.translate("revisions.formattingDetails.italic"),
            yes_no_label(r.is_italic(), cat),
        ),
    ];

    let selected = rocx_commands::commands::styles::selection_styles(session);
    let mut paragraph_style_name = paragraph_style_name;
    let mut paragraph_style_id = effective_p_style_id;
    let mut inheritance_chain: Vec<String> = inheritance_chain;
    let mut character_style_id = character_style_id;
    if let Some(styles) = selected.as_ref() {
        if styles.mixed_paragraph {
            paragraph_style_id = None;
            paragraph_style_name = Some(cat.translate("dialogs.paragraph.mixed"));
            inheritance_chain.clear();
        }
        character_style_id = styles.character.clone();
    }
    let character_style_name = if selected.is_some_and(|s| s.mixed_character) {
        character_style_id = None;
        Some(cat.translate("dialogs.paragraph.mixed"))
    } else {
        character_style_id.as_ref().map(|id| {
            rocx_store::get_style(pkg, id)
                .map(|d| d.name)
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| id.clone())
        })
    };
    StyleInspectorSummary {
        paragraph_style_id,
        paragraph_style_name,
        character_style_id,
        character_style_name,
        inheritance_chain,
        direct_paragraph_overrides,
        direct_run_overrides,
        effective_paragraph_summary,
        effective_run_summary,
        has_direct_formatting,
    }
}

/// Summarizes applied paragraph/character styles plus direct paragraph and run overrides at caret.
#[must_use]
pub fn build_style_inspector_summary(session: &EditorSession) -> StyleInspectorSummary {
    let caret_fmt = resolve_caret_formatting(session);
    build_style_inspector_summary_with_cascade(session, &caret_fmt)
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

fn render_qat_customize_button(props: &QatHeaderProps<'_>, cat: &Catalog) -> AnyElement {
    let vis = props.state.chrome.feature_visibility;
    let items = build_toolbar_customize_menu_items(
        "qat",
        &props.state.chrome.qat_slots,
        props.state.session.locale(),
        &vis,
    );
    let reset_label = cat.translate("qat.resetDefaults");
    let tip = cat.translate("qat.customize");
    let on_toggle = Rc::clone(&props.on_toggle_qat_slot);
    let on_reset = Rc::clone(&props.on_reset_qat_slots);

    Button::new("qat-customize-btn")
        .icon(lucide_15_icon(IconName::EllipsisVertical))
        .small()
        .ghost()
        .tooltip(tip)
        .dropdown_menu(move |menu: PopupMenu, _, _| {
            populate_toolbar_customize_menu(menu, &items, &reset_label, &on_toggle, &on_reset)
        })
        .into_any_element()
}

/// Renders the top Quick Access Toolbar + centered filename/dirty/`[Template]` + mode switcher.
#[must_use]
pub fn render_qat_title_header(props: &QatHeaderProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.state.session.locale());
    let projected_qat =
        HostChromeRouter::project_qat_slots(&props.state.session, &props.state.chrome);
    let mut left = h_flex().flex_row_dir(cx).gap_1p5().items_center();
    if let Some(brand_icon) = render_brand_icon(48, cx) {
        left = left.child(
            div().id("rocx-qat-brand-mark").flex_none().pr_1p5().child(
                img(ImageSource::Render(brand_icon))
                    .w(px(24.0))
                    .h(px(24.0))
                    .object_fit(ObjectFit::Contain),
            ),
        );
    }

    let qat_keytips = (props.keytips.active && props.keytips.layer == KeyTipLayer::TopBar)
        .then(|| qat_keytip_entries(&props.state.chrome.qat_slots));
    let qat_len = projected_qat.len();
    let qat_drop_idx = props.toolbar_custom.and_then(|c| {
        c.drag_state
            .as_ref()
            .filter(|d| d.toolbar_id == "qat")
            .map(|d| d.hover_index)
    });
    if let Some(custom) = props.toolbar_custom {
        reset_toolbar_bounds_slot_count(&custom.item_bounds, "qat", qat_len);
    }
    for (idx, projected) in projected_qat.into_iter().enumerate() {
        if qat_drop_idx == Some(idx) {
            left = left.child(render_toolbar_drop_bar(cx));
        }
        let slot_id = projected.descriptor.id;
        let slot_label = projected.label.clone();
        let tip = if !projected.state.enabled && !projected.state.disabled_reason.is_empty() {
            format!("{} — {}", projected.label, projected.state.disabled_reason)
        } else {
            projected.label
        };
        let dispatch = Rc::clone(&props.on_slot);
        let btn = Button::new(SharedString::from(format!("qat-{slot_id}")))
            .icon(lucide_15_icon(slot_icon(slot_id)))
            .large()
            .ghost()
            .disabled(!projected.state.enabled)
            .tooltip(tip)
            .on_click(move |_, window, cx| dispatch(slot_id, None, window, cx))
            .into_any_element();
        let badged = if let Some(ref entries) = qat_keytips
            && let Some(entry) = entries.get(idx)
            && entry.code.starts_with(&props.keytips.buffer)
        {
            wrap_with_keytip_badge(btn, entry.code, &props.keytips.buffer, cx)
        } else {
            btn
        };
        let movable = match props.toolbar_custom {
            Some(custom) => wrap_movable_toolbar_slot(badged, "qat", slot_id, idx, custom),
            None => badged,
        };
        let child = wrap_help_target(
            movable,
            props.help_registry,
            HelpTarget::Slot(slot_id),
            HELP_PRIORITY_CONTROL,
            slot_label,
        );
        left = left.child(child);
    }
    if let Some(drop_idx) = qat_drop_idx
        && drop_idx >= qat_len
    {
        left = left.child(render_toolbar_drop_bar(cx));
    }
    left = left.child(render_qat_customize_button(props, cat));

    let title_str = props.state.window_title();

    let center = h_flex().flex_row_dir(cx).gap_2().items_center().child(
        div()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .truncate()
            .child(title_str),
    );

    let right = h_flex()
        .flex_row_dir(cx)
        .gap_2()
        .items_center()
        .when_some(props.state.chrome.last_status_banner.clone(), |row, msg| {
            row.child(div().text_xs().text_color(cx.theme().danger).child(msg))
        })
        .when_some(props.state.chrome.control_badge.clone(), |row, badge| {
            row.child(
                div()
                    .px_2()
                    .py_0p5()
                    .rounded_sm()
                    .border_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(badge),
            )
        });

    let qat_label: SharedString = cat.translate("qat.customize").into();
    h_flex()
        .id("rocx-qat-header")
        .relative()
        .flex_none()
        .w_full()
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .px_3()
        .py_1p5()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.qat_bg)
        .child(left)
        .child(center)
        .child(right)
        .when_some(props.help_registry, |el, reg| {
            let reg = reg.clone();
            el.child(
                canvas(
                    move |bounds, _, _| {
                        reg.record(
                            bounds,
                            HelpTarget::Qat,
                            HELP_PRIORITY_CONTAINER,
                            qat_label.clone(),
                        );
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
        })
        .into_any_element()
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

fn render_ribbon_groups_strip(
    id: &'static str,
    tab: Option<&ProjectedRibbonTab>,
    slot_ctx: &SlotRenderContext<'_>,
    tab_keytips: Option<(&'static str, &str)>,
    tokens: ChromeUiTokens,
    cx: &App,
) -> gpui_kit::Stateful<gpui_kit::Div> {
    let mut groups_row = h_flex()
        .id(id)
        .flex_row_dir(cx)
        .w_full()
        .px_2()
        .py_1()
        .gap_1p5()
        .items_stretch()
        .overflow_x_scroll()
        .bg(tokens.ribbon_strip_bg)
        .border_b_1()
        .border_color(tokens.ribbon_border);

    if let Some(tab) = tab {
        for group in &tab.groups {
            let grp = render_ribbon_group(group, slot_ctx, tab_keytips, cx);
            groups_row = groups_row.child(wrap_help_target(
                grp,
                slot_ctx.help_registry,
                HelpTarget::RibbonGroup {
                    tab_id: tab.id,
                    group_id: group.id,
                },
                HELP_PRIORITY_CONTAINER,
                group.label.clone(),
            ));
        }
    }
    groups_row
}

fn render_ribbon_flyout_overlay(
    tab: &ProjectedRibbonTab,
    slot_ctx: &SlotRenderContext<'_>,
    tab_keytips: Option<(&'static str, &str)>,
    tokens: ChromeUiTokens,
    tab_bounds: Bounds<Pixels>,
    cx: &App,
) -> AnyElement {
    let strip = render_ribbon_groups_strip(
        "rocx-ribbon-flyout-strip",
        Some(tab),
        slot_ctx,
        tab_keytips,
        tokens,
        cx,
    )
    .shadow_md()
    .on_mouse_down(MouseButton::Left, |_, _, cx| {
        cx.stop_propagation();
    });
    let mut placed = anchored()
        .anchor(Anchor::TopLeft)
        .snap_to_window_with_margin(px(4.0));
    if tab_bounds.size.height > px(0.0) {
        placed = placed.attach(tab_bounds, Anchor::BottomLeft);
    } else {
        placed = placed.position(point(px(0.0), px(88.0)));
    }
    let width = if tab_bounds.size.width > px(100.0) {
        tab_bounds.size.width
    } else {
        px(960.0)
    };
    deferred(
        placed.child(
            div()
                .w(width)
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(strip),
        ),
    )
    .with_priority(POPUP_PRIORITY)
    .into_any_element()
}

fn ribbon_tab_accent(tab_id: &str, tokens: ChromeUiTokens) -> Option<gpui_kit::Hsla> {
    match tab_id {
        "table" | "headerFooter" => Some(tokens.contextual_table_accent),
        "picture" | "equation" | "shape" => Some(tokens.contextual_picture_accent),
        _ => None,
    }
}

/// Resolves the index in `headers` that should appear selected in the Modern Ribbon tab bar.
fn selected_ribbon_tab_index(
    headers: &[RibbonTabHeader],
    active_ribbon_tab: &str,
    backstage_open: bool,
) -> Option<usize> {
    if backstage_open {
        headers.iter().position(|t| t.is_backstage)
    } else {
        headers
            .iter()
            .position(|t| !t.is_backstage && t.id == active_ribbon_tab)
            .or_else(|| headers.iter().position(|t| !t.is_backstage))
    }
}

/// Resolves the non-backstage ribbon tab ID whose command strip should be displayed.
fn active_strip_tab_id(
    headers: &[RibbonTabHeader],
    active_ribbon_tab: &str,
) -> Option<&'static str> {
    headers
        .iter()
        .find(|t| !t.is_backstage && t.id == active_ribbon_tab)
        .or_else(|| headers.iter().find(|t| !t.is_backstage))
        .map(|t| t.id)
}

/// Renders Mode 1 Modern Word Ribbon TabBar + active Ribbon group strip (or transient flyout when collapsed).
#[must_use]
pub fn render_ribbon_tabs_and_strip(props: &RibbonRenderProps<'_>, cx: &App) -> AnyElement {
    let headers = HostChromeRouter::visible_ribbon_tab_headers_for_chrome(
        &props.state.session,
        &props.state.chrome,
    );

    let cat = catalog(props.state.session.locale());
    let show_top_keytips = props.keytips.active && props.keytips.layer == KeyTipLayer::TopBar;
    let keytip_buf = props.keytips.buffer.as_str();

    let selected_tab_ix = selected_ribbon_tab_index(
        &headers,
        props.state.chrome.active_ribbon_tab,
        props.state.chrome.backstage_open,
    );

    let tab_ids: Vec<&'static str> = headers.iter().map(|t| t.id).collect();
    let on_tab_click = Rc::clone(&props.on_select_tab);
    let mut tab_bar = TabBar::new("rocx-ribbon-tabs")
        .underline()
        .when_some(selected_tab_ix, |bar, ix| bar.selected_index(ix))
        .on_click(move |ix, window, cx| {
            if let Some(tab_id) = tab_ids.get(*ix) {
                on_tab_click(tab_id, window, cx);
            }
        });

    for tab in &headers {
        let mut item = Tab::new().label(tab.label.clone());
        if let Some(accent) = ribbon_tab_accent(tab.id, props.tokens) {
            item = item.text_color(accent);
        }
        if show_top_keytips
            && let Some(code) = tab_keytip_code(tab.id)
            && code.starts_with(keytip_buf)
        {
            item = item.suffix(render_keytip_badge(code, keytip_buf, cx));
        }
        if let Some(reg) = props.help_registry {
            let reg = reg.clone();
            let tid = tab.id;
            let lbl: SharedString = tab.label.clone().into();
            item = item.child(
                canvas(
                    move |bounds, _, _| {
                        reg.record(
                            bounds,
                            HelpTarget::RibbonTab(tid),
                            HELP_PRIORITY_CONTROL,
                            lbl.clone(),
                        );
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            );
        }
        tab_bar = tab_bar.child(item);
    }

    let collapsed = props.state.chrome.ribbon_collapsed;
    let chevron_icon = if collapsed {
        IconName::ChevronDown
    } else {
        IconName::ChevronUp
    };
    let on_collapse = Rc::clone(&props.on_slot);
    let collapse_btn = wrap_help_target(
        Button::new("ribbon-collapse-chevron")
            .icon(lucide_15_icon(chevron_icon))
            .small()
            .ghost()
            .tooltip(cat.translate("view.ribbonCollapsed"))
            .on_click(move |_, window, cx| on_collapse("view.ribbonCollapsed", None, window, cx))
            .into_any_element(),
        props.help_registry,
        HelpTarget::Slot("view.ribbonCollapsed"),
        HELP_PRIORITY_CONTROL,
        cat.translate("view.ribbonCollapsed"),
    );

    let caret_fmt = props.caret_formatting;
    let slot_ctx = SlotRenderContext {
        id_prefix: "ribbon",
        locale: props.state.session.locale(),
        compact: false,
        fonts: props.fonts,
        styles: props.styles,
        active_style_id: caret_fmt.paragraph_style.style_id.as_deref(),
        citation_style: props.package_meta.citation_style,
        active_color_scheme: props.package_meta.active_color_scheme,
        active_font_scheme: props.package_meta.active_font_scheme,
        current_font_family: &caret_fmt.font_family,
        current_font_size_pt: caret_fmt.font_size_pt,
        current_line_spacing_multiple: crate::ui::slot_widgets::line_spacing_multiple_from_style(
            caret_fmt.paragraph_style.line_spacing,
        ),
        current_zoom: props.state.session.zoom(),
        markup_mode: props.state.session.markup_mode(),
        markup_filter: props.state.session.markup_filter(),
        ui_theme_preference: props.state.session.ui_theme_preference(),
        ui_scale: props.state.session.ui_scale(),
        grid_config: props.state.session.grid_config().sanitized(),
        reviewers: props.reviewers,
        author_colors: props.author_colors,
        image_crop_mode: props.state.chrome.image_crop_mode,
        hf_header_distance_twips: props.package_meta.hf_header_distance_twips,
        hf_footer_distance_twips: props.package_meta.hf_footer_distance_twips,
        tokens: props.tokens,
        on_slot: Rc::clone(&props.on_slot),
        on_open_styles_pane: Some(Rc::clone(&props.on_open_styles_pane)),
        on_live_preview: props.on_live_preview.clone(),
        on_open_color_picker: props.on_open_color_picker.clone(),
        help_registry: props.help_registry,
    };

    let show_inline_strip = !props.state.chrome.backstage_open && !collapsed;
    let active_tab_id = active_strip_tab_id(&headers, props.state.chrome.active_ribbon_tab);
    let active_tab = show_inline_strip
        .then_some(active_tab_id)
        .flatten()
        .and_then(|id| {
            HostChromeRouter::project_ribbon_tab(&props.state.session, &props.state.chrome, id)
        });
    let flyout_tab = if collapsed
        && !props.state.chrome.backstage_open
        && !props.state.chrome.start_screen.visible
        && !props.state.chrome.document_library.visible
        && props.state.chrome.active_dialog == ActiveDialog::None
    {
        props
            .state
            .chrome
            .ribbon_flyout_tab
            .filter(|fid| headers.iter().any(|t| !t.is_backstage && t.id == *fid))
            .and_then(|fid| {
                HostChromeRouter::project_ribbon_tab(&props.state.session, &props.state.chrome, fid)
            })
    } else {
        None
    };

    let tab_bounds_cell = Rc::clone(&props.tab_bar_bounds);
    let recorded_bounds = props.tab_bar_bounds.get();

    let tab_keytips = if props.keytips.active
        && let KeyTipLayer::TabCommands(tid) = props.keytips.layer
    {
        Some((tid, props.keytips.buffer.as_str()))
    } else {
        None
    };

    v_flex()
        .id("rocx-ribbon-chrome")
        .flex_none()
        .w_full()
        .bg(props.tokens.ribbon_tab_bar_bg)
        .child(
            h_flex()
                .id("rocx-ribbon-tab-row")
                .relative()
                .flex_row_dir(cx)
                .justify_between()
                .items_center()
                .w_full()
                .px_2()
                .pt_1()
                .border_b_1()
                .border_color(props.tokens.ribbon_border)
                .on_mouse_down(MouseButton::Left, |_, _, cx| {
                    cx.stop_propagation();
                })
                .child(div().flex_1().min_w_0().child(tab_bar))
                .child(
                    h_flex()
                        .flex_none()
                        .flex_row_dir(cx)
                        .items_center()
                        .gap_1p5()
                        .pr_1()
                        .when(!props.state.chrome.backstage_open, |row| {
                            let vis = props.state.chrome.feature_visibility;
                            let master_subdocs = if vis.is_enabled(FeatureGroup::LargeDocuments) {
                                list_master_subdocs(props.state.session.package())
                            } else {
                                Vec::new()
                            };
                            row.when(!master_subdocs.is_empty(), |r| {
                                r.child(wrap_help_target(
                                    render_master_subdocs_menu_button(
                                        "ribbon-master-subdocs-btn",
                                        props.state.session.locale(),
                                        props.state.session.lifecycle().source_path.as_deref(),
                                        &master_subdocs,
                                        Rc::clone(&props.on_open_master_subdoc),
                                        cx,
                                    ),
                                    props.help_registry,
                                    HelpTarget::Slot("master.manage"),
                                    HELP_PRIORITY_CONTROL,
                                    cat.translate("desktop.masterBarButton"),
                                ))
                            })
                            .child(wrap_help_target(
                                render_editor_mode_menu(
                                    "ribbon-editor-mode-btn",
                                    &props.state.session,
                                    vis.is_enabled(FeatureGroup::Reviewing),
                                    Rc::clone(&props.on_slot),
                                    cx,
                                ),
                                props.help_registry,
                                HelpTarget::Slot("view.editorMode"),
                                HELP_PRIORITY_CONTROL,
                                cat.translate("view.editorMode"),
                            ))
                        })
                        .child(collapse_btn),
                )
                .child(
                    canvas(
                        move |bounds, _, _| tab_bounds_cell.set(bounds),
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0()
                    .size_full(),
                ),
        )
        .when(show_inline_strip, |container| {
            container.child(render_ribbon_groups_strip(
                "rocx-ribbon-strip",
                active_tab.as_ref(),
                &slot_ctx,
                tab_keytips,
                props.tokens,
                cx,
            ))
        })
        .when_some(flyout_tab, |container, tab| {
            container.child(render_ribbon_flyout_overlay(
                &tab,
                &slot_ctx,
                tab_keytips,
                props.tokens,
                recorded_bounds,
                cx,
            ))
        })
        .into_any_element()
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

fn read_mode_nav_cluster(props: &ReadModeBarProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let safe_total = props.total_pages.max(1);
    let safe_current = props.current_page.clamp(1, safe_total);
    let cur_str = safe_current.to_string();
    let tot_str = safe_total.to_string();
    let page_label = cat
        .format(
            "viewer.pageIndicator",
            &[("current", cur_str.as_str()), ("total", tot_str.as_str())],
        )
        .unwrap_or_else(|_| format!("{safe_current} / {safe_total}"));
    let is_book = props.state.session.page_spread_mode() == PageSpreadMode::BookView;

    let on_prev = Rc::clone(&props.on_prev_page);
    let on_next = Rc::clone(&props.on_next_page);
    let on_single = Rc::clone(&props.on_slot);
    let on_book = Rc::clone(&props.on_slot);

    h_flex()
        .flex_row_dir(cx)
        .gap_1p5()
        .items_center()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().primary)
                .px_1()
                .child(cat.translate("view.readMode")),
        )
        .child(
            Button::new("read-mode-prev-page-btn")
                .icon(lucide_15_icon(IconName::ChevronLeft))
                .xsmall()
                .ghost()
                .compact()
                .disabled(safe_current <= 1)
                .tooltip(cat.translate("readMode.previousPage"))
                .on_click(move |_, window, cx| on_prev(window, cx)),
        )
        .child(
            div()
                .id("read-mode-page-indicator")
                .px_1p5()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(page_label),
        )
        .child(
            Button::new("read-mode-next-page-btn")
                .icon(lucide_15_icon(IconName::ChevronRight))
                .xsmall()
                .ghost()
                .compact()
                .disabled(safe_current >= safe_total)
                .tooltip(cat.translate("readMode.nextPage"))
                .on_click(move |_, window, cx| on_next(window, cx)),
        )
        .child(
            div()
                .w(px(1.0))
                .h(px(16.0))
                .mx_1()
                .bg(props.tokens.ribbon_border),
        )
        .child(
            Button::new("read-mode-single-page-btn")
                .icon(lucide_15_icon(IconName::File))
                .label(cat.translate("view.singlePage"))
                .xsmall()
                .compact()
                .selected(!is_book)
                .when(!is_book, |b| b.primary())
                .when(is_book, |b| b.ghost())
                .tooltip(cat.translate("view.singlePage"))
                .on_click(move |_, window, cx| on_single("view.singlePage", None, window, cx)),
        )
        .when(
            props
                .state
                .chrome
                .feature_visibility
                .is_enabled(FeatureGroup::LargeDocuments),
            |row| {
                row.child(
                    Button::new("read-mode-book-view-btn")
                        .icon(lucide_15_icon(IconName::BookOpenText))
                        .label(cat.translate("view.bookView"))
                        .xsmall()
                        .compact()
                        .selected(is_book)
                        .when(is_book, |b| b.primary())
                        .when(!is_book, |b| b.ghost())
                        .tooltip(cat.translate("view.bookView"))
                        .on_click(move |_, window, cx| on_book("view.bookView", None, window, cx)),
                )
            },
        )
        .into_any_element()
}

fn read_mode_action_cluster(props: &ReadModeBarProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let zoom_pct = (props.state.session.zoom() * 100.0)
        .round()
        .clamp(20.0, 600.0) as u32;
    let zoom_label = format!("{zoom_pct}%");
    let on_zout = Rc::clone(&props.on_slot);
    let on_zin = Rc::clone(&props.on_slot);
    let on_find = Rc::clone(&props.on_slot);
    let on_edit = Rc::clone(&props.on_edit_document);

    h_flex()
        .flex_row_dir(cx)
        .gap_1p5()
        .items_center()
        .child(
            Button::new("read-mode-zoom-out-btn")
                .icon(lucide_15_icon(IconName::ZoomOut))
                .xsmall()
                .ghost()
                .compact()
                .tooltip(cat.translate("zoom.zoomOut"))
                .on_click(move |_, window, cx| on_zout("view.zoom_out", None, window, cx)),
        )
        .child(
            div()
                .id("read-mode-zoom-label")
                .px_1()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(zoom_label),
        )
        .child(
            Button::new("read-mode-zoom-in-btn")
                .icon(lucide_15_icon(IconName::ZoomIn))
                .xsmall()
                .ghost()
                .compact()
                .tooltip(cat.translate("zoom.zoomIn"))
                .on_click(move |_, window, cx| on_zin("view.zoom_in", None, window, cx)),
        )
        .child(
            div()
                .w(px(1.0))
                .h(px(16.0))
                .mx_1()
                .bg(props.tokens.ribbon_border),
        )
        .child(
            Button::new("read-mode-find-btn")
                .icon(lucide_15_icon(IconName::Search))
                .label(cat.translate("desktop.find"))
                .xsmall()
                .ghost()
                .tooltip(cat.translate("desktop.find"))
                .on_click(move |_, window, cx| on_find("edit.find", None, window, cx)),
        )
        .child(
            Button::new("read-mode-edit-doc-btn")
                .icon(lucide_15_icon(IconName::Pencil))
                .label(cat.translate("readMode.editDocument"))
                .xsmall()
                .primary()
                .tooltip(cat.translate("readMode.editDocument"))
                .on_click(move |_, window, cx| on_edit(window, cx)),
        )
        .into_any_element()
}

/// Renders the slim Read / Viewer Mode top bar replacing editing Ribbon/Classic toolbars.
#[must_use]
pub fn render_read_mode_top_bar(props: &ReadModeBarProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.state.session.locale());
    h_flex()
        .id("read-mode-top-bar")
        .flex_none()
        .w_full()
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .px_3()
        .py_1p5()
        .gap_2()
        .bg(props.tokens.pane_bg)
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .aria_label(cat.translate("readMode.toolbarLabel"))
        .child(read_mode_nav_cluster(props, cat, cx))
        .child(read_mode_action_cluster(props, cat, cx))
        .into_any_element()
}

/// Renders the unobtrusive top-right floating `Exit Full Screen` pill (`Esc` / `Ctrl+Shift+J`).
#[must_use]
pub fn render_full_screen_exit_pill(
    locale: Locale,
    on_slot: SlotDispatcher,
    cx: &App,
) -> AnyElement {
    let cat = catalog(locale);
    let label = cat.translate("view.exitFullScreen");
    let shortcut_hint = if cfg!(target_os = "macos") {
        "Esc / Cmd+Shift+J"
    } else {
        "Esc / Ctrl+Shift+J"
    };
    div()
        .id("full-screen-exit-pill")
        .absolute()
        .top_3()
        .right_4()
        .rounded_full()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().popover)
        .shadow_md()
        .px_2()
        .py_1()
        .child(
            Button::new("full-screen-exit-btn")
                .icon(lucide_15_icon(IconName::Minimize2))
                .label(label.clone())
                .xsmall()
                .ghost()
                .tooltip(format!("{label} ({shortcut_hint})"))
                .on_click(move |_, window, cx| {
                    on_slot(
                        "view.fullScreen",
                        Some(serde_json::json!(false)),
                        window,
                        cx,
                    );
                }),
        )
        .into_any_element()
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

/// Returns the declarative compact layout spec for `group_id`, if one is defined.
#[must_use]
pub fn ribbon_group_layout_spec(group_id: &str) -> Option<&'static [RibbonItemSpec]> {
    Some(match group_id {
        "home.history" => HOME_HISTORY_LAYOUT,
        "home.clipboard" => HOME_CLIPBOARD_LAYOUT,
        "home.font" => HOME_FONT_LAYOUT,
        "home.paragraph" => HOME_PARAGRAPH_LAYOUT,
        "home.styles" => HOME_STYLES_LAYOUT,
        "home.editing" => HOME_EDITING_LAYOUT,
        "insert.pages" => INSERT_PAGES_LAYOUT,
        "insert.tables" => INSERT_TABLES_LAYOUT,
        "insert.illustrations" => INSERT_ILLUSTRATIONS_LAYOUT,
        "insert.links" => INSERT_LINKS_LAYOUT,
        "insert.headerFooter" => INSERT_HEADER_FOOTER_LAYOUT,
        "insert.symbols" => INSERT_SYMBOLS_LAYOUT,
        "insert.forms" => INSERT_FORMS_LAYOUT,
        "insert.objects" => INSERT_OBJECTS_LAYOUT,
        "design.documentFormatting" => DESIGN_FORMATTING_LAYOUT,
        "design.pageBackground" => DESIGN_BACKGROUND_LAYOUT,
        "layout.pageSetup" => LAYOUT_PAGE_SETUP_LAYOUT,
        "layout.paragraph" => LAYOUT_PARAGRAPH_LAYOUT,
        "references.toc" => REFERENCES_TOC_LAYOUT,
        "references.footnotes" => REFERENCES_FOOTNOTES_LAYOUT,
        "references.captions" => REFERENCES_CAPTIONS_LAYOUT,
        "references.citations" => REFERENCES_CITATIONS_LAYOUT,
        "references.index" => REFERENCES_INDEX_LAYOUT,
        "references.master" => REFERENCES_MASTER_LAYOUT,
        "review.proofing" => REVIEW_PROOFING_LAYOUT,
        "review.comments" => REVIEW_COMMENTS_LAYOUT,
        "review.tracking" => REVIEW_TRACKING_LAYOUT,
        "review.changes" => REVIEW_CHANGES_LAYOUT,
        "review.compare" => REVIEW_COMPARE_LAYOUT,
        "review.history" => REVIEW_HISTORY_LAYOUT,
        "view.views" => VIEW_VIEWS_LAYOUT,
        "view.show" => VIEW_SHOW_LAYOUT,
        "view.appearance" => VIEW_APPEARANCE_LAYOUT,
        "view.zoom" => VIEW_ZOOM_LAYOUT,
        "view.window" => VIEW_WINDOW_LAYOUT,
        "table.rowsColumns" => TABLE_ROWS_COLUMNS_LAYOUT,
        "table.merge" => TABLE_MERGE_LAYOUT,
        "table.style" => TABLE_STYLE_LAYOUT,
        "table.data" => TABLE_DATA_LAYOUT,
        "picture.adjust" => PICTURE_ADJUST_LAYOUT,
        "picture.arrange" => PICTURE_ARRANGE_LAYOUT,
        "picture.size" => PICTURE_SIZE_LAYOUT,
        "headerFooter.insert" => HF_INSERT_LAYOUT,
        "headerFooter.navigation" => HF_NAVIGATION_LAYOUT,
        "headerFooter.options" => HF_OPTIONS_LAYOUT,
        "headerFooter.position" => HF_POSITION_LAYOUT,
        "headerFooter.close" => HF_CLOSE_LAYOUT,
        "equation.tools" => EQUATION_TOOLS_LAYOUT,
        "equation.symbols" => EQUATION_SYMBOLS_LAYOUT,
        "shape.insert" => SHAPE_INSERT_LAYOUT,
        "shape.style" => SHAPE_STYLE_LAYOUT,
        "shape.textBox" => SHAPE_TEXT_BOX_LAYOUT,
        "shape.arrange" => SHAPE_ARRANGE_LAYOUT,
        "shape.size" => SHAPE_SIZE_LAYOUT,
        _ => return None,
    })
}

/// Computes `(any_enabled, any_active)` across all slot entries in a grouped ribbon dropdown.
#[must_use]
pub(crate) fn grouped_dropdown_state(
    entries: &[RibbonMenuEntry],
    slots: &[ProjectedSlot],
) -> (bool, bool) {
    let mut any_enabled = false;
    let mut any_active = false;
    for entry in entries {
        if let RibbonMenuEntry::Slot(sid) = entry
            && let Some(slot) = slots.iter().find(|s| s.descriptor.id == *sid)
        {
            any_enabled |= slot.state.enabled;
            any_active |= slot.state.active;
        }
    }
    (any_enabled, any_active)
}

/// Returns `(top_count, bottom_count)` splitting `count` items into two balanced rows.
#[must_use]
pub(crate) const fn split_slots_into_two_rows(count: usize) -> (usize, usize) {
    if count < 2 {
        (count, 0)
    } else {
        (count.div_ceil(2), count / 2)
    }
}

/// Returns the direction-aware dialog launcher icon for ribbon group footers.
#[must_use]
pub(crate) const fn ribbon_launcher_icon(rtl: bool) -> IconName {
    if rtl {
        IconName::SquareArrowOutDownLeft
    } else {
        IconName::SquareArrowOutDownRight
    }
}

fn wrap_slot_with_keytip(
    el: AnyElement,
    slot_id: &str,
    tab_keytips: Option<(&'static str, &str)>,
    cx: &App,
) -> AnyElement {
    if let Some((tab_id, buf)) = tab_keytips
        && let Some(code) = ribbon_slot_keytip(tab_id, slot_id)
        && code.starts_with(buf)
    {
        wrap_with_keytip_badge(el, code, buf, cx)
    } else {
        el
    }
}

fn collect_spec_referenced_slots(spec: &[RibbonItemSpec], out: &mut BTreeSet<&'static str>) {
    for item in spec {
        match item {
            RibbonItemSpec::Slot(sid) => {
                out.insert(*sid);
            }
            RibbonItemSpec::Dropdown { items, .. }
            | RibbonItemSpec::CompactDropdown { items, .. } => {
                for entry in *items {
                    if let RibbonMenuEntry::Slot(sid) = entry {
                        out.insert(*sid);
                    }
                }
            }
            RibbonItemSpec::TwoRows { top, bottom } => {
                collect_spec_referenced_slots(top, out);
                collect_spec_referenced_slots(bottom, out);
            }
        }
    }
}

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

fn render_ribbon_grouped_dropdown(
    spec: RibbonGroupedDropdownSpec<'_>,
    group: &ProjectedRibbonGroup,
    ctx: &SlotRenderContext<'_>,
    tab_keytips: Option<(&'static str, &str)>,
    cx: &App,
) -> Option<AnyElement> {
    let cat = catalog(ctx.locale);
    let label = cat.translate(spec.label_key);
    let (any_enabled, any_active) = grouped_dropdown_state(spec.entries, &group.slots);
    let tooltip_text = spec
        .primary_slot
        .and_then(|pid| group.slots.iter().find(|s| s.descriptor.id == pid))
        .map(slot_tooltip_text)
        .unwrap_or_else(|| label.clone());

    let mut menu_items: Vec<GroupedDropdownMenuItem> = Vec::with_capacity(spec.entries.len());
    for entry in spec.entries {
        match entry {
            RibbonMenuEntry::Separator => {
                if !menu_items.is_empty()
                    && !matches!(menu_items.last(), Some(GroupedDropdownMenuItem::Separator))
                {
                    menu_items.push(GroupedDropdownMenuItem::Separator);
                }
            }
            RibbonMenuEntry::Slot(sid) => {
                if let Some(slot) = group.slots.iter().find(|s| s.descriptor.id == *sid) {
                    let item_label = if crate::chrome_router::slot_opens_dialog_in_menu(sid) {
                        crate::chrome_router::ensure_menu_ellipsis(slot.label.clone())
                    } else {
                        slot.label.clone()
                    };
                    menu_items.push(GroupedDropdownMenuItem::Action {
                        label: item_label,
                        icon: slot_icon(sid),
                        slot_id: sid,
                        checked: slot.state.active,
                        enabled: slot.state.enabled,
                    });
                }
            }
        }
    }
    while matches!(menu_items.last(), Some(GroupedDropdownMenuItem::Separator)) {
        menu_items.pop();
    }
    if !menu_items
        .iter()
        .any(|m| matches!(m, GroupedDropdownMenuItem::Action { .. }))
    {
        return None;
    }

    let content = if spec.compact_row {
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .gap_1()
            .child(lucide_15_icon(spec.icon).size(px(14.0)))
            .child(div().text_xs().child(label))
            .child(lucide_15_icon(IconName::ChevronDown).size(px(10.0)))
            .into_any_element()
    } else {
        v_flex()
            .items_center()
            .justify_center()
            .gap_0p5()
            .child(lucide_15_icon(spec.icon).size(px(18.0)))
            .child(div().text_size(px(11.0)).child(label))
            .child(lucide_15_icon(IconName::ChevronDown).size(px(10.0)))
            .into_any_element()
    };

    let btn = Button::new(SharedString::from(format!(
        "{}-grp-dd-{}",
        ctx.id_prefix, spec.id
    )))
    .small()
    .disabled(!any_enabled)
    .selected(any_active)
    .tooltip(tooltip_text)
    .when(spec.compact_row, |b| {
        b.h(px(RIBBON_ICON_BUTTON_PX)).px_1p5()
    })
    .when(!spec.compact_row, |b| {
        b.h(px(RIBBON_TALL_BUTTON_PX)).px_1p5().py_0p5()
    })
    .when(any_active, |b| b.primary())
    .when(!any_active, |b| b.ghost())
    .child(content);

    let rendered = if any_enabled {
        let dispatch = Rc::clone(&ctx.on_slot);
        btn.dropdown_menu(move |mut menu: PopupMenu, _, _| {
            for item in &menu_items {
                match item {
                    GroupedDropdownMenuItem::Separator => menu = menu.separator(),
                    GroupedDropdownMenuItem::Action {
                        label: item_label,
                        icon: item_icon,
                        slot_id,
                        checked,
                        enabled,
                    } => {
                        let d = Rc::clone(&dispatch);
                        let sid = *slot_id;
                        let param = default_param_for_slot(sid);
                        menu = menu.item(
                            PopupMenuItem::new(item_label.clone())
                                .icon(lucide_15_icon(*item_icon))
                                .checked(*checked)
                                .disabled(!*enabled)
                                .on_click(move |_, window, app| {
                                    d(sid, param.clone(), window, app);
                                }),
                        );
                    }
                }
            }
            menu
        })
        .into_any_element()
    } else {
        btn.into_any_element()
    };
    if let Some((tab_id, buf)) = tab_keytips {
        let matching_code = spec
            .primary_slot
            .and_then(|pid| ribbon_slot_keytip(tab_id, pid))
            .filter(|code| code.starts_with(buf))
            .or_else(|| {
                spec.entries.iter().find_map(|entry| {
                    let RibbonMenuEntry::Slot(sid) = entry else {
                        return None;
                    };
                    ribbon_slot_keytip(tab_id, sid).filter(|code| code.starts_with(buf))
                })
            });
        if let Some(code) = matching_code {
            return Some(wrap_with_keytip_badge(rendered, code, buf, cx));
        }
    }
    Some(rendered)
}

fn render_ribbon_item_spec(
    spec: &RibbonItemSpec,
    group: &ProjectedRibbonGroup,
    ctx: &SlotRenderContext<'_>,
    tab_keytips: Option<(&'static str, &str)>,
    cx: &App,
) -> Option<AnyElement> {
    match spec {
        RibbonItemSpec::Slot(sid) => {
            let slot = group.slots.iter().find(|s| s.descriptor.id == *sid)?;
            let slot_el = render_projected_slot(slot, ctx, cx);
            Some(wrap_slot_with_keytip(
                slot_el,
                slot.descriptor.id,
                tab_keytips,
                cx,
            ))
        }
        RibbonItemSpec::Dropdown {
            id,
            label_key,
            icon,
            primary_slot,
            items,
        } => render_ribbon_grouped_dropdown(
            RibbonGroupedDropdownSpec {
                id,
                label_key,
                icon: *icon,
                primary_slot: *primary_slot,
                entries: items,
                compact_row: false,
            },
            group,
            ctx,
            tab_keytips,
            cx,
        ),
        RibbonItemSpec::CompactDropdown {
            id,
            label_key,
            icon,
            primary_slot,
            items,
        } => render_ribbon_grouped_dropdown(
            RibbonGroupedDropdownSpec {
                id,
                label_key,
                icon: *icon,
                primary_slot: *primary_slot,
                entries: items,
                compact_row: true,
            },
            group,
            ctx,
            tab_keytips,
            cx,
        ),
        RibbonItemSpec::TwoRows { top, bottom } => {
            let top_items: Vec<AnyElement> = top
                .iter()
                .filter_map(|item| render_ribbon_item_spec(item, group, ctx, tab_keytips, cx))
                .collect();
            let bottom_items: Vec<AnyElement> = bottom
                .iter()
                .filter_map(|item| render_ribbon_item_spec(item, group, ctx, tab_keytips, cx))
                .collect();
            if top_items.is_empty() && bottom_items.is_empty() {
                return None;
            }
            let col = v_flex()
                .gap_0p5()
                .items_start()
                .when(!top_items.is_empty(), |c| {
                    c.child(
                        h_flex()
                            .flex_row_dir(cx)
                            .gap_1()
                            .items_center()
                            .children(top_items),
                    )
                })
                .when(!bottom_items.is_empty(), |c| {
                    c.child(
                        h_flex()
                            .flex_row_dir(cx)
                            .gap_1()
                            .items_center()
                            .children(bottom_items),
                    )
                });
            Some(col.into_any_element())
        }
    }
}

fn render_ribbon_group(
    group: &ProjectedRibbonGroup,
    ctx: &SlotRenderContext<'_>,
    tab_keytips: Option<(&'static str, &str)>,
    cx: &App,
) -> AnyElement {
    let mut row_items: Vec<AnyElement> = Vec::new();
    let mut referenced = BTreeSet::new();
    if let Some(ref launcher) = group.dialog_launcher {
        referenced.insert(launcher.descriptor.id);
    }

    if let Some(specs) = ribbon_group_layout_spec(group.id) {
        collect_spec_referenced_slots(specs, &mut referenced);
        for spec in specs {
            if let Some(el) = render_ribbon_item_spec(spec, group, ctx, tab_keytips, cx) {
                row_items.push(el);
            }
        }
    }

    let extra_slots: Vec<&ProjectedSlot> = group
        .slots
        .iter()
        .filter(|s| !referenced.contains(s.descriptor.id))
        .collect();
    if !extra_slots.is_empty() {
        let (top_count, _) = split_slots_into_two_rows(extra_slots.len());
        let (top_slice, bottom_slice) = extra_slots.split_at(top_count);
        let render_slice = |slice: &[&ProjectedSlot]| {
            let mut items = Vec::with_capacity(slice.len());
            for slot in slice {
                let slot_el = render_projected_slot(slot, ctx, cx);
                items.push(wrap_slot_with_keytip(
                    slot_el,
                    slot.descriptor.id,
                    tab_keytips,
                    cx,
                ));
            }
            items
        };
        if bottom_slice.is_empty() {
            row_items.extend(render_slice(top_slice));
        } else {
            row_items.push(
                v_flex()
                    .gap_0p5()
                    .items_start()
                    .child(
                        h_flex()
                            .flex_row_dir(cx)
                            .gap_1()
                            .items_center()
                            .children(render_slice(top_slice)),
                    )
                    .child(
                        h_flex()
                            .flex_row_dir(cx)
                            .gap_1()
                            .items_center()
                            .children(render_slice(bottom_slice)),
                    )
                    .into_any_element(),
            );
        }
    }

    if group.id == "picture.size" && ctx.image_crop_mode {
        row_items.push(render_crop_mode_pill(
            "ribbon",
            ctx.locale,
            &ctx.on_slot,
            cx,
        ));
    }

    let controls = h_flex()
        .flex_row_dir(cx)
        .gap_1()
        .items_center()
        .min_h(px(RIBBON_TALL_BUTTON_PX))
        .children(row_items);

    let launcher_icon = ribbon_launcher_icon(LayoutDirection::global(cx).is_rtl());
    let footer_child: AnyElement = if group.id == "home.styles"
        && let Some(ref open_styles) = ctx.on_open_styles_pane
    {
        let open_cb = Rc::clone(open_styles);
        let tip = catalog(ctx.locale).translate("styles.selectAriaLabel");
        let btn = Button::new("ribbon-styles-pane-launcher")
            .link()
            .xsmall()
            .compact()
            .tooltip(tip)
            .on_click(move |_, window, cx| open_cb(window, cx))
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_0p5()
                    .child(div().text_size(px(11.0)).child(group.label.clone()))
                    .child(lucide_15_icon(launcher_icon).size(px(10.0))),
            )
            .into_any_element();
        wrap_help_target(
            btn,
            ctx.help_registry,
            HelpTarget::Panel(ActivePanel::Styles),
            HELP_PRIORITY_CONTROL,
            group.label.clone(),
        )
    } else if let Some(ref launcher) = group.dialog_launcher {
        let on_launch = Rc::clone(&ctx.on_slot);
        let slot_id = launcher.descriptor.id;
        let payload = group
            .dialog_launcher_open_flag
            .then(|| json!({ "dialog": true }));
        let btn = Button::new(SharedString::from(format!(
            "ribbon-dialog-launcher-{}",
            group.id
        )))
        .link()
        .xsmall()
        .compact()
        .disabled(!launcher.state.enabled)
        .tooltip(slot_tooltip_text(launcher))
        .on_click(move |_, window, cx| {
            on_launch(slot_id, payload.clone(), window, cx);
        })
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_0p5()
                .child(div().text_size(px(11.0)).child(group.label.clone()))
                .child(lucide_15_icon(launcher_icon).size(px(10.0))),
        )
        .into_any_element();
        let badged = wrap_slot_with_keytip(btn, slot_id, tab_keytips, cx);
        wrap_help_target(
            badged,
            ctx.help_registry,
            HelpTarget::Slot(slot_id),
            HELP_PRIORITY_CONTROL,
            launcher.label.clone(),
        )
    } else {
        div()
            .text_size(px(11.0))
            .text_color(cx.theme().muted_foreground)
            .child(group.label.clone())
            .into_any_element()
    };

    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_center()
        .items_center()
        .child(footer_child);

    v_flex()
        .flex_none()
        .justify_between()
        .px_1p5()
        .py_0p5()
        .pe(px(8.0), cx)
        .gap_1()
        .border_e(px(1.0), cx)
        .border_color(ctx.tokens.ribbon_border)
        .child(controls)
        .child(footer)
        .into_any_element()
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

/// Renders the full-pane File Backstage overlay (`Esc` or Back closes, personal templates, recent files).
#[must_use]
pub fn render_file_backstage(props: &BackstageProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.state.session.locale());
    let rail = render_backstage_rail(props, cat, cx);

    let recent_files = filter_recent_files_for_sandbox(
        &props.state.settings.recent_files,
        props.state.session.sandbox(),
    );

    let show_templates = props
        .state
        .chrome
        .feature_visibility
        .is_enabled(FeatureGroup::StylesAndTemplates);
    let templates_section =
        show_templates.then(|| render_backstage_templates_section(props, cat, cx));
    let recent_section = render_backstage_recent_section(props, &recent_files, cat, cx);

    let is_dark = should_use_dark_branding(cx);
    let header = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_4()
        .pb_3()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .when_some(render_brand_logo(is_dark, 320, 128, cx), |row, logo| {
            row.child(
                img(ImageSource::Render(logo))
                    .w(px(160.0))
                    .h(px(64.0))
                    .object_fit(ObjectFit::Contain),
            )
        })
        .child(
            div()
                .text_lg()
                .font_weight(FontWeight::BOLD)
                .truncate()
                .child(props.state.window_title()),
        );

    let right_panel = v_flex()
        .flex_1()
        .h_full()
        .p_6()
        .gap_6()
        .overflow_y_scrollbar()
        .bg(props.tokens.backstage_panel_bg)
        .child(header)
        .when_some(templates_section, |panel, tpl| panel.child(tpl))
        .child(recent_section);

    h_flex()
        .id("rocx-file-backstage")
        .flex_row_dir(cx)
        .flex_1()
        .w_full()
        .h_full()
        .child(rail)
        .child(right_panel)
        .into_any_element()
}

fn render_backstage_rail(props: &BackstageProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let on_close = Rc::clone(&props.on_close);
    let on_start_screen = Rc::clone(&props.on_open_start_screen);
    let on_new_blank = Rc::clone(&props.on_new_blank);
    let on_save_tpl = Rc::clone(&props.on_save_as_template);
    let on_new_win = Rc::clone(&props.on_new_window);
    let on_about = Rc::clone(&props.on_about);

    let slot_btn = |slot_id: &'static str, label_key: &'static str| {
        let st = crate::chrome_router::HostChromeRouter::slot_state(
            &props.state.session,
            &props.state.chrome,
            slot_id,
        );
        let shortcut = crate::keymap_bridge::shortcut_label_for_slot(
            slot_id,
            &props.state.settings.custom_shortcuts,
        );
        let dispatch = Rc::clone(&props.on_slot);
        let label_text = if crate::chrome_router::slot_opens_dialog_in_menu(slot_id) {
            crate::chrome_router::ensure_menu_ellipsis(cat.translate(label_key))
        } else {
            cat.translate(label_key)
        };
        let mut row = h_flex()
            .flex_row_dir(cx)
            .flex_1()
            .w_full()
            .min_w_0()
            .items_center()
            .justify_between()
            .gap_3()
            .child(div().truncate().child(label_text.clone()));
        if let Some(sc) = shortcut {
            row = row.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(props.tokens.backstage_rail_fg.opacity(0.72))
                    .child(sc),
            );
        }
        let btn = Button::new(SharedString::from(format!("backstage-{slot_id}")))
            .icon(lucide_15_icon(crate::ui::slot_widgets::slot_icon(slot_id)))
            .small()
            .ghost()
            .w_full()
            .justify_start()
            .disabled(!st.enabled)
            .tooltip(if st.enabled {
                cat.translate(label_key)
            } else {
                st.disabled_reason
            })
            .text_color(props.tokens.backstage_rail_fg)
            .child(row)
            .on_click(move |_, window, cx| dispatch(slot_id, None, window, cx))
            .into_any_element();
        wrap_help_target(
            btn,
            props.help_registry,
            HelpTarget::Slot(slot_id),
            HELP_PRIORITY_CONTROL,
            cat.translate(label_key),
        )
    };

    let vis = props.state.chrome.feature_visibility;
    let show_templates = vis.is_enabled(FeatureGroup::StylesAndTemplates);
    let show_multi_export = vis.is_enabled(FeatureGroup::MultiFormatExport);
    let edition_actions = props
        .state
        .edition_hooks
        .ui_actions(&props.state.session, &props.state.profile);

    v_flex()
        .w(px(230.0))
        .h_full()
        .p_3()
        .gap_1p5()
        .overflow_y_scrollbar()
        .bg(props.tokens.backstage_rail_bg)
        .text_color(props.tokens.backstage_rail_fg)
        .child(
            Button::new("backstage-close-btn")
                .icon(lucide_15_icon(if LayoutDirection::global(cx).is_rtl() {
                    IconName::ChevronRight
                } else {
                    IconName::ChevronLeft
                }))
                .label(cat.translate("common.close"))
                .small()
                .ghost()
                .text_color(props.tokens.backstage_rail_fg)
                .on_click(move |_, window, cx| on_close(window, cx)),
        )
        .child(div().h(px(1.0)).w_full().bg(cx.theme().border.opacity(0.3)))
        .child(
            Button::new("backstage-file.startScreen")
                .icon(lucide_15_icon(IconName::House))
                .label(cat.translate("file.startScreen"))
                .small()
                .ghost()
                .text_color(props.tokens.backstage_rail_fg)
                .on_click(move |_, window, cx| on_start_screen(window, cx)),
        )
        .child(
            Button::new("backstage-new-blank")
                .icon(lucide_15_icon(IconName::FilePlus))
                .label(cat.translate("desktop.fileNew"))
                .small()
                .ghost()
                .text_color(props.tokens.backstage_rail_fg)
                .on_click(move |_, window, cx| on_new_blank(window, cx)),
        )
        .when(show_templates, |rail| {
            rail.child(slot_btn(
                "file.newFromTemplate",
                "desktop.fileNewFromTemplate",
            ))
        })
        .child(slot_btn("file.open", "toolbar.open"))
        .child(slot_btn("file.save", "toolbar.save"))
        .child(slot_btn("file.saveAs", "desktop.fileSaveAs"))
        .when(show_templates, |rail| {
            rail.child(
                Button::new("backstage-save-template")
                    .icon(lucide_15_icon(IconName::LayoutTemplate))
                    .label(cat.translate("desktop.saveAsTemplate"))
                    .small()
                    .ghost()
                    .text_color(props.tokens.backstage_rail_fg)
                    .on_click(move |_, window, cx| on_save_tpl(window, cx)),
            )
        })
        .when(show_multi_export, |rail| {
            rail.child(slot_btn("file.exportMarkdown", "toolbar.exportMarkdown"))
                .child(slot_btn("file.exportOdt", "toolbar.exportOdt"))
                .child(slot_btn("file.exportFodt", "toolbar.exportFodt"))
                .child(slot_btn("file.exportHwpx", "toolbar.exportHwpx"))
                .child(slot_btn("file.exportRtf", "toolbar.exportRtf"))
                .child(slot_btn("file.exportTxt", "toolbar.exportTxt"))
                .child(slot_btn("file.exportHtml", "toolbar.exportHtml"))
                .child(slot_btn("file.exportEpub", "toolbar.exportEpub"))
        })
        .child(slot_btn("file.exportPdf", "toolbar.exportPdf"))
        .child(div().h(px(1.0)).w_full().bg(cx.theme().border.opacity(0.3)))
        .when(show_multi_export, |rail| {
            rail.child(slot_btn("file.exportMulti", "file.exportMulti"))
        })
        .child(slot_btn("file.print", "toolbar.print"))
        .when(show_templates, |rail| {
            let st = slot_state(&props.state.session, "file.updateAttachedTemplate");
            let dispatch = Rc::clone(&props.on_slot);
            let payload = backstage_update_template_payload(
                &props.state.profile,
                props.state.session.sandbox(),
            );
            rail.child(
                Button::new("backstage-file.updateAttachedTemplate")
                    .icon(lucide_15_icon(crate::ui::slot_widgets::slot_icon(
                        "file.updateAttachedTemplate",
                    )))
                    .label(cat.translate("desktop.updateTemplate"))
                    .small()
                    .ghost()
                    .disabled(!st.enabled)
                    .tooltip(if st.enabled {
                        cat.translate("desktop.updateTemplate")
                    } else {
                        st.disabled_reason
                    })
                    .text_color(props.tokens.backstage_rail_fg)
                    .on_click(move |_, window, cx| {
                        dispatch(
                            "file.updateAttachedTemplate",
                            Some(payload.clone()),
                            window,
                            cx,
                        );
                    }),
            )
        })
        .child(
            Button::new("backstage-new-window")
                .icon(lucide_15_icon(IconName::AppWindow))
                .label(cat.translate("desktop.newWindow"))
                .small()
                .ghost()
                .text_color(props.tokens.backstage_rail_fg)
                .on_click(move |_, window, cx| on_new_win(window, cx)),
        )
        .child(slot_btn("file.properties", "desktop.documentProperties"))
        .child(slot_btn("file.documentLibrary", "file.documentLibrary"))
        .when(!edition_actions.is_empty(), |rail| {
            let mut r = rail.child(div().h(px(1.0)).w_full().bg(cx.theme().border.opacity(0.3)));
            for action in edition_actions {
                let icon = match action.category {
                    EditionActionCategory::Export => IconName::FileOutput,
                    EditionActionCategory::Security => IconName::ShieldCheck,
                    EditionActionCategory::Governance => IconName::Tag,
                };
                let aid = action.id;
                let on_ed = Rc::clone(&props.on_edition_action);
                r = r.child(
                    Button::new(SharedString::from(format!("backstage-edition-{aid}")))
                        .icon(lucide_15_icon(icon))
                        .label(action.label)
                        .small()
                        .ghost()
                        .w_full()
                        .justify_start()
                        .text_color(props.tokens.backstage_rail_fg)
                        .on_click(move |_, window, cx| on_ed(aid.clone(), window, cx)),
                );
            }
            r
        })
        .child(slot_btn("app.settings", "desktop.settings"))
        .child(slot_btn("help.onlineHelp", "help.onlineHelp"))
        .child(slot_btn("help.howTo", "help.howTo"))
        .when(props.state.chrome.updates_enabled, |rail| {
            rail.child(slot_btn("help.checkForUpdates", "help.checkForUpdates"))
        })
        .child(wrap_help_target(
            Button::new("backstage-about")
                .icon(lucide_15_icon(IconName::Info))
                .label(cat.translate("desktop.about"))
                .small()
                .ghost()
                .text_color(props.tokens.backstage_rail_fg)
                .on_click(move |_, window, cx| on_about(window, cx))
                .into_any_element(),
            props.help_registry,
            HelpTarget::Slot("help.about"),
            HELP_PRIORITY_CONTROL,
            cat.translate("desktop.about"),
        ))
        .child(div().h(px(1.0)).w_full().bg(cx.theme().border.opacity(0.3)))
        .child(slot_btn("file.exit", "file.exit"))
        .into_any_element()
}

fn render_template_thumbnail_box(
    preview: Option<&TemplatePreviewEntry>,
    props: &BackstageProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    render_document_card_thumbnail(
        preview,
        IconName::LayoutTemplate,
        props.state.settings.templates_preview_size,
        props.tokens,
        cat,
        cx,
    )
}

fn render_backstage_template_card(
    idx: usize,
    card: &BackstageTemplateCard,
    props: &BackstageProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let cb_path = Rc::clone(&props.on_new_from_template_path);
    let cb_blank = Rc::clone(&props.on_new_blank);
    let path_opt = card.path.clone();
    let thumb_box = render_template_thumbnail_box(card.preview.as_ref(), props, cat, cx);
    let card_w = props
        .state
        .settings
        .templates_preview_size
        .template_card_width_px();

    div()
        .id(SharedString::from(format!("backstage-tpl-{idx}")))
        .w(px(card_w))
        .p_2p5()
        .rounded_sm()
        .border_1()
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.ribbon_group_bg)
        .cursor_pointer()
        .on_click(move |_, window, cx| match &path_opt {
            Some(path) => cb_path(path.clone(), window, cx),
            None => cb_blank(window, cx),
        })
        .child(
            v_flex().items_center().gap_2().child(thumb_box).child(
                v_flex()
                    .w_full()
                    .gap_0p5()
                    .child(
                        div()
                            .text_sm()
                            .line_height(gpui_kit::relative(1.35))
                            .font_weight(FontWeight::MEDIUM)
                            .truncate()
                            .child(card.title.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .line_height(gpui_kit::relative(1.35))
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(card.subtitle.clone()),
                    ),
            ),
        )
        .into_any_element()
}

fn render_backstage_templates_section(
    props: &BackstageProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let collapsed = props.state.settings.templates_section_collapsed;
    let browse_dispatch = Rc::clone(&props.on_slot);

    let mut section = v_flex().gap_2().child(
        h_flex()
            .flex_row_dir(cx)
            .justify_between()
            .items_center()
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_2()
                    .child(render_section_collapse_button(
                        SharedString::from("backstage-templates-toggle"),
                        collapsed,
                        cat,
                        Rc::clone(&props.on_toggle_templates_collapsed),
                        cx,
                    ))
                    .child(
                        div()
                            .text_sm()
                            .line_height(gpui_kit::relative(1.35))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(cat.translate("desktop.fileNewFromTemplate")),
                    ),
            )
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_2()
                    .child(render_preview_size_selector(
                        "backstage-templates-preview-size",
                        props.state.settings.templates_preview_size,
                        cat,
                        Rc::clone(&props.on_set_templates_preview_size),
                        cx,
                    ))
                    .child(
                        Button::new("backstage-browse-template")
                            .icon(lucide_15_icon(IconName::FolderOpen))
                            .label(cat.translate("desktop.browse"))
                            .small()
                            .outline()
                            .on_click(move |_, window, cx| {
                                browse_dispatch("file.newFromTemplate", None, window, cx);
                            }),
                    ),
            ),
    );

    if collapsed {
        return section.into_any_element();
    }

    let mut cards = h_flex().flex_row_dir(cx).flex_wrap().gap_3();
    if props.template_cards.is_empty() {
        for (idx, path) in props.personal_templates.iter().enumerate() {
            let fallback_card = BackstageTemplateCard {
                title: path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Template")
                    .to_owned(),
                subtitle: path.display().to_string(),
                path: Some(path.clone()),
                preview: None,
            };
            cards = cards.child(render_backstage_template_card(
                idx,
                &fallback_card,
                props,
                cat,
                cx,
            ));
        }
    } else {
        for (idx, card) in props.template_cards.iter().enumerate() {
            cards = cards.child(render_backstage_template_card(idx, card, props, cat, cx));
        }
    }

    section = section.child(cards);
    section.into_any_element()
}

/// Formats a recent document path into `(filename, parent_directory_path)` for two-line menus.
#[must_use]
pub fn format_recent_menu_entry(path: &std::path::Path) -> (String, String) {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("Document.docx")
        .to_owned();
    let parent = path
        .parent()
        .map(|p| p.display().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_default();
    (name, parent)
}

fn render_backstage_recent_section(
    props: &BackstageProps<'_>,
    recent_files: &[PathBuf],
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let collapsed = props.state.settings.recent_section_collapsed;
    let mut section = v_flex().gap_2().child(
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .gap_2()
            .child(render_section_collapse_button(
                SharedString::from("backstage-recent-toggle"),
                collapsed,
                cat,
                Rc::clone(&props.on_toggle_recent_collapsed),
                cx,
            ))
            .child(
                div()
                    .text_sm()
                    .line_height(gpui_kit::relative(1.35))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(cat.translate("desktop.recentFiles")),
            ),
    );
    if collapsed {
        return section.into_any_element();
    }

    let mut list = v_flex().gap_1();
    for (idx, path) in recent_files.iter().enumerate() {
        let (name, parent_dir) = format_recent_menu_entry(path);
        let cb = Rc::clone(&props.on_open_recent);
        let owned = path.clone();

        list = list.child(
            div()
                .id(SharedString::from(format!("backstage-recent-{idx}")))
                .px_3()
                .py_2()
                .rounded_sm()
                .border_1()
                .border_color(props.tokens.ribbon_border)
                .bg(props.tokens.ribbon_group_bg)
                .cursor_pointer()
                .on_click(move |_, window, cx| cb(owned.clone(), window, cx))
                .child(
                    v_flex()
                        .gap_0p5()
                        .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(name))
                        .when(!parent_dir.is_empty(), |col| {
                            col.child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .truncate()
                                    .child(parent_dir),
                            )
                        }),
                ),
        );
    }

    section = section.child(list);
    section.into_any_element()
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

/// Renders the currently active collapsible Side Pane (`None` returns empty `None`).
#[must_use]
pub fn render_active_side_pane(props: &SidePaneProps<'_>, cx: &App) -> Option<AnyElement> {
    let locale: Locale = props.state.session.locale();
    let cat = catalog(locale);

    match props.state.chrome.active_panel {
        ActivePanel::None => None,
        ActivePanel::Navigation => Some(render_navigation_pane(props, cat, cx)),
        ActivePanel::Styles => Some(render_styles_pane(props, cat, cx)),
        ActivePanel::StyleInspector => Some(render_style_inspector_pane(props, cat, cx)),
        ActivePanel::Comments => Some(render_comments_pane(props.comments_pane, cx)),
        ActivePanel::Reviewing => Some(render_reviewing_pane(props.reviewing_pane, cx)),
        ActivePanel::VersionHistory => Some(render_version_history_pane(props.version_pane, cx)),
        ActivePanel::ImageSettings => Some(render_image_settings_pane(props.image_pane, cx)),
        ActivePanel::TableSettings => Some(render_table_settings_pane(props.table_pane, cx)),
    }
}

pub(crate) fn pane_header(
    title: String,
    close_tip: String,
    tokens: ChromeUiTokens,
    on_close: CustomUiDispatcher,
    cx: &App,
) -> AnyElement {
    h_flex()
        .flex_none()
        .w_full()
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .px_3()
        .py_2()
        .border_b_1()
        .border_color(tokens.ribbon_border)
        .bg(tokens.pane_header_bg)
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            Button::new("side-pane-close-btn")
                .icon(lucide_15_icon(IconName::X))
                .xsmall()
                .ghost()
                .compact()
                .tooltip(close_tip)
                .on_click(move |_, window, cx| on_close(window, cx)),
        )
        .into_any_element()
}

pub(crate) fn render_navigation_pane_body(
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let selected_ix = match props.nav_tab {
        NavigationTabKind::Headings => 0,
        NavigationTabKind::Pages => 1,
        NavigationTabKind::Objects => 2,
        NavigationTabKind::Find => 3,
    };
    let on_tab = Rc::clone(&props.on_select_nav_tab);
    let sub_tabs = TabBar::new("nav-pane-subtabs")
        .segmented()
        .xsmall()
        .selected_index(selected_ix)
        .child(Tab::new().label(cat.translate("navigation.tabs.headings")))
        .child(Tab::new().label(cat.translate("editor.documentViewport")))
        .child(Tab::new().label(cat.translate("navigator.objectsTab")))
        .child(Tab::new().label(cat.translate("navigation.tabs.find")))
        .on_click(move |ix, window, cx| {
            let next = match *ix {
                0 => NavigationTabKind::Headings,
                1 => NavigationTabKind::Pages,
                2 => NavigationTabKind::Objects,
                _ => NavigationTabKind::Find,
            };
            on_tab(next, window, cx);
        });

    let body = match props.nav_tab {
        NavigationTabKind::Headings => render_nav_headings_body(props, cat, cx),
        NavigationTabKind::Pages => render_nav_pages_body(props, cx),
        NavigationTabKind::Objects => render_nav_objects_body(
            props.object_nav,
            props.collapsed_object_kinds,
            &props.state.chrome.feature_visibility,
            cat,
            Rc::clone(&props.on_toggle_object_category),
            Rc::clone(&props.on_jump_object),
            cx,
        ),
        NavigationTabKind::Find => render_nav_find_body(props, cat, cx),
    };

    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(div().p_2().child(sub_tabs))
        .child(body)
        .into_any_element()
}

fn render_navigation_pane(props: &SidePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let pane = v_flex()
        .id("rocx-navigation-pane")
        .flex_none()
        .w(px(280.0))
        .h_full();
    let content = render_navigation_pane_body(props, cat, cx);
    SidePaneLogicalDividerEdge::for_panel(ActivePanel::Navigation)
        .unwrap_or(SidePaneLogicalDividerEdge::End)
        .apply_border(pane, cx)
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.pane_bg)
        .child(pane_header(
            cat.translate("navigation.title"),
            cat.translate("navigation.closeTitle"),
            props.tokens,
            Rc::clone(&props.on_close),
            cx,
        ))
        .child(content)
        .into_any_element()
}

fn format_heading_stats(item: &NavigationHeadingItem, cat: &Catalog) -> (String, String) {
    let words_s = item.word_count.to_string();
    let chars_s = item.char_count.to_string();
    let badge = cat
        .format("navigator.wordCountShort", &[("words", words_s.as_str())])
        .unwrap_or_else(|_| format!("{words_s} w"));
    let tip = cat
        .format(
            "navigator.headingStats",
            &[("words", words_s.as_str()), ("chars", chars_s.as_str())],
        )
        .unwrap_or_else(|_| format!("{words_s} words, {chars_s} chars"));
    (badge, tip)
}

fn render_nav_headings_body(props: &SidePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let mut list = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scrollbar()
        .py_2()
        .pl_2()
        .pr(px(nav_scroll_content_padding_right_px(8.0)))
        .gap_1();
    if props.nav_outline.headings.is_empty() {
        return list
            .child(
                div()
                    .p_2()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("navigation.headings.noHeadings")),
            )
            .into_any_element();
    }

    for (idx, item) in props.nav_outline.headings.iter().enumerate() {
        let indent_px = px(f32::from(item.level.saturating_sub(1)) * 10.0);
        let cb = Rc::clone(&props.on_jump_heading);
        let para_id = item.target_paragraph_id;
        let (word_badge, stats_tip) = format_heading_stats(item, cat);
        let tip = SharedString::from(stats_tip);
        list = list.child(
            div()
                .id(SharedString::from(format!("nav-heading-{idx}")))
                .px_2()
                .py_1()
                .ps(indent_px + px(8.0), cx)
                .rounded_sm()
                .cursor_pointer()
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(move |_, window, cx| cb(para_id, window, cx))
                .child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .flex_row_dir(cx)
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .truncate()
                                .child(item.title.clone()),
                        )
                        .child(
                            h_flex()
                                .flex_none()
                                .flex_row_dir(cx)
                                .items_center()
                                .gap_1p5()
                                .child(
                                    div()
                                        .px_1()
                                        .rounded_sm()
                                        .bg(props.tokens.ribbon_group_bg)
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(word_badge),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(item.page_number.clone()),
                                ),
                        ),
                ),
        );
    }
    list.into_any_element()
}

/// Returns how many thumbnail columns fit inside `viewport_width_px`, clamped to at least `1`.
#[must_use]
pub(crate) fn thumbnail_columns_for_width(viewport_width_px: f32) -> usize {
    if !viewport_width_px.is_finite() || viewport_width_px <= 0.0 {
        return 1;
    }
    let usable = nav_scroll_content_width_px(viewport_width_px) - 2.0 * THUMBNAIL_VIEWPORT_PAD_X_PX;
    if usable <= THUMBNAIL_TILE_WIDTH_PX {
        return 1;
    }
    let pitch = THUMBNAIL_TILE_WIDTH_PX + THUMBNAIL_COL_GAP_PX;
    ((usable + THUMBNAIL_COL_GAP_PX) / pitch).floor().max(1.0) as usize
}

/// Returns the total horizontal width in logical pixels occupied by `columns` tiles and gaps.
#[must_use]
pub(crate) fn thumbnail_grid_width_px(
    columns: usize,
    tile_width_px: f32,
    column_gap_px: f32,
) -> f32 {
    let cols = columns.max(1);
    (cols as f32) * tile_width_px.max(1.0)
        + (cols.saturating_sub(1) as f32) * column_gap_px.max(0.0)
}

#[cfg(test)]
pub(crate) fn virtual_thumbnail_spacers(
    total_pages: usize,
    visible_range: &Range<usize>,
    item_height_px: f32,
) -> (f32, f32) {
    virtual_thumbnail_grid_spacers(total_pages, visible_range, item_height_px, 1)
}

/// Computes `(top_spacer_px, bottom_spacer_px)` for row-virtualized multi-column thumbnails.
#[must_use]
pub(crate) fn virtual_thumbnail_grid_spacers(
    total_pages: usize,
    visible_range: &Range<usize>,
    row_stride_px: f32,
    columns: usize,
) -> (f32, f32) {
    if total_pages == 0 || !row_stride_px.is_finite() || row_stride_px <= 0.0 {
        return (0.0, 0.0);
    }
    let cols = columns.max(1);
    let total_rows = total_pages.div_ceil(cols);
    let start = visible_range.start.min(total_pages);
    let end = visible_range.end.clamp(start, total_pages);
    let start_row = start / cols;
    let end_row = if start == end {
        start_row
    } else {
        end.div_ceil(cols).min(total_rows)
    };
    let top_px = (start_row as f32) * row_stride_px;
    let bottom_px = (total_rows.saturating_sub(end_row) as f32) * row_stride_px;
    (top_px, bottom_px)
}

fn render_thumbnail_preview(
    thumb: &PageThumbnailItem,
    border_color: gpui_kit::Hsla,
    muted_color: gpui_kit::Hsla,
) -> AnyElement {
    let card_w = px(thumb.width_px as f32);
    let card_h = px(thumb.height_px as f32);
    if let Some(img) = thumb.image.clone() {
        div()
            .w(card_w)
            .h(card_h)
            .border_1()
            .border_color(border_color)
            .bg(gpui_kit::rgb(0xFFFFFF))
            .child(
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
        div()
            .w(card_w)
            .h(card_h)
            .border_1()
            .border_color(border_color)
            .bg(gpui_kit::rgb(0xFFFFFF))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .text_xs()
                    .text_color(muted_color)
                    .child(thumb.display_label.clone()),
            )
            .into_any_element()
    }
}

fn render_nav_pages_body(props: &SidePaneProps<'_>, cx: &App) -> AnyElement {
    let vp = &props.thumbnails;
    let cols = vp.columns.max(1);
    let tile_w_px = vp.tile_width_px.max(1.0);
    let col_gap_px = vp.column_gap_px.max(0.0);
    let row_gap_px = vp.row_gap_px.max(0.0);
    let row_stride_px = vp.item_height_px + row_gap_px;
    let grid_width_px = thumbnail_grid_width_px(cols, tile_w_px, col_gap_px);
    let (top_spacer_px, bottom_spacer_px) =
        virtual_thumbnail_grid_spacers(vp.total_pages, &vp.visible_range, row_stride_px, cols);

    let mut list = v_flex()
        .id("nav-pages-scroll-viewport")
        .flex_1()
        .min_w_0()
        .h_full()
        .min_h_0()
        .overflow_scroll()
        .track_scroll(vp.scroll_handle)
        .px(px(THUMBNAIL_VIEWPORT_PAD_X_PX))
        .items_center();

    if top_spacer_px > 0.0 {
        list = list.child(div().flex_none().w_full().h(px(top_spacer_px)));
    }

    let muted_color = cx.theme().muted_foreground;
    let first_row_index = vp.visible_range.start.min(vp.total_pages) / cols;
    for (row_offset, row_thumbs) in vp.items.chunks(cols).enumerate() {
        let row_index = first_row_index + row_offset;
        let mut row = h_flex()
            .id(SharedString::from(format!("nav-page-row-{row_index}")))
            .flex_none()
            .w(px(grid_width_px))
            .h(px(row_stride_px))
            .flex_row_dir(cx)
            .items_center()
            .justify_start()
            .gap(px(col_gap_px));

        for thumb in row_thumbs {
            let cb = Rc::clone(&props.on_jump_page);
            let page_idx = thumb.page_index;
            let preview = render_thumbnail_preview(thumb, props.tokens.ribbon_border, muted_color);

            row = row.child(
                div()
                    .id(SharedString::from(format!("nav-page-thumb-{page_idx}")))
                    .flex_none()
                    .w(px(tile_w_px))
                    .h(px(vp.item_height_px))
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(THUMBNAIL_TILE_PAD_PX))
                    .rounded_sm()
                    .cursor_pointer()
                    .on_click(move |_, window, cx| cb(page_idx, window, cx))
                    .child(
                        v_flex()
                            .w_full()
                            .h_full()
                            .items_center()
                            .justify_end()
                            .gap_1()
                            .child(
                                div()
                                    .flex_1()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(preview),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_xs()
                                    .child(thumb.display_label.clone()),
                            ),
                    ),
            );
        }

        list = list.child(row);
    }

    if bottom_spacer_px > 0.0 {
        list = list.child(div().flex_none().w_full().h(px(bottom_spacer_px)));
    }

    h_flex()
        .flex_row_dir(cx)
        .items_stretch()
        .flex_1()
        .w_full()
        .min_h_0()
        .overflow_hidden()
        .child(list)
        .child(
            div()
                .flex_none()
                .w(Scrollbar::width())
                .h_full()
                .relative()
                .child(
                    Scrollbar::new(vp.scroll_handle)
                        .id("nav-pages-scrollbar")
                        .axis(ScrollbarAxis::Vertical)
                        .mode(ScrollbarMode::Always)
                        .viewport_from_layout(),
                ),
        )
        .into_any_element()
}

fn render_nav_find_options_row(props: &SidePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let on_prev = Rc::clone(&props.on_find_prev);
    let on_next = Rc::clone(&props.on_find_next);
    let on_case = Rc::clone(&props.on_toggle_match_case);
    let on_word = Rc::clone(&props.on_toggle_whole_word);
    let on_comments = Rc::clone(&props.on_toggle_find_search_comments);
    let total = props.find_matches.len();

    h_flex()
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .gap_1()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .flex_wrap()
                .gap_1()
                .child(
                    Button::new("find-match-case")
                        .label("Aa")
                        .xsmall()
                        .selected(props.find_match_case)
                        .when(props.find_match_case, |b| b.primary())
                        .when(!props.find_match_case, |b| b.outline())
                        .tooltip(cat.translate("navigation.find.matchCase"))
                        .on_click(move |_, window, cx| on_case(window, cx)),
                )
                .child(
                    Button::new("find-whole-word")
                        .label("W")
                        .xsmall()
                        .selected(props.find_whole_word)
                        .when(props.find_whole_word, |b| b.primary())
                        .when(!props.find_whole_word, |b| b.outline())
                        .tooltip(cat.translate("navigation.find.wholeWord"))
                        .on_click(move |_, window, cx| on_word(window, cx)),
                )
                .when(
                    props
                        .state
                        .chrome
                        .feature_visibility
                        .is_enabled(FeatureGroup::Reviewing),
                    |row| {
                        row.child(
                            Button::new("find-search-comments")
                                .icon(lucide_15_icon(IconName::MessagesSquare))
                                .xsmall()
                                .selected(props.find_search_comments)
                                .when(props.find_search_comments, |b| b.primary())
                                .when(!props.find_search_comments, |b| b.outline())
                                .tooltip(cat.translate("navigation.find.searchComments"))
                                .on_click(move |_, window, cx| on_comments(window, cx)),
                        )
                    },
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_1()
                .items_center()
                .child(
                    Button::new("find-prev-btn")
                        .icon(lucide_15_icon(IconName::ChevronUp))
                        .xsmall()
                        .ghost()
                        .compact()
                        .disabled(total == 0)
                        .tooltip(cat.translate("navigation.find.previousAriaLabel"))
                        .on_click(move |_, window, cx| on_prev(window, cx)),
                )
                .child(
                    Button::new("find-next-btn")
                        .icon(lucide_15_icon(IconName::ChevronDown))
                        .xsmall()
                        .ghost()
                        .compact()
                        .disabled(total == 0)
                        .tooltip(cat.translate("navigation.find.nextAriaLabel"))
                        .on_click(move |_, window, cx| on_next(window, cx)),
                ),
        )
        .into_any_element()
}

fn render_nav_find_mode_strip(props: &SidePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let modes = [
        (
            "find-mode-lit",
            FindMatchMode::Literal,
            "navigation.find.modeLiteral",
            "findReplace.matchModeLiteral",
        ),
        (
            "find-mode-re",
            FindMatchMode::Regex,
            "navigation.find.modeRegex",
            "findReplace.matchModeRegex",
        ),
        (
            "find-mode-wc",
            FindMatchMode::Wildcard,
            "navigation.find.modeWildcard",
            "findReplace.matchModeWildcard",
        ),
    ];
    let mut strip = h_flex().flex_row_dir(cx).flex_wrap().items_center().gap_1();
    for (id, mode, label_key, tip_key) in modes {
        let on_mode = Rc::clone(&props.on_select_find_match_mode);
        let active = props.find_match_mode == mode;
        strip = strip.child(
            Button::new(id)
                .icon(lucide_15_icon(find_match_mode_icon(mode)))
                .label(cat.translate(label_key))
                .xsmall()
                .selected(active)
                .when(active, |b| b.primary())
                .when(!active, |b| b.outline())
                .tooltip(cat.translate(tip_key))
                .on_click(move |_, window, cx| on_mode(mode, window, cx)),
        );
    }
    let on_regex_help = Rc::clone(&props.on_open_regex_help);
    let help_tip = cat.translate("regexHelp.buttonTooltip");
    strip = strip.child(
        Button::new("find-mode-regex-help")
            .outline()
            .xsmall()
            .compact()
            .icon(lucide_15_icon(IconName::CircleQuestionMark))
            .tooltip(help_tip.clone())
            .accessibility_label(help_tip)
            .on_click(move |_, window, cx| on_regex_help(window, cx)),
    );
    strip.into_any_element()
}

fn render_nav_find_result_row(
    idx: usize,
    hit: &FindMatch,
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let cb = Rc::clone(&props.on_jump_find_match);
    let active = idx == props.active_find_index;
    let mut card = v_flex()
        .id(SharedString::from(format!("nav-find-hit-{idx}")))
        .w_full()
        .min_w_0()
        .px_2()
        .py_1()
        .gap_0p5()
        .rounded_sm()
        .border_1()
        .border_color(if active {
            props.tokens.active_chip_border
        } else {
            props.tokens.ribbon_border
        })
        .bg(if active {
            props.tokens.active_chip_bg
        } else {
            props.tokens.ribbon_group_bg
        })
        .cursor_pointer()
        .on_click(move |_, window, cx| cb(idx, window, cx));

    if hit.comment_id.is_some() {
        let author = hit.comment_author.as_deref().map(str::trim).unwrap_or("");
        let badge_text = if author.is_empty() {
            cat.translate("common.comment")
        } else {
            cat.format("navigation.find.commentByAuthor", &[("author", author)])
                .unwrap_or_else(|_| author.to_owned())
        };
        card = card.child(
            h_flex()
                .w_full()
                .min_w_0()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .child(lucide_15_icon(IconName::MessagesSquare).text_color(cx.theme().primary))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().primary)
                        .truncate()
                        .child(badge_text),
                ),
        );
    }
    card.child(
        div()
            .min_w_0()
            .text_xs()
            .truncate()
            .child(hit.paragraph_text.clone()),
    )
    .into_any_element()
}

fn render_nav_find_body(props: &SidePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let total = props.find_matches.len();
    let counter_text = if total == 0 {
        cat.translate("navigation.find.noResults")
    } else {
        let cur = (props.active_find_index + 1).min(total).to_string();
        let tot = total.to_string();
        cat.format(
            "navigation.find.counter",
            &[("current", cur.as_str()), ("total", tot.as_str())],
        )
        .unwrap_or_else(|_| format!("{cur}/{tot}"))
    };

    let mut results = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scrollbar()
        .pr(px(nav_scroll_content_padding_right_px(0.0)))
        .gap_1();
    for (idx, hit) in props.find_matches.iter().enumerate() {
        results = results.child(render_nav_find_result_row(idx, hit, props, cat, cx));
    }

    let mut root = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .p_2()
        .gap_2()
        .child(Input::new(props.find_input).small())
        .child(render_nav_find_options_row(props, cat, cx))
        .child(render_nav_find_mode_strip(props, cat, cx));
    if let Some(err) = props.find_error {
        root = root.child(
            div()
                .px_2()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(cx.theme().danger)
                .bg(cx.theme().danger.opacity(0.12))
                .text_xs()
                .text_color(cx.theme().foreground)
                .child(err.to_owned()),
        );
    }
    root.child(
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(counter_text),
    )
    .child(results)
    .into_any_element()
}

fn spotlight_rgb_hex(style_id: &str) -> u32 {
    let c = style_spotlight_color(style_id);
    (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b)
}

fn render_style_spotlight_header(props: &SidePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let spotlight_slot = HostChromeRouter::slot_state(
        &props.state.session,
        &props.state.chrome,
        "view.styleSpotlight",
    );
    let dispatch = Rc::clone(&props.on_slot);
    let tip = if spotlight_slot.enabled || spotlight_slot.disabled_reason.is_empty() {
        cat.translate("view.styleSpotlight")
    } else {
        spotlight_slot.disabled_reason.clone()
    };
    let mut toggle = Button::new("styles-pane-spotlight-btn")
        .icon(lucide_15_icon(IconName::Palette))
        .label(cat.translate("view.styleSpotlight"))
        .xsmall()
        .disabled(!spotlight_slot.enabled)
        .tooltip(tip)
        .on_click(move |_, window, cx| dispatch("view.styleSpotlight", None, window, cx));
    toggle = if spotlight_slot.active {
        toggle.primary()
    } else {
        toggle.ghost()
    };

    let mut chips = h_flex().flex_row_dir(cx).items_center().gap_1();
    for (idx, st) in props.styles.iter().take(6).enumerate() {
        let swatch = gpui_kit::rgb(spotlight_rgb_hex(&st.style_id));
        let label = SharedString::from(st.display_name.clone());
        chips = chips.child(
            div()
                .id(SharedString::from(format!("spotlight-legend-{idx}")))
                .w(px(8.0))
                .h(px(8.0))
                .rounded_full()
                .bg(swatch)
                .border_1()
                .border_color(props.tokens.ribbon_border)
                .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx)),
        );
    }

    h_flex()
        .flex_none()
        .w_full()
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .gap_2()
        .px_2()
        .py_1p5()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.pane_header_bg)
        .child(toggle)
        .child(chips)
        .into_any_element()
}

/// Returns all curated OOXML section page-layout presets for the Styles pane Page Layouts tab.
#[must_use]
pub fn section_page_layout_presets() -> &'static [SectionPagePresetInfo] {
    SECTION_PAGE_PRESETS
}

fn filter_matches_style_kind(filter: StylesPaneFilter, kind: StyleKind) -> bool {
    match filter {
        StylesPaneFilter::All => true,
        StylesPaneFilter::Paragraph => kind == StyleKind::Paragraph,
        StylesPaneFilter::Character => kind == StyleKind::Character,
        StylesPaneFilter::Table => kind == StyleKind::Table,
        StylesPaneFilter::List => kind == StyleKind::Numbering,
        StylesPaneFilter::PageLayouts => false,
    }
}

fn quick_pick_from_def(def: &StyleDefinition, cascade: Option<&StyleCascade>) -> StyleQuickPick {
    let display_name = if def.name.trim().is_empty() {
        def.style_id.clone()
    } else {
        def.name.clone()
    };
    let (font_family, font_size_pt, bold, italic, color_rgb) = if let Some(c) = cascade {
        let base_run = c.doc_defaults_run_style();
        let resolved = match def.kind {
            StyleKind::Paragraph => Some(
                c.resolve_paragraph(Some(&def.style_id), None, None)
                    .default_run_style,
            ),
            StyleKind::Character => Some(c.resolve_run(&base_run, Some(&def.style_id), None)),
            StyleKind::Table | StyleKind::Numbering => None,
        };
        if let Some(r) = resolved {
            let color_rgb = r
                .color
                .map(|col| (u32::from(col.r) << 16) | (u32::from(col.g) << 8) | u32::from(col.b));
            (
                r.font_family.as_deref().map(str::to_owned),
                r.font_size_pt,
                r.is_bold(),
                r.is_italic(),
                color_rgb,
            )
        } else {
            (None, 11.0, false, false, None)
        }
    } else {
        let bold = def.r_pr.iter().any(|p| {
            p.local_name == "b"
                && p.attributes
                    .get("val")
                    .is_none_or(|v| !matches!(v.as_str(), "0" | "false" | "off"))
        });
        let italic = def.r_pr.iter().any(|p| {
            p.local_name == "i"
                && p.attributes
                    .get("val")
                    .is_none_or(|v| !matches!(v.as_str(), "0" | "false" | "off"))
        });
        (None, 11.0, bold, italic, None)
    };
    let is_heading = def.p_pr.iter().any(|p| p.local_name == "outlineLvl")
        || def.style_id.starts_with("Heading")
        || display_name.starts_with("Heading");
    StyleQuickPick {
        style_id: def.style_id.clone(),
        display_name,
        font_family,
        font_size_pt,
        bold,
        italic,
        color_rgb,
        is_heading,
        ui_priority: def.ui_priority.unwrap_or(999),
    }
}

fn visit_style_hierarchy_dfs(
    idx: usize,
    depth: usize,
    items: &[StylesPaneRow],
    children: &BTreeMap<usize, Vec<usize>>,
    visited: &mut BTreeSet<usize>,
    out: &mut Vec<StylesPaneRow>,
) {
    if !visited.insert(idx) {
        return;
    }
    let mut row = items[idx].clone();
    row.depth = depth.min(8);
    out.push(row);
    if let Some(kids) = children.get(&idx) {
        for &kid in kids {
            visit_style_hierarchy_dfs(kid, depth + 1, items, children, visited, out);
        }
    }
}

fn build_rows_with_optional_cascade(
    defs: &[StyleDefinition],
    cascade: Option<&StyleCascade>,
    filter: StylesPaneFilter,
    hierarchical: bool,
) -> Vec<StylesPaneRow> {
    if filter == StylesPaneFilter::PageLayouts {
        return Vec::new();
    }
    let mut items: Vec<StylesPaneRow> = defs
        .iter()
        .filter(|d| !d.semi_hidden && filter_matches_style_kind(filter, d.kind))
        .map(|d| StylesPaneRow {
            style: quick_pick_from_def(d, cascade),
            kind: d.kind,
            based_on: d.based_on.clone(),
            depth: 0,
        })
        .collect();
    items.sort_by(|a, b| {
        a.style
            .ui_priority
            .cmp(&b.style.ui_priority)
            .then_with(|| a.style.display_name.cmp(&b.style.display_name))
            .then_with(|| a.style.style_id.cmp(&b.style.style_id))
    });
    if !hierarchical {
        return items;
    }

    let mut id_to_idx: BTreeMap<&str, usize> = BTreeMap::new();
    for (idx, row) in items.iter().enumerate() {
        id_to_idx.insert(row.style.style_id.as_str(), idx);
    }
    let mut children: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut roots = Vec::new();
    for (idx, row) in items.iter().enumerate() {
        if let Some(parent_id) = row.based_on.as_deref()
            && let Some(&p_idx) = id_to_idx.get(parent_id)
            && p_idx != idx
        {
            children.entry(p_idx).or_default().push(idx);
        } else {
            roots.push(idx);
        }
    }
    let mut visited = BTreeSet::new();
    let mut out = Vec::with_capacity(items.len());
    for root in roots {
        visit_style_hierarchy_dfs(root, 0, &items, &children, &mut visited, &mut out);
    }
    // Emit any disconnected cycles deterministically without infinite recursion.
    for idx in 0..items.len() {
        if !visited.contains(&idx) {
            visit_style_hierarchy_dfs(idx, 0, &items, &children, &mut visited, &mut out);
        }
    }
    out
}

/// Filters and optionally builds a cycle-safe `basedOn` hierarchy over `defs`.
#[must_use]
pub fn build_styles_pane_rows(
    defs: &[StyleDefinition],
    filter: StylesPaneFilter,
    hierarchical: bool,
) -> Vec<StylesPaneRow> {
    build_rows_with_optional_cascade(defs, None, filter, hierarchical)
}

/// Builds live typography-resolved Styles pane rows from `session`.
#[must_use]
pub fn build_styles_pane_rows_with_session(
    session: &EditorSession,
    filter: StylesPaneFilter,
    hierarchical: bool,
) -> Vec<StylesPaneRow> {
    let pkg = session.package();
    let defs = list_styles(pkg);
    let theme = ThemeCatalog::from_package(pkg);
    let compat = CompatibilityProfile::from_package(pkg);
    let cascade = StyleCascade::from_package(pkg, &theme, &compat);
    build_rows_with_optional_cascade(&defs, Some(&cascade), filter, hierarchical)
}

fn active_section_preset_id(session: &EditorSession) -> Option<&'static str> {
    let main = session.package().main_part();
    let body = main
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body"))?;
    let sect = body
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("sectPr"));
    let attr_num = |child: Option<&OoxmlElement>, name: &str, def: i32| {
        child
            .and_then(|e| e.wml_attr(name))
            .and_then(|s| s.parse::<i32>().ok())
            .unwrap_or(def)
    };
    let pg_sz = sect.and_then(|s| find_wml_child(s, "pgSz"));
    let pg_mar = sect.and_then(|s| find_wml_child(s, "pgMar"));
    let cols = sect.and_then(|s| find_wml_child(s, "cols"));
    let w = attr_num(pg_sz, "w", 12_240);
    let h = attr_num(pg_sz, "h", 15_840);
    let orient = pg_sz
        .and_then(|e| e.wml_attr("orient"))
        .unwrap_or(if w > h { "landscape" } else { "portrait" });
    let mt = attr_num(pg_mar, "top", 1_440);
    let mr = attr_num(pg_mar, "right", 1_440);
    let mb = attr_num(pg_mar, "bottom", 1_440);
    let ml = attr_num(pg_mar, "left", 1_440);
    let gut = attr_num(pg_mar, "gutter", 0);
    let col_num = attr_num(cols, "num", 1).clamp(1, 45) as u16;
    let col_sep = cols
        .and_then(|e| e.wml_attr("sep"))
        .is_some_and(|v| !matches!(v, "0" | "false"));
    let title_pg = sect
        .and_then(|s| find_wml_child(s, "titlePg"))
        .is_some_and(|e| {
            e.wml_attr("val")
                .is_none_or(|v| !matches!(v, "0" | "false" | "off"))
        });
    let mirror = settings_part_id(session.package())
        .and_then(|sid| session.package().part(&sid))
        .and_then(|part| find_wml_child(&part.root, "mirrorMargins"))
        .is_some_and(|e| {
            e.wml_attr("val")
                .is_none_or(|v| !matches!(v, "0" | "false" | "off"))
        });

    SECTION_PAGE_PRESETS
        .iter()
        .find(|p| {
            p.page_width_twips == w
                && p.page_height_twips == h
                && p.orientation.as_wml_str() == orient
                && p.margin_top_twips == mt
                && p.margin_right_twips == mr
                && p.margin_bottom_twips == mb
                && p.margin_left_twips == ml
                && p.gutter_twips == gut
                && p.columns == col_num
                && p.column_separator == col_sep
                && p.different_first_page == title_pg
                && p.mirror_margins == mirror
        })
        .map(|p| p.id)
}

fn render_styles_filter_strip(props: &SidePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let tabs = [
        (StylesPaneFilter::All, cat.translate("styles.all")),
        (
            StylesPaneFilter::Paragraph,
            cat.translate("stylesDialog.kindParagraph"),
        ),
        (
            StylesPaneFilter::Character,
            cat.translate("stylesDialog.kindCharacter"),
        ),
        (
            StylesPaneFilter::Table,
            cat.translate("stylesDialog.kindTable"),
        ),
        (StylesPaneFilter::List, cat.translate("styles.kindList")),
        (
            StylesPaneFilter::PageLayouts,
            cat.translate("styles.pageLayouts"),
        ),
    ];
    let mut pills = h_flex().flex_row_dir(cx).flex_wrap().gap_1();
    for (idx, (filter_kind, label)) in tabs.into_iter().enumerate() {
        let active = props.styles_filter == filter_kind;
        let on_sel = Rc::clone(&props.on_select_styles_filter);
        let mut btn = Button::new(SharedString::from(format!("styles-filter-{idx}")))
            .label(label)
            .xsmall()
            .selected(active)
            .on_click(move |_, window, cx| on_sel(filter_kind, window, cx));
        btn = if active { btn.primary() } else { btn.ghost() };
        pills = pills.child(btn);
    }

    let on_hier = Rc::clone(&props.on_toggle_styles_hierarchical);
    let hier_active = props.styles_hierarchical;
    let mut hier_btn = Button::new("styles-pane-hierarchical")
        .icon(lucide_15_icon(IconName::ListTree))
        .label(cat.translate("styles.hierarchical"))
        .xsmall()
        .disabled(props.styles_filter == StylesPaneFilter::PageLayouts)
        .selected(hier_active)
        .on_click(move |_, window, cx| on_hier(window, cx));
    hier_btn = if hier_active {
        hier_btn.primary()
    } else {
        hier_btn.ghost()
    };

    v_flex()
        .flex_none()
        .w_full()
        .px_2()
        .py_1p5()
        .gap_1p5()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .child(pills)
        .child(h_flex().flex_row_dir(cx).items_center().child(hier_btn))
        .into_any_element()
}

fn render_page_layouts_list(props: &SidePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let active_preset = active_section_preset_id(&props.state.session);
    let can_apply = slot_state(&props.state.session, "layout.pageSetup").enabled;
    let mut list = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scrollbar()
        .p_2()
        .gap_1p5();

    for (idx, preset) in section_page_layout_presets().iter().enumerate() {
        let is_active = active_preset == Some(preset.id);
        let cmd_apply = Rc::clone(&props.on_pane_command);
        let cmd_new = Rc::clone(&props.on_pane_command);
        let preset_id = preset.id;

        let card = v_flex()
            .id(SharedString::from(format!("page-preset-{idx}")))
            .p_2()
            .gap_1()
            .rounded_sm()
            .border_1()
            .border_color(if is_active {
                props.tokens.active_chip_border
            } else {
                props.tokens.ribbon_border
            })
            .bg(if is_active {
                props.tokens.active_chip_bg
            } else {
                props.tokens.ribbon_group_bg
            })
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_1p5()
                    .child(lucide_15_icon(IconName::LayoutTemplate))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(cat.translate(preset.name_key)),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate(preset.description_key)),
            )
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .flex_wrap()
                    .gap_1()
                    .child(
                        Button::new(SharedString::from(format!("page-preset-apply-{idx}")))
                            .label(cat.translate("styles.applyToSection"))
                            .xsmall()
                            .ghost()
                            .disabled(!can_apply)
                            .on_click(move |_, window, cx| {
                                cmd_apply(
                                    "section.applyPreset",
                                    json!({ "presetId": preset_id, "insertBreak": false }),
                                    window,
                                    cx,
                                );
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("page-preset-new-{idx}")))
                            .label(cat.translate("styles.newSection"))
                            .xsmall()
                            .ghost()
                            .disabled(!can_apply)
                            .on_click(move |_, window, cx| {
                                cmd_new(
                                    "section.applyPreset",
                                    json!({
                                        "presetId": preset_id,
                                        "insertBreak": true,
                                        "breakType": "nextPage"
                                    }),
                                    window,
                                    cx,
                                );
                            }),
                    ),
            );
        list = list.child(card);
    }
    list.into_any_element()
}

fn render_style_row_quick_actions(
    idx: usize,
    row: &StylesPaneRow,
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let style_id = row.style.style_id.clone();
    let mut actions = h_flex()
        .flex_row_dir(cx)
        .flex_none()
        .items_center()
        .gap_0p5();
    if row.kind == StyleKind::Table {
        let on_edit_tbl = Rc::clone(&props.on_slot);
        let sid_tbl = style_id.clone();
        actions = actions.child(
            Button::new(SharedString::from(format!("styles-row-edit-tbl-{idx}")))
                .icon(lucide_15_icon(IconName::Table))
                .xsmall()
                .ghost()
                .tooltip(cat.translate("styles.editTableStyle"))
                .on_click(move |_, window, cx| {
                    on_edit_tbl(
                        "table.editTableStyle",
                        Some(json!({ "styleId": sid_tbl.clone() })),
                        window,
                        cx,
                    );
                }),
        );
    } else {
        let on_mod = Rc::clone(&props.on_slot);
        let sid_mod = style_id.clone();
        actions = actions.child(
            Button::new(SharedString::from(format!("styles-row-mod-{idx}")))
                .icon(lucide_15_icon(IconName::SlidersHorizontal))
                .xsmall()
                .ghost()
                .tooltip(cat.translate("stylesDialog.modifyStyle"))
                .on_click(move |_, window, cx| {
                    on_mod(
                        "styles.modify",
                        Some(json!({ "styleId": sid_mod.clone() })),
                        window,
                        cx,
                    );
                }),
        );
        if matches!(row.kind, StyleKind::Paragraph | StyleKind::Character) {
            let on_upd = Rc::clone(&props.on_slot);
            let on_sel_all = Rc::clone(&props.on_pane_command);
            let sid_upd = style_id.clone();
            let sid_all = style_id;
            let update_enabled =
                slot_state(&props.state.session, "style.updateFromSelection").enabled;
            actions = actions
                .child(
                    Button::new(SharedString::from(format!("styles-row-update-{idx}")))
                        .icon(lucide_15_icon(IconName::RotateCw))
                        .xsmall()
                        .ghost()
                        .disabled(!update_enabled)
                        .tooltip(cat.translate("styles.updateFromSelection"))
                        .on_click(move |_, window, cx| {
                            on_upd(
                                "style.updateFromSelection",
                                Some(json!({ "styleId": sid_upd.clone() })),
                                window,
                                cx,
                            );
                        }),
                )
                .child(
                    Button::new(SharedString::from(format!("styles-row-select-all-{idx}")))
                        .icon(lucide_15_icon(IconName::Search))
                        .xsmall()
                        .ghost()
                        .tooltip(cat.translate("styles.selectAllInstances"))
                        .on_click(move |_, window, cx| {
                            on_sel_all(
                                "style.selectAllInstances",
                                json!({ "styleId": sid_all.clone() }),
                                window,
                                cx,
                            );
                        }),
                );
        }
    }
    actions.into_any_element()
}

pub(crate) fn render_styles_pane_body(
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let active_style_id = props.caret_formatting.paragraph_style.style_id.as_deref();
    let gallery_slot = slot_state(&props.state.session, "styles.gallery");
    let spotlight_active = props.state.session.show_style_spotlight();
    let spotlight_header = render_style_spotlight_header(props, cat, cx);
    let filter_strip = render_styles_filter_strip(props, cat, cx);

    let list = if props.styles_filter == StylesPaneFilter::PageLayouts {
        render_page_layouts_list(props, cat, cx)
    } else {
        let rows = build_styles_pane_rows_with_session(
            &props.state.session,
            props.styles_filter,
            props.styles_hierarchical,
        );
        let mut col = v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scrollbar()
            .p_2()
            .gap_1();

        for (idx, row) in rows.iter().enumerate() {
            let st = &row.style;
            let dispatch = Rc::clone(&props.on_slot);
            let click_preview = props.on_live_preview.clone();
            let style_id = st.style_id.clone();
            let row_kind = row.kind;
            let hover_target = (gallery_slot.enabled
                && matches!(row_kind, StyleKind::Paragraph | StyleKind::Character))
            .then(|| LivePreviewTarget::Style {
                style_id: st.style_id.clone(),
            });
            let selected = active_style_id == Some(st.style_id.as_str());
            let preview_px = st.font_size_pt.clamp(11.0, 16.0);
            let swatch = gpui_kit::rgb(spotlight_rgb_hex(&st.style_id));
            let indent_px = if props.styles_hierarchical {
                (row.depth as f32) * 12.0
            } else {
                0.0
            };
            let table_apply_enabled = row_kind == StyleKind::Table
                && slot_state(&props.state.session, "table.properties").enabled;
            let row_clickable = match row_kind {
                StyleKind::Paragraph | StyleKind::Character => gallery_slot.enabled,
                StyleKind::Table => table_apply_enabled,
                StyleKind::Numbering => false,
            };

            let item = div()
                .id(SharedString::from(format!("styles-pane-item-{idx}")))
                .pl(px(8.0 + indent_px))
                .pr_1p5()
                .py_1()
                .rounded_sm()
                .border_1()
                .border_color(if selected {
                    props.tokens.active_chip_border
                } else {
                    props.tokens.ribbon_border
                })
                .bg(if selected {
                    props.tokens.active_chip_bg
                } else {
                    props.tokens.ribbon_group_bg
                })
                .when(row_clickable, |el| el.cursor_pointer())
                .when(row_clickable, |el| {
                    el.on_click(move |_, window, cx| {
                        clear_live_preview_now(click_preview.as_ref(), window, cx);
                        if row_kind == StyleKind::Table {
                            dispatch(
                                "table.properties",
                                Some(json!({ "styleId": style_id.clone() })),
                                window,
                                cx,
                            );
                        } else {
                            dispatch(
                                "styles.gallery",
                                Some(Value::String(style_id.clone())),
                                window,
                                cx,
                            );
                        }
                    })
                })
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .justify_between()
                        .items_center()
                        .gap_1()
                        .child(
                            h_flex()
                                .flex_row_dir(cx)
                                .items_center()
                                .gap_1p5()
                                .min_w_0()
                                .when(spotlight_active, |row_el| {
                                    row_el.child(
                                        div()
                                            .flex_none()
                                            .w(px(6.0))
                                            .h(px(14.0))
                                            .rounded_sm()
                                            .bg(swatch),
                                    )
                                })
                                .child(
                                    div()
                                        .text_size(px(preview_px))
                                        .font_weight(if st.bold {
                                            FontWeight::BOLD
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .when(st.italic, |d| d.italic())
                                        .when_some(st.color_rgb, |d, hex| {
                                            d.text_color(gpui_kit::rgb(hex))
                                        })
                                        .truncate()
                                        .child(st.display_name.clone()),
                                ),
                        )
                        .child(render_style_row_quick_actions(idx, row, props, cat, cx)),
                );
            col = col.child(attach_hover_preview(
                item,
                hover_target,
                props.on_live_preview.as_ref(),
            ));
        }
        col.into_any_element()
    };

    let new_st =
        HostChromeRouter::slot_state(&props.state.session, &props.state.chrome, "styles.new");
    let mod_st =
        HostChromeRouter::slot_state(&props.state.session, &props.state.chrome, "styles.modify");
    let mng_st =
        HostChromeRouter::slot_state(&props.state.session, &props.state.chrome, "styles.manage");
    let imp_st = HostChromeRouter::import_styles_state(&props.state.session);
    let ins_st = HostChromeRouter::slot_state(
        &props.state.session,
        &props.state.chrome,
        "styles.inspector",
    );

    let d_new = Rc::clone(&props.on_slot);
    let d_mod = Rc::clone(&props.on_slot);
    let d_mng = Rc::clone(&props.on_slot);
    let d_ins = Rc::clone(&props.on_slot);
    let d_imp = Rc::clone(&props.on_import_styles);

    let footer = h_flex()
        .flex_none()
        .flex_row_dir(cx)
        .flex_wrap()
        .p_2()
        .gap_1()
        .border_t_1()
        .border_color(props.tokens.ribbon_border)
        .child(styles_pane_footer_button(
            "styles-pane-new",
            StylesFooterVisual::Label(cat.translate("stylesDialog.newStyle")),
            &new_st,
            cat.translate("stylesDialog.newStyle"),
            false,
            move |window, cx| d_new("styles.new", None, window, cx),
        ))
        .child(styles_pane_footer_button(
            "styles-pane-modify",
            StylesFooterVisual::Label(cat.translate("stylesDialog.modifyStyle")),
            &mod_st,
            cat.translate("stylesDialog.modifyStyle"),
            false,
            move |window, cx| d_mod("styles.modify", None, window, cx),
        ))
        .child(styles_pane_footer_button(
            "styles-pane-manage",
            StylesFooterVisual::Label(cat.translate("stylesDialog.manageStyles")),
            &mng_st,
            cat.translate("stylesDialog.manageStyles"),
            false,
            move |window, cx| d_mng("styles.manage", None, window, cx),
        ))
        .child(styles_pane_footer_button(
            "styles-pane-import",
            StylesFooterVisual::Icon(IconName::FolderOpen),
            &imp_st,
            cat.translate("stylesDialog.importFromDotx"),
            false,
            move |window, cx| d_imp(window, cx),
        ))
        .child(styles_pane_footer_button(
            "styles-pane-inspector",
            StylesFooterVisual::Label(cat.translate("stylesDialog.styleInspector")),
            &ins_st,
            cat.translate("stylesDialog.styleInspector"),
            true,
            move |window, cx| d_ins("styles.inspector", None, window, cx),
        ));

    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(spotlight_header)
        .child(filter_strip)
        .child(list)
        .child(footer)
        .into_any_element()
}

fn render_styles_pane(props: &SidePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let pane = v_flex()
        .id("rocx-styles-pane")
        .flex_none()
        .w(px(280.0))
        .h_full();
    let content = render_styles_pane_body(props, cat, cx);
    SidePaneLogicalDividerEdge::for_panel(ActivePanel::Styles)
        .unwrap_or(SidePaneLogicalDividerEdge::Start)
        .apply_border(pane, cx)
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.pane_bg)
        .child(pane_header(
            cat.translate("formattingBar.groups.styles"),
            cat.translate("common.close"),
            props.tokens,
            Rc::clone(&props.on_close),
            cx,
        ))
        .child(content)
        .into_any_element()
}

enum StylesFooterVisual {
    Label(String),
    Icon(IconName),
}

fn styles_pane_footer_button<F>(
    id: &'static str,
    visual: StylesFooterVisual,
    slot: &rocx_commands::SlotState,
    enabled_tip: String,
    ghost: bool,
    on_click: F,
) -> AnyElement
where
    F: Fn(&mut Window, &mut App) + 'static,
{
    let tip = if slot.enabled || slot.disabled_reason.is_empty() {
        enabled_tip
    } else {
        slot.disabled_reason.clone()
    };
    let mut btn = Button::new(id)
        .xsmall()
        .disabled(!slot.enabled)
        .tooltip(tip)
        .when(!slot.enabled, |b| b.opacity(0.5).cursor_not_allowed())
        .when(slot.enabled, |b| {
            b.on_click(move |_, w, cx| on_click(w, cx))
        });
    btn = match visual {
        StylesFooterVisual::Label(lbl) => btn.label(lbl),
        StylesFooterVisual::Icon(ico) => btn.icon(lucide_15_icon(ico)),
    };
    if ghost {
        btn.ghost().into_any_element()
    } else {
        btn.outline().into_any_element()
    }
}

fn render_inspector_kv_section(title: String, items: &[(String, String)], cx: &App) -> AnyElement {
    let mut section = v_flex().gap_1().child(
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .child(title),
    );
    if items.is_empty() {
        return section
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("—"),
            )
            .into_any_element();
    }
    for (k, v) in items {
        section = section.child(
            h_flex()
                .flex_row_dir(cx)
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(k.clone()),
                )
                .child(div().text_xs().truncate().child(v.clone())),
        );
    }
    section.into_any_element()
}

pub(crate) fn render_style_inspector_pane_body(
    props: &SidePaneProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let sum = props.inspector;
    let normal_fallback = cat.translate("styles.normal");
    let p_style_text = sum
        .paragraph_style_name
        .as_deref()
        .or(sum.paragraph_style_id.as_deref())
        .unwrap_or(normal_fallback.as_str())
        .to_owned();
    let chain_text = sum.inheritance_chain.join(" → ");
    let clear_slot = slot_state(&props.state.session, "text.clearFormatting");
    let on_clear = Rc::clone(&props.on_clear_direct_formatting);

    let body = v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_y_scrollbar()
        .p_3()
        .gap_3()
        .child(
            v_flex()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(cat.translate("stylesDialog.kindParagraph")),
                )
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(p_style_text),
                )
                .when(sum.inheritance_chain.len() > 1, |group| {
                    group.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(chain_text),
                    )
                })
                .when_some(sum.character_style_name.clone(), |group, name| {
                    group
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(cat.translate("stylesDialog.kindCharacter")),
                        )
                        .child(div().text_sm().child(name))
                }),
        )
        .child(render_inspector_kv_section(
            cat.translate("dialogs.paragraph.title"),
            &sum.direct_paragraph_overrides,
            cx,
        ))
        .child(render_inspector_kv_section(
            cat.translate("formattingBar.groups.font"),
            &sum.direct_run_overrides,
            cx,
        ))
        .child(render_inspector_kv_section(
            cat.translate("styles.normalText"),
            &sum.effective_paragraph_summary,
            cx,
        ))
        .child(render_inspector_kv_section(
            cat.translate("formattingBar.groups.textFormatting"),
            &sum.effective_run_summary,
            cx,
        ));

    v_flex()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(body)
        .child(
            div()
                .p_2()
                .border_t_1()
                .border_color(props.tokens.ribbon_border)
                .child(
                    Button::new("style-inspector-clear-direct-btn")
                        .icon(lucide_15_icon(IconName::Eraser))
                        .label(cat.translate("formattingBar.clearFormatting"))
                        .small()
                        .outline()
                        .disabled(!clear_slot.enabled)
                        .tooltip(if clear_slot.enabled {
                            cat.translate("formattingBar.clearFormatting")
                        } else {
                            clear_slot.disabled_reason
                        })
                        .on_click(move |_, window, cx| on_clear(window, cx)),
                ),
        )
        .into_any_element()
}

fn render_style_inspector_pane(props: &SidePaneProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let pane = v_flex()
        .id("rocx-style-inspector-pane")
        .flex_none()
        .w(px(280.0))
        .h_full();
    let content = render_style_inspector_pane_body(props, cat, cx);
    SidePaneLogicalDividerEdge::for_panel(ActivePanel::StyleInspector)
        .unwrap_or(SidePaneLogicalDividerEdge::Start)
        .apply_border(pane, cx)
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.pane_bg)
        .child(pane_header(
            cat.translate("stylesDialog.styleInspector"),
            cat.translate("common.close"),
            props.tokens,
            Rc::clone(&props.on_close),
            cx,
        ))
        .child(content)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use rocx_commands::{
        CommandRequest, EditorSession, FindOptions, PathSandbox, RIBBON_TABS, SessionConfig,
        execute_slot, find_all,
    };
    use rocx_contracts::CommandId;
    use rocx_i18n::{Locale, catalog};
    use rocx_store::{
        OoxmlProperty, PackageKind, StyleDefinition, StyleKind, StyleOp, TemplateUpdateOutcome,
        TransactionOptions, embedded_default_normal_dotx, get_style, new_document_from_template,
    };
    use serde_json::json;

    use crate::chrome_router::{ChromeActivationResult, NoopChromeCallbacks};
    use crate::profile::{DesktopSettings, ProfilePaths};
    use crate::state::{DesktopChromeState, DocumentWindowState};

    use super::{
        QuickFindRequest, apply_clear_direct_formatting, apply_style_gallery_chip,
        build_style_inspector_summary, collect_navigation_outline, compute_quick_find_matches,
        filter_recent_files_for_sandbox, jump_caret_to_heading, jump_selection_to_find_match,
        load_backstage_personal_templates, visible_ribbon_tabs,
    };

    fn test_session_with_doc() -> EditorSession {
        let tpl = embedded_default_normal_dotx();
        let pkg =
            new_document_from_template(&tpl, None, false).expect("new doc from default template");
        assert_eq!(pkg.package_kind(), PackageKind::Document);
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session")
    }

    fn test_window_state(session: EditorSession, root: std::path::PathBuf) -> DocumentWindowState {
        DocumentWindowState::from_startup(
            session,
            ProfilePaths::from_root(root),
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        )
    }

    fn exec(session: &mut EditorSession, cmd: &str, params: serde_json::Value) {
        session
            .execute_command(CommandRequest::new(CommandId::new(cmd).unwrap(), params))
            .expect(cmd);
    }

    fn ensure_heading_style(session: &mut EditorSession, level: u8) {
        let style_id = format!("Heading{level}");
        if get_style(session.package(), &style_id).is_some() {
            return;
        }
        let mut def =
            StyleDefinition::new(StyleKind::Paragraph, style_id, format!("Heading {level}"));
        def.based_on = Some("Normal".to_owned());
        def.p_pr = vec![OoxmlProperty::val("outlineLvl", (level - 1).to_string())];
        def.r_pr = vec![OoxmlProperty::flag("b")];
        session
            .apply_style_op(StyleOp::CreateStyle(def), TransactionOptions::interactive())
            .expect("create heading style");
    }

    #[test]
    fn visible_ribbon_tabs_hide_contextual_tabs_by_default_and_reveal_table_and_picture_tabs_on_selection()
     {
        let mut session = test_session_with_doc();
        let chrome = DesktopChromeState::from_settings(&DesktopSettings::default());

        let plain_tabs = visible_ribbon_tabs(&session, &chrome);
        assert!(plain_tabs.iter().any(|t| t.id == "home"));
        assert!(!plain_tabs.iter().any(|t| t.id == "table"));
        assert!(!plain_tabs.iter().any(|t| t.id == "picture"));
        assert!(plain_tabs.iter().any(|t| t.id == "review"));

        execute_slot(&mut session, "insert.table", None).expect("insert table");
        let table_tabs = visible_ribbon_tabs(&session, &chrome);
        assert!(table_tabs.iter().any(|t| t.id == "table"));
        assert!(table_tabs.iter().any(|t| t.id == "review"));

        let mut pic_session = test_session_with_doc();
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        execute_slot(
            &mut pic_session,
            "insert.image",
            Some(json!({ "bytesBase64": png_b64, "contentType": "image/png" })),
        )
        .expect("insert image");
        let pic_tabs = visible_ribbon_tabs(&pic_session, &chrome);
        assert!(pic_tabs.iter().any(|t| t.id == "picture"));
        assert!(pic_tabs.iter().any(|t| t.id == "review"));
    }

    #[test]
    fn ribbon_groups_project_every_slot_from_ribbon_tabs_with_localized_labels_across_all_15_locales()
     {
        assert_eq!(Locale::ALL.len(), 15);
        let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());

        for locale in Locale::ALL {
            let mut session = test_session_with_doc();
            execute_slot(
                &mut session,
                "view.setLocale",
                Some(json!(locale.bcp47_tag())),
            )
            .expect("set locale");
            execute_slot(&mut session, "insert.table", None).expect("insert table");

            chrome.active_ribbon_tab = "home";
            let projected = visible_ribbon_tabs(&session, &chrome);
            assert!(
                !projected.is_empty(),
                "projected ribbon tabs must not be empty"
            );

            let cat = catalog(locale);
            for tab_def in RIBBON_TABS {
                let tab_label = cat.translate(tab_def.label_key);
                assert!(
                    !tab_label.starts_with("??"),
                    "missing tab label `{}` for locale `{}`",
                    tab_def.label_key,
                    locale.bcp47_tag()
                );

                if let Some(proj_tab) = projected.iter().find(|t| t.id == tab_def.id) {
                    assert_eq!(proj_tab.label, tab_label);
                    assert_eq!(proj_tab.groups.len(), tab_def.groups.len());
                    for (proj_group, group_def) in proj_tab.groups.iter().zip(tab_def.groups) {
                        assert_eq!(proj_group.id, group_def.id);
                        let expected_slots: Vec<&str> = group_def.slots.to_vec();
                        let actual_slots: Vec<&str> =
                            proj_group.slots.iter().map(|s| s.descriptor.id).collect();
                        assert_eq!(actual_slots, expected_slots);
                        for slot in &proj_group.slots {
                            assert!(
                                !slot.label.starts_with("??"),
                                "missing slot label `{}` in locale `{}`",
                                slot.descriptor.id,
                                locale.bcp47_tag()
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn navigation_outline_collects_headings_and_pages_and_jumps_caret_cleanly() {
        let mut session = test_session_with_doc();
        for level in 1u8..=6u8 {
            ensure_heading_style(&mut session, level);
        }

        let mut heading_para_ids = Vec::new();
        for level in 1u8..=6u8 {
            let para_id = session.selection().focus().paragraph_id;
            heading_para_ids.push((level, para_id));
            exec(
                &mut session,
                "style.apply",
                json!({ "styleId": format!("Heading{level}") }),
            );
            exec(
                &mut session,
                "edit.insertText",
                json!({ "text": format!("Section {level}") }),
            );
            if level < 6 {
                exec(&mut session, "edit.splitParagraph", json!({}));
            }
        }

        let layout = session.ensure_layout().expect("layout").clone();
        let outline = collect_navigation_outline(&layout);
        assert_eq!(outline.total_pages, layout.pages.len().max(1));
        assert_eq!(outline.headings.len(), 6);
        for (idx, item) in outline.headings.iter().enumerate() {
            let expected_level = u8::try_from(idx + 1).expect("1..=6");
            assert_eq!(item.level, expected_level);
            assert_eq!(item.title, format!("Section {expected_level}"));
            assert!(!item.page_number.is_empty());
        }

        let target = outline.headings[3].target_paragraph_id;
        jump_caret_to_heading(&mut session, target).expect("jump to Heading 4");
        assert_eq!(session.selection().focus().paragraph_id, target);
    }

    #[test]
    fn reversed_partial_gallery_selection_styles_the_whole_paragraph_in_one_undo() {
        let mut session = test_session_with_doc();
        let character = StyleDefinition::new(StyleKind::Character, "WholeRun", "Whole Run");
        session
            .apply_style_op(
                StyleOp::CreateStyle(character),
                TransactionOptions::interactive(),
            )
            .unwrap();
        exec(
            &mut session,
            "edit.insertText",
            json!({"text":"first line"}),
        );
        let mut anchor = session.ordered_selection().start;
        let mut focus = anchor.clone();
        anchor.utf16_offset = 7;
        focus.utf16_offset = 2;
        session
            .set_selection(
                rocx_commands::DocumentSelection::new(rocx_store::StoryScope::Body, anchor, focus)
                    .unwrap(),
            )
            .unwrap();
        execute_slot(&mut session, "styles.gallery", Some(json!("WholeRun"))).unwrap();
        exec(&mut session, "edit.selectAll", json!({}));
        assert_eq!(
            build_style_inspector_summary(&session)
                .character_style_id
                .as_deref(),
            Some("WholeRun")
        );
        assert!(session.undo().is_some());
        assert_ne!(
            build_style_inspector_summary(&session)
                .character_style_id
                .as_deref(),
            Some("WholeRun")
        );
        assert!(session.redo().is_some());
        let bytes = session.package().to_bytes().unwrap();
        let (pkg, _) = rocx_store::OoxmlPackage::from_bytes(
            &bytes,
            &rocx_contracts::ResourceLimits::DEFAULT,
        )
        .unwrap();
        let mut reopened =
            EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        exec(&mut reopened, "edit.selectAll", json!({}));
        assert_eq!(
            build_style_inspector_summary(&reopened)
                .character_style_id
                .as_deref(),
            Some("WholeRun")
        );
    }

    #[test]
    fn gallery_styles_whole_caret_paragraph_and_inspector_reports_mixed_selection() {
        let mut session = test_session_with_doc();
        ensure_heading_style(&mut session, 1);
        let mut character = StyleDefinition::new(StyleKind::Character, "WholeRun", "Whole Run");
        character.r_pr = vec![OoxmlProperty::flag("i")];
        session
            .apply_style_op(
                StyleOp::CreateStyle(character),
                TransactionOptions::interactive(),
            )
            .unwrap();
        exec(
            &mut session,
            "edit.insertText",
            json!({"text":"first line"}),
        );
        execute_slot(&mut session, "styles.gallery", Some(json!("WholeRun"))).unwrap();
        exec(&mut session, "edit.selectAll", json!({}));
        let summary = build_style_inspector_summary(&session);
        assert_eq!(summary.character_style_name.as_deref(), Some("Whole Run"));
        let start = session.ordered_selection().start;
        session
            .set_selection(rocx_commands::DocumentSelection::collapsed(
                rocx_store::StoryScope::Body,
                start,
            ))
            .unwrap();
        execute_slot(&mut session, "styles.gallery", Some(json!("Heading1"))).unwrap();
        assert_eq!(
            build_style_inspector_summary(&session)
                .paragraph_style_id
                .as_deref(),
            Some("Heading1")
        );
        exec(&mut session, "edit.splitParagraph", json!({}));
        execute_slot(&mut session, "styles.gallery", Some(json!("Normal"))).unwrap();
        exec(&mut session, "edit.selectAll", json!({}));
        let mixed = build_style_inspector_summary(&session);
        assert!(mixed.paragraph_style_id.is_none());
        assert_eq!(
            mixed.paragraph_style_name,
            Some(catalog(session.locale()).translate("dialogs.paragraph.mixed"))
        );
    }

    #[test]
    fn style_inspector_summarizes_applied_style_plus_direct_run_and_paragraph_overrides() {
        let mut session = test_session_with_doc();
        ensure_heading_style(&mut session, 1);
        exec(
            &mut session,
            "style.apply",
            json!({ "styleId": "Heading1" }),
        );
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "Styled Header" }),
        );
        exec(&mut session, "edit.selectAll", json!({}));
        execute_slot(&mut session, "paragraph.alignCenter", None).expect("align center");
        execute_slot(&mut session, "text.bold", Some(json!(true))).expect("bold");

        let summary = build_style_inspector_summary(&session);
        assert_eq!(summary.paragraph_style_id.as_deref(), Some("Heading1"));
        assert!(summary.has_direct_formatting);
        assert!(
            !summary.direct_paragraph_overrides.is_empty(),
            "expected paragraph override summary (center alignment)"
        );
        assert!(
            !summary.direct_run_overrides.is_empty(),
            "expected run override summary (bold)"
        );
    }

    #[test]
    fn style_gallery_chip_dispatches_style_apply_and_clear_direct_formatting_clears_run_overrides()
    {
        let mut session = test_session_with_doc();
        ensure_heading_style(&mut session, 2);
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "Formatted Run" }),
        );
        exec(&mut session, "edit.selectAll", json!({}));
        execute_slot(&mut session, "text.italic", Some(json!(true))).expect("italic");
        execute_slot(&mut session, "font.size", Some(json!(18.0))).expect("18pt");

        let root = std::env::temp_dir().join("rocx-style-chip-test");
        let mut state = test_window_state(session, root);
        let mut callbacks = NoopChromeCallbacks;

        let apply_res = apply_style_gallery_chip(&mut state, "Heading2", &mut callbacks);
        assert!(matches!(apply_res, ChromeActivationResult::Executed { .. }));
        let summary_before = build_style_inspector_summary(&state.session);
        assert_eq!(
            summary_before.paragraph_style_id.as_deref(),
            Some("Heading2")
        );
        assert!(!summary_before.direct_run_overrides.is_empty());

        let clear_res = apply_clear_direct_formatting(&mut state, &mut callbacks);
        assert!(matches!(clear_res, ChromeActivationResult::Executed { .. }));
        let summary_after = build_style_inspector_summary(&state.session);
        assert!(
            summary_after.direct_run_overrides.is_empty(),
            "direct run overrides must clear: {:?}",
            summary_after.direct_run_overrides
        );
    }

    #[test]
    fn find_jump_navigation_selects_match_range_and_moves_caret() {
        let mut session = test_session_with_doc();
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "First line target here" }),
        );
        exec(&mut session, "edit.splitParagraph", json!({}));
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "Second line alpha" }),
        );

        let hits = find_all(
            &session,
            "alpha",
            &FindOptions {
                match_case: false,
                whole_word: true,
                wrap: true,
                story: None,
                ..Default::default()
            },
        )
        .expect("find_all");
        assert_eq!(hits.len(), 1);
        jump_selection_to_find_match(&mut session, &hits[0]).expect("jump to match");
        let ordered = session.ordered_selection();
        assert_eq!(ordered.start.paragraph_id, hits[0].paragraph_id);
        assert_eq!(
            ordered.start.utf16_offset,
            u32::try_from(hits[0].start_utf16).expect("u32")
        );
        assert_eq!(
            ordered.end.utf16_offset,
            u32::try_from(hits[0].end_utf16).expect("u32")
        );
    }

    #[test]
    fn quick_find_and_jump_handle_regex_wildcard_comments_and_clear_stale_comment_id() {
        use rocx_contracts::FindMatchMode;
        use rocx_store::{StoryScope, TransactionOptions, TreeDocOp};

        let mut session = test_session_with_doc();
        let p0 = session.store().body().index().paragraphs()[0];
        session
            .transact_story(
                StoryScope::Body,
                vec![
                    TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: "Order 99 targetWord".to_owned(),
                    },
                    TreeDocOp::CreateComment {
                        comment_id: "7".to_owned(),
                        para_id: "00000095".to_owned(),
                        author: "Clara".to_owned(),
                        initials: "CL".to_owned(),
                        date: "2026-11-26T00:00:00Z".to_owned(),
                        text: "Comment targetWord note".to_owned(),
                        anchor_paragraph_id: p0,
                        start: 0,
                        end: 5,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .expect("setup story and comment");

        let re_hits = compute_quick_find_matches(
            &session,
            &QuickFindRequest {
                query: r"\d+",
                match_case: false,
                whole_word: false,
                match_mode: FindMatchMode::Regex,
                search_comments: false,
            },
        )
        .expect("regex quick find");
        assert_eq!(re_hits.len(), 1);
        assert_eq!(re_hits[0].matched_text, "99");

        let wc_hits = compute_quick_find_matches(
            &session,
            &QuickFindRequest {
                query: "target*",
                match_case: false,
                whole_word: false,
                match_mode: FindMatchMode::Wildcard,
                search_comments: true,
            },
        )
        .expect("wildcard + comments quick find");
        assert_eq!(wc_hits.len(), 2);
        assert!(wc_hits[0].comment_id.is_none());
        assert_eq!(wc_hits[1].comment_id.as_deref(), Some("7"));
        assert_eq!(wc_hits[1].comment_author.as_deref(), Some("Clara"));

        // Jumping to comment hit selects comment_id and anchor paragraph; jumping to story hit clears it.
        jump_selection_to_find_match(&mut session, &wc_hits[1]).expect("jump to comment hit");
        assert_eq!(session.active_comment_id(), Some("7"));
        assert_eq!(session.ordered_selection().start.paragraph_id, p0);

        jump_selection_to_find_match(&mut session, &wc_hits[0]).expect("jump to story hit");
        assert_eq!(session.active_comment_id(), None);
        assert_eq!(
            session.ordered_selection().start.utf16_offset,
            u32::try_from(wc_hits[0].start_utf16).unwrap()
        );

        let bad_re = compute_quick_find_matches(
            &session,
            &QuickFindRequest {
                query: "[unclosed",
                match_case: false,
                whole_word: false,
                match_mode: FindMatchMode::Regex,
                search_comments: true,
            },
        );
        assert!(bad_re.is_err());
    }

    #[test]
    fn backstage_personal_template_scan_and_recent_files_respect_path_sandbox() {
        let base = std::env::temp_dir().join("rocx-backstage-sandbox-test");
        let _ = std::fs::remove_dir_all(&base);
        let allowed_root = base.join("allowed");
        let blocked_root = base.join("blocked");
        let profile = ProfilePaths::from_root(base.join("profile"));
        let templates_dir = profile.templates_dir();
        std::fs::create_dir_all(&allowed_root).expect("mkdir allowed");
        std::fs::create_dir_all(&blocked_root).expect("mkdir blocked");
        std::fs::create_dir_all(&templates_dir).expect("mkdir templates");

        let dotx_bytes = embedded_default_normal_dotx().to_bytes().expect("bytes");
        let personal_tpl = templates_dir.join("CustomMemo.dotx");
        std::fs::write(&personal_tpl, &dotx_bytes).expect("write dotx");

        let allowed_doc = allowed_root.join("ok.docx");
        let blocked_doc = blocked_root.join("secret.docx");
        std::fs::write(&allowed_doc, b"dummy").expect("write allowed");
        std::fs::write(&blocked_doc, b"dummy").expect("write blocked");

        let unconfined = PathSandbox::unrestricted();
        assert!(load_backstage_personal_templates(&profile, &unconfined).contains(&personal_tpl));
        assert_eq!(
            filter_recent_files_for_sandbox(
                &[allowed_doc.clone(), blocked_doc.clone()],
                &unconfined
            )
            .len(),
            2
        );

        let confined = PathSandbox::confined(vec![allowed_root], Vec::new());
        assert!(
            load_backstage_personal_templates(&profile, &confined).is_empty(),
            "templates dir outside confined read root must be hidden"
        );
        let filtered =
            filter_recent_files_for_sandbox(&[allowed_doc.clone(), blocked_doc], &confined);
        assert_eq!(filtered, vec![allowed_doc]);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn all_backstage_and_pane_i18n_keys_resolve_across_all_14_locales() {
        let keys = [
            "common.close",
            "contentControl.inspectorPanel.no",
            "contentControl.inspectorPanel.yes",
            "desktop.about",
            "desktop.browse",
            "desktop.fileNew",
            "desktop.fileNewFromTemplate",
            "desktop.fileSaveAs",
            "desktop.newWindow",
            "desktop.paragraphShading",
            "desktop.recentFiles",
            "desktop.saveAsTemplate",
            "desktop.templateBadge",
            "desktop.updateTemplate",
            "dialogs.paragraph.contextualSpacing",
            "dialogs.paragraph.keepLines",
            "dialogs.paragraph.keepNext",
            "file.startScreen",
            "dialogs.paragraph.lineSpacing",
            "dialogs.paragraph.pageBreakBefore",
            "dialogs.paragraph.tabStops",
            "dialogs.paragraph.title",
            "dialogs.paragraph.widowControl",
            "file.exit",
            "editor.documentViewport",
            "formattingBar.clearFormatting",
            "formattingBar.groups.font",
            "formattingBar.groups.listFormatting",
            "formattingBar.groups.script",
            "formattingBar.groups.styles",
            "formattingBar.groups.textFormatting",
            "formattingBar.subscript",
            "formattingBar.superscript",
            "layout.marginModerate",
            "layout.marginNarrow",
            "layout.marginWide",
            "navigation.closeTitle",
            "navigation.find.matchCase",
            "navigation.find.nextAriaLabel",
            "navigation.find.noResults",
            "navigation.find.previousAriaLabel",
            "navigation.find.wholeWord",
            "navigation.headings.noHeadings",
            "navigation.tabs.find",
            "navigation.tabs.headings",
            "navigation.title",
            "revisions.formattingDetails.alignment",
            "revisions.formattingDetails.auto",
            "revisions.formattingDetails.bold",
            "revisions.formattingDetails.both",
            "revisions.formattingDetails.center",
            "revisions.formattingDetails.color",
            "revisions.formattingDetails.default",
            "revisions.formattingDetails.direction",
            "revisions.formattingDetails.double",
            "revisions.formattingDetails.firstLineIndent",
            "revisions.formattingDetails.fontFamily",
            "revisions.formattingDetails.fontSize",
            "revisions.formattingDetails.hangingIndent",
            "revisions.formattingDetails.highlight",
            "revisions.formattingDetails.italic",
            "revisions.formattingDetails.left",
            "revisions.formattingDetails.leftIndent",
            "revisions.formattingDetails.ltr",
            "revisions.formattingDetails.none",
            "revisions.formattingDetails.points",
            "revisions.formattingDetails.right",
            "revisions.formattingDetails.rightIndent",
            "revisions.formattingDetails.rtl",
            "revisions.formattingDetails.single",
            "revisions.formattingDetails.spaceAfter",
            "revisions.formattingDetails.spaceBefore",
            "revisions.formattingDetails.strike",
            "revisions.formattingDetails.underline",
            "revisionMarkup.values.doubleStrikethrough",
            "revisionMarkup.values.hidden",
            "shape.pane.outline",
            "styleInspector.alignDistribute",
            "styleInspector.alignKashidaHigh",
            "styleInspector.alignKashidaLow",
            "styleInspector.alignKashidaMedium",
            "styleInspector.alignThaiDistribute",
            "styleInspector.allCaps",
            "styleInspector.baselineShift",
            "styleInspector.characterSpacing",
            "styleInspector.emboss",
            "styleInspector.horizontalScale",
            "styleInspector.imprint",
            "styleInspector.kerning",
            "styleInspector.language",
            "styleInspector.outlineLevel",
            "styleInspector.shadow",
            "styleInspector.smallCaps",
            "styles.normal",
            "styles.normalText",
            "stylesDialog.manageStyles",
            "stylesDialog.modifyStyle",
            "stylesDialog.newStyle",
            "stylesDialog.styleInspector",
            "table.borders.all",
            "table.borders.bottom",
            "table.borders.none",
            "table.borders.outside",
            "table.borders.top",
            "toolbar.exportMarkdown",
            "toolbar.exportOdt",
            "toolbar.exportFodt",
            "toolbar.exportHwpx",
            "toolbar.exportRtf",
            "toolbar.exportTxt",
            "toolbar.exportHtml",
            "toolbar.exportEpub",
            "toolbar.exportPdf",
            "ribbon.slots.merge",
            "ribbon.slots.privacy",
            "ribbon.slots.redact",
            "toolbar.open",
            "toolbar.print",
            "toolbar.save",
        ];

        for loc in Locale::ALL {
            let cat = catalog(loc);
            for key in keys {
                let text = cat.translate(key);
                assert!(
                    !text.starts_with("??"),
                    "missing key `{key}` in locale `{}`",
                    loc.bcp47_tag()
                );
            }
        }
    }

    #[test]
    fn backstage_update_template_payload_sets_confirm_true_and_sandboxed_templates_dir() {
        let base = std::env::temp_dir().join("rocx-backstage-update-tpl-payload");
        let _ = std::fs::remove_dir_all(&base);
        let profile = ProfilePaths::from_root(base.join("profile"));
        let allowed_root = base.join("allowed");
        std::fs::create_dir_all(profile.templates_dir()).expect("mkdir templates");
        std::fs::create_dir_all(&allowed_root).expect("mkdir allowed");

        let unrestricted = PathSandbox::unrestricted();
        let payload_unrestricted =
            super::backstage_update_template_payload(&profile, &unrestricted);
        assert_eq!(payload_unrestricted["confirm"], json!(true));
        assert!(payload_unrestricted.get("templatesDir").is_some());

        let confined = PathSandbox::confined(vec![allowed_root], Vec::new());
        let payload_confined = super::backstage_update_template_payload(&profile, &confined);
        assert_eq!(payload_confined["confirm"], json!(true));
        assert!(payload_confined.get("templatesDir").is_none());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn side_pane_logical_divider_edges_mirror_cleanly_for_rtl() {
        assert_eq!(
            super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::None),
            None
        );
        assert_eq!(
            super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::Navigation),
            Some(super::SidePaneLogicalDividerEdge::End)
        );
        assert_eq!(
            super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::Styles),
            Some(super::SidePaneLogicalDividerEdge::Start)
        );
        assert_eq!(
            super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::StyleInspector),
            Some(super::SidePaneLogicalDividerEdge::Start)
        );
        assert_eq!(
            super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::Comments),
            Some(super::SidePaneLogicalDividerEdge::Start)
        );
        assert_eq!(
            super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::Reviewing),
            Some(super::SidePaneLogicalDividerEdge::Start)
        );
        assert_eq!(
            super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::VersionHistory),
            Some(super::SidePaneLogicalDividerEdge::Start)
        );
        assert_eq!(
            super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::ImageSettings),
            Some(super::SidePaneLogicalDividerEdge::Start)
        );
        assert_eq!(
            super::SidePaneLogicalDividerEdge::for_panel(crate::state::ActivePanel::TableSettings),
            Some(super::SidePaneLogicalDividerEdge::Start)
        );
    }

    #[test]
    fn style_inspector_formats_nested_runs_pending_props_empty_mark_and_paragraph_overrides() {
        use rocx_contracts::ResourceLimits;
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, OoxmlPackage, WarningCollector, build_ooxml_part,
            ensure_part, read_xml_bounded,
        };

        let mut session = test_session_with_doc();
        let mut pkg = session.package().clone();
        let doc_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body>
                <w:p>
                  <w:pPr>
                    <w:jc w:val="both"/>
                    <w:spacing w:before="120" w:after="240" w:line="360" w:lineRule="auto"/>
                    <w:ind w:left="360" w:right="180" w:firstLine="240"/>
                  </w:pPr>
                  <w:sdt>
                    <w:sdtContent>
                      <w:r>
                        <w:rPr><w:rFonts w:ascii="Georgia"/><w:sz w:val="28"/><w:b/></w:rPr>
                        <w:t>NestedSdtText</w:t>
                      </w:r>
                    </w:sdtContent>
                  </w:sdt>
                </w:p>
                <w:p>
                  <w:pPr>
                    <w:ind w:hanging="360"/>
                    <w:rPr><w:rFonts w:ascii="Courier New"/><w:sz w:val="24"/><w:i/></w:rPr>
                  </w:pPr>
                </w:p>
              </w:body>
            </w:document>"#;
        let mut warnings = WarningCollector::new(16);
        let raw_doc = read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::default()).unwrap();
        let part = build_ooxml_part(
            pkg.main_part_id().clone(),
            CONTENT_TYPE_DOCUMENT_MAIN,
            &raw_doc,
            &mut warnings,
        )
        .unwrap();
        ensure_part(&mut pkg, part).unwrap();
        let bytes = pkg.to_bytes().unwrap();
        let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        session = EditorSession::from_package(reloaded, None, SessionConfig::default()).unwrap();

        let paras = session.store().body().index().paragraphs().to_vec();
        assert_eq!(paras.len(), 2);

        // Paragraph 0: nested SDT run + multi-attribute spacing & indents + human-readable labels/units.
        session
            .set_selection(rocx_commands::DocumentSelection::collapsed(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: session.package().main_part_id().clone(),
                    paragraph_id: paras[0],
                    utf16_offset: 3,
                },
            ))
            .unwrap();
        let sum_nested = build_style_inspector_summary(&session);
        assert!(
            sum_nested
                .direct_paragraph_overrides
                .contains(&("Alignment".to_owned(), "Justified".to_owned()))
        );
        assert!(
            sum_nested
                .direct_paragraph_overrides
                .contains(&("Space before".to_owned(), "6.0 pt".to_owned()))
        );
        assert!(
            sum_nested
                .direct_paragraph_overrides
                .contains(&("Space after".to_owned(), "12.0 pt".to_owned()))
        );
        assert!(
            sum_nested
                .direct_paragraph_overrides
                .contains(&("Line spacing".to_owned(), "1.50x".to_owned()))
        );
        assert!(
            sum_nested
                .direct_paragraph_overrides
                .contains(&("Left indent".to_owned(), "18.0 pt".to_owned()))
        );
        assert!(
            sum_nested
                .direct_paragraph_overrides
                .contains(&("Right indent".to_owned(), "9.0 pt".to_owned()))
        );
        assert!(
            sum_nested
                .direct_paragraph_overrides
                .contains(&("First line indent".to_owned(), "12.0 pt".to_owned()))
        );
        assert!(
            sum_nested
                .direct_run_overrides
                .contains(&("Font".to_owned(), "Georgia".to_owned()))
        );
        assert!(
            sum_nested
                .direct_run_overrides
                .contains(&("Font size".to_owned(), "14.0 pt".to_owned()))
        );
        assert!(
            sum_nested
                .direct_run_overrides
                .contains(&("Bold".to_owned(), "Yes".to_owned()))
        );
        assert!(
            sum_nested
                .effective_paragraph_summary
                .contains(&("Alignment".to_owned(), "Justified".to_owned()))
        );
        assert!(
            sum_nested
                .effective_run_summary
                .contains(&("Bold".to_owned(), "Yes".to_owned()))
        );
        assert!(
            sum_nested
                .effective_run_summary
                .contains(&("Italic".to_owned(), "No".to_owned()))
        );

        // Collapsed pending_run_props() updates direct & effective run summary immediately.
        execute_slot(&mut session, "font.size", Some(json!(22.0))).expect("pending size");
        let sum_pending = build_style_inspector_summary(&session);
        assert!(
            sum_pending
                .direct_run_overrides
                .contains(&("Font size".to_owned(), "22.0 pt".to_owned()))
        );
        assert!(
            sum_pending
                .effective_run_summary
                .contains(&("Font size".to_owned(), "22.0 pt".to_owned()))
        );

        // Paragraph 1: empty paragraph pPr/rPr + hanging indent.
        session
            .set_selection(rocx_commands::DocumentSelection::collapsed(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id: session.package().main_part_id().clone(),
                    paragraph_id: paras[1],
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        let sum_empty = build_style_inspector_summary(&session);
        assert!(
            sum_empty
                .direct_paragraph_overrides
                .contains(&("Hanging indent".to_owned(), "18.0 pt".to_owned()))
        );
        assert!(
            sum_empty
                .direct_run_overrides
                .contains(&("Font".to_owned(), "Courier New".to_owned()))
        );
        assert!(
            sum_empty
                .direct_run_overrides
                .contains(&("Font size".to_owned(), "12.0 pt".to_owned()))
        );
        assert!(
            sum_empty
                .direct_run_overrides
                .contains(&("Italic".to_owned(), "Yes".to_owned()))
        );

        // `<w:outlineLvl w:val="255"/>` (`u8::MAX`) must not overflow in debug or wrap to "0".
        let mut ol_pkg = session.package().clone();
        let ol_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body>
                <w:p>
                  <w:pPr><w:outlineLvl w:val="255"/></w:pPr>
                  <w:r><w:t>BodyTextOutline255</w:t></w:r>
                </w:p>
              </w:body>
            </w:document>"#;
        let mut ol_warnings = WarningCollector::new(16);
        let ol_raw = read_xml_bounded(ol_xml.as_bytes(), &ResourceLimits::default()).unwrap();
        let ol_part = build_ooxml_part(
            ol_pkg.main_part_id().clone(),
            CONTENT_TYPE_DOCUMENT_MAIN,
            &ol_raw,
            &mut ol_warnings,
        )
        .unwrap();
        ensure_part(&mut ol_pkg, ol_part).unwrap();
        let ol_bytes = ol_pkg.to_bytes().unwrap();
        let (ol_reloaded, _) =
            OoxmlPackage::from_bytes(&ol_bytes, &ResourceLimits::DEFAULT).unwrap();
        let ol_session =
            EditorSession::from_package(ol_reloaded, None, SessionConfig::default()).unwrap();
        let sum_ol = build_style_inspector_summary(&ol_session);
        assert!(
            sum_ol
                .direct_paragraph_overrides
                .contains(&("Outline level".to_owned(), "256".to_owned()))
        );
    }

    #[test]
    fn navigation_headings_format_word_char_stats_and_spotlight_swatches() {
        use rocx_contracts::NodeId;
        use rocx_i18n::{Locale, catalog};

        use super::{
            NavigationHeadingItem, NavigationTabKind, format_heading_stats, spotlight_rgb_hex,
        };

        assert_ne!(NavigationTabKind::Objects, NavigationTabKind::Headings);
        assert_ne!(NavigationTabKind::Objects, NavigationTabKind::Pages);
        assert_ne!(NavigationTabKind::Objects, NavigationTabKind::Find);

        let item = NavigationHeadingItem {
            title: "Chapter 1".to_owned(),
            level: 1,
            page_index: 0,
            page_number: "1".to_owned(),
            target_paragraph_id: NodeId(42),
            word_count: 15,
            char_count: 98,
        };
        let cat = catalog(Locale::En);
        let (badge, tip) = format_heading_stats(&item, cat);
        assert_eq!(badge, "15 w");
        assert_eq!(tip, "15 words, 98 chars");

        let hex_normal = spotlight_rgb_hex("Normal");
        let hex_h1 = spotlight_rgb_hex("Heading1");
        assert_eq!(hex_normal, spotlight_rgb_hex("Normal"));
        assert_ne!(hex_normal, hex_h1);
    }

    #[test]
    fn format_recent_menu_entry_shows_parent_directory_without_filename() {
        let win_path = std::path::Path::new(r"C:\Users\andreas\Docs\report.docx");
        assert_eq!(
            super::format_recent_menu_entry(win_path),
            (
                "report.docx".to_owned(),
                r"C:\Users\andreas\Docs".to_owned()
            )
        );
        let matching = std::path::Path::new(r"C:\report\report.docx");
        assert_eq!(
            super::format_recent_menu_entry(matching),
            ("report.docx".to_owned(), r"C:\report".to_owned())
        );
        let bare = std::path::Path::new("report.docx");
        assert_eq!(
            super::format_recent_menu_entry(bare),
            ("report.docx".to_owned(), String::new())
        );
    }

    #[test]
    fn thumbnail_columns_for_width_computes_responsive_breakpoints_and_handles_edge_inputs() {
        use super::{
            NAV_SCROLLBAR_GUTTER_PX, THUMBNAIL_COL_GAP_PX, THUMBNAIL_TILE_WIDTH_PX,
            THUMBNAIL_VIEWPORT_PAD_X_PX, thumbnail_columns_for_width, thumbnail_grid_width_px,
        };

        assert_eq!(thumbnail_columns_for_width(f32::NAN), 1);
        assert_eq!(thumbnail_columns_for_width(f32::INFINITY), 1);
        assert_eq!(thumbnail_columns_for_width(0.0), 1);
        assert_eq!(thumbnail_columns_for_width(-120.0), 1);

        // Min pane inner width (200 - 1 = 199) fits 1 column.
        assert_eq!(thumbnail_columns_for_width(199.0), 1);

        // Exact boundary for 2 columns: 2 * 116 + 8 + 2 * 6 + 16 = 268.0.
        assert_eq!(thumbnail_columns_for_width(267.5), 1);
        assert_eq!(thumbnail_columns_for_width(268.0), 2);
        // Default pane inner width (280 - 1 = 279) fits 2 columns including 16px scrollbar.
        assert_eq!(thumbnail_columns_for_width(279.0), 2);

        // Exact boundary for 3 columns: 3 * 116 + 16 + 12 + 16 = 392.0.
        assert_eq!(thumbnail_columns_for_width(391.5), 2);
        assert_eq!(thumbnail_columns_for_width(392.0), 3);

        // Exact boundary for 4 columns: 4 * 116 + 24 + 12 + 16 = 516.0; max docked pane (519) fits 4.
        assert_eq!(thumbnail_columns_for_width(515.5), 3);
        assert_eq!(thumbnail_columns_for_width(516.0), 4);
        assert_eq!(thumbnail_columns_for_width(519.0), 4);

        // Wider detached/custom widths continue scaling beyond 4 columns.
        let five_col_min = 5.0 * THUMBNAIL_TILE_WIDTH_PX
            + 4.0 * THUMBNAIL_COL_GAP_PX
            + 2.0 * THUMBNAIL_VIEWPORT_PAD_X_PX
            + NAV_SCROLLBAR_GUTTER_PX;
        assert_eq!(thumbnail_columns_for_width(five_col_min - 0.5), 4);
        assert_eq!(thumbnail_columns_for_width(five_col_min), 5);

        assert!((thumbnail_grid_width_px(0, 116.0, 8.0) - 116.0).abs() < 0.01);
        assert!((thumbnail_grid_width_px(1, 116.0, 8.0) - 116.0).abs() < 0.01);
        assert!((thumbnail_grid_width_px(2, 116.0, 8.0) - 240.0).abs() < 0.01);
        assert!((thumbnail_grid_width_px(4, 116.0, 8.0) - 488.0).abs() < 0.01);
    }

    #[test]
    fn nav_scrollbar_viewport_sizing_matches_scrollbar_width_and_handles_edge_inputs() {
        use gpui_kit::component::scroll::Scrollbar;

        use super::{
            NAV_SCROLLBAR_GUTTER_PX, nav_scroll_content_padding_right_px,
            nav_scroll_content_width_px,
        };

        assert!((NAV_SCROLLBAR_GUTTER_PX - f32::from(Scrollbar::width())).abs() < 0.01);

        assert_eq!(nav_scroll_content_width_px(f32::NAN), 0.0);
        assert_eq!(nav_scroll_content_width_px(f32::INFINITY), 0.0);
        assert_eq!(nav_scroll_content_width_px(-10.0), 0.0);
        assert_eq!(nav_scroll_content_width_px(0.0), 0.0);
        assert_eq!(nav_scroll_content_width_px(12.0), 0.0);
        assert_eq!(nav_scroll_content_width_px(16.0), 0.0);
        assert!((nav_scroll_content_width_px(279.0) - 263.0).abs() < 0.01);

        assert!((nav_scroll_content_padding_right_px(f32::NAN) - 16.0).abs() < 0.01);
        assert!((nav_scroll_content_padding_right_px(-4.0) - 16.0).abs() < 0.01);
        assert!((nav_scroll_content_padding_right_px(0.0) - 16.0).abs() < 0.01);
        assert!((nav_scroll_content_padding_right_px(8.0) - 24.0).abs() < 0.01);
    }

    #[test]
    fn virtual_thumbnail_grid_spacers_preserve_exact_total_row_height_across_columns() {
        use super::virtual_thumbnail_grid_spacers;

        let stride = 192.0_f32;
        for cols in 1..=4 {
            for total_pages in [1_usize, 7, 10, 200] {
                let total_rows = total_pages.div_ceil(cols);
                let expected_total_h = (total_rows as f32) * stride;

                let start_row = total_rows / 3;
                let end_row = ((start_row + 3).min(total_rows)).max(start_row + 1);
                let visible = (start_row * cols)..(end_row * cols).min(total_pages);
                let (top, bottom) =
                    virtual_thumbnail_grid_spacers(total_pages, &visible, stride, cols);
                let rendered_h = ((end_row - start_row) as f32) * stride;
                assert!(
                    (top + rendered_h + bottom - expected_total_h).abs() < 0.1,
                    "cols={cols}, total_pages={total_pages}: top={top}, rendered={rendered_h}, bottom={bottom}, expected={expected_total_h}"
                );
            }
        }

        // Empty range at row 2 leaves top + bottom == total height.
        let (top_empty, bottom_empty) = virtual_thumbnail_grid_spacers(10, &(6..6), stride, 3);
        assert!((top_empty - 2.0 * stride).abs() < 0.01);
        assert!((bottom_empty - 2.0 * stride).abs() < 0.01);

        // Edge cases: zero pages, non-positive/NaN stride, and zero columns.
        assert_eq!(
            virtual_thumbnail_grid_spacers(0, &(0..0), stride, 3),
            (0.0, 0.0)
        );
        assert_eq!(
            virtual_thumbnail_grid_spacers(10, &(0..3), 0.0, 3),
            (0.0, 0.0)
        );
        assert_eq!(
            virtual_thumbnail_grid_spacers(10, &(0..3), f32::NAN, 3),
            (0.0, 0.0)
        );
        assert_eq!(
            virtual_thumbnail_grid_spacers(5, &(2..4), stride, 0),
            (2.0 * stride, stride)
        );
    }

    #[test]
    fn ribbon_layout_specs_cover_every_non_backstage_group_and_slot_across_all_14_locales() {
        use std::collections::BTreeSet;

        use rocx_commands::{RIBBON_TABS, slot_descriptor};
        use rocx_i18n::{Locale, catalog};

        use super::{RibbonItemSpec, collect_spec_referenced_slots, ribbon_group_layout_spec};
        use crate::chrome_router::ribbon_group_dialog_launcher;

        fn collect_dropdown_label_keys(specs: &[RibbonItemSpec], keys: &mut Vec<&'static str>) {
            for spec in specs {
                match spec {
                    RibbonItemSpec::Slot(_) => {}
                    RibbonItemSpec::Dropdown { label_key, .. }
                    | RibbonItemSpec::CompactDropdown { label_key, .. } => {
                        keys.push(*label_key);
                    }
                    RibbonItemSpec::TwoRows { top, bottom } => {
                        collect_dropdown_label_keys(top, keys);
                        collect_dropdown_label_keys(bottom, keys);
                    }
                }
            }
        }

        let mut dropdown_label_keys = Vec::new();
        for tab in RIBBON_TABS {
            if tab.is_backstage {
                continue;
            }
            for grp in tab.groups {
                let specs = ribbon_group_layout_spec(grp.id)
                    .unwrap_or_else(|| panic!("missing layout spec for group `{}`", grp.id));
                let mut covered = BTreeSet::new();
                collect_spec_referenced_slots(specs, &mut covered);

                for &sid in &covered {
                    assert!(
                        slot_descriptor(sid).is_some(),
                        "layout spec for `{}` references unknown slot `{sid}`",
                        grp.id
                    );
                }

                if let Some(launcher) = ribbon_group_dialog_launcher(grp.id) {
                    covered.insert(launcher.slot_id);
                }

                for &slot_id in grp.slots {
                    assert!(
                        covered.contains(slot_id),
                        "slot `{slot_id}` in group `{}` is neither in its layout spec nor its dialog launcher",
                        grp.id
                    );
                }
                collect_dropdown_label_keys(specs, &mut dropdown_label_keys);
            }
        }

        assert!(!dropdown_label_keys.is_empty());
        for loc in Locale::ALL {
            let cat = catalog(loc);
            for &key in &dropdown_label_keys {
                let translated = cat.translate(key);
                assert!(
                    !translated.trim().is_empty() && !translated.starts_with("??"),
                    "missing translation for `{key}` in locale `{loc:?}`: `{translated}`"
                );
            }
        }
    }

    #[test]
    fn grouped_dropdown_state_two_row_split_and_launcher_icon_handle_edge_cases() {
        use gpui_kit::assets::IconName;
        use rocx_commands::{SlotState, slot_descriptor};

        use super::{
            ProjectedSlot, RibbonMenuEntry, grouped_dropdown_state, ribbon_launcher_icon,
            split_slots_into_two_rows,
        };

        let make_slot = |id: &'static str, enabled: bool, active: bool| ProjectedSlot {
            descriptor: slot_descriptor(id).expect("valid slot"),
            label: id.to_owned(),
            tooltip: None,
            state: SlotState {
                enabled,
                active,
                reason_key: None,
                disabled_reason: String::new(),
            },
        };

        assert_eq!(grouped_dropdown_state(&[], &[]), (false, false));

        let entries = [
            RibbonMenuEntry::Slot("insert.pageBreak"),
            RibbonMenuEntry::Separator,
            RibbonMenuEntry::Slot("insert.sectionBreakNextPage"),
        ];
        let all_disabled = vec![
            make_slot("insert.pageBreak", false, false),
            make_slot("insert.sectionBreakNextPage", false, false),
        ];
        assert_eq!(
            grouped_dropdown_state(&entries, &all_disabled),
            (false, false)
        );

        let mixed = vec![
            make_slot("insert.pageBreak", false, false),
            make_slot("insert.sectionBreakNextPage", true, true),
        ];
        assert_eq!(grouped_dropdown_state(&entries, &mixed), (true, true));

        let missing = vec![make_slot("edit.copy", true, true)];
        assert_eq!(grouped_dropdown_state(&entries, &missing), (false, false));

        assert_eq!(split_slots_into_two_rows(0), (0, 0));
        assert_eq!(split_slots_into_two_rows(1), (1, 0));
        assert_eq!(split_slots_into_two_rows(2), (1, 1));
        assert_eq!(split_slots_into_two_rows(3), (2, 1));
        assert_eq!(split_slots_into_two_rows(4), (2, 2));
        assert_eq!(split_slots_into_two_rows(5), (3, 2));

        assert_eq!(
            ribbon_launcher_icon(false),
            IconName::SquareArrowOutDownRight
        );
        assert_eq!(ribbon_launcher_icon(true), IconName::SquareArrowOutDownLeft);
    }

    #[test]
    fn selected_ribbon_tab_index_only_selects_file_when_backstage_is_open() {
        use crate::chrome_router::{HostChromeRouter, RibbonTabHeader};
        use crate::state::DesktopChromeState;

        let session = test_session_with_doc();
        let chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
        let headers = HostChromeRouter::visible_ribbon_tab_headers_for_chrome(&session, &chrome);

        let file_ix = headers.iter().position(|t| t.id == "file").expect("file tab");
        let home_ix = headers.iter().position(|t| t.id == "home").expect("home tab");
        let view_ix = headers.iter().position(|t| t.id == "view").expect("view tab");
        assert_eq!(file_ix, 0);
        assert!(headers[file_ix].is_backstage);

        // Normal editing on Home: Home is selected, File is not.
        assert_eq!(
            super::selected_ribbon_tab_index(&headers, "home", false),
            Some(home_ix)
        );
        assert_eq!(super::active_strip_tab_id(&headers, "home"), Some("home"));

        // Clicking File opens Backstage: File becomes the selected tab while active strip tab stays intact.
        assert_eq!(
            super::selected_ribbon_tab_index(&headers, "view", true),
            Some(file_ix)
        );
        assert_eq!(super::active_strip_tab_id(&headers, "view"), Some("view"));

        // Closing Backstage restores selection to View.
        assert_eq!(
            super::selected_ribbon_tab_index(&headers, "view", false),
            Some(view_ix)
        );

        // Even if active_ribbon_tab is "file" while Backstage is closed, File must not be selected.
        assert_eq!(
            super::selected_ribbon_tab_index(&headers, "file", false),
            Some(home_ix)
        );
        assert_eq!(super::active_strip_tab_id(&headers, "file"), Some("home"));

        // Hidden/unknown contextual tab falls back to the first non-backstage tab ("home").
        assert_eq!(
            super::selected_ribbon_tab_index(&headers, "table", false),
            Some(home_ix)
        );
        assert_eq!(
            super::active_strip_tab_id(&headers, "table"),
            Some("home")
        );

        // Edge case: backstage-only headers.
        let backstage_only = [RibbonTabHeader {
            id: "file",
            label: "File".to_owned(),
            is_backstage: true,
        }];
        assert_eq!(
            super::selected_ribbon_tab_index(&backstage_only, "home", false),
            None
        );
        assert_eq!(
            super::selected_ribbon_tab_index(&backstage_only, "home", true),
            Some(0)
        );
        assert_eq!(super::active_strip_tab_id(&backstage_only, "home"), None);

        // Edge case: empty headers.
        assert_eq!(super::selected_ribbon_tab_index(&[], "home", false), None);
        assert_eq!(super::selected_ribbon_tab_index(&[], "home", true), None);
        assert_eq!(super::active_strip_tab_id(&[], "home"), None);
    }
}
