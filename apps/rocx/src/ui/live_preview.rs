#![forbid(unsafe_code)]

//! Non-destructive live hover preview builder and state for Styles, Fonts, Colors, and Themes (`L7`).

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::{App, Window};
use rocx_commands::{DocumentSelection, EditorSession, SessionConfig, execute_slot};
use rocx_contracts::DocumentViewMode;
use rocx_fonts::DiscoveryMode;
use rocx_layout::{CaretPosition, DocumentLayout, LayoutOptions, layout_document_full};
use rocx_store::{OoxmlPackage, StyleKind, get_style, ops::find_element_in_part};
use serde_json::{Value, json};

/// Hover debounce interval before laying out a live preview (`~40 ms`).
pub const LIVE_PREVIEW_DEBOUNCE_MS: u64 = 40;

/// Target formatting change temporarily previewed on pointer hover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LivePreviewTarget {
    Style { style_id: String },
    FontFamily { family: String },
    TextColor { hex: Option<String> },
    HighlightColor { color: Option<String> },
    ThemePreset { preset_id: String },
    ThemeColorScheme { scheme_id: String },
    ThemeFontScheme { scheme_id: String },
}

/// UI hover action emitted by ribbon/sidebar/menu items for live previewing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LivePreviewAction {
    HoverEnter(LivePreviewTarget),
    HoverLeave(LivePreviewTarget),
    Clear,
}

/// Shared callback dispatched by hoverable UI controls to drive [`LivePreviewState`].
pub type LivePreviewDispatcher = Rc<dyn Fn(LivePreviewAction, &mut Window, &mut App)>;

/// Ephemeral canvas override state for non-destructive live hover previews.
#[derive(Debug, Default)]
pub struct LivePreviewState {
    pub active_target: Option<LivePreviewTarget>,
    pub preview_package: Option<Arc<OoxmlPackage>>,
    pub preview_layout: Option<Arc<DocumentLayout>>,
    pub preview_generation: u64,
}

impl LivePreviewState {
    /// Returns `true` when an active preview package and layout override the canvas.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active_target.is_some()
            && self.preview_package.is_some()
            && self.preview_layout.is_some()
    }

    /// Clears the active preview override and returns `true` if a preview had been active.
    pub fn clear(&mut self) -> bool {
        let was_active = self.is_active() || self.active_target.is_some();
        self.active_target = None;
        self.preview_package = None;
        self.preview_layout = None;
        if was_active {
            self.preview_generation = self.preview_generation.saturating_add(1);
        }
        was_active
    }

    /// Computes and activates a non-destructive preview for `target` without mutating `session`.
    pub fn apply(&mut self, session: &EditorSession, target: LivePreviewTarget) -> bool {
        if self.active_target.as_ref() == Some(&target) && self.is_active() {
            return false;
        }
        let Some(pkg) = build_live_preview_package(session, &target) else {
            return self.clear();
        };
        let options = LayoutOptions {
            document_filename: None,
            reference_datetime: None,
            field_overrides: BTreeMap::new(),
            default_section_size: None,
            default_section_margins: None,
            markup_mode: session.markup_mode(),
            markup_filter: session.markup_filter().clone(),
            view_mode: session.view_mode(),
            viewport_width_pt: session.viewport_width_pt().map(f64::from),
            paragraph_composer: None,
            ..LayoutOptions::default()
        };
        let Ok(layout) = layout_document_full(&pkg, session.measurer(), None, &options) else {
            return self.clear();
        };
        self.preview_generation = self.preview_generation.saturating_add(1);
        self.active_target = Some(target);
        self.preview_package = Some(Arc::new(pkg));
        self.preview_layout = Some(Arc::new(layout));
        true
    }
}

/// Returns `true` when `mode` renders document page tiles eligible for live hover preview.
#[must_use]
pub const fn supports_live_preview_view_mode(mode: DocumentViewMode) -> bool {
    matches!(
        mode,
        DocumentViewMode::PrintLayout | DocumentViewMode::WebLayout | DocumentViewMode::Draft
    )
}

/// Pure hover-debounce and cancellation state machine for live hover previews.
#[derive(Debug, Default)]
pub struct LivePreviewController {
    pub state: LivePreviewState,
    pub pending_seq: u64,
    pub pending_target: Option<LivePreviewTarget>,
}

impl LivePreviewController {
    /// Returns the active preview generation when `view_mode` displays canvas tiles and preview is active.
    #[must_use]
    pub const fn active_preview_generation(&self, view_mode: DocumentViewMode) -> Option<u64> {
        if supports_live_preview_view_mode(view_mode) && self.state.is_active() {
            Some(self.state.preview_generation)
        } else {
            None
        }
    }

    /// Arms a debounced hover preview for `target`, returning the sequence token when a timer should be spawned.
    pub fn arm_hover(
        &mut self,
        target: LivePreviewTarget,
        view_mode: DocumentViewMode,
    ) -> Option<u64> {
        if !supports_live_preview_view_mode(view_mode) {
            return None;
        }
        if self.state.active_target.as_ref() == Some(&target) && self.pending_target.is_none() {
            return None;
        }
        if self.pending_target.as_ref() == Some(&target) {
            return None;
        }
        self.pending_seq = self.pending_seq.wrapping_add(1);
        self.pending_target = Some(target);
        Some(self.pending_seq)
    }

    /// Commits a debounced hover preview if `seq` is still current and `session.view_mode()` supports previewing.
    pub fn commit_debounced(
        &mut self,
        seq: u64,
        session: &EditorSession,
        target: LivePreviewTarget,
    ) -> bool {
        if self.pending_seq != seq {
            return false;
        }
        self.pending_target = None;
        if !supports_live_preview_view_mode(session.view_mode()) {
            self.state.clear();
            return false;
        }
        self.state.apply(session, target)
    }

    /// Unconditionally cancels pending debounce and clears active preview state.
    pub fn clear_all(&mut self) -> (bool, bool) {
        self.pending_seq = self.pending_seq.wrapping_add(1);
        let cancelled_pending = self.pending_target.take().is_some();
        let cleared_active = self.state.clear();
        (cancelled_pending, cleared_active)
    }

    /// Clears hover preview when leaving `target` without cancelling a different pending hover target.
    pub fn clear_if_target(&mut self, target: &LivePreviewTarget) -> (bool, bool) {
        let should_cancel_pending = self.pending_target.as_ref() == Some(target)
            || (self.pending_target.is_none() && self.state.active_target.as_ref() == Some(target));
        let cancelled_pending = if should_cancel_pending {
            self.pending_seq = self.pending_seq.wrapping_add(1);
            self.pending_target = None;
            true
        } else {
            false
        };
        let cleared_active = if self.state.active_target.as_ref() == Some(target) {
            self.state.clear()
        } else {
            false
        };
        (cancelled_pending, cleared_active)
    }
}

fn build_transient_preview_session(session: &EditorSession) -> Option<EditorSession> {
    let config = SessionConfig {
        document_id: None,
        font_registry: Some(Arc::clone(session.fonts_arc())),
        discovery_mode: DiscoveryMode::BundledOnly,
        format_registry: None,
        locale: session.locale(),
        chrome_mode: session.chrome_mode(),
        view_mode: session.view_mode(),
        page_spread_mode: session.page_spread_mode(),
        hide_whitespace: session.hide_whitespace(),
        ui_theme_preference: session.ui_theme_preference(),
        dark_canvas: session.dark_canvas(),
        show_gridlines: session.show_gridlines(),
        snap_to_grid: session.snap_to_grid(),
        show_baseline_grid: session.show_baseline_grid(),
        show_boundaries: session.show_boundaries(),
        grid_config: session.grid_config(),
        zoom: session.zoom(),
        ui_scale: session.ui_scale(),
        show_style_spotlight: session.show_style_spotlight(),
        show_language_tags: session.show_language_tags(),
        ribbon_collapsed: session.ribbon_collapsed(),
        word_count_method: session.word_count_method(),
        allow_autorecover: false,
        recovery: None,
        reference_datetime: None,
        resource_limits: *session.resource_limits(),
        sandbox: session.sandbox().clone(),
        author: session.author().clone(),
        date_override: None,
        markup_mode: session.markup_mode(),
        markup_filter: session.markup_filter().clone(),
        version_store: None,
        sandbox_loader: Some(Arc::clone(session.sandbox_loader())),
        security_providers: None,
        ..SessionConfig::default()
    };
    let mut tmp = EditorSession::from_package(session.package().clone(), None, config).ok()?;
    tmp.set_viewport_width_pt(session.viewport_width_pt().map(f64::from));
    let _ = tmp.set_selection(session.selection().clone());
    Some(tmp)
}

fn is_preview_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn find_word_span_utf16(text: &str, caret_utf16: u32) -> Option<(u32, u32)> {
    let mut utf16_pos = 0_u32;
    let mut span_start: Option<u32> = None;

    for ch in text.chars() {
        let len16 = ch.len_utf16() as u32;
        if is_preview_word_char(ch) {
            if span_start.is_none() {
                span_start = Some(utf16_pos);
            }
        } else if let Some(start) = span_start.take()
            && caret_utf16 >= start
            && caret_utf16 <= utf16_pos
        {
            return Some((start, utf16_pos));
        }
        utf16_pos = utf16_pos.saturating_add(len16);
    }

    if let Some(start) = span_start
        && caret_utf16 >= start
        && caret_utf16 <= utf16_pos
    {
        return Some((start, utf16_pos));
    }
    None
}

fn expand_collapsed_selection_to_word(session: &mut EditorSession) {
    if !session.selection().is_collapsed() {
        return;
    }
    let caret = session.selection().focus();
    let story = session.selection().story().clone();
    let Some(part) = session.package().part(&caret.part_id) else {
        return;
    };
    let Some(para) = find_element_in_part(part, caret.paragraph_id) else {
        return;
    };
    let text = session.project_paragraph_text(para);
    let Some((start, end)) = find_word_span_utf16(&text, caret.utf16_offset) else {
        return;
    };
    if start >= end {
        return;
    }
    let anchor = CaretPosition {
        part_id: caret.part_id.clone(),
        paragraph_id: caret.paragraph_id,
        utf16_offset: start,
    };
    let focus = CaretPosition {
        part_id: caret.part_id,
        paragraph_id: caret.paragraph_id,
        utf16_offset: end,
    };
    if let Ok(sel) = DocumentSelection::new(story, anchor, focus) {
        let _ = session.set_selection(sel);
    }
}

fn apply_target_to_transient_session(
    tmp: &mut EditorSession,
    target: &LivePreviewTarget,
) -> Option<()> {
    match target {
        LivePreviewTarget::Style { style_id } => {
            if get_style(tmp.package(), style_id)
                .is_some_and(|def| def.kind == StyleKind::Character)
                || style_id == "DefaultParagraphFont"
            {
                expand_collapsed_selection_to_word(tmp);
            }
            execute_slot(tmp, "styles.gallery", Some(Value::String(style_id.clone()))).ok()?;
        }
        LivePreviewTarget::FontFamily { family } => {
            expand_collapsed_selection_to_word(tmp);
            execute_slot(tmp, "font.family", Some(Value::String(family.clone()))).ok()?;
        }
        LivePreviewTarget::TextColor { hex } => {
            expand_collapsed_selection_to_word(tmp);
            let payload = match hex {
                Some(h) => Value::String(h.clone()),
                None => json!({}),
            };
            execute_slot(tmp, "text.color", Some(payload)).ok()?;
        }
        LivePreviewTarget::HighlightColor { color } => {
            expand_collapsed_selection_to_word(tmp);
            let payload = Value::String(color.clone().unwrap_or_else(|| "none".to_owned()));
            execute_slot(tmp, "text.highlight", Some(payload)).ok()?;
        }
        LivePreviewTarget::ThemePreset { preset_id } => {
            execute_slot(tmp, "design.themes", Some(Value::String(preset_id.clone()))).ok()?;
        }
        LivePreviewTarget::ThemeColorScheme { scheme_id } => {
            execute_slot(tmp, "design.colors", Some(Value::String(scheme_id.clone()))).ok()?;
        }
        LivePreviewTarget::ThemeFontScheme { scheme_id } => {
            execute_slot(tmp, "design.fonts", Some(Value::String(scheme_id.clone()))).ok()?;
        }
    }
    Some(())
}

/// Builds a non-destructive preview [`OoxmlPackage`] by applying `target` on a cloned transient session.
///
/// Never mutates `session`, `session.is_dirty()`, undo/redo history, or AutoRecover.
#[must_use]
pub fn build_live_preview_package(
    session: &EditorSession,
    target: &LivePreviewTarget,
) -> Option<OoxmlPackage> {
    let mut tmp = build_transient_preview_session(session)?;
    apply_target_to_transient_session(&mut tmp, target)?;
    Some(tmp.package().clone())
}

#[cfg(test)]
mod tests;
