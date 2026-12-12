#![forbid(unsafe_code)]

//! Word-style Floating Selection Mini-Toolbar (`L7`).
//!
//! Appears near a non-collapsed editable text selection after pointer mouse-up and
//! auto-dismisses on typing, scrolling, `Escape`, selection collapse, dialog open,
//! Start Screen, or read-only/viewer modes (`ReadMode`, `PrintPreview`, `Outline`).

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Bounds, InteractiveElement as _, IntoElement, MouseButton, ParentElement as _,
    Point, Role, Size, StatefulInteractiveElement as _, Styled as _, canvas, div, point, px, size,
};
use rocx_commands::{EditorSession, slot_state};
use rocx_contracts::{AuthorColorIndex, DocumentViewMode};
use rocx_i18n::catalog;
use serde_json::json;

use crate::chrome_router::HostChromeRouter;
use crate::state::{ActiveDialog, DesktopChromeState, DocumentWindowState};
use crate::ui::canvas_interaction::is_canvas_read_only;
use crate::ui::help::{HELP_PRIORITY_OVERLAY, HelpHitRegistry, HelpTarget, WorkspaceHelpRegion};
use crate::ui::live_preview::LivePreviewDispatcher;
use crate::ui::slot_widgets::{
    CustomUiDispatcher, SlotDispatcher, SlotRenderContext, StyleQuickPick, active_theme_preset_ids,
    lucide_15_icon, render_projected_slot,
};
use crate::ui::status_bar::CaretResolvedFormatting;
use crate::ui::theme::ChromeUiTokens;

/// Default bounding box size (px) of the compact two-row Floating Selection Mini-Toolbar.
pub const MINI_TOOLBAR_SIZE_PX: Size<f32> = size(364.0, 76.0);

const VIEWPORT_MARGIN_PX: f32 = 8.0;
const SELECTION_GAP_PX: f32 = 10.0;

const MINI_FONT_SIZE_STEPS: &[f32] = &[
    8.0, 9.0, 10.0, 11.0, 12.0, 14.0, 16.0, 18.0, 20.0, 22.0, 24.0, 26.0, 28.0, 36.0, 48.0, 72.0,
];

/// Pure placement & visibility state machine for the Floating Selection Mini-Toolbar.
#[derive(Debug, Clone, PartialEq)]
pub struct FloatingMiniToolbarState {
    pub visible: bool,
    pub anchor_px: Point<f32>,
    pub dismissed_for_selection: bool,
}

impl Default for FloatingMiniToolbarState {
    fn default() -> Self {
        Self {
            visible: false,
            anchor_px: point(0.0, 0.0),
            dismissed_for_selection: false,
        }
    }
}

/// Returns `true` when the active session and chrome permit displaying the Floating Mini-Toolbar.
#[must_use]
pub fn can_show_mini_toolbar(session: &EditorSession, chrome: &DesktopChromeState) -> bool {
    if chrome.start_screen.visible
        || chrome.document_library.visible
        || chrome.backstage_open
        || chrome.active_dialog != ActiveDialog::None
        || is_canvas_read_only(session)
        || session.view_mode() == DocumentViewMode::Outline
    {
        return false;
    }
    let sel = session.selection();
    if sel.is_collapsed() || sel.selected_drawing().is_some() {
        return false;
    }
    slot_state(session, "text.bold").enabled
}

impl FloatingMiniToolbarState {
    /// Attempts to show the mini-toolbar after a pointer mouse-up ending a non-collapsed selection.
    pub fn show_for_selection(
        &mut self,
        session: &EditorSession,
        chrome: &DesktopChromeState,
        selection_rect_px: Bounds<f32>,
        viewport_size_px: Size<f32>,
        toolbar_size_px: Size<f32>,
    ) -> bool {
        if !can_show_mini_toolbar(session, chrome) {
            self.visible = false;
            self.dismissed_for_selection = false;
            return false;
        }
        self.anchor_px =
            compute_mini_toolbar_origin(selection_rect_px, viewport_size_px, toolbar_size_px);
        self.visible = true;
        self.dismissed_for_selection = false;
        true
    }

    /// Updates the toolbar origin if already visible and eligible; hides if no longer eligible.
    pub fn refresh_anchor(
        &mut self,
        session: &EditorSession,
        chrome: &DesktopChromeState,
        selection_rect_px: Bounds<f32>,
        viewport_size_px: Size<f32>,
        toolbar_size_px: Size<f32>,
    ) {
        self.sync_context(session, chrome);
        if self.visible {
            self.anchor_px =
                compute_mini_toolbar_origin(selection_rect_px, viewport_size_px, toolbar_size_px);
        }
    }

    /// Dismisses the mini-toolbar for the current selection.
    pub fn dismiss(&mut self) {
        self.visible = false;
        self.dismissed_for_selection = true;
    }

    /// Dismisses the mini-toolbar when the user types in the document.
    pub fn on_typing(&mut self) {
        if self.visible {
            self.dismiss();
        }
    }

    /// Dismisses the mini-toolbar when the document viewport scrolls.
    pub fn on_scroll(&mut self) {
        if self.visible {
            self.dismiss();
        }
    }

    /// Dismisses the mini-toolbar on `Escape`, returning `true` when it consumed the press.
    pub fn on_escape(&mut self) -> bool {
        if self.visible {
            self.dismiss();
            true
        } else {
            false
        }
    }

    /// Reconciles visibility with live session and chrome state (collapsing/read-only/dialogs).
    pub fn sync_context(&mut self, session: &EditorSession, chrome: &DesktopChromeState) {
        if !can_show_mini_toolbar(session, chrome) {
            self.visible = false;
            self.dismissed_for_selection = false;
        }
    }
}

/// Computes the clamped top-left origin (`Point<f32>`) for the Floating Selection Mini-Toolbar,
/// placing it above `selection_rect_px` by default and flipping below if clipped at the top.
#[must_use]
pub fn compute_mini_toolbar_origin(
    selection_rect_px: Bounds<f32>,
    viewport_size_px: Size<f32>,
    toolbar_size_px: Size<f32>,
) -> Point<f32> {
    let vp_w = finite_nonneg(viewport_size_px.width);
    let vp_h = finite_nonneg(viewport_size_px.height);
    let tb_w = finite_nonneg(toolbar_size_px.width);
    let tb_h = finite_nonneg(toolbar_size_px.height);

    let max_x = (vp_w - tb_w - VIEWPORT_MARGIN_PX).max(0.0);
    let min_x = VIEWPORT_MARGIN_PX.min(max_x);
    let raw_x = if selection_rect_px.origin.x.is_finite() {
        selection_rect_px.origin.x
    } else {
        min_x
    };
    let x = raw_x.clamp(min_x, max_x);

    let max_y = (vp_h - tb_h - VIEWPORT_MARGIN_PX).max(0.0);
    let min_y = VIEWPORT_MARGIN_PX.min(max_y);
    let sel_y = if selection_rect_px.origin.y.is_finite() {
        selection_rect_px.origin.y
    } else {
        min_y
    };
    let sel_h = finite_nonneg(selection_rect_px.size.height);

    let above_y = sel_y - tb_h - SELECTION_GAP_PX;
    let below_y = sel_y + sel_h + SELECTION_GAP_PX;
    let y = if above_y >= min_y {
        above_y.min(max_y)
    } else {
        below_y.clamp(min_y, max_y)
    };

    point(x, y)
}

fn finite_nonneg(val: f32) -> f32 {
    if val.is_finite() && val > 0.0 {
        val
    } else {
        0.0
    }
}

#[must_use]
fn step_font_size_pt(current_pt: f32, increase: bool) -> f32 {
    let safe_cur = if current_pt.is_finite() && current_pt > 0.0 {
        current_pt
    } else {
        11.0
    };
    if increase {
        MINI_FONT_SIZE_STEPS
            .iter()
            .copied()
            .find(|&step| step > safe_cur + 0.05)
            .unwrap_or_else(|| (safe_cur + 2.0).min(72.0))
    } else {
        MINI_FONT_SIZE_STEPS
            .iter()
            .rev()
            .copied()
            .find(|&step| step < safe_cur - 0.05)
            .unwrap_or_else(|| (safe_cur - 2.0).max(8.0))
    }
}

/// Props passed into [`render_floating_mini_toolbar`].
pub struct MiniToolbarProps<'a> {
    pub state: &'a DocumentWindowState,
    pub mini: &'a FloatingMiniToolbarState,
    pub fonts: &'a Arc<[String]>,
    pub styles: &'a [StyleQuickPick],
    pub caret_formatting: &'a CaretResolvedFormatting,
    pub reviewers: &'a [String],
    pub author_colors: &'a BTreeMap<String, AuthorColorIndex>,
    pub tokens: ChromeUiTokens,
    pub on_slot: SlotDispatcher,
    pub on_open_styles_pane: CustomUiDispatcher,
    pub on_live_preview: Option<LivePreviewDispatcher>,
    pub on_open_color_picker: Option<crate::ui::dialogs::color_picker::ColorPickerDispatcher>,
    pub help_registry: Option<&'a HelpHitRegistry>,
}

fn build_mini_slot_ctx<'a>(props: &'a MiniToolbarProps<'a>) -> SlotRenderContext<'a> {
    let (active_color_scheme, active_font_scheme) =
        active_theme_preset_ids(props.state.session.package());
    SlotRenderContext {
        id_prefix: "mini-tb",
        locale: props.state.session.locale(),
        compact: true,
        fonts: props.fonts,
        styles: props.styles,
        active_style_id: props.caret_formatting.paragraph_style.style_id.as_deref(),
        citation_style: rocx_store::read_bibliography_from_package(props.state.session.package())
            .selected_style,
        active_color_scheme,
        active_font_scheme,
        current_font_family: &props.caret_formatting.font_family,
        current_font_size_pt: props.caret_formatting.font_size_pt,
        current_line_spacing_multiple: crate::ui::slot_widgets::line_spacing_multiple_from_style(
            props.caret_formatting.paragraph_style.line_spacing,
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
        hf_header_distance_twips: 720,
        hf_footer_distance_twips: 720,
        tokens: props.tokens,
        on_slot: Rc::clone(&props.on_slot),
        on_open_styles_pane: Some(Rc::clone(&props.on_open_styles_pane)),
        on_live_preview: props.on_live_preview.clone(),
        on_open_color_picker: props.on_open_color_picker.clone(),
        help_registry: props.help_registry,
    }
}

fn render_mini_font_size_cluster(
    props: &MiniToolbarProps<'_>,
    slot_ctx: &SlotRenderContext<'_>,
    cx: &App,
) -> AnyElement {
    let mut cluster = h_flex().flex_row_dir(cx).gap_0p5().items_center();
    if let Some(size_slot) =
        HostChromeRouter::project_slot(&props.state.session, &props.state.chrome, "font.size")
    {
        let enabled = size_slot.state.enabled;
        let dec_pt = step_font_size_pt(props.caret_formatting.font_size_pt, false);
        let inc_pt = step_font_size_pt(props.caret_formatting.font_size_pt, true);
        let d_dec = Rc::clone(&props.on_slot);
        let d_inc = Rc::clone(&props.on_slot);
        cluster = cluster
            .child(render_projected_slot(&size_slot, slot_ctx, cx))
            .child(
                Button::new("mini-tb-font-dec")
                    .icon(lucide_15_icon(IconName::AArrowDown))
                    .xsmall()
                    .ghost()
                    .disabled(!enabled)
                    .on_click(move |_, window, cx| {
                        d_dec("font.size", Some(json!(f64::from(dec_pt))), window, cx);
                    }),
            )
            .child(
                Button::new("mini-tb-font-inc")
                    .icon(lucide_15_icon(IconName::AArrowUp))
                    .xsmall()
                    .ghost()
                    .disabled(!enabled)
                    .on_click(move |_, window, cx| {
                        d_inc("font.size", Some(json!(f64::from(inc_pt))), window, cx);
                    }),
            );
    }
    cluster.into_any_element()
}

fn append_projected_mini_slots(
    mut row: gpui_kit::Div,
    slot_ids: &[&str],
    props: &MiniToolbarProps<'_>,
    slot_ctx: &SlotRenderContext<'_>,
    cx: &App,
) -> gpui_kit::Div {
    for &slot_id in slot_ids {
        if let Some(projected) =
            HostChromeRouter::project_slot(&props.state.session, &props.state.chrome, slot_id)
        {
            row = row.child(render_projected_slot(&projected, slot_ctx, cx));
        }
    }
    row
}

/// Renders the compact elevated Word-style Floating Selection Mini-Toolbar positioned at
/// `props.mini.anchor_px` inside the workspace canvas area.
#[must_use]
pub fn render_floating_mini_toolbar(props: &MiniToolbarProps<'_>, cx: &App) -> AnyElement {
    if !props.mini.visible || !can_show_mini_toolbar(&props.state.session, &props.state.chrome) {
        return div().into_any_element();
    }

    let cat = catalog(props.state.session.locale());
    let slot_ctx = build_mini_slot_ctx(props);

    let mut row1 = h_flex().flex_row_dir(cx).gap_1().items_center();
    row1 = append_projected_mini_slots(row1, &["font.family"], props, &slot_ctx, cx);
    row1 = row1.child(render_mini_font_size_cluster(props, &slot_ctx, cx));
    row1 = append_projected_mini_slots(
        row1,
        &["styles.gallery", "text.clearFormatting"],
        props,
        &slot_ctx,
        cx,
    );

    let mut row2 = h_flex().flex_row_dir(cx).gap_0p5().items_center();
    row2 = append_projected_mini_slots(
        row2,
        &[
            "text.bold",
            "text.italic",
            "text.underline",
            "text.color",
            "text.highlight",
        ],
        props,
        &slot_ctx,
        cx,
    );
    row2 = row2.child(
        div()
            .w(px(1.0))
            .h(px(18.0))
            .mx_0p5()
            .bg(props.tokens.ribbon_border),
    );
    row2 = append_projected_mini_slots(
        row2,
        &[
            "paragraph.alignLeft",
            "paragraph.alignCenter",
            "paragraph.alignRight",
            "paragraph.listBullet",
        ],
        props,
        &slot_ctx,
        cx,
    );

    let label: gpui_kit::SharedString = cat.translate("miniToolbar.ariaLabel").into();
    v_flex()
        .id("rocx-floating-mini-toolbar")
        .role(Role::Toolbar)
        .aria_label(label.clone())
        .absolute()
        .left(px(props.mini.anchor_px.x))
        .top(px(props.mini.anchor_px.y))
        .occlude()
        .p_1p5()
        .gap_1()
        .rounded_md()
        .border_1()
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.ribbon_strip_bg)
        .shadow_md()
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .child(row1)
        .child(row2)
        .when_some(props.help_registry, |el, reg| {
            let reg = reg.clone();
            el.child(
                canvas(
                    move |bounds, _, _| {
                        reg.record(
                            bounds,
                            HelpTarget::Workspace(WorkspaceHelpRegion::MiniToolbar),
                            HELP_PRIORITY_OVERLAY,
                            label.clone(),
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

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, Size, point, size};
    use rocx_commands::{DocumentSelection, EditorSession, SessionConfig};
    use rocx_contracts::DocumentViewMode;
    use rocx_layout::CaretPosition;
    use rocx_store::{StoryScope, TransactionOptions, TreeDocOp};

    use crate::profile::DesktopSettings;
    use crate::state::{ActiveDialog, DesktopChromeState};

    use super::{FloatingMiniToolbarState, compute_mini_toolbar_origin, step_font_size_pt};

    fn make_session_with_text(text: &str) -> EditorSession {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let p0 = session.store().body().index().paragraphs()[0];
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: text.to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .expect("insert text");
        session
    }

    fn select_range(session: &mut EditorSession, start: u32, end: u32) {
        let p0 = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part_id().clone();
        let sel = DocumentSelection::new(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: start,
            },
            CaretPosition {
                part_id,
                paragraph_id: p0,
                utf16_offset: end,
            },
        )
        .expect("selection");
        session.set_selection(sel).expect("set selection");
    }

    fn assert_geometry_clamping(viewport: Size<f32>, toolbar: Size<f32>) {
        let mid_sel = Bounds {
            origin: point(200.0, 250.0),
            size: size(120.0, 18.0),
        };
        let mid_origin = compute_mini_toolbar_origin(mid_sel, viewport, toolbar);
        assert!(mid_origin.x >= 8.0 && mid_origin.x + toolbar.width <= viewport.width - 8.0);
        assert!(mid_origin.y + toolbar.height <= mid_sel.origin.y && mid_origin.y >= 8.0);

        let top_sel = Bounds {
            origin: point(160.0, 20.0),
            size: size(100.0, 18.0),
        };
        let top_origin = compute_mini_toolbar_origin(top_sel, viewport, toolbar);
        assert!(top_origin.y >= top_sel.origin.y + top_sel.size.height);
        assert!(top_origin.y + toolbar.height <= viewport.height - 8.0);

        let left_sel = Bounds {
            origin: point(-25.0, 220.0),
            size: size(40.0, 18.0),
        };
        assert!(compute_mini_toolbar_origin(left_sel, viewport, toolbar).x >= 8.0);

        let right_sel = Bounds {
            origin: point(760.0, 220.0),
            size: size(40.0, 18.0),
        };
        let right_origin = compute_mini_toolbar_origin(right_sel, viewport, toolbar);
        assert!(right_origin.x + toolbar.width <= viewport.width - 8.0);
    }

    fn assert_dismissal_triggers(
        mini: &mut FloatingMiniToolbarState,
        session: &EditorSession,
        chrome: &DesktopChromeState,
        sel_rect: Bounds<f32>,
        viewport: Size<f32>,
        toolbar: Size<f32>,
    ) {
        assert!(mini.show_for_selection(session, chrome, sel_rect, viewport, toolbar));
        assert!(mini.visible && !mini.dismissed_for_selection);

        mini.on_scroll();
        assert!(!mini.visible && mini.dismissed_for_selection);

        assert!(mini.show_for_selection(session, chrome, sel_rect, viewport, toolbar));
        mini.on_typing();
        assert!(!mini.visible);

        assert!(mini.show_for_selection(session, chrome, sel_rect, viewport, toolbar));
        assert!(mini.on_escape() && !mini.visible);
        assert!(!mini.on_escape());
    }

    fn assert_readonly_and_overlay_suppression(
        mini: &mut FloatingMiniToolbarState,
        session: &mut EditorSession,
        chrome: &mut DesktopChromeState,
        sel_rect: Bounds<f32>,
        viewport: Size<f32>,
        toolbar: Size<f32>,
    ) {
        for ro_view in [
            DocumentViewMode::ReadMode,
            DocumentViewMode::PrintPreview,
            DocumentViewMode::Outline,
        ] {
            session.set_view_mode(ro_view);
            assert!(!mini.show_for_selection(session, chrome, sel_rect, viewport, toolbar));
            assert!(!mini.visible);
        }
        session.set_view_mode(DocumentViewMode::PrintLayout);

        assert!(mini.show_for_selection(session, chrome, sel_rect, viewport, toolbar));
        chrome.active_dialog = ActiveDialog::Font;
        mini.sync_context(session, chrome);
        assert!(!mini.visible);
        chrome.active_dialog = ActiveDialog::None;

        chrome.start_screen.visible = true;
        assert!(!mini.show_for_selection(session, chrome, sel_rect, viewport, toolbar));
        chrome.start_screen.visible = false;

        assert!(mini.show_for_selection(session, chrome, sel_rect, viewport, toolbar));
        select_range(session, 3, 3);
        mini.sync_context(session, chrome);
        assert!(!mini.visible);
    }

    #[test]
    fn floating_mini_toolbar_clamps_to_viewport_and_suppresses_in_readonly_or_collapsed_selection()
    {
        let viewport = size(800.0, 600.0);
        let toolbar = size(340.0, 72.0);
        let mid_sel = Bounds {
            origin: point(200.0, 250.0),
            size: size(120.0, 18.0),
        };
        assert_geometry_clamping(viewport, toolbar);

        let mut session = make_session_with_text("Hello world");
        let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
        chrome.start_screen.visible = false;
        let mut mini = FloatingMiniToolbarState::default();

        select_range(&mut session, 2, 2);
        assert!(!mini.show_for_selection(&session, &chrome, mid_sel, viewport, toolbar));
        assert!(!mini.visible);

        select_range(&mut session, 0, 5);
        assert_dismissal_triggers(&mut mini, &session, &chrome, mid_sel, viewport, toolbar);
        assert_readonly_and_overlay_suppression(
            &mut mini,
            &mut session,
            &mut chrome,
            mid_sel,
            viewport,
            toolbar,
        );

        assert_eq!(step_font_size_pt(11.0, true), 12.0);
        assert_eq!(step_font_size_pt(11.0, false), 10.0);
        assert_eq!(step_font_size_pt(72.0, true), 72.0);
        assert_eq!(step_font_size_pt(8.0, false), 8.0);
        assert_eq!(step_font_size_pt(f32::NAN, true), 12.0);
    }

    #[test]
    fn mini_toolbar_handles_non_finite_inputs_comments_protection_and_drawing_selection() {
        use rocx_commands::{CommandRequest, execute_slot};
        use rocx_contracts::CommandId;

        let viewport = size(640.0, 480.0);
        let toolbar = size(340.0, 72.0);
        let bad_sel = Bounds {
            origin: point(f32::NAN, f32::INFINITY),
            size: size(f32::NEG_INFINITY, f32::NAN),
        };
        let safe_origin = compute_mini_toolbar_origin(bad_sel, viewport, toolbar);
        assert!(safe_origin.x.is_finite() && safe_origin.y.is_finite());
        assert!(safe_origin.x >= 8.0 && safe_origin.y >= 8.0);

        let mut session = make_session_with_text("Editable paragraph");
        select_range(&mut session, 0, 8);
        let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
        chrome.start_screen.visible = false;
        let mut mini = FloatingMiniToolbarState::default();

        let sel1 = Bounds {
            origin: point(120.0, 200.0),
            size: size(80.0, 18.0),
        };
        assert!(mini.show_for_selection(&session, &chrome, sel1, viewport, toolbar));
        let sel2 = Bounds {
            origin: point(220.0, 280.0),
            size: size(80.0, 18.0),
        };
        mini.refresh_anchor(&session, &chrome, sel2, viewport, toolbar);
        assert!(mini.visible);
        assert!(mini.anchor_px.x >= 220.0 - 1.0);

        // Enforce Comments-only protection -> formatting disabled -> suppresses mini-toolbar.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("review.setDocumentProtection").unwrap(),
                serde_json::json!({ "edit": "comments", "enforcement": true }),
            ))
            .unwrap();
        mini.sync_context(&session, &chrome);
        assert!(!mini.visible);

        // Unprotect and insert/select an image -> drawing selection suppresses mini-toolbar.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("review.setDocumentProtection").unwrap(),
                serde_json::json!({ "edit": "none", "enforcement": false }),
            ))
            .unwrap();
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        execute_slot(
            &mut session,
            "insert.image",
            Some(serde_json::json!({ "bytesBase64": png_b64, "contentType": "image/png" })),
        )
        .unwrap();
        assert!(!mini.show_for_selection(&session, &chrome, sel1, viewport, toolbar));
    }
}
