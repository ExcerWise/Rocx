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
mod tests {
    use std::path::{Path, PathBuf};

    use rocx_commands::{EditorSession, PathSandbox, SessionConfig};
    use rocx_contracts::CommandId;
    use rocx_i18n::Locale;
    use rocx_store::{TemplateUpdateOutcome, list_master_subdocs};
    use serde_json::json;

    use super::{
        MultiOpenPromptDialogState, create_master_document_from_files,
        dedup_paths_preserving_order, format_created_master_banner, format_opened_editors_banner,
        open_files_in_new_editors,
    };
    use crate::native_io::NativeIoError;
    use crate::profile::{ProfilePaths, ProfilePathsDesktopExt as _};
    use crate::state::DocumentWindowState;

    fn make_test_state(
        root: &Path,
        read_roots: Option<Vec<PathBuf>>,
    ) -> DocumentWindowState {
        let profile = ProfilePaths::from_root(root.join("profile"));
        let settings = profile.ensure_initialized().expect("init profile");
        let mut config = SessionConfig::default();
        if let Some(roots) = read_roots {
            config.sandbox = PathSandbox::confined(roots, Vec::new());
        }
        let session = EditorSession::new_blank(config).expect("blank session");
        DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        )
    }

    fn write_sample_docx(path: &Path, text: &str) -> Vec<u8> {
        let mut sess = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        sess.execute_command(rocx_commands::CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": text }),
        ))
        .unwrap();
        let bytes = sess.package().to_bytes().unwrap();
        std::fs::write(path, &bytes).unwrap();
        bytes
    }

    fn create_test_symlink(target: &Path, link: &Path) -> bool {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link).is_ok()
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_file(target, link).is_ok()
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (target, link);
            false
        }
    }

    #[test]
    fn dedup_paths_and_docx_filtering_preserve_order() {
        let p1 = PathBuf::from("ch1.docx");
        let p2 = PathBuf::from("notes.odt");
        let p3 = PathBuf::from("ch2.DOCX");
        let p4 = PathBuf::from("readme");
        let p5 = PathBuf::from("ch3.Docx");

        let st = MultiOpenPromptDialogState::from_paths(vec![
            p1.clone(),
            p2.clone(),
            p1.clone(),
            p3.clone(),
            p4.clone(),
            p2.clone(),
            p5.clone(),
        ]);

        assert_eq!(st.paths, vec![p1.clone(), p2, p3.clone(), p4, p5.clone()]);
        assert_eq!(st.selected_index, Some(0));
        assert_eq!(st.docx_paths(), vec![p1, p3, p5]);
        assert!(dedup_paths_preserving_order(Vec::new()).is_empty());
    }

    #[test]
    fn can_create_master_respects_bounds() {
        let empty = MultiOpenPromptDialogState::from_paths(vec![PathBuf::from("a.odt")]);
        assert!(!empty.can_create_master());

        let one = MultiOpenPromptDialogState::from_paths(vec![PathBuf::from("a.docx")]);
        assert!(one.can_create_master());

        let at_max = MultiOpenPromptDialogState::from_paths(
            (0..rocx_store::MAX_MASTER_SUBDOCS)
                .map(|i| PathBuf::from(format!("c{i}.docx")))
                .collect(),
        );
        assert!(at_max.can_create_master());

        let over_max = MultiOpenPromptDialogState::from_paths(
            (0..=rocx_store::MAX_MASTER_SUBDOCS)
                .map(|i| PathBuf::from(format!("c{i}.docx")))
                .collect(),
        );
        assert!(!over_max.can_create_master());
    }

    #[test]
    fn move_selected_up_and_down_updates_order_and_clears_error() {
        let a = PathBuf::from("a.docx");
        let b = PathBuf::from("b.docx");
        let c = PathBuf::from("c.docx");
        let mut st = MultiOpenPromptDialogState::from_paths(vec![a.clone(), b.clone(), c.clone()]);
        st.validation_error = Some("err".to_owned());

        // At index 0, moving up is a no-op and preserves error.
        st.move_selected_up();
        assert_eq!(st.selected_index, Some(0));
        assert_eq!(st.paths, vec![a.clone(), b.clone(), c.clone()]);

        // Move 0 -> 1 -> 2.
        st.move_selected_down();
        assert_eq!(st.selected_index, Some(1));
        assert_eq!(st.paths, vec![b.clone(), a.clone(), c.clone()]);
        assert!(st.validation_error.is_none());

        st.move_selected_down();
        assert_eq!(st.selected_index, Some(2));
        assert_eq!(st.paths, vec![b.clone(), c.clone(), a.clone()]);

        // At end, moving down is a no-op.
        st.move_selected_down();
        assert_eq!(st.selected_index, Some(2));
        assert_eq!(st.paths, vec![b.clone(), c.clone(), a.clone()]);

        // Move back up 2 -> 1.
        st.move_selected_up();
        assert_eq!(st.selected_index, Some(1));
        assert_eq!(st.paths, vec![b, a, c]);

        // None selection is a safe no-op.
        st.selected_index = None;
        st.move_selected_up();
        st.move_selected_down();
        assert_eq!(st.selected_index, None);
    }

    #[test]
    fn create_master_document_links_docx_in_order_without_modifying_originals() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir =
            std::env::temp_dir().join(format!("rocx_multi_open_master_{}_{nanos}", std::process::id()));
        let docs_dir = dir.join("docs");
        std::fs::create_dir_all(&docs_dir).unwrap();

        let ch1 = docs_dir.join("01_Intro.docx");
        let ch2 = docs_dir.join("02_Body.docx");
        let ch3 = docs_dir.join("03_Outro.docx");
        let skipped = docs_dir.join("notes.odt");
        let b1 = write_sample_docx(&ch1, "Chapter 1");
        let b2 = write_sample_docx(&ch2, "Chapter 2");
        let b3 = write_sample_docx(&ch3, "Chapter 3");
        std::fs::write(&skipped, b"dummy odt").unwrap();

        let mut state = make_test_state(&dir, Some(vec![docs_dir.clone()]));
        state
            .session
            .execute_command(rocx_commands::CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Previous active doc" }),
            ))
            .unwrap();

        let (inserted, master_state) = create_master_document_from_files(
            &mut state,
            &[ch1.clone(), skipped, ch2.clone(), ch3.clone()],
        )
        .expect("master created");

        assert_eq!(inserted, 3);
        assert_eq!(master_state.subdocs.len(), 3);
        let listed = list_master_subdocs(state.session.package());
        assert_eq!(listed.len(), 3);
        assert!(listed[0].target_path.ends_with("01_Intro.docx"));
        assert!(listed[1].target_path.ends_with("02_Body.docx"));
        assert!(listed[2].target_path.ends_with("03_Outro.docx"));
        assert!(state.session.lifecycle().source_path.is_none());

        // Originals on disk remain byte-for-byte identical.
        assert_eq!(std::fs::read(&ch1).unwrap(), b1);
        assert_eq!(std::fs::read(&ch2).unwrap(), b2);
        assert_eq!(std::fs::read(&ch3).unwrap(), b3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_master_document_rejects_invalid_inputs_without_clobbering_active_doc() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir()
            .join(format!("rocx_multi_open_reject_{}_{nanos}", std::process::id()));
        let allowed_dir = dir.join("allowed");
        let outside_dir = dir.join("outside");
        std::fs::create_dir_all(&allowed_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        let valid = allowed_dir.join("valid.docx");
        let outside = outside_dir.join("secret.docx");
        write_sample_docx(&valid, "Allowed");
        write_sample_docx(&outside, "Outside");

        let mut state = make_test_state(&dir, Some(vec![allowed_dir.clone()]));
        state
            .session
            .execute_command(rocx_commands::CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Keep me intact" }),
            ))
            .unwrap();
        let before_bytes = state.session.package().to_bytes().unwrap();
        assert!(state.is_dirty());

        // 1. Empty / non-.docx only.
        assert!(create_master_document_from_files(&mut state, &[]).is_err());
        assert!(
            create_master_document_from_files(&mut state, &[allowed_dir.join("notes.md")]).is_err()
        );
        assert_eq!(state.session.package().to_bytes().unwrap(), before_bytes);
        assert!(state.is_dirty());
        assert!(list_master_subdocs(state.session.package()).is_empty());

        // 2. > MAX_MASTER_SUBDOCS (65 .docx paths).
        let too_many: Vec<PathBuf> = (0..=rocx_store::MAX_MASTER_SUBDOCS)
            .map(|i| allowed_dir.join(format!("p{i}.docx")))
            .collect();
        assert!(create_master_document_from_files(&mut state, &too_many).is_err());
        assert_eq!(state.session.package().to_bytes().unwrap(), before_bytes);
        assert!(state.is_dirty());

        // 3. Outside-sandbox .docx path fails pre-validation without replacing active doc.
        assert!(create_master_document_from_files(&mut state, &[valid.clone(), outside]).is_err());
        assert_eq!(state.session.package().to_bytes().unwrap(), before_bytes);
        assert!(state.is_dirty());
        assert!(list_master_subdocs(state.session.package()).is_empty());

        // 4. Symlink .docx path rejected before replacing active doc (when OS allows creation).
        let link = allowed_dir.join("link.docx");
        if create_test_symlink(&valid, &link) {
            assert!(create_master_document_from_files(&mut state, &[valid, link]).is_err());
            assert_eq!(state.session.package().to_bytes().unwrap(), before_bytes);
            assert!(state.is_dirty());
            assert!(list_master_subdocs(state.session.package()).is_empty());
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_files_in_new_editors_inherits_sandbox_and_skips_bad_paths() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir =
            std::env::temp_dir().join(format!("rocx_multi_open_sdi_{}_{nanos}", std::process::id()));
        let allowed_dir = dir.join("allowed");
        let outside_dir = dir.join("outside");
        std::fs::create_dir_all(&allowed_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        let f1 = allowed_dir.join("one.docx");
        let f2 = allowed_dir.join("two.md");
        let f3 = allowed_dir.join("three.docx");
        let outside = outside_dir.join("blocked.docx");
        write_sample_docx(&f1, "One");
        std::fs::write(&f2, b"# Two").unwrap();
        write_sample_docx(&f3, "Three");
        write_sample_docx(&outside, "Blocked");

        let state = make_test_state(&dir, Some(vec![allowed_dir.clone()]));
        let link = allowed_dir.join("link.docx");
        let has_symlink = create_test_symlink(&f1, &link);

        let mut input = vec![f1.clone(), outside, f2.clone()];
        if has_symlink {
            input.push(link);
        }
        input.push(f3.clone());

        let mut spawned = Vec::new();
        let (opened, errors) = open_files_in_new_editors(&state, &input, |spec| {
            spawned.push(spec.clone());
            if spec
                .open_path
                .as_ref()
                .is_some_and(|p| p.ends_with("two.md"))
            {
                return Err(NativeIoError::SpawnFailed("mock failure".to_owned()));
            }
            Ok(spawned.len() as u32)
        });

        // f1 and f3 succeed; outside (+ optional symlink) rejected pre-spawn; f2 failed spawn.
        assert_eq!(opened, 2);
        assert_eq!(errors.len(), if has_symlink { 3 } else { 2 });
        assert_eq!(spawned.len(), 3);
        for spec in &spawned {
            assert!(spec.confined);
            assert_eq!(spec.profile_dir, state.profile.root());
            assert_eq!(spec.locale, Some(state.session.locale()));
            assert_eq!(spec.chrome_mode, Some(state.chrome.chrome_mode));
            assert_eq!(spec.read_roots, state.session.sandbox().read_roots());
            assert!(spec.open_path.is_some());
        }

        let created_banner = format_created_master_banner(Locale::En, 3);
        assert!(created_banner.contains('3'));
        assert!(!created_banner.starts_with("??"));

        let ok_banner = format_opened_editors_banner(Locale::En, 2, &[]);
        assert!(ok_banner.contains('2'));
        let partial_banner = format_opened_editors_banner(Locale::En, 2, &["bad".to_owned()]);
        assert!(partial_banner.contains('2') && partial_banner.contains("bad"));
        let all_err_banner = format_opened_editors_banner(Locale::En, 0, &["only err".to_owned()]);
        assert_eq!(all_err_banner, "only err");

        let all_err_banner = format_opened_editors_banner(Locale::En, 0, &["only err".to_owned()]);
        assert_eq!(all_err_banner, "only err");

        let mut copy_spawned = Vec::new();
        let (copy_opened, copy_errors) =
            super::open_files_as_copy_in_new_editors(&state, &input, |spec| {
                copy_spawned.push(spec.clone());
                Ok(copy_spawned.len() as u32)
            });
        assert_eq!(copy_opened, 3);
        assert_eq!(copy_errors.len(), if has_symlink { 2 } else { 1 });
        for spec in &copy_spawned {
            assert_eq!(spec.open_path, None);
            assert!(spec.open_as_copy.is_some());
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
