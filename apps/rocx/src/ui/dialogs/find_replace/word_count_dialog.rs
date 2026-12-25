//! Word Count dialog state model, method localization helpers, and GPUI builder.

use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _,
    WeakEntity, div, px,
};
use rocx_commands::{CommandRequest, EditorSession, WordCountMethod, WordCountStats};
use rocx_contracts::CommandId;
use rocx_i18n::{Catalog, catalog};
use serde_json::json;

use crate::state::{WordCountDefaultOrigin, WordCountDefaultScope};
use crate::ui::AppWorkspaceView;

use super::build_find_color_picker_ops::{stat_row, word_count_section_heading};
use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, close_active_modal, dialog_footer_close_only, error_banner,
    fmt_key, form_row, render_checkbox_line, render_dropdown_selector,
};

pub(in super::super) const WORD_COUNT_DIALOG_HEIGHT_PX: f32 = 600.0;
pub(in super::super) const WORD_COUNT_DIALOG_WITH_SELECTION_HEIGHT_PX: f32 = 696.0;
const WORD_COUNT_DIALOG_WORKSPACE_EXTRA_PX: f32 = 24.0;
pub(super) const WORD_COUNT_ROW_GAP_PX: f32 = 2.0;
pub(super) const WORD_COUNT_SECTION_GAP_PX: f32 = 8.0;

/// Returns the localization key for a [`WordCountMethod`]'s display label.
#[must_use]
pub(crate) const fn word_count_method_label_key(method: WordCountMethod) -> &'static str {
    match method {
        WordCountMethod::Uax29 => "wordCount.method.uax29",
        WordCountMethod::MicrosoftWord => "wordCount.method.microsoftWord",
        WordCountMethod::LibreOfficeWriter => "wordCount.method.libreOfficeWriter",
        WordCountMethod::Whitespace => "wordCount.method.whitespace",
        WordCountMethod::AlphabeticOnly => "wordCount.method.alphabeticOnly",
    }
}

/// Returns the localization key for a [`WordCountMethod`]'s explanatory description.
#[must_use]
pub(crate) const fn word_count_method_desc_key(method: WordCountMethod) -> &'static str {
    match method {
        WordCountMethod::Uax29 => "wordCount.method.uax29Desc",
        WordCountMethod::MicrosoftWord => "wordCount.method.microsoftWordDesc",
        WordCountMethod::LibreOfficeWriter => "wordCount.method.libreOfficeWriterDesc",
        WordCountMethod::Whitespace => "wordCount.method.whitespaceDesc",
        WordCountMethod::AlphabeticOnly => "wordCount.method.alphabeticOnlyDesc",
    }
}

/// Computes the target Word Count dialog window height in logical pixels.
#[must_use]
pub(in super::super) const fn word_count_dialog_height_px(
    has_selection: bool,
    has_workspace: bool,
) -> f32 {
    let base = if has_selection {
        WORD_COUNT_DIALOG_WITH_SELECTION_HEIGHT_PX
    } else {
        WORD_COUNT_DIALOG_HEIGHT_PX
    };
    if has_workspace {
        base + WORD_COUNT_DIALOG_WORKSPACE_EXTRA_PX
    } else {
        base
    }
}

/// Modal state backing `ActiveDialog::WordCount` (`Ctrl+Shift+G`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordCountDialogState {
    pub stats: WordCountStats,
    pub include_footnotes_endnotes: bool,
    pub selected_method: WordCountMethod,
    pub saved_feedback: Option<String>,
    pub error_message: Option<String>,
}

impl Default for WordCountDialogState {
    fn default() -> Self {
        Self {
            stats: WordCountStats::default(),
            include_footnotes_endnotes: true,
            selected_method: WordCountMethod::Uax29,
            saved_feedback: None,
            error_message: None,
        }
    }
}

impl WordCountDialogState {
    /// Queries `doc.wordCount` using the session's active default method including notes.
    #[must_use]
    pub fn from_session(session: &mut EditorSession) -> WordCountStats {
        Self::from_session_with_options(session, true)
    }

    /// Queries `doc.wordCount` using the session's active default method with explicit note toggle.
    #[must_use]
    pub fn from_session_with_options(
        session: &mut EditorSession,
        include_footnotes_endnotes: bool,
    ) -> WordCountStats {
        let method = session.word_count_method();
        Self::from_session_with_method(session, include_footnotes_endnotes, method)
    }

    /// Queries `doc.wordCount` with explicit note inclusion and [`WordCountMethod`].
    #[must_use]
    pub fn from_session_with_method(
        session: &mut EditorSession,
        include_footnotes_endnotes: bool,
        method: WordCountMethod,
    ) -> WordCountStats {
        let Ok(cmd_id) = CommandId::new("doc.wordCount") else {
            return WordCountStats::default();
        };
        session
            .execute_command(CommandRequest::new(
                cmd_id,
                json!({
                    "includeNotes": include_footnotes_endnotes,
                    "method": method.as_str(),
                }),
            ))
            .ok()
            .and_then(|out| serde_json::from_value(out.data).ok())
            .unwrap_or_default()
    }

    /// Synchronizes `selected_method` to the session's active default and refreshes statistics on open.
    pub fn open_from_session(&mut self, session: &mut EditorSession) {
        self.selected_method = session.word_count_method();
        self.saved_feedback = None;
        self.error_message = None;
        self.refresh(session);
    }

    /// Recomputes dialog statistics for the current `selected_method` and note inclusion flag.
    pub fn refresh(&mut self, session: &mut EditorSession) {
        self.stats = Self::from_session_with_method(
            session,
            self.include_footnotes_endnotes,
            self.selected_method,
        );
    }

    /// Toggles footnote/endnote inclusion and refreshes counts immediately.
    pub fn set_include_footnotes_endnotes(&mut self, session: &mut EditorSession, include: bool) {
        self.include_footnotes_endnotes = include;
        self.refresh(session);
    }

    /// Previews `method` in the dialog without mutating the saved Global or Workspace default.
    pub fn set_method(&mut self, session: &mut EditorSession, method: WordCountMethod) {
        self.selected_method = method;
        self.saved_feedback = None;
        self.error_message = None;
        self.refresh(session);
    }
}

fn format_default_status_line(ws: &AppWorkspaceView, cat: &Catalog) -> String {
    let active_default = ws.state.settings.word_count_method;
    let method_name = cat.translate(word_count_method_label_key(active_default));
    let key = match ws.state.word_count_default_origin() {
        WordCountDefaultOrigin::Global => "wordCount.defaultStatusGlobal",
        WordCountDefaultOrigin::WorkspaceOverride => "wordCount.defaultStatusWorkspaceOverride",
        WordCountDefaultOrigin::WorkspaceInherited => "wordCount.defaultStatusWorkspaceInherited",
    };
    fmt_key(cat, key, &[("method", method_name.as_str())])
}

fn save_default_action(
    view: &mut AppWorkspaceView,
    scope: WordCountDefaultScope,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    let method = view.dialog_host.word_count.selected_method;
    let cat = catalog(view.state.session.locale());
    match view.state.save_word_count_method_default(method, scope) {
        Ok(()) => {
            view.invalidate_word_count_caches();
            let feedback_key = match scope {
                WordCountDefaultScope::Global => "wordCount.savedGlobalFeedback",
                WordCountDefaultScope::Workspace => "wordCount.savedWorkspaceFeedback",
            };
            view.dialog_host.word_count.saved_feedback = Some(cat.translate(feedback_key));
            view.dialog_host.word_count.error_message = None;
        }
        Err(err) => {
            view.dialog_host.word_count.saved_feedback = None;
            view.dialog_host.word_count.error_message = Some(err.to_string());
        }
    }
    cx.notify();
}

fn build_word_count_method_section(
    ws: &AppWorkspaceView,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let dlg = &ws.dialog_host.word_count;
    let method_opts: Vec<(WordCountMethod, String)> = WordCountMethod::ALL
        .iter()
        .map(|&m| (m, cat.translate(word_count_method_label_key(m))))
        .collect();
    let w_method = weak.clone();
    let selector = render_dropdown_selector(
        "wc-method-dd",
        &method_opts,
        dlg.selected_method,
        280.0,
        move |method, _, app| {
            let _ = w_method.update(app, |view, cx| {
                view.dialog_host
                    .word_count
                    .set_method(&mut view.state.session, method);
                cx.notify();
            });
        },
        cx,
    );

    let desc_card = div()
        .w_full()
        .min_w_0()
        .px_3()
        .py_2()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary)
        .text_xs()
        .line_height(gpui_kit::relative(1.4))
        .text_color(cx.theme().muted_foreground)
        .child(cat.translate(word_count_method_desc_key(dlg.selected_method)));

    let origin = ws.state.word_count_default_origin();
    let has_workspace = ws.state.active_workspace.is_some();
    let status_line = div()
        .text_xs()
        .line_height(gpui_kit::relative(1.35))
        .text_color(cx.theme().muted_foreground)
        .child(format_default_status_line(ws, cat));

    let mut action_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_2()
        .w_full()
        .min_w_0();

    if has_workspace {
        let ws_already_pinned = origin == WordCountDefaultOrigin::WorkspaceOverride
            && dlg.selected_method == ws.state.settings.word_count_method;
        let w_ws = weak.clone();
        let ws_btn = Button::new("wc-save-workspace-default")
            .small()
            .label(cat.translate("wordCount.saveWorkspaceDefault"))
            .disabled(ws_already_pinned)
            .on_click(move |_, _, app| {
                let _ = w_ws.update(app, |view, cx| {
                    save_default_action(view, WordCountDefaultScope::Workspace, cx);
                });
            });
        let ws_btn = if ws_already_pinned {
            ws_btn.outline()
        } else {
            ws_btn.primary()
        };

        let global_already_active = origin == WordCountDefaultOrigin::WorkspaceInherited
            && dlg.selected_method == ws.state.word_count_global_default();
        let w_global = weak.clone();
        let global_btn = Button::new("wc-save-global-default")
            .small()
            .outline()
            .label(cat.translate("wordCount.saveGlobalDefault"))
            .disabled(global_already_active)
            .on_click(move |_, _, app| {
                let _ = w_global.update(app, |view, cx| {
                    save_default_action(view, WordCountDefaultScope::Global, cx);
                });
            });

        action_row = action_row.child(ws_btn).child(global_btn);
    } else {
        let already_global = dlg.selected_method == ws.state.settings.word_count_method;
        let w_global = weak.clone();
        let global_btn = Button::new("wc-save-global-default")
            .small()
            .label(cat.translate("wordCount.setGlobalDefault"))
            .disabled(already_global)
            .on_click(move |_, _, app| {
                let _ = w_global.update(app, |view, cx| {
                    save_default_action(view, WordCountDefaultScope::Global, cx);
                });
            });
        let global_btn = if already_global {
            global_btn.outline()
        } else {
            global_btn.primary()
        };
        action_row = action_row.child(global_btn);
    }

    let mut section = v_flex()
        .w_full()
        .min_w_0()
        .gap_2()
        .child(form_row(
            cat.translate("wordCount.methodLabel"),
            selector,
            cx,
        ))
        .child(desc_card)
        .child(status_line)
        .child(action_row);

    if let Some(feedback) = &dlg.saved_feedback {
        section = section.child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.35))
                .text_color(cx.theme().primary)
                .child(feedback.clone()),
        );
    }

    section.into_any_element()
}

pub(in super::super) fn build_word_count_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let dlg = &ws.dialog_host.word_count;
    let stats = &dlg.stats;
    let w_toggle = weak.clone();

    let doc_stats_group = v_flex()
        .w_full()
        .min_w_0()
        .gap(px(WORD_COUNT_ROW_GAP_PX))
        .child(word_count_section_heading(
            cat.translate("wordCount.documentStats"),
            cx,
        ))
        .child(stat_row(cat.translate("wordCount.pages"), stats.pages, cx))
        .child(stat_row(cat.translate("wordCount.words"), stats.words, cx))
        .child(stat_row(
            cat.translate("wordCount.charsNoSpaces"),
            stats.chars_no_spaces,
            cx,
        ))
        .child(stat_row(
            cat.translate("wordCount.charsWithSpaces"),
            stats.chars_with_spaces,
            cx,
        ))
        .child(stat_row(
            cat.translate("wordCount.paragraphs"),
            stats.paragraphs,
            cx,
        ))
        .child(stat_row(cat.translate("wordCount.lines"), stats.lines, cx));

    let cursor_stats_group = v_flex()
        .w_full()
        .min_w_0()
        .gap(px(WORD_COUNT_ROW_GAP_PX))
        .child(word_count_section_heading(
            cat.translate("wordCount.cursorStats"),
            cx,
        ))
        .child(stat_row(
            cat.translate("wordCount.wordsBeforeCursor"),
            stats.words_before_cursor,
            cx,
        ))
        .child(stat_row(
            cat.translate("wordCount.wordsAfterCursor"),
            stats.words_after_cursor,
            cx,
        ))
        .child(stat_row(
            cat.translate("wordCount.charsBeforeCursor"),
            stats.chars_before_cursor,
            cx,
        ))
        .child(stat_row(
            cat.translate("wordCount.charsAfterCursor"),
            stats.chars_after_cursor,
            cx,
        ));

    let mut content = v_flex()
        .id("word-count-body-scroll")
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .min_w_0()
        .overflow_y_scrollbar()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap(px(WORD_COUNT_SECTION_GAP_PX))
        .children(error_banner(dlg.error_message.as_deref(), cx))
        .child(build_word_count_method_section(ws, &weak, cat, cx))
        .child(div().h(px(1.0)).bg(cx.theme().border))
        .child(doc_stats_group)
        .child(render_checkbox_line(
            "wc-include-notes",
            cat.translate("wordCount.includeFootnotesEndnotes"),
            dlg.include_footnotes_endnotes,
            move |v, _, app| {
                let _ = w_toggle.update(app, |view, cx| {
                    view.dialog_host
                        .word_count
                        .set_include_footnotes_endnotes(&mut view.state.session, *v);
                    cx.notify();
                });
            },
        ))
        .child(div().h(px(1.0)).bg(cx.theme().border))
        .child(cursor_stats_group);

    if stats.has_selection {
        let selection_stats_group = v_flex()
            .w_full()
            .min_w_0()
            .gap(px(WORD_COUNT_ROW_GAP_PX))
            .child(word_count_section_heading(
                cat.translate("wordCount.selectionStats"),
                cx,
            ))
            .child(stat_row(
                cat.translate("wordCount.words"),
                stats.selection_words,
                cx,
            ))
            .child(stat_row(
                cat.translate("wordCount.charsWithSpaces"),
                stats.selection_chars_with_spaces,
                cx,
            ))
            .child(stat_row(
                cat.translate("wordCount.paragraphs"),
                stats.selection_paragraphs,
                cx,
            ));
        content = content
            .child(div().h(px(1.0)).bg(cx.theme().border))
            .child(selection_stats_group);
    }

    let footer = dialog_footer_close_only(cat, cx, move |window, app| {
        let _ = weak.update(app, |view, cx| close_active_modal(view, window, cx));
    });
    (vec![content.into_any_element()], footer)
}
