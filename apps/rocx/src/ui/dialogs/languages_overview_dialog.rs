#![forbid(unsafe_code)]

//! Languages Overview dialog (`Tools -> Languages Overview...` and Save/Template multi-language prompt).

use std::collections::BTreeMap;

use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, WeakEntity,
    Window, div, px,
};
use rocx_commands::{DocumentSelection, EditorSession};
use rocx_contracts::{NodeId, PartId};
use rocx_i18n::Catalog;
use rocx_layout::CaretPosition;
use rocx_paint_ir::language_tag_color;
use rocx_store::StoryScope;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::ui::AppWorkspaceView;

use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, close_active_modal, cmd_req, dialog_footer_close_only,
    error_banner, fmt_key, info_banner,
};

/// Default window width (in logical pixels) for [`ActiveDialog::LanguagesOverview`].
pub(super) const LANGUAGES_OVERVIEW_DIALOG_WIDTH_PX: f32 = 760.0;
/// Default window height (in logical pixels) for [`ActiveDialog::LanguagesOverview`].
pub(super) const LANGUAGES_OVERVIEW_DIALOG_HEIGHT_PX: f32 = 620.0;

/// Single foreign-language text span row displayed in [`LanguagesOverviewDialogState`].
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LanguageSpanItem {
    pub story: StoryScope,
    pub part_id: String,
    pub story_kind: String,
    pub paragraph_id: u64,
    pub utf16_start: u32,
    pub utf16_end: u32,
    pub language: String,
    pub short_tag: String,
    pub color_index: usize,
    pub text_fragment: String,
    #[serde(default)]
    pub page_number: Option<usize>,
}

/// Summary chip for a detected document language.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedLanguageSummary {
    pub language: String,
    pub short_tag: String,
    pub color_index: usize,
    pub span_count: usize,
    pub utf16_chars: usize,
    pub is_main: bool,
}

/// State backing [`ActiveDialog::LanguagesOverview`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LanguagesOverviewDialogState {
    pub main_language: String,
    pub detected_languages: BTreeMap<String, usize>,
    pub summaries: Vec<DetectedLanguageSummary>,
    pub foreign_spans: Vec<LanguageSpanItem>,
    pub selected_language_filter: Option<String>,
    pub status_message: Option<String>,
    pub error_message: Option<String>,
}

impl LanguagesOverviewDialogState {
    /// Builds dialog state from the current session using `proof.listLanguageSpans`.
    #[must_use]
    pub fn from_session(session: &mut EditorSession) -> Self {
        let mut state = Self::default();
        state.refresh_from_session(session);
        state
    }

    /// Re-queries `proof.listLanguageSpans` and resolves page numbers.
    pub fn refresh_from_session(&mut self, session: &mut EditorSession) {
        let Ok(out) = session.execute_command(cmd_req("proof.listLanguageSpans", json!({}))) else {
            self.main_language = "en-US".to_owned();
            self.detected_languages.clear();
            self.summaries.clear();
            self.foreign_spans.clear();
            self.selected_language_filter = None;
            return;
        };
        self.main_language = out.data["mainLanguage"]
            .as_str()
            .unwrap_or("en-US")
            .to_owned();
        self.detected_languages =
            serde_json::from_value(out.data["detectedLanguages"].clone()).unwrap_or_default();
        self.foreign_spans =
            serde_json::from_value(out.data["spans"].clone()).unwrap_or_default();
        populate_span_page_numbers(session, &mut self.foreign_spans);
        self.summaries = build_summaries(
            &self.main_language,
            &self.detected_languages,
            &self.foreign_spans,
        );
        if let Some(ref lang) = self.selected_language_filter
            && !self.foreign_spans.iter().any(|sp| sp.language == *lang)
        {
            self.selected_language_filter = None;
        }
    }

    /// Toggles the passage filter for `language` (clicking the active filter or main clears it).
    pub fn toggle_language_filter(&mut self, language: &str) {
        if language == self.main_language
            || self.selected_language_filter.as_deref() == Some(language)
        {
            self.selected_language_filter = None;
        } else if self.foreign_spans.iter().any(|sp| sp.language == language) {
            self.selected_language_filter = Some(language.to_owned());
        }
    }

    /// Returns foreign-language spans matching [`Self::selected_language_filter`], or all spans.
    #[must_use]
    pub fn visible_spans(&self) -> Vec<&LanguageSpanItem> {
        match self.selected_language_filter.as_deref() {
            Some(lang) => self
                .foreign_spans
                .iter()
                .filter(|sp| sp.language == lang)
                .collect(),
            None => self.foreign_spans.iter().collect(),
        }
    }

    /// Navigates the workspace selection to `span` (switching story if non-body).
    pub fn jump_to_span(
        &self,
        session: &mut EditorSession,
        span: &LanguageSpanItem,
    ) -> Result<(), String> {
        let part_id = PartId::new(span.part_id.clone()).map_err(|e| e.to_string())?;
        if !matches!(span.story, StoryScope::Body) {
            session
                .set_story_and_collapse(span.story.clone())
                .map_err(|e| e.to_string())?;
        }
        let pid = NodeId(span.paragraph_id);
        let anchor = CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: pid,
            utf16_offset: span.utf16_start,
        };
        let focus = CaretPosition {
            part_id,
            paragraph_id: pid,
            utf16_offset: span.utf16_end,
        };
        let sel = DocumentSelection::new(span.story.clone(), anchor, focus)
            .map_err(|e| e.to_string())?;
        session.set_selection(sel).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Changes one foreign-language span back to `self.main_language` (single undo step).
    pub fn change_span_to_main(
        &mut self,
        session: &mut EditorSession,
        span: &LanguageSpanItem,
        cat: &Catalog,
    ) -> Result<(), String> {
        let main = self.main_language.clone();
        session
            .execute_command(cmd_req(
                "proof.setRunLanguage",
                json!({
                    "partId": span.part_id,
                    "paragraphId": span.paragraph_id,
                    "start": span.utf16_start,
                    "end": span.utf16_end,
                    "lang": main,
                }),
            ))
            .map_err(|e| e.to_string())?;
        self.error_message = None;
        self.status_message = Some(fmt_key(cat, "languagesOverview.changedOne", &[("main", &main)]));
        self.refresh_from_session(session);
        Ok(())
    }

    /// Changes visible (filtered or all) foreign-language spans back to `self.main_language` in one atomic batch.
    pub fn change_all_to_main(
        &mut self,
        session: &mut EditorSession,
        cat: &Catalog,
    ) -> Result<(), String> {
        let targets = self.visible_spans();
        if targets.is_empty() {
            return Ok(());
        }
        let main = self.main_language.clone();
        let active_filter = self.selected_language_filter.clone();
        let batch: Vec<Value> = targets
            .into_iter()
            .map(|sp| {
                json!({
                    "partId": sp.part_id,
                    "paragraphId": sp.paragraph_id,
                    "start": sp.utf16_start,
                    "end": sp.utf16_end,
                })
            })
            .collect();
        session
            .execute_command(cmd_req(
                "proof.setRunLanguage",
                json!({
                    "lang": main,
                    "spans": batch,
                }),
            ))
            .map_err(|e| e.to_string())?;
        self.error_message = None;
        self.status_message = Some(match active_filter {
            Some(ref lang) => fmt_key(
                cat,
                "languagesOverview.changedFiltered",
                &[("lang", lang), ("main", &main)],
            ),
            None => fmt_key(cat, "languagesOverview.changedAll", &[("main", &main)]),
        });
        self.refresh_from_session(session);
        Ok(())
    }
}

fn build_summaries(
    main_language: &str,
    detected: &BTreeMap<String, usize>,
    spans: &[LanguageSpanItem],
) -> Vec<DetectedLanguageSummary> {
    let mut foreign_counts: BTreeMap<&str, (usize, String, usize)> = BTreeMap::new();
    for sp in spans {
        let entry = foreign_counts
            .entry(sp.language.as_str())
            .or_insert_with(|| (0, sp.short_tag.clone(), sp.color_index));
        entry.0 += 1;
    }

    let mut out = Vec::new();
    let main_chars = detected.get(main_language).copied().unwrap_or(0);
    out.push(DetectedLanguageSummary {
        language: main_language.to_owned(),
        short_tag: main_language
            .rsplit(['-', '_'])
            .next()
            .unwrap_or(main_language)
            .to_ascii_uppercase(),
        color_index: 0,
        span_count: 0,
        utf16_chars: main_chars,
        is_main: true,
    });
    for (lang, (count, short_tag, color_idx)) in foreign_counts {
        out.push(DetectedLanguageSummary {
            language: lang.to_owned(),
            short_tag,
            color_index: color_idx,
            span_count: count,
            utf16_chars: detected.get(lang).copied().unwrap_or(0),
            is_main: false,
        });
    }
    out
}

fn populate_span_page_numbers(session: &mut EditorSession, spans: &mut [LanguageSpanItem]) {
    let _ = session.ensure_layout();
    let Some(layout) = session.cached_layout().cloned() else {
        return;
    };
    let main_part = session.package().main_part_id().clone();
    for sp in spans {
        let pid = NodeId(sp.paragraph_id);
        let page_idx = if sp.part_id == main_part.as_str() {
            rocx_layout::caret_at(
                &layout,
                &rocx_layout::CaretPosition {
                    part_id: main_part.clone(),
                    paragraph_id: pid,
                    utf16_offset: sp.utf16_start,
                },
            )
            .map(|c| c.page_index)
            .or_else(|| layout.page_indices_for_paragraph(pid).first().copied())
        } else {
            layout.page_indices_for_paragraph(pid).first().copied()
        };
        sp.page_number = page_idx.map(|i| i + 1);
    }
}

fn story_kind_label(kind: &str, cat: &Catalog) -> String {
    match kind {
        "header" => cat.translate("languagesOverview.storyHeader"),
        "footer" => cat.translate("languagesOverview.storyFooter"),
        "footnote" => cat.translate("languagesOverview.storyFootnote"),
        "endnote" => cat.translate("languagesOverview.storyEndnote"),
        "comment" => cat.translate("languagesOverview.storyComment"),
        _ => cat.translate("languagesOverview.storyBody"),
    }
}

fn span_location_label(sp: &LanguageSpanItem, cat: &Catalog) -> String {
    let story = story_kind_label(&sp.story_kind, cat);
    if let Some(page) = sp.page_number {
        let page_str = page.to_string();
        let page_txt = fmt_key(cat, "languagesOverview.pageLabel", &[("page", &page_str)]);
        format!("{page_txt} · {story}")
    } else {
        story
    }
}

fn tag_rgb_hex(color_index: usize) -> u32 {
    let c = language_tag_color(color_index);
    (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b)
}

fn reveal_span_in_workspace(
    view: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let _ = view.scroll_to_selection_after_navigation();
    if let Some(ws_handle) = view.dialog_host.workspace_window_handle
        && ws_handle != window.window_handle()
    {
        super::run_on_workspace_window(view, cx, |ws, ws_win, ws_cx| {
            let _ = ws.scroll_to_selection_after_navigation();
            ws.canvas_view
                .update(ws_cx, |cv, cv_cx| cv.notify_ime_and_selection(ws_win, cv_cx));
            ws_win.refresh();
            ws_cx.notify();
        });
    } else {
        view.canvas_view
            .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
        window.refresh();
    }
}

fn render_language_chip(
    idx: usize,
    sum: &DetectedLanguageSummary,
    has_active_filter: bool,
    selected_filter: Option<&str>,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let is_selected = !sum.is_main && selected_filter == Some(sum.language.as_str());
    let is_clickable = !sum.is_main || has_active_filter;

    let mut chip = h_flex()
        .id(SharedString::from(format!("lang-ov-chip-{idx}")))
        .flex_row_dir(cx)
        .items_center()
        .gap_1()
        .px_2()
        .py_1()
        .rounded(px(4.0))
        .border_1();

    if is_selected {
        chip = chip
            .border_color(cx.theme().primary)
            .bg(cx.theme().primary.opacity(0.16));
    } else {
        chip = chip
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary);
    }

    if !sum.is_main {
        let swatch = gpui_kit::rgb(tag_rgb_hex(sum.color_index));
        chip = chip.child(
            div()
                .px_1p5()
                .rounded(px(3.0))
                .bg(swatch)
                .text_color(gpui_kit::rgb(0xFFFFFF))
                .text_xs()
                .font_weight(FontWeight::BOLD)
                .line_height(gpui_kit::relative(1.4))
                .child(sum.short_tag.clone()),
        );
    }

    let label = if sum.is_main {
        sum.language.clone()
    } else {
        format!("{} ({})", sum.language, sum.span_count)
    };
    let mut text = div()
        .text_xs()
        .line_height(gpui_kit::relative(1.4))
        .text_color(cx.theme().foreground)
        .child(label);
    if is_selected {
        text = text.font_weight(FontWeight::SEMIBOLD);
    }
    chip = chip.child(text);

    if is_clickable {
        let lang_target = sum.language.clone();
        let w_chip = weak.clone();
        let hover_border = cx.theme().primary.opacity(0.6);
        chip = chip
            .cursor_pointer()
            .hover(move |s| s.border_color(hover_border))
            .on_click(move |_, _, app| {
                let lang = lang_target.clone();
                let _ = w_chip.update(app, |view, cx| {
                    view.dialog_host
                        .languages_overview
                        .toggle_language_filter(&lang);
                    cx.notify();
                });
            });
    }

    chip.into_any_element()
}

fn render_summary_header(
    st: &LanguagesOverviewDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut chips = h_flex().flex_row_dir(cx).flex_wrap().items_center().gap_1p5();
    let has_active_filter = st.selected_language_filter.is_some();
    for (idx, sum) in st.summaries.iter().enumerate() {
        chips = chips.child(render_language_chip(
            idx,
            sum,
            has_active_filter,
            st.selected_language_filter.as_deref(),
            weak,
            cx,
        ));
    }

    let visible_count = st.visible_spans().len();
    let change_all_label = match st.selected_language_filter.as_deref() {
        Some(lang) => fmt_key(
            cat,
            "languagesOverview.changeAllLangToMain",
            &[("lang", lang), ("main", &st.main_language)],
        ),
        None => fmt_key(
            cat,
            "languagesOverview.changeAllToMain",
            &[("main", &st.main_language)],
        ),
    };
    let count_str = visible_count.to_string();
    let count_label = fmt_key(
        cat,
        "languagesOverview.foreignCount",
        &[("count", &count_str)],
    );
    let w_all = weak.clone();

    v_flex()
        .w_full()
        .gap_2()
        .p_2()
        .rounded(px(6.0))
        .border_1()
        .border_color(cx.theme().border)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .line_height(gpui_kit::relative(1.4))
                                .text_color(cx.theme().muted_foreground)
                                .child(cat.translate("languagesOverview.mainLanguage")),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .line_height(gpui_kit::relative(1.4))
                                .text_color(cx.theme().foreground)
                                .child(st.main_language.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .line_height(gpui_kit::relative(1.4))
                                .text_color(cx.theme().muted_foreground)
                                .child(format!("· {count_label}")),
                        ),
                )
                .child(
                    Button::new("lang-ov-change-all")
                        .small()
                        .primary()
                        .disabled(visible_count == 0)
                        .label(change_all_label)
                        .on_click(move |_, _, app| {
                            let _ = w_all.update(app, |view, cx| {
                                let cat = rocx_i18n::catalog(view.state.session.locale());
                                match view
                                    .dialog_host
                                    .languages_overview
                                    .change_all_to_main(&mut view.state.session, cat)
                                {
                                    Ok(()) => {
                                        view.state.sync_chrome_from_session();
                                        view.invalidate_document_caches();
                                    }
                                    Err(err) => {
                                        view.dialog_host.languages_overview.error_message =
                                            Some(err);
                                    }
                                }
                                cx.notify();
                            });
                        }),
                ),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .flex_wrap()
                .child(
                    div()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.4))
                        .text_color(cx.theme().muted_foreground)
                        .child(cat.translate("languagesOverview.detectedLanguages")),
                )
                .child(chips),
        )
        .into_any_element()
}

fn render_span_row(
    idx: usize,
    sp: &LanguageSpanItem,
    main_language: &str,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let badge_bg = gpui_kit::rgb(tag_rgb_hex(sp.color_index));
    let location = span_location_label(sp, cat);
    let change_label = fmt_key(
        cat,
        "languagesOverview.changeToMain",
        &[("main", main_language)],
    );
    let w_jump = weak.clone();
    let w_change = weak.clone();
    let sp_jump = sp.clone();
    let sp_change = sp.clone();

    v_flex()
        .w_full()
        .p_2()
        .gap_1()
        .rounded(px(4.0))
        .border_1()
        .border_color(cx.theme().border)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .px_1p5()
                                .rounded(px(3.0))
                                .bg(badge_bg)
                                .text_color(gpui_kit::rgb(0xFFFFFF))
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .line_height(gpui_kit::relative(1.4))
                                .child(sp.short_tag.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::SEMIBOLD)
                                .line_height(gpui_kit::relative(1.4))
                                .text_color(cx.theme().foreground)
                                .child(sp.language.clone()),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.4))
                        .text_color(cx.theme().muted_foreground)
                        .child(location),
                ),
        )
        .child({
            let (fragment_text, fragment_color) = if sp.text_fragment.is_empty() {
                (
                    cat.translate("languagesOverview.whitespaceFragment"),
                    cx.theme().muted_foreground,
                )
            } else {
                (
                    format!("\"{}\"", sp.text_fragment),
                    cx.theme().foreground,
                )
            };
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(fragment_color)
                .child(fragment_text)
        })
        .child(
            h_flex()
                .flex_row_dir(cx)
                .justify_flex_end()
                .gap_1p5()
                .child(
                    Button::new(SharedString::from(format!("lang-ov-jump-{idx}")))
                        .small()
                        .outline()
                        .label(cat.translate("languagesOverview.jumpTo"))
                        .on_click(move |_, window, app| {
                            let _ = w_jump.update(app, |view, cx| {
                                match view
                                    .dialog_host
                                    .languages_overview
                                    .jump_to_span(&mut view.state.session, &sp_jump)
                                {
                                    Ok(()) => {
                                        view.dialog_host.languages_overview.error_message = None;
                                        view.state.sync_chrome_from_session();
                                        reveal_span_in_workspace(view, window, cx);
                                    }
                                    Err(err) => {
                                        view.dialog_host.languages_overview.error_message =
                                            Some(err);
                                    }
                                }
                                cx.notify();
                            });
                        }),
                )
                .child(
                    Button::new(SharedString::from(format!("lang-ov-fix-{idx}")))
                        .small()
                        .primary()
                        .label(change_label)
                        .on_click(move |_, _, app| {
                            let _ = w_change.update(app, |view, cx| {
                                let cat = rocx_i18n::catalog(view.state.session.locale());
                                match view.dialog_host.languages_overview.change_span_to_main(
                                    &mut view.state.session,
                                    &sp_change,
                                    cat,
                                ) {
                                    Ok(()) => {
                                        view.state.sync_chrome_from_session();
                                        view.invalidate_document_caches();
                                    }
                                    Err(err) => {
                                        view.dialog_host.languages_overview.error_message =
                                            Some(err);
                                    }
                                }
                                cx.notify();
                            });
                        }),
                ),
        )
        .into_any_element()
}

/// Builds body + footer for [`ActiveDialog::LanguagesOverview`].
pub(super) fn build_languages_overview_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.languages_overview;
    let mut body = Vec::new();

    if let Some(banner) = error_banner(st.error_message.as_deref(), cx) {
        body.push(banner);
    } else if let Some(info) = info_banner(st.status_message.as_deref(), cx) {
        body.push(info);
    }

    if let Some(pending) = &ws.state.pending_language_save {
        let notice_key = match pending.mode {
            crate::state::LanguageSaveMode::SaveAs {
                as_template: true, ..
            } => "languagesOverview.templatePromptNotice",
            _ => "languagesOverview.savePromptNotice",
        };
        let prompt_msg = fmt_key(cat, notice_key, &[("main", &st.main_language)]);
        body.extend(info_banner(Some(prompt_msg.as_str()), cx));
    }

    body.push(render_summary_header(st, &weak, cat, cx));

    let mut list_inner = v_flex()
        .w_full()
        .min_w_0()
        .max_h(px(330.0))
        .overflow_y_scrollbar()
        .p_2()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_2();

    let visible_spans = st.visible_spans();
    if visible_spans.is_empty() {
        let empty_msg = fmt_key(
            cat,
            "languagesOverview.noForeignSpans",
            &[("main", &st.main_language)],
        );
        list_inner = list_inner.child(
            div()
                .p_3()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(empty_msg),
        );
    } else {
        for (idx, sp) in visible_spans.iter().enumerate() {
            list_inner = list_inner.child(render_span_row(
                idx,
                sp,
                &st.main_language,
                &weak,
                cat,
                cx,
            ));
        }
    }

    // List container border remains fixed outside the scrollable inner viewport.
    body.push(
        div()
            .w_full()
            .min_w_0()
            .rounded(px(6.0))
            .border_1()
            .border_color(cx.theme().border)
            .child(list_inner)
            .into_any_element(),
    );

    let footer = if ws.state.pending_language_save.is_some() {
        let w_cancel = weak.clone();
        let w_save = weak;
        h_flex()
            .flex_row_dir(cx)
            .justify_flex_end()
            .gap_2()
            .child(
                Button::new("lang-ov-cancel-save")
                    .outline()
                    .label(cat.translate("common.cancel"))
                    .on_click(move |_, window, app| {
                        let _ = w_cancel.update(app, |view, cx| {
                            super::run_on_workspace_window(view, cx, |ws, ws_win, ws_cx| {
                                ws.cancel_pending_language_save(ws_win, ws_cx);
                            });
                            close_active_modal(view, window, cx);
                        });
                    }),
            )
            .child(
                Button::new("lang-ov-save-anyway")
                    .primary()
                    .label(cat.translate("languagesOverview.saveAnyway"))
                    .on_click(move |_, window, app| {
                        let _ = w_save.update(app, |view, cx| {
                            close_active_modal(view, window, cx);
                            super::run_on_workspace_window(view, cx, |ws, ws_win, ws_cx| {
                                ws.resume_save_after_languages_overview(ws_win, ws_cx);
                            });
                        });
                    }),
            )
            .into_any_element()
    } else {
        let w_close = weak;
        dialog_footer_close_only(cat, cx, move |window, app| {
            let _ = w_close.update(app, |view, cx| {
                close_active_modal(view, window, cx);
            });
        })
    };

    (body, footer)
}

#[cfg(test)]
mod tests {
    use rocx_commands::{EditorSession, SessionConfig};
    use rocx_contracts::CommandId;
    use rocx_i18n::{Locale, catalog};
    use serde_json::json;

    use super::{LanguagesOverviewDialogState, cmd_req};

    #[test]
    fn overview_lists_foreign_spans_jumps_and_fixes_one_or_all_to_main() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session
            .execute_command(cmd_req(
                "edit.insertText",
                json!({ "text": "Hello Bom dia Bonjour" }),
            ))
            .expect("insert text");
        let pid = session.selection().anchor().paragraph_id.0;
        session
            .execute_command(cmd_req(
                "proof.setRunLanguage",
                json!({ "paragraphId": pid, "start": 6, "end": 13, "lang": "pt-BR" }),
            ))
            .expect("tag pt-BR");
        session
            .execute_command(cmd_req(
                "proof.setRunLanguage",
                json!({ "paragraphId": pid, "start": 14, "end": 21, "lang": "fr-FR" }),
            ))
            .expect("tag fr-FR");

        let mut st = LanguagesOverviewDialogState::from_session(&mut session);
        assert_eq!(st.foreign_spans.len(), 2);
        assert_eq!(st.foreign_spans[0].short_tag, "BR");
        assert_eq!(st.foreign_spans[1].short_tag, "FR");

        st.jump_to_span(&mut session, &st.foreign_spans[0])
            .expect("jump to first foreign span");
        assert_eq!(session.selection().anchor().utf16_offset, 6);
        assert_eq!(session.selection().focus().utf16_offset, 13);

        let cat = catalog(Locale::En);
        let first = st.foreign_spans[0].clone();
        st.change_span_to_main(&mut session, &first, cat)
            .expect("change first span to main");
        assert_eq!(st.foreign_spans.len(), 1);
        assert_eq!(st.foreign_spans[0].language, "fr-FR");

        st.change_all_to_main(&mut session, cat)
            .expect("change all remaining to main");
        assert!(st.foreign_spans.is_empty());

        // Ensure command id usage stays valid across builds.
        let _ = CommandId::new("proof.listLanguageSpans").unwrap();
    }

    #[test]
    fn language_filter_chips_filter_list_and_scope_change_all() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session
            .execute_command(cmd_req(
                "edit.insertText",
                json!({ "text": "Hello Bom dia Bonjour Oi" }),
            ))
            .expect("insert text");
        let pid = session.selection().anchor().paragraph_id.0;
        session
            .execute_command(cmd_req(
                "proof.setRunLanguage",
                json!({ "paragraphId": pid, "start": 6, "end": 13, "lang": "pt-BR" }),
            ))
            .expect("tag pt-BR 1");
        session
            .execute_command(cmd_req(
                "proof.setRunLanguage",
                json!({ "paragraphId": pid, "start": 14, "end": 21, "lang": "fr-FR" }),
            ))
            .expect("tag fr-FR");
        session
            .execute_command(cmd_req(
                "proof.setRunLanguage",
                json!({ "paragraphId": pid, "start": 22, "end": 24, "lang": "pt-BR" }),
            ))
            .expect("tag pt-BR 2");

        let mut st = LanguagesOverviewDialogState::from_session(&mut session);
        assert_eq!(st.foreign_spans.len(), 3);
        assert!(st.selected_language_filter.is_none());
        assert_eq!(st.visible_spans().len(), 3);

        st.toggle_language_filter("pt-BR");
        assert_eq!(st.selected_language_filter.as_deref(), Some("pt-BR"));
        assert_eq!(st.visible_spans().len(), 2);
        assert!(st.visible_spans().iter().all(|sp| sp.language == "pt-BR"));

        // Toggling same filter clears back to all spans.
        st.toggle_language_filter("pt-BR");
        assert!(st.selected_language_filter.is_none());
        assert_eq!(st.visible_spans().len(), 3);

        // Switching directly between foreign filters works, and main language clears filter.
        st.toggle_language_filter("fr-FR");
        assert_eq!(st.selected_language_filter.as_deref(), Some("fr-FR"));
        assert_eq!(st.visible_spans().len(), 1);
        let main = st.main_language.clone();
        st.toggle_language_filter(&main);
        assert!(st.selected_language_filter.is_none());

        // Selecting pt-BR scopes Change All strictly to pt-BR and leaves fr-FR intact.
        st.toggle_language_filter("pt-BR");
        let cat = catalog(Locale::En);
        st.change_all_to_main(&mut session, cat)
            .expect("change filtered pt-BR to main");
        assert!(st.selected_language_filter.is_none());
        assert_eq!(st.foreign_spans.len(), 1);
        assert_eq!(st.foreign_spans[0].language, "fr-FR");
        assert!(
            st.status_message
                .as_deref()
                .is_some_and(|m| m.contains("pt-BR")),
            "expected filtered status message mentioning pt-BR: {:?}",
            st.status_message
        );

        // With no filter selected, Change All converts remaining foreign spans.
        st.change_all_to_main(&mut session, cat)
            .expect("change remaining all to main");
        assert!(st.foreign_spans.is_empty());
    }

    #[test]
    fn change_all_clears_whitespace_only_foreign_fragments() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session
            .execute_command(cmd_req(
                "edit.insertText",
                json!({ "text": "Bom dia English  " }),
            ))
            .expect("insert text");
        let pid = session.selection().anchor().paragraph_id.0;
        session
            .execute_command(cmd_req(
                "proof.setRunLanguage",
                json!({ "paragraphId": pid, "start": 0, "end": 7, "lang": "pt-BR" }),
            ))
            .expect("tag prefix pt-BR");
        session
            .execute_command(cmd_req(
                "proof.setRunLanguage",
                json!({ "paragraphId": pid, "start": 15, "end": 17, "lang": "pt-BR" }),
            ))
            .expect("tag trailing whitespace pt-BR");

        let mut st = LanguagesOverviewDialogState::from_session(&mut session);
        assert_eq!(st.foreign_spans.len(), 2);
        assert_eq!(st.foreign_spans[0].text_fragment, "Bom dia");
        assert_eq!(st.foreign_spans[1].text_fragment, "");
        assert_eq!(st.foreign_spans[1].utf16_start, 15);
        assert_eq!(st.foreign_spans[1].utf16_end, 17);

        st.toggle_language_filter("pt-BR");
        let cat = catalog(Locale::En);
        st.change_all_to_main(&mut session, cat)
            .expect("change all pt-BR spans including trailing whitespace");
        assert!(st.foreign_spans.is_empty());

        session.ensure_layout().expect("ensure layout");
        let layout = session.cached_layout().expect("cached layout");
        let has_foreign_in_layout = layout
            .pages
            .iter()
            .flat_map(|p| p.columns.iter())
            .flat_map(|c| c.blocks.iter())
            .filter_map(|b| match b {
                rocx_layout::BlockBox::Paragraph(para) => Some(para),
                _ => None,
            })
            .flat_map(|para| para.lines.iter())
            .flat_map(|line| line.language_spans.iter())
            .any(|sp| rocx_layout::normalize_bcp47_tag(sp.lang.as_ref()) != "en-US");
        assert!(
            !has_foreign_in_layout,
            "expected no remaining foreign language spans in layout"
        );
    }

    #[test]
    fn overview_footer_and_filter_keys_translate_across_all_locales() {
        for locale in Locale::ALL {
            let cat = catalog(locale);
            for key in [
                "common.close",
                "common.cancel",
                "languagesOverview.changeAllLangToMain",
                "languagesOverview.changedFiltered",
                "languagesOverview.whitespaceFragment",
            ] {
                let translated = cat.translate(key);
                assert_ne!(
                    translated, key,
                    "missing translation for {key} in {:?}",
                    locale
                );
                assert!(!translated.trim().is_empty());
            }
        }
    }
}
