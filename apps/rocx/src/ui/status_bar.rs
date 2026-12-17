//! Mode 1 Chrome bottom Status Bar (`Page X of Y`, Word Count, Language, Mode Toggle, Zoom).

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::slider::{Slider, SliderState};
use gpui_kit::component::{Disableable as _, Icon, Selectable as _, Sizable as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    Anchor, AnyElement, App, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Role, StatefulInteractiveElement as _, Styled as _, Window, canvas, div,
    px,
};
use rocx_commands::{ChromeMode, EditorSession, WordCountStats};
use rocx_contracts::{
    DocumentViewMode, FontVariationCoord, OpenTypeFeatureSettings, OpenTypeNumForm,
    OpenTypeNumSpacing, PageSpreadMode, PartId, RevisionId,
};
use rocx_i18n::{Catalog, Locale, catalog};
use rocx_layout::{
    CaretPosition, CompatibilityProfile, ResolvedParagraphStyle, ResolvedRunStyle, StyleCascade,
    ThemeCatalog,
};
use rocx_recovery::DocumentId;
use rocx_store::ops::find_element_in_part;
use rocx_store::{
    NodeKind, NoteKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, OoxmlProperty,
    StoryScope, XmlNamespace, project_final_paragraph_text, read_tracking_settings,
    resolve_internal_target,
};
use serde_json::json;

use crate::branding::lucide_icon_15px_path;
use crate::chrome_router::HostChromeRouter;
use crate::feature_groups::FeatureGroup;
use crate::launcher::{EditionActionDispatcher, EditionStatusBadge};
use crate::state::DocumentWindowState;
use crate::ui::help::{HELP_PRIORITY_CONTAINER, HelpHitRegistry, HelpTarget};
use crate::ui::slot_widgets::{SlotDispatcher, slot_icon, zoom_presets};
use crate::ui::theme::ChromeUiTokens;

/// Resolved paragraph + run style summary at the active caret for Chrome status & font pickers.
#[derive(Debug, Clone, Default)]
pub struct CaretResolvedFormatting {
    pub font_family: String,
    pub font_size_pt: f32,
    pub proofing_lang: Option<String>,
    pub paragraph_style: ResolvedParagraphStyle,
    pub run_style: ResolvedRunStyle,
}

pub(crate) fn story_part_ref<'a>(
    pkg: &'a OoxmlPackage,
    story: &StoryScope,
) -> Option<&'a OoxmlPart> {
    let part_id = match story {
        StoryScope::Body => pkg.main_part_id().clone(),
        StoryScope::HeaderFooter { rel_id } => {
            let rel = pkg
                .relationships()
                .find_by_id(Some(pkg.main_part_id()), rel_id)?;
            resolve_internal_target(Some(pkg.main_part_id()), &rel.raw_target).ok()?
        }
        StoryScope::NotesPart { note_kind } => {
            let name = match note_kind {
                NoteKind::Footnote => "word/footnotes.xml",
                NoteKind::Endnote => "word/endnotes.xml",
            };
            PartId::new(name).ok()?
        }
        StoryScope::Comments => PartId::new("word/comments.xml").ok()?,
    };
    pkg.part(&part_id)
}

pub(crate) fn find_wml_child<'a>(
    elem: &'a OoxmlElement,
    local_name: &str,
) -> Option<&'a OoxmlElement> {
    elem.children.iter().find_map(|node| match node {
        rocx_store::OoxmlNode::Element(child) if child.is_wml(local_name) => Some(&**child),
        _ => None,
    })
}

const MAX_RUN_WALK_DEPTH: usize = 256;

fn is_run_like_element(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r"))
}

fn is_unit_atom_element(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::Tab | NodeKind::HardBreak | NodeKind::Drawing | NodeKind::NoteReference
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "tab"
                | "br"
                | "cr"
                | "drawing"
                | "footnoteReference"
                | "endnoteReference"
                | "noBreakHyphen"
                | "softHyphen"
                | "sym"
        ))
}

fn is_skipped_inline_container(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RunProperties
            | NodeKind::ParagraphProperties
            | NodeKind::ContentControlProperties
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
            | NodeKind::FldChar
            | NodeKind::BookmarkStart
            | NodeKind::BookmarkEnd
            | NodeKind::CommentReference
    ) || elem.kind.is_range_marker_kind()
        || (elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "pPr"
                    | "rPr"
                    | "sdtPr"
                    | "sdtEndPr"
                    | "del"
                    | "moveFrom"
                    | "delText"
                    | "delInstrText"
                    | "instrText"
                    | "fldChar"
                    | "bookmarkStart"
                    | "bookmarkEnd"
                    | "commentRangeStart"
                    | "commentRangeEnd"
                    | "proofErr"
                    | "txbxContent"
            ))
}

fn collect_inline_runs<'a>(
    nodes: &'a [OoxmlNode],
    depth: usize,
    cursor: &mut usize,
    out: &mut Vec<(usize, usize, &'a OoxmlElement)>,
) {
    if depth > MAX_RUN_WALK_DEPTH {
        return;
    }
    for node in nodes {
        let Some(elem) = node.as_element() else {
            continue;
        };
        if is_run_like_element(elem) {
            let start = *cursor;
            let run_len = project_final_paragraph_text(elem).encode_utf16().count();
            *cursor = cursor.saturating_add(run_len);
            out.push((start, *cursor, elem));
        } else if is_unit_atom_element(elem) {
            *cursor = cursor.saturating_add(1);
        } else if !is_skipped_inline_container(elem) {
            collect_inline_runs(&elem.children, depth + 1, cursor, out);
        }
    }
}

/// Finds the active `w:r` run enclosing `utf16_offset` (including nested `w:hyperlink`, `w:sdt`, and `w:ins`).
#[must_use]
pub(crate) fn active_run_at_caret(para: &OoxmlElement, utf16_offset: u32) -> Option<&OoxmlElement> {
    let mut runs = Vec::new();
    let mut cursor = 0usize;
    collect_inline_runs(&para.children, 0, &mut cursor, &mut runs);
    let target = usize::try_from(utf16_offset).unwrap_or(usize::MAX);
    if let Some((_, _, run)) = runs.iter().find(|(s, e, _)| target >= *s && target < *e) {
        return Some(*run);
    }
    runs.iter()
        .rfind(|(s, e, _)| target >= *s && target <= *e)
        .or_else(|| runs.last())
        .map(|(_, _, run)| *run)
}

fn resolve_effective_caret_run_style(
    session: &EditorSession,
    cascade: &StyleCascade,
    paragraph_style: &ResolvedParagraphStyle,
    ppr_opt: Option<&OoxmlElement>,
    run_opt: Option<&OoxmlElement>,
) -> ResolvedRunStyle {
    let fallback_rpr = run_opt.and_then(|r| find_wml_child(r, "rPr")).or_else(|| {
        if run_opt.is_none() {
            ppr_opt.and_then(|ppr| find_wml_child(ppr, "rPr"))
        } else {
            None
        }
    });
    let fallback_r_style = fallback_rpr
        .and_then(|rpr| find_wml_child(rpr, "rStyle"))
        .and_then(|el| el.wml_attr("val"));

    if session.selection().is_collapsed()
        && (session.pending_run_props().is_some()
            || session.pending_run_opentype().is_some()
            || session.pending_run_variations().is_some())
    {
        let pending = session.pending_run_props().unwrap_or(&[]);
        let pending_r_style = pending
            .iter()
            .find(|p| p.local_name == "rStyle")
            .and_then(|p| p.attributes.get("val").map(String::as_str))
            .or(fallback_r_style);
        let mut resolved = if session.pending_run_props().is_some() {
            cascade.resolve_run_with_props(
                &paragraph_style.default_run_style,
                pending_r_style,
                pending,
            )
        } else if run_opt.is_some() {
            cascade.resolve_run(
                &paragraph_style.default_run_style,
                fallback_r_style,
                fallback_rpr,
            )
        } else {
            paragraph_style.mark_run_style().clone()
        };
        if resolved.lang.is_none()
            && let Some(lang_val) = fallback_rpr
                .and_then(|rpr| find_wml_child(rpr, "lang"))
                .and_then(|el| el.wml_attr("val"))
        {
            resolved.lang = Some(Arc::from(lang_val));
        }
        if let Some(ot) = session.pending_run_opentype() {
            resolved.set_opentype(merge_opentype_settings(resolved.opentype(), ot));
        }
        if let Some(vars) = session.pending_run_variations() {
            let next = (!vars.is_empty()).then(|| Arc::from(vars));
            resolved.set_variations(next);
        }
        return resolved;
    }

    if run_opt.is_some() {
        return cascade.resolve_run(
            &paragraph_style.default_run_style,
            fallback_r_style,
            fallback_rpr,
        );
    }

    paragraph_style.mark_run_style().clone()
}

fn merge_opentype_settings(
    mut base: OpenTypeFeatureSettings,
    overlay: &OpenTypeFeatureSettings,
) -> OpenTypeFeatureSettings {
    if overlay.ligatures.is_some() {
        base.ligatures = overlay.ligatures;
    }
    if overlay.num_form != OpenTypeNumForm::Default {
        base.num_form = overlay.num_form;
    }
    if overlay.num_spacing != OpenTypeNumSpacing::Default {
        base.num_spacing = overlay.num_spacing;
    }
    if overlay.contextual_alternates.is_some() {
        base.contextual_alternates = overlay.contextual_alternates;
    }
    if overlay.stylistic_sets != 0 {
        base.stylistic_sets |= overlay.stylistic_sets;
    }
    base.sanitized()
}

/// Resolves effective paragraph & run cascade formatting using a pre-built [`StyleCascade`].
#[must_use]
pub(crate) fn resolve_caret_formatting_with_cascade(
    session: &EditorSession,
    cascade: &StyleCascade,
) -> CaretResolvedFormatting {
    let pkg = session.package();
    let caret: CaretPosition = session.selection().focus();
    let story = session.selection().story();

    let para_opt =
        story_part_ref(pkg, story).and_then(|part| find_element_in_part(part, caret.paragraph_id));
    let ppr_opt = para_opt.and_then(|p| find_wml_child(p, "pPr"));
    let p_style_id = ppr_opt
        .and_then(|ppr| find_wml_child(ppr, "pStyle"))
        .and_then(|el| el.wml_attr("val"));

    let paragraph_style = cascade.resolve_paragraph(p_style_id, ppr_opt, None);
    let run_opt = para_opt.and_then(|p| active_run_at_caret(p, caret.utf16_offset));
    let run_style =
        resolve_effective_caret_run_style(session, cascade, &paragraph_style, ppr_opt, run_opt);
    let font_family = run_style
        .font_family
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Calibri")
        .to_owned();
    let font_size_pt = if run_style.font_size_pt > 0.0 {
        run_style.font_size_pt
    } else {
        11.0
    };
    let proofing_lang = run_style.lang.as_deref().map(str::to_owned);

    CaretResolvedFormatting {
        font_family,
        font_size_pt,
        proofing_lang,
        paragraph_style,
        run_style,
    }
}

/// Resolves effective paragraph & run cascade formatting at the active caret (`StatusBar` & `Font` pickers).
#[must_use]
pub fn resolve_caret_formatting(session: &EditorSession) -> CaretResolvedFormatting {
    let pkg = session.package();
    let theme = ThemeCatalog::from_package(pkg);
    let compat = CompatibilityProfile::from_package(pkg);
    let cascade = StyleCascade::from_package(pkg, &theme, &compat);
    resolve_caret_formatting_with_cascade(session, &cascade)
}

#[derive(Debug, Clone, PartialEq)]
struct CaretFormattingCacheKey {
    doc_id: DocumentId,
    revision: RevisionId,
    story: StoryScope,
    caret: CaretPosition,
    is_collapsed: bool,
    pending_run_props: Option<Vec<OoxmlProperty>>,
    pending_run_opentype: Option<OpenTypeFeatureSettings>,
    pending_run_variations: Option<Vec<FontVariationCoord>>,
}

/// Memoizes [`StyleCascade`] per `(DocumentId, RevisionId)` and [`CaretResolvedFormatting`] per caret/pending props.
#[derive(Debug, Default)]
pub(crate) struct CaretFormattingCache {
    cascade_key: Option<(DocumentId, RevisionId)>,
    cascade: Option<Arc<StyleCascade>>,
    formatting_key: Option<CaretFormattingCacheKey>,
    formatting: Option<CaretResolvedFormatting>,
    cascade_builds: usize,
    formatting_resolves: usize,
}

impl CaretFormattingCache {
    /// Synchronizes cached cascade and caret formatting with `session`.
    pub(crate) fn sync(
        &mut self,
        session: &EditorSession,
    ) -> (&Arc<StyleCascade>, &CaretResolvedFormatting) {
        let doc_id = session.document_id().clone();
        let revision = session.store().revision();
        let rev_key = (doc_id.clone(), revision);
        if self.cascade_key.as_ref() != Some(&rev_key) || self.cascade.is_none() {
            let pkg = session.package();
            let theme = ThemeCatalog::from_package(pkg);
            let compat = CompatibilityProfile::from_package(pkg);
            self.cascade = Some(Arc::new(StyleCascade::from_package(pkg, &theme, &compat)));
            self.cascade_key = Some(rev_key);
            self.cascade_builds = self.cascade_builds.saturating_add(1);
        }

        let fmt_key = CaretFormattingCacheKey {
            doc_id,
            revision,
            story: session.selection().story().clone(),
            caret: session.selection().focus(),
            is_collapsed: session.selection().is_collapsed(),
            pending_run_props: session.pending_run_props().map(ToOwned::to_owned),
            pending_run_opentype: session.pending_run_opentype().copied(),
            pending_run_variations: session.pending_run_variations().map(ToOwned::to_owned),
        };
        let cascade_ref = self.cascade.as_ref().expect("cascade populated");
        if self.formatting_key.as_ref() != Some(&fmt_key) || self.formatting.is_none() {
            let resolved = resolve_caret_formatting_with_cascade(session, cascade_ref);
            self.formatting = Some(resolved);
            self.formatting_key = Some(fmt_key);
            self.formatting_resolves = self.formatting_resolves.saturating_add(1);
        }

        (
            self.cascade.as_ref().expect("cascade populated"),
            self.formatting.as_ref().expect("formatting populated"),
        )
    }

    /// Clears all memoized cascade and formatting entries on document replacement.
    pub(crate) fn invalidate(&mut self) {
        self.cascade_key = None;
        self.cascade = None;
        self.formatting_key = None;
        self.formatting = None;
    }

    /// Returns the currently memoized [`CaretResolvedFormatting`], if synced.
    #[must_use]
    pub(crate) fn formatting(&self) -> Option<&CaretResolvedFormatting> {
        self.formatting.as_ref()
    }

    #[cfg(test)]
    pub(crate) const fn counts(&self) -> (usize, usize) {
        (self.cascade_builds, self.formatting_resolves)
    }
}

/// Pure presentation model for the bottom status bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusBarModel {
    pub page_label: String,
    pub word_count_label: String,
    pub word_count_words: usize,
    pub selection_words: usize,
    pub has_selection: bool,
    pub language_label: String,
    pub track_revisions: bool,
    pub track_changes_label: String,
    pub view_mode: DocumentViewMode,
    pub page_spread_mode: PageSpreadMode,
    pub view_mode_label: String,
    pub chrome_mode_label: String,
    pub chrome_mode: ChromeMode,
    pub zoom_pct: u32,
    pub zoom_label: String,
    pub zoom_aria_label: String,
    pub edition_badges: Vec<EditionStatusBadge>,
}

impl StatusBarModel {
    /// Builds the localized status bar display model from window, word count, and cached caret formatting.
    #[must_use]
    pub fn from_state(
        state: &DocumentWindowState,
        words: &WordCountStats,
        caret_formatting: &CaretResolvedFormatting,
        current_page: usize,
        total_pages: usize,
    ) -> Self {
        let locale = state.session.locale();
        let cat = catalog(locale);

        let safe_total = total_pages.max(1);
        let safe_current = current_page.clamp(1, safe_total);
        let cur_str = safe_current.to_string();
        let tot_str = safe_total.to_string();
        let page_label = cat
            .format(
                "viewer.pageIndicator",
                &[("current", cur_str.as_str()), ("total", tot_str.as_str())],
            )
            .unwrap_or_else(|_| format!("{safe_current} / {safe_total}"));

        let wc_title = cat.translate("desktop.wordCount");
        let word_count_label = if words.has_selection {
            format!("{wc_title}: {} / {}", words.selection_words, words.words)
        } else {
            format!("{wc_title}: {}", words.words)
        };

        let language_label = caret_formatting
            .proofing_lang
            .clone()
            .unwrap_or_else(|| locale.bcp47_tag().to_owned());

        let tracking = read_tracking_settings(state.session.package());
        let track_revisions = tracking.track_revisions || tracking.restricted_to_tracked_changes;
        let track_changes_label = cat.translate("review.trackChanges");

        let chrome_mode = state.chrome.chrome_mode;
        let chrome_mode_label = match chrome_mode {
            ChromeMode::ModernRibbon => cat.translate("desktop.chromeModeModern"),
            ChromeMode::ClassicMenus => cat.translate("desktop.chromeModeClassic"),
        };

        let view_mode = state.session.view_mode();
        let page_spread_mode = state.session.page_spread_mode();
        let view_mode_label = match view_mode {
            DocumentViewMode::PrintLayout => cat.translate("view.printLayout"),
            DocumentViewMode::WebLayout => cat.translate("view.webLayout"),
            DocumentViewMode::Draft => cat.translate("view.draftView"),
            DocumentViewMode::Outline => cat.translate("view.outlineView"),
            DocumentViewMode::ReadMode => cat.translate("view.readMode"),
            DocumentViewMode::PrintPreview => cat.translate("view.printPreview"),
        };

        let zoom_pct = (state.session.zoom() * 100.0).round().clamp(20.0, 600.0) as u32;
        let zoom_label = format!("{zoom_pct}%");
        let zoom_aria_label = cat
            .format("zoom.ariaLabel", &[("label", zoom_label.as_str())])
            .unwrap_or_else(|_| zoom_label.clone());
        let edition_badges = state
            .edition_hooks
            .status_badges(&state.session, &state.profile);

        Self {
            page_label,
            word_count_label,
            word_count_words: words.words,
            selection_words: words.selection_words,
            has_selection: words.has_selection,
            language_label,
            track_revisions,
            track_changes_label,
            view_mode,
            page_spread_mode,
            view_mode_label,
            chrome_mode_label,
            chrome_mode,
            zoom_pct,
            zoom_label,
            zoom_aria_label,
            edition_badges,
        }
    }
}

/// Callback executed when clicking the page indicator in the status bar.
pub type OpenPagesNavCallback = Rc<dyn Fn(&mut Window, &mut App)>;

// Display bounds are logical pixels. Compare the physical pixel count so
// rotating a monitor or resizing the window cannot change the threshold.
fn above_full_hd(width: f32, height: f32, scale: f32) -> bool {
    let w = (width * scale).round();
    let h = (height * scale).round();
    scale > 0.0 && w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 && w * h > 1920.0 * 1080.0
}

pub(super) fn enlarge_for_display(window: &Window, cx: &App) -> bool {
    window.display(cx).is_some_and(|display| {
        let size = display.bounds().size;
        above_full_hd(size.width.into(), size.height.into(), window.scale_factor())
    })
}

/// Arguments passed to [`render_status_bar`].
pub struct StatusBarRenderProps<'a> {
    pub enlarged: bool,
    pub state: &'a DocumentWindowState,
    pub model: &'a StatusBarModel,
    pub zoom_slider: &'a Entity<SliderState>,
    pub focus_handle: Option<&'a FocusHandle>,
    pub tokens: ChromeUiTokens,
    pub on_slot: SlotDispatcher,
    pub on_click_page: OpenPagesNavCallback,
    pub on_edition_action: EditionActionDispatcher,
    pub help_registry: Option<&'a HelpHitRegistry>,
}

impl StatusBarRenderProps<'_> {
    fn button_size(&self) -> gpui_kit::component::Size {
        if self.enlarged {
            gpui_kit::component::Size::Medium
        } else {
            gpui_kit::component::Size::XSmall
        }
    }
}

/// Renders the bottom Status Bar with RTL-aware layout (`Page X of Y`, Word Count, Language, Mode, Zoom).
#[must_use]
pub fn render_status_bar(props: &StatusBarRenderProps<'_>, cx: &App) -> AnyElement {
    let locale: Locale = props.state.session.locale();
    let cat = catalog(locale);
    let wc_slot =
        HostChromeRouter::slot_state(&props.state.session, &props.state.chrome, "tools.wordCount");
    let lang_slot =
        HostChromeRouter::slot_state(&props.state.session, &props.state.chrome, "tools.language");
    let mode_slot = HostChromeRouter::slot_state(
        &props.state.session,
        &props.state.chrome,
        "view.chrome_mode",
    );

    let on_page = Rc::clone(&props.on_click_page);
    let on_wc = Rc::clone(&props.on_slot);
    let on_lang = Rc::clone(&props.on_slot);
    let on_mode = Rc::clone(&props.on_slot);

    let left_cluster = h_flex()
        .flex_row_dir(cx)
        .flex_none()
        .gap_2()
        .items_center()
        .child(
            Button::new("status-bar-page-btn")
                .label(props.model.page_label.clone())
                .with_size(props.button_size())
                .ghost()
                .tooltip(cat.translate("editor.documentViewport"))
                .on_click(move |_, window, cx| on_page(window, cx)),
        )
        .child(
            Button::new("status-bar-word-count-btn")
                .label(props.model.word_count_label.clone())
                .with_size(props.button_size())
                .ghost()
                .disabled(!wc_slot.enabled)
                .tooltip(if wc_slot.enabled {
                    cat.translate("desktop.wordCountTitle")
                } else {
                    wc_slot.disabled_reason
                })
                .on_click(move |_, window, cx| on_wc("tools.wordCount", None, window, cx)),
        )
        .when(
            props
                .state
                .chrome
                .feature_visibility
                .is_enabled(FeatureGroup::MultiLanguage),
            |row| {
                row.child(
                    Button::new("status-bar-language-btn")
                        .icon(lucide_15_icon(IconName::Globe))
                        .label(props.model.language_label.clone())
                        .with_size(props.button_size())
                        .ghost()
                        .disabled(!lang_slot.enabled)
                        .tooltip(if lang_slot.enabled {
                            cat.translate("proofing.language")
                        } else {
                            lang_slot.disabled_reason
                        })
                        .on_click(move |_, window, cx| on_lang("tools.language", None, window, cx)),
                )
            },
        )
        .when(
            props.model.track_revisions
                && props
                    .state
                    .chrome
                    .feature_visibility
                    .is_enabled(FeatureGroup::Reviewing),
            |row| row.child(render_track_changes_indicator(props)),
        )
        .when(!props.model.edition_badges.is_empty(), |mut row| {
            for badge in &props.model.edition_badges {
                let on_ed = Rc::clone(&props.on_edition_action);
                let action_id = badge.action_id.clone();
                let mut btn = Button::new(gpui_kit::SharedString::from(format!(
                    "status-bar-edition-{}",
                    badge.id
                )))
                .label(badge.label.clone())
                .with_size(props.button_size())
                .ghost()
                .tooltip(badge.tooltip.clone());
                if let Some(aid) = action_id {
                    btn = btn.on_click(move |_, window, cx| on_ed(aid.clone(), window, cx));
                } else {
                    btn = btn.disabled(true);
                }
                row = row.child(btn);
            }
            row
        });

    let right_cluster = h_flex()
        .flex_row_dir(cx)
        .flex_none()
        .gap_1p5()
        .items_center()
        .child(render_status_bar_view_switcher(props, cat, cx))
        .child(
            Button::new("status-bar-chrome-mode-btn")
                .label(props.model.chrome_mode_label.clone())
                .with_size(props.button_size())
                .outline()
                .disabled(!mode_slot.enabled)
                .tooltip(cat.translate("desktop.chromeModeToggle"))
                .on_click(move |_, window, cx| on_mode("view.chrome_mode", None, window, cx)),
        )
        .child(render_status_bar_zoom_controls(props, cat, cx));

    let status_bar_label: gpui_kit::SharedString = cat.translate("a11y.landmarkStatusBar").into();
    h_flex()
        .id("rocx-status-bar")
        .relative()
        .role(Role::Status)
        .aria_label(status_bar_label.clone())
        .when_some(props.focus_handle, |el, fh| el.track_focus(fh))
        .flex_none()
        .w_full()
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .px_3()
        .overflow_x_scroll()
        // The regular content is 1.25 rem plus 0.5 rem of vertical padding.
        // Leave the separator at one pixel at either size.
        .when_else(
            props.enlarged,
            |bar| bar.py(gpui_kit::rems(0.3125)),
            |bar| bar.py_1(),
        )
        .border_t_1()
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.status_bar_bg)
        .child(left_cluster)
        .child(right_cluster)
        .when_some(props.help_registry, |el, reg| {
            let reg = reg.clone();
            el.child(
                canvas(
                    move |bounds, _, _| {
                        reg.record(
                            bounds,
                            HelpTarget::StatusBar,
                            HELP_PRIORITY_CONTAINER,
                            status_bar_label.clone(),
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

fn lucide_15_icon(icon: IconName) -> Icon {
    Icon::default().path(lucide_icon_15px_path(icon))
}

fn slot_button_tooltip(state: &rocx_commands::SlotState, enabled_label: String) -> String {
    if state.enabled {
        enabled_label
    } else {
        state.disabled_reason.clone()
    }
}

fn render_status_bar_slot_icon_btn(
    props: &StatusBarRenderProps<'_>,
    btn_id: &'static str,
    slot_id: &'static str,
    tooltip_label: String,
) -> AnyElement {
    let slot = HostChromeRouter::slot_state(&props.state.session, &props.state.chrome, slot_id);
    let on_slot = Rc::clone(&props.on_slot);
    Button::new(btn_id)
        .icon(lucide_15_icon(slot_icon(slot_id)))
        .with_size(props.button_size())
        .compact()
        .selected(slot.active)
        .when(slot.active, |b| b.primary())
        .when(!slot.active, |b| b.ghost())
        .disabled(!slot.enabled)
        .tooltip(slot_button_tooltip(&slot, tooltip_label))
        .on_click(move |_, window, cx| on_slot(slot_id, None, window, cx))
        .into_any_element()
}

fn render_status_bar_view_switcher(
    props: &StatusBarRenderProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .gap_0p5()
        .items_center()
        .child(render_status_bar_slot_icon_btn(
            props,
            "status-bar-view-read-mode-btn",
            "view.readMode",
            cat.translate("view.readMode"),
        ))
        .child(render_status_bar_slot_icon_btn(
            props,
            "status-bar-view-print-layout-btn",
            "view.printLayout",
            cat.translate("view.printLayout"),
        ))
        .child(render_status_bar_slot_icon_btn(
            props,
            "status-bar-view-web-layout-btn",
            "view.webLayout",
            cat.translate("view.webLayout"),
        ))
        .child(render_status_bar_slot_icon_btn(
            props,
            "status-bar-spread-single-btn",
            "view.singlePage",
            cat.translate("view.singlePage"),
        ))
        .child(render_status_bar_slot_icon_btn(
            props,
            "status-bar-spread-multi-btn",
            "view.multiPage",
            cat.translate("view.multiPage"),
        ))
        .when(
            props
                .state
                .chrome
                .feature_visibility
                .is_enabled(FeatureGroup::LargeDocuments),
            |row| {
                row.child(render_status_bar_slot_icon_btn(
                    props,
                    "status-bar-spread-book-btn",
                    "view.bookView",
                    cat.translate("view.bookView"),
                ))
            },
        )
        .child(render_status_bar_slot_icon_btn(
            props,
            "status-bar-dark-canvas-btn",
            "view.darkCanvas",
            cat.translate("view.darkCanvas"),
        ))
        .into_any_element()
}

fn render_status_bar_zoom_controls(
    props: &StatusBarRenderProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let fit_width_slot = HostChromeRouter::slot_state(
        &props.state.session,
        &props.state.chrome,
        "view.zoom_fit_width",
    );
    let fit_page_slot = HostChromeRouter::slot_state(
        &props.state.session,
        &props.state.chrome,
        "view.zoom_fit_page",
    );
    let zoom_out_slot =
        HostChromeRouter::slot_state(&props.state.session, &props.state.chrome, "view.zoom_out");
    let zoom_in_slot =
        HostChromeRouter::slot_state(&props.state.session, &props.state.chrome, "view.zoom_in");
    let zoom_slot =
        HostChromeRouter::slot_state(&props.state.session, &props.state.chrome, "view.zoom");

    let on_fit_w = Rc::clone(&props.on_slot);
    let on_fit_p = Rc::clone(&props.on_slot);
    let on_zout = Rc::clone(&props.on_slot);
    let on_zin = Rc::clone(&props.on_slot);

    h_flex()
        .flex_row_dir(cx)
        .gap_1()
        .items_center()
        .child(
            Button::new("status-bar-zoom-fit-width-btn")
                .icon(lucide_15_icon(IconName::MoveHorizontal))
                .with_size(props.button_size())
                .ghost()
                .compact()
                .disabled(!fit_width_slot.enabled)
                .tooltip(slot_button_tooltip(
                    &fit_width_slot,
                    cat.translate("zoom.fitWidth"),
                ))
                .on_click(move |_, window, cx| on_fit_w("view.zoom_fit_width", None, window, cx)),
        )
        .child(
            Button::new("status-bar-zoom-fit-page-btn")
                .icon(lucide_15_icon(IconName::Maximize2))
                .with_size(props.button_size())
                .ghost()
                .compact()
                .disabled(!fit_page_slot.enabled)
                .tooltip(slot_button_tooltip(
                    &fit_page_slot,
                    cat.translate("zoom.fitPage"),
                ))
                .on_click(move |_, window, cx| on_fit_p("view.zoom_fit_page", None, window, cx)),
        )
        .child(
            Button::new("status-bar-zoom-out-btn")
                .icon(lucide_15_icon(IconName::ZoomOut))
                .with_size(props.button_size())
                .ghost()
                .compact()
                .disabled(!zoom_out_slot.enabled)
                .tooltip(slot_button_tooltip(
                    &zoom_out_slot,
                    cat.translate("zoom.zoomOut"),
                ))
                .on_click(move |_, window, cx| on_zout("view.zoom_out", None, window, cx)),
        )
        .child(
            div().w(px(108.0)).child(
                Slider::new(props.zoom_slider)
                    .horizontal()
                    .disabled(!zoom_slot.enabled),
            ),
        )
        .child(
            Button::new("status-bar-zoom-in-btn")
                .icon(lucide_15_icon(IconName::ZoomIn))
                .with_size(props.button_size())
                .ghost()
                .compact()
                .disabled(!zoom_in_slot.enabled)
                .tooltip(slot_button_tooltip(
                    &zoom_in_slot,
                    cat.translate("zoom.zoomIn"),
                ))
                .on_click(move |_, window, cx| on_zin("view.zoom_in", None, window, cx)),
        )
        .child(render_zoom_preset_dropdown(props, cat, zoom_slot.enabled))
        .into_any_element()
}

fn render_zoom_preset_dropdown(
    props: &StatusBarRenderProps<'_>,
    cat: &Catalog,
    enabled: bool,
) -> AnyElement {
    let current_zoom = props.state.session.zoom();
    let on_preset = Rc::clone(&props.on_slot);
    let fit_width_label = cat.translate("zoom.fitWidth");
    let fit_page_label = cat.translate("zoom.fitPage");
    let optimal_label = cat.translate("zoom.optimal");

    let btn = Button::new("status-bar-zoom-pct-btn")
        .label(props.model.zoom_label.clone())
        .icon(lucide_15_icon(IconName::ChevronDown))
        .with_size(props.button_size())
        .ghost()
        .disabled(!enabled)
        .tooltip(format!(
            "{} — {}",
            props.model.zoom_aria_label,
            cat.translate("zoom.presets")
        ));

    if !enabled {
        return btn.into_any_element();
    }

    btn.dropdown_menu_with_anchor(Anchor::BottomRight, move |mut menu: PopupMenu, _, _| {
        for (factor, lbl) in zoom_presets() {
            let checked = ((factor - current_zoom).abs() * 100.0) < 0.5;
            let d = Rc::clone(&on_preset);
            let val = json!(*factor);
            menu = menu.item(
                PopupMenuItem::new((*lbl).to_owned())
                    .checked(checked)
                    .on_click(move |_, window, cx| {
                        d("view.zoom", Some(val.clone()), window, cx);
                    }),
            );
        }
        let d_fw = Rc::clone(&on_preset);
        let d_fp = Rc::clone(&on_preset);
        let d_opt = Rc::clone(&on_preset);
        menu.separator()
            .item(
                PopupMenuItem::new(fit_width_label.clone()).on_click(move |_, window, cx| {
                    d_fw("view.zoom_fit_width", None, window, cx);
                }),
            )
            .item(
                PopupMenuItem::new(fit_page_label.clone()).on_click(move |_, window, cx| {
                    d_fp("view.zoom_fit_page", None, window, cx);
                }),
            )
            .item(
                PopupMenuItem::new(optimal_label.clone()).on_click(move |_, window, cx| {
                    d_opt("view.zoom_optimal", None, window, cx);
                }),
            )
    })
    .into_any_element()
}

fn render_track_changes_indicator(props: &StatusBarRenderProps<'_>) -> AnyElement {
    let tc_slot = HostChromeRouter::slot_state(
        &props.state.session,
        &props.state.chrome,
        "review.track_changes",
    );
    let on_tc = Rc::clone(&props.on_slot);
    let tip = if tc_slot.enabled {
        props.model.track_changes_label.clone()
    } else {
        tc_slot.disabled_reason
    };
    Button::new("status-bar-track-changes-btn")
        .icon(lucide_15_icon(IconName::FilePenLine))
        .label(props.model.track_changes_label.clone())
        .with_size(props.button_size())
        .outline()
        .selected(true)
        .disabled(!tc_slot.enabled)
        .tooltip(tip)
        .on_click(move |_, window, cx| {
            on_tc("review.track_changes", None, window, cx);
        })
        .into_any_element()
}

#[cfg(test)]
mod tests;
