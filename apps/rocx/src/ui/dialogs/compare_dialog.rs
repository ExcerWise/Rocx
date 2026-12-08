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
    close_active_modal, error_banner, form_row, info_banner, input_control,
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
            Button::new(browse_id)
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

    /// Validates paths and builds the canonical `compare.merge3Way` command request.
    pub fn build_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let base = self.base_path.trim();
        if base.is_empty() {
            return Err(cat.translate("compareDocuments.errors.invalidOriginal"));
        }
        let ours = self.ours_path.trim();
        let theirs = self.theirs_path.trim();
        if ours.is_empty() || theirs.is_empty() {
            return Err(cat.translate("compareDocuments.fileRequired"));
        }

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
    cx: &mut Context<AppWorkspaceView>,
) -> bool {
    let cmd = match ws.dialog_host.merge.build_command(cat) {
        Ok(cmd) => cmd,
        Err(err) => {
            ws.dialog_host.merge.validation_error = Some(err);
            ws.dialog_host.merge.status_message = None;
            cx.notify();
            return false;
        }
    };

    if let Err(err) = ws.state.session.execute_command(cmd) {
        ws.dialog_host.merge.validation_error = Some(err.to_string());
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
            Button::new(browse_id)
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
                if execute_merge_dialog(view, cat, cx) {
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
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_commands::{CommandError, EditorSession, PathSandbox, SessionConfig};
    use rocx_contracts::{AuthorIdentity, ResourceLimits};
    use rocx_i18n::{Locale, catalog};
    use rocx_store::{OoxmlPackage, read_tracking_settings, serialize_ooxml_part};
    use rocx_versioning::{MAX_VERSION_LABEL_BYTES, VersionStore, VersionStoreConfig};
    use serde_json::json;

    use super::{CompareDialogState, SaveNamedVersionDialogState};

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let id = SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("rocx-cmp-dlg-{prefix}-{}-{id}", std::process::id()));
            fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn build_docx_bytes(text: &str) -> Vec<u8> {
        let mut s = EditorSession::new_blank(SessionConfig::default()).expect("blank session");
        let cmd = rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("edit.insertText").expect("id"),
            json!({ "text": text }),
        );
        s.execute_command(cmd).expect("insert text");
        s.package().to_bytes().expect("serialize docx")
    }

    #[test]
    fn compare_dialog_validates_paths_builds_command_and_enforces_sandbox() {
        let tmp = TempDirGuard::new("sandbox");
        let allowed = tmp.path().join("allowed");
        let outside = tmp.path().join("outside");
        fs::create_dir_all(&allowed).expect("allowed dir");
        fs::create_dir_all(&outside).expect("outside dir");

        let orig_path = allowed.join("original.docx");
        let rev_path = allowed.join("revised.docx");
        let outside_path = outside.join("secret.docx");
        fs::write(&orig_path, build_docx_bytes("Alpha one")).expect("write orig");
        fs::write(&rev_path, build_docx_bytes("Alpha two")).expect("write rev");
        fs::write(&outside_path, build_docx_bytes("Secret")).expect("write outside");

        let sandbox = PathSandbox::confined(vec![allowed.clone()], vec![allowed.clone()]);
        let mut session = EditorSession::new_blank(SessionConfig {
            sandbox,
            author: AuthorIdentity::new("Alice", Some("AL")).expect("author"),
            ..SessionConfig::default()
        })
        .expect("session");
        let cat = catalog(Locale::En);

        let mut dlg = CompareDialogState::from_session(&session);
        assert!(dlg.original_path.is_empty());
        assert_eq!(dlg.author, "Alice");
        assert!(
            dlg.build_command(cat).is_err(),
            "empty original must reject"
        );

        dlg.original_path = orig_path.to_string_lossy().into_owned();
        assert!(dlg.build_command(cat).is_err(), "empty revised must reject");

        dlg.revised_path = rev_path.to_string_lossy().into_owned();
        let req = dlg.build_command(cat).expect("valid compare command");
        assert_eq!(req.command.as_str(), "compare.documents");
        let outcome = session.execute_command(req).expect("execute compare");
        assert_eq!(outcome.data["identical"], json!(false));

        let redline = session
            .take_pending_compare_package()
            .expect("pending compare package");
        assert!(
            read_tracking_settings(&redline).track_revisions,
            "redline package must enable w:trackRevisions"
        );
        let bytes = redline.to_bytes().expect("redline bytes");
        let (reopened, _) =
            OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reopen redline");
        let doc_xml = serialize_ooxml_part(reopened.main_part()).expect("serialize main");
        assert!(!doc_xml.is_empty());

        dlg.revised_path = orig_path.to_string_lossy().into_owned();
        let same_req = dlg.build_command(cat).expect("identical compare command");
        let same_out = session
            .execute_command(same_req)
            .expect("execute identical");
        assert_eq!(same_out.data["identical"], json!(true));
        let _ = session.take_pending_compare_package();

        dlg.revised_path = outside_path.to_string_lossy().into_owned();
        let out_req = dlg.build_command(cat).expect("build command");
        let err = session
            .execute_command(out_req)
            .expect_err("out-of-root path must be refused");
        assert!(matches!(err, CommandError::SandboxViolation(_)));

        let mut bound = EditorSession::new_blank(SessionConfig {
            sandbox: PathSandbox::confined(vec![allowed.clone()], vec![allowed]),
            author: AuthorIdentity::new("Bob", None).expect("bob"),
            ..SessionConfig::default()
        })
        .expect("bound");
        let save_req = rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("file.saveAs").expect("id"),
            json!({ "path": orig_path.to_string_lossy() }),
        );
        bound.execute_command(save_req).expect("saveAs");
        let bound_dlg = CompareDialogState::from_session(&bound);
        assert!(!bound_dlg.original_path.is_empty());
        assert_eq!(bound_dlg.author, "Bob");
    }

    #[test]
    fn save_named_version_dialog_validates_label_bounds_and_executes() {
        let tmp = TempDirGuard::new("save-named");
        let vstore = Arc::new(
            VersionStore::new(VersionStoreConfig::with_versions_root(
                tmp.path().join("versions"),
            ))
            .expect("vstore"),
        );
        let mut session = EditorSession::new_blank(SessionConfig {
            version_store: Some(vstore),
            author: AuthorIdentity::new("Reviewer", None).expect("author"),
            ..SessionConfig::default()
        })
        .expect("session");
        let cat = catalog(Locale::En);

        let empty_dlg = SaveNamedVersionDialogState {
            label: "   ".to_owned(),
            validation_error: None,
        };
        assert!(empty_dlg.build_command(cat).is_err());

        let ctrl_dlg = SaveNamedVersionDialogState {
            label: "bad\nlabel".to_owned(),
            validation_error: None,
        };
        assert!(ctrl_dlg.build_command(cat).is_err());

        let too_long = SaveNamedVersionDialogState {
            label: "a".repeat(MAX_VERSION_LABEL_BYTES + 1),
            validation_error: None,
        };
        assert!(too_long.build_command(cat).is_err());

        let valid = SaveNamedVersionDialogState {
            label: "Milestone 1".to_owned(),
            validation_error: None,
        };
        let req = valid.build_command(cat).expect("valid saveNamed request");
        assert_eq!(req.command.as_str(), "version.saveNamed");
        let outcome = session.execute_command(req).expect("execute saveNamed");
        assert_eq!(outcome.data["version"]["kind"], "named");
        assert_eq!(outcome.data["version"]["pinned"], true);
        assert_eq!(outcome.data["version"]["label"], "Milestone 1");
    }

    #[test]
    fn compare_dialog_flags_and_blank_author_build_command_edges() {
        let cat = catalog(Locale::En);
        let dlg = CompareDialogState {
            original_path: "  orig.docx ".to_owned(),
            revised_path: " rev.docx ".to_owned(),
            author: "   ".to_owned(),
            compare_formatting: false,
            compare_tables: false,
            compare_headers_footers: false,
            compare_notes: false,
            validation_error: None,
            status_message: None,
        };
        let req = dlg.build_command(cat).expect("valid");
        assert!(req.params.get("author").is_none());
        assert_eq!(req.params["compareFormatting"], json!(false));
        assert_eq!(req.params["compareTables"], json!(false));
        assert_eq!(req.params["compareHeadersFooters"], json!(false));
        assert_eq!(req.params["compareNotes"], json!(false));
    }
}
