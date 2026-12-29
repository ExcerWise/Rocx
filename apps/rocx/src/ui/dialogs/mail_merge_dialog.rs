#![forbid(unsafe_code)]

//! Offline Mail Merge Wizard modal dialog (`ActiveDialog::MailMerge`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarAxis, ScrollbarMode};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, UniformListScrollHandle, WeakEntity, Window, div, px, uniform_list,
};
use rocx_commands::{CommandRequest, EditorSession};
use rocx_contracts::CommandId;
use rocx_i18n::Catalog;
use rocx_store::MailMergeMainDocType;
use serde_json::{Value, json};

use crate::native_io::FileDialogKind;
use crate::ui::AppWorkspaceView;
use crate::ui::slot_widgets::lucide_15_icon;

use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, close_active_modal, error_banner, fmt_key, form_row, info_banner,
    input_control_full_width, input_control_full_width_disabled, option_pill,
    render_dropdown_index_selector, scrollable_dialog_body, section_heading,
};

/// Default window width (in logical pixels) for [`ActiveDialog::MailMerge`].
pub(super) const MAIL_MERGE_DIALOG_WIDTH_PX: f32 = 760.0;
/// Default window height (in logical pixels) for [`ActiveDialog::MailMerge`].
pub(super) const MAIL_MERGE_DIALOG_HEIGHT_PX: f32 = 650.0;
/// Fixed viewport height of the scrollable preview field list.
pub(super) const MAIL_MERGE_LIST_BOX_HEIGHT_PX: f32 = 160.0;
/// Minimum height for single-line text labels so ascenders and descenders never clip.
pub(super) const MAIL_MERGE_LABEL_MIN_HEIGHT_PX: f32 = 22.0;
/// Fixed row height inside the virtualized preview table.
pub(super) const MAIL_MERGE_ROW_HEIGHT_PX: f32 = 34.0;

const DOC_TYPES: &[(&str, &str)] = &[
    ("formLetters", "Form Letters"),
    ("mailingLabels", "Mailing Labels"),
    ("envelopes", "Envelopes"),
    ("email", "E-mail"),
    ("catalog", "Catalog"),
];

const OUTPUT_MODE_IDS: &[&str] = &["singleDocx", "separateDocx", "singlePdf", "separatePdf"];

/// Live state backing [`ActiveDialog::MailMerge`].
#[derive(Clone)]
pub struct MailMergeDialogState {
    pub doc_type_idx: usize,
    pub source_mode_idx: usize,
    pub source_path: String,
    pub sheets: Vec<String>,
    pub active_sheet: Option<String>,
    pub odbc_conn: String,
    pub odbc_query: String,
    pub odbc_enabled: bool,
    pub odbc_blocked_by_policy: bool,
    pub columns: Vec<String>,
    pub selected_column: usize,
    pub row_count: usize,
    pub preview_index: Option<usize>,
    pub preview_skipped: bool,
    pub active_pairs: Arc<[(String, String)]>,
    pub output_mode_idx: usize,
    pub output_path: String,
    pub status_message: Option<String>,
    pub error_message: Option<String>,
    pub scroll_handle: UniformListScrollHandle,
}

impl Default for MailMergeDialogState {
    fn default() -> Self {
        Self {
            doc_type_idx: 0,
            source_mode_idx: 0,
            source_path: String::new(),
            sheets: Vec::new(),
            active_sheet: None,
            odbc_conn: String::new(),
            odbc_query: String::new(),
            odbc_enabled: false,
            odbc_blocked_by_policy: false,
            columns: Vec::new(),
            selected_column: 0,
            row_count: 0,
            preview_index: None,
            preview_skipped: false,
            active_pairs: Arc::from([]),
            output_mode_idx: 0,
            output_path: default_output_path_for_mode(0),
            status_message: None,
            error_message: None,
            scroll_handle: UniformListScrollHandle::default(),
        }
    }
}

fn default_output_leaf_for_mode_id(mode_id: &str) -> &'static str {
    match mode_id {
        "singlePdf" => "merged.pdf",
        "separateDocx" => "separate_docx",
        "separatePdf" => "separate_pdf",
        _ => "merged.docx",
    }
}

fn default_output_base_dir() -> PathBuf {
    std::env::temp_dir().join("rocx-mail-merge")
}

fn default_output_path_for_mode_id(mode_id: &str) -> String {
    default_output_base_dir()
        .join(default_output_leaf_for_mode_id(mode_id))
        .to_string_lossy()
        .into_owned()
}

fn default_output_path_for_mode(mode_idx: usize) -> String {
    let mode_id = OUTPUT_MODE_IDS
        .get(mode_idx)
        .copied()
        .unwrap_or("singleDocx");
    default_output_path_for_mode_id(mode_id)
}

/// Computes the next output path after picking a folder in the native folder dialog.
#[must_use]
pub(crate) fn apply_picked_output_folder(
    current_path: &str,
    mode_id: &str,
    picked_dir: &Path,
) -> String {
    let expected_ext = match mode_id {
        "separateDocx" | "separatePdf" => return picked_dir.to_string_lossy().into_owned(),
        "singlePdf" => "pdf",
        _ => "docx",
    };
    let fallback_name = default_output_leaf_for_mode_id(mode_id);
    let trimmed = current_path.trim();
    let preserved_name = (!trimmed.is_empty())
        .then(|| Path::new(trimmed))
        .filter(|p| {
            p.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case(expected_ext))
        })
        .and_then(|p| p.file_name());
    match preserved_name {
        Some(name) => picked_dir.join(name).to_string_lossy().into_owned(),
        None => picked_dir
            .join(fallback_name)
            .to_string_lossy()
            .into_owned(),
    }
}

/// Updates the output path when switching output mode while preserving the chosen directory.
#[must_use]
pub(crate) fn switch_output_mode_path(current_path: &str, new_mode_id: &str) -> String {
    let leaf = default_output_leaf_for_mode_id(new_mode_id);
    let trimmed = current_path.trim();
    if trimmed.is_empty() {
        return default_output_path_for_mode_id(new_mode_id);
    }
    let path = Path::new(trimmed);
    let is_output_file = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("docx") || ext.eq_ignore_ascii_case("pdf"));
    let is_mode_subfolder = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| matches!(name, "separate_docx" | "separate_pdf"));
    let base_dir = if is_output_file || is_mode_subfolder {
        match path.parent() {
            Some(parent) => parent,
            None => return leaf.to_owned(),
        }
    } else {
        path
    };
    base_dir.join(leaf).to_string_lossy().into_owned()
}

fn doc_type_index(dt: &MailMergeMainDocType) -> usize {
    let wml = dt.as_wml();
    DOC_TYPES.iter().position(|(id, _)| *id == wml).unwrap_or(0)
}

impl MailMergeDialogState {
    /// Refreshes dialog fields from `session` via `mailMerge.getState`.
    pub fn sync_from_session(&mut self, session: &mut EditorSession) {
        let Ok(cmd_id) = CommandId::new("mailMerge.getState") else {
            return;
        };
        let Ok(outcome) = session.execute_command(CommandRequest::new(cmd_id, json!({}))) else {
            return;
        };
        self.apply_state_json(&outcome.data);
    }

    /// Updates dialog fields from the JSON payload returned by `mailMerge.*` commands.
    pub fn apply_state_json(&mut self, data: &Value) {
        if let Some(wml_type) = data
            .get("settings")
            .and_then(|s| s.get("mainDocumentType"))
            .and_then(Value::as_str)
        {
            self.doc_type_idx = doc_type_index(&MailMergeMainDocType::from_wml(wml_type));
        }
        self.source_path = data
            .get("sourcePath")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        self.row_count = data.get("rowCount").and_then(Value::as_u64).unwrap_or(0) as usize;
        self.columns = data
            .get("columns")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        if self.selected_column >= self.columns.len() {
            self.selected_column = 0;
        }
        self.preview_index = data
            .get("previewRecordIndex")
            .and_then(Value::as_u64)
            .map(|v| v as usize);
        self.preview_skipped = data
            .get("previewSkipped")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let pairs: Vec<(String, String)> = data
            .get("preview")
            .and_then(|p| p.get("activeRow"))
            .and_then(Value::as_object)
            .map(|obj| {
                self.columns
                    .iter()
                    .map(|c| {
                        let val = obj.get(c).and_then(Value::as_str).unwrap_or("").to_owned();
                        (c.clone(), val)
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.active_pairs = Arc::from(pairs);
        if let Some(enabled) = data.get("odbcEnabled").and_then(Value::as_bool) {
            self.odbc_enabled = enabled;
        }
        if let Some(blocked) = data.get("odbcBlockedByPolicy").and_then(Value::as_bool) {
            self.odbc_blocked_by_policy = blocked;
        }
        if let Some(arr) = data.get("sheets").and_then(Value::as_array) {
            self.sheets = arr
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            self.active_sheet = data
                .get("activeSheet")
                .and_then(Value::as_str)
                .map(str::to_owned)
                .or_else(|| self.sheets.first().cloned());
        } else if data.get("hasDataset").and_then(Value::as_bool) == Some(false) {
            self.sheets.clear();
            self.active_sheet = None;
        }
    }

    /// Returns the active column name selected for `MERGEFIELD` insertion, if any.
    #[must_use]
    pub fn selected_column_name(&self) -> Option<&str> {
        self.columns.get(self.selected_column).map(String::as_str)
    }

    /// Returns the selected output mode string (`singleDocx`, `separateDocx`, `singlePdf`, `separatePdf`).
    #[must_use]
    pub fn output_mode_str(&self) -> &'static str {
        OUTPUT_MODE_IDS
            .get(self.output_mode_idx)
            .copied()
            .unwrap_or("singleDocx")
    }
}

/// Applies a natively picked CSV/JSON dataset file path to the active session.
pub(crate) fn apply_picked_data_source_file(
    view: &mut AppWorkspaceView,
    path: PathBuf,
    _window: &mut Window,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    let Ok(cmd_id) = CommandId::new("mailMerge.loadDataSource") else {
        return;
    };
    match view.state.session.execute_command(CommandRequest::new(
        cmd_id,
        json!({ "path": path.to_string_lossy() }),
    )) {
        Ok(outcome) => {
            view.dialog_host.mail_merge.apply_state_json(&outcome.data);
            if outcome.data.get("sheets").is_none() {
                view.dialog_host.mail_merge.sheets.clear();
                view.dialog_host.mail_merge.active_sheet = None;
            }
            view.dialog_host.mail_merge.error_message = None;
            view.dialog_host.mail_merge.status_message = None;
            view.invalidate_document_caches();
            cx.notify();
        }
        Err(err) => {
            view.dialog_host.mail_merge.error_message = Some(err.to_string());
            cx.notify();
        }
    }
}

fn dispatch_mail_merge_cmd(
    view: &mut AppWorkspaceView,
    cmd_name: &'static str,
    params: Value,
    sync_state: bool,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    let Ok(cmd_id) = CommandId::new(cmd_name) else {
        return;
    };
    match view
        .state
        .session
        .execute_command(CommandRequest::new(cmd_id, params))
    {
        Ok(outcome) => {
            if sync_state {
                view.dialog_host.mail_merge.apply_state_json(&outcome.data);
            }
            view.dialog_host.mail_merge.error_message = None;
            view.invalidate_document_caches();
            cx.notify();
        }
        Err(err) => {
            view.dialog_host.mail_merge.error_message = Some(err.to_string());
            cx.notify();
        }
    }
}

fn label_with_ascenders(text: String, cx: &App) -> AnyElement {
    div()
        .min_h(px(MAIL_MERGE_LABEL_MIN_HEIGHT_PX))
        .line_height(px(20.0))
        .text_xs()
        .text_color(cx.theme().foreground)
        .flex()
        .items_center()
        .child(text)
        .into_any_element()
}

fn render_preview_row(idx: usize, col_name: &str, value: &str, cx: &App) -> AnyElement {
    h_flex()
        .id(SharedString::from(format!("mm-prev-row-{idx}")))
        .w_full()
        .h(px(MAIL_MERGE_ROW_HEIGHT_PX))
        .px_2()
        .items_center()
        .gap_3()
        .border_b_1()
        .border_color(cx.theme().border.opacity(0.4))
        .child(
            div()
                .w(px(180.0))
                .min_h(px(MAIL_MERGE_LABEL_MIN_HEIGHT_PX))
                .line_height(px(20.0))
                .truncate()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().muted_foreground)
                .child(col_name.to_owned()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .min_h(px(MAIL_MERGE_LABEL_MIN_HEIGHT_PX))
                .line_height(px(20.0))
                .truncate()
                .text_xs()
                .text_color(cx.theme().foreground)
                .child(value.to_owned()),
        )
        .into_any_element()
}

fn build_data_section(
    ws: &AppWorkspaceView,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let st = &ws.dialog_host.mail_merge;
    let doc_labels: Vec<String> = DOC_TYPES.iter().map(|(_, lbl)| (*lbl).to_owned()).collect();
    let w_doc = weak.clone();
    let doc_picker = render_dropdown_index_selector(
        "mm-doc-type",
        &doc_labels,
        Some(st.doc_type_idx),
        180.0,
        move |idx, _, app| {
            let Some((wml_id, _)) = DOC_TYPES.get(idx) else {
                return;
            };
            let _ = w_doc.update(app, |view, cx| {
                view.dialog_host.mail_merge.doc_type_idx = idx;
                dispatch_mail_merge_cmd(
                    view,
                    "mailMerge.setSettings",
                    json!({ "mainDocumentType": *wml_id }),
                    true,
                    cx,
                );
            });
        },
        cx,
    );

    let w_mode_file = weak.clone();
    let w_mode_odbc = weak.clone();
    let source_mode_row = form_row(
        cat.translate("dialogs.mailMerge.sourceMode"),
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_2()
            .child(
                option_pill(
                    "mm-source-mode-file",
                    cat.translate("dialogs.mailMerge.sourceFile"),
                    st.source_mode_idx == 0,
                    cx,
                )
                .on_click(move |_, _, app| {
                    let _ = w_mode_file.update(app, |view, cx| {
                        view.dialog_host.mail_merge.source_mode_idx = 0;
                        view.dialog_host.mail_merge.error_message = None;
                        cx.notify();
                    });
                }),
            )
            .child(
                option_pill(
                    "mm-source-mode-odbc",
                    cat.translate("dialogs.mailMerge.sourceOdbc"),
                    st.source_mode_idx == 1,
                    cx,
                )
                .on_click(move |_, _, app| {
                    let _ = w_mode_odbc.update(app, |view, cx| {
                        view.dialog_host.mail_merge.source_mode_idx = 1;
                        view.dialog_host.mail_merge.error_message = None;
                        cx.notify();
                    });
                }),
            ),
        cx,
    );

    let mut section = v_flex()
        .gap_2()
        .child(section_heading(
            cat.translate("dialogs.mailMerge.dataSection"),
            cx,
        ))
        .child(form_row(
            cat.translate("dialogs.mailMerge.docType"),
            doc_picker,
            cx,
        ))
        .child(source_mode_row);

    if st.source_mode_idx == 0 {
        let w_browse = weak.clone();
        let w_clear = weak.clone();
        let path_label = if st.source_path.is_empty() {
            if st.row_count > 0 {
                fmt_key(
                    cat,
                    "dialogs.mailMerge.inMemorySource",
                    &[("count", &st.row_count.to_string())],
                )
            } else {
                cat.translate("dialogs.mailMerge.noData")
            }
        } else {
            st.source_path.clone()
        };

        let source_controls = h_flex()
            .flex_row_dir(cx)
            .w_full()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(MAIL_MERGE_LABEL_MIN_HEIGHT_PX))
                    .line_height(px(20.0))
                    .truncate()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(path_label),
            )
            .child(
                Button::new("mm-browse-data")
                    .outline()
                    .small()
                    .flex_shrink_0()
                    .label(cat.translate("dialogs.mailMerge.browseData"))
                    .on_click(move |_, window, app| {
                        let _ = w_browse.update(app, |view, cx| {
                            view.open_native_file_dialog(FileDialogKind::MailMergeData, window, cx);
                        });
                    }),
            )
            .child(
                Button::new("mm-clear-data")
                    .outline()
                    .small()
                    .flex_shrink_0()
                    .disabled(st.row_count == 0)
                    .label(cat.translate("dialogs.mailMerge.clearData"))
                    .on_click(move |_, _, app| {
                        let _ = w_clear.update(app, |view, cx| {
                            dispatch_mail_merge_cmd(
                                view,
                                "mailMerge.loadDataSource",
                                json!({ "clear": true }),
                                true,
                                cx,
                            );
                        });
                    }),
            );
        section = section.child(source_controls);

        if st.sheets.len() > 1 {
            let active_idx = st
                .active_sheet
                .as_deref()
                .and_then(|active| st.sheets.iter().position(|s| s == active))
                .unwrap_or(0);
            let source_path = st.source_path.clone();
            let sheets_clone = st.sheets.clone();
            let w_sheet = weak.clone();
            let sheet_picker = render_dropdown_index_selector(
                "mm-sheet-picker",
                &st.sheets,
                Some(active_idx),
                220.0,
                move |idx, _, app| {
                    let Some(sheet_name) = sheets_clone.get(idx).cloned() else {
                        return;
                    };
                    let path = source_path.clone();
                    let _ = w_sheet.update(app, |view, cx| {
                        dispatch_mail_merge_cmd(
                            view,
                            "mailMerge.loadDataSource",
                            json!({ "path": path, "sheet": sheet_name }),
                            true,
                            cx,
                        );
                    });
                },
                cx,
            );
            section = section.child(form_row(
                cat.translate("dialogs.mailMerge.sheet"),
                sheet_picker,
                cx,
            ));
        }
    } else {
        if st.odbc_blocked_by_policy {
            let blocked_msg = cat.translate("dialogs.mailMerge.odbcBlocked");
            if let Some(banner) = error_banner(Some(blocked_msg.as_str()), cx) {
                section = section.child(banner);
            }
        } else if !st.odbc_enabled {
            let disabled_msg = cat.translate("dialogs.mailMerge.odbcDisabled");
            if let Some(banner) = info_banner(Some(disabled_msg.as_str()), cx) {
                section = section.child(banner);
            }
        }

        let odbc_available = st.odbc_enabled && !st.odbc_blocked_by_policy;
        let can_test = odbc_available && !st.odbc_conn.trim().is_empty();
        let can_load = can_test && !st.odbc_query.trim().is_empty();

        let w_test = weak.clone();
        let conn_row = h_flex()
            .flex_row_dir(cx)
            .w_full()
            .min_w_0()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(input_control_full_width_disabled(
                        &ws.dialog_host,
                        "mail_merge.odbc_conn",
                        !odbc_available,
                    )),
            )
            .child(
                Button::new("mm-odbc-test")
                    .outline()
                    .small()
                    .flex_shrink_0()
                    .disabled(!can_test)
                    .label(cat.translate("dialogs.mailMerge.testConnection"))
                    .on_click(move |_, _, app| {
                        let _ = w_test.update(app, |view, cx| {
                            let conn = view.dialog_host.mail_merge.odbc_conn.trim().to_owned();
                            let Ok(cmd_id) = CommandId::new("mailMerge.testOdbcConnection") else {
                                return;
                            };
                            match view.state.session.execute_command(CommandRequest::new(
                                cmd_id,
                                json!({ "connectionString": conn }),
                            )) {
                                Ok(outcome) => {
                                    let msg = outcome
                                        .data
                                        .get("message")
                                        .and_then(Value::as_str)
                                        .unwrap_or("ODBC connection succeeded")
                                        .to_owned();
                                    view.dialog_host.mail_merge.error_message = None;
                                    view.dialog_host.mail_merge.status_message = Some(msg);
                                    cx.notify();
                                }
                                Err(err) => {
                                    view.dialog_host.mail_merge.status_message = None;
                                    view.dialog_host.mail_merge.error_message =
                                        Some(err.to_string());
                                    cx.notify();
                                }
                            }
                        });
                    }),
            );

        let w_load = weak.clone();
        let w_clear = weak.clone();
        let actions_row = h_flex()
            .flex_row_dir(cx)
            .w_full()
            .items_center()
            .gap_2()
            .child(
                Button::new("mm-odbc-load")
                    .outline()
                    .small()
                    .flex_shrink_0()
                    .disabled(!can_load)
                    .label(cat.translate("dialogs.mailMerge.loadOdbc"))
                    .on_click(move |_, _, app| {
                        let _ = w_load.update(app, |view, cx| {
                            let conn = view.dialog_host.mail_merge.odbc_conn.trim().to_owned();
                            let query = view.dialog_host.mail_merge.odbc_query.trim().to_owned();
                            let Ok(cmd_id) = CommandId::new("mailMerge.loadDataSource") else {
                                return;
                            };
                            match view.state.session.execute_command(CommandRequest::new(
                                cmd_id,
                                json!({
                                    "odbc": {
                                        "connectionString": conn,
                                        "query": query,
                                    }
                                }),
                            )) {
                                Ok(outcome) => {
                                    view.dialog_host.mail_merge.apply_state_json(&outcome.data);
                                    view.dialog_host.mail_merge.sheets.clear();
                                    view.dialog_host.mail_merge.active_sheet = None;
                                    view.dialog_host.mail_merge.error_message = None;
                                    view.dialog_host.mail_merge.status_message = None;
                                    view.invalidate_document_caches();
                                    cx.notify();
                                }
                                Err(err) => {
                                    view.dialog_host.mail_merge.status_message = None;
                                    view.dialog_host.mail_merge.error_message =
                                        Some(err.to_string());
                                    cx.notify();
                                }
                            }
                        });
                    }),
            )
            .child(
                Button::new("mm-odbc-clear")
                    .outline()
                    .small()
                    .flex_shrink_0()
                    .disabled(st.row_count == 0)
                    .label(cat.translate("dialogs.mailMerge.clearData"))
                    .on_click(move |_, _, app| {
                        let _ = w_clear.update(app, |view, cx| {
                            dispatch_mail_merge_cmd(
                                view,
                                "mailMerge.loadDataSource",
                                json!({ "clear": true }),
                                true,
                                cx,
                            );
                        });
                    }),
            );

        section = section
            .child(form_row(
                cat.translate("dialogs.mailMerge.odbcConn"),
                conn_row,
                cx,
            ))
            .child(form_row(
                cat.translate("dialogs.mailMerge.odbcQuery"),
                input_control_full_width_disabled(
                    &ws.dialog_host,
                    "mail_merge.odbc_query",
                    !odbc_available,
                ),
                cx,
            ))
            .child(actions_row);
    }

    section.into_any_element()
}

fn build_fields_section(
    st: &MailMergeDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_col = weak.clone();
    let col_labels = if st.columns.is_empty() {
        vec!["FirstName".to_owned()]
    } else {
        st.columns.clone()
    };
    let col_picker = render_dropdown_index_selector(
        "mm-col-picker",
        &col_labels,
        Some(st.selected_column.min(col_labels.len().saturating_sub(1))),
        180.0,
        move |idx, _, app| {
            let _ = w_col.update(app, |view, cx| {
                view.dialog_host.mail_merge.selected_column = idx;
                cx.notify();
            });
        },
        cx,
    );

    let selected_col = st.selected_column_name().unwrap_or("FirstName").to_owned();
    let w_ins_field = weak.clone();
    let w_ins_addr = weak.clone();
    let w_ins_greet = weak.clone();
    let w_ins_next = weak.clone();

    let buttons = h_flex()
        .w_full()
        .flex_wrap()
        .gap_2()
        .child(
            Button::new("mm-insert-field")
                .outline()
                .small()
                .label(cat.translate("dialogs.mailMerge.insertMergeField"))
                .on_click(move |_, _, app| {
                    let col = selected_col.clone();
                    let _ = w_ins_field.update(app, |view, cx| {
                        dispatch_mail_merge_cmd(
                            view,
                            "mailMerge.insertField",
                            json!({ "kind": "MERGEFIELD", "fieldName": col }),
                            false,
                            cx,
                        );
                    });
                }),
        )
        .child(
            Button::new("mm-insert-addr")
                .outline()
                .small()
                .label(cat.translate("dialogs.mailMerge.insertAddressBlock"))
                .on_click(move |_, _, app| {
                    let _ = w_ins_addr.update(app, |view, cx| {
                        dispatch_mail_merge_cmd(
                            view,
                            "mailMerge.insertField",
                            json!({ "kind": "ADDRESSBLOCK" }),
                            false,
                            cx,
                        );
                    });
                }),
        )
        .child(
            Button::new("mm-insert-greet")
                .outline()
                .small()
                .label(cat.translate("dialogs.mailMerge.insertGreetingLine"))
                .on_click(move |_, _, app| {
                    let _ = w_ins_greet.update(app, |view, cx| {
                        dispatch_mail_merge_cmd(
                            view,
                            "mailMerge.insertField",
                            json!({ "kind": "GREETINGLINE" }),
                            false,
                            cx,
                        );
                    });
                }),
        )
        .child(
            Button::new("mm-insert-next")
                .outline()
                .small()
                .label(cat.translate("dialogs.mailMerge.insertNext"))
                .on_click(move |_, _, app| {
                    let _ = w_ins_next.update(app, |view, cx| {
                        dispatch_mail_merge_cmd(
                            view,
                            "mailMerge.insertField",
                            json!({ "kind": "NEXT" }),
                            false,
                            cx,
                        );
                    });
                }),
        )
        .into_any_element();

    v_flex()
        .gap_2()
        .child(section_heading(
            cat.translate("dialogs.mailMerge.fieldsSection"),
            cx,
        ))
        .child(form_row(
            cat.translate("dialogs.mailMerge.columns"),
            col_picker,
            cx,
        ))
        .child(buttons)
        .into_any_element()
}

fn build_preview_section(
    st: &MailMergeDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let cur_1based = st.preview_index.map_or(0, |i| i + 1);
    let rec_status = fmt_key(
        cat,
        "dialogs.mailMerge.recordStatus",
        &[
            ("current", &cur_1based.to_string()),
            ("total", &st.row_count.to_string()),
        ],
    );
    let can_prev = st.preview_index.is_some_and(|i| i > 0);
    let can_next = st.preview_index.is_some_and(|i| i + 1 < st.row_count);
    let prev_idx = st.preview_index.unwrap_or(0).saturating_sub(1);
    let next_idx = st.preview_index.unwrap_or(0).saturating_add(1);
    let w_prev = weak.clone();
    let w_next = weak.clone();

    let mut nav = h_flex()
        .w_full()
        .items_center()
        .gap_2()
        .child(
            Button::new("mm-prev-rec")
                .outline()
                .small()
                .disabled(!can_prev)
                .label(cat.translate("dialogs.mailMerge.prevRecord"))
                .on_click(move |_, _, app| {
                    let _ = w_prev.update(app, |view, cx| {
                        dispatch_mail_merge_cmd(
                            view,
                            "mailMerge.setPreviewRecord",
                            json!({ "recordIndex": prev_idx }),
                            true,
                            cx,
                        );
                    });
                }),
        )
        .child(
            Button::new("mm-next-rec")
                .outline()
                .small()
                .disabled(!can_next)
                .label(cat.translate("dialogs.mailMerge.nextRecord"))
                .on_click(move |_, _, app| {
                    let _ = w_next.update(app, |view, cx| {
                        dispatch_mail_merge_cmd(
                            view,
                            "mailMerge.setPreviewRecord",
                            json!({ "recordIndex": next_idx }),
                            true,
                            cx,
                        );
                    });
                }),
        )
        .child(label_with_ascenders(rec_status, cx));

    if st.preview_skipped {
        nav = nav.child(
            div()
                .px_2()
                .py_0p5()
                .min_h(px(MAIL_MERGE_LABEL_MIN_HEIGHT_PX))
                .line_height(px(18.0))
                .rounded_sm()
                .bg(cx.theme().warning.opacity(0.18))
                .text_xs()
                .text_color(cx.theme().warning)
                .child(cat.translate("dialogs.mailMerge.skippedBadge")),
        );
    }

    // Stationary outer bordered container; scrollable list + scrollbar inside with gutter padding.
    let list_container = if st.active_pairs.is_empty() {
        div()
            .w_full()
            .h(px(MAIL_MERGE_LIST_BOX_HEIGHT_PX))
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .flex()
            .items_center()
            .justify_center()
            .px_3()
            .child(label_with_ascenders(
                cat.translate("dialogs.mailMerge.noData"),
                cx,
            ))
            .into_any_element()
    } else {
        let pairs = Arc::clone(&st.active_pairs);
        let scroll_handle = st.scroll_handle.clone();
        div()
            .relative()
            .w_full()
            .h(px(MAIL_MERGE_LIST_BOX_HEIGHT_PX))
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .overflow_hidden()
            .child(
                uniform_list("mm-preview-list", pairs.len(), move |range, _win, cx| {
                    range
                        .map(|idx| {
                            let (k, v) = &pairs[idx];
                            render_preview_row(idx, k, v, cx)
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
                        .id("mm-preview-scrollbar")
                        .axis(ScrollbarAxis::Vertical)
                        .mode(ScrollbarMode::Always)
                        .viewport_from_layout(),
                ),
            )
            .into_any_element()
    };

    v_flex()
        .gap_2()
        .child(section_heading(
            cat.translate("dialogs.mailMerge.previewSection"),
            cx,
        ))
        .child(nav)
        .child(list_container)
        .into_any_element()
}

fn build_execute_section(
    ws: &AppWorkspaceView,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let st = &ws.dialog_host.mail_merge;
    let mode_labels = vec![
        cat.translate("dialogs.mailMerge.modeSingleDocx"),
        cat.translate("dialogs.mailMerge.modeSeparateDocx"),
        cat.translate("dialogs.mailMerge.modeSinglePdf"),
        cat.translate("dialogs.mailMerge.modeSeparatePdf"),
    ];
    let w_mode = weak.clone();
    let mode_picker = render_dropdown_index_selector(
        "mm-output-mode",
        &mode_labels,
        Some(st.output_mode_idx),
        200.0,
        move |idx, window, app| {
            let _ = w_mode.update(app, |view, cx| {
                view.dialog_host.mail_merge.output_mode_idx = idx;
                let mode_id = view.dialog_host.mail_merge.output_mode_str();
                let next_path =
                    switch_output_mode_path(&view.dialog_host.mail_merge.output_path, mode_id);
                view.dialog_host.mail_merge.output_path = next_path.clone();
                view.dialog_host
                    .set_input_text("mail_merge.output_path", &next_path, window, cx);
                cx.notify();
            });
        },
        cx,
    );

    let w_browse_out = weak.clone();
    let output_path_row = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_2()
        .child(div().flex_1().min_w_0().child(input_control_full_width(
            &ws.dialog_host,
            "mail_merge.output_path",
        )))
        .child(
            Button::new("mm-browse-output")
                .small()
                .flex_shrink_0()
                .outline()
                .icon(lucide_15_icon(IconName::FolderOpen))
                .label(cat.translate("dialogs.mailMerge.pickOutputFolder"))
                .on_click(move |_, window, app| {
                    let _ = w_browse_out.update(app, |view, cx| {
                        view.open_native_folder_dialog_for_mail_merge(window, cx);
                    });
                }),
        );

    v_flex()
        .gap_2()
        .child(section_heading(
            cat.translate("dialogs.mailMerge.executeSection"),
            cx,
        ))
        .child(form_row(
            cat.translate("dialogs.mailMerge.outputMode"),
            mode_picker,
            cx,
        ))
        .child(form_row(
            if st.output_mode_str().starts_with("single") {
                format!("{} · 1", cat.translate("toolbar.file"))
            } else {
                format!(
                    "{} · ≤ {}",
                    cat.translate("dialogs.batchExport.targetFolder"),
                    st.row_count
                )
            },
            output_path_row,
            cx,
        ))
        .into_any_element()
}

/// Builds body + footer for [`ActiveDialog::MailMerge`].
pub(super) fn build_mail_merge_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.mail_merge;
    let mut body = Vec::new();
    if let Some(err) = &st.error_message
        && let Some(banner) = error_banner(Some(err.as_str()), cx)
    {
        body.push(banner);
    }
    if let Some(info) = &st.status_message
        && let Some(banner) = info_banner(Some(info.as_str()), cx)
    {
        body.push(banner);
    }
    let sections = vec![
        build_data_section(ws, &weak, cat, cx),
        build_fields_section(st, &weak, cat, cx),
        build_preview_section(st, &weak, cat, cx),
        build_execute_section(ws, &weak, cat, cx),
    ];
    body.push(scrollable_dialog_body("mm-body-scroll", sections));

    let can_execute = st.row_count > 0 && !st.output_path.trim().is_empty();
    let w_exec = weak.clone();
    let w_close = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .child(
            Button::new("mm-execute")
                .primary()
                .disabled(!can_execute)
                .label(cat.translate("dialogs.mailMerge.execute"))
                .on_click(move |_, _, app| {
                    let _ = w_exec.update(app, |view, cx| {
                        let mode = view.dialog_host.mail_merge.output_mode_str();
                        let out = view.dialog_host.mail_merge.output_path.trim().to_owned();
                        let Ok(cmd_id) = CommandId::new("mailMerge.execute") else {
                            return;
                        };
                        match view.state.session.execute_command(CommandRequest::new(
                            cmd_id,
                            json!({ "mode": mode, "outputPath": out }),
                        )) {
                            Ok(outcome) => {
                                let merged = outcome.data["mergedRecords"].as_u64().unwrap_or(0);
                                let total = outcome.data["totalRecords"].as_u64().unwrap_or(0);
                                let skipped = outcome.data["skippedRecords"].as_u64().unwrap_or(0);
                                let summary_cat = rocx_i18n::catalog(view.state.session.locale());
                                view.dialog_host.mail_merge.error_message = None;
                                view.dialog_host.mail_merge.status_message = Some(fmt_key(
                                    summary_cat,
                                    "dialogs.mailMerge.mergedSummary",
                                    &[
                                        ("merged", &merged.to_string()),
                                        ("total", &total.to_string()),
                                        ("skipped", &skipped.to_string()),
                                    ],
                                ));
                                cx.notify();
                            }
                            Err(err) => {
                                view.dialog_host.mail_merge.error_message = Some(err.to_string());
                                cx.notify();
                            }
                        }
                    });
                }),
        )
        .child(
            super::mnemonics::button_with_mnemonic(
                "mm-close",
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
        .into_any_element();

    (body, footer)
}

#[cfg(test)]
mod output_path_tests {
    use std::path::Path;

    use serde_json::json;

    use super::{
        MailMergeDialogState, apply_picked_output_folder, default_output_base_dir,
        switch_output_mode_path,
    };

    #[test]
    fn apply_picked_output_folder_separate_modes_return_picked_dir() {
        let picked = Path::new("/tmp/custom_exports");
        assert_eq!(
            apply_picked_output_folder("/old/letters.docx", "separateDocx", picked),
            picked.to_string_lossy()
        );
        assert_eq!(
            apply_picked_output_folder("", "separatePdf", picked),
            picked.to_string_lossy()
        );
    }

    #[test]
    fn apply_picked_output_folder_single_modes_preserve_matching_filename() {
        let picked = Path::new("/tmp/custom_exports");
        assert_eq!(
            apply_picked_output_folder("/old/invoices.docx", "singleDocx", picked),
            picked.join("invoices.docx").to_string_lossy()
        );
        assert_eq!(
            apply_picked_output_folder("/old/REPORT.PDF", "singlePdf", picked),
            picked.join("REPORT.PDF").to_string_lossy()
        );
    }

    #[test]
    fn apply_picked_output_folder_single_modes_default_when_missing_or_mismatched() {
        let picked = Path::new("/tmp/custom_exports");
        assert_eq!(
            apply_picked_output_folder("", "singleDocx", picked),
            picked.join("merged.docx").to_string_lossy()
        );
        assert_eq!(
            apply_picked_output_folder("   ", "singlePdf", picked),
            picked.join("merged.pdf").to_string_lossy()
        );
        assert_eq!(
            apply_picked_output_folder("/old/separate_docx", "singleDocx", picked),
            picked.join("merged.docx").to_string_lossy()
        );
        assert_eq!(
            apply_picked_output_folder("/old/letters.docx", "singlePdf", picked),
            picked.join("merged.pdf").to_string_lossy()
        );
        assert_eq!(
            apply_picked_output_folder(".docx", "singleDocx", picked),
            picked.join("merged.docx").to_string_lossy()
        );
    }

    #[test]
    fn switch_output_mode_path_empty_uses_default_dir_for_all_modes() {
        let base = default_output_base_dir();
        assert_eq!(
            switch_output_mode_path("", "singleDocx"),
            base.join("merged.docx").to_string_lossy()
        );
        assert_eq!(
            switch_output_mode_path("  ", "singlePdf"),
            base.join("merged.pdf").to_string_lossy()
        );
        assert_eq!(
            switch_output_mode_path("", "separateDocx"),
            base.join("separate_docx").to_string_lossy()
        );
        assert_eq!(
            switch_output_mode_path("", "separatePdf"),
            base.join("separate_pdf").to_string_lossy()
        );
    }

    #[test]
    fn switch_output_mode_path_preserves_parent_dir_for_files_and_default_subfolders() {
        let dir = Path::new("/tmp/my_mailings");
        let docx = dir.join("custom.docx").to_string_lossy().into_owned();
        assert_eq!(
            switch_output_mode_path(&docx, "singlePdf"),
            dir.join("merged.pdf").to_string_lossy()
        );
        assert_eq!(
            switch_output_mode_path(&docx, "separateDocx"),
            dir.join("separate_docx").to_string_lossy()
        );
        assert_eq!(
            switch_output_mode_path(&docx, "separatePdf"),
            dir.join("separate_pdf").to_string_lossy()
        );
        let sep_docx = dir.join("separate_docx").to_string_lossy().into_owned();
        assert_eq!(
            switch_output_mode_path(&sep_docx, "singleDocx"),
            dir.join("merged.docx").to_string_lossy()
        );
        let sep_pdf = dir.join("separate_pdf").to_string_lossy().into_owned();
        assert_eq!(
            switch_output_mode_path(&sep_pdf, "separateDocx"),
            dir.join("separate_docx").to_string_lossy()
        );
    }

    #[test]
    fn switch_output_mode_path_preserves_custom_picked_directory() {
        let dir = Path::new("/tmp/chosen_folder");
        let dir_str = dir.to_string_lossy().into_owned();
        assert_eq!(
            switch_output_mode_path(&dir_str, "singleDocx"),
            dir.join("merged.docx").to_string_lossy()
        );
        assert_eq!(
            switch_output_mode_path(&dir_str, "singlePdf"),
            dir.join("merged.pdf").to_string_lossy()
        );
        assert_eq!(
            switch_output_mode_path(&dir_str, "separatePdf"),
            dir.join("separate_pdf").to_string_lossy()
        );
        assert_eq!(
            switch_output_mode_path("report.docx", "singlePdf"),
            "merged.pdf"
        );
    }

    #[test]
    fn apply_state_json_handles_sheets_and_odbc_flags() {
        let mut st = MailMergeDialogState::default();
        st.apply_state_json(&json!({
            "hasDataset": true,
            "sourcePath": "/tmp/data.xlsx",
            "rowCount": 2,
            "columns": ["Name"],
            "sheets": ["Customers", "Archive"],
            "activeSheet": "Archive",
            "odbcEnabled": true,
            "odbcBlockedByPolicy": true
        }));
        assert_eq!(st.sheets, vec!["Customers", "Archive"]);
        assert_eq!(st.active_sheet.as_deref(), Some("Archive"));
        assert!(st.odbc_enabled);
        assert!(st.odbc_blocked_by_policy);

        // Updates without `sheets` (e.g. setPreviewRecord) keep active worksheet list intact.
        st.apply_state_json(&json!({
            "hasDataset": true,
            "rowCount": 2,
            "columns": ["Name"],
            "previewRecordIndex": 1
        }));
        assert_eq!(st.sheets, vec!["Customers", "Archive"]);
        assert_eq!(st.active_sheet.as_deref(), Some("Archive"));

        // Missing activeSheet defaults to first sheet.
        st.apply_state_json(&json!({
            "hasDataset": true,
            "sheets": ["Sheet1", "Sheet2"]
        }));
        assert_eq!(st.active_sheet.as_deref(), Some("Sheet1"));

        // Clearing dataset clears worksheet metadata.
        st.apply_state_json(&json!({
            "hasDataset": false,
            "rowCount": 0,
            "columns": [],
            "odbcEnabled": false,
            "odbcBlockedByPolicy": false
        }));
        assert!(st.sheets.is_empty());
        assert!(st.active_sheet.is_none());
        assert!(!st.odbc_enabled);
        assert!(!st.odbc_blocked_by_policy);
    }
}

#[cfg(test)]
mod tests;
