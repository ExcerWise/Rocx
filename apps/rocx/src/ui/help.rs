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
            Self::Dialog(ActiveDialog::LibraryBatchRename | ActiveDialog::RenameWorkspace) => {
                Self::Workspace(WorkspaceHelpRegion::DocumentLibrary).route()
            }
            Self::Dialog(ActiveDialog::EditionAction) => Self::HowTo.route(),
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
        ActivePanel::EditionSidePanel => Some("edition-side-panel"),
        ActivePanel::Zotero => Some("zotero-library"),
        ActivePanel::Redaction => Some("redaction"),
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
        ActiveDialog::ExportRedactedPdf => Some("export-redacted-pdf"),
        ActiveDialog::ExportLossPrompt => Some("export-loss-prompt"),
        ActiveDialog::ColorPicker => Some("color-picker"),
        ActiveDialog::BatchExport => Some("batch-export"),
        ActiveDialog::ImportNotices => Some("import-notices"),
        ActiveDialog::FontViewer => Some("font-viewer"),
        ActiveDialog::MailMerge => Some("mail-merge"),
        ActiveDialog::OnboardingWizard => Some("onboarding-wizard"),
        ActiveDialog::UpdateCheck => Some("check-for-updates"),
        ActiveDialog::ZoteroCitation => Some("zotero-citation"),
        ActiveDialog::ZoteroPrefs => Some("zotero-prefs"),
        ActiveDialog::ZoteroUnlinkConfirm => Some("zotero-unlink"),
        ActiveDialog::EditionAction => None,
        ActiveDialog::LibraryBatchRename => None,
        ActiveDialog::RenameWorkspace => None,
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
mod tests;
