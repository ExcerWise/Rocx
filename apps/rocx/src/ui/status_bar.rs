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

mod status_bar_operations;
#[cfg(test)]
use self::status_bar_operations::above_full_hd;
pub(super) use self::status_bar_operations::enlarge_for_display;
pub(crate) use self::status_bar_operations::{
    active_run_at_caret, find_wml_child, resolve_caret_formatting_with_cascade, story_part_ref,
};
pub use self::status_bar_operations::{render_status_bar, resolve_caret_formatting};

const MAX_RUN_WALK_DEPTH: usize = 256;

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

#[cfg(test)]
mod tests;
