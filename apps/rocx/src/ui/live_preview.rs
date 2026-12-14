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
mod tests {
    use rocx_commands::{
        CommandRequest, DocumentSelection, EditorSession, SessionConfig, execute_slot,
    };
    use rocx_contracts::CommandId;
    use rocx_layout::{
        CaretPosition, CompatibilityProfile, HighlightColor, StyleCascade, ThemeCatalog,
    };
    use rocx_store::{
        OoxmlElement, OoxmlNode, OoxmlPackage, StoryScope, canonical_ooxml_hash,
        embedded_default_normal_dotx, new_document_from_template,
    };
    use serde_json::json;

    use super::{LivePreviewState, LivePreviewTarget, build_live_preview_package};

    fn make_session_with_text(text: &str, select_all: bool) -> EditorSession {
        let pkg = new_document_from_template(&embedded_default_normal_dotx(), None, true)
            .expect("doc from template");
        let mut setup =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("setup");
        setup
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").expect("cmd"),
                json!({ "text": text }),
            ))
            .expect("insert text");
        let clean_pkg = setup.package().clone();
        let mut session = EditorSession::from_package(clean_pkg, None, SessionConfig::default())
            .expect("session");
        let part_id = session.package().main_part_id().clone();
        let para_id = session
            .package()
            .main_part()
            .root
            .children
            .iter()
            .find_map(|n| n.as_element().filter(|e| e.is_wml("body")))
            .and_then(|body| {
                body.children
                    .iter()
                    .find_map(|n| n.as_element().filter(|e| e.is_wml("p")))
            })
            .expect("first para")
            .id;
        let sel = if select_all {
            let end_off = text.encode_utf16().count() as u32;
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: para_id,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id,
                    paragraph_id: para_id,
                    utf16_offset: end_off,
                },
            )
            .expect("range selection")
        } else {
            DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id,
                    paragraph_id: para_id,
                    utf16_offset: 1,
                },
            )
        };
        session.set_selection(sel).expect("set selection");
        session
    }

    fn first_paragraph(pkg: &OoxmlPackage) -> &OoxmlElement {
        pkg.main_part()
            .root
            .children
            .iter()
            .find_map(|n| n.as_element().filter(|e| e.is_wml("body")))
            .and_then(|body| {
                body.children
                    .iter()
                    .find_map(|n| n.as_element().filter(|e| e.is_wml("p")))
            })
            .expect("first paragraph")
    }

    fn first_run_element(para: &OoxmlElement) -> &OoxmlElement {
        para.children
            .iter()
            .find_map(|n| match n {
                OoxmlNode::Element(el) if el.is_wml("r") => Some(el),
                _ => None,
            })
            .expect("first run")
    }

    fn first_para_ppr_and_style(para: &OoxmlElement) -> (Option<&str>, Option<&OoxmlElement>) {
        let ppr = para
            .children
            .iter()
            .find_map(|n| n.as_element().filter(|e| e.is_wml("pPr")));
        let style_id = ppr.and_then(|p| {
            p.children
                .iter()
                .find_map(|n| n.as_element().filter(|e| e.is_wml("pStyle")))
                .and_then(|e| e.wml_attr("val"))
        });
        (style_id, ppr.map(|v| &**v))
    }

    fn first_run_rpr_and_style(para: &OoxmlElement) -> (Option<&str>, Option<&OoxmlElement>) {
        let run = first_run_element(para);
        let rpr = run
            .children
            .iter()
            .find_map(|n| n.as_element().filter(|e| e.is_wml("rPr")));
        let r_style = rpr.and_then(|r| {
            r.children
                .iter()
                .find_map(|n| n.as_element().filter(|e| e.is_wml("rStyle")))
                .and_then(|e| e.wml_attr("val"))
        });
        (r_style, rpr.map(|v| &**v))
    }

    #[test]
    fn live_hover_preview_applies_style_font_color_without_mutating_session_or_undo() {
        let session = make_session_with_text("Hello world", true);
        let undo_cmd = CommandId::new("edit.undo").expect("undo cmd");
        let before_digest = canonical_ooxml_hash(session.package().main_part());
        let before_dirty = session.lifecycle().dirty;
        let before_can_undo = session.can_execute(&undo_cmd).enabled;
        assert!(!before_dirty);
        assert!(!before_can_undo);

        // 1. Style preview
        let style_pkg = build_live_preview_package(
            &session,
            &LivePreviewTarget::Style {
                style_id: "Heading1".to_owned(),
            },
        )
        .expect("style preview");
        let theme = ThemeCatalog::from_package(&style_pkg);
        let compat = CompatibilityProfile::from_package(&style_pkg);
        let cascade = StyleCascade::from_package(&style_pkg, &theme, &compat);
        let (p_style_id, ppr) = first_para_ppr_and_style(first_paragraph(&style_pkg));
        let resolved_para = cascade.resolve_paragraph(p_style_id, ppr, None);
        assert_eq!(resolved_para.style_id.as_deref(), Some("Heading1"));

        // 2. FontFamily preview (including collapsed caret word preview)
        let font_pkg = build_live_preview_package(
            &session,
            &LivePreviewTarget::FontFamily {
                family: "Georgia".to_owned(),
            },
        )
        .expect("font preview");
        let f_theme = ThemeCatalog::from_package(&font_pkg);
        let f_compat = CompatibilityProfile::from_package(&font_pkg);
        let f_cascade = StyleCascade::from_package(&font_pkg, &f_theme, &f_compat);
        let f_para = first_paragraph(&font_pkg);
        let (f_ps, f_ppr) = first_para_ppr_and_style(f_para);
        let f_p_style = f_cascade.resolve_paragraph(f_ps, f_ppr, None);
        let (f_rs, f_rpr) = first_run_rpr_and_style(f_para);
        let f_run = f_cascade.resolve_run(&f_p_style.default_run_style, f_rs, f_rpr);
        assert_eq!(f_run.font_family.as_deref(), Some("Georgia"));

        let collapsed_session = make_session_with_text("Hello world", false);
        let collapsed_font_pkg = build_live_preview_package(
            &collapsed_session,
            &LivePreviewTarget::FontFamily {
                family: "Georgia".to_owned(),
            },
        )
        .expect("collapsed font preview");
        let cf_theme = ThemeCatalog::from_package(&collapsed_font_pkg);
        let cf_compat = CompatibilityProfile::from_package(&collapsed_font_pkg);
        let cf_cascade = StyleCascade::from_package(&collapsed_font_pkg, &cf_theme, &cf_compat);
        let cf_para = first_paragraph(&collapsed_font_pkg);
        let (cf_ps, cf_ppr) = first_para_ppr_and_style(cf_para);
        let cf_p_style = cf_cascade.resolve_paragraph(cf_ps, cf_ppr, None);
        let (cf_rs, cf_rpr) = first_run_rpr_and_style(cf_para);
        let cf_run = cf_cascade.resolve_run(&cf_p_style.default_run_style, cf_rs, cf_rpr);
        assert_eq!(cf_run.font_family.as_deref(), Some("Georgia"));

        // 3. TextColor preview
        let color_pkg = build_live_preview_package(
            &session,
            &LivePreviewTarget::TextColor {
                hex: Some("C00000".to_owned()),
            },
        )
        .expect("text color preview");
        let c_theme = ThemeCatalog::from_package(&color_pkg);
        let c_compat = CompatibilityProfile::from_package(&color_pkg);
        let c_cascade = StyleCascade::from_package(&color_pkg, &c_theme, &c_compat);
        let c_para = first_paragraph(&color_pkg);
        let (c_ps, c_ppr) = first_para_ppr_and_style(c_para);
        let c_p_style = c_cascade.resolve_paragraph(c_ps, c_ppr, None);
        let (c_rs, c_rpr) = first_run_rpr_and_style(c_para);
        let c_run = c_cascade.resolve_run(&c_p_style.default_run_style, c_rs, c_rpr);
        assert_eq!(
            c_run.color.map(|c| (c.r, c.g, c.b)),
            Some((0xC0, 0x00, 0x00))
        );

        // 4. HighlightColor preview
        let hl_pkg = build_live_preview_package(
            &session,
            &LivePreviewTarget::HighlightColor {
                color: Some("yellow".to_owned()),
            },
        )
        .expect("highlight preview");
        let h_theme = ThemeCatalog::from_package(&hl_pkg);
        let h_compat = CompatibilityProfile::from_package(&hl_pkg);
        let h_cascade = StyleCascade::from_package(&hl_pkg, &h_theme, &h_compat);
        let h_para = first_paragraph(&hl_pkg);
        let (h_ps, h_ppr) = first_para_ppr_and_style(h_para);
        let h_p_style = h_cascade.resolve_paragraph(h_ps, h_ppr, None);
        let (h_rs, h_rpr) = first_run_rpr_and_style(h_para);
        let h_run = h_cascade.resolve_run(&h_p_style.default_run_style, h_rs, h_rpr);
        assert_eq!(h_run.highlight, HighlightColor::Yellow);

        // 5. ThemePreset preview
        let theme_pkg = build_live_preview_package(
            &session,
            &LivePreviewTarget::ThemePreset {
                preset_id: "Facet".to_owned(),
            },
        )
        .expect("theme preview");
        let theme_cat = ThemeCatalog::from_package(&theme_pkg);
        assert_eq!(
            theme_cat.fonts().minor_latin.as_deref(),
            Some("Trebuchet MS")
        );
        assert_eq!(
            theme_cat.resolve_color("accent1").map(|c| (c.r, c.g, c.b)),
            Some((0x90, 0xC2, 0x26))
        );

        // Original session must remain 100% untouched
        assert_eq!(
            canonical_ooxml_hash(session.package().main_part()),
            before_digest
        );
        assert_eq!(session.lifecycle().dirty, before_dirty);
        assert_eq!(session.can_execute(&undo_cmd).enabled, before_can_undo);

        // LivePreviewState lifecycle & clear()
        let mut preview_state = LivePreviewState::default();
        assert!(!preview_state.is_active());
        assert!(preview_state.apply(
            &session,
            LivePreviewTarget::Style {
                style_id: "Heading1".to_owned(),
            },
        ));
        assert!(preview_state.is_active());
        assert!(
            preview_state
                .preview_layout
                .as_ref()
                .is_some_and(|l| !l.pages.is_empty())
        );
        assert_eq!(preview_state.preview_generation, 1);

        assert!(preview_state.clear());
        assert!(!preview_state.is_active());
        assert!(preview_state.active_target.is_none());
        assert!(preview_state.preview_package.is_none());
        assert!(preview_state.preview_layout.is_none());
    }

    #[test]
    fn live_hover_preview_guards_read_only_protection_and_invalid_targets() {
        let mut session = make_session_with_text("Protected text", true);
        let _ = execute_slot(
            &mut session,
            "review.protectDocument",
            Some(json!({ "edit": "readOnly", "enforced": true })),
        );
        assert!(
            build_live_preview_package(
                &session,
                &LivePreviewTarget::FontFamily {
                    family: "Georgia".to_owned(),
                },
            )
            .is_none()
        );
        assert!(
            build_live_preview_package(
                &session,
                &LivePreviewTarget::Style {
                    style_id: "Heading1".to_owned(),
                },
            )
            .is_none()
        );

        let editable = make_session_with_text("Editable", true);
        let cleared_color =
            build_live_preview_package(&editable, &LivePreviewTarget::TextColor { hex: None });
        assert!(cleared_color.is_some());
        let cleared_hl = build_live_preview_package(
            &editable,
            &LivePreviewTarget::HighlightColor { color: None },
        );
        assert!(cleared_hl.is_some());
        let color_scheme_pkg = build_live_preview_package(
            &editable,
            &LivePreviewTarget::ThemeColorScheme {
                scheme_id: "Facet".to_owned(),
            },
        )
        .expect("color scheme");
        assert_eq!(
            ThemeCatalog::from_package(&color_scheme_pkg)
                .resolve_color("accent1")
                .map(|c| (c.r, c.g, c.b)),
            Some((0x90, 0xC2, 0x26))
        );
        let font_scheme_pkg = build_live_preview_package(
            &editable,
            &LivePreviewTarget::ThemeFontScheme {
                scheme_id: "Facet".to_owned(),
            },
        )
        .expect("font scheme");
        assert_eq!(
            ThemeCatalog::from_package(&font_scheme_pkg)
                .fonts()
                .minor_latin
                .as_deref(),
            Some("Trebuchet MS")
        );

        assert!(
            build_live_preview_package(
                &editable,
                &LivePreviewTarget::Style {
                    style_id: "NoSuchStyleXYZ".to_owned(),
                },
            )
            .is_none()
        );
        assert!(
            build_live_preview_package(
                &editable,
                &LivePreviewTarget::ThemePreset {
                    preset_id: "NoSuchThemeXYZ".to_owned(),
                },
            )
            .is_none()
        );
    }

    #[test]
    fn live_hover_preview_deduplicates_state_handles_utf16_words_and_empty_paragraphs() {
        assert_eq!(super::find_word_span_utf16("😀 hello", 0), None);
        assert_eq!(super::find_word_span_utf16("😀 hello", 4), Some((3, 8)));
        assert_eq!(super::find_word_span_utf16("a   b", 2), None);
        assert_eq!(super::find_word_span_utf16("", 0), None);

        let session = make_session_with_text("Hello world", false);
        let mut preview = LivePreviewState::default();
        let t1 = LivePreviewTarget::FontFamily {
            family: "Georgia".to_owned(),
        };
        assert!(preview.apply(&session, t1.clone()));
        assert_eq!(preview.preview_generation, 1);
        assert!(
            !preview.apply(&session, t1),
            "same target must not re-layout"
        );
        assert_eq!(preview.preview_generation, 1);

        let t2 = LivePreviewTarget::TextColor {
            hex: Some("1F4E79".to_owned()),
        };
        assert!(preview.apply(&session, t2));
        assert_eq!(preview.preview_generation, 2);

        // Invalid target clears active preview cleanly.
        assert!(preview.apply(
            &session,
            LivePreviewTarget::Style {
                style_id: "MissingStyle".to_owned(),
            },
        ));
        assert!(!preview.is_active());
        assert!(!preview.clear());

        // Empty paragraph preview still produces a valid package without error.
        let empty_pkg = new_document_from_template(&embedded_default_normal_dotx(), None, true)
            .expect("empty doc");
        let empty_session =
            EditorSession::from_package(empty_pkg, None, SessionConfig::default()).expect("empty");
        assert!(
            build_live_preview_package(
                &empty_session,
                &LivePreviewTarget::FontFamily {
                    family: "Calibri".to_owned(),
                },
            )
            .is_some()
        );
    }

    #[test]
    fn live_hover_preview_leave_after_enter_preserves_new_pending_debounce_and_skips_outline() {
        use rocx_contracts::DocumentViewMode;

        use super::{LivePreviewController, supports_live_preview_view_mode};

        let mut session = make_session_with_text("Hello world", true);
        let mut ctrl = LivePreviewController::default();

        let target_a = LivePreviewTarget::Style {
            style_id: "Heading1".to_owned(),
        };
        let target_b = LivePreviewTarget::FontFamily {
            family: "Georgia".to_owned(),
        };

        // Arm and commit item A.
        let seq_a = ctrl
            .arm_hover(target_a.clone(), DocumentViewMode::PrintLayout)
            .expect("arm A");
        assert!(ctrl.commit_debounced(seq_a, &session, target_a.clone()));
        assert_eq!(ctrl.state.active_target.as_ref(), Some(&target_a));

        // Pointer moves to adjacent B: HoverEnter(B) arrives BEFORE HoverLeave(A).
        let seq_b = ctrl
            .arm_hover(target_b.clone(), DocumentViewMode::PrintLayout)
            .expect("arm B");
        let (cancelled_pending, cleared_active) = ctrl.clear_if_target(&target_a);
        assert!(
            !cancelled_pending,
            "HoverLeave(A) must NOT cancel newly armed HoverEnter(B) debounce"
        );
        assert!(
            cleared_active,
            "HoverLeave(A) should still clear stale active preview A"
        );
        assert_eq!(ctrl.pending_target.as_ref(), Some(&target_b));
        assert_eq!(ctrl.pending_seq, seq_b);
        assert!(ctrl.state.active_target.is_none());

        // B's 40 ms timer commits cleanly.
        assert!(ctrl.commit_debounced(seq_b, &session, target_b.clone()));
        assert_eq!(ctrl.state.active_target.as_ref(), Some(&target_b));
        assert!(
            ctrl.active_preview_generation(DocumentViewMode::PrintLayout)
                .is_some()
        );

        // Leaving B with no other target pending clears active preview and cancels stale task slot.
        let (cancelled_b, cleared_b) = ctrl.clear_if_target(&target_b);
        assert!(cancelled_b);
        assert!(cleared_b);
        assert!(ctrl.state.active_target.is_none());

        // Re-arm and commit B, then verify Outline short-circuits cleanly.
        let seq_b2 = ctrl
            .arm_hover(target_b.clone(), DocumentViewMode::PrintLayout)
            .expect("re-arm B");
        assert!(ctrl.commit_debounced(seq_b2, &session, target_b));
        assert!(
            ctrl.active_preview_generation(DocumentViewMode::Outline)
                .is_none()
        );

        // Outline (and PrintPreview/ReadMode) short-circuit without layout/paint work.
        assert!(!supports_live_preview_view_mode(DocumentViewMode::Outline));
        assert!(!supports_live_preview_view_mode(
            DocumentViewMode::PrintPreview
        ));
        assert!(!supports_live_preview_view_mode(DocumentViewMode::ReadMode));
        assert!(supports_live_preview_view_mode(
            DocumentViewMode::PrintLayout
        ));
        assert!(supports_live_preview_view_mode(DocumentViewMode::WebLayout));
        assert!(supports_live_preview_view_mode(DocumentViewMode::Draft));

        session.set_view_mode(DocumentViewMode::Outline);
        assert!(
            ctrl.arm_hover(target_a.clone(), DocumentViewMode::Outline)
                .is_none()
        );
        let seq_outline_check = ctrl.pending_seq;
        assert!(!ctrl.commit_debounced(seq_outline_check, &session, target_a));
    }

    #[test]
    fn live_hover_preview_clears_pending_and_active_on_mid_debounce_view_switch() {
        use rocx_contracts::DocumentViewMode;

        use super::LivePreviewController;

        let mut session = make_session_with_text("Hello world", true);
        let mut ctrl = LivePreviewController::default();
        let target_a = LivePreviewTarget::Style {
            style_id: "Heading1".to_owned(),
        };
        let target_b = LivePreviewTarget::FontFamily {
            family: "Georgia".to_owned(),
        };

        // Commit A so an active preview exists prior to switching views.
        let seq_a = ctrl
            .arm_hover(target_a.clone(), DocumentViewMode::PrintLayout)
            .expect("arm A");
        assert!(ctrl.commit_debounced(seq_a, &session, target_a.clone()));
        assert!(ctrl.state.is_active());

        // Arm hover on B in PrintLayout, then switch to Outline BEFORE the 40 ms timer fires.
        let seq_b = ctrl
            .arm_hover(target_b.clone(), DocumentViewMode::PrintLayout)
            .expect("arm B");
        assert_eq!(ctrl.pending_target.as_ref(), Some(&target_b));
        session.set_view_mode(DocumentViewMode::Outline);

        // Stale sequence must not clear active state, while matching sequence in Outline
        // must return false AND clear both pending_target and active preview state.
        assert!(!ctrl.commit_debounced(seq_b.wrapping_add(99), &session, target_b.clone()));
        assert_eq!(ctrl.pending_target.as_ref(), Some(&target_b));

        assert!(!ctrl.commit_debounced(seq_b, &session, target_b.clone()));
        assert!(
            ctrl.pending_target.is_none(),
            "commit_debounced in non-preview mode must clear pending_target"
        );
        assert!(
            !ctrl.state.is_active(),
            "commit_debounced in non-preview mode must clear stale active preview"
        );

        // Returning to PrintLayout/WebLayout/Draft must allow hovering target_b again.
        session.set_view_mode(DocumentViewMode::PrintLayout);
        let seq_b_retry = ctrl
            .arm_hover(target_b.clone(), DocumentViewMode::PrintLayout)
            .expect("re-arming B after returning to PrintLayout must succeed");
        assert!(ctrl.commit_debounced(seq_b_retry, &session, target_b.clone()));
        assert_eq!(ctrl.state.active_target.as_ref(), Some(&target_b));

        // Mid-debounce switch into ReadMode followed by WebLayout recovery works identically.
        let seq_a2 = ctrl
            .arm_hover(target_a.clone(), DocumentViewMode::WebLayout)
            .expect("arm A in WebLayout");
        session.set_view_mode(DocumentViewMode::ReadMode);
        assert!(!ctrl.commit_debounced(seq_a2, &session, target_a.clone()));
        assert!(ctrl.pending_target.is_none());
        assert!(!ctrl.state.is_active());
        session.set_view_mode(DocumentViewMode::Draft);
        assert!(ctrl.arm_hover(target_a, DocumentViewMode::Draft).is_some());
    }
}
