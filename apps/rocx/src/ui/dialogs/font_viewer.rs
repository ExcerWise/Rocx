#![forbid(unsafe_code)]

//! Font Viewer dialog: live sample text preview across all system fonts and New Style handoff.

use std::collections::BTreeSet;
use std::sync::Arc;

use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarAxis, ScrollbarMode};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, UniformListScrollHandle, WeakEntity, div, px,
    uniform_list,
};
use rocx_commands::EditorSession;
use rocx_i18n::Catalog;

use crate::state::ActiveDialog;
use crate::ui::AppWorkspaceView;

use super::style_dialogs::NewStyleDialogState;
use super::{DIALOG_SCROLLBAR_GUTTER_PX, close_active_modal, form_row, input_control_full_width};

/// Default window width (in logical pixels) for [`ActiveDialog::FontViewer`].
pub(super) const FONT_VIEWER_DIALOG_WIDTH_PX: f32 = 720.0;
/// Default window height (in logical pixels) for [`ActiveDialog::FontViewer`].
pub(super) const FONT_VIEWER_DIALOG_HEIGHT_PX: f32 = 620.0;
const FONT_VIEWER_ROW_HEIGHT_PX: f32 = 64.0;

/// Live state backing [`ActiveDialog::FontViewer`].
#[derive(Clone, Default)]
pub struct FontViewerDialogState {
    pub sample_text: String,
    pub fonts: Arc<[String]>,
    pub selected_font: Option<String>,
    pub scroll_handle: UniformListScrollHandle,
}

/// Normalizes, case-insensitively deduplicates, and sorts system font family names.
#[must_use]
pub fn collect_system_fonts(raw: &[String]) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(raw.len());
    for entry in raw {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        if seen.insert(trimmed.to_ascii_lowercase()) {
            out.push(trimmed.to_owned());
        }
    }
    out.sort_by(|a, b| {
        a.to_ascii_lowercase()
            .cmp(&b.to_ascii_lowercase())
            .then_with(|| a.cmp(b))
    });
    out
}

impl FontViewerDialogState {
    /// Populates system fonts, prefills default sample text when empty, and clears stale selection.
    pub fn prepare_on_open(&mut self, system_fonts: &[String], cat: &Catalog) {
        self.fonts = Arc::from(collect_system_fonts(system_fonts));
        if self.sample_text.trim().is_empty() {
            self.sample_text = cat.translate("fontViewer.defaultSample");
        }
        self.selected_font = None;
    }

    /// Returns the live sample text, falling back to the localized default pangram when blank.
    #[must_use]
    pub fn effective_sample_text(&self, cat: &Catalog) -> String {
        if self.sample_text.is_empty() {
            cat.translate("fontViewer.defaultSample")
        } else {
            self.sample_text.clone()
        }
    }

    /// Returns `true` when a valid font family is currently selected in the list.
    #[must_use]
    pub fn can_create_style(&self) -> bool {
        self.selected_font
            .as_deref()
            .is_some_and(|f| !f.trim().is_empty())
    }

    /// Selects `family` as the active font in the viewer list.
    pub fn select_font(&mut self, family: String) {
        self.selected_font = Some(family);
    }

    /// Builds a prefilled [`NewStyleDialogState`] for the currently selected font, if any.
    #[must_use]
    pub fn build_new_style_state(&self, session: &EditorSession) -> Option<NewStyleDialogState> {
        let family = self
            .selected_font
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())?;
        let mut st = NewStyleDialogState::from_session(session);
        st.font_family = family.to_owned();
        Some(st)
    }
}

fn render_font_viewer_row(
    idx: usize,
    font_name: &str,
    sample_preview: &str,
    selected: bool,
    weak: WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let fam_for_click = font_name.to_owned();
    let name_color = if selected {
        cx.theme().primary
    } else {
        cx.theme().muted_foreground
    };

    let mut row = v_flex()
        .id(SharedString::from(format!("fv-row-{idx}")))
        .w_full()
        .h(px(FONT_VIEWER_ROW_HEIGHT_PX))
        .px_3()
        .py_1p5()
        .justify_center()
        .gap_0p5()
        .border_b_1()
        .border_color(cx.theme().border.opacity(0.45))
        .cursor_pointer();
    row = if selected {
        row.bg(cx.theme().primary.opacity(0.14))
            .border_l_2()
            .border_color(cx.theme().primary)
    } else {
        row.hover(|s| s.bg(cx.theme().accent))
    };

    row.child(
        div()
            .w_full()
            .min_w_0()
            .truncate()
            .text_xs()
            .text_color(name_color)
            .child(font_name.to_owned()),
    )
    .child(
        div()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .truncate()
            .text_size(px(20.0))
            .line_height(gpui_kit::relative(1.25))
            .font_family(SharedString::from(font_name.to_owned()))
            .text_color(cx.theme().foreground)
            .child(sample_preview.to_owned()),
    )
    .on_click(move |_, _, app| {
        let _ = weak.update(app, |view, cx| {
            view.dialog_host
                .font_viewer
                .select_font(fam_for_click.clone());
            cx.notify();
        });
    })
    .into_any_element()
}

fn build_font_viewer_footer(
    can_create: bool,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_new = weak.clone();
    let w_close = weak;
    h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .child(
            Button::new("fv-new-style")
                .primary()
                .label(cat.translate("fontViewer.newStyleWithFont"))
                .disabled(!can_create)
                .on_click(move |_, window, app| {
                    let _ = w_new.update(app, |view, cx| {
                        let Some(new_st) = view
                            .dialog_host
                            .font_viewer
                            .build_new_style_state(&view.state.session)
                        else {
                            return;
                        };
                        view.dialog_host.new_style = new_st;
                        view.dialog_host.pending_preserve_dialog = Some(ActiveDialog::NewStyle);
                        view.open_dialog_for_kind(ActiveDialog::NewStyle, window, cx);
                    });
                }),
        )
        .child(
            super::mnemonics::button_with_mnemonic(
                "fv-close",
                Some('C'),
                &cat.translate("common.close"),
                super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .outline()
            .on_click(move |_, window, app| {
                let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
            }),
        )
        .into_any_element()
}

/// Builds body + footer for [`ActiveDialog::FontViewer`].
pub(super) fn build_font_viewer_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.font_viewer;
    let sample_row = form_row(
        cat.translate("fontViewer.sampleText"),
        input_control_full_width(&ws.dialog_host, "font_viewer.sample"),
        cx,
    );

    let list_box = if st.fonts.is_empty() {
        div()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .min_w_0()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("fontViewer.noFonts"))
            .into_any_element()
    } else {
        let fonts = Arc::clone(&st.fonts);
        let selected_font = st.selected_font.clone();
        let sample_preview = st.effective_sample_text(cat);
        let scroll_handle = st.scroll_handle.clone();
        let w_list = weak.clone();

        div()
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .min_w_0()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .overflow_hidden()
            .child(
                uniform_list("fv-font-list", fonts.len(), move |range, _window, cx| {
                    range
                        .map(|idx| {
                            let font_name = &fonts[idx];
                            let is_sel = selected_font
                                .as_deref()
                                .is_some_and(|sel| sel == font_name.as_str());
                            render_font_viewer_row(
                                idx,
                                font_name,
                                &sample_preview,
                                is_sel,
                                w_list.clone(),
                                cx,
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .size_full()
                .pb_2()
                .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
                .track_scroll(&scroll_handle),
            )
            .child(
                div().absolute().inset_0().child(
                    Scrollbar::new(&scroll_handle)
                        .id("fv-font-scrollbar")
                        .axis(ScrollbarAxis::Vertical)
                        .mode(ScrollbarMode::Always)
                        .viewport_from_layout(),
                ),
            )
            .into_any_element()
    };

    let footer = build_font_viewer_footer(st.can_create_style(), weak, cat, cx);
    (vec![sample_row, list_box], footer)
}

#[cfg(test)]
mod tests {
    use rocx_commands::{EditorSession, SessionConfig};
    use rocx_i18n::{Locale, catalog};

    use super::{FontViewerDialogState, collect_system_fonts};

    #[test]
    fn collect_system_fonts_deduplicates_trims_and_sorts_case_insensitively() {
        let raw = vec![
            String::new(),
            "   ".to_owned(),
            "Times New Roman".to_owned(),
            "arial".to_owned(),
            "  Arial ".to_owned(),
            "Courier New".to_owned(),
            "calibri".to_owned(),
        ];
        assert_eq!(
            collect_system_fonts(&raw),
            vec![
                "arial".to_owned(),
                "calibri".to_owned(),
                "Courier New".to_owned(),
                "Times New Roman".to_owned(),
            ]
        );
    }

    #[test]
    fn font_viewer_prepare_selection_and_new_style_prefill_work_cleanly() {
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let sys = vec!["Georgia".to_owned(), "Arial".to_owned()];

        for loc in Locale::ALL {
            let mut st = FontViewerDialogState::default();
            let c = catalog(loc);
            st.prepare_on_open(&sys, c);
            assert!(!st.sample_text.is_empty() && !st.sample_text.contains("??"));
            assert_eq!(st.effective_sample_text(c), st.sample_text);
        }

        let cat_en = catalog(Locale::En);
        let mut st = FontViewerDialogState::default();
        st.prepare_on_open(&sys, cat_en);
        assert_eq!(
            st.fonts.as_ref(),
            &["Arial".to_owned(), "Georgia".to_owned()]
        );
        assert!(!st.can_create_style());
        assert!(st.build_new_style_state(&session).is_none());

        st.select_font("Georgia".to_owned());
        assert!(st.can_create_style());
        let new_st = st
            .build_new_style_state(&session)
            .expect("new style prefill");
        assert_eq!(new_st.font_family, "Georgia");
        let cmd = new_st.to_command(cat_en).expect("valid style.create cmd");
        assert_eq!(cmd.params["rPr"][0]["attributes"]["ascii"], "Georgia");

        st.sample_text = "Custom pangram".to_owned();
        st.prepare_on_open(&sys, cat_en);
        assert_eq!(st.sample_text, "Custom pangram");
        assert!(!st.can_create_style());
        assert!(st.selected_font.is_none());
    }
}
