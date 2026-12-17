#![forbid(unsafe_code)]

//! Multi-file open prompt: create a new Master Document or open each file in a new editor window.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, div, px, relative,
};
use rocx_i18n::{Catalog, Locale, catalog};

use crate::native_io::{NativeIoError, SdiLaunchSpec, execute_new_blank_document, sdi_spec_from_state};
use crate::state::DocumentWindowState;
use crate::ui::AppWorkspaceView;
use crate::ui::slot_widgets::lucide_15_icon;

use super::formatting_dialogs::{MasterDocumentDialogState, insert_picked_master_subdocs_batch};
use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, close_active_modal, error_banner, fmt_key, info_banner,
};

pub(super) const MULTI_OPEN_PROMPT_WIDTH_PX: f32 = 540.0;
pub(super) const MULTI_OPEN_PROMPT_HEIGHT_PX: f32 = 440.0;

/// Deduplicates `paths` while preserving the user's original selection order.
#[must_use]
pub(crate) fn dedup_paths_preserving_order(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = HashSet::with_capacity(paths.len());
    let mut out = Vec::with_capacity(paths.len());
    for path in paths {
        if seen.insert(path.clone()) {
            out.push(path);
        }
    }
    out
}

fn is_docx_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("docx"))
}

fn file_display_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

fn format_file_badge(path: &Path) -> String {
    if is_docx_path(path) {
        return ".docx".to_owned();
    }
    path.extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| !ext.is_empty())
        .map_or_else(|| "non-.docx".to_owned(), |ext| format!(".{ext}"))
}

/// Modal state backing [`crate::state::ActiveDialog::MultiOpenPrompt`].
#[derive(Debug, Clone, Default)]
pub struct MultiOpenPromptDialogState {
    pub paths: Vec<PathBuf>,
    pub selected_index: Option<usize>,
    pub validation_error: Option<String>,
}

impl MultiOpenPromptDialogState {
    /// Initializes prompt state from a user selection, deduplicating while preserving order.
    #[must_use]
    pub fn from_paths(paths: Vec<PathBuf>) -> Self {
        let paths = dedup_paths_preserving_order(paths);
        let selected_index = (!paths.is_empty()).then_some(0);
        Self {
            paths,
            selected_index,
            validation_error: None,
        }
    }

    /// Returns all selected `.docx` paths (case-insensitive) in current display order.
    #[must_use]
    pub fn docx_paths(&self) -> Vec<PathBuf> {
        self.paths
            .iter()
            .filter(|path| is_docx_path(path))
            .cloned()
            .collect()
    }

    /// Returns `true` when at least one and at most `MAX_MASTER_SUBDOCS` `.docx` files are selected.
    #[must_use]
    pub fn can_create_master(&self) -> bool {
        let count = self.paths.iter().filter(|path| is_docx_path(path)).count();
        count > 0 && count <= rocx_store::MAX_MASTER_SUBDOCS
    }

    /// Moves the currently selected file one slot earlier, keeping it selected and clearing errors.
    pub fn move_selected_up(&mut self) {
        let Some(idx) = self.selected_index else {
            return;
        };
        if idx > 0 && idx < self.paths.len() {
            self.paths.swap(idx, idx - 1);
            self.selected_index = Some(idx - 1);
            self.validation_error = None;
        }
    }

    /// Moves the currently selected file one slot later, keeping it selected and clearing errors.
    pub fn move_selected_down(&mut self) {
        let Some(idx) = self.selected_index else {
            return;
        };
        if idx + 1 < self.paths.len() {
            self.paths.swap(idx, idx + 1);
            self.selected_index = Some(idx + 1);
            self.validation_error = None;
        }
    }
}

fn validate_readable_non_symlink_path(
    state: &DocumentWindowState,
    path: &Path,
) -> Result<PathBuf, String> {
    if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        let cat = catalog(state.session.locale());
        return Err(format!(
            "{}: {}",
            path.display(),
            cat.translate("canvas.dropReasonSymlink")
        ));
    }
    state
        .session
        .sandbox()
        .resolve_read_path(path)
        .map_err(|err| format!("{}: {err}", path.display()))
}

/// Validates selected `.docx` paths, replaces the active session with a new blank document,
/// and links every validated `.docx` file as a subdocument in order.
pub(crate) fn create_master_document_from_files(
    state: &mut DocumentWindowState,
    paths: &[PathBuf],
) -> Result<(usize, MasterDocumentDialogState), String> {
    let cat = catalog(state.session.locale());
    let docx_paths: Vec<&PathBuf> = paths.iter().filter(|path| is_docx_path(path)).collect();
    if docx_paths.is_empty() {
        return Err(cat.translate("dialogs.multiOpenPrompt.noDocxError"));
    }
    if docx_paths.len() > rocx_store::MAX_MASTER_SUBDOCS {
        let max_str = rocx_store::MAX_MASTER_SUBDOCS.to_string();
        return Err(fmt_key(
            cat,
            "dialogs.convertMaster.errorMaxSubdocs",
            &[("max", &max_str)],
        ));
    }

    // Validate every path before replacing the active document so failures never clobber it.
    let mut validated_docx_paths = Vec::with_capacity(docx_paths.len());
    for path in docx_paths {
        validated_docx_paths.push(validate_readable_non_symlink_path(state, path)?);
    }

    execute_new_blank_document(state).map_err(|err| err.to_string())?;
    let mut master_state = MasterDocumentDialogState::from_session(&state.session);
    let inserted = insert_picked_master_subdocs_batch(
        &mut state.session,
        &mut master_state,
        &validated_docx_paths,
    );
    if inserted == 0 {
        return Err(master_state
            .validation_error
            .unwrap_or_else(|| "failed to insert subdocuments".to_owned()));
    }
    Ok((inserted, master_state))
}

/// Launches each non-symlink, sandbox-valid path in its own SDI editor window, continuing past
/// per-file validation or spawn failures and returning `(opened_count, error_messages)`.
pub(crate) fn open_files_in_new_editors(
    state: &DocumentWindowState,
    paths: &[PathBuf],
    spawn: impl FnMut(&SdiLaunchSpec) -> Result<u32, NativeIoError>,
) -> (usize, Vec<String>) {
    spawn_files_in_new_editors(state, paths, false, spawn)
}

/// Launches each non-symlink, sandbox-valid path as an untitled copy (`--open-as-copy`) in its own SDI editor window.
pub(crate) fn open_files_as_copy_in_new_editors(
    state: &DocumentWindowState,
    paths: &[PathBuf],
    spawn: impl FnMut(&SdiLaunchSpec) -> Result<u32, NativeIoError>,
) -> (usize, Vec<String>) {
    spawn_files_in_new_editors(state, paths, true, spawn)
}

fn spawn_files_in_new_editors(
    state: &DocumentWindowState,
    paths: &[PathBuf],
    as_copy: bool,
    mut spawn: impl FnMut(&SdiLaunchSpec) -> Result<u32, NativeIoError>,
) -> (usize, Vec<String>) {
    let base_spec = sdi_spec_from_state(state);
    let mut opened = 0usize;
    let mut errors = Vec::new();
    for path in paths {
        let resolved = match validate_readable_non_symlink_path(state, path) {
            Ok(resolved) => resolved,
            Err(err) => {
                errors.push(err);
                continue;
            }
        };
        let mut spec = base_spec.clone();
        if as_copy {
            spec.open_as_copy = Some(resolved);
        } else {
            spec.open_path = Some(resolved);
        }
        match spawn(&spec) {
            Ok(_) => opened += 1,
            Err(err) => errors.push(format!("{}: {err}", path.display())),
        }
    }
    (opened, errors)
}

/// Formats the localized status banner after creating a Master Document from selected files.
#[must_use]
pub(crate) fn format_created_master_banner(locale: Locale, count: usize) -> String {
    let cat = catalog(locale);
    let count_str = count.to_string();
    fmt_key(
        cat,
        "dialogs.multiOpenPrompt.createdMasterBanner",
        &[("count", &count_str)],
    )
}

/// Formats the localized status banner (or error summary) after opening files in new editor windows.
#[must_use]
pub(crate) fn format_opened_editors_banner(
    locale: Locale,
    opened: usize,
    errors: &[String],
) -> String {
    if !errors.is_empty() && opened == 0 {
        return errors.join("; ");
    }
    let cat = catalog(locale);
    let count_str = opened.to_string();
    let base = fmt_key(
        cat,
        "dialogs.multiOpenPrompt.openedEditorsBanner",
        &[("count", &count_str)],
    );
    if errors.is_empty() {
        base
    } else {
        format!("{base} ({})", errors.join("; "))
    }
}

fn render_file_list(
    st: &MultiOpenPromptDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    show_badges: bool,
    cx: &App,
) -> AnyElement {
    let mut list = v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1()
        .p_2();

    for (idx, path) in st.paths.iter().enumerate() {
        let selected = st.selected_index == Some(idx);
        let is_docx = is_docx_path(path);
        let label = format!("{}. {}", idx + 1, file_display_name(path));
        let badge = format_file_badge(path);
        let w_row = weak.clone();

        list = list.child(
            h_flex()
                .id(("multi-open-file-row", idx))
                .flex_row_dir(cx)
                .w_full()
                .min_h(px(28.0))
                .items_center()
                .gap_2()
                .px_2p5()
                .py_1()
                .rounded_sm()
                .cursor_pointer()
                .text_xs()
                .line_height(relative(1.4))
                .when(selected, |el| {
                    el.bg(cx.theme().accent)
                        .text_color(cx.theme().accent_foreground)
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!selected, |el| el.text_color(cx.theme().foreground))
                .on_click(move |_, _, app| {
                    let _ = w_row.update(app, |view, cx| {
                        view.dialog_host.multi_open_prompt.selected_index = Some(idx);
                        view.dialog_host.multi_open_prompt.validation_error = None;
                        cx.notify();
                    });
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .line_height(relative(1.4))
                        .child(label),
                )
                .when(show_badges, |el| {
                    let badge_bg = if selected {
                        cx.theme().accent_foreground.opacity(0.18)
                    } else if is_docx {
                        cx.theme().secondary
                    } else {
                        cx.theme().warning.opacity(0.18)
                    };
                    let badge_fg = if selected {
                        cx.theme().accent_foreground
                    } else if is_docx {
                        cx.theme().muted_foreground
                    } else {
                        cx.theme().warning
                    };
                    el.child(
                        div()
                            .flex_shrink_0()
                            .px_1p5()
                            .py_0p5()
                            .rounded_sm()
                            .bg(badge_bg)
                            .text_xs()
                            .line_height(relative(1.3))
                            .text_color(badge_fg)
                            .child(badge),
                    )
                }),
        );
    }

    // Outer-bordered wrapper stays stationary while only the inner list scrolls.
    div()
        .w_full()
        .flex_1()
        .min_h(px(96.0))
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .overflow_hidden()
        .child(list)
        .into_any_element()
}

/// Builds the [`crate::state::ActiveDialog::MultiOpenPrompt`] dialog body and footer.
pub(crate) fn build_multi_open_prompt_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.multi_open_prompt;
    let total = st.paths.len();
    let docx_count = st.docx_paths().len();
    let total_str = total.to_string();
    let docx_str = docx_count.to_string();
    let show_badges = docx_count > 0 && docx_count < total;

    let mut body = Vec::new();
    body.push(
        div()
            .w_full()
            .text_sm()
            .line_height(relative(1.45))
            .text_color(cx.theme().foreground)
            .child(fmt_key(
                cat,
                "dialogs.multiOpenPrompt.message",
                &[("count", &total_str)],
            ))
            .into_any_element(),
    );

    body.extend(info_banner(
        Some(&cat.translate("dialogs.multiOpenPrompt.nonDestructiveNote")),
        cx,
    ));

    let can_move_up = st
        .selected_index
        .is_some_and(|idx| idx > 0 && idx < st.paths.len());
    let can_move_down = st
        .selected_index
        .is_some_and(|idx| idx + 1 < st.paths.len());
    let w_up = weak.clone();
    let w_down = weak.clone();

    body.push(
        h_flex()
            .flex_row_dir(cx)
            .w_full()
            .items_center()
            .justify_between()
            .gap_2()
            .child(
                div()
                    .text_xs()
                    .line_height(relative(1.4))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(cx.theme().foreground)
                    .child(fmt_key(
                        cat,
                        "dialogs.multiOpenPrompt.fileCount",
                        &[("count", &total_str)],
                    )),
            )
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_1p5()
                    .child(
                        Button::new("multi-open-move-up")
                            .outline()
                            .small()
                            .disabled(!can_move_up)
                            .icon(lucide_15_icon(IconName::ArrowUp))
                            .label(cat.translate("dialogs.multiOpenPrompt.moveUp"))
                            .on_click(move |_, _, app| {
                                let _ = w_up.update(app, |view, cx| {
                                    view.dialog_host.multi_open_prompt.move_selected_up();
                                    cx.notify();
                                });
                            }),
                    )
                    .child(
                        Button::new("multi-open-move-down")
                            .outline()
                            .small()
                            .disabled(!can_move_down)
                            .icon(lucide_15_icon(IconName::ArrowDown))
                            .label(cat.translate("dialogs.multiOpenPrompt.moveDown"))
                            .on_click(move |_, _, app| {
                                let _ = w_down.update(app, |view, cx| {
                                    view.dialog_host.multi_open_prompt.move_selected_down();
                                    cx.notify();
                                });
                            }),
                    ),
            )
            .into_any_element(),
    );

    body.push(render_file_list(st, &weak, show_badges, cx));

    if show_badges {
        body.extend(info_banner(
            Some(&fmt_key(
                cat,
                "dialogs.multiOpenPrompt.docxOnlyNote",
                &[("docxCount", &docx_str), ("totalCount", &total_str)],
            )),
            cx,
        ));
    }

    if docx_count == 0 {
        body.extend(error_banner(
            Some(&cat.translate("dialogs.multiOpenPrompt.noDocxError")),
            cx,
        ));
    } else if docx_count > rocx_store::MAX_MASTER_SUBDOCS {
        let max_str = rocx_store::MAX_MASTER_SUBDOCS.to_string();
        body.extend(error_banner(
            Some(&fmt_key(
                cat,
                "dialogs.convertMaster.errorMaxSubdocs",
                &[("max", &max_str)],
            )),
            cx,
        ));
    }

    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let w_cancel = weak.clone();
    let w_editors = weak.clone();
    let w_master = weak;

    let footer = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .justify_end()
        .gap_2()
        .child(
            Button::new("multi-open-cancel")
                .small()
                .outline()
                .label(cat.translate("common.cancel"))
                .on_click(move |_, window, app| {
                    let _ = w_cancel.update(app, |view, cx| {
                        close_active_modal(view, window, cx);
                    });
                }),
        )
        .child(
            Button::new("multi-open-editors")
                .small()
                .outline()
                .disabled(st.paths.is_empty())
                .icon(lucide_15_icon(IconName::FolderOpen))
                .label(cat.translate("dialogs.multiOpenPrompt.openAllEditorsButton"))
                .on_click(move |_, window, app| {
                    let _ = w_editors.update(app, |view, cx| {
                        view.confirm_multi_open_in_new_editors(window, cx);
                    });
                }),
        )
        .child(
            Button::new("multi-open-create-master")
                .small()
                .primary()
                .disabled(!st.can_create_master())
                .icon(lucide_15_icon(IconName::BookOpenText))
                .label(cat.translate("dialogs.multiOpenPrompt.createMasterButton"))
                .on_click(move |_, window, app| {
                    let _ = w_master.update(app, |view, cx| {
                        view.confirm_multi_open_create_master(window, cx);
                    });
                }),
        )
        .into_any_element();

    (body, footer)
}

#[cfg(test)]
mod tests;
