#![forbid(unsafe_code)]

//! Modal dialog keyboard mnemonics (`Alt+<letter>`) and `Ctrl+Tab` / `Ctrl+Shift+Tab` tab cycling.

use std::cell::Cell;
use std::collections::BTreeSet;

thread_local! {
    static RENDER_SHOW_MNEMONICS: Cell<bool> = const { Cell::new(false) };
}

mod dialog;

pub(super) use self::dialog::{
    button_with_mnemonic, current_dialog_show_mnemonics, current_key_platform,
    with_dialog_mnemonics_scope,
};
pub use self::dialog::{
    cycle_index_slice, cycle_insert_shape_section, cycle_table_properties_tab, dialog_footer_kind,
    is_dialog_ctrl_tab, mnemonic_entries_for_dialog, next_alt_mnemonic_reveal, next_tab_index,
    resolve_dialog_mnemonic_label, resolve_mnemonic_action,
};

#[cfg(test)]
pub(super) mod dispatch;
#[cfg(not(test))]
mod dispatch;
pub use self::dispatch::collect_duplicate_mnemonics_in_locale;
pub(super) use self::dispatch::{dispatch_dialog_mnemonic, handle_dialog_ctrl_tab};

use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::h_flex;
use gpui_kit::{
    AnyElement, App, Context, HighlightStyle, IntoElement as _, Keystroke, Modifiers,
    ParentElement as _, Styled as _, StyledText, UnderlineStyle, Window, div, px,
};
use rocx_commands::KeyPlatform;
use rocx_contracts::ShapeTemplateCategory;
use rocx_i18n::{Catalog, catalog};

use crate::state::ActiveDialog;
use crate::ui::AppWorkspaceView;
use crate::ui::keytips::{is_windows_alt_gr_modifiers, parse_mnemonic};

use super::find_replace::{record_find_replace_history, sync_find_dialog_hit_in_workspace};
use super::formatting_dialogs::{
    BookmarkDialogState, FontDialogTab, ImageDialogTab, InsertShapeSection, MediaOleTab,
    ParagraphDialogTab, TableAdvancedTab, run_manage_sources_action, sync_manage_sources_inputs,
};
use super::privacy_dialogs::execute_redact_command;
use super::proofing_templates::sync_spelling_replacement_input;
use super::shell_dialogs::{GoToTargetKind, SettingsTab, run_go_to_step};
use super::{
    apply_and_close_dialog, apply_dialog_commands, close_active_modal, confirm_and_close_dialog,
    run_on_workspace_window,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogMnemonicAction {
    OpenHelp,
    Confirm,
    Cancel,
    FocusInput(&'static str),
    FindNext,
    ReplaceOne,
    ReplaceAll,
    GoToNext,
    GoToPrevious,
    SpellingIgnoreOnce,
    SpellingIgnoreAll,
    SpellingAddToDict,
    SpellingChange,
    SaveLossDocx,
    SaveLossConfirm,
    UnsavedSave,
    UnsavedDontSave,
    BookmarkAdd,
    BookmarkDelete,
    ManageSourcesSave,
    ManageSourcesNew,
    ManageSourcesDelete,
    MarkIndexMark,
    MarkIndexMarkAll,
    RedactionFindMark,
    RedactionMarkSelection,
    RedactionExportPdf,
    FontToggleBold,
    FontToggleItalic,
    FontToggleUnderline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DialogMnemonicEntry {
    pub key: char,
    pub label_key: &'static str,
    pub action: DialogMnemonicAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogFooterKind {
    OkCancel,
    CloseOnly,
    Custom,
}

#[cfg(test)]
mod tests;
