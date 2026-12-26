use crate::state::ActiveDialog;

use super::super::{dialog_default_height_for_kind, dialog_persistence_key, dialog_width_for_kind};
use super::RenameWorkspaceDialogState;

#[test]
fn rename_workspace_dialog_prefills_name_and_uses_compact_bounds() {
    let st = RenameWorkspaceDialogState::open("Client Contracts".to_owned());
    assert_eq!(st.name, "Client Contracts");
    assert!(st.validation_error.is_none());

    assert_eq!(
        dialog_persistence_key(&ActiveDialog::RenameWorkspace),
        "rename_workspace"
    );
    assert_eq!(dialog_width_for_kind(&ActiveDialog::RenameWorkspace), 520.0);
    assert_eq!(
        dialog_default_height_for_kind(&ActiveDialog::RenameWorkspace),
        220.0
    );
}
