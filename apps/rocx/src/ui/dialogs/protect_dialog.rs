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
mod tests {
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::CommandId;
    use rocx_i18n::{Locale, catalog};
    use rocx_store::{DocumentProtectionEdit, read_document_protection};
    use serde_json::json;

    use super::{PROTECTION_MODES, ProtectDocumentDialogState, protection_mode_keys};

    #[test]
    fn protect_document_dialog_state_round_trips_all_five_modes_and_unprotects() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let initial = ProtectDocumentDialogState::from_session(&session);
        assert_eq!(initial.edit, DocumentProtectionEdit::None);
        assert!(!initial.enforcement);

        for mode in [
            DocumentProtectionEdit::ReadOnly,
            DocumentProtectionEdit::Comments,
            DocumentProtectionEdit::TrackedChanges,
            DocumentProtectionEdit::Forms,
            DocumentProtectionEdit::None,
        ] {
            let mut dlg = ProtectDocumentDialogState::from_session(&session);
            dlg.select_mode(mode);
            assert_eq!(dlg.enforcement, mode != DocumentProtectionEdit::None);
            let req = dlg.to_command().expect("valid command");
            assert_eq!(req.command.as_str(), "review.setDocumentProtection");
            session
                .execute_command(req)
                .expect("execute protection command");

            let read_back = read_document_protection(session.package());
            assert_eq!(read_back.edit, mode);
            assert_eq!(read_back.enforced, mode != DocumentProtectionEdit::None);

            let synced = ProtectDocumentDialogState::from_session(&session);
            assert_eq!(synced.edit, mode);
            assert_eq!(synced.enforcement, mode != DocumentProtectionEdit::None);
        }

        // Verify ReadOnly blocks text insertion, then dialog state can still unprotect.
        let mut dlg = ProtectDocumentDialogState::from_session(&session);
        dlg.select_mode(DocumentProtectionEdit::ReadOnly);
        session
            .execute_command(dlg.to_command().unwrap())
            .expect("apply readOnly");
        assert!(
            session
                .execute_command(CommandRequest::new(
                    CommandId::new("edit.insertText").unwrap(),
                    json!({ "text": "blocked" }),
                ))
                .is_err()
        );

        let mut unlock = ProtectDocumentDialogState::from_session(&session);
        assert_eq!(unlock.edit, DocumentProtectionEdit::ReadOnly);
        unlock.select_mode(DocumentProtectionEdit::None);
        session
            .execute_command(unlock.to_command().unwrap())
            .expect("unprotect via dialog");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "allowed" }),
            ))
            .expect("editable after unprotect");
    }

    #[test]
    fn protect_document_dialog_labels_and_descriptions_resolve_across_all_14_locales() {
        for loc in Locale::ALL {
            let cat = catalog(loc);
            for key in ["protectDocument.title", "protectDocument.modeHeading"] {
                let text = cat.translate(key);
                assert!(!text.is_empty() && !text.starts_with("??"), "{key}");
            }
            for mode in PROTECTION_MODES {
                let (label_key, desc_key, icon) = protection_mode_keys(mode);
                let label = cat.translate(label_key);
                let desc = cat.translate(desc_key);
                assert!(!label.is_empty() && !label.starts_with("??"), "{label_key}");
                assert!(!desc.is_empty() && !desc.starts_with("??"), "{desc_key}");
                let path = crate::branding::lucide_icon_15px_path(icon);
                assert!(
                    path.as_ref()
                        .starts_with(crate::branding::LUCIDE_15PX_PREFIX)
                );
            }
            let opts = super::protect_mode_options(cat);
            assert_eq!(opts.len(), 5);
            for (idx, opt) in opts.iter().enumerate() {
                assert_eq!(opt.mode, PROTECTION_MODES[idx]);
                assert!(opt.radio_id.starts_with("protect-radio-"));
                assert!(opt.card_id.starts_with("protect-card-"));
                assert!(!opt.label.is_empty() && !opt.description.is_empty());
            }
        }
    }
}
