//! Floating non-modal Regular Expression Quick Reference window and syntax catalog.

use std::collections::BTreeSet;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, FocusHandle,
    Focusable, FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _,
    Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    TitlebarOptions, WeakEntity, Window, WindowBounds, WindowKind, WindowOptions, div, point, px,
    relative, size,
};
use rocx_i18n::{Catalog, Locale, catalog};

use crate::ui::AppWorkspaceView;
use crate::ui::help::format_help_url_with_anchor;
use crate::ui::slot_widgets::lucide_15_icon;

/// Help-site route for the Rocx Regular Expressions documentation page.
pub const REGEX_HELP_ROUTE: &str = "/how-to/regular-expressions/";
/// Default width of the floating Regex Quick Reference window in logical pixels.
pub const REGEX_HELP_WINDOW_WIDTH_PX: f32 = 420.0;
/// Default height of the floating Regex Quick Reference window in logical pixels.
pub const REGEX_HELP_WINDOW_HEIGHT_PX: f32 = 680.0;
/// Reserved right scrollbar gutter inside the scrollable table viewport so scrollbars never cover text.
pub const REGEX_HELP_SCROLLBAR_GUTTER_PX: f32 = 16.0;

/// Caller context that opened the Regex Quick Reference window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RegexHelpContext {
    #[default]
    FindReplace,
    QuickFind,
    FormValidation,
}

/// One syntax entry inside a collapsible section of the Regex Quick Reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegexHelpRow {
    pub syntax: &'static str,
    pub syntax_key: Option<&'static str>,
    pub description_key: &'static str,
    pub test_compile_pattern: Option<&'static str>,
}

/// One collapsible accordion section in the Regex Quick Reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegexHelpSection {
    pub id: &'static str,
    pub heading_key: &'static str,
    pub help_anchor: &'static str,
    pub rows: &'static [RegexHelpRow],
}

const SINGLE_CHARACTER_ROWS: &[RegexHelpRow] = &[
    RegexHelpRow {
        syntax: "[set]",
        syntax_key: None,
        description_key: "regexHelp.row.charInSet",
        test_compile_pattern: Some("[abc]"),
    },
    RegexHelpRow {
        syntax: "[^set]",
        syntax_key: None,
        description_key: "regexHelp.row.charNotInSet",
        test_compile_pattern: Some("[^abc]"),
    },
    RegexHelpRow {
        syntax: "[a-z]",
        syntax_key: None,
        description_key: "regexHelp.row.charInRange",
        test_compile_pattern: Some("[a-z]"),
    },
    RegexHelpRow {
        syntax: "[^a-z]",
        syntax_key: None,
        description_key: "regexHelp.row.charNotInRange",
        test_compile_pattern: Some("[^a-z]"),
    },
    RegexHelpRow {
        syntax: ".",
        syntax_key: None,
        description_key: "regexHelp.row.anyChar",
        test_compile_pattern: Some("a.b"),
    },
    RegexHelpRow {
        syntax: r"\char",
        syntax_key: None,
        description_key: "regexHelp.row.escapedChar",
        test_compile_pattern: Some(r"\."),
    },
];

const CONTROL_CHARACTER_ROWS: &[RegexHelpRow] = &[
    RegexHelpRow {
        syntax: r"\t",
        syntax_key: None,
        description_key: "regexHelp.row.tab",
        test_compile_pattern: Some(r"\t"),
    },
    RegexHelpRow {
        syntax: r"\n",
        syntax_key: None,
        description_key: "regexHelp.row.newline",
        test_compile_pattern: Some(r"\n"),
    },
    RegexHelpRow {
        syntax: r"\r",
        syntax_key: None,
        description_key: "regexHelp.row.cr",
        test_compile_pattern: Some(r"\r"),
    },
    RegexHelpRow {
        syntax: r"\xNN",
        syntax_key: None,
        description_key: "regexHelp.row.hexByte",
        test_compile_pattern: Some(r"\x20"),
    },
    RegexHelpRow {
        syntax: r"\u{H...}",
        syntax_key: None,
        description_key: "regexHelp.row.unicodeHex",
        test_compile_pattern: Some(r"\u{00A0}"),
    },
];

const CHARACTER_CLASS_ROWS: &[RegexHelpRow] = &[
    RegexHelpRow {
        syntax: r"\w",
        syntax_key: None,
        description_key: "regexHelp.row.word",
        test_compile_pattern: Some(r"\w"),
    },
    RegexHelpRow {
        syntax: r"\W",
        syntax_key: None,
        description_key: "regexHelp.row.nonWord",
        test_compile_pattern: Some(r"\W"),
    },
    RegexHelpRow {
        syntax: r"\d",
        syntax_key: None,
        description_key: "regexHelp.row.digit",
        test_compile_pattern: Some(r"\d"),
    },
    RegexHelpRow {
        syntax: r"\D",
        syntax_key: None,
        description_key: "regexHelp.row.nonDigit",
        test_compile_pattern: Some(r"\D"),
    },
    RegexHelpRow {
        syntax: r"\s",
        syntax_key: None,
        description_key: "regexHelp.row.space",
        test_compile_pattern: Some(r"\s"),
    },
    RegexHelpRow {
        syntax: r"\S",
        syntax_key: None,
        description_key: "regexHelp.row.nonSpace",
        test_compile_pattern: Some(r"\S"),
    },
];

const GREEDY_QUANTIFIER_ROWS: &[RegexHelpRow] = &[
    RegexHelpRow {
        syntax: "*",
        syntax_key: None,
        description_key: "regexHelp.row.quantZeroOrMore",
        test_compile_pattern: Some("a*"),
    },
    RegexHelpRow {
        syntax: "+",
        syntax_key: None,
        description_key: "regexHelp.row.quantOneOrMore",
        test_compile_pattern: Some("a+"),
    },
    RegexHelpRow {
        syntax: "?",
        syntax_key: None,
        description_key: "regexHelp.row.quantZeroOrOne",
        test_compile_pattern: Some("a?"),
    },
    RegexHelpRow {
        syntax: "{n}",
        syntax_key: None,
        description_key: "regexHelp.row.quantExact",
        test_compile_pattern: Some("a{3}"),
    },
    RegexHelpRow {
        syntax: "{n,}",
        syntax_key: None,
        description_key: "regexHelp.row.quantMin",
        test_compile_pattern: Some("a{2,}"),
    },
    RegexHelpRow {
        syntax: "{n,m}",
        syntax_key: None,
        description_key: "regexHelp.row.quantRange",
        test_compile_pattern: Some("a{2,4}"),
    },
];

const LAZY_QUANTIFIER_ROWS: &[RegexHelpRow] = &[
    RegexHelpRow {
        syntax: "*?",
        syntax_key: None,
        description_key: "regexHelp.row.lazyZeroOrMore",
        test_compile_pattern: Some("a*?"),
    },
    RegexHelpRow {
        syntax: "+?",
        syntax_key: None,
        description_key: "regexHelp.row.lazyOneOrMore",
        test_compile_pattern: Some("a+?"),
    },
    RegexHelpRow {
        syntax: "??",
        syntax_key: None,
        description_key: "regexHelp.row.lazyZeroOrOne",
        test_compile_pattern: Some("a??"),
    },
    RegexHelpRow {
        syntax: "{n}?",
        syntax_key: None,
        description_key: "regexHelp.row.lazyExact",
        test_compile_pattern: Some("a{3}?"),
    },
    RegexHelpRow {
        syntax: "{n,}?",
        syntax_key: None,
        description_key: "regexHelp.row.lazyMin",
        test_compile_pattern: Some("a{2,}?"),
    },
    RegexHelpRow {
        syntax: "{n,m}?",
        syntax_key: None,
        description_key: "regexHelp.row.lazyRange",
        test_compile_pattern: Some("a{2,4}?"),
    },
];

const ANCHOR_ROWS: &[RegexHelpRow] = &[
    RegexHelpRow {
        syntax: "^",
        syntax_key: None,
        description_key: "regexHelp.row.startAnchor",
        test_compile_pattern: Some("^abc"),
    },
    RegexHelpRow {
        syntax: "$",
        syntax_key: None,
        description_key: "regexHelp.row.endAnchor",
        test_compile_pattern: Some("abc$"),
    },
    RegexHelpRow {
        syntax: r"\b",
        syntax_key: None,
        description_key: "regexHelp.row.wordBoundary",
        test_compile_pattern: Some(r"\bword\b"),
    },
    RegexHelpRow {
        syntax: r"\B",
        syntax_key: None,
        description_key: "regexHelp.row.nonWordBoundary",
        test_compile_pattern: Some(r"\Bword"),
    },
];

const GROUP_ROWS: &[RegexHelpRow] = &[
    RegexHelpRow {
        syntax: "(exp)",
        syntax_key: None,
        description_key: "regexHelp.row.captureGroup",
        test_compile_pattern: Some("(abc)"),
    },
    RegexHelpRow {
        syntax: "(?:exp)",
        syntax_key: None,
        description_key: "regexHelp.row.nonCaptureGroup",
        test_compile_pattern: Some("(?:abc)"),
    },
    RegexHelpRow {
        syntax: "a|b",
        syntax_key: None,
        description_key: "regexHelp.row.alt",
        test_compile_pattern: Some("a|b"),
    },
];

const SUBSTITUTION_ROWS: &[RegexHelpRow] = &[
    RegexHelpRow {
        syntax: "$0 / $&",
        syntax_key: None,
        description_key: "regexHelp.row.subFull",
        test_compile_pattern: None,
    },
    RegexHelpRow {
        syntax: r"$1–$9 / \1–\9",
        syntax_key: None,
        description_key: "regexHelp.row.subGroup",
        test_compile_pattern: None,
    },
    RegexHelpRow {
        syntax: r"$$ / \\",
        syntax_key: None,
        description_key: "regexHelp.row.subLiteral",
        test_compile_pattern: None,
    },
];

const FORM_VALIDATION_ROWS: &[RegexHelpRow] = &[
    RegexHelpRow {
        syntax: "Full match",
        syntax_key: Some("regexHelp.row.formFullMatchSyntax"),
        description_key: "regexHelp.row.formFullMatch",
        test_compile_pattern: None,
    },
    RegexHelpRow {
        syntax: r"\d, \w, \s",
        syntax_key: None,
        description_key: "regexHelp.row.formAsciiClasses",
        test_compile_pattern: None,
    },
    RegexHelpRow {
        syntax: "Unsupported in forms",
        syntax_key: Some("regexHelp.row.formUnsupportedSyntax"),
        description_key: "regexHelp.row.formUnsupported",
        test_compile_pattern: None,
    },
];

/// Sections documenting Rocx's bounded Thompson NFA regex and form validation engines.
pub const REGEX_HELP_SECTIONS: &[RegexHelpSection] = &[
    RegexHelpSection {
        id: "single-characters",
        heading_key: "regexHelp.section.singleCharacters",
        help_anchor: "single-characters",
        rows: SINGLE_CHARACTER_ROWS,
    },
    RegexHelpSection {
        id: "control-characters",
        heading_key: "regexHelp.section.controlCharacters",
        help_anchor: "control-characters",
        rows: CONTROL_CHARACTER_ROWS,
    },
    RegexHelpSection {
        id: "character-classes",
        heading_key: "regexHelp.section.characterClasses",
        help_anchor: "character-classes",
        rows: CHARACTER_CLASS_ROWS,
    },
    RegexHelpSection {
        id: "greedy-quantifiers",
        heading_key: "regexHelp.section.greedyQuantifiers",
        help_anchor: "greedy-quantifiers",
        rows: GREEDY_QUANTIFIER_ROWS,
    },
    RegexHelpSection {
        id: "lazy-quantifiers",
        heading_key: "regexHelp.section.lazyQuantifiers",
        help_anchor: "lazy-quantifiers",
        rows: LAZY_QUANTIFIER_ROWS,
    },
    RegexHelpSection {
        id: "anchors",
        heading_key: "regexHelp.section.anchors",
        help_anchor: "anchors",
        rows: ANCHOR_ROWS,
    },
    RegexHelpSection {
        id: "groups",
        heading_key: "regexHelp.section.groups",
        help_anchor: "groups",
        rows: GROUP_ROWS,
    },
    RegexHelpSection {
        id: "substitutions",
        heading_key: "regexHelp.section.substitutions",
        help_anchor: "substitutions",
        rows: SUBSTITUTION_ROWS,
    },
    RegexHelpSection {
        id: "form-validation",
        heading_key: "regexHelp.section.formValidation",
        help_anchor: "form-validation",
        rows: FORM_VALIDATION_ROWS,
    },
];

/// Returns the initial set of expanded section IDs for a given caller context.
#[must_use]
pub fn default_expanded_sections_for_context(context: RegexHelpContext) -> BTreeSet<&'static str> {
    match context {
        RegexHelpContext::FindReplace => [
            "single-characters",
            "control-characters",
            "character-classes",
            "greedy-quantifiers",
            "lazy-quantifiers",
            "anchors",
            "groups",
            "substitutions",
        ]
        .into_iter()
        .collect(),
        RegexHelpContext::QuickFind => [
            "single-characters",
            "control-characters",
            "character-classes",
            "greedy-quantifiers",
            "lazy-quantifiers",
            "anchors",
            "groups",
        ]
        .into_iter()
        .collect(),
        RegexHelpContext::FormValidation => [
            "form-validation",
            "single-characters",
            "character-classes",
            "greedy-quantifiers",
            "groups",
        ]
        .into_iter()
        .collect(),
    }
}

/// Computes floating window bounds beside `anchor_bounds` when space allows, clamped to `work_area`.
#[must_use]
pub fn compute_floating_help_bounds(
    anchor_bounds: Bounds<Pixels>,
    work_area: Bounds<Pixels>,
) -> Bounds<Pixels> {
    let min_x = f32::from(work_area.origin.x);
    let min_y = f32::from(work_area.origin.y);
    let area_w = f32::from(work_area.size.width).max(REGEX_HELP_WINDOW_WIDTH_PX);
    let area_h = f32::from(work_area.size.height).max(320.0);
    let w = REGEX_HELP_WINDOW_WIDTH_PX.min(area_w);
    let h = REGEX_HELP_WINDOW_HEIGHT_PX.min(area_h);

    let anchor_right = f32::from(anchor_bounds.origin.x) + f32::from(anchor_bounds.size.width);
    let anchor_left = f32::from(anchor_bounds.origin.x);
    let anchor_top = f32::from(anchor_bounds.origin.y);
    let gap = 12.0;

    let x = if anchor_right + gap + w <= min_x + area_w {
        anchor_right + gap
    } else if anchor_left - gap - w >= min_x {
        anchor_left - gap - w
    } else {
        min_x + ((area_w - w) * 0.5)
    };
    let y = anchor_top.clamp(min_y, min_y + (area_h - h).max(0.0));
    Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
}

/// Singleton handle tracking the open floating Regex Quick Reference window and root view.
#[derive(Clone)]
pub struct RegexHelpWindowHandle {
    pub window: AnyWindowHandle,
    pub view: WeakEntity<RegexHelpWindowView>,
}

/// Floating non-modal window rendering collapsible Regex Quick Reference sections.
pub struct RegexHelpWindowView {
    workspace: Entity<AppWorkspaceView>,
    context: RegexHelpContext,
    expanded: BTreeSet<&'static str>,
    focus_handle: FocusHandle,
    _workspace_obs: Subscription,
}

impl RegexHelpWindowView {
    /// Creates a new floating Regex Quick Reference window view bound to `workspace`.
    pub fn new(
        workspace: Entity<AppWorkspaceView>,
        context: RegexHelpContext,
        cx: &mut Context<Self>,
    ) -> Self {
        let _workspace_obs = cx.observe(&workspace, |_, _, cx| cx.notify());
        Self {
            workspace,
            context,
            expanded: default_expanded_sections_for_context(context),
            focus_handle: cx.focus_handle(),
            _workspace_obs,
        }
    }

    /// Updates the caller context and ensures context-relevant sections are expanded.
    pub fn set_context(&mut self, context: RegexHelpContext, cx: &mut Context<Self>) {
        self.context = context;
        for id in default_expanded_sections_for_context(context) {
            self.expanded.insert(id);
        }
        cx.notify();
    }

    fn toggle_section(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if !self.expanded.remove(id) {
            self.expanded.insert(id);
        }
        cx.notify();
    }

    fn handle_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if is_escape_dismiss_keystroke(&ev.keystroke) {
            cx.stop_propagation();
            window.prevent_default();
            window.remove_window();
        }
    }
}

fn is_escape_dismiss_keystroke(ks: &gpui_kit::Keystroke) -> bool {
    crate::keymap_bridge::is_escape_key(&ks.key)
        && !ks.modifiers.control
        && !ks.modifiers.alt
        && !ks.modifiers.platform
}

const fn should_claim_initial_window_focus(has_focused: bool) -> bool {
    !has_focused
}

fn ensure_window_focus_if_unfocused(window: &mut Window, focus_handle: &FocusHandle, cx: &mut App) {
    if should_claim_initial_window_focus(window.focused(cx).is_some()) {
        window.focus(focus_handle, cx);
    }
}

impl Focusable for RegexHelpWindowView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for RegexHelpWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        ensure_window_focus_if_unfocused(window, &self.focus_handle, cx);
        let locale = self.workspace.read(cx).state.session.locale();
        let cat = catalog(locale);
        let entity = cx.entity();
        let highlighted_form = self.context == RegexHelpContext::FormValidation;

        let mut sections_col = v_flex().w_full().min_w_0().gap_2();
        for section in REGEX_HELP_SECTIONS {
            let expanded = self.expanded.contains(section.id);
            let highlight = highlighted_form && section.id == "form-validation";
            sections_col = sections_col.child(render_regex_section_card(
                section,
                expanded,
                highlight,
                locale,
                cat,
                entity.clone(),
                cx,
            ));
        }

        // Outer border stays fixed while the inner viewport scrolls with a reserved 16px gutter.
        let scroll_viewport = div()
            .id("regex-help-scroll-viewport")
            .size_full()
            .min_h(px(0.0))
            .overflow_y_scrollbar()
            .p_2()
            .pr(px(REGEX_HELP_SCROLLBAR_GUTTER_PX))
            .child(sections_col);

        let outer_frame = div()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .min_w_0()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .overflow_hidden()
            .child(scroll_viewport);

        let header = h_flex()
            .flex_none()
            .flex_row_dir(cx)
            .items_center()
            .gap_2()
            .w_full()
            .min_w_0()
            .child(lucide_15_icon(IconName::CircleQuestionMark).text_color(cx.theme().primary))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(relative(1.35))
                    .child(cat.translate("regexHelp.windowTitle")),
            );

        v_flex()
            .size_full()
            .p_3()
            .gap_2p5()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::handle_key_down))
            .child(header)
            .child(outer_frame)
    }
}

fn render_regex_section_card(
    section: &'static RegexHelpSection,
    expanded: bool,
    highlight: bool,
    locale: Locale,
    cat: &Catalog,
    entity: Entity<RegexHelpWindowView>,
    cx: &App,
) -> AnyElement {
    let url = format_help_url_with_anchor(REGEX_HELP_ROUTE, section.help_anchor, locale);
    let more_label = format!("{} \u{2192}", cat.translate("regexHelp.more"));
    let section_id = section.id;

    let toggle_header = h_flex()
        .id(SharedString::from(format!("regex-help-sec-{section_id}")))
        .flex_1()
        .min_w_0()
        .flex_row_dir(cx)
        .items_center()
        .gap_1p5()
        .cursor_pointer()
        .on_click(move |_, _, app| {
            entity.update(app, |view, view_cx| {
                view.toggle_section(section_id, view_cx)
            });
        })
        .child(lucide_15_icon(if expanded {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .line_height(relative(1.35))
                .child(cat.translate(section.heading_key)),
        );

    let more_btn = Button::new(SharedString::from(format!("regex-help-more-{section_id}")))
        .link()
        .xsmall()
        .compact()
        .label(more_label)
        .tooltip(url.clone())
        .on_click(move |_, _, app| app.open_url(&url));

    let header_bg = if highlight {
        cx.theme().primary.opacity(0.12)
    } else {
        cx.theme().secondary.opacity(0.65)
    };

    let header_row = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_2()
        .w_full()
        .min_w_0()
        .px_2p5()
        .py_1p5()
        .bg(header_bg)
        .when(expanded, |row| {
            row.border_b_1().border_color(cx.theme().border)
        })
        .child(toggle_header)
        .child(more_btn);

    let mut card = v_flex()
        .w_full()
        .min_w_0()
        .rounded_sm()
        .border_1()
        .border_color(if highlight {
            cx.theme().primary
        } else {
            cx.theme().border
        })
        .overflow_hidden()
        .child(header_row);

    if expanded {
        card = card.child(render_section_rows_table(section, cat, cx));
    }

    card.into_any_element()
}

fn render_section_rows_table(section: &RegexHelpSection, cat: &Catalog, cx: &App) -> AnyElement {
    let mono_font = cx.theme().mono_font_family.clone();
    let col_header = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .w_full()
        .min_w_0()
        .px_2p5()
        .py_1()
        .border_b_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted.opacity(0.35))
        .child(
            div()
                .w(px(124.0))
                .flex_shrink_0()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .line_height(relative(1.35))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("regexHelp.colUse")),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .line_height(relative(1.35))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("regexHelp.colToMatch")),
        );

    let mut table = v_flex().w_full().min_w_0().child(col_header);
    for (idx, row) in section.rows.iter().enumerate() {
        let syntax_text = row
            .syntax_key
            .map_or_else(|| row.syntax.to_owned(), |k| cat.translate(k));
        let desc_text = cat.translate(row.description_key);
        let striped_bg = if idx % 2 == 1 {
            cx.theme().secondary.opacity(0.35)
        } else {
            cx.theme().background
        };

        let syntax_pill = div()
            .px_1p5()
            .py_0p5()
            .rounded_xs()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .font_family(mono_font.clone())
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .line_height(relative(1.35))
            .text_color(cx.theme().foreground)
            .child(syntax_text);

        table = table.child(
            h_flex()
                .flex_row_dir(cx)
                .items_start()
                .gap_2()
                .w_full()
                .min_w_0()
                .px_2p5()
                .py_1()
                .bg(striped_bg)
                .child(
                    div()
                        .w(px(124.0))
                        .flex_shrink_0()
                        .flex()
                        .items_start()
                        .child(syntax_pill),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .line_height(relative(1.4))
                        .text_color(cx.theme().foreground)
                        .child(desc_text),
                ),
        );
    }
    table.into_any_element()
}

impl AppWorkspaceView {
    /// Opens (or focuses and updates context on) the singleton floating Regex Quick Reference window.
    pub(crate) fn open_regex_help_window(
        &mut self,
        context: RegexHelpContext,
        source_window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(handle) = self.regex_help_window.clone() {
            if focus_and_update_regex_help(&handle, context, cx) {
                return;
            }
            self.regex_help_window = None;
        }

        let cat = catalog(self.state.session.locale());
        let title = cat.translate("regexHelp.windowTitle");
        let display = source_window.display(cx).or_else(|| cx.primary_display());
        let display_id = display.as_ref().map(|d| d.id());
        let work_area = display
            .as_ref()
            .map(|d| d.visible_bounds())
            .unwrap_or_else(|| source_window.bounds());
        let bounds = compute_floating_help_bounds(source_window.bounds(), work_area);

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            display_id,
            kind: WindowKind::Floating,
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                ..Default::default()
            }),
            is_movable: true,
            is_resizable: true,
            is_minimizable: false,
            focus: true,
            window_min_size: Some(size(px(360.0), px(420.0))),
            ..Default::default()
        };

        let weak = cx.entity().downgrade();
        // Defer so `gpui_kit::open_window` never runs while `AppWorkspaceView` is mutably leased.
        cx.defer(move |app| {
            open_deferred_regex_help_window(weak, context, options, app);
        });
    }
}

fn focus_and_update_regex_help(
    handle: &RegexHelpWindowHandle,
    context: RegexHelpContext,
    app: &mut App,
) -> bool {
    let Ok(focus_handle) = handle.view.update(app, |view, view_cx| {
        view.set_context(context, view_cx);
        view.focus_handle(view_cx)
    }) else {
        return false;
    };
    handle
        .window
        .update(app, |_, win, win_cx| {
            win.activate_window();
            ensure_window_focus_if_unfocused(win, &focus_handle, win_cx);
        })
        .is_ok()
}

fn open_deferred_regex_help_window(
    weak: WeakEntity<AppWorkspaceView>,
    context: RegexHelpContext,
    options: WindowOptions,
    app: &mut App,
) {
    let Some(workspace_entity) = weak.upgrade() else {
        return;
    };
    if let Some(existing) = workspace_entity.read(app).regex_help_window.clone()
        && focus_and_update_regex_help(&existing, context, app)
    {
        return;
    }

    let ws_for_view = workspace_entity.clone();
    let weak_for_close = weak.clone();
    let opened = gpui_kit::open_window(options, app, move |help_win, cx| {
        help_win.on_window_should_close(cx, move |win, app| {
            let _ = weak_for_close.update(app, |ws, _| {
                if ws
                    .regex_help_window
                    .as_ref()
                    .is_some_and(|h| h.window == win.window_handle())
                {
                    ws.regex_help_window = None;
                }
            });
            true
        });
        let view = cx.new(|cx| RegexHelpWindowView::new(ws_for_view, context, cx));
        let view_focus = view.read(cx).focus_handle(cx);
        help_win.defer(cx, move |win, app| {
            ensure_window_focus_if_unfocused(win, &view_focus, app);
        });
        view
    });

    match opened {
        Ok((window_handle, view_entity)) => {
            let handle = RegexHelpWindowHandle {
                window: window_handle,
                view: view_entity.downgrade(),
            };
            workspace_entity.update(app, |ws, _| {
                ws.regex_help_window = Some(handle);
            });
        }
        Err(err) => {
            workspace_entity.update(app, |ws, ws_cx| {
                ws.state.chrome.last_status_banner = Some(err.to_string());
                ws_cx.notify();
            });
        }
    }
}

use gpui_kit::prelude::FluentBuilder as _;

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use gpui_kit::{Bounds, point, px, size};
    use rocx_commands::regex_engine::CompiledRegex;
    use rocx_contracts::{FindMatchMode, FormValidationRule};
    use rocx_i18n::{Locale, catalog};
    use rocx_store::validate_form_field_value;

    use crate::ui::help::format_help_url_with_anchor;

    use super::{
        REGEX_HELP_ROUTE, REGEX_HELP_SCROLLBAR_GUTTER_PX, REGEX_HELP_SECTIONS,
        REGEX_HELP_WINDOW_HEIGHT_PX, REGEX_HELP_WINDOW_WIDTH_PX, RegexHelpContext,
        compute_floating_help_bounds, default_expanded_sections_for_context,
    };

    #[test]
    fn regex_quick_reference_examples_compile_against_search_engine() {
        assert_eq!(REGEX_HELP_SECTIONS.len(), 9);
        let mut tested = 0usize;
        let mut ids = BTreeSet::new();
        for section in REGEX_HELP_SECTIONS {
            assert!(
                ids.insert(section.id),
                "duplicate section id {}",
                section.id
            );
            assert!(!section.rows.is_empty());
            for row in section.rows {
                if let Some(pat) = row.test_compile_pattern {
                    CompiledRegex::compile(pat, FindMatchMode::Regex, true).unwrap_or_else(|e| {
                        panic!(
                            "pattern `{pat}` in section `{}` failed to compile: {e}",
                            section.id
                        )
                    });
                    tested += 1;
                }
            }
        }
        assert!(tested >= 32);
    }

    #[test]
    fn regex_help_more_urls_include_locale_and_anchor() {
        assert_eq!(REGEX_HELP_SECTIONS.len(), 9);
        for locale in Locale::ALL {
            let lang = crate::ui::help::help_lang_code(locale);
            for section in REGEX_HELP_SECTIONS {
                let url =
                    format_help_url_with_anchor(REGEX_HELP_ROUTE, section.help_anchor, locale);
                assert!(
                    url.starts_with("https://help.rocx.dev/how-to/regular-expressions/?"),
                    "unexpected url {url}"
                );
                let expected_suffix = format!("?{lang}#{}", section.help_anchor);
                assert!(
                    url.ends_with(&expected_suffix),
                    "url `{url}` did not end with `{expected_suffix}`"
                );
            }
        }
    }

    #[test]
    fn regex_help_context_expands_expected_sections() {
        let find_replace = default_expanded_sections_for_context(RegexHelpContext::FindReplace);
        assert!(find_replace.contains("single-characters"));
        assert!(find_replace.contains("substitutions"));
        assert!(!find_replace.contains("form-validation"));

        let quick_find = default_expanded_sections_for_context(RegexHelpContext::QuickFind);
        assert!(quick_find.contains("single-characters"));
        assert!(!quick_find.contains("substitutions"));
        assert!(!quick_find.contains("form-validation"));

        let form_val = default_expanded_sections_for_context(RegexHelpContext::FormValidation);
        assert!(form_val.contains("form-validation"));
    }

    #[test]
    fn regex_help_all_i18n_keys_exist_across_all_locales() {
        assert_eq!(REGEX_HELP_SECTIONS.len(), 9);
        for locale in Locale::ALL {
            let cat = catalog(locale);
            for key in [
                "regexHelp.windowTitle",
                "regexHelp.buttonTooltip",
                "regexHelp.more",
                "regexHelp.colUse",
                "regexHelp.colToMatch",
            ] {
                assert!(cat.get(key).is_some(), "missing `{key}` in {locale:?}");
            }
            for section in REGEX_HELP_SECTIONS {
                assert!(
                    cat.get(section.heading_key).is_some(),
                    "missing `{}` in {locale:?}",
                    section.heading_key
                );
                for row in section.rows {
                    assert!(
                        cat.get(row.description_key).is_some(),
                        "missing `{}` in {locale:?}",
                        row.description_key
                    );
                    if let Some(sk) = row.syntax_key {
                        assert!(cat.get(sk).is_some(), "missing `{sk}` in {locale:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn regex_help_floating_bounds_and_gutter_constraints() {
        const {
            assert!(REGEX_HELP_SCROLLBAR_GUTTER_PX >= 16.0);
        }
        let work_area = Bounds::new(point(px(0.0), px(0.0)), size(px(1920.0), px(1040.0)));

        // Places to the right when room exists.
        let left_dialog = Bounds::new(point(px(200.0), px(120.0)), size(px(560.0), px(480.0)));
        let placed_right = compute_floating_help_bounds(left_dialog, work_area);
        assert_eq!(f32::from(placed_right.origin.x), 772.0);
        assert_eq!(
            f32::from(placed_right.size.width),
            REGEX_HELP_WINDOW_WIDTH_PX
        );
        assert_eq!(
            f32::from(placed_right.size.height),
            REGEX_HELP_WINDOW_HEIGHT_PX
        );

        // Places to the left if right edge would clip off-screen.
        let right_dialog = Bounds::new(point(px(1300.0), px(120.0)), size(px(560.0), px(480.0)));
        let placed_left = compute_floating_help_bounds(right_dialog, work_area);
        assert_eq!(
            f32::from(placed_left.origin.x),
            1300.0 - 12.0 - REGEX_HELP_WINDOW_WIDTH_PX
        );

        // Falls back to centered within small display without clipping.
        let small_area = Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(600.0)));
        let full_dialog = Bounds::new(point(px(50.0), px(50.0)), size(px(700.0), px(500.0)));
        let centered = compute_floating_help_bounds(full_dialog, small_area);
        assert!(f32::from(centered.origin.x) >= 0.0);
        assert!(f32::from(centered.origin.x) + f32::from(centered.size.width) <= 800.0);
        assert!(f32::from(centered.origin.y) + f32::from(centered.size.height) <= 600.0);
    }

    #[test]
    fn regex_help_form_validation_notes_match_store_engine() {
        let rule = FormValidationRule::Regex {
            pattern: r"\d{3}".to_owned(),
            message: None,
        };
        assert!(validate_form_field_value(&rule, false, "123").is_ok());
        // Full-match enforcement: substring match rejects.
        assert!(validate_form_field_value(&rule, false, "1234").is_err());

        // Case-sensitive enforcement.
        let upper = FormValidationRule::Regex {
            pattern: "ABC".to_owned(),
            message: None,
        };
        assert!(validate_form_field_value(&upper, false, "ABC").is_ok());
        assert!(validate_form_field_value(&upper, false, "abc").is_err());
    }

    #[test]
    fn regex_help_initial_focus_and_escape_dismiss_guards() {
        assert!(super::should_claim_initial_window_focus(false));
        assert!(!super::should_claim_initial_window_focus(true));

        let bare_esc = gpui_kit::Keystroke::parse("escape").expect("escape keystroke");
        assert!(super::is_escape_dismiss_keystroke(&bare_esc));

        let ctrl_esc = gpui_kit::Keystroke::parse("ctrl-escape").expect("ctrl-escape keystroke");
        assert!(!super::is_escape_dismiss_keystroke(&ctrl_esc));

        let alt_esc = gpui_kit::Keystroke::parse("alt-escape").expect("alt-escape keystroke");
        assert!(!super::is_escape_dismiss_keystroke(&alt_esc));

        let other = gpui_kit::Keystroke::parse("enter").expect("enter keystroke");
        assert!(!super::is_escape_dismiss_keystroke(&other));
    }
}
