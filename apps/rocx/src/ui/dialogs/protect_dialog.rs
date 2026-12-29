//! Protect Document modal dialog (`ActiveDialog::ProtectDocument`).

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, WeakEntity, div,
};
use rocx_commands::{CommandRequest, EditorSession};
use rocx_contracts::CommandId;
use rocx_i18n::Catalog;
use rocx_store::{DocumentProtectionEdit, read_document_protection};
use serde_json::json;

use crate::ui::AppWorkspaceView;

use super::{
    apply_and_close_dialog, close_active_modal, dialog_footer_ok_cancel, error_banner,
    section_heading,
};

const PROTECTION_MODES: [DocumentProtectionEdit; 5] = [
    DocumentProtectionEdit::None,
    DocumentProtectionEdit::ReadOnly,
    DocumentProtectionEdit::Comments,
    DocumentProtectionEdit::TrackedChanges,
    DocumentProtectionEdit::Forms,
];

/// Modal form state backing [`crate::state::ActiveDialog::ProtectDocument`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProtectDocumentDialogState {
    pub edit: DocumentProtectionEdit,
    pub enforcement: bool,
    pub validation_error: Option<String>,
}

impl ProtectDocumentDialogState {
    /// Initializes protection dialog state from the session's active `<w:documentProtection>`.
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let prot = read_document_protection(session.package());
        if prot.enforced && prot.edit != DocumentProtectionEdit::None {
            Self {
                edit: prot.edit,
                enforcement: true,
                validation_error: None,
            }
        } else {
            Self {
                edit: DocumentProtectionEdit::None,
                enforcement: false,
                validation_error: None,
            }
        }
    }

    /// Selects a protection mode and sets `enforcement` consistently (`false` only for `None`).
    pub fn select_mode(&mut self, edit: DocumentProtectionEdit) {
        self.edit = edit;
        self.enforcement = edit != DocumentProtectionEdit::None;
        self.validation_error = None;
    }

    /// Builds the `review.setDocumentProtection` command request.
    pub fn to_command(&self) -> Result<CommandRequest, String> {
        let cmd_id =
            CommandId::new("review.setDocumentProtection").map_err(|err| err.to_string())?;
        Ok(CommandRequest::new(
            cmd_id,
            json!({
                "edit": self.edit.as_wml_str(),
                "enforcement": self.edit != DocumentProtectionEdit::None && self.enforcement,
            }),
        ))
    }
}

fn protection_mode_index(edit: DocumentProtectionEdit) -> usize {
    PROTECTION_MODES
        .iter()
        .position(|mode| *mode == edit)
        .unwrap_or(0)
}

fn protection_mode_keys(edit: DocumentProtectionEdit) -> (&'static str, &'static str, IconName) {
    match edit {
        DocumentProtectionEdit::None => (
            "protectDocument.none",
            "protectDocument.noneDesc",
            IconName::LockOpen,
        ),
        DocumentProtectionEdit::ReadOnly => (
            "protectDocument.readOnly",
            "protectDocument.readOnlyDesc",
            IconName::Lock,
        ),
        DocumentProtectionEdit::Comments => (
            "protectDocument.comments",
            "protectDocument.commentsDesc",
            IconName::MessageSquarePlus,
        ),
        DocumentProtectionEdit::TrackedChanges => (
            "protectDocument.trackedChanges",
            "protectDocument.trackedChangesDesc",
            IconName::FilePenLine,
        ),
        DocumentProtectionEdit::Forms => (
            "protectDocument.forms",
            "protectDocument.formsDesc",
            IconName::List,
        ),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProtectModeOptionDescriptor {
    mode: DocumentProtectionEdit,
    radio_id: String,
    card_id: String,
    label: String,
    description: String,
    icon_name: IconName,
}

fn protect_mode_options(cat: &Catalog) -> Vec<ProtectModeOptionDescriptor> {
    PROTECTION_MODES
        .into_iter()
        .map(|mode| {
            let (label_key, desc_key, icon_name) = protection_mode_keys(mode);
            let wml = mode.as_wml_str();
            ProtectModeOptionDescriptor {
                mode,
                radio_id: format!("protect-radio-{wml}"),
                card_id: format!("protect-card-{wml}"),
                label: cat.translate(label_key),
                description: cat.translate(desc_key),
                icon_name,
            }
        })
        .collect()
}

pub(super) fn build_protect_document_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.protect_document;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(section_heading(
        cat.translate("protectDocument.modeHeading"),
        cx,
    ));
    body.push(
        div()
            .text_sm()
            .child(cat.translate("protectDocument.readable"))
            .into_any_element(),
    );

    let options = protect_mode_options(cat);
    let radios = options.into_iter().map(|opt| {
        let selected = st.edit == opt.mode;
        Radio::new(SharedString::from(opt.radio_id))
            .accessibility_label(format!("{} — {}", opt.label, opt.description))
            .w_full()
            .p_2p5()
            .rounded_md()
            .border_1()
            .border_color(if selected {
                cx.theme().primary
            } else {
                cx.theme().border
            })
            .bg(if selected {
                cx.theme().primary.opacity(0.08)
            } else {
                cx.theme().background
            })
            .cursor_pointer()
            .child(
                div().id(SharedString::from(opt.card_id)).w_full().child(
                    h_flex()
                        .flex_row_dir(cx)
                        .gap_2p5()
                        .items_start()
                        .child(
                            Icon::default()
                                .path(crate::branding::lucide_icon_15px_path(opt.icon_name)),
                        )
                        .child(
                            v_flex()
                                .flex_1()
                                .gap_0p5()
                                .child(
                                    div()
                                        .text_xs()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(opt.label),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(opt.description),
                                ),
                        ),
                ),
            )
    });
    let w_radio = weak.clone();
    body.push(
        RadioGroup::vertical("protect-doc-modes")
            .w_full()
            .selected_index(Some(protection_mode_index(st.edit)))
            .children(radios)
            .on_change(move |idx, _, app| {
                let Some(&mode) = PROTECTION_MODES.get(*idx) else {
                    return;
                };
                let _ = w_radio.update(app, |view, cx| {
                    view.dialog_host.protect_document.select_mode(mode);
                    cx.notify();
                });
            })
            .into_any_element(),
    );

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                match view.dialog_host.protect_document.to_command() {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.protect_document.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

#[cfg(test)]
mod tests;
