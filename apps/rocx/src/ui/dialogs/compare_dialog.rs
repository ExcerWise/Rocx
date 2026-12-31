//! Compare Documents and Save Named Version modal dialogs (`Task 5`).

use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, IntoElement, ParentElement as _, SharedString, Styled as _,
    WeakEntity, Window, div,
};
use rocx_commands::{CommandRequest, EditorSession};
use rocx_contracts::{CommandId, MarkupViewMode, MergeConflictPolicy};
use rocx_i18n::Catalog;
use rocx_versioning::{MAX_VERSION_LABEL_BYTES, validate_version_label};
use serde_json::{Map, Value, json};

use crate::native_io::FileDialogKind;
use crate::state::ActiveDialog;
use crate::ui::AppWorkspaceView;
use crate::ui::dialogs::{
    close_active_modal, error_banner, form_row, info_banner, input_adjacent_button, input_control,
    input_control_full_width, option_pill, render_checkbox_line,
};
use crate::ui::slot_widgets::lucide_15_icon;

/// Browse target inside the Compare Documents modal dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CompareBrowseTarget {
    Original,
    Revised,
}

/// Modal form state for the Compare Documents dialog (`ActiveDialog::CompareDocuments`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompareDialogState {
    /// Filesystem path to the original `.docx` file.
    pub original_path: String,
    /// Filesystem path to the revised `.docx` file.
    pub revised_path: String,
    /// Reviewer author name stamped on generated tracked changes.
    pub author: String,
    /// Whether run/paragraph formatting differences are tracked as formatting changes.
    pub compare_formatting: bool,
    /// Whether table structure and cell differences are compared.
    pub compare_tables: bool,
    /// Whether header and footer stories are compared.
    pub compare_headers_footers: bool,
    /// Whether footnote and endnote stories are compared.
    pub compare_notes: bool,
    /// Active inline validation or command error shown in the modal.
    pub validation_error: Option<String>,
    /// Active informational status banner (for example when documents are identical).
    pub status_message: Option<String>,
}

impl Default for CompareDialogState {
    fn default() -> Self {
        Self {
            original_path: String::new(),
            revised_path: String::new(),
            author: String::new(),
            compare_formatting: true,
            compare_tables: true,
            compare_headers_footers: true,
            compare_notes: true,
            validation_error: None,
            status_message: None,
        }
    }
}

impl CompareDialogState {
    /// Initializes modal state from the active [`EditorSession`], prefilling any bound document
    /// path as the Original document and the active reviewer name as Author.
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let original_path = session
            .lifecycle()
            .source_path
            .as_deref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        Self {
            original_path,
            author: session.author().name.clone(),
            ..Self::default()
        }
    }

    /// Validates non-empty Original/Revised paths and builds a `compare.documents` command request.
    pub fn build_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let orig = self.original_path.trim();
        if orig.is_empty() {
            return Err(cat.translate("compareDocuments.errors.invalidOriginal"));
        }
        let rev = self.revised_path.trim();
        if rev.is_empty() {
            return Err(cat.translate("compareDocuments.fileRequired"));
        }

        let mut map = Map::new();
        map.insert("originalPath".to_owned(), Value::String(orig.to_owned()));
        map.insert("revisedPath".to_owned(), Value::String(rev.to_owned()));
        let author = self.author.trim();
        if !author.is_empty() {
            map.insert("author".to_owned(), Value::String(author.to_owned()));
        }
        map.insert(
            "compareFormatting".to_owned(),
            Value::Bool(self.compare_formatting),
        );
        map.insert("compareTables".to_owned(), Value::Bool(self.compare_tables));
        map.insert(
            "compareHeadersFooters".to_owned(),
            Value::Bool(self.compare_headers_footers),
        );
        map.insert("compareNotes".to_owned(), Value::Bool(self.compare_notes));

        let id = CommandId::new("compare.documents").map_err(|e| e.to_string())?;
        Ok(CommandRequest::new(id, Value::Object(map)))
    }
}

/// Modal form state for the Save Named Version dialog (`ActiveDialog::SaveNamedVersion`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SaveNamedVersionDialogState {
    /// User-entered milestone version label (`1..=MAX_VERSION_LABEL_BYTES` without control chars).
    pub label: String,
    /// Active inline validation or command error shown in the modal.
    pub validation_error: Option<String>,
}

impl SaveNamedVersionDialogState {
    /// Validates the version label bounds and builds a `version.saveNamed` command request.
    pub fn build_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let trimmed = self.label.trim();
        if trimmed.is_empty()
            || self.label.len() > MAX_VERSION_LABEL_BYTES
            || trimmed.len() > MAX_VERSION_LABEL_BYTES
            || validate_version_label(&self.label).is_err()
        {
            return Err(cat.translate("versionHistory.labelInvalid"));
        }
        let id = CommandId::new("version.saveNamed").map_err(|e| e.to_string())?;
        Ok(CommandRequest::new(id, json!({ "label": trimmed })))
    }
}

pub(crate) fn apply_picked_compare_file(
    ws: &mut AppWorkspaceView,
    target: CompareBrowseTarget,
    path: &Path,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    match ws.state.session.sandbox().resolve_read_path(path) {
        Ok(resolved) => {
            let text = resolved.to_string_lossy().into_owned();
            let input_key = match target {
                CompareBrowseTarget::Original => {
                    ws.dialog_host.compare.original_path = text.clone();
                    "compare.orig"
                }
                CompareBrowseTarget::Revised => {
                    ws.dialog_host.compare.revised_path = text.clone();
                    "compare.rev"
                }
            };
            ws.dialog_host.compare.validation_error = None;
            ws.dialog_host.compare.status_message = None;
            ws.dialog_host.set_input_text(input_key, &text, window, cx);
        }
        Err(err) => {
            ws.dialog_host.compare.validation_error = Some(err.to_string());
            ws.dialog_host.compare.status_message = None;
        }
    }
    cx.notify();
}

pub(super) fn execute_compare_dialog(
    ws: &mut AppWorkspaceView,
    cat: &Catalog,
    cx: &mut Context<AppWorkspaceView>,
) -> bool {
    let cmd = match ws.dialog_host.compare.build_command(cat) {
        Ok(cmd) => cmd,
        Err(err) => {
            ws.dialog_host.compare.validation_error = Some(err);
            ws.dialog_host.compare.status_message = None;
            cx.notify();
            return false;
        }
    };

    let outcome = match ws.state.session.execute_command(cmd) {
        Ok(out) => out,
        Err(err) => {
            ws.dialog_host.compare.validation_error = Some(err.to_string());
            ws.dialog_host.compare.status_message = None;
            cx.notify();
            return false;
        }
    };

    if outcome.data.get("identical").and_then(Value::as_bool) == Some(true) {
        let _ = ws.state.session.take_pending_compare_package();
        ws.dialog_host.compare.validation_error = None;
        ws.dialog_host.compare.status_message = Some(cat.translate("compare.identicalDocuments"));
        cx.notify();
        return false;
    }

    let title = compare_window_title(&ws.dialog_host.compare, cat);
    ws.dialog_host.compare.validation_error = None;
    ws.dialog_host.compare.status_message = None;
    if let Some(pkg) = ws.state.session.take_pending_compare_package() {
        ws.open_untitled_package_window(pkg, title, MarkupViewMode::AllMarkup, cx);
    }
    true
}

fn compare_window_title(state: &CompareDialogState, cat: &Catalog) -> String {
    let base = cat.translate("compare.title");
    let stem = Path::new(state.revised_path.trim())
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty());
    match stem {
        Some(name) => format!("{base} — {name}"),
        None => base,
    }
}

fn path_picker_row(
    input: AnyElement,
    browse_id: &'static str,
    browse_label: String,
    target: CompareBrowseTarget,
    weak: WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2p5()
        .w_full()
        .child(div().flex_1().min_w_0().child(input))
        .child(
            input_adjacent_button(browse_id)
                .outline()
                .icon(lucide_15_icon(IconName::FolderOpen))
                .label(browse_label)
                .on_click(move |_, window, app| {
                    let _ = weak.update(app, |view, cx| {
                        view.dialog_host.compare_browse_target = Some(target);
                        view.open_native_file_dialog(FileDialogKind::CompareDocx, window, cx);
                    });
                }),
        )
        .into_any_element()
}

fn compare_option_checkbox<F>(
    id: &'static str,
    label: String,
    checked: bool,
    weak: WeakEntity<AppWorkspaceView>,
    update: F,
) -> AnyElement
where
    F: Fn(&mut CompareDialogState, bool) + 'static,
{
    render_checkbox_line(id, label, checked, move |next, _, app| {
        let _ = weak.update(app, |view, cx| {
            update(&mut view.dialog_host.compare, *next);
            view.dialog_host.compare.status_message = None;
            cx.notify();
        });
    })
}

fn footer_with_primary_action<F1, F2>(
    cat: &Catalog,
    primary_id: &'static str,
    primary_label: impl Into<SharedString>,
    cx: &App,
    on_ok: F1,
    on_cancel: F2,
) -> AnyElement
where
    F1: Fn(&mut Window, &mut App) + 'static,
    F2: Fn(&mut Window, &mut App) + 'static,
{
    h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            Button::new("dlg-cancel")
                .outline()
                .label(cat.translate("common.cancel"))
                .on_click(move |_, window, app| on_cancel(window, app)),
        )
        .child(
            Button::new(primary_id)
                .primary()
                .label(primary_label)
                .on_click(move |_, window, app| on_ok(window, app)),
        )
        .into_any_element()
}

pub(super) fn build_compare_documents_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.compare;
    let browse = cat.translate("desktop.browse");
    let mut items = vec![
        form_row(
            cat.translate("compare.originalDocument"),
            path_picker_row(
                input_control_full_width(&ws.dialog_host, "compare.orig"),
                "dlg-cmp-browse-orig",
                browse.clone(),
                CompareBrowseTarget::Original,
                weak.clone(),
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("compare.revisedDocument"),
            path_picker_row(
                input_control_full_width(&ws.dialog_host, "compare.rev"),
                "dlg-cmp-browse-rev",
                browse,
                CompareBrowseTarget::Revised,
                weak.clone(),
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("compareDocuments.author"),
            super::input_control_full_width(&ws.dialog_host, "compare.author"),
            cx,
        ),
        v_flex()
            .gap_2p5()
            .child(compare_option_checkbox(
                "dlg-cmp-fmt",
                cat.translate("compareDocuments.detectFormatting"),
                st.compare_formatting,
                weak.clone(),
                |s, v| s.compare_formatting = v,
            ))
            .child(compare_option_checkbox(
                "dlg-cmp-tables",
                cat.translate("compare.compareTables"),
                st.compare_tables,
                weak.clone(),
                |s, v| s.compare_tables = v,
            ))
            .child(compare_option_checkbox(
                "dlg-cmp-hf",
                cat.translate("compare.compareHeadersFooters"),
                st.compare_headers_footers,
                weak.clone(),
                |s, v| s.compare_headers_footers = v,
            ))
            .child(compare_option_checkbox(
                "dlg-cmp-notes",
                cat.translate("compare.compareNotes"),
                st.compare_notes,
                weak.clone(),
                |s, v| s.compare_notes = v,
            ))
            .into_any_element(),
    ];

    if let Some(info) = info_banner(st.status_message.as_deref(), cx) {
        items.push(info);
    }
    if let Some(err) = error_banner(st.validation_error.as_deref(), cx) {
        items.push(err);
    }

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = footer_with_primary_action(
        cat,
        "dlg-compare-run",
        cat.translate("compare.runCompare"),
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let locale = view.state.session.locale();
                let cat = rocx_i18n::catalog(locale);
                if execute_compare_dialog(view, cat, cx) {
                    close_active_modal(view, window, cx);
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (items, footer)
}

pub(super) fn build_save_named_version_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.save_named_version;
    let mut items = vec![form_row(
        cat.translate("versionHistory.saveNamed"),
        input_control(&ws.dialog_host, "version.save_label", 290.0),
        cx,
    )];
    if let Some(err) = error_banner(st.validation_error.as_deref(), cx) {
        items.push(err);
    }

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = footer_with_primary_action(
        cat,
        "dlg-version-save",
        cat.translate("toolbar.save"),
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                if super::confirm_active_dialog(view, ActiveDialog::SaveNamedVersion, window, cx) {
                    close_active_modal(view, window, cx);
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (items, footer)
}

/// Browse target inside the 3-Way Merge Documents modal dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MergeBrowseTarget {
    Base,
    Ours,
    Theirs,
}

/// Modal form state for 3-Way Merge (`ActiveDialog::MergeDocuments`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeDialogState {
    pub base_path: String,
    pub ours_path: String,
    pub theirs_path: String,
    pub ours_author: String,
    pub theirs_author: String,
    pub conflict_policy: MergeConflictPolicy,
    pub compare_formatting: bool,
    pub compare_tables: bool,
    pub compare_headers_footers: bool,
    pub compare_notes: bool,
    pub merge_comments: bool,
    pub validation_error: Option<String>,
    pub status_message: Option<String>,
}

impl Default for MergeDialogState {
    fn default() -> Self {
        Self {
            base_path: String::new(),
            ours_path: String::new(),
            theirs_path: String::new(),
            ours_author: String::new(),
            theirs_author: String::new(),
            conflict_policy: MergeConflictPolicy::KeepBothAsTracked,
            compare_formatting: true,
            compare_tables: true,
            compare_headers_footers: true,
            compare_notes: true,
            merge_comments: true,
            validation_error: None,
            status_message: None,
        }
    }
}

impl MergeDialogState {
    /// Initializes 3-way merge state from `session`, prefilling the open file as Base if bound
    /// and the active reviewer name as Ours Author.
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let base_path = session
            .lifecycle()
            .source_path
            .as_deref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        Self {
            base_path,
            ours_author: session.author().name.clone(),
            ..Self::default()
        }
    }

    fn inputs(&self) -> [(&'static str, &'static str, &str); 3] {
        [
            (
                "merge.base",
                "dialogs.merge.baseDocument",
                self.base_path.trim(),
            ),
            (
                "merge.ours",
                "dialogs.merge.oursDocument",
                self.ours_path.trim(),
            ),
            (
                "merge.theirs",
                "dialogs.merge.theirsDocument",
                self.theirs_path.trim(),
            ),
        ]
    }

    pub(super) fn missing_input(&self, cat: &Catalog) -> Option<(&'static str, String)> {
        self.inputs()
            .into_iter()
            .find(|(_, _, value)| value.is_empty())
            .map(|(field, key, _)| {
                (
                    field,
                    format!(
                        "{} · {}",
                        cat.translate(key),
                        cat.translate("dialogs.mediaOle.browseFile")
                    ),
                )
            })
    }

    pub(super) fn invalid_input(
        &self,
        session: &EditorSession,
        cat: &Catalog,
    ) -> Option<(&'static str, String)> {
        self.inputs().into_iter().find_map(|(field, key, value)| {
            let message = match session.check_merge_input(value) {
                Ok(()) => return None,
                Err(error) => format!(
                    "{} · {} · {}",
                    cat.translate(key),
                    cat.translate("compareDocuments.errors.invalidRevised"),
                    error
                ),
            };
            Some((field, message))
        })
    }

    /// Validates paths and builds the canonical `compare.merge3Way` command request.
    pub fn build_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        if let Some((_, error)) = self.missing_input(cat) {
            return Err(error);
        }
        let base = self.base_path.trim();
        let ours = self.ours_path.trim();
        let theirs = self.theirs_path.trim();

        let mut map = Map::new();
        map.insert("basePath".to_owned(), Value::String(base.to_owned()));
        map.insert("oursPath".to_owned(), Value::String(ours.to_owned()));
        map.insert("theirsPath".to_owned(), Value::String(theirs.to_owned()));
        map.insert(
            "conflictPolicy".to_owned(),
            Value::String(self.conflict_policy.as_id_str().to_owned()),
        );
        let ours_author = self.ours_author.trim();
        if !ours_author.is_empty() {
            map.insert(
                "oursAuthor".to_owned(),
                Value::String(ours_author.to_owned()),
            );
        }
        let theirs_author = self.theirs_author.trim();
        if !theirs_author.is_empty() {
            map.insert(
                "theirsAuthor".to_owned(),
                Value::String(theirs_author.to_owned()),
            );
        }
        map.insert(
            "compareFormatting".to_owned(),
            Value::Bool(self.compare_formatting),
        );
        map.insert("compareTables".to_owned(), Value::Bool(self.compare_tables));
        map.insert(
            "compareHeadersFooters".to_owned(),
            Value::Bool(self.compare_headers_footers),
        );
        map.insert("compareNotes".to_owned(), Value::Bool(self.compare_notes));
        map.insert("mergeComments".to_owned(), Value::Bool(self.merge_comments));
        map.insert("returnBase64".to_owned(), Value::Bool(false));
        map.insert("activatePreview".to_owned(), Value::Bool(false));

        let id = CommandId::new("compare.merge3Way").map_err(|e| e.to_string())?;
        Ok(CommandRequest::new(id, Value::Object(map)))
    }
}

pub(crate) fn apply_picked_merge_file(
    ws: &mut AppWorkspaceView,
    target: MergeBrowseTarget,
    path: &Path,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    match ws.state.session.sandbox().resolve_read_path(path) {
        Ok(resolved) => {
            let text = resolved.to_string_lossy().into_owned();
            let input_key = match target {
                MergeBrowseTarget::Base => {
                    ws.dialog_host.merge.base_path = text.clone();
                    "merge.base"
                }
                MergeBrowseTarget::Ours => {
                    ws.dialog_host.merge.ours_path = text.clone();
                    "merge.ours"
                }
                MergeBrowseTarget::Theirs => {
                    ws.dialog_host.merge.theirs_path = text.clone();
                    "merge.theirs"
                }
            };
            ws.dialog_host.merge.validation_error = None;
            ws.dialog_host.merge.status_message = None;
            ws.dialog_host.set_input_text(input_key, &text, window, cx);
        }
        Err(err) => {
            ws.dialog_host.merge.validation_error = Some(err.to_string());
            ws.dialog_host.merge.status_message = None;
        }
    }
    cx.notify();
}

pub(super) fn execute_merge_dialog(
    ws: &mut AppWorkspaceView,
    cat: &Catalog,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> bool {
    let cmd = match ws.dialog_host.merge.build_command(cat) {
        Ok(cmd) => cmd,
        Err(err) => {
            if let Some((field, _)) = ws.dialog_host.merge.missing_input(cat)
                && let Some(input) = ws.dialog_host.inputs.get(field)
            {
                input.update(cx, |state, c| state.focus(window, c));
            }
            ws.dialog_host.merge.validation_error = Some(err);
            ws.dialog_host.merge.status_message = None;
            cx.notify();
            return false;
        }
    };

    if let Err(err) = ws.state.session.execute_command(cmd) {
        let bad = ws.dialog_host.merge.invalid_input(&ws.state.session, cat);
        ws.dialog_host.merge.validation_error = Some(if let Some((field, message)) = bad {
            if let Some(input) = ws.dialog_host.inputs.get(field) {
                input.update(cx, |state, c| state.focus(window, c));
            }
            message
        } else {
            err.to_string()
        });
        ws.dialog_host.merge.status_message = None;
        cx.notify();
        return false;
    }

    let title = merge_window_title(&ws.dialog_host.merge, cat);
    ws.dialog_host.merge.validation_error = None;
    ws.dialog_host.merge.status_message = None;
    if let Some(pkg) = ws.state.session.take_pending_compare_package() {
        ws.open_untitled_package_window(pkg, title, MarkupViewMode::AllMarkup, cx);
    }
    true
}

fn merge_window_title(state: &MergeDialogState, cat: &Catalog) -> String {
    let base = cat.translate("dialogs.merge.title");
    let stem = Path::new(state.theirs_path.trim())
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty());
    match stem {
        Some(name) => format!("{base} — {name}"),
        None => base,
    }
}

fn merge_browse_row(
    ws: &AppWorkspaceView,
    input_key: &'static str,
    browse_id: &'static str,
    target: MergeBrowseTarget,
    cat: &Catalog,
    weak: WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2p5()
        .w_full()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(input_control_full_width(&ws.dialog_host, input_key)),
        )
        .child(
            input_adjacent_button(browse_id)
                .outline()
                .icon(lucide_15_icon(IconName::FolderOpen))
                .label(cat.translate("desktop.browse"))
                .on_click(move |_, window, app| {
                    let _ = weak.update(app, |view, cx| {
                        view.dialog_host.compare_browse_target = None;
                        view.dialog_host.merge_browse_target = Some(target);
                        view.open_native_file_dialog(FileDialogKind::MergeDocx, window, cx);
                    });
                }),
        )
        .into_any_element()
}

fn merge_policy_button(
    id: &'static str,
    policy: MergeConflictPolicy,
    active: MergeConflictPolicy,
    label: String,
    weak: WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    option_pill(id, label, active == policy, cx)
        .on_click(move |_, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.merge.conflict_policy = policy;
                view.dialog_host.merge.validation_error = None;
                cx.notify();
            });
        })
        .into_any_element()
}

fn merge_option_checkbox<F>(
    id: &'static str,
    label: String,
    checked: bool,
    weak: WeakEntity<AppWorkspaceView>,
    update: F,
) -> AnyElement
where
    F: Fn(&mut MergeDialogState, bool) + 'static,
{
    render_checkbox_line(id, label, checked, move |next, _, app| {
        let _ = weak.update(app, |view, cx| {
            update(&mut view.dialog_host.merge, *next);
            view.dialog_host.merge.status_message = None;
            cx.notify();
        });
    })
}

pub(super) fn build_merge_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.merge;
    let mut items = vec![
        div()
            .text_sm()
            .child(cat.translate("dialogs.merge.explanation"))
            .into_any_element(),
        form_row(
            cat.translate("dialogs.merge.baseDocument"),
            merge_browse_row(
                ws,
                "merge.base",
                "dlg-merge-browse-base",
                MergeBrowseTarget::Base,
                cat,
                weak.clone(),
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.merge.oursDocument"),
            merge_browse_row(
                ws,
                "merge.ours",
                "dlg-merge-browse-ours",
                MergeBrowseTarget::Ours,
                cat,
                weak.clone(),
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.merge.theirsDocument"),
            merge_browse_row(
                ws,
                "merge.theirs",
                "dlg-merge-browse-theirs",
                MergeBrowseTarget::Theirs,
                cat,
                weak.clone(),
                cx,
            ),
            cx,
        ),
        form_row(
            format!("{} (Ours)", cat.translate("dialogs.docProps.author")),
            input_control_full_width(&ws.dialog_host, "merge.ours_author"),
            cx,
        ),
        form_row(
            format!("{} (Theirs)", cat.translate("dialogs.docProps.author")),
            input_control_full_width(&ws.dialog_host, "merge.theirs_author"),
            cx,
        ),
        form_row(
            cat.translate("dialogs.merge.conflictPolicy"),
            h_flex()
                .flex_row_dir(cx)
                .flex_wrap()
                .gap_1p5()
                .child(merge_policy_button(
                    "dlg-merge-policy-both",
                    MergeConflictPolicy::KeepBothAsTracked,
                    st.conflict_policy,
                    cat.translate("dialogs.merge.keepBoth"),
                    weak.clone(),
                    cx,
                ))
                .child(merge_policy_button(
                    "dlg-merge-policy-ours",
                    MergeConflictPolicy::PreferOurs,
                    st.conflict_policy,
                    cat.translate("dialogs.merge.preferOurs"),
                    weak.clone(),
                    cx,
                ))
                .child(merge_policy_button(
                    "dlg-merge-policy-theirs",
                    MergeConflictPolicy::PreferTheirs,
                    st.conflict_policy,
                    cat.translate("dialogs.merge.preferTheirs"),
                    weak.clone(),
                    cx,
                ))
                .into_any_element(),
            cx,
        ),
        v_flex()
            .gap_1p5()
            .pt_1()
            .child(merge_option_checkbox(
                "dlg-merge-fmt",
                cat.translate("compare.compareFormatting"),
                st.compare_formatting,
                weak.clone(),
                |s, v| s.compare_formatting = v,
            ))
            .child(merge_option_checkbox(
                "dlg-merge-tables",
                cat.translate("compare.compareTables"),
                st.compare_tables,
                weak.clone(),
                |s, v| s.compare_tables = v,
            ))
            .child(merge_option_checkbox(
                "dlg-merge-hf",
                cat.translate("compare.compareHeadersFooters"),
                st.compare_headers_footers,
                weak.clone(),
                |s, v| s.compare_headers_footers = v,
            ))
            .child(merge_option_checkbox(
                "dlg-merge-notes",
                cat.translate("compare.compareNotes"),
                st.compare_notes,
                weak.clone(),
                |s, v| s.compare_notes = v,
            ))
            .child(merge_option_checkbox(
                "dlg-merge-comments",
                cat.translate("findReplace.scopeComments"),
                st.merge_comments,
                weak.clone(),
                |s, v| s.merge_comments = v,
            ))
            .into_any_element(),
    ];

    if let Some(info) = info_banner(st.status_message.as_deref(), cx) {
        items.push(info);
    }
    if let Some(err) = error_banner(st.validation_error.as_deref(), cx) {
        items.push(err);
    }

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = footer_with_primary_action(
        cat,
        "dlg-merge-run",
        cat.translate("dialogs.merge.runMerge"),
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let locale = view.state.session.locale();
                let cat = rocx_i18n::catalog(locale);
                if execute_merge_dialog(view, cat, window, cx) {
                    close_active_modal(view, window, cx);
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (items, footer)
}

#[cfg(test)]
mod tests;
