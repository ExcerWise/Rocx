//! Help site URL routing (`https://help.rocx.dev/?<LANG>`) and F1 context-sensitive help pick mode.

use std::cell::RefCell;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::h_flex;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Bounds, CursorStyle, FontWeight, InteractiveElement as _, IntoElement as _,
    MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement as _, Pixels, Point, SharedString,
    Styled as _, canvas, deferred, div, point, px,
};
use rocx_i18n::{Locale, catalog};

use crate::state::{ActiveDialog, ActivePanel};
use crate::ui::slot_widgets::lucide_15_icon;

/// Canonical base origin for the Rocx online documentation site.
pub const HELP_ORIGIN: &str = "https://help.rocx.dev";

/// Deferred overlay priority for the F1 context-sensitive help picker (above popups/tooltips).
const HELP_PICK_OVERLAY_PRIORITY: usize = 1_000;

/// Hit-testing priority for broad workspace regions (canvas, backstage, start screen, side panes).
pub const HELP_PRIORITY_REGION: u8 = 10;
/// Hit-testing priority for chrome containers (ribbon groups, toolbars, QAT, status bar, rulers, banners).
pub const HELP_PRIORITY_CONTAINER: u8 = 20;
/// Hit-testing priority for individual controls (slot buttons, ribbon tabs, classic menus).
pub const HELP_PRIORITY_CONTROL: u8 = 30;
/// Hit-testing priority for floating overlays (mini toolbar, table handles, flyouts, keytips).
pub const HELP_PRIORITY_OVERLAY: u8 = 40;

/// Workspace UI regions matching `WORKSPACE_REGION_IDS` on `help.rocx.dev`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WorkspaceHelpRegion {
    StartScreen,
    DocumentLibrary,
    FileBackstage,
    DocumentCanvas,
    Rulers,
    MiniToolbar,
    TableHandles,
    Banners,
    OutlineView,
    PrintPreview,
    SplitView,
    KeyboardKeytips,
}

impl WorkspaceHelpRegion {
    /// Returns the canonical URL slug under `/ui/workspace/<slug>/`.
    #[must_use]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::StartScreen => "start-screen",
            Self::DocumentLibrary => "document-library",
            Self::FileBackstage => "file-backstage",
            Self::DocumentCanvas => "document-canvas",
            Self::Rulers => "rulers",
            Self::MiniToolbar => "mini-toolbar",
            Self::TableHandles => "table-handles",
            Self::Banners => "banners",
            Self::OutlineView => "outline-view",
            Self::PrintPreview => "print-preview",
            Self::SplitView => "split-view",
            Self::KeyboardKeytips => "keyboard-keytips",
        }
    }
}

/// Identifies any help-linkable UI surface or control in Rocx.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HelpTarget {
    OnlineHome,
    HowTo,
    Slot(&'static str),
    RibbonTab(&'static str),
    RibbonGroup {
        tab_id: &'static str,
        group_id: &'static str,
    },
    ClassicMenu(&'static str),
    ClassicToolbar(&'static str),
    Qat,
    StatusBar,
    Panel(ActivePanel),
    Dialog(ActiveDialog),
    Workspace(WorkspaceHelpRegion),
}

impl HelpTarget {
    /// Resolves the relative route path on `help.rocx.dev`, or `None` for empty states (`None`).
    #[must_use]
    pub fn route(self) -> Option<String> {
        match self {
            Self::OnlineHome => Some("/".to_owned()),
            Self::HowTo => Some("/how-to/".to_owned()),
            Self::Slot("help.onlineHelp") => Some("/".to_owned()),
            Self::Slot("help.howTo") => Some("/how-to/".to_owned()),
            Self::Slot(slot_id) => Some(format!("/ui/control/{}/", to_help_slug(slot_id))),
            Self::RibbonTab(tab_id) => Some(format!("/ui/ribbon/{}/", to_help_slug(tab_id))),
            Self::RibbonGroup { tab_id, group_id } => Some(ribbon_group_route(tab_id, group_id)),
            Self::ClassicMenu(menu_id) => {
                Some(format!("/ui/classic/menu/{}/", to_help_slug(menu_id)))
            }
            Self::ClassicToolbar(toolbar_id) => {
                Some(format!("/ui/classic/toolbar/{}/", to_help_slug(toolbar_id)))
            }
            Self::Qat => Some("/ui/qat/".to_owned()),
            Self::StatusBar => Some("/ui/status-bar/".to_owned()),
            Self::Panel(panel) => panel_slug(panel).map(|slug| format!("/ui/pane/{slug}/")),
            Self::Dialog(dialog) => dialog_slug(dialog).map(|slug| format!("/ui/dialog/{slug}/")),
            Self::Workspace(region) => Some(format!("/ui/workspace/{}/", region.slug())),
        }
    }

    /// Resolves the full `https://help.rocx.dev/...?<LANG>` URL for `locale`.
    #[must_use]
    pub fn url(self, locale: Locale) -> Option<String> {
        self.route().map(|route| format_help_url(&route, locale))
    }
}

/// Returns the uppercase query language tag for `locale` (e.g. `EN`, `DE`, `PT-BR`).
#[must_use]
pub fn help_lang_code(locale: Locale) -> String {
    locale.bcp47_tag().to_ascii_uppercase()
}

/// Formats a canonical `https://help.rocx.dev<route>?<LANG>` URL for `locale`.
#[must_use]
pub fn format_help_url(route: &str, locale: Locale) -> String {
    let normalized = if route.starts_with('/') {
        route.to_owned()
    } else {
        format!("/{route}")
    };
    format!("{HELP_ORIGIN}{normalized}?{}", help_lang_code(locale))
}

/// Formats a canonical `https://help.rocx.dev<route>?<LANG>#<anchor>` URL for `locale`.
#[must_use]
pub fn format_help_url_with_anchor(route: &str, anchor: &str, locale: Locale) -> String {
    let base = format_help_url(route, locale);
    let clean_anchor = anchor.trim().trim_start_matches('#');
    if clean_anchor.is_empty() {
        base
    } else {
        format!("{base}#{clean_anchor}")
    }
}

/// Returns the Online Help home URL (`https://help.rocx.dev/?<LANG>`).
#[must_use]
pub fn online_help_url(locale: Locale) -> String {
    format_help_url("/", locale)
}

/// Returns the How to… section URL (`https://help.rocx.dev/how-to/?<LANG>`).
#[must_use]
pub fn how_to_help_url(locale: Locale) -> String {
    format_help_url("/how-to/", locale)
}

/// Returns the help URL for a modal dialog, or `None` for [`ActiveDialog::None`].
#[must_use]
pub fn dialog_help_url(dialog: ActiveDialog, locale: Locale) -> Option<String> {
    HelpTarget::Dialog(dialog).url(locale)
}

/// Returns the help URL for a side panel, or `None` for [`ActivePanel::None`].
#[must_use]
pub fn panel_help_url(panel: ActivePanel, locale: Locale) -> Option<String> {
    HelpTarget::Panel(panel).url(locale)
}

/// Ports `toSlug` from `help.rocx.dev` (`src/data/routes.ts`) so desktop URLs match every generated route.
#[must_use]
pub fn to_help_slug(raw: &str) -> String {
    let mut separated = String::with_capacity(raw.len() + 8);
    let mut prev_alnum_lower_or_digit = false;
    for ch in raw.chars() {
        if prev_alnum_lower_or_digit && ch.is_ascii_uppercase() {
            separated.push('-');
        }
        if matches!(ch, '.' | '_' | '/') || ch.is_whitespace() {
            separated.push('-');
            prev_alnum_lower_or_digit = false;
        } else if ch.is_ascii_alphanumeric() || ch == '-' {
            separated.push(ch.to_ascii_lowercase());
            prev_alnum_lower_or_digit = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        } else {
            prev_alnum_lower_or_digit = false;
        }
    }

    let mut collapsed = String::with_capacity(separated.len());
    let mut prev_hyphen = true;
    for ch in separated.chars() {
        if ch == '-' {
            if !prev_hyphen {
                collapsed.push('-');
            }
            prev_hyphen = true;
        } else {
            collapsed.push(ch);
            prev_hyphen = false;
        }
    }
    if collapsed.ends_with('-') {
        collapsed.pop();
    }
    collapsed
}

fn ribbon_group_route(tab_id: &str, group_id: &str) -> String {
    let tab_slug = to_help_slug(tab_id);
    let mut group_slug = to_help_slug(group_id);
    let prefix = format!("{tab_slug}-");
    if let Some(stripped) = group_slug.strip_prefix(&prefix) {
        group_slug = stripped.to_owned();
    }
    format!("/ui/ribbon/{tab_slug}/{group_slug}/")
}

#[must_use]
const fn panel_slug(panel: ActivePanel) -> Option<&'static str> {
    match panel {
        ActivePanel::None => None,
        ActivePanel::Navigation => Some("navigation"),
        ActivePanel::Styles => Some("styles"),
        ActivePanel::StyleInspector => Some("style-inspector"),
        ActivePanel::Comments => Some("comments"),
        ActivePanel::Reviewing => Some("reviewing"),
        ActivePanel::VersionHistory => Some("version-history"),
        ActivePanel::ImageSettings => Some("image-settings"),
        ActivePanel::TableSettings => Some("table-settings"),
    }
}

#[must_use]
const fn dialog_slug(dialog: ActiveDialog) -> Option<&'static str> {
    match dialog {
        ActiveDialog::None => None,
        ActiveDialog::Font => Some("font"),
        ActiveDialog::Paragraph => Some("paragraph"),
        ActiveDialog::Tabs => Some("tabs"),
        ActiveDialog::BordersAndShading => Some("borders-and-shading"),
        ActiveDialog::PageSetup => Some("page-setup"),
        ActiveDialog::TableProperties => Some("table-properties"),
        ActiveDialog::SplitCell => Some("split-cell"),
        ActiveDialog::ImageProperties => Some("image-properties"),
        ActiveDialog::ImageCrop => Some("image-crop"),
        ActiveDialog::ImageResize => Some("image-resize"),
        ActiveDialog::Hyperlink => Some("hyperlink"),
        ActiveDialog::Bookmark => Some("bookmark"),
        ActiveDialog::Equation => Some("equation"),
        ActiveDialog::Watermark => Some("watermark"),
        ActiveDialog::FindReplace { .. } => Some("find-replace"),
        ActiveDialog::WordCount => Some("word-count"),
        ActiveDialog::NewStyle => Some("new-style"),
        ActiveDialog::ModifyStyle => Some("modify-style"),
        ActiveDialog::ManageStyles => Some("manage-styles"),
        ActiveDialog::TableStyle => Some("table-style"),
        ActiveDialog::Spelling => Some("spelling"),
        ActiveDialog::Compliance => Some("compliance"),
        ActiveDialog::ComplianceCorrect => Some("compliance-correct"),
        ActiveDialog::Language => Some("language"),
        ActiveDialog::LanguagesOverview => Some("languages-overview"),
        ActiveDialog::Print => Some("print"),
        ActiveDialog::About => Some("about"),
        ActiveDialog::RecoveryPrompt => Some("recovery-prompt"),
        ActiveDialog::UnsavedChangesPrompt => Some("unsaved-changes-prompt"),
        ActiveDialog::CompareDocuments => Some("compare-documents"),
        ActiveDialog::SaveNamedVersion => Some("save-named-version"),
        ActiveDialog::MarkdownSaveLossPrompt => Some("markdown-save-loss-prompt"),
        ActiveDialog::OdtSaveLossPrompt => Some("odt-save-loss-prompt"),
        ActiveDialog::PasteSpecial => Some("paste-special"),
        ActiveDialog::PageBorders => Some("page-borders"),
        ActiveDialog::ProtectDocument => Some("protect-document"),
        ActiveDialog::Settings => Some("settings"),
        ActiveDialog::InsertSymbol => Some("insert-symbol"),
        ActiveDialog::GoTo => Some("go-to"),
        ActiveDialog::DocumentProperties => Some("document-properties"),
        ActiveDialog::InsertTable => Some("insert-table"),
        ActiveDialog::DropCap => Some("drop-cap"),
        ActiveDialog::LineNumbers => Some("line-numbers"),
        ActiveDialog::TableFormula => Some("table-formula"),
        ActiveDialog::TableSort => Some("table-sort"),
        ActiveDialog::ConvertTextTable { .. } => Some("convert-text-table"),
        ActiveDialog::MultilevelList => Some("multilevel-list"),
        ActiveDialog::Caption => Some("caption"),
        ActiveDialog::TableOfFigures => Some("table-of-figures"),
        ActiveDialog::CrossReference => Some("cross-reference"),
        ActiveDialog::MarkIndexEntry => Some("mark-index-entry"),
        ActiveDialog::InsertIndex => Some("insert-index"),
        ActiveDialog::ManageSources => Some("manage-sources"),
        ActiveDialog::InsertCitation => Some("insert-citation"),
        ActiveDialog::MasterDocument
        | ActiveDialog::MultiOpenPrompt
        | ActiveDialog::MasterApplyTemplate => Some("master-document"),
        ActiveDialog::ConvertToMasterPrompt | ActiveDialog::ConvertToMasterDocument => {
            Some("convert-to-master-document")
        }
        ActiveDialog::MarkTocEntry => Some("mark-toc-entry"),
        ActiveDialog::CompressImage => Some("compress-image"),
        ActiveDialog::InsertShape => Some("insert-shape"),
        ActiveDialog::ShapeProperties => Some("shape-properties"),
        ActiveDialog::ShapeResize => Some("shape-resize"),
        ActiveDialog::SmartArt => Some("smart-art"),
        ActiveDialog::InsertBarcode => Some("insert-barcode"),
        ActiveDialog::InsertMediaOle => Some("insert-media-ole"),
        ActiveDialog::ContentControl => Some("content-control"),
        ActiveDialog::Thesaurus => Some("thesaurus"),
        ActiveDialog::Hyphenation => Some("hyphenation"),
        ActiveDialog::MergeDocuments => Some("merge-documents"),
        ActiveDialog::PrivacyInspector => Some("privacy-inspector"),
        ActiveDialog::Redaction => Some("redaction"),
        ActiveDialog::ExportLossPrompt => Some("export-loss-prompt"),
        ActiveDialog::ColorPicker => Some("color-picker"),
        ActiveDialog::BatchExport => Some("batch-export"),
        ActiveDialog::ImportNotices => Some("import-notices"),
        ActiveDialog::FontViewer => Some("font-viewer"),
        ActiveDialog::MailMerge => Some("mail-merge"),
        ActiveDialog::OnboardingWizard => Some("onboarding-wizard"),
        ActiveDialog::UpdateCheck => Some("check-for-updates"),
        ActiveDialog::EditionAction => None,
    }
}

/// Recorded bounding box for an interactive UI element during F1 help pick mode.
#[derive(Debug, Clone, PartialEq)]
pub struct HelpHitEntry {
    pub bounds: Bounds<Pixels>,
    pub target: HelpTarget,
    pub priority: u8,
    pub label: SharedString,
}

/// Per-frame bounds registry populated only while F1 help pick mode is active.
#[derive(Clone, Default)]
pub struct HelpHitRegistry {
    entries: Rc<RefCell<Vec<HelpHitEntry>>>,
}

impl HelpHitRegistry {
    /// Clears all recorded bounds at the beginning of a render pass.
    pub fn clear(&self) {
        if let Ok(mut entries) = self.entries.try_borrow_mut() {
            entries.clear();
        }
    }

    /// Records a painted UI element's bounds for F1 hit testing, ignoring degenerate boxes.
    pub fn record(
        &self,
        bounds: Bounds<Pixels>,
        target: HelpTarget,
        priority: u8,
        label: SharedString,
    ) {
        if f32::from(bounds.size.width) <= 0.0 || f32::from(bounds.size.height) <= 0.0 {
            return;
        }
        if let Ok(mut entries) = self.entries.try_borrow_mut() {
            entries.push(HelpHitEntry {
                bounds,
                target,
                priority,
                label,
            });
        }
    }

    /// Returns the highest-priority, smallest-area UI element containing `pos`.
    #[must_use]
    pub fn hit_test(&self, pos: Point<Pixels>) -> Option<HelpHitEntry> {
        let entries = self.entries.try_borrow().ok()?;
        let mut best: Option<(&HelpHitEntry, f32)> = None;
        for entry in entries.iter() {
            if !entry.bounds.contains(&pos) {
                continue;
            }
            let area = f32::from(entry.bounds.size.width) * f32::from(entry.bounds.size.height);
            let is_better = match best {
                None => true,
                Some((cur, cur_area)) => {
                    entry.priority > cur.priority
                        || (entry.priority == cur.priority && area <= cur_area)
                }
            };
            if is_better {
                best = Some((entry, area));
            }
        }
        best.map(|(entry, _)| entry.clone())
    }
}

/// Wraps `el` with an invisible bounds-recording overlay only when `registry` is `Some`.
#[must_use]
pub fn wrap_help_target(
    el: AnyElement,
    registry: Option<&HelpHitRegistry>,
    target: HelpTarget,
    priority: u8,
    label: impl Into<SharedString>,
) -> AnyElement {
    let Some(reg) = registry else {
        return el;
    };
    let reg = reg.clone();
    let label = label.into();
    div()
        .relative()
        .child(el)
        .child(
            canvas(
                move |bounds, _, _| reg.record(bounds, target, priority, label.clone()),
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
            .size_full(),
        )
        .into_any_element()
}

/// Wraps a `flex_1` workspace region with bounds recording without altering flex sizing.
#[must_use]
pub fn wrap_help_flex_region(
    el: AnyElement,
    registry: Option<&HelpHitRegistry>,
    target: HelpTarget,
    priority: u8,
    label: impl Into<SharedString>,
) -> AnyElement {
    let Some(reg) = registry else {
        return el;
    };
    let reg = reg.clone();
    let label = label.into();
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_h(px(0.0))
        .min_w_0()
        .child(el)
        .child(
            canvas(
                move |bounds, _, _| reg.record(bounds, target, priority, label.clone()),
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0()
            .size_full(),
        )
        .into_any_element()
}

/// Result of clicking while F1 help pick mode is active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelpPickClickOutcome {
    OpenUrl(String),
    Cancelled,
}

/// State machine for F1 "What's This?" interactive help picking.
#[derive(Debug, Clone, Default)]
pub struct HelpPickState {
    pub active: bool,
    pub pointer_pos: Option<Point<Pixels>>,
    pub hovered: Option<HelpHitEntry>,
}

impl HelpPickState {
    /// Activates help pick mode with an initial pointer position.
    pub fn enter(&mut self, pointer: Point<Pixels>) {
        self.active = true;
        self.pointer_pos = Some(pointer);
        self.hovered = None;
    }

    /// Cancels help pick mode, returning `true` if it was previously active.
    pub fn cancel(&mut self) -> bool {
        if !self.active && self.hovered.is_none() && self.pointer_pos.is_none() {
            return false;
        }
        self.active = false;
        self.pointer_pos = None;
        self.hovered = None;
        true
    }

    /// Updates pointer coordinates and hovered target during mouse movement.
    pub fn update_pointer(&mut self, pos: Point<Pixels>, registry: &HelpHitRegistry) {
        if !self.active {
            return;
        }
        self.pointer_pos = Some(pos);
        self.hovered = registry.hit_test(pos);
    }

    /// Resolves a mouse-down event, always exiting pick mode afterwards.
    #[must_use]
    pub fn handle_mouse_down(
        &mut self,
        button: MouseButton,
        pos: Point<Pixels>,
        registry: &HelpHitRegistry,
        locale: Locale,
    ) -> HelpPickClickOutcome {
        let hit = if button == MouseButton::Left {
            registry
                .hit_test(pos)
                .and_then(|entry| entry.target.url(locale))
        } else {
            None
        };
        self.cancel();
        match hit {
            Some(url) => HelpPickClickOutcome::OpenUrl(url),
            None => HelpPickClickOutcome::Cancelled,
        }
    }
}

/// Pointer-move callback invoked while F1 help pick mode is active.
pub type HelpPickMoveCallback = Rc<dyn Fn(Point<Pixels>, &mut App)>;

/// Mouse-down callback invoked while F1 help pick mode is active.
pub type HelpPickDownCallback = Rc<dyn Fn(MouseButton, Point<Pixels>, &mut App)>;

/// Callbacks and context needed to render the full-window F1 help pick overlay.
pub struct HelpPickOverlayProps<'a> {
    pub state: &'a HelpPickState,
    pub locale: Locale,
    pub viewport_size: gpui_kit::Size<Pixels>,
    pub on_mouse_move: HelpPickMoveCallback,
    pub on_mouse_down: HelpPickDownCallback,
}

/// Renders the deferred F1 help-picking overlay (`CursorStyle::Arrow` + floating `?` pointer badge).
#[must_use]
pub fn render_help_pick_overlay(props: &HelpPickOverlayProps<'_>, cx: &App) -> AnyElement {
    let cat = catalog(props.locale);
    let hint_text = cat.translate("help.pickModeHint");
    let on_move = Rc::clone(&props.on_mouse_move);
    let on_down = Rc::clone(&props.on_mouse_down);

    let mut overlay = div()
        .id("help-pick-overlay")
        .absolute()
        .inset_0()
        .size_full()
        .occlude()
        .cursor(CursorStyle::Arrow)
        .on_mouse_move(move |ev: &MouseMoveEvent, _win, app| {
            on_move(ev.position, app);
        })
        .on_any_mouse_down(move |ev: &MouseDownEvent, win, app| {
            win.prevent_default();
            app.stop_propagation();
            on_down(ev.button, ev.position, app);
        });

    if let Some(ref hovered) = props.state.hovered {
        let b = hovered.bounds;
        overlay = overlay.child(
            div()
                .absolute()
                .left(b.origin.x)
                .top(b.origin.y)
                .w(b.size.width)
                .h(b.size.height)
                .rounded_xs()
                .border_2()
                .border_color(cx.theme().primary)
                .bg(cx.theme().primary.opacity(0.08)),
        );
    }

    overlay = overlay.child(
        div()
            .absolute()
            .top(px(8.0))
            .left(px(0.0))
            .right(px(0.0))
            .flex()
            .justify_center()
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_1p5()
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().primary)
                    .bg(cx.theme().popover)
                    .shadow_md()
                    .child(lucide_15_icon(IconName::CircleQuestionMark))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(cx.theme().popover_foreground)
                            .child(hint_text),
                    ),
            ),
    );

    if let Some(pos) = props.state.pointer_pos {
        let badge =
            render_help_pointer_badge(pos, props.state.hovered.as_ref(), props.viewport_size, cx);
        overlay = overlay.child(badge);
    }

    deferred(overlay)
        .with_priority(HELP_PICK_OVERLAY_PRIORITY)
        .into_any_element()
}

fn render_help_pointer_badge(
    pos: Point<Pixels>,
    hovered: Option<&HelpHitEntry>,
    viewport_size: gpui_kit::Size<Pixels>,
    cx: &App,
) -> AnyElement {
    let max_x = (f32::from(viewport_size.width) - 180.0).max(0.0);
    let max_y = (f32::from(viewport_size.height) - 36.0).max(0.0);
    let badge_pos = point(
        px((f32::from(pos.x) + 14.0).clamp(0.0, max_x)),
        px((f32::from(pos.y) + 14.0).clamp(0.0, max_y)),
    );
    let label = hovered
        .map(|entry| entry.label.clone())
        .filter(|lbl| !lbl.is_empty());

    h_flex()
        .absolute()
        .left(badge_pos.x)
        .top(badge_pos.y)
        .flex_row_dir(cx)
        .items_center()
        .gap_1()
        .px_1p5()
        .py_0p5()
        .rounded_full()
        .border_1()
        .border_color(cx.theme().primary)
        .bg(cx.theme().primary)
        .text_color(cx.theme().primary_foreground)
        .shadow_md()
        .child(lucide_15_icon(IconName::CircleQuestionMark))
        .when_some(label, |row, lbl| {
            row.child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .max_w(px(200.0))
                    .truncate()
                    .child(lbl),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, MouseButton, point, px, size};
    use rocx_i18n::Locale;

    use crate::state::{ActiveDialog, ActivePanel};

    use super::{
        HELP_PRIORITY_CONTAINER, HELP_PRIORITY_CONTROL, HelpHitRegistry, HelpPickClickOutcome,
        HelpPickState, HelpTarget, WorkspaceHelpRegion, dialog_help_url,
        format_help_url_with_anchor, help_lang_code, how_to_help_url, online_help_url,
        panel_help_url, to_help_slug,
    };

    #[test]
    fn to_help_slug_matches_site_route_generator() {
        assert_eq!(to_help_slug("text.bold"), "text-bold");
        assert_eq!(to_help_slug("BordersAndShading"), "borders-and-shading");
        assert_eq!(to_help_slug("StyleInspector"), "style-inspector");
        assert_eq!(to_help_slug("review.track_changes"), "review-track-changes");
        assert_eq!(to_help_slug("pt-BR / test!"), "pt-br-test");
        assert_eq!(to_help_slug("FindReplace"), "find-replace");
    }

    #[test]
    fn help_lang_code_and_urls_cover_all_15_locales() {
        assert_eq!(online_help_url(Locale::En), "https://help.rocx.dev/?EN");
        assert_eq!(
            how_to_help_url(Locale::En),
            "https://help.rocx.dev/how-to/?EN"
        );
        assert_eq!(
            how_to_help_url(Locale::Ko),
            "https://help.rocx.dev/how-to/?KO"
        );
        assert_eq!(
            online_help_url(Locale::PtBr),
            "https://help.rocx.dev/?PT-BR"
        );
        assert_eq!(
            how_to_help_url(Locale::ZhCn),
            "https://help.rocx.dev/how-to/?ZH-CN"
        );
        for locale in Locale::ALL {
            let code = help_lang_code(locale);
            assert!(!code.is_empty());
            assert_eq!(code, code.to_ascii_uppercase());
            assert_eq!(
                online_help_url(locale),
                format!("https://help.rocx.dev/?{code}")
            );
            assert_eq!(
                how_to_help_url(locale),
                format!("https://help.rocx.dev/how-to/?{code}")
            );
        }
    }

    #[test]
    fn all_dialogs_and_panels_resolve_expected_help_urls() {
        assert_eq!(dialog_help_url(ActiveDialog::None, Locale::En), None);
        assert_eq!(panel_help_url(ActivePanel::None, Locale::En), None);

        let all_dialogs: &[ActiveDialog] = &[
            ActiveDialog::Font,
            ActiveDialog::Paragraph,
            ActiveDialog::Tabs,
            ActiveDialog::BordersAndShading,
            ActiveDialog::PageSetup,
            ActiveDialog::TableProperties,
            ActiveDialog::SplitCell,
            ActiveDialog::ImageProperties,
            ActiveDialog::ImageCrop,
            ActiveDialog::ImageResize,
            ActiveDialog::Hyperlink,
            ActiveDialog::Bookmark,
            ActiveDialog::Equation,
            ActiveDialog::Watermark,
            ActiveDialog::FindReplace { replace: false },
            ActiveDialog::FindReplace { replace: true },
            ActiveDialog::WordCount,
            ActiveDialog::NewStyle,
            ActiveDialog::ModifyStyle,
            ActiveDialog::ManageStyles,
            ActiveDialog::TableStyle,
            ActiveDialog::Spelling,
            ActiveDialog::Compliance,
            ActiveDialog::ComplianceCorrect,
            ActiveDialog::Language,
            ActiveDialog::LanguagesOverview,
            ActiveDialog::Print,
            ActiveDialog::About,
            ActiveDialog::RecoveryPrompt,
            ActiveDialog::UnsavedChangesPrompt,
            ActiveDialog::CompareDocuments,
            ActiveDialog::SaveNamedVersion,
            ActiveDialog::MarkdownSaveLossPrompt,
            ActiveDialog::OdtSaveLossPrompt,
            ActiveDialog::PasteSpecial,
            ActiveDialog::PageBorders,
            ActiveDialog::ProtectDocument,
            ActiveDialog::Settings,
            ActiveDialog::InsertSymbol,
            ActiveDialog::GoTo,
            ActiveDialog::DocumentProperties,
            ActiveDialog::InsertTable,
            ActiveDialog::DropCap,
            ActiveDialog::LineNumbers,
            ActiveDialog::TableFormula,
            ActiveDialog::TableSort,
            ActiveDialog::ConvertTextTable {
                table_to_text: false,
            },
            ActiveDialog::ConvertTextTable {
                table_to_text: true,
            },
            ActiveDialog::MultilevelList,
            ActiveDialog::Caption,
            ActiveDialog::TableOfFigures,
            ActiveDialog::CrossReference,
            ActiveDialog::MarkIndexEntry,
            ActiveDialog::InsertIndex,
            ActiveDialog::ManageSources,
            ActiveDialog::InsertCitation,
            ActiveDialog::MasterDocument,
            ActiveDialog::MultiOpenPrompt,
            ActiveDialog::MasterApplyTemplate,
            ActiveDialog::ConvertToMasterPrompt,
            ActiveDialog::ConvertToMasterDocument,
            ActiveDialog::MarkTocEntry,
            ActiveDialog::CompressImage,
            ActiveDialog::InsertShape,
            ActiveDialog::ShapeProperties,
            ActiveDialog::ShapeResize,
            ActiveDialog::SmartArt,
            ActiveDialog::InsertBarcode,
            ActiveDialog::InsertMediaOle,
            ActiveDialog::ContentControl,
            ActiveDialog::Thesaurus,
            ActiveDialog::Hyphenation,
            ActiveDialog::MergeDocuments,
            ActiveDialog::PrivacyInspector,
            ActiveDialog::Redaction,
            ActiveDialog::ExportLossPrompt,
            ActiveDialog::ColorPicker,
            ActiveDialog::BatchExport,
            ActiveDialog::ImportNotices,
            ActiveDialog::FontViewer,
            ActiveDialog::MailMerge,
        ];
        for &dlg in all_dialogs {
            let url = dialog_help_url(dlg, Locale::De)
                .unwrap_or_else(|| panic!("missing help URL for {dlg:?}"));
            assert!(url.starts_with("https://help.rocx.dev/ui/dialog/"));
            assert!(url.ends_with("/?DE"));
        }

        let all_panels: &[ActivePanel] = &[
            ActivePanel::Navigation,
            ActivePanel::Styles,
            ActivePanel::StyleInspector,
            ActivePanel::Comments,
            ActivePanel::Reviewing,
            ActivePanel::VersionHistory,
            ActivePanel::ImageSettings,
            ActivePanel::TableSettings,
        ];
        for &panel in all_panels {
            let url = panel_help_url(panel, Locale::Fr)
                .unwrap_or_else(|| panic!("missing help URL for {panel:?}"));
            assert!(url.starts_with("https://help.rocx.dev/ui/pane/"));
            assert!(url.ends_with("/?FR"));
        }
    }

    #[test]
    fn ribbon_classic_workspace_and_slot_routes_match_site_manifest() {
        assert_eq!(
            HelpTarget::RibbonTab("home").url(Locale::En).as_deref(),
            Some("https://help.rocx.dev/ui/ribbon/home/?EN")
        );
        assert_eq!(
            HelpTarget::RibbonGroup {
                tab_id: "home",
                group_id: "home.font",
            }
            .url(Locale::En)
            .as_deref(),
            Some("https://help.rocx.dev/ui/ribbon/home/font/?EN")
        );
        assert_eq!(
            HelpTarget::RibbonGroup {
                tab_id: "insert",
                group_id: "insert.headerFooter",
            }
            .url(Locale::En)
            .as_deref(),
            Some("https://help.rocx.dev/ui/ribbon/insert/header-footer/?EN")
        );
        assert_eq!(
            HelpTarget::ClassicMenu("help").url(Locale::En).as_deref(),
            Some("https://help.rocx.dev/ui/classic/menu/help/?EN")
        );
        assert_eq!(
            HelpTarget::ClassicToolbar("standard")
                .url(Locale::En)
                .as_deref(),
            Some("https://help.rocx.dev/ui/classic/toolbar/standard/?EN")
        );
        assert_eq!(
            HelpTarget::Qat.url(Locale::En).as_deref(),
            Some("https://help.rocx.dev/ui/qat/?EN")
        );
        assert_eq!(
            HelpTarget::StatusBar.url(Locale::En).as_deref(),
            Some("https://help.rocx.dev/ui/status-bar/?EN")
        );
        assert_eq!(
            HelpTarget::Slot("help.onlineHelp")
                .url(Locale::En)
                .as_deref(),
            Some("https://help.rocx.dev/?EN")
        );
        assert_eq!(
            HelpTarget::Slot("help.howTo").url(Locale::En).as_deref(),
            Some("https://help.rocx.dev/how-to/?EN")
        );
        assert_eq!(
            HelpTarget::Slot("text.bold").url(Locale::En).as_deref(),
            Some("https://help.rocx.dev/ui/control/text-bold/?EN")
        );

        for region in [
            WorkspaceHelpRegion::StartScreen,
            WorkspaceHelpRegion::DocumentLibrary,
            WorkspaceHelpRegion::FileBackstage,
            WorkspaceHelpRegion::DocumentCanvas,
            WorkspaceHelpRegion::Rulers,
            WorkspaceHelpRegion::MiniToolbar,
            WorkspaceHelpRegion::TableHandles,
            WorkspaceHelpRegion::Banners,
            WorkspaceHelpRegion::OutlineView,
            WorkspaceHelpRegion::PrintPreview,
            WorkspaceHelpRegion::SplitView,
            WorkspaceHelpRegion::KeyboardKeytips,
        ] {
            let url = HelpTarget::Workspace(region).url(Locale::En).unwrap();
            assert_eq!(
                url,
                format!("https://help.rocx.dev/ui/workspace/{}/?EN", region.slug())
            );
        }
    }

    #[test]
    fn hit_registry_prefers_higher_priority_and_smaller_nested_bounds() {
        let reg = HelpHitRegistry::default();
        // Zero-sized bounds are ignored.
        reg.record(
            Bounds::new(point(px(0.0), px(0.0)), size(px(0.0), px(20.0))),
            HelpTarget::OnlineHome,
            HELP_PRIORITY_CONTROL,
            "zero".into(),
        );
        assert!(reg.hit_test(point(px(0.0), px(0.0))).is_none());

        reg.record(
            Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(120.0))),
            HelpTarget::RibbonGroup {
                tab_id: "home",
                group_id: "home.font",
            },
            HELP_PRIORITY_CONTAINER,
            "Font".into(),
        );
        reg.record(
            Bounds::new(point(px(20.0), px(20.0)), size(px(32.0), px(32.0))),
            HelpTarget::Slot("text.bold"),
            HELP_PRIORITY_CONTROL,
            "Bold".into(),
        );
        reg.record(
            Bounds::new(point(px(20.0), px(20.0)), size(px(16.0), px(16.0))),
            HelpTarget::Slot("text.italic"),
            HELP_PRIORITY_CONTROL,
            "Italic".into(),
        );

        let inside_inner = reg.hit_test(point(px(24.0), px(24.0))).unwrap();
        assert_eq!(inside_inner.target, HelpTarget::Slot("text.italic"));

        let inside_group_only = reg.hit_test(point(px(200.0), px(40.0))).unwrap();
        assert_eq!(
            inside_group_only.target,
            HelpTarget::RibbonGroup {
                tab_id: "home",
                group_id: "home.font",
            }
        );

        assert!(reg.hit_test(point(px(900.0), px(40.0))).is_none());

        reg.clear();
        assert!(reg.hit_test(point(px(24.0), px(24.0))).is_none());
    }

    #[test]
    fn help_pick_state_transitions_handle_hover_hit_miss_right_click_and_escape() {
        let reg = HelpHitRegistry::default();
        reg.record(
            Bounds::new(point(px(10.0), px(10.0)), size(px(40.0), px(24.0))),
            HelpTarget::Slot("text.bold"),
            HELP_PRIORITY_CONTROL,
            "Bold".into(),
        );

        let mut pick = HelpPickState::default();
        assert!(!pick.cancel());

        pick.enter(point(px(0.0), px(0.0)));
        assert!(pick.active);
        assert!(pick.hovered.is_none());

        pick.update_pointer(point(px(20.0), px(20.0)), &reg);
        assert_eq!(
            pick.hovered.as_ref().map(|h| h.target),
            Some(HelpTarget::Slot("text.bold"))
        );

        // Left click on target opens URL and exits pick mode.
        let outcome = pick.handle_mouse_down(
            MouseButton::Left,
            point(px(20.0), px(20.0)),
            &reg,
            Locale::En,
        );
        assert_eq!(
            outcome,
            HelpPickClickOutcome::OpenUrl(
                "https://help.rocx.dev/ui/control/text-bold/?EN".to_owned()
            )
        );
        assert!(!pick.active);

        // Right click on target cancels pick mode without opening a URL.
        pick.enter(point(px(20.0), px(20.0)));
        let right_outcome = pick.handle_mouse_down(
            MouseButton::Right,
            point(px(20.0), px(20.0)),
            &reg,
            Locale::En,
        );
        assert_eq!(right_outcome, HelpPickClickOutcome::Cancelled);
        assert!(!pick.active);

        // Left click outside any registered element cancels pick mode.
        pick.enter(point(px(500.0), px(500.0)));
        let miss_outcome = pick.handle_mouse_down(
            MouseButton::Left,
            point(px(500.0), px(500.0)),
            &reg,
            Locale::En,
        );
        assert_eq!(miss_outcome, HelpPickClickOutcome::Cancelled);
        assert!(!pick.active);

        // Escape cancellation returns true once, false when already inactive.
        pick.enter(point(px(0.0), px(0.0)));
        assert!(pick.cancel());
        assert!(!pick.cancel());
    }

    #[test]
    fn format_help_url_with_anchor_puts_query_before_fragment() {
        assert_eq!(
            format_help_url_with_anchor(
                "/how-to/regular-expressions/",
                "greedy-quantifiers",
                Locale::En
            ),
            "https://help.rocx.dev/how-to/regular-expressions/?EN#greedy-quantifiers"
        );
        assert_eq!(
            format_help_url_with_anchor("how-to/regular-expressions/", "#anchors", Locale::PtBr),
            "https://help.rocx.dev/how-to/regular-expressions/?PT-BR#anchors"
        );
        assert_eq!(
            format_help_url_with_anchor("/how-to/regular-expressions/", "", Locale::De),
            "https://help.rocx.dev/how-to/regular-expressions/?DE"
        );
    }
}
