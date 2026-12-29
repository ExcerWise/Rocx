//! Modal dialog for applying a template or syncing Master Document styles across all subdocuments.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div, px,
};
use rocx_commands::{CommandRequest, EditorSession};
use rocx_contracts::CommandId;
use rocx_i18n::{Catalog, Locale, catalog};
use rocx_store::list_master_subdocs;
use serde_json::{Value, json};

use crate::native_io::FileDialogKind;
use crate::profile::ProfilePaths;
use crate::state::ActiveDialog;
use crate::ui::AppWorkspaceView;
use crate::ui::slot_widgets::lucide_15_icon;

use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, close_active_modal, confirm_and_close_dialog, error_banner,
    fmt_key, input_control_full_width, mnemonics, notify_workspace_document_mutated,
    render_checkbox_line, render_checkbox_line_disabled, render_radio_selector,
    scrollable_dialog_body, section_heading,
};

/// Fixed width in pixels for [`ActiveDialog::MasterApplyTemplate`].
pub(super) const MASTER_APPLY_TEMPLATE_WIDTH_PX: f32 = 540.0;
/// Fixed height in pixels for [`ActiveDialog::MasterApplyTemplate`].
pub(super) const MASTER_APPLY_TEMPLATE_HEIGHT_PX: f32 = 480.0;

/// Template source mode for [`MasterApplyTemplateDialogState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MasterTemplateSourceMode {
    /// Apply an external `.dotx` or `.docx` template file to Master and all unlocked subdocuments.
    #[default]
    ApplyTemplateFile,
    /// Sync styles and theme from the current Master Document to all unlocked subdocuments.
    SyncFromMaster,
}

/// Modal state backing [`ActiveDialog::MasterApplyTemplate`].
#[derive(Debug, Clone)]
pub struct MasterApplyTemplateDialogState {
    pub mode: MasterTemplateSourceMode,
    pub template_path: String,
    pub personal_templates: Vec<PathBuf>,
    pub overwrite_styles: bool,
    pub copy_theme: bool,
    pub apply_page_setup: bool,
    pub attach_template: bool,
    pub update_styles_on_open: bool,
    pub writable_subdoc_count: usize,
    pub locked_subdoc_count: usize,
    pub validation_error: Option<String>,
    pub status_summary: Option<String>,
    pub(crate) return_to_master_dialog: bool,
}

impl Default for MasterApplyTemplateDialogState {
    fn default() -> Self {
        Self {
            mode: MasterTemplateSourceMode::ApplyTemplateFile,
            template_path: String::new(),
            personal_templates: Vec::new(),
            overwrite_styles: true,
            copy_theme: true,
            apply_page_setup: false,
            attach_template: true,
            update_styles_on_open: false,
            writable_subdoc_count: 0,
            locked_subdoc_count: 0,
            validation_error: None,
            status_summary: None,
            return_to_master_dialog: false,
        }
    }
}

fn count_subdoc_writability(session: &EditorSession) -> (usize, usize) {
    let mut writable = 0usize;
    let mut locked = 0usize;
    if session.is_master_expanded() {
        for entry in &session.master_expansion_state().entries {
            let is_locked =
                entry.locked || entry.os_read_only || session.subdoc_lock_state(&entry.rel_id);
            if is_locked {
                locked += 1;
            } else {
                writable += 1;
            }
        }
        return (writable, locked);
    }

    let master_source = session.lifecycle().source_path.as_deref();
    for entry in list_master_subdocs(session.package()) {
        let rel_locked = session.subdoc_lock_state(&entry.rel_id);
        let os_read_only =
            crate::native_io::resolve_master_subdoc_target(master_source, &entry.target_path)
                .ok()
                .and_then(|p| std::fs::metadata(&p).ok())
                .is_some_and(|m| m.permissions().readonly());
        if rel_locked || os_read_only {
            locked += 1;
        } else {
            writable += 1;
        }
    }
    (writable, locked)
}

impl MasterApplyTemplateDialogState {
    /// Initializes dialog state from the active `session` subdocument lock state and `profile` personal templates.
    #[must_use]
    pub fn from_session_and_profile(session: &EditorSession, profile: &ProfilePaths) -> Self {
        let (writable_subdoc_count, locked_subdoc_count) = count_subdoc_writability(session);
        let personal_templates = crate::native_io::scan_personal_templates_for_language(
            profile,
            session.sandbox(),
            session.locale().bcp47_tag(),
        );
        Self {
            personal_templates,
            writable_subdoc_count,
            locked_subdoc_count,
            ..Self::default()
        }
    }

    /// Returns `true` when `template_path` points to a `.dotx` template file.
    #[must_use]
    pub fn is_dotx_selected(&self) -> bool {
        self.template_path
            .trim()
            .to_ascii_lowercase()
            .ends_with(".dotx")
    }

    /// Returns `true` when at least one subdocument is linked and required template inputs are present.
    #[must_use]
    pub fn can_apply(&self) -> bool {
        self.writable_subdoc_count + self.locked_subdoc_count > 0
            && (self.mode == MasterTemplateSourceMode::SyncFromMaster
                || !self.template_path.trim().is_empty())
    }

    /// Validates dialog inputs and builds a `master.applyTemplateToAll` [`CommandRequest`].
    pub fn build_command(&self) -> Result<CommandRequest, String> {
        self.build_command_with_catalog(catalog(Locale::En))
    }

    /// Validates dialog inputs using localized messages from `cat` and builds `master.applyTemplateToAll`.
    pub fn build_command_with_catalog(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        if self.writable_subdoc_count + self.locked_subdoc_count == 0 {
            return Err(cat.translate("dialogs.masterTemplate.errorNoSubdocs"));
        }

        let params = match self.mode {
            MasterTemplateSourceMode::ApplyTemplateFile => {
                let trimmed = self.template_path.trim();
                if trimmed.is_empty() {
                    return Err(cat.translate("dialogs.masterTemplate.errorTemplateRequired"));
                }
                let attach = self.attach_template && self.is_dotx_selected();
                let update_on_open: Option<bool> =
                    attach.then_some(self.update_styles_on_open && attach);
                json!({
                    "templatePath": trimmed,
                    "overwriteExistingStyles": self.overwrite_styles,
                    "copyTheme": self.copy_theme,
                    "applyPageSetup": self.apply_page_setup,
                    "attachTemplate": attach,
                    "updateStylesOnOpen": update_on_open,
                    "applyToMaster": true,
                })
            }
            MasterTemplateSourceMode::SyncFromMaster => json!({
                "templatePath": Value::Null,
                "overwriteExistingStyles": self.overwrite_styles,
                "copyTheme": self.copy_theme,
                "applyPageSetup": self.apply_page_setup,
                "attachTemplate": false,
                "updateStylesOnOpen": Value::Null,
                "applyToMaster": false,
            }),
        };

        let id = CommandId::new("master.applyTemplateToAll").map_err(|e| e.to_string())?;
        Ok(CommandRequest::new(id, params))
    }

    /// Formats the command outcome summary banner for `master.applyTemplateToAll`.
    #[must_use]
    pub fn format_result_summary(data: &Value, cat: &Catalog) -> String {
        let master_updated = data
            .get("masterUpdated")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let updated = data
            .get("updatedSubdocs")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let skipped = data
            .get("skippedLocked")
            .and_then(Value::as_array)
            .map_or(0, Vec::len);
        let updated_str = updated.to_string();
        let skipped_str = skipped.to_string();

        match (master_updated, skipped > 0) {
            (true, true) => fmt_key(
                cat,
                "dialogs.masterTemplate.resultSummaryWithMasterAndSkipped",
                &[("updated", &updated_str), ("skipped", &skipped_str)],
            ),
            (true, false) => fmt_key(
                cat,
                "dialogs.masterTemplate.resultSummaryWithMaster",
                &[("updated", &updated_str)],
            ),
            (false, true) => fmt_key(
                cat,
                "dialogs.masterTemplate.resultSummaryWithSkipped",
                &[("updated", &updated_str), ("skipped", &skipped_str)],
            ),
            (false, false) => fmt_key(
                cat,
                "dialogs.masterTemplate.resultSummary",
                &[("updated", &updated_str)],
            ),
        }
    }
}

/// Closes [`ActiveDialog::MasterApplyTemplate`] or returns to [`ActiveDialog::MasterDocument`] if opened from there.
pub(super) fn finish_or_close_master_apply_template_dialog(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    if ws.dialog_host.master_apply_template.return_to_master_dialog {
        ws.dialog_host.master_apply_template.return_to_master_dialog = false;
        ws.dialog_host
            .master_document
            .refresh_from_session(&ws.state.session, None);
        ws.dialog_host.pending_preserve_dialog = Some(ActiveDialog::MasterDocument);
        ws.open_dialog_for_kind(ActiveDialog::MasterDocument, window, cx);
    } else {
        close_active_modal(ws, window, cx);
    }
}

/// Executes `master.applyTemplateToAll`, refreshes caches/chrome/`master_document`, and sets the status banner.
pub(super) fn execute_master_apply_template_dialog(
    ws: &mut AppWorkspaceView,
    cat: &Catalog,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> bool {
    let cmd = match ws
        .dialog_host
        .master_apply_template
        .build_command_with_catalog(cat)
    {
        Ok(cmd) => cmd,
        Err(err) => {
            ws.dialog_host.master_apply_template.validation_error = Some(err);
            cx.notify();
            return false;
        }
    };

    let outcome = match ws.state.session.execute_command(cmd) {
        Ok(out) => out,
        Err(err) => {
            ws.dialog_host.master_apply_template.validation_error = Some(err.to_string());
            cx.notify();
            return false;
        }
    };

    let summary = MasterApplyTemplateDialogState::format_result_summary(&outcome.data, cat);
    ws.dialog_host.master_apply_template.validation_error = None;
    ws.dialog_host.master_apply_template.status_summary = Some(summary.clone());

    if outcome.changed {
        notify_workspace_document_mutated(ws, window, cx);
    } else {
        ws.invalidate_document_caches();
    }
    ws.state.sync_chrome_from_session();
    ws.dialog_host
        .master_document
        .refresh_from_session(&ws.state.session, None);
    ws.dialog_host.master_document.status_summary = Some(summary.clone());
    let has_skipped = outcome
        .data
        .get("skippedLocked")
        .and_then(Value::as_array)
        .is_some_and(|a| !a.is_empty());
    let banner_kind = if has_skipped {
        crate::state::StatusBannerKind::Warning
    } else {
        crate::state::StatusBannerKind::Success
    };
    ws.state.chrome.set_status_banner(banner_kind, summary);

    if ws.dialog_host.master_apply_template.return_to_master_dialog {
        finish_or_close_master_apply_template_dialog(ws, window, cx);
        return false;
    }

    ws.state.chrome.active_dialog = ActiveDialog::None;
    ws.dialog_host.mounted_dialog = ActiveDialog::None;
    cx.notify();
    true
}

fn personal_template_display_name(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .map_or_else(|| path.to_string_lossy().into_owned(), str::to_owned)
}

fn render_personal_templates_list(
    st: &MasterApplyTemplateDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cx: &App,
) -> AnyElement {
    let mut list = v_flex()
        .size_full()
        .overflow_y_scrollbar()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1()
        .p_1p5();

    for (idx, path) in st.personal_templates.iter().enumerate() {
        let path_str = path.to_string_lossy().into_owned();
        let selected = st.template_path.trim() == path_str;
        let label = personal_template_display_name(path);
        let w = weak.clone();
        list = list.child(
            h_flex()
                .id(("master-tpl-personal-row", idx))
                .flex_row_dir(cx)
                .w_full()
                .min_h(px(24.0))
                .items_center()
                .gap_2()
                .px_2()
                .py_0p5()
                .rounded_sm()
                .cursor_pointer()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .when(selected, |el| {
                    el.bg(cx.theme().accent)
                        .text_color(cx.theme().accent_foreground)
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .on_click(move |_, window, app| {
                    let chosen = path_str.clone();
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.master_apply_template.template_path = chosen.clone();
                        view.dialog_host.master_apply_template.validation_error = None;
                        view.dialog_host.master_apply_template.status_summary = None;
                        view.dialog_host.set_input_text(
                            "master_template.path",
                            &chosen,
                            window,
                            cx,
                        );
                        cx.notify();
                    });
                })
                .child(lucide_15_icon(IconName::LayoutTemplate))
                .child(div().flex_1().min_w_0().truncate().child(label)),
        );
    }

    div()
        .w_full()
        .h(px(88.0))
        .flex_shrink_0()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .overflow_hidden()
        .child(list)
        .into_any_element()
}

fn render_scope_summary_card(
    st: &MasterApplyTemplateDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_str = st.writable_subdoc_count.to_string();
    let l_str = st.locked_subdoc_count.to_string();
    let summary_text = if st.locked_subdoc_count > 0 {
        fmt_key(
            cat,
            "dialogs.masterTemplate.scopeSummaryWithLocked",
            &[("writable", &w_str), ("locked", &l_str)],
        )
    } else {
        fmt_key(
            cat,
            "dialogs.masterTemplate.scopeSummary",
            &[("writable", &w_str)],
        )
    };
    div()
        .w_full()
        .px_3()
        .py_2()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary)
        .text_xs()
        .line_height(gpui_kit::relative(1.45))
        .pb(px(1.0))
        .text_color(cx.theme().foreground)
        .child(summary_text)
        .into_any_element()
}

/// Builds the [`ActiveDialog::MasterApplyTemplate`] dialog body and footer.
pub(super) fn build_master_apply_template_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.master_apply_template;
    let mut items: Vec<AnyElement> = Vec::new();
    items.extend(error_banner(st.validation_error.as_deref(), cx));

    items.push(section_heading(
        cat.translate("dialogs.masterTemplate.sourceHeading"),
        cx,
    ));
    let mode_options = vec![
        (
            MasterTemplateSourceMode::ApplyTemplateFile,
            cat.translate("dialogs.masterTemplate.modeApplyTemplate"),
        ),
        (
            MasterTemplateSourceMode::SyncFromMaster,
            cat.translate("dialogs.masterTemplate.modeSyncFromMaster"),
        ),
    ];
    let w_mode = weak.clone();
    items.push(render_radio_selector(
        "master-tpl-mode-radio",
        &mode_options,
        st.mode,
        false,
        move |mode, _, app| {
            let _ = w_mode.update(app, |view, cx| {
                view.dialog_host.master_apply_template.mode = mode;
                view.dialog_host.master_apply_template.validation_error = None;
                cx.notify();
            });
        },
        cx,
    ));

    if st.mode == MasterTemplateSourceMode::ApplyTemplateFile {
        items.push(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.masterTemplate.templatePath"))
                .into_any_element(),
        );
        let w_browse = weak.clone();
        items.push(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_2()
                .w_full()
                .child(div().flex_1().min_w_0().child(input_control_full_width(
                    &ws.dialog_host,
                    "master_template.path",
                )))
                .child(
                    Button::new("master-tpl-browse-btn")
                        .outline()
                        .small()
                        .label(cat.translate("dialogs.masterTemplate.browseTemplate"))
                        .on_click(move |_, window, app| {
                            let _ = w_browse.update(app, |view, cx| {
                                view.open_native_file_dialog(
                                    FileDialogKind::MasterTemplate,
                                    window,
                                    cx,
                                );
                            });
                        }),
                )
                .into_any_element(),
        );

        if !st.personal_templates.is_empty() {
            items.push(section_heading(
                cat.translate("dialogs.masterTemplate.personalTemplates"),
                cx,
            ));
            items.push(render_personal_templates_list(st, &weak, cx));
        }
    }

    items.push(section_heading(
        cat.translate("dialogs.masterTemplate.optionsHeading"),
        cx,
    ));

    let w_ow = weak.clone();
    items.push(render_checkbox_line(
        "master-tpl-overwrite-styles",
        cat.translate("dialogs.masterTemplate.overwriteStyles"),
        st.overwrite_styles,
        move |checked, _, app| {
            let _ = w_ow.update(app, |view, cx| {
                view.dialog_host.master_apply_template.overwrite_styles = *checked;
                cx.notify();
            });
        },
    ));

    let w_theme = weak.clone();
    items.push(render_checkbox_line(
        "master-tpl-copy-theme",
        cat.translate("dialogs.masterTemplate.applyTheme"),
        st.copy_theme,
        move |checked, _, app| {
            let _ = w_theme.update(app, |view, cx| {
                view.dialog_host.master_apply_template.copy_theme = *checked;
                cx.notify();
            });
        },
    ));

    let w_page = weak.clone();
    items.push(render_checkbox_line(
        "master-tpl-page-setup",
        cat.translate("dialogs.masterTemplate.applyPageSetup"),
        st.apply_page_setup,
        move |checked, _, app| {
            let _ = w_page.update(app, |view, cx| {
                view.dialog_host.master_apply_template.apply_page_setup = *checked;
                cx.notify();
            });
        },
    ));

    let dotx_active =
        st.mode == MasterTemplateSourceMode::ApplyTemplateFile && st.is_dotx_selected();
    let w_attach = weak.clone();
    items.push(render_checkbox_line_disabled(
        "master-tpl-attach",
        cat.translate("dialogs.masterTemplate.attachTemplate"),
        st.attach_template,
        !dotx_active,
        move |checked, _, app| {
            let _ = w_attach.update(app, |view, cx| {
                view.dialog_host.master_apply_template.attach_template = *checked;
                cx.notify();
            });
        },
    ));

    let update_on_open_enabled = dotx_active && st.attach_template;
    let w_update = weak.clone();
    items.push(render_checkbox_line_disabled(
        "master-tpl-update-on-open",
        cat.translate("dialogs.masterTemplate.updateStylesOnOpen"),
        st.update_styles_on_open,
        !update_on_open_enabled,
        move |checked, _, app| {
            let _ = w_update.update(app, |view, cx| {
                view.dialog_host.master_apply_template.update_styles_on_open = *checked;
                cx.notify();
            });
        },
    ));

    items.push(render_scope_summary_card(st, cat, cx));

    let body = vec![scrollable_dialog_body("master-apply-template-body", items)];

    let show_mnemonics = mnemonics::current_dialog_show_mnemonics();
    let w_cancel = weak.clone();
    let w_apply = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_end()
        .gap_3()
        .w_full()
        .child(
            mnemonics::button_with_mnemonic(
                "master-tpl-cancel-btn",
                Some('C'),
                &cat.translate("common.cancel"),
                show_mnemonics,
                cx,
            )
            .outline()
            .on_click(move |_, window, app| {
                let _ = w_cancel.update(app, |view, cx| {
                    finish_or_close_master_apply_template_dialog(view, window, cx);
                });
            }),
        )
        .child(
            mnemonics::button_with_mnemonic(
                "master-tpl-apply-btn",
                Some('A'),
                &cat.translate("dialogs.masterTemplate.applyButton"),
                show_mnemonics,
                cx,
            )
            .primary()
            .disabled(!st.can_apply())
            .on_click(move |_, window, app| {
                let _ = w_apply.update(app, |view, cx| {
                    confirm_and_close_dialog(view, ActiveDialog::MasterApplyTemplate, window, cx);
                });
            }),
        )
        .into_any_element();

    (body, footer)
}

#[cfg(test)]
mod tests;
