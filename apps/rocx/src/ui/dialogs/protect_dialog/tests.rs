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
