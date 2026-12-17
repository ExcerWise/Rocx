#![forbid(unsafe_code)]

//! LibreOffice-style Start Screen / Welcome Hub (`L7`).

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Corners, Entity, FontWeight, Hsla, ImageSource, InteractiveElement as _,
    IntoElement, ObjectFit, ParentElement as _, SharedString, StatefulInteractiveElement as _,
    Styled as _, StyledImage as _, Window, canvas, div, img, px,
};
use rocx_commands::{ChromeMode, PathSandbox, QAT_CUSTOMIZABLE_SLOTS, slot_descriptor};
use rocx_contracts::{UiScale, UiThemePreference};
use rocx_i18n::{Catalog, Locale, catalog};
use serde_json::json;

use crate::branding::{render_brand_logo, should_use_dark_branding};
use crate::cli::CliArgs;
use crate::feature_groups::FeatureGroup;
use crate::profile::{DesktopSettings, DocumentPreviewSize};
use crate::state::DocumentWindowState;
use crate::ui::classic::{ClassicToolbarKind, ToolbarToggleCallback};
use crate::ui::dialogs::{
    render_dropdown_index_selector, render_dropdown_selector, render_radio_selector,
};
use crate::ui::ribbon::{
    BackstageTemplateCard, PathCallback, QatSlotToggleCallback, filter_recent_files_for_sandbox,
};
use crate::ui::slot_widgets::{
    CustomUiDispatcher, SlotDispatcher, locale_display_name, lucide_15_icon, slot_icon,
    ui_theme_presets,
};
use crate::ui::template_previews::TemplatePreviewEntry;
use crate::ui::theme::ChromeUiTokens;

const MAX_SHORT_PARENT_CHARS: usize = 42;

/// Active section or view mode selected on the Start Screen left rail.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StartScreenCategory {
    #[default]
    All,
    Recent,
    Templates,
    Settings,
}

/// Interactive Start Screen state stored on `DesktopChromeState`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StartScreenState {
    pub search_query: String,
    pub selected_category: StartScreenCategory,
    pub visible: bool,
}

/// Projected recent-document card shown in the Start Screen Recent Documents grid.
#[derive(Debug, Clone)]
pub struct StartScreenRecentItem {
    pub path: PathBuf,
    pub file_name: String,
    pub parent_display: String,
    pub format_badge: String,
    pub pinned: bool,
    pub preview: Option<TemplatePreviewEntry>,
}

/// Projected template card shown in the Start Screen Templates visual strip.
#[derive(Clone)]
pub struct StartScreenTemplateItem {
    pub title: String,
    pub subtitle: String,
    pub path: Option<PathBuf>,
    pub preview: Option<TemplatePreviewEntry>,
}

/// Pure view model projected from recent files, templates, sandbox, and search query.
#[derive(Clone, Default)]
pub struct StartScreenModel {
    pub recent_items: Vec<StartScreenRecentItem>,
    pub template_items: Vec<StartScreenTemplateItem>,
}

/// Callback for switching Start Screen rail category.
pub type StartCategoryCallback = Rc<dyn Fn(StartScreenCategory, &mut Window, &mut App)>;

/// Callback selecting a preview card size preset (`Small`, `Medium`, or `Large`).
pub type PreviewSizeCallback = Rc<dyn Fn(DocumentPreviewSize, &mut Window, &mut App)>;

/// Renders a compact `Preview size: Small | Medium | Large` segmented control row.
#[must_use]
pub(crate) fn render_preview_size_selector(
    id_prefix: &'static str,
    active: DocumentPreviewSize,
    cat: &Catalog,
    on_select: PreviewSizeCallback,
    cx: &App,
) -> AnyElement {
    let mut buttons = h_flex().flex_row_dir(cx).items_center().gap_1();
    for preset in DocumentPreviewSize::ALL {
        let cb = Rc::clone(&on_select);
        let btn = Button::new(SharedString::from(format!(
            "{id_prefix}-{}",
            preset.id_suffix()
        )))
        .label(cat.translate(preset.label_key()))
        .small()
        .on_click(move |_, window, cx| cb(preset, window, cx));
        buttons = buttons.child(if preset == active {
            btn.primary()
        } else {
            btn.outline()
        });
    }

    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_1p5()
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.35))
                .text_color(cx.theme().muted_foreground)
                .whitespace_nowrap()
                .child(cat.translate("previewSize.label")),
        )
        .child(buttons)
        .into_any_element()
}

/// Renders a compact file-explorer-style `+` / `-` button to expand or collapse a section.
#[must_use]
pub(crate) fn render_section_collapse_button(
    id: SharedString,
    collapsed: bool,
    cat: &Catalog,
    on_toggle: CustomUiDispatcher,
    cx: &App,
) -> AnyElement {
    let (icon, tip_key) = if collapsed {
        (IconName::Plus, "sectionToggle.expand")
    } else {
        (IconName::Minus, "sectionToggle.collapse")
    };
    let _ = cx;
    Button::new(id)
        .icon(lucide_15_icon(icon))
        .xsmall()
        .outline()
        .tooltip(cat.translate(tip_key))
        .on_click(move |_, window, cx| on_toggle(window, cx))
        .into_any_element()
}

/// Props passed to [`render_start_screen`].
pub struct StartScreenProps<'a> {
    pub state: &'a DocumentWindowState,
    pub model: &'a StartScreenModel,
    pub search_input: &'a Entity<InputState>,
    pub template_language: &'static str,
    pub on_template_language: Rc<dyn Fn(&'static str, &mut Window, &mut App)>,
    pub tokens: ChromeUiTokens,
    pub on_new_blank: CustomUiDispatcher,
    pub on_open_document: CustomUiDispatcher,
    pub on_new_from_template: CustomUiDispatcher,
    pub on_open_settings: CustomUiDispatcher,
    pub on_open_document_library: CustomUiDispatcher,
    pub on_save_settings: CustomUiDispatcher,
    pub on_select_category: StartCategoryCallback,
    pub on_toggle_show_on_startup: CustomUiDispatcher,
    pub on_open_recent: PathCallback,
    pub on_toggle_pin_recent: PathCallback,
    pub on_remove_recent: PathCallback,
    pub on_new_from_template_path: PathCallback,
    pub on_slot: SlotDispatcher,
    pub on_toggle_qat_slot: QatSlotToggleCallback,
    pub on_reset_qat_slots: CustomUiDispatcher,
    pub on_toggle_classic_toolbar: ToolbarToggleCallback,
    pub on_open_features_settings: CustomUiDispatcher,
    pub on_run_setup_wizard: CustomUiDispatcher,
    pub on_set_recent_preview_size: PreviewSizeCallback,
    pub on_set_templates_preview_size: PreviewSizeCallback,
    pub on_toggle_recent_collapsed: CustomUiDispatcher,
    pub on_toggle_templates_collapsed: CustomUiDispatcher,
    pub on_close: CustomUiDispatcher,
}

/// Returns `true` only on cold blank interactive startup when Start Screen is enabled.
#[must_use]
pub const fn should_open_start_screen_on_launch(cli: &CliArgs, settings: &DesktopSettings) -> bool {
    settings.show_start_screen
        && cli.open_path.is_none()
        && cli.new_from_template.is_none()
        && cli.open_as_copy.is_none()
        && !cli.no_start_screen
        && cli.control_port.is_none()
        && !cli.headless_probe
}

fn is_symlink_path(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink())
}

fn is_path_allowed_for_start_screen(path: &Path, sandbox: &PathSandbox) -> bool {
    if is_symlink_path(path) {
        return false;
    }
    !sandbox.is_confined() || sandbox.resolve_read_path(path).is_ok()
}

/// Extracts a compact uppercase format badge (`DOCX`, `DOTX`, `ODT`, `MD`, etc.) from `path`.
#[must_use]
pub fn format_badge_for_path(path: &Path) -> String {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return "DOC".to_owned();
    };
    let upper = ext.trim().to_ascii_uppercase();
    if upper.is_empty() {
        "DOC".to_owned()
    } else if upper.len() > 6 {
        upper.chars().take(6).collect()
    } else {
        upper
    }
}

/// Shortens `path`'s parent directory for compact card display without truncating filenames.
#[must_use]
pub fn shorten_parent_path(path: &Path) -> String {
    let Some(parent) = path.parent() else {
        return String::new();
    };
    let full = parent.display().to_string();
    if full.is_empty() || full.chars().count() <= MAX_SHORT_PARENT_CHARS {
        return full;
    }
    let mut prefix: Option<String> = None;
    let mut normals: Vec<String> = Vec::new();
    for component in parent.components() {
        match component {
            Component::Prefix(p) => {
                prefix = Some(p.as_os_str().to_string_lossy().into_owned());
            }
            Component::RootDir => {
                if prefix.is_none() {
                    prefix = Some(String::from(std::path::MAIN_SEPARATOR));
                }
            }
            Component::Normal(seg) => normals.push(seg.to_string_lossy().into_owned()),
            Component::CurDir | Component::ParentDir => {}
        }
    }
    if normals.len() <= 2 {
        return full;
    }
    let sep = std::path::MAIN_SEPARATOR;
    let tail_start = normals.len().saturating_sub(2);
    let tail = normals[tail_start..].join(&sep.to_string());
    match prefix {
        Some(head) if head == sep.to_string() => format!("{head}…{sep}{tail}"),
        Some(head) => format!("{head}{sep}…{sep}{tail}"),
        None => format!("…{sep}{tail}"),
    }
}

fn matches_query_haystacks(query_lower: &str, haystacks: &[&str]) -> bool {
    query_lower.is_empty()
        || haystacks
            .iter()
            .any(|text| text.to_lowercase().contains(query_lower))
}

/// Projects sandboxed recent documents and template cards filtered case-insensitively by `query`.
#[must_use]
pub fn build_start_screen_model(
    recent_files: &[PathBuf],
    templates: &[BackstageTemplateCard],
    sandbox: &PathSandbox,
    query: &str,
) -> StartScreenModel {
    build_start_screen_model_with_pins(recent_files, &[], templates, sandbox, query)
}

/// Projects sandboxed recent documents (with pinned entries sorted first) and templates.
#[must_use]
pub fn build_start_screen_model_with_pins(
    recent_files: &[PathBuf],
    pinned_files: &[PathBuf],
    templates: &[BackstageTemplateCard],
    sandbox: &PathSandbox,
    query: &str,
) -> StartScreenModel {
    build_start_screen_model_with_previews(
        recent_files,
        pinned_files,
        &BTreeMap::new(),
        templates,
        sandbox,
        query,
    )
}

/// Projects sandboxed recent documents (with cached previews and pinned entries sorted first) and templates.
#[must_use]
pub fn build_start_screen_model_with_previews(
    recent_files: &[PathBuf],
    pinned_files: &[PathBuf],
    recent_previews: &BTreeMap<PathBuf, TemplatePreviewEntry>,
    templates: &[BackstageTemplateCard],
    sandbox: &PathSandbox,
    query: &str,
) -> StartScreenModel {
    let query_lower = query.trim().to_lowercase();
    let sandboxed_recent = filter_recent_files_for_sandbox(recent_files, sandbox);

    let mut pinned_items = Vec::new();
    let mut unpinned_items = Vec::new();
    for path in sandboxed_recent {
        if !is_path_allowed_for_start_screen(&path, sandbox) {
            continue;
        }
        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Document")
            .to_owned();
        let parent_display = shorten_parent_path(&path);
        let full_display = path.display().to_string();
        if !matches_query_haystacks(&query_lower, &[&file_name, &parent_display, &full_display]) {
            continue;
        }
        let pinned = pinned_files.iter().any(|p| p == &path);
        let preview = recent_previews.get(&path).cloned();
        let item = StartScreenRecentItem {
            format_badge: format_badge_for_path(&path),
            path,
            file_name,
            parent_display,
            pinned,
            preview,
        };
        if pinned {
            pinned_items.push(item);
        } else {
            unpinned_items.push(item);
        }
    }
    pinned_items.extend(unpinned_items);

    let mut template_items = Vec::new();
    for card in templates {
        if let Some(ref path) = card.path
            && !is_path_allowed_for_start_screen(path, sandbox)
        {
            continue;
        }
        let path_text = card
            .path
            .as_ref()
            .map_or_else(String::new, |p| p.display().to_string());
        if !matches_query_haystacks(&query_lower, &[&card.title, &card.subtitle, &path_text]) {
            continue;
        }
        template_items.push(StartScreenTemplateItem {
            title: card.title.clone(),
            subtitle: card.subtitle.clone(),
            path: card.path.clone(),
            preview: card.preview.clone(),
        });
    }

    StartScreenModel {
        recent_items: pinned_items,
        template_items,
    }
}

/// Renders the LibreOffice-style Welcome Hub (`Start Screen`).
#[must_use]
pub fn render_start_screen(props: &StartScreenProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.state.session.locale());
    let rail = render_start_screen_rail(props, cat, cx);
    let main_area = render_start_screen_main(props, cat, cx);

    h_flex()
        .id("rocx-start-screen")
        .flex_row_dir(cx)
        .flex_1()
        .w_full()
        .h_full()
        .child(rail)
        .child(main_area)
        .into_any_element()
}

struct StartRailButtonSpec {
    id: &'static str,
    icon: IconName,
    label: String,
    active: bool,
    primary: bool,
    fg: Hsla,
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
struct StartRailEntryMeta {
    id: &'static str,
    left_aligned: bool,
    left_inset_px: u8,
}

#[cfg(test)]
const fn start_rail_entry_specs() -> [StartRailEntryMeta; 9] {
    [
        StartRailEntryMeta {
            id: "start-screen-new-blank",
            left_aligned: true,
            left_inset_px: 8,
        },
        StartRailEntryMeta {
            id: "start-screen-open-doc",
            left_aligned: true,
            left_inset_px: 8,
        },
        StartRailEntryMeta {
            id: "start-screen-new-template",
            left_aligned: true,
            left_inset_px: 8,
        },
        StartRailEntryMeta {
            id: "start-screen-cat-all",
            left_aligned: true,
            left_inset_px: 8,
        },
        StartRailEntryMeta {
            id: "start-screen-cat-recent",
            left_aligned: true,
            left_inset_px: 8,
        },
        StartRailEntryMeta {
            id: "start-screen-document-library",
            left_aligned: true,
            left_inset_px: 8,
        },
        StartRailEntryMeta {
            id: "start-screen-cat-templates",
            left_aligned: true,
            left_inset_px: 8,
        },
        StartRailEntryMeta {
            id: "start-screen-open-settings",
            left_aligned: true,
            left_inset_px: 8,
        },
        StartRailEntryMeta {
            id: "start-screen-close",
            left_aligned: true,
            left_inset_px: 8,
        },
    ]
}

fn render_start_rail_button(
    spec: StartRailButtonSpec,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    Button::new(spec.id)
        .w_full()
        .small()
        .accessibility_label(spec.label.clone())
        .when_else(
            spec.primary,
            |btn| btn.primary(),
            |btn| btn.ghost().selected(spec.active).text_color(spec.fg),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .items_center()
                .justify_flex_start()
                .ps(px(8.0), cx)
                .gap_2()
                .child(lucide_15_icon(spec.icon))
                .child(
                    div()
                        .min_w_0()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .child(spec.label),
                ),
        )
        .on_click(move |_, window, cx| on_click(window, cx))
        .into_any_element()
}

fn render_start_screen_rail(props: &StartScreenProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let is_dark = should_use_dark_branding(cx);
    let vis = props.state.chrome.feature_visibility;
    let show_templates = vis.is_enabled(FeatureGroup::StylesAndTemplates);
    let selected = if !show_templates
        && props.state.chrome.start_screen.selected_category == StartScreenCategory::Templates
    {
        StartScreenCategory::All
    } else {
        props.state.chrome.start_screen.selected_category
    };
    let on_new_blank = Rc::clone(&props.on_new_blank);
    let on_open_doc = Rc::clone(&props.on_open_document);
    let on_new_tpl = Rc::clone(&props.on_new_from_template);
    let on_doc_lib = Rc::clone(&props.on_open_document_library);
    let on_settings = Rc::clone(&props.on_open_settings);
    let on_toggle_startup = Rc::clone(&props.on_toggle_show_on_startup);
    let on_close = Rc::clone(&props.on_close);
    let show_startup = props.state.settings.show_start_screen;
    let fg = props.tokens.backstage_rail_fg;

    v_flex()
        .w(px(252.0))
        .h_full()
        .p_4()
        .gap_2()
        .bg(props.tokens.backstage_rail_bg)
        .text_color(fg)
        .when_some(render_brand_logo(is_dark, 260, 104, cx), |col, logo| {
            col.child(
                div().pb_2().ps(px(8.0), cx).child(
                    img(ImageSource::Render(logo))
                        .w(px(140.0))
                        .h(px(56.0))
                        .object_fit(ObjectFit::Contain),
                ),
            )
        })
        .child(render_start_rail_button(
            StartRailButtonSpec {
                id: "start-screen-new-blank",
                icon: IconName::FilePlus,
                label: cat.translate("startScreen.newBlank"),
                active: false,
                primary: true,
                fg,
            },
            move |window, cx| on_new_blank(window, cx),
            cx,
        ))
        .child(render_start_rail_button(
            StartRailButtonSpec {
                id: "start-screen-open-doc",
                icon: IconName::FolderOpen,
                label: cat.translate("startScreen.openDocument"),
                active: false,
                primary: false,
                fg,
            },
            move |window, cx| on_open_doc(window, cx),
            cx,
        ))
        .when(show_templates, |col| {
            col.child(render_start_rail_button(
                StartRailButtonSpec {
                    id: "start-screen-new-template",
                    icon: IconName::LayoutTemplate,
                    label: cat.translate("desktop.fileNewFromTemplate"),
                    active: false,
                    primary: false,
                    fg,
                },
                move |window, cx| on_new_tpl(window, cx),
                cx,
            ))
        })
        .child(
            div()
                .h(px(1.0))
                .w_full()
                .my_1()
                .bg(cx.theme().border.opacity(0.3)),
        )
        .child(render_rail_category_button(
            "start-screen-cat-all",
            IconName::House,
            cat.translate("startScreen.allCategory"),
            StartScreenCategory::All,
            selected == StartScreenCategory::All,
            props,
            cx,
        ))
        .child(render_rail_category_button(
            "start-screen-cat-recent",
            IconName::FileText,
            cat.translate("startScreen.recentDocuments"),
            StartScreenCategory::Recent,
            selected == StartScreenCategory::Recent,
            props,
            cx,
        ))
        .child(render_start_rail_button(
            StartRailButtonSpec {
                id: "start-screen-document-library",
                icon: IconName::BookOpen,
                label: cat.translate("file.documentLibrary"),
                active: false,
                primary: false,
                fg,
            },
            move |window, cx| on_doc_lib(window, cx),
            cx,
        ))
        .when(show_templates, |col| {
            col.child(render_rail_category_button(
                "start-screen-cat-templates",
                IconName::LayoutTemplate,
                cat.translate("startScreen.templates"),
                StartScreenCategory::Templates,
                selected == StartScreenCategory::Templates,
                props,
                cx,
            ))
        })
        .child(render_start_rail_button(
            StartRailButtonSpec {
                id: "start-screen-open-settings",
                icon: IconName::Settings,
                label: cat.translate("startScreen.openSettings"),
                active: selected == StartScreenCategory::Settings,
                primary: false,
                fg,
            },
            move |window, cx| on_settings(window, cx),
            cx,
        ))
        .child(div().flex_1())
        .child(
            div()
                .p_2()
                .rounded_sm()
                .bg(cx.theme().background.opacity(0.12))
                .child(
                    Checkbox::new("start-screen-show-on-startup")
                        .checked(show_startup)
                        .label(cat.translate("startScreen.showOnStartup"))
                        .on_click(move |_, window, cx| on_toggle_startup(window, cx)),
                ),
        )
        .child(render_start_rail_button(
            StartRailButtonSpec {
                id: "start-screen-close",
                icon: IconName::X,
                label: cat.translate("common.close"),
                active: false,
                primary: false,
                fg,
            },
            move |window, cx| on_close(window, cx),
            cx,
        ))
        .into_any_element()
}

fn render_rail_category_button(
    id: &'static str,
    icon: IconName,
    label: String,
    category: StartScreenCategory,
    active: bool,
    props: &StartScreenProps<'_>,
    cx: &App,
) -> AnyElement {
    let on_select = Rc::clone(&props.on_select_category);
    render_start_rail_button(
        StartRailButtonSpec {
            id,
            icon,
            label,
            active,
            primary: false,
            fg: props.tokens.backstage_rail_fg,
        },
        move |window, cx| on_select(category, window, cx),
        cx,
    )
}

fn render_start_screen_main(props: &StartScreenProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let show_templates = props
        .state
        .chrome
        .feature_visibility
        .is_enabled(FeatureGroup::StylesAndTemplates);
    let selected = if !show_templates
        && props.state.chrome.start_screen.selected_category == StartScreenCategory::Templates
    {
        StartScreenCategory::All
    } else {
        props.state.chrome.start_screen.selected_category
    };
    let header = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_4()
        .pb_3()
        .border_b_1()
        .border_color(props.tokens.ribbon_border)
        .child(
            v_flex()
                .gap_0p5()
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::BOLD)
                        .child(cat.translate("startScreen.title")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(cat.translate("startScreen.subtitle")),
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .w(px(300.0))
                .child(lucide_15_icon(IconName::Search).text_color(cx.theme().muted_foreground))
                .child(Input::new(props.search_input).small().w_full()),
        );

    let mut content = v_flex()
        .flex_1()
        .h_full()
        .p_6()
        .gap_6()
        .overflow_y_scrollbar()
        .bg(props.tokens.backstage_panel_bg)
        .child(header);

    if let Some(ref msg) = props.state.chrome.last_status_banner {
        content = content.child(
            div()
                .px_3()
                .py_2()
                .rounded_sm()
                .border_1()
                .border_color(cx.theme().danger)
                .bg(cx.theme().danger.opacity(0.08))
                .text_xs()
                .child(msg.clone()),
        );
    }

    if selected == StartScreenCategory::Settings {
        content = content.child(render_start_screen_settings_panel(props, cat, cx));
        return content.into_any_element();
    }

    if matches!(
        selected,
        StartScreenCategory::All | StartScreenCategory::Recent
    ) {
        content = content.child(render_recent_documents_grid(props, cat, cx));
    }
    if show_templates
        && matches!(
            selected,
            StartScreenCategory::All | StartScreenCategory::Templates
        )
    {
        content = content.child(render_templates_strip(props, cat, cx));
    }

    content.into_any_element()
}

fn render_recent_documents_grid(
    props: &StartScreenProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let collapsed = props.state.settings.recent_section_collapsed;
    let mut section = v_flex().gap_3().child(
        h_flex()
            .flex_row_dir(cx)
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_2()
                    .child(render_section_collapse_button(
                        SharedString::from("start-recent-toggle"),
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
                            .child(cat.translate("startScreen.recentDocuments")),
                    ),
            )
            .child(render_preview_size_selector(
                "start-recent-preview-size",
                props.state.settings.recent_preview_size,
                cat,
                Rc::clone(&props.on_set_recent_preview_size),
                cx,
            )),
    );

    if collapsed {
        return section.into_any_element();
    }

    if props.model.recent_items.is_empty() {
        return section
            .child(
                div()
                    .p_4()
                    .rounded_sm()
                    .border_1()
                    .border_color(props.tokens.ribbon_border)
                    .bg(props.tokens.ribbon_group_bg)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("startScreen.emptyRecent")),
            )
            .into_any_element();
    }

    let mut grid = h_flex().flex_row_dir(cx).flex_wrap().gap_3();
    for (idx, item) in props.model.recent_items.iter().enumerate() {
        grid = grid.child(render_recent_document_card(idx, item, props, cat, cx));
    }
    section = section.child(grid);
    section.into_any_element()
}

fn render_recent_document_card(
    idx: usize,
    item: &StartScreenRecentItem,
    props: &StartScreenProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let open_cb = Rc::clone(&props.on_open_recent);
    let pin_cb = Rc::clone(&props.on_toggle_pin_recent);
    let remove_cb = Rc::clone(&props.on_remove_recent);
    let open_path = item.path.clone();
    let pin_path = item.path.clone();
    let remove_path = item.path.clone();
    let (pin_icon, pin_tip) = if item.pinned {
        (IconName::PinOff, cat.translate("startScreen.unpinRecent"))
    } else {
        (IconName::Pin, cat.translate("startScreen.pinRecent"))
    };

    let preview_size = props.state.settings.recent_preview_size;
    let thumb = render_card_thumbnail(
        item.preview.as_ref(),
        IconName::FileText,
        preview_size,
        props,
        cat,
        cx,
    );

    v_flex()
        .id(SharedString::from(format!("start-recent-card-{idx}")))
        .w(px(preview_size.document_card_width_px()))
        .p_3()
        .gap_2()
        .rounded_sm()
        .border_1()
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.ribbon_group_bg)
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
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(item.format_badge.clone()),
                        ),
                )
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .items_center()
                        .gap_1()
                        .child(
                            Button::new(SharedString::from(format!("start-recent-pin-{idx}")))
                                .icon(lucide_15_icon(pin_icon))
                                .xsmall()
                                .ghost()
                                .selected(item.pinned)
                                .tooltip(pin_tip)
                                .on_click(move |_, window, cx| {
                                    pin_cb(pin_path.clone(), window, cx);
                                }),
                        )
                        .child(
                            Button::new(SharedString::from(format!("start-recent-remove-{idx}")))
                                .icon(lucide_15_icon(IconName::X))
                                .xsmall()
                                .ghost()
                                .tooltip(cat.translate("startScreen.removeRecent"))
                                .on_click(move |_, window, cx| {
                                    remove_cb(remove_path.clone(), window, cx);
                                }),
                        ),
                ),
        )
        .child(
            v_flex()
                .id(SharedString::from(format!("start-recent-open-{idx}")))
                .w_full()
                .gap_1p5()
                .cursor_pointer()
                .on_click(move |_, window, cx| open_cb(open_path.clone(), window, cx))
                .child(div().w_full().flex().justify_center().child(thumb))
                .child(
                    v_flex()
                        .w_full()
                        .gap_0p5()
                        .child(
                            div()
                                .text_sm()
                                .line_height(gpui_kit::relative(1.35))
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(item.file_name.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .line_height(gpui_kit::relative(1.35))
                                .text_color(cx.theme().muted_foreground)
                                .truncate()
                                .child(item.parent_display.clone()),
                        ),
                ),
        )
        .into_any_element()
}

fn template_language_options() -> Vec<(&'static str, String)> {
    crate::profile::TEMPLATE_LANGUAGE_SUBFOLDERS
        .iter()
        .map(|&tag| {
            let label = match tag {
                "en-GB" => "English (UK)",
                "en" => "English (US)",
                _ => locale_display_name(Locale::from_bcp47(tag)),
            };
            (tag, label.to_owned())
        })
        .collect()
}

fn render_templates_strip(props: &StartScreenProps<'_>, cat: &Catalog, cx: &App) -> AnyElement {
    let collapsed = props.state.settings.templates_section_collapsed;
    let on_browse = Rc::clone(&props.on_new_from_template);
    let header = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .child(render_section_collapse_button(
                    SharedString::from("start-templates-toggle"),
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
                        .child(cat.translate("startScreen.templates")),
                )
                .when(
                    props
                        .state
                        .chrome
                        .feature_visibility
                        .is_enabled(FeatureGroup::MultiLanguage),
                    |row| {
                        let change = props.on_template_language.clone();
                        row.child(render_dropdown_selector(
                            "home-template-language",
                            &template_language_options(),
                            props.template_language,
                            162.0,
                            move |tag, window, app| change(tag, window, app),
                            cx,
                        ))
                    },
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .child(render_preview_size_selector(
                    "start-templates-preview-size",
                    props.state.settings.templates_preview_size,
                    cat,
                    Rc::clone(&props.on_set_templates_preview_size),
                    cx,
                ))
                .child(
                    Button::new("start-screen-browse-templates")
                        .icon(lucide_15_icon(IconName::FolderOpen))
                        .label(cat.translate("desktop.browse"))
                        .small()
                        .outline()
                        .on_click(move |_, window, cx| on_browse(window, cx)),
                ),
        );

    if collapsed {
        return v_flex().gap_3().child(header).into_any_element();
    }

    if props.model.template_items.is_empty() {
        return v_flex()
            .gap_3()
            .child(header)
            .child(
                div()
                    .p_4()
                    .rounded_sm()
                    .border_1()
                    .border_color(props.tokens.ribbon_border)
                    .bg(props.tokens.ribbon_group_bg)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("startScreen.emptyTemplates")),
            )
            .into_any_element();
    }

    let mut strip = h_flex().flex_row_dir(cx).flex_wrap().gap_3();
    for (idx, tpl) in props.model.template_items.iter().enumerate() {
        strip = strip.child(render_start_template_card(idx, tpl, props, cat, cx));
    }

    v_flex()
        .gap_3()
        .child(header)
        .child(strip)
        .into_any_element()
}

fn render_start_template_card(
    idx: usize,
    card: &StartScreenTemplateItem,
    props: &StartScreenProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let cb_path = Rc::clone(&props.on_new_from_template_path);
    let cb_blank = Rc::clone(&props.on_new_blank);
    let path_opt = card.path.clone();
    let preview_size = props.state.settings.templates_preview_size;
    let thumb = render_start_template_thumbnail(card.preview.as_ref(), preview_size, props, cat, cx);

    div()
        .id(SharedString::from(format!("start-tpl-card-{idx}")))
        .w(px(preview_size.template_card_width_px()))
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
            v_flex().items_center().gap_2().child(thumb).child(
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

fn render_start_template_thumbnail(
    preview: Option<&TemplatePreviewEntry>,
    size: DocumentPreviewSize,
    props: &StartScreenProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    render_card_thumbnail(preview, IconName::LayoutTemplate, size, props, cat, cx)
}

fn render_card_thumbnail(
    preview: Option<&TemplatePreviewEntry>,
    failed_icon: IconName,
    size: DocumentPreviewSize,
    props: &StartScreenProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    render_document_card_thumbnail(preview, failed_icon, size, props.tokens, cat, cx)
}

/// Renders a sized first-page preview thumbnail (`Small`/`Medium`/`Large`) with clean fallback placeholders.
#[must_use]
pub(crate) fn render_document_card_thumbnail(
    preview: Option<&TemplatePreviewEntry>,
    failed_icon: IconName,
    size: DocumentPreviewSize,
    tokens: ChromeUiTokens,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let (thumb_w_px, thumb_h_px) = size.thumbnail_dimensions_px();
    let thumb_w = px(thumb_w_px);
    let thumb_h = px(thumb_h_px);
    let border_color = tokens.ribbon_border;

    match preview {
        Some(TemplatePreviewEntry::Ready(img)) => {
            let img_arc = Arc::clone(img);
            div()
                .w(thumb_w)
                .h(thumb_h)
                .rounded_xs()
                .overflow_hidden()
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
                                Arc::clone(&img_arc),
                                0,
                                false,
                            );
                        },
                    )
                    .size_full(),
                )
                .into_any_element()
        }
        Some(TemplatePreviewEntry::Failed) => div()
            .w(thumb_w)
            .h(thumb_h)
            .rounded_xs()
            .border_1()
            .border_color(border_color)
            .bg(tokens.pane_bg)
            .flex()
            .items_center()
            .justify_center()
            .child(
                v_flex()
                    .max_w_full()
                    .min_w_0()
                    .items_center()
                    .gap_1p5()
                    .px_2()
                    .child(lucide_15_icon(failed_icon).text_color(cx.theme().muted_foreground))
                    .child(
                        div()
                            .max_w_full()
                            .text_xs()
                            .line_height(gpui_kit::relative(1.35))
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(cat.translate("print.noPreview")),
                    ),
            )
            .into_any_element(),
        None => div()
            .w(thumb_w)
            .h(thumb_h)
            .rounded_xs()
            .overflow_hidden()
            .border_1()
            .border_color(border_color)
            .bg(gpui_kit::rgb(0xFFFFFF))
            .p_3()
            .flex()
            .flex_col()
            .justify_between()
            .child(
                v_flex()
                    .w_full()
                    .gap_1p5()
                    .child(
                        div()
                            .h(px(6.0))
                            .w(gpui_kit::relative(0.65))
                            .rounded_xs()
                            .bg(border_color),
                    )
                    .child(div().h(px(4.0)).w_full().rounded_xs().bg(border_color))
                    .child(
                        div()
                            .h(px(4.0))
                            .w(gpui_kit::relative(0.80))
                            .rounded_xs()
                            .bg(border_color),
                    ),
            )
            .child(
                div().w_full().flex().justify_center().child(
                    lucide_15_icon(IconName::FileText).text_color(cx.theme().muted_foreground),
                ),
            )
            .into_any_element(),
    }
}

fn render_start_screen_settings_panel(
    props: &StartScreenProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let active_theme = props.state.session.ui_theme_preference();
    let active_chrome = props.state.chrome.chrome_mode;
    let active_locale = props.state.session.locale();
    let active_scale = props.state.session.ui_scale().sanitized();
    let on_toggle_startup = Rc::clone(&props.on_toggle_show_on_startup);
    let on_save_settings = Rc::clone(&props.on_save_settings);

    let theme_presets = ui_theme_presets(cat);
    let theme_wires: Vec<&'static str> =
        theme_presets.iter().map(|(wire, _, _, _)| *wire).collect();
    let theme_labels: Vec<String> = theme_presets
        .iter()
        .map(|(_, _, _, label)| label.clone())
        .collect();
    let selected_theme_idx = theme_presets
        .iter()
        .position(|(_, pref, _, _)| *pref == active_theme);
    let d_theme = Rc::clone(&props.on_slot);
    let theme_row = h_flex()
        .flex_row_dir(cx)
        .child(render_dropdown_index_selector(
            "start-settings-theme-dd",
            &theme_labels,
            selected_theme_idx,
            220.0,
            move |idx, window, cx| {
                if let Some(&wire) = theme_wires.get(idx) {
                    d_theme("view.theme", Some(json!(wire)), window, cx);
                }
            },
            cx,
        ));

    let chrome_opts = [
        (
            ChromeMode::ModernRibbon,
            cat.translate("desktop.chromeModeModern"),
        ),
        (
            ChromeMode::ClassicMenus,
            cat.translate("desktop.chromeModeClassic"),
        ),
    ];
    let d_chrome = Rc::clone(&props.on_slot);
    let chrome_row = render_radio_selector(
        "start-settings-chrome-radio",
        &chrome_opts,
        active_chrome,
        true,
        move |mode, window, cx| {
            let wire = match mode {
                ChromeMode::ModernRibbon => "modernRibbon",
                ChromeMode::ClassicMenus => "classicMenus",
            };
            d_chrome("view.chrome_mode", Some(json!(wire)), window, cx);
        },
        cx,
    );

    let scale_opts: Vec<(u16, String)> = [100u16, 110, 125, 150, 175, 200]
        .into_iter()
        .map(|pct| (pct, format!("{pct}%")))
        .collect();
    let active_scale_pct = (active_scale.factor() * 100.0).round() as u16;
    let d_scale = Rc::clone(&props.on_slot);
    let scale_row = h_flex().flex_row_dir(cx).child(render_dropdown_selector(
        "start-settings-scale-dd",
        &scale_opts,
        active_scale_pct,
        140.0,
        move |pct, window, cx| {
            let factor = f64::from(pct) / 100.0;
            d_scale("view.uiScale", Some(json!(factor)), window, cx);
        },
        cx,
    ));

    let locale_opts: Vec<(Locale, String)> = Locale::ALL
        .iter()
        .map(|&loc| (loc, locale_display_name(loc).to_owned()))
        .collect();
    let d_locale = Rc::clone(&props.on_slot);
    let locale_row = h_flex().flex_row_dir(cx).child(render_dropdown_selector(
        "start-settings-locale-dd",
        &locale_opts,
        active_locale,
        220.0,
        move |loc, window, cx| {
            d_locale("view.setLocale", Some(json!(loc.bcp47_tag())), window, cx);
        },
        cx,
    ));

    let qat_controls = render_settings_qat_controls(props, cat, cx);
    let classic_tb_controls = render_settings_classic_toolbar_controls(props, cat, cx);
    let on_ribbon_collapse = Rc::clone(&props.on_slot);

    let vis = props.state.chrome.feature_visibility;
    let enabled_count = vis.enabled_count().to_string();
    let total_count = crate::feature_groups::FeatureGroup::ALL.len().to_string();
    let features_summary = cat
        .format(
            "dialogs.settings.featuresEnabledCount",
            &[
                ("enabled", enabled_count.as_str()),
                ("total", total_count.as_str()),
            ],
        )
        .unwrap_or_else(|_| format!("{enabled_count} / {total_count}"));
    let on_open_features = Rc::clone(&props.on_open_features_settings);
    let on_run_wizard = Rc::clone(&props.on_run_setup_wizard);
    let features_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(features_summary),
        )
        .child(
            Button::new("start-settings-customize-features")
                .icon(lucide_15_icon(IconName::SlidersHorizontal))
                .label(cat.translate("dialogs.settings.featuresTab"))
                .xsmall()
                .outline()
                .on_click(move |_, window, cx| on_open_features(window, cx)),
        )
        .child(
            Button::new("start-settings-run-wizard")
                .icon(lucide_15_icon(IconName::Sparkles))
                .label(cat.translate("dialogs.settings.featuresRunWizard"))
                .xsmall()
                .outline()
                .on_click(move |_, window, cx| on_run_wizard(window, cx)),
        );

    v_flex()
        .p_4()
        .gap_4()
        .rounded_sm()
        .border_1()
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.ribbon_group_bg)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(cat.translate("startScreen.settingsHeading")),
                )
                .child(
                    Button::new("start-settings-back")
                        .icon(lucide_15_icon(IconName::Check))
                        .label(cat.translate("startScreen.saveSettings"))
                        .small()
                        .outline()
                        .on_click(move |_, window, cx| {
                            on_save_settings(window, cx);
                        }),
                ),
        )
        .child(
            Checkbox::new("start-settings-show-startup")
                .checked(props.state.settings.show_start_screen)
                .label(cat.translate("startScreen.showOnStartup"))
                .on_click(move |_, window, cx| on_toggle_startup(window, cx)),
        )
        .child(
            Checkbox::new("start-settings-ribbon-collapsed")
                .checked(props.state.chrome.ribbon_collapsed)
                .label(cat.translate("view.ribbonCollapsed"))
                .on_click(move |_, window, cx| {
                    on_ribbon_collapse("view.ribbonCollapsed", None, window, cx);
                }),
        )
        .child(settings_group(
            cat.translate("dialogs.settings.featuresTab"),
            features_row,
            cx,
        ))
        .child(settings_group(cat.translate("view.theme"), theme_row, cx))
        .child(settings_group(
            cat.translate("desktop.chromeModeToggle"),
            chrome_row,
            cx,
        ))
        .child(settings_group(cat.translate("qat.title"), qat_controls, cx))
        .child(settings_group(
            cat.translate("ribbon.classicToolbars"),
            classic_tb_controls,
            cx,
        ))
        .child(settings_group(cat.translate("view.uiScale"), scale_row, cx))
        .child(settings_group(
            cat.translate("desktop.interfaceLanguage"),
            locale_row,
            cx,
        ))
        .into_any_element()
}

fn render_settings_qat_controls(
    props: &StartScreenProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let vis = props.state.chrome.feature_visibility;
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (idx, &slot_id) in QAT_CUSTOMIZABLE_SLOTS.iter().enumerate() {
        if !vis.is_slot_visible(slot_id) {
            continue;
        }
        let active = props.state.chrome.qat_slots.iter().any(|s| s == slot_id);
        let label = slot_descriptor(slot_id)
            .map_or_else(|| slot_id.to_owned(), |d| cat.translate(d.label_key));
        let prefix = if active { "−" } else { "+" };
        let on_toggle = Rc::clone(&props.on_toggle_qat_slot);
        row = row.child(
            Button::new(SharedString::from(format!("start-settings-qat-{idx}")))
                .icon(lucide_15_icon(slot_icon(slot_id)))
                .label(format!("{prefix} {label}"))
                .xsmall()
                .outline()
                .selected(active)
                .on_click(move |_, window, cx| on_toggle(slot_id, window, cx)),
        );
    }
    let on_reset = Rc::clone(&props.on_reset_qat_slots);
    row.child(
        Button::new("start-settings-qat-reset")
            .icon(lucide_15_icon(IconName::RotateCcw))
            .label(cat.translate("qat.resetDefaults"))
            .xsmall()
            .ghost()
            .on_click(move |_, window, cx| on_reset(window, cx)),
    )
    .into_any_element()
}

fn render_settings_classic_toolbar_controls(
    props: &StartScreenProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let toggle_std = Rc::clone(&props.on_toggle_classic_toolbar);
    let toggle_fmt = Rc::clone(&props.on_toggle_classic_toolbar);
    let toggle_rev = Rc::clone(&props.on_toggle_classic_toolbar);
    h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_3()
        .child(
            Checkbox::new("start-settings-classic-std")
                .checked(props.state.chrome.show_classic_standard_toolbar)
                .label(cat.translate("classicMenu.toolbarStandard"))
                .on_click(move |_, window, cx| {
                    toggle_std(ClassicToolbarKind::Standard, window, cx)
                }),
        )
        .child(
            Checkbox::new("start-settings-classic-fmt")
                .checked(props.state.chrome.show_classic_formatting_toolbar)
                .label(cat.translate("classicMenu.toolbarFormatting"))
                .on_click(move |_, window, cx| {
                    toggle_fmt(ClassicToolbarKind::Formatting, window, cx)
                }),
        )
        .when(
            props
                .state
                .chrome
                .feature_visibility
                .is_enabled(FeatureGroup::Reviewing),
            |row| {
                row.child(
                    Checkbox::new("start-settings-classic-rev")
                        .checked(props.state.chrome.show_classic_reviewing_toolbar)
                        .label(cat.translate("classicToolbar.reviewing"))
                        .on_click(move |_, window, cx| {
                            toggle_rev(ClassicToolbarKind::Reviewing, window, cx)
                        }),
                )
            },
        )
        .into_any_element()
}

fn settings_group(label: String, control: impl IntoElement, cx: &App) -> AnyElement {
    v_flex()
        .gap_1p5()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(control)
        .into_any_element()
}

/// Ensures `UiThemePreference` variant import stays coupled for settings controls.
#[allow(dead_code)]
const fn _assert_theme_pref_used(_pref: UiThemePreference) {}

/// Ensures `UiScale` variant import stays coupled for settings controls.
#[allow(dead_code)]
const fn _assert_ui_scale_used(_scale: UiScale) {}

#[cfg(test)]
mod tests;
