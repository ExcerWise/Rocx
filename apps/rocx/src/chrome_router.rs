//! Unified `HostChromeRouter` projecting `RIBBON_TABS`, `CLASSIC_MENUS`, and `CLASSIC_TOOLBARS`.

use rocx_commands::{
    CLASSIC_MENUS, CLASSIC_TOOLBARS, ClassicMenu, ClassicMenuItem, ContextKind, EditorSession,
    RIBBON_TABS, RibbonTab, SlotDescriptor, SlotState, execute_slot, sanitize_qat_slots,
    slot_descriptor, slot_state as engine_slot_state,
};
use rocx_contracts::CommandId;
use rocx_i18n::{Catalog, catalog};
use rocx_store::{OoxmlElement, StoryScope, XmlNamespace};
use serde_json::Value;

use crate::state::{ActiveDialog, ActivePanel, DesktopChromeState, DocumentWindowState};

/// Host-handled file/window action requested when a chrome control needs native UI orchestration.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HostRequestedAction {
    NewWindow = 0,
    OpenFile = 1,
    SaveAs = 2,
    NewFromTemplate = 3,
    ExportMarkdown = 4,
    ExportPdf = 5,
    InsertImage = 6,
    ExportOdt = 7,
    ApplyConcordance = 8,
    ExportRtf = 9,
    ExportTxt = 10,
    ExportHtml = 11,
    ExportEpub = 12,
    StartScreen = 13,
    ExportFodt = 14,
    Exit = 15,
    OpenOnlineHelp = 16,
    OpenHowToHelp = 17,
    InsertMasterSubDocument = 18,
    ExportHwpx = 19,
    DocumentLibrary = 20,
    CheckForUpdates = 21,
}

/// Outcome returned by [`HostChromeRouter::activate_slot`] (`<= 128` bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChromeActivationResult {
    /// Canonical engine command executed cleanly.
    Executed {
        slot_id: &'static str,
        changed: bool,
    },
    /// Host modal dialog opened (or focused).
    DialogOpened {
        slot_id: &'static str,
        dialog: ActiveDialog,
    },
    /// Host viewport/panel toggle updated without mutating the document.
    HostViewToggled { slot_id: &'static str, active: bool },
    /// Native host action requested (file picker or SDI window spawn).
    HostActionRequested {
        slot_id: &'static str,
        action: HostRequestedAction,
    },
    /// Slot is disabled with an engine-localized reason.
    Disabled {
        slot_id: &'static str,
        reason_key: &'static str,
        reason: String,
    },
    /// Command or parameter dispatch returned an error.
    Error {
        slot_id: &'static str,
        message: String,
    },
}

/// Callback sink notified when host-owned view toggles, dialogs, or actions fire.
pub trait ChromeHostCallbacks {
    /// Invoked when `view.ruler`, `view.paragraphMarks`, `view.navigationPane`, or `styles.inspector` toggles.
    fn on_view_toggled(&mut self, _slot_id: &'static str, _active: bool) {}

    /// Invoked when a dialog slot opens (`file.print`, `format.tabs`, `help.about`, etc.).
    fn on_open_dialog(&mut self, _slot_id: &'static str, _dialog: ActiveDialog) {}

    /// Invoked when a host action (`window.newWindow`, file pickers) is requested.
    fn on_host_action(&mut self, _slot_id: &'static str, _action: HostRequestedAction) {}
}

/// No-op implementation of [`ChromeHostCallbacks`].
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopChromeCallbacks;

impl ChromeHostCallbacks for NoopChromeCallbacks {}

/// Projected slot descriptor + localized label + live availability state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectedSlot {
    pub descriptor: &'static SlotDescriptor,
    pub label: String,
    pub tooltip: Option<String>,
    pub state: SlotState,
}

/// Dialog launcher target associated with a Modern Ribbon group footer link button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RibbonDialogLauncherTarget {
    /// Canonical slot ID invoked when clicking the group footer link button.
    pub slot_id: &'static str,
    /// Whether `{ "dialog": true }` must be passed (e.g., `insert.table` -> `ActiveDialog::InsertTable`).
    pub open_dialog_flag: bool,
}

mod project;

mod dialog_slot;
pub(crate) use self::dialog_slot::{
    classic_menu_visible, classic_menu_visible_for_chrome, ribbon_tab_visible,
    ribbon_tab_visible_for_chrome,
};
use self::dialog_slot::{
    collapse_menu_separators, host_enabled_state, is_line_numbers_options_payload,
    is_preload_only_style_dialog_payload, project_classic_item, project_single_ribbon_tab,
    project_single_slot, sync_panel_after_slot_exec, sync_status_after_slot_exec,
    try_always_dialog, try_host_action, try_host_dialog, try_host_view_toggle,
    try_review_panel_or_comment_open,
};
pub use self::dialog_slot::{
    dialog_for_slot, ensure_menu_ellipsis, localized_command_error,
    localized_session_command_error, ribbon_group_dialog_launcher, selection_in_equation,
    slot_opens_dialog_in_menu,
};

/// Projected Ribbon group inside [`ProjectedRibbonTab`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectedRibbonGroup {
    pub id: &'static str,
    pub label: String,
    pub slots: Vec<ProjectedSlot>,
    pub dialog_launcher: Option<ProjectedSlot>,
    pub dialog_launcher_open_flag: bool,
}

/// Projected Modern Word Ribbon tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectedRibbonTab {
    pub id: &'static str,
    pub label: String,
    pub is_backstage: bool,
    pub slots_count: usize,
    pub groups: Vec<ProjectedRibbonGroup>,
}

/// Lightweight visible Ribbon tab metadata without projecting slots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RibbonTabHeader {
    pub id: &'static str,
    pub label: String,
    pub is_backstage: bool,
}

/// Lightweight visible Classic menu header without projecting dropdown items/slots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClassicMenuHeader {
    pub id: &'static str,
    pub label: String,
}

/// Projected item inside a Classic Word 2010 dropdown menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectedClassicMenuItem {
    Slot(ProjectedSlot),
    Separator,
    Submenu {
        label: String,
        items: Vec<ProjectedClassicMenuItem>,
    },
}

/// Projected Classic Word 2010 top-level dropdown menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectedClassicMenu {
    pub id: &'static str,
    pub label: String,
    pub items: Vec<ProjectedClassicMenuItem>,
}

/// Projected Classic Word 2010 icon toolbar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectedClassicToolbar {
    pub id: &'static str,
    pub label: String,
    pub slots: Vec<ProjectedSlot>,
}

/// Single-source router projecting and dispatching Modern Ribbon & Classic Menus/Toolbars slots.
pub struct HostChromeRouter;

pub use rocx_app_core::canvas_interaction::selection_in_table;

#[cfg(test)]
mod tests;
