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

/// Maps a Modern Ribbon `group_id` to its associated dialog-launcher slot, if one exists.
#[must_use]
pub fn ribbon_group_dialog_launcher(group_id: &str) -> Option<RibbonDialogLauncherTarget> {
    let (slot_id, open_dialog_flag) = match group_id {
        "home.clipboard" => ("edit.pasteSpecial", false),
        "home.font" => ("format.font", false),
        "home.paragraph" | "layout.paragraph" => ("format.paragraph", false),
        "home.editing" => ("edit.find", false),
        "insert.tables" => ("insert.table", true),
        "insert.illustrations" | "shape.insert" => ("insert.shape", false),
        "insert.links" => ("insert.hyperlink", false),
        "insert.symbols" | "equation.symbols" => ("insert.symbol", false),
        "insert.forms" => ("form.properties", false),
        "insert.objects" => ("insert.oleObject", false),
        "design.pageBackground" => ("design.pageBorders", false),
        "layout.pageSetup" | "headerFooter.position" => ("layout.pageSetup", false),
        "references.captions" => ("insert.caption", false),
        "references.citations" => ("bibliography.manageSources", false),
        "references.index" => ("insert.index", false),
        "references.master" => ("master.manage", false),
        "review.proofing" => ("tools.spelling", false),
        "review.tracking" => ("review.protectDocument", false),
        "review.compare" => ("compare.documents", false),
        "review.history" => ("version.save_named", false),
        "view.appearance" => ("app.settings", false),
        "table.rowsColumns" | "table.style" => ("table.properties", false),
        "table.merge" => ("table.splitCell", false),
        "table.data" => ("table.sort", false),
        "picture.adjust" => ("image.compress", false),
        "picture.size" => ("image.properties", false),
        "equation.tools" => ("equation.edit", false),
        "shape.style" => ("shape.properties", false),
        "shape.textBox" => ("shape.editText", false),
        "shape.size" => ("shape.resize", false),
        _ => return None,
    };
    Some(RibbonDialogLauncherTarget {
        slot_id,
        open_dialog_flag,
    })
}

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

impl HostChromeRouter {
    /// Resolves live [`SlotState`] for `slot_id` combining engine `slot_state` and desktop host toggles.
    #[must_use]
    pub fn slot_state(
        session: &EditorSession,
        chrome: &DesktopChromeState,
        slot_id: &str,
    ) -> SlotState {
        if !chrome.feature_visibility.is_slot_visible(slot_id) {
            return SlotState {
                enabled: false,
                active: false,
                reason_key: Some("disabledReason.featureHidden"),
                disabled_reason: catalog(session.locale())
                    .translate("disabledReason.featureHidden"),
            };
        }
        match slot_id {
            "view.ruler" => host_enabled_state(chrome.show_ruler),
            "view.paragraphMarks" => host_enabled_state(chrome.show_paragraph_marks),
            "view.navigationPane" => {
                host_enabled_state(chrome.is_panel_open(ActivePanel::Navigation))
            }
            "master.showDocument" => host_enabled_state(chrome.outline_view.show_master_document_tools),
            "styles.inspector" => {
                host_enabled_state(chrome.is_panel_open(ActivePanel::StyleInspector))
            }
            "styles.manage" => {
                let mut state = engine_slot_state(session, slot_id);
                state.active = state.enabled && chrome.is_panel_open(ActivePanel::Styles);
                state
            }
            "review.reviewing_pane" => {
                let mut state = engine_slot_state(session, slot_id);
                state.active = state.enabled && chrome.is_panel_open(ActivePanel::Reviewing);
                state
            }
            "comment.show_pane" => {
                let mut state = engine_slot_state(session, slot_id);
                state.active = state.enabled && chrome.is_panel_open(ActivePanel::Comments);
                state
            }
            "version.history" => {
                let mut state = engine_slot_state(session, slot_id);
                state.active = state.enabled && chrome.is_panel_open(ActivePanel::VersionHistory);
                state
            }
            "file.print" | "file.startScreen" | "file.documentLibrary" | "file.exit"
            | "window.newWindow" | "help.onlineHelp" | "help.howTo" | "help.about"
            | "app.settings" | "tools.fontViewer" | "tools.mailMerge" => host_enabled_state(false),
            "help.checkForUpdates" => {
                if chrome.updates_enabled {
                    host_enabled_state(false)
                } else {
                    SlotState {
                        enabled: false,
                        active: false,
                        reason_key: Some("disabledReason.notWired"),
                        disabled_reason: catalog(session.locale())
                            .translate("disabledReason.notWired"),
                    }
                }
            }
            _ => engine_slot_state(session, slot_id),
        }
    }

    /// Resolves availability state for the Styles pane / Manage Styles template import action.
    #[must_use]
    pub fn import_styles_state(session: &EditorSession) -> SlotState {
        let Ok(cmd) = CommandId::new("style.importFromTemplate") else {
            return SlotState {
                enabled: false,
                active: false,
                reason_key: Some("disabledReason.notWired"),
                disabled_reason: catalog(session.locale()).translate("disabledReason.notWired"),
            };
        };
        let can = session.can_execute(&cmd);
        SlotState {
            enabled: can.enabled,
            active: can.active,
            reason_key: can.reason_key,
            disabled_reason: can.reason,
        }
    }

    /// Returns visible Ribbon tab IDs without projecting slots or translating labels.
    #[must_use]
    pub fn visible_ribbon_tab_ids(session: &EditorSession) -> Vec<&'static str> {
        RIBBON_TABS
            .iter()
            .filter(|tab| ribbon_tab_visible(tab, session))
            .map(|tab| tab.id)
            .collect()
    }

    /// Returns visible Ribbon tab IDs filtered by both context and `chrome.feature_visibility`.
    #[must_use]
    pub fn visible_ribbon_tab_ids_for_chrome(
        session: &EditorSession,
        chrome: &DesktopChromeState,
    ) -> Vec<&'static str> {
        RIBBON_TABS
            .iter()
            .filter(|tab| ribbon_tab_visible_for_chrome(tab, session, chrome))
            .map(|tab| tab.id)
            .collect()
    }

    /// Projects visible Modern Ribbon tabs strictly from `RIBBON_TABS` & `SLOT_REGISTRY`.
    #[must_use]
    pub fn project_ribbon_tabs(
        session: &EditorSession,
        chrome: &DesktopChromeState,
    ) -> Vec<ProjectedRibbonTab> {
        let cat = catalog(session.locale());
        RIBBON_TABS
            .iter()
            .filter(|tab| ribbon_tab_visible_for_chrome(tab, session, chrome))
            .filter_map(|tab| project_single_ribbon_tab(tab, session, chrome, cat))
            .collect()
    }

    /// Returns lightweight visible Ribbon tab headers without projecting tab slots.
    #[must_use]
    pub fn visible_ribbon_tab_headers(session: &EditorSession) -> Vec<RibbonTabHeader> {
        let cat = catalog(session.locale());
        RIBBON_TABS
            .iter()
            .filter(|tab| ribbon_tab_visible(tab, session))
            .map(|tab| RibbonTabHeader {
                id: tab.id,
                label: cat.translate(tab.label_key),
                is_backstage: tab.is_backstage,
            })
            .collect()
    }

    /// Returns lightweight visible Ribbon tab headers filtered by context and `chrome.feature_visibility`.
    #[must_use]
    pub fn visible_ribbon_tab_headers_for_chrome(
        session: &EditorSession,
        chrome: &DesktopChromeState,
    ) -> Vec<RibbonTabHeader> {
        let cat = catalog(session.locale());
        RIBBON_TABS
            .iter()
            .filter(|tab| ribbon_tab_visible_for_chrome(tab, session, chrome))
            .map(|tab| RibbonTabHeader {
                id: tab.id,
                label: cat.translate(tab.label_key),
                is_backstage: tab.is_backstage,
            })
            .collect()
    }

    /// Projects only the single visible Ribbon tab matching `tab_id`.
    #[must_use]
    pub fn project_ribbon_tab(
        session: &EditorSession,
        chrome: &DesktopChromeState,
        tab_id: &str,
    ) -> Option<ProjectedRibbonTab> {
        let tab = RIBBON_TABS
            .iter()
            .find(|t| t.id == tab_id && ribbon_tab_visible_for_chrome(t, session, chrome))?;
        let cat = catalog(session.locale());
        project_single_ribbon_tab(tab, session, chrome, cat)
    }

    /// Projects a single slot by `slot_id` with localized label and live availability state.
    #[must_use]
    pub fn project_slot(
        session: &EditorSession,
        chrome: &DesktopChromeState,
        slot_id: &str,
    ) -> Option<ProjectedSlot> {
        if !chrome.feature_visibility.is_slot_visible(slot_id) {
            return None;
        }
        let cat = catalog(session.locale());
        project_single_slot(slot_id, session, chrome, cat)
    }

    /// Projects the user-customized Quick Access Toolbar slots validated against `SLOT_REGISTRY`.
    #[must_use]
    pub fn project_qat_slots(
        session: &EditorSession,
        chrome: &DesktopChromeState,
    ) -> Vec<ProjectedSlot> {
        let cat = catalog(session.locale());
        sanitize_qat_slots(&chrome.qat_slots)
            .into_iter()
            .filter(|id| chrome.feature_visibility.is_slot_visible(id))
            .filter_map(|id| project_single_slot(&id, session, chrome, cat))
            .collect()
    }

    /// Returns lightweight visible Classic menu bar headers without projecting menu slots.
    #[must_use]
    pub fn visible_classic_menu_headers(session: &EditorSession) -> Vec<ClassicMenuHeader> {
        let cat = catalog(session.locale());
        CLASSIC_MENUS
            .iter()
            .filter(|menu| classic_menu_visible(menu))
            .map(|menu| ClassicMenuHeader {
                id: menu.id,
                label: cat.translate(menu.label_key),
            })
            .collect()
    }

    /// Returns lightweight visible Classic menu bar headers filtered by `chrome.feature_visibility`.
    #[must_use]
    pub fn visible_classic_menu_headers_for_chrome(
        session: &EditorSession,
        chrome: &DesktopChromeState,
    ) -> Vec<ClassicMenuHeader> {
        let cat = catalog(session.locale());
        CLASSIC_MENUS
            .iter()
            .filter(|menu| classic_menu_visible_for_chrome(menu, chrome))
            .map(|menu| ClassicMenuHeader {
                id: menu.id,
                label: cat.translate(menu.label_key),
            })
            .collect()
    }

    /// Projects only the single visible Classic menu at `idx`.
    #[must_use]
    pub fn project_classic_menu_at(
        session: &EditorSession,
        chrome: &DesktopChromeState,
        idx: usize,
    ) -> Option<ProjectedClassicMenu> {
        let menu = CLASSIC_MENUS
            .iter()
            .filter(|menu| classic_menu_visible_for_chrome(menu, chrome))
            .nth(idx)?;
        let cat = catalog(session.locale());
        let raw_items: Vec<ProjectedClassicMenuItem> = menu
            .items
            .iter()
            .filter_map(|item| project_classic_item(item, session, chrome, cat))
            .collect();
        let items = collapse_menu_separators(raw_items);
        if items.is_empty() {
            return None;
        }
        Some(ProjectedClassicMenu {
            id: menu.id,
            label: cat.translate(menu.label_key),
            items,
        })
    }

    /// Projects Classic Word 2010 dropdown menus strictly from `CLASSIC_MENUS` & `SLOT_REGISTRY`.
    #[must_use]
    pub fn project_classic_menus(
        session: &EditorSession,
        chrome: &DesktopChromeState,
    ) -> Vec<ProjectedClassicMenu> {
        let cat = catalog(session.locale());
        CLASSIC_MENUS
            .iter()
            .filter(|menu| classic_menu_visible_for_chrome(menu, chrome))
            .filter_map(|menu| {
                let raw_items: Vec<ProjectedClassicMenuItem> = menu
                    .items
                    .iter()
                    .filter_map(|item| project_classic_item(item, session, chrome, cat))
                    .collect();
                let items = collapse_menu_separators(raw_items);
                if items.is_empty() {
                    return None;
                }
                Some(ProjectedClassicMenu {
                    id: menu.id,
                    label: cat.translate(menu.label_key),
                    items,
                })
            })
            .collect()
    }

    fn build_projected_classic_toolbar(
        tb: &rocx_commands::ClassicToolbar,
        session: &EditorSession,
        chrome: &DesktopChromeState,
        cat: &rocx_i18n::Catalog,
    ) -> ProjectedClassicToolbar {
        let slot_ids =
            crate::ui::toolbar_layout::resolve_toolbar_slots(tb.id, &chrome.toolbar_layouts);
        ProjectedClassicToolbar {
            id: tb.id,
            label: cat.translate(tb.label_key),
            slots: slot_ids
                .into_iter()
                .filter(|id| chrome.feature_visibility.is_slot_visible(id))
                .filter_map(|id| project_single_slot(id, session, chrome, cat))
                .collect(),
        }
    }

    /// Projects only the currently visible Classic toolbars, skipping hidden toolbars before slot checks
    /// and applying any customized slot order or visibility overrides in `chrome.toolbar_layouts`.
    #[must_use]
    pub fn project_visible_classic_toolbars(
        session: &EditorSession,
        chrome: &DesktopChromeState,
    ) -> Vec<ProjectedClassicToolbar> {
        let cat = catalog(session.locale());
        CLASSIC_TOOLBARS
            .iter()
            .filter(|tb| chrome.feature_visibility.is_classic_toolbar_visible(tb.id))
            .filter(|tb| match tb.id {
                "standard" => chrome.show_classic_standard_toolbar,
                "formatting" => chrome.show_classic_formatting_toolbar,
                "reviewing" => chrome.show_classic_reviewing_toolbar,
                _ => false,
            })
            .map(|tb| Self::build_projected_classic_toolbar(tb, session, chrome, cat))
            .filter(|tb| !tb.slots.is_empty())
            .collect()
    }

    /// Projects Classic Word 2010 toolbars strictly from `CLASSIC_TOOLBARS` & `SLOT_REGISTRY`,
    /// applying any customized slot order or visibility overrides in `chrome.toolbar_layouts`.
    #[must_use]
    pub fn project_classic_toolbars(
        session: &EditorSession,
        chrome: &DesktopChromeState,
    ) -> Vec<ProjectedClassicToolbar> {
        let cat = catalog(session.locale());
        CLASSIC_TOOLBARS
            .iter()
            .filter(|tb| chrome.feature_visibility.is_classic_toolbar_visible(tb.id))
            .map(|tb| Self::build_projected_classic_toolbar(tb, session, chrome, cat))
            .collect()
    }

    /// Activates `slot_id` through the unified router, firing engine commands or host callbacks.
    pub fn activate_slot(
        state: &mut DocumentWindowState,
        slot_id: &str,
        value: Option<Value>,
        callbacks: &mut dyn ChromeHostCallbacks,
    ) -> ChromeActivationResult {
        let desc_id = slot_descriptor(slot_id).map_or("", |d| d.id);
        if !desc_id.is_empty() && !state.chrome.feature_visibility.is_slot_visible(desc_id) {
            return ChromeActivationResult::Disabled {
                slot_id: desc_id,
                reason_key: "disabledReason.featureHidden",
                reason: catalog(state.session.locale()).translate("disabledReason.featureHidden"),
            };
        }
        let slot_st = Self::slot_state(&state.session, &state.chrome, slot_id);
        let explicit_lock_toggle = desc_id == "master.toggleLock"
            && value.as_ref().is_some_and(|v| v.get("relId").is_some())
            && CommandId::new("master.setSubDocumentLock")
                .is_ok_and(|cid| state.session.can_execute(&cid).enabled);
        if !slot_st.enabled && !explicit_lock_toggle {
            return ChromeActivationResult::Disabled {
                slot_id: desc_id,
                reason_key: slot_st.reason_key.unwrap_or("disabledReason.notWired"),
                reason: slot_st.disabled_reason,
            };
        }
        if let Some(res) = try_host_view_toggle(state, desc_id, callbacks) {
            return res;
        }
        if desc_id == "master.insertSubDocument"
            && value
                .as_ref()
                .is_none_or(|v| v.get("targetPath").is_none())
        {
            callbacks.on_host_action(desc_id, HostRequestedAction::InsertMasterSubDocument);
            return ChromeActivationResult::HostActionRequested {
                slot_id: desc_id,
                action: HostRequestedAction::InsertMasterSubDocument,
            };
        }
        if desc_id == "insert.table"
            && value
                .as_ref()
                .and_then(|v| v.get("dialog"))
                .and_then(Value::as_bool)
                == Some(true)
        {
            state.chrome.active_dialog = ActiveDialog::InsertTable;
            callbacks.on_open_dialog(desc_id, ActiveDialog::InsertTable);
            return ChromeActivationResult::DialogOpened {
                slot_id: desc_id,
                dialog: ActiveDialog::InsertTable,
            };
        }
        if value.is_none()
            || is_preload_only_style_dialog_payload(desc_id, value.as_ref())
            || is_line_numbers_options_payload(desc_id, value.as_ref())
        {
            if let Some(res) = try_review_panel_or_comment_open(state, desc_id, callbacks) {
                return res;
            }
            if let Some(res) = try_host_action(state, desc_id, callbacks) {
                return res;
            }
            if let Some(res) = try_host_dialog(state, desc_id, callbacks) {
                return res;
            }
        }
        if let Some(res) = try_always_dialog(state, desc_id, callbacks) {
            return res;
        }
        match execute_slot(&mut state.session, desc_id, value) {
            Ok(outcome) => {
                state.sync_chrome_from_session();
                sync_panel_after_slot_exec(state, desc_id);
                sync_status_after_slot_exec(state, desc_id, &outcome.data);
                ChromeActivationResult::Executed {
                    slot_id: desc_id,
                    changed: outcome.changed,
                }
            }
            Err(err) => ChromeActivationResult::Error {
                slot_id: desc_id,
                message: localized_session_command_error(&state.session, desc_id, &err),
            },
        }
    }
}

fn session_selection_touches_locked_subdoc(session: &EditorSession) -> bool {
    if !session.is_master_expanded() || !matches!(session.selection().story(), StoryScope::Body) {
        return false;
    }
    let ordered = session.ordered_selection();
    session
        .owning_subdoc_for_node(ordered.start.paragraph_id)
        .is_some_and(|e| e.locked)
        || session
            .owning_subdoc_for_node(ordered.end.paragraph_id)
            .is_some_and(|e| e.locked)
}

/// Formats `err` using master-document locked/unsaved diagnostics when applicable,
/// falling back to [`localized_command_error`].
#[must_use]
pub fn localized_session_command_error(
    session: &EditorSession,
    slot_or_cmd: &str,
    err: &rocx_commands::CommandError,
) -> String {
    if matches!(
        err,
        rocx_commands::CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
    ) && !session.is_viewing_mode()
        && (slot_or_cmd.starts_with("master.") || session_selection_touches_locked_subdoc(session))
    {
        return catalog(session.locale()).translate("dialogs.masterDocument.subdocLockedError");
    }
    if slot_or_cmd.starts_with("master.")
        && err
            .to_string()
            .to_ascii_lowercase()
            .contains("unsaved changes")
    {
        return catalog(session.locale()).translate("dialogs.masterDocument.unsavedSubdocsError");
    }
    localized_command_error(session.locale(), err)
}

/// Formats `err` using its localized `rocx-i18n` disabled-reason key when available.
#[must_use]
pub fn localized_command_error(
    locale: rocx_i18n::Locale,
    err: &rocx_commands::CommandError,
) -> String {
    err.disabled_reason_key()
        .map(|key| rocx_i18n::catalog(locale).translate(key))
        .filter(|msg| !msg.starts_with("??") && !msg.trim().is_empty())
        .unwrap_or_else(|| err.to_string())
}

fn host_enabled_state(active: bool) -> SlotState {
    SlotState {
        enabled: true,
        active,
        reason_key: None,
        disabled_reason: String::new(),
    }
}

pub(crate) fn classic_menu_visible(_menu: &ClassicMenu) -> bool {
    true
}

fn classic_item_has_visible_slot(item: &ClassicMenuItem, chrome: &DesktopChromeState) -> bool {
    match item {
        ClassicMenuItem::Slot(id) => {
            slot_descriptor(id).is_some() && chrome.feature_visibility.is_slot_visible(id)
        }
        ClassicMenuItem::Separator => false,
        ClassicMenuItem::Submenu { items, .. } => items
            .iter()
            .any(|child| classic_item_has_visible_slot(child, chrome)),
    }
}

pub(crate) fn classic_menu_visible_for_chrome(
    menu: &ClassicMenu,
    chrome: &DesktopChromeState,
) -> bool {
    menu.items
        .iter()
        .any(|item| classic_item_has_visible_slot(item, chrome))
}

pub(crate) fn ribbon_tab_visible(tab: &RibbonTab, session: &EditorSession) -> bool {
    match tab.context {
        None => true,
        Some(ContextKind::Table) => selection_in_table(session),
        Some(ContextKind::Picture) => {
            session.selection().selected_drawing().is_some()
                && !rocx_commands::selected_drawing_is_shape(session)
                && !rocx_commands::selected_drawing_is_smartart(session)
                && !rocx_commands::selected_drawing_is_media_or_ole(session)
        }
        Some(ContextKind::HeaderFooter) => {
            matches!(session.selection().story(), StoryScope::HeaderFooter { .. })
        }
        Some(ContextKind::Equation) => selection_in_equation(session),
        Some(ContextKind::Shape) => rocx_commands::selected_drawing_is_shape(session),
    }
}

pub(crate) fn ribbon_tab_visible_for_chrome(
    tab: &RibbonTab,
    session: &EditorSession,
    chrome: &DesktopChromeState,
) -> bool {
    if !ribbon_tab_visible(tab, session) {
        return false;
    }
    if tab.is_backstage {
        return true;
    }
    tab.groups.iter().any(|grp| {
        grp.slots.iter().any(|id| {
            slot_descriptor(id).is_some() && chrome.feature_visibility.is_slot_visible(id)
        })
    })
}

/// Returns `true` when the active selection sits inside a paragraph containing an OMML equation.
#[must_use]
pub fn selection_in_equation(session: &EditorSession) -> bool {
    let ordered = session.ordered_selection();
    if session
        .find_part_element(&ordered.start.part_id, ordered.start.paragraph_id)
        .is_some_and(elem_contains_omml)
    {
        return true;
    }
    ordered.end.paragraph_id != ordered.start.paragraph_id
        && session
            .find_part_element(&ordered.end.part_id, ordered.end.paragraph_id)
            .is_some_and(elem_contains_omml)
}

fn elem_contains_omml(root: &OoxmlElement) -> bool {
    let mut stack = vec![root];
    while let Some(elem) = stack.pop() {
        if elem.namespace == XmlNamespace::Omml
            && matches!(elem.local_name.as_ref(), "oMath" | "oMathPara")
        {
            return true;
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    false
}

pub use rocx_app_core::canvas_interaction::selection_in_table;

fn project_single_ribbon_tab(
    tab: &RibbonTab,
    session: &EditorSession,
    chrome: &DesktopChromeState,
    cat: &Catalog,
) -> Option<ProjectedRibbonTab> {
    let groups: Vec<ProjectedRibbonGroup> = tab
        .groups
        .iter()
        .filter_map(|grp| {
            let slots: Vec<ProjectedSlot> = grp
                .slots
                .iter()
                .filter(|id| chrome.feature_visibility.is_slot_visible(id))
                .filter_map(|id| project_single_slot(id, session, chrome, cat))
                .collect();
            if slots.is_empty() {
                return None;
            }
            let launcher_target = ribbon_group_dialog_launcher(grp.id)
                .filter(|t| chrome.feature_visibility.is_slot_visible(t.slot_id));
            let dialog_launcher =
                launcher_target.and_then(|t| project_single_slot(t.slot_id, session, chrome, cat));
            Some(ProjectedRibbonGroup {
                id: grp.id,
                label: cat.translate(grp.label_key),
                slots,
                dialog_launcher,
                dialog_launcher_open_flag: launcher_target.is_some_and(|t| t.open_dialog_flag),
            })
        })
        .collect();
    if groups.is_empty() && !tab.is_backstage {
        return None;
    }
    let slots_count = groups.iter().map(|g| g.slots.len()).sum();
    Some(ProjectedRibbonTab {
        id: tab.id,
        label: cat.translate(tab.label_key),
        is_backstage: tab.is_backstage,
        slots_count,
        groups,
    })
}

fn collapse_menu_separators(items: Vec<ProjectedClassicMenuItem>) -> Vec<ProjectedClassicMenuItem> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let is_sep = matches!(item, ProjectedClassicMenuItem::Separator);
        if is_sep
            && (out.is_empty() || matches!(out.last(), Some(ProjectedClassicMenuItem::Separator)))
        {
            continue;
        }
        out.push(item);
    }
    while matches!(out.last(), Some(ProjectedClassicMenuItem::Separator)) {
        out.pop();
    }
    out
}

fn project_classic_item(
    item: &ClassicMenuItem,
    session: &EditorSession,
    chrome: &DesktopChromeState,
    cat: &Catalog,
) -> Option<ProjectedClassicMenuItem> {
    match item {
        ClassicMenuItem::Slot(id) => {
            if *id == "help.checkForUpdates" && !chrome.updates_enabled {
                return None;
            }
            if !chrome.feature_visibility.is_slot_visible(id) {
                return None;
            }
            project_single_slot(id, session, chrome, cat).map(ProjectedClassicMenuItem::Slot)
        }
        ClassicMenuItem::Separator => Some(ProjectedClassicMenuItem::Separator),
        ClassicMenuItem::Submenu { label_key, items } => {
            let raw_items: Vec<ProjectedClassicMenuItem> = items
                .iter()
                .filter_map(|child| project_classic_item(child, session, chrome, cat))
                .collect();
            let projected_items = collapse_menu_separators(raw_items);
            if projected_items.is_empty() {
                return None;
            }
            Some(ProjectedClassicMenuItem::Submenu {
                label: cat.translate(label_key),
                items: projected_items,
            })
        }
    }
}

fn project_single_slot(
    slot_id: &str,
    session: &EditorSession,
    chrome: &DesktopChromeState,
    cat: &Catalog,
) -> Option<ProjectedSlot> {
    let desc = slot_descriptor(slot_id)?;
    let state = HostChromeRouter::slot_state(session, chrome, desc.id);
    let label = cat.translate(desc.label_key);
    let tooltip = desc.tooltip_key.map(|key| cat.translate(key));
    Some(ProjectedSlot {
        descriptor: desc,
        label,
        tooltip,
        state,
    })
}

fn try_host_view_toggle(
    state: &mut DocumentWindowState,
    slot_id: &'static str,
    callbacks: &mut dyn ChromeHostCallbacks,
) -> Option<ChromeActivationResult> {
    let active = match slot_id {
        "view.ruler" => {
            state.chrome.show_ruler = !state.chrome.show_ruler;
            state.chrome.show_ruler
        }
        "view.paragraphMarks" => {
            state.chrome.show_paragraph_marks = !state.chrome.show_paragraph_marks;
            state.chrome.show_paragraph_marks
        }
        "view.navigationPane" => state.toggle_panel_in_dock(ActivePanel::Navigation, None),
        "styles.inspector" => state.toggle_panel_in_dock(ActivePanel::StyleInspector, None),
        "master.showDocument" => {
            state.chrome.outline_view.toggle_master_document_tools();
            state.chrome.outline_view.show_master_document_tools
        }
        _ => return None,
    };
    callbacks.on_view_toggled(slot_id, active);
    Some(ChromeActivationResult::HostViewToggled { slot_id, active })
}

fn try_review_panel_or_comment_open(
    state: &mut DocumentWindowState,
    slot_id: &'static str,
    callbacks: &mut dyn ChromeHostCallbacks,
) -> Option<ChromeActivationResult> {
    let active = match slot_id {
        "review.reviewing_pane" => state.toggle_panel_in_dock(ActivePanel::Reviewing, None),
        "comment.show_pane" => state.toggle_panel_in_dock(ActivePanel::Comments, None),
        "version.history" => state.toggle_panel_in_dock(ActivePanel::VersionHistory, None),
        "comment.new" => {
            state.open_panel_preserving_existing_slot(ActivePanel::Comments);
            true
        }
        _ => return None,
    };
    callbacks.on_view_toggled(slot_id, active);
    Some(ChromeActivationResult::HostViewToggled { slot_id, active })
}

fn sync_panel_after_slot_exec(state: &mut DocumentWindowState, slot_id: &str) {
    match slot_id {
        "review.reviewing_pane" => {
            if state.session.reviewing_pane_open() {
                state.open_panel_preserving_existing_slot(ActivePanel::Reviewing);
            } else {
                let _ = state.close_panel(ActivePanel::Reviewing);
            }
        }
        "comment.show_pane" => {
            if state.session.comments_pane_open() {
                state.open_panel_preserving_existing_slot(ActivePanel::Comments);
            } else {
                let _ = state.close_panel(ActivePanel::Comments);
            }
        }
        "version.history" => {
            if state.session.version_history_pane_open() {
                state.open_panel_preserving_existing_slot(ActivePanel::VersionHistory);
            } else {
                let _ = state.close_panel(ActivePanel::VersionHistory);
            }
        }
        _ => {}
    }
}

fn sync_status_after_slot_exec(state: &mut DocumentWindowState, slot_id: &str, data: &Value) {
    if slot_id != "form.validateAll" {
        return;
    }
    let cat = catalog(state.session.locale());
    let valid = data.get("valid").and_then(Value::as_bool).unwrap_or(false);
    if valid {
        let count = data
            .get("totalControls")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .to_string();
        let msg = cat
            .format("forms.validatePassed", &[("count", count.as_str())])
            .unwrap_or_else(|_| cat.translate("forms.validatePassed"));
        state.chrome.last_status_banner = Some(msg);
        return;
    }
    let count = data
        .get("errorCount")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .to_string();
    let first = data
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .map_or_else(String::new, |err| {
            let alias = err.get("alias").and_then(Value::as_str).unwrap_or("");
            let message = err.get("message").and_then(Value::as_str).unwrap_or("");
            if alias.is_empty() {
                message.to_owned()
            } else if message.is_empty() {
                alias.to_owned()
            } else {
                format!("{alias}: {message}")
            }
        });
    let msg = cat
        .format(
            "forms.validateErrors",
            &[("count", count.as_str()), ("first", first.as_str())],
        )
        .unwrap_or_else(|_| cat.translate("forms.validateErrors"));
    state.chrome.last_status_banner = Some(msg);
}

fn try_host_action(
    state: &DocumentWindowState,
    slot_id: &'static str,
    callbacks: &mut dyn ChromeHostCallbacks,
) -> Option<ChromeActivationResult> {
    let action = match slot_id {
        "window.newWindow" => HostRequestedAction::NewWindow,
        "file.startScreen" => HostRequestedAction::StartScreen,
        "file.documentLibrary" => HostRequestedAction::DocumentLibrary,
        "file.exit" => HostRequestedAction::Exit,
        "file.open" => HostRequestedAction::OpenFile,
        "file.newFromTemplate" => HostRequestedAction::NewFromTemplate,
        "file.save" if state.session.requires_save_as() => HostRequestedAction::SaveAs,
        "file.saveAs" => HostRequestedAction::SaveAs,
        "file.exportMarkdown" => HostRequestedAction::ExportMarkdown,
        "file.exportOdt" => HostRequestedAction::ExportOdt,
        "file.exportFodt" => HostRequestedAction::ExportFodt,
        "file.exportHwpx" => HostRequestedAction::ExportHwpx,
        "file.exportRtf" => HostRequestedAction::ExportRtf,
        "file.exportTxt" => HostRequestedAction::ExportTxt,
        "file.exportHtml" => HostRequestedAction::ExportHtml,
        "file.exportEpub" => HostRequestedAction::ExportEpub,
        "file.exportPdf" => HostRequestedAction::ExportPdf,
        "insert.image" => HostRequestedAction::InsertImage,
        "index.applyConcordance" => HostRequestedAction::ApplyConcordance,
        "help.onlineHelp" => HostRequestedAction::OpenOnlineHelp,
        "help.howTo" => HostRequestedAction::OpenHowToHelp,
        "help.checkForUpdates" => HostRequestedAction::CheckForUpdates,
        _ => return None,
    };
    callbacks.on_host_action(slot_id, action);
    Some(ChromeActivationResult::HostActionRequested { slot_id, action })
}

fn try_always_dialog(
    state: &mut DocumentWindowState,
    slot_id: &'static str,
    callbacks: &mut dyn ChromeHostCallbacks,
) -> Option<ChromeActivationResult> {
    let dialog = match slot_id {
        "file.print" => ActiveDialog::Print,
        "help.about" => ActiveDialog::About,
        "app.settings" => ActiveDialog::Settings,
        "tools.fontViewer" => ActiveDialog::FontViewer,
        "tools.mailMerge" => ActiveDialog::MailMerge,
        _ => return None,
    };
    state.chrome.active_dialog = dialog;
    callbacks.on_open_dialog(slot_id, dialog);
    Some(ChromeActivationResult::DialogOpened { slot_id, dialog })
}

fn is_preload_only_style_dialog_payload(slot_id: &str, value: Option<&Value>) -> bool {
    matches!(
        slot_id,
        "styles.modify" | "table.editTableStyle" | "table.style"
    ) && value.is_some_and(|v| {
        v.as_object()
            .is_some_and(|map| map.len() == 1 && map.get("styleId").is_some_and(Value::is_string))
    })
}

fn is_line_numbers_options_payload(slot_id: &str, value: Option<&Value>) -> bool {
    slot_id == "layout.lineNumbers"
        && value.is_some_and(|v| {
            v.as_str() == Some("options")
                || v.get("mode").and_then(Value::as_str) == Some("options")
        })
}

fn try_host_dialog(
    state: &mut DocumentWindowState,
    slot_id: &'static str,
    callbacks: &mut dyn ChromeHostCallbacks,
) -> Option<ChromeActivationResult> {
    let dialog = dialog_for_slot(slot_id)?;
    state.chrome.active_dialog = dialog;
    callbacks.on_open_dialog(slot_id, dialog);
    Some(ChromeActivationResult::DialogOpened { slot_id, dialog })
}

/// Returns `true` when invoking `slot_id` from a menu opens a modal dialog or native file picker.
#[must_use]
pub fn slot_opens_dialog_in_menu(slot_id: &str) -> bool {
    if slot_id == "layout.lineNumbers" {
        return false;
    }
    dialog_for_slot(slot_id).is_some()
        || matches!(
            slot_id,
            "file.print"
                | "help.checkForUpdates"
                | "help.about"
                | "app.settings"
                | "tools.fontViewer"
                | "tools.mailMerge"
                | "file.open"
                | "file.newFromTemplate"
                | "file.saveAs"
                | "file.exportMarkdown"
                | "file.exportOdt"
                | "file.exportFodt"
                | "file.exportHwpx"
                | "file.exportRtf"
                | "file.exportTxt"
                | "file.exportHtml"
                | "file.exportEpub"
                | "file.exportPdf"
                | "insert.image"
                | "index.applyConcordance"
                | "master.insertSubDocument"
        )
}

/// Ensures a menu item label that opens a dialog ends with a Unicode ellipsis (`…`).
#[must_use]
pub fn ensure_menu_ellipsis(label: String) -> String {
    let trimmed = label.trim_end();
    if trimmed.ends_with('…') {
        return trimmed.to_owned();
    }
    if let Some(prefix) = trimmed.strip_suffix("...") {
        return format!("{prefix}…");
    }
    format!("{trimmed}…")
}

/// Maps a canonical host slot identifier to its corresponding desktop modal dialog, if any.
#[must_use]
pub fn dialog_for_slot(slot_id: &str) -> Option<ActiveDialog> {
    Some(match slot_id {
        "format.font" => ActiveDialog::Font,
        "format.paragraph" => ActiveDialog::Paragraph,
        "format.tabs" => ActiveDialog::Tabs,
        "format.bordersAndShading" => ActiveDialog::BordersAndShading,
        "paragraph.multilevelList" => ActiveDialog::MultilevelList,
        "layout.pageSetup" => ActiveDialog::PageSetup,
        "layout.lineNumbers" => ActiveDialog::LineNumbers,
        "layout.hyphenation" => ActiveDialog::Hyphenation,
        "design.pageBorders" => ActiveDialog::PageBorders,
        "table.properties" => ActiveDialog::TableProperties,
        "table.splitCell" => ActiveDialog::SplitCell,
        "table.style" | "table.editTableStyle" => ActiveDialog::TableStyle,
        "table.formula" => ActiveDialog::TableFormula,
        "table.sort" => ActiveDialog::TableSort,
        "table.convertTextToTable" => ActiveDialog::ConvertTextTable {
            table_to_text: false,
        },
        "table.convertTableToText" => ActiveDialog::ConvertTextTable {
            table_to_text: true,
        },
        "image.properties" => ActiveDialog::ImageProperties,
        "image.crop" => ActiveDialog::ImageCrop,
        "image.resize" => ActiveDialog::ImageResize,
        "shape.resize" => ActiveDialog::ShapeResize,
        "image.compress" => ActiveDialog::CompressImage,
        "insert.shape" => ActiveDialog::InsertShape,
        "insert.smartArt" => ActiveDialog::SmartArt,
        "insert.barcode" => ActiveDialog::InsertBarcode,
        "insert.oleObject" | "insert.media" => ActiveDialog::InsertMediaOle,
        "shape.properties" | "shape.editText" | "shape.linkTextBox" => {
            ActiveDialog::ShapeProperties
        }
        "insert.contentControl" | "form.properties" => ActiveDialog::ContentControl,
        "insert.hyperlink" => ActiveDialog::Hyperlink,
        "insert.bookmark" => ActiveDialog::Bookmark,
        "insert.caption" => ActiveDialog::Caption,
        "insert.tableOfFigures" => ActiveDialog::TableOfFigures,
        "insert.crossReference" => ActiveDialog::CrossReference,
        "insert.markIndexEntry" => ActiveDialog::MarkIndexEntry,
        "insert.markTcEntry" => ActiveDialog::MarkTocEntry,
        "insert.index" => ActiveDialog::InsertIndex,
        "bibliography.manageSources" => ActiveDialog::ManageSources,
        "bibliography.insertCitation" => ActiveDialog::InsertCitation,
        "master.manage" => ActiveDialog::MasterDocument,
        "master.convertToMaster" => ActiveDialog::ConvertToMasterDocument,
        "master.applyTemplateToAll" => ActiveDialog::MasterApplyTemplate,
        "insert.equation"
        | "equation.edit"
        | "equation.fraction"
        | "equation.sqrt"
        | "equation.integral"
        | "equation.sum"
        | "equation.matrix"
        | "equation.brackets"
        | "equation.superscript"
        | "equation.subscript" => ActiveDialog::Equation,
        "insert.watermark" => ActiveDialog::Watermark,
        "edit.find" => ActiveDialog::FindReplace { replace: false },
        "edit.replace" => ActiveDialog::FindReplace { replace: true },
        "edit.pasteSpecial" => ActiveDialog::PasteSpecial,
        "edit.goTo" => ActiveDialog::GoTo,
        "insert.symbol" => ActiveDialog::InsertSymbol,
        "insert.dropCap" => ActiveDialog::DropCap,
        "file.properties" => ActiveDialog::DocumentProperties,
        "file.exportMulti" => ActiveDialog::BatchExport,
        "app.settings" => ActiveDialog::Settings,
        "tools.wordCount" => ActiveDialog::WordCount,
        "tools.spelling" => ActiveDialog::Spelling,
        "tools.compliance" => ActiveDialog::Compliance,
        "tools.languagesOverview" => ActiveDialog::LanguagesOverview,
        "tools.thesaurus" => ActiveDialog::Thesaurus,
        "tools.dictionaries" => ActiveDialog::Settings,
        "tools.language" => ActiveDialog::Language,
        "tools.fontViewer" => ActiveDialog::FontViewer,
        "tools.mailMerge" => ActiveDialog::MailMerge,
        "styles.new" => ActiveDialog::NewStyle,
        "styles.modify" => ActiveDialog::ModifyStyle,
        "styles.manage" => ActiveDialog::ManageStyles,
        "compare.documents" => ActiveDialog::CompareDocuments,
        "review.merge" => ActiveDialog::MergeDocuments,
        "review.inspectPrivacy" => ActiveDialog::PrivacyInspector,
        "review.redact" => ActiveDialog::Redaction,
        "version.save_named" => ActiveDialog::SaveNamedVersion,
        "review.protectDocument" => ActiveDialog::ProtectDocument,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use rocx_commands::{EditorSession, SessionConfig, SlotState};
    use rocx_store::TemplateUpdateOutcome;

    use super::{
        ChromeActivationResult, ChromeHostCallbacks, HostChromeRouter, HostRequestedAction,
        ProjectedClassicMenuItem,
    };
    use crate::profile::{DesktopSettings, ProfilePaths, ProfilePathsDesktopExt as _};
    use crate::state::{ActiveDialog, ActivePanel, DocumentWindowState};

    #[derive(Default)]
    struct RecordingCallbacks {
        view_toggles: Vec<(&'static str, bool)>,
        dialogs: Vec<(&'static str, ActiveDialog)>,
        host_actions: Vec<(&'static str, HostRequestedAction)>,
    }

    impl ChromeHostCallbacks for RecordingCallbacks {
        fn on_view_toggled(&mut self, slot_id: &'static str, active: bool) {
            self.view_toggles.push((slot_id, active));
        }

        fn on_open_dialog(&mut self, slot_id: &'static str, dialog: ActiveDialog) {
            self.dialogs.push((slot_id, dialog));
        }

        fn on_host_action(&mut self, slot_id: &'static str, action: HostRequestedAction) {
            self.host_actions.push((slot_id, action));
        }
    }

    fn collect_menu_slots(
        items: &[ProjectedClassicMenuItem],
        out: &mut BTreeMap<String, SlotState>,
    ) {
        for item in items {
            match item {
                ProjectedClassicMenuItem::Slot(slot) => {
                    out.insert(slot.descriptor.id.to_owned(), slot.state.clone());
                }
                ProjectedClassicMenuItem::Separator => {}
                ProjectedClassicMenuItem::Submenu { items, .. } => {
                    collect_menu_slots(items, out);
                }
            }
        }
    }

    fn collect_ribbon_and_classic_slots(
        state: &DocumentWindowState,
    ) -> (BTreeMap<String, SlotState>, BTreeMap<String, SlotState>) {
        let ribbon = HostChromeRouter::project_ribbon_tabs(&state.session, &state.chrome);
        let menus = HostChromeRouter::project_classic_menus(&state.session, &state.chrome);
        let toolbars = HostChromeRouter::project_classic_toolbars(&state.session, &state.chrome);

        // Both Modern Ribbon and Classic Menu projections include the Review tab/menu.
        assert!(ribbon.iter().any(|t| t.id.eq_ignore_ascii_case("review")));
        assert!(menus.iter().any(|m| m.id.eq_ignore_ascii_case("review")));

        let mut ribbon_slots = BTreeMap::new();
        for tab in &ribbon {
            for grp in &tab.groups {
                for slot in &grp.slots {
                    ribbon_slots.insert(slot.descriptor.id.to_owned(), slot.state.clone());
                }
            }
        }
        let mut classic_slots = BTreeMap::new();
        for menu in &menus {
            collect_menu_slots(&menu.items, &mut classic_slots);
        }
        for tb in &toolbars {
            for slot in &tb.slots {
                classic_slots.insert(slot.descriptor.id.to_owned(), slot.state.clone());
            }
        }
        (ribbon_slots, classic_slots)
    }

    fn assert_design_slots_enabled_and_wired(
        state: &mut DocumentWindowState,
        ribbon_slots: &BTreeMap<String, SlotState>,
        classic_slots: &BTreeMap<String, SlotState>,
    ) {
        for (design_slot, preset) in [
            ("design.themes", "Facet"),
            ("design.colors", "Ion"),
            ("design.fonts", "Organic"),
        ] {
            let st = ribbon_slots
                .get(design_slot)
                .expect("design slot in ribbon");
            let cls = classic_slots
                .get(design_slot)
                .expect("design slot in classic menus");
            assert!(st.enabled, "{design_slot} should be enabled");
            assert_eq!(st, cls, "design parity mismatch for `{design_slot}`");
            let mut cb = RecordingCallbacks::default();
            let res = HostChromeRouter::activate_slot(
                state,
                design_slot,
                Some(serde_json::Value::String(preset.to_owned())),
                &mut cb,
            );
            assert!(matches!(
                res,
                ChromeActivationResult::Executed { changed: true, .. }
            ));
        }
    }

    fn assert_host_callbacks_fire(state: &mut DocumentWindowState) {
        let mut cb = RecordingCallbacks::default();
        assert!(matches!(
            HostChromeRouter::activate_slot(state, "view.ruler", None, &mut cb),
            ChromeActivationResult::HostViewToggled {
                slot_id: "view.ruler",
                active: false
            }
        ));
        assert!(matches!(
            HostChromeRouter::activate_slot(state, "view.paragraphMarks", None, &mut cb),
            ChromeActivationResult::HostViewToggled {
                slot_id: "view.paragraphMarks",
                active: true
            }
        ));
        assert!(matches!(
            HostChromeRouter::activate_slot(state, "view.navigationPane", None, &mut cb),
            ChromeActivationResult::HostViewToggled {
                slot_id: "view.navigationPane",
                active: true
            }
        ));
        assert_eq!(state.chrome.active_panel, ActivePanel::Navigation);

        assert!(matches!(
            HostChromeRouter::activate_slot(state, "styles.inspector", None, &mut cb),
            ChromeActivationResult::HostViewToggled {
                slot_id: "styles.inspector",
                active: true
            }
        ));
        assert_eq!(state.chrome.active_panel, ActivePanel::StyleInspector);

        for (slot_id, expected_dialog) in [
            ("file.print", ActiveDialog::Print),
            ("format.tabs", ActiveDialog::Tabs),
            ("edit.pasteSpecial", ActiveDialog::PasteSpecial),
            ("help.about", ActiveDialog::About),
        ] {
            match HostChromeRouter::activate_slot(state, slot_id, None, &mut cb) {
                ChromeActivationResult::DialogOpened { dialog, .. } => {
                    assert_eq!(dialog, expected_dialog);
                }
                other => panic!("expected DialogOpened for `{slot_id}`, got {other:?}"),
            }
        }
        assert!(matches!(
            HostChromeRouter::activate_slot(state, "window.newWindow", None, &mut cb),
            ChromeActivationResult::HostActionRequested {
                slot_id: "window.newWindow",
                action: HostRequestedAction::NewWindow
            }
        ));

        assert_eq!(
            cb.view_toggles,
            vec![
                ("view.ruler", false),
                ("view.paragraphMarks", true),
                ("view.navigationPane", true),
                ("styles.inspector", true),
            ]
        );
        assert_eq!(
            cb.dialogs,
            vec![
                ("file.print", ActiveDialog::Print),
                ("format.tabs", ActiveDialog::Tabs),
                ("edit.pasteSpecial", ActiveDialog::PasteSpecial),
                ("help.about", ActiveDialog::About),
            ]
        );
        assert_eq!(
            cb.host_actions,
            vec![("window.newWindow", HostRequestedAction::NewWindow)]
        );
    }

    #[test]
    fn ribbon_and_classic_projections_have_parity_wire_design_slots_and_fire_host_callbacks() {
        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let settings = DesktopSettings::default();
        let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-router-test"));
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );

        let (ribbon_slots, classic_slots) = collect_ribbon_and_classic_slots(&state);

        // Every overlapping slot resolves identical SlotState across Ribbon and Classic modes.
        let mut overlap = 0usize;
        for (id, rib_state) in &ribbon_slots {
            if let Some(cls_state) = classic_slots.get(id) {
                assert_eq!(rib_state, cls_state, "parity mismatch on `{id}`");
                overlap += 1;
            }
        }
        assert!(overlap >= 30);

        assert_design_slots_enabled_and_wired(&mut state, &ribbon_slots, &classic_slots);
        assert_host_callbacks_fire(&mut state);
    }

    fn build_table_and_drawing_session(extra_settings: &str) -> DocumentWindowState {
        use std::sync::Arc;

        use rocx_contracts::{NodeId, ResourceLimits};
        use rocx_store::{
            NodeKind, OoxmlAttribute, OoxmlElement, OoxmlPackage, PrefixTag, XmlNamespace,
            ensure_settings_part, upsert_settings_element,
        };

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        rocx_commands::execute_slot(&mut session, "insert.table", None).unwrap();
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        rocx_commands::execute_slot(
            &mut session,
            "insert.image",
            Some(serde_json::json!({ "bytesBase64": png_b64, "contentType": "image/png" })),
        )
        .unwrap();
        let saved_sel = session.selection().clone();

        let mut pkg = session.package().clone();
        ensure_settings_part(&mut pkg).unwrap();
        match extra_settings {
            "trackRevisions" => {
                let elem = OoxmlElement {
                    id: NodeId(0),
                    kind: NodeKind::Generic,
                    prefix_tag: PrefixTag::W,
                    namespace: XmlNamespace::Wml,
                    local_name: Arc::from("trackRevisions"),
                    meta: None,
                    attributes: Box::new([]),
                    children: Box::new([]),
                };
                upsert_settings_element(&mut pkg, "trackRevisions", Some(elem)).unwrap();
            }
            "readOnly" => {
                let elem = OoxmlElement {
                    id: NodeId(0),
                    kind: NodeKind::Generic,
                    prefix_tag: PrefixTag::W,
                    namespace: XmlNamespace::Wml,
                    local_name: Arc::from("documentProtection"),
                    meta: None,
                    attributes: Box::new([
                        OoxmlAttribute::new(
                            XmlNamespace::Wml,
                            Arc::from("edit"),
                            Some(Arc::from("w")),
                            "readOnly",
                        ),
                        OoxmlAttribute::new(
                            XmlNamespace::Wml,
                            Arc::from("enforcement"),
                            Some(Arc::from("w")),
                            "1",
                        ),
                    ]),
                    children: Box::new([]),
                };
                upsert_settings_element(&mut pkg, "documentProtection", Some(elem)).unwrap();
            }
            other => panic!("unexpected settings mode `{other}`"),
        }

        let bytes = pkg.to_bytes().unwrap();
        let (reloaded_pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let mut reloaded_session =
            EditorSession::from_package(reloaded_pkg, None, SessionConfig::default()).unwrap();
        reloaded_session.set_selection(saved_sel).unwrap();

        let settings = DesktopSettings::default();
        let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-router-test"));
        DocumentWindowState::from_startup(
            reloaded_session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        )
    }

    fn assert_contextual_tab_parity(mode: &str, expected_reason: &str, text_bold_enabled: bool) {
        let state = build_table_and_drawing_session(mode);
        let ribbon = HostChromeRouter::project_ribbon_tabs(&state.session, &state.chrome);
        assert!(
            ribbon.iter().any(|t| t.id == "table"),
            "table contextual tab must stay visible under `{mode}`"
        );
        assert!(
            ribbon.iter().any(|t| t.id == "picture"),
            "picture contextual tab must stay visible under `{mode}`"
        );

        let (ribbon_slots, classic_slots) = collect_ribbon_and_classic_slots(&state);
        let mut overlap = 0usize;
        for (id, rib_state) in &ribbon_slots {
            if let Some(cls_state) = classic_slots.get(id) {
                assert_eq!(
                    rib_state, cls_state,
                    "parity mismatch `{id}` under `{mode}`"
                );
                overlap += 1;
            }
        }
        assert!(overlap >= 30);

        for disabled_slot in [
            "table.insertRowBelow",
            "image.delete",
            "insert.pageBreak",
            "styles.new",
            "styles.modify",
        ] {
            let st = ribbon_slots.get(disabled_slot).expect("slot in ribbon");
            assert!(!st.enabled, "`{disabled_slot}` must disable under `{mode}`");
            assert_eq!(st.reason_key, Some(expected_reason));
        }
        let bold_st = ribbon_slots.get("text.bold").expect("text.bold in ribbon");
        assert_eq!(
            bold_st.enabled, text_bold_enabled,
            "unexpected text.bold enabled state under `{mode}`"
        );
        if !text_bold_enabled {
            assert_eq!(bold_st.reason_key, Some(expected_reason));
        }
        let import_st = HostChromeRouter::import_styles_state(&state.session);
        assert!(
            !import_st.enabled,
            "style.importFromTemplate must disable under `{mode}`"
        );
        assert_eq!(import_st.reason_key, Some(expected_reason));
        assert!(
            HostChromeRouter::slot_state(&state.session, &state.chrome, "styles.manage").enabled
        );
        assert!(
            HostChromeRouter::slot_state(&state.session, &state.chrome, "styles.inspector").enabled
        );
    }

    fn assert_lossy_and_dotx_save_routes_save_as() {
        // Native Markdown binds its source path while lossy PDF import and .dotx opened as new
        // document route file.save -> HostRequestedAction::SaveAs.
        let registry = rocx_io::FormatRegistry::with_builtin_codecs();
        let md_import = registry
            .import_with_auto_detect(
                b"# Heading\n\nNative markdown body",
                Some("md"),
                None,
                &rocx_io::ImportOptions::default(),
            )
            .unwrap();
        let md_session = EditorSession::from_import_result(
            md_import,
            Some(std::path::PathBuf::from("notes.md")),
            SessionConfig::default(),
        )
        .unwrap();
        assert!(!md_session.requires_save_as());
        assert!(!md_session.lifecycle().lossy_source);

        let mut seed_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        seed_session.ensure_layout().unwrap();
        let pdf_artifact = registry
            .export_bytes(
                &rocx_io::FormatId::Pdf,
                &rocx_io::ExportContext {
                    package: seed_session.package(),
                    layout: seed_session.cached_layout().map(std::sync::Arc::as_ref),
                    fonts: None,
                },
                &rocx_io::ExportOptions::default(),
            )
            .unwrap();
        let pdf_import = registry
            .import_with_auto_detect(
                &pdf_artifact.bytes,
                Some("pdf"),
                None,
                &rocx_io::ImportOptions::default(),
            )
            .unwrap();
        let pdf_session = EditorSession::from_import_result(
            pdf_import,
            Some(std::path::PathBuf::from("scan.pdf")),
            SessionConfig::default(),
        )
        .unwrap();
        assert!(pdf_session.requires_save_as());
        assert!(pdf_session.lifecycle().lossy_source);

        let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-router-test"));
        let mut pdf_state = DocumentWindowState::from_startup(
            pdf_session,
            profile.clone(),
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut cb_pdf = RecordingCallbacks::default();
        assert!(matches!(
            HostChromeRouter::activate_slot(&mut pdf_state, "file.save", None, &mut cb_pdf),
            ChromeActivationResult::HostActionRequested {
                slot_id: "file.save",
                action: HostRequestedAction::SaveAs
            }
        ));

        let dotx_bytes = rocx_store::embedded_default_normal_dotx()
            .to_bytes()
            .unwrap();
        let dotx_import = registry
            .import_with_auto_detect(
                &dotx_bytes,
                Some("dotx"),
                None,
                &rocx_io::ImportOptions {
                    template_open_mode: rocx_io::TemplateOpenMode::OpenAsNewDocument,
                    ..rocx_io::ImportOptions::default()
                },
            )
            .unwrap();
        let dotx_session = EditorSession::from_import_result(
            dotx_import,
            Some(std::path::PathBuf::from("Template.dotx")),
            SessionConfig::default(),
        )
        .unwrap();
        assert!(dotx_session.requires_save_as());
        let mut dotx_state = DocumentWindowState::from_startup(
            dotx_session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut cb_dotx = RecordingCallbacks::default();
        assert!(matches!(
            HostChromeRouter::activate_slot(&mut dotx_state, "file.save", None, &mut cb_dotx),
            ChromeActivationResult::HostActionRequested {
                slot_id: "file.save",
                action: HostRequestedAction::SaveAs
            }
        ));
        assert_eq!(
            cb_pdf.host_actions,
            vec![("file.save", HostRequestedAction::SaveAs)]
        );
        assert_eq!(
            cb_dotx.host_actions,
            vec![("file.save", HostRequestedAction::SaveAs)]
        );
    }

    #[test]
    fn contextual_tabs_remain_visible_with_parity_under_tracking_and_readonly_and_save_routes_save_as()
     {
        assert_contextual_tab_parity("trackRevisions", "disabledReason.trackedOnly", true);
        assert_contextual_tab_parity("readOnly", "disabledReason.viewing", false);
        assert_lossy_and_dotx_save_routes_save_as();
    }

    const REVIEW_SLOT_IDS: &[&str] = &[
        "review.track_changes",
        "review.markup_mode",
        "review.show_markup",
        "review.reviewing_pane",
        "review.accept",
        "review.accept_next",
        "review.accept_all",
        "review.reject",
        "review.reject_next",
        "review.reject_all",
        "review.prev_change",
        "review.next_change",
        "comment.new",
        "comment.delete",
        "comment.prev",
        "comment.next",
        "comment.show_pane",
        "compare.documents",
        "version.history",
        "version.save_named",
        "review.protectDocument",
    ];

    fn build_protected_review_state(
        protection_edit: Option<&str>,
        with_version_store: bool,
    ) -> DocumentWindowState {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{SystemTime, UNIX_EPOCH};

        use rocx_contracts::{NodeId, ResourceLimits};
        use rocx_store::{
            NodeKind, OoxmlAttribute, OoxmlElement, OoxmlPackage, PrefixTag, XmlNamespace,
            ensure_settings_part, upsert_settings_element,
        };
        use rocx_versioning::{VersionStore, VersionStoreConfig};

        static SEQ: AtomicU64 = AtomicU64::new(1);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("rocx-router-rev-{nanos}-{seq}"));
        let profile = ProfilePaths::from_root(root.clone());
        let settings = profile.ensure_initialized().unwrap();
        let version_store = with_version_store.then(|| {
            Arc::new(
                VersionStore::new(VersionStoreConfig::with_versions_root(
                    profile.versions_dir(),
                ))
                .expect("version store"),
            )
        });
        let session = EditorSession::new_blank(SessionConfig {
            version_store,
            ..SessionConfig::default()
        })
        .unwrap();
        let final_session = if let Some(edit_val) = protection_edit {
            let mut pkg = session.package().clone();
            ensure_settings_part(&mut pkg).unwrap();
            let prot = OoxmlElement {
                id: NodeId(0),
                kind: NodeKind::Generic,
                prefix_tag: PrefixTag::W,
                namespace: XmlNamespace::Wml,
                local_name: Arc::from("documentProtection"),
                meta: None,
                attributes: Box::new([
                    OoxmlAttribute::new(
                        XmlNamespace::Wml,
                        Arc::from("edit"),
                        Some(Arc::from("w")),
                        edit_val,
                    ),
                    OoxmlAttribute::new(
                        XmlNamespace::Wml,
                        Arc::from("enforcement"),
                        Some(Arc::from("w")),
                        "1",
                    ),
                ]),
                children: Box::new([]),
            };
            upsert_settings_element(&mut pkg, "documentProtection", Some(prot)).unwrap();
            let bytes = pkg.to_bytes().unwrap();
            let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
            EditorSession::from_package(reloaded, None, SessionConfig::default()).unwrap()
        } else {
            session
        };
        DocumentWindowState::from_startup(
            final_session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        )
    }

    fn assert_review_slots_parity_for_mode(protection_edit: Option<&str>) {
        let state = build_protected_review_state(protection_edit, false);
        let ribbon = HostChromeRouter::project_ribbon_tabs(&state.session, &state.chrome);
        let menus = HostChromeRouter::project_classic_menus(&state.session, &state.chrome);
        let toolbars = HostChromeRouter::project_classic_toolbars(&state.session, &state.chrome);

        let review_tab = ribbon
            .iter()
            .find(|t| t.id == "review")
            .expect("review ribbon tab must be visible");
        let review_menu = menus
            .iter()
            .find(|m| m.id == "review")
            .expect("review classic menu must be visible");
        let reviewing_tb = toolbars
            .iter()
            .find(|tb| tb.id == "reviewing")
            .expect("reviewing classic toolbar must be projected");

        let mut rib_map = BTreeMap::new();
        for grp in &review_tab.groups {
            for slot in &grp.slots {
                rib_map.insert(slot.descriptor.id.to_owned(), slot.state.clone());
            }
        }
        let mut menu_map = BTreeMap::new();
        collect_menu_slots(&review_menu.items, &mut menu_map);
        let mut tb_map = BTreeMap::new();
        for slot in &reviewing_tb.slots {
            tb_map.insert(slot.descriptor.id.to_owned(), slot.state.clone());
        }

        for slot_id in REVIEW_SLOT_IDS {
            let r = rib_map
                .get(*slot_id)
                .unwrap_or_else(|| panic!("missing `{slot_id}` in review ribbon"));
            let m = menu_map
                .get(*slot_id)
                .unwrap_or_else(|| panic!("missing `{slot_id}` in review classic menu"));
            let t = tb_map
                .get(*slot_id)
                .unwrap_or_else(|| panic!("missing `{slot_id}` in reviewing toolbar"));
            assert_eq!(
                r, m,
                "ribbon vs classic menu parity mismatch on `{slot_id}`"
            );
            assert_eq!(
                r, t,
                "ribbon vs reviewing toolbar parity mismatch on `{slot_id}`"
            );
        }
        if protection_edit == Some("trackedChanges") {
            assert!(!rib_map["review.track_changes"].enabled);
            assert!(!rib_map["review.accept"].enabled);
            assert!(rib_map["comment.new"].enabled);
        } else if protection_edit == Some("comments") {
            assert!(rib_map["comment.new"].enabled);
            assert!(!rib_map["review.accept"].enabled);
        } else if protection_edit == Some("readOnly") {
            assert!(!rib_map["comment.new"].enabled);
            assert!(!rib_map["review.accept"].enabled);
            assert!(rib_map["review.markup_mode"].enabled);
            assert!(rib_map["review.protectDocument"].enabled);
            assert!(rib_map["review.protectDocument"].active);
        }
        let _ = std::fs::remove_dir_all(state.profile.root());
    }

    fn assert_review_panel_toggles(state: &mut DocumentWindowState) {
        let mut cb = RecordingCallbacks::default();
        assert_eq!(
            HostChromeRouter::activate_slot(state, "review.reviewing_pane", None, &mut cb),
            ChromeActivationResult::HostViewToggled {
                slot_id: "review.reviewing_pane",
                active: true,
            }
        );
        assert_eq!(state.chrome.active_panel, ActivePanel::Reviewing);
        assert!(state.session.reviewing_pane_open());
        assert!(!state.session.comments_pane_open());

        assert_eq!(
            HostChromeRouter::activate_slot(state, "comment.show_pane", None, &mut cb),
            ChromeActivationResult::HostViewToggled {
                slot_id: "comment.show_pane",
                active: true,
            }
        );
        assert_eq!(state.chrome.active_panel, ActivePanel::Comments);
        assert!(state.session.comments_pane_open());
        assert!(!state.session.reviewing_pane_open());

        assert_eq!(
            HostChromeRouter::activate_slot(state, "version.history", None, &mut cb),
            ChromeActivationResult::HostViewToggled {
                slot_id: "version.history",
                active: true,
            }
        );
        assert_eq!(state.chrome.active_panel, ActivePanel::VersionHistory);
        assert!(state.session.version_history_pane_open());
        assert!(!state.session.comments_pane_open());

        assert_eq!(
            HostChromeRouter::activate_slot(state, "version.history", None, &mut cb),
            ChromeActivationResult::HostViewToggled {
                slot_id: "version.history",
                active: false,
            }
        );
        assert_eq!(state.chrome.active_panel, ActivePanel::None);
        assert!(!state.session.version_history_pane_open());
    }

    fn assert_review_dialog_and_comment_activations(state: &mut DocumentWindowState) {
        let mut cb = RecordingCallbacks::default();
        assert_eq!(
            HostChromeRouter::activate_slot(state, "comment.new", None, &mut cb),
            ChromeActivationResult::HostViewToggled {
                slot_id: "comment.new",
                active: true,
            }
        );
        assert_eq!(state.chrome.active_panel, ActivePanel::Comments);

        assert_eq!(
            HostChromeRouter::activate_slot(state, "compare.documents", None, &mut cb),
            ChromeActivationResult::DialogOpened {
                slot_id: "compare.documents",
                dialog: ActiveDialog::CompareDocuments,
            }
        );
        assert_eq!(state.chrome.active_dialog, ActiveDialog::CompareDocuments);

        assert_eq!(
            HostChromeRouter::activate_slot(state, "version.save_named", None, &mut cb),
            ChromeActivationResult::DialogOpened {
                slot_id: "version.save_named",
                dialog: ActiveDialog::SaveNamedVersion,
            }
        );
        assert_eq!(state.chrome.active_dialog, ActiveDialog::SaveNamedVersion);

        let mut no_store_state = build_protected_review_state(Some("readOnly"), false);
        assert!(matches!(
            HostChromeRouter::activate_slot(&mut no_store_state, "comment.new", None, &mut cb),
            ChromeActivationResult::Disabled {
                reason_key: "disabledReason.viewing",
                ..
            }
        ));
        assert_eq!(no_store_state.chrome.active_panel, ActivePanel::None);
        assert!(matches!(
            HostChromeRouter::activate_slot(
                &mut no_store_state,
                "version.save_named",
                None,
                &mut cb
            ),
            ChromeActivationResult::Disabled {
                reason_key: "disabledReason.noVersionHistory",
                ..
            }
        ));
        let _ = std::fs::remove_dir_all(no_store_state.profile.root());
    }

    #[test]
    fn dual_dock_chrome_router_toggles_left_and_right_panes_simultaneously() {
        let mut state = build_protected_review_state(None, true);
        let mut cb = RecordingCallbacks::default();

        assert_eq!(
            HostChromeRouter::activate_slot(&mut state, "view.navigationPane", None, &mut cb),
            ChromeActivationResult::HostViewToggled {
                slot_id: "view.navigationPane",
                active: true,
            }
        );
        assert_eq!(
            HostChromeRouter::activate_slot(&mut state, "comment.show_pane", None, &mut cb),
            ChromeActivationResult::HostViewToggled {
                slot_id: "comment.show_pane",
                active: true,
            }
        );
        assert!(
            HostChromeRouter::slot_state(&state.session, &state.chrome, "view.navigationPane")
                .active
        );
        assert!(
            HostChromeRouter::slot_state(&state.session, &state.chrome, "comment.show_pane").active
        );
        assert_eq!(state.chrome.pane_layout.left, ActivePanel::Navigation);
        assert_eq!(state.chrome.pane_layout.right, ActivePanel::Comments);
        assert!(state.session.comments_pane_open());

        assert_eq!(
            HostChromeRouter::activate_slot(&mut state, "view.navigationPane", None, &mut cb),
            ChromeActivationResult::HostViewToggled {
                slot_id: "view.navigationPane",
                active: false,
            }
        );
        assert!(
            !HostChromeRouter::slot_state(&state.session, &state.chrome, "view.navigationPane")
                .active
        );
        assert!(
            HostChromeRouter::slot_state(&state.session, &state.chrome, "comment.show_pane").active
        );
        assert!(state.session.comments_pane_open());

        let _ = std::fs::remove_dir_all(state.profile.root());
    }

    #[test]
    fn ribbon_and_classic_projections_include_review_with_full_parity() {
        let mut state = build_protected_review_state(None, true);
        let ribbon = HostChromeRouter::project_ribbon_tabs(&state.session, &state.chrome);
        let ribbon_ids: Vec<&str> = ribbon.iter().map(|t| t.id).collect();
        let ref_pos = ribbon_ids
            .iter()
            .position(|id| *id == "references")
            .unwrap();
        let rev_pos = ribbon_ids.iter().position(|id| *id == "review").unwrap();
        let view_pos = ribbon_ids.iter().position(|id| *id == "view").unwrap();
        assert_eq!(rev_pos, ref_pos + 1);
        assert_eq!(view_pos, rev_pos + 1);

        let menus = HostChromeRouter::project_classic_menus(&state.session, &state.chrome);
        let menu_ids: Vec<&str> = menus.iter().map(|m| m.id).collect();
        let tools_pos = menu_ids.iter().position(|id| *id == "tools").unwrap();
        let m_rev_pos = menu_ids.iter().position(|id| *id == "review").unwrap();
        let win_pos = menu_ids.iter().position(|id| *id == "window").unwrap();
        assert_eq!(m_rev_pos, tools_pos + 1);
        assert_eq!(win_pos, m_rev_pos + 1);

        let toolbars = HostChromeRouter::project_classic_toolbars(&state.session, &state.chrome);
        assert!(toolbars.iter().any(|tb| tb.id == "reviewing"));

        assert_review_slots_parity_for_mode(None);
        assert_review_slots_parity_for_mode(Some("trackedChanges"));
        assert_review_slots_parity_for_mode(Some("comments"));
        assert_review_slots_parity_for_mode(Some("readOnly"));

        assert_review_panel_toggles(&mut state);
        assert_review_dialog_and_comment_activations(&mut state);
        let _ = std::fs::remove_dir_all(state.profile.root());
    }

    #[test]
    fn slot_state_dialog_routing_table_context_and_error_localization() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut chrome = crate::state::DesktopChromeState::from_settings(
            &crate::profile::DesktopSettings::default(),
        );
        assert!(HostChromeRouter::slot_state(&session, &chrome, "view.ruler").active);
        chrome.show_ruler = false;
        assert!(!HostChromeRouter::slot_state(&session, &chrome, "view.ruler").active);
        chrome.show_paragraph_marks = true;
        assert!(HostChromeRouter::slot_state(&session, &chrome, "view.paragraphMarks").active);
        chrome.active_panel = ActivePanel::Navigation;
        assert!(HostChromeRouter::slot_state(&session, &chrome, "view.navigationPane").active);
        chrome.active_panel = ActivePanel::StyleInspector;
        assert!(HostChromeRouter::slot_state(&session, &chrome, "styles.inspector").active);
        assert!(!HostChromeRouter::slot_state(&session, &chrome, "file.print").active);
        let _ = HostChromeRouter::import_styles_state(&session);

        assert!(!super::selection_in_table(&session));
        session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("table.insert").unwrap(),
                serde_json::json!({ "rows": 1, "cols": 1 }),
            ))
            .unwrap();
        let tbl_id = session.store().body().index().tables()[0];
        let tbl =
            rocx_store::ops::find_element_in_part(session.package().main_part(), tbl_id).unwrap();
        let tc = tbl
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| e.is_wml("tr"))
            .and_then(|tr| {
                tr.children
                    .iter()
                    .filter_map(rocx_store::OoxmlNode::as_element)
                    .find(|e| e.is_wml("tc"))
            })
            .unwrap();
        let mut sel = session.selection().clone();
        sel.set_table_cells(vec![tc.id]);
        session.set_selection(sel).unwrap();
        assert!(super::selection_in_table(&session));

        for slot in [
            "format.font",
            "format.paragraph",
            "format.tabs",
            "format.bordersAndShading",
            "layout.pageSetup",
            "table.properties",
            "table.splitCell",
            "table.style",
            "table.editTableStyle",
            "image.properties",
            "image.crop",
            "image.resize",
            "insert.hyperlink",
            "insert.bookmark",
            "insert.equation",
            "insert.watermark",
            "design.pageBorders",
            "layout.lineNumbers",
            "edit.find",
            "edit.replace",
            "tools.wordCount",
            "tools.spelling",
            "tools.compliance",
            "tools.language",
            "styles.new",
            "styles.modify",
            "styles.manage",
            "compare.documents",
            "version.save_named",
            "review.protectDocument",
        ] {
            assert!(
                super::dialog_for_slot(slot).is_some(),
                "missing dialog for {slot}"
            );
        }
        assert_eq!(super::dialog_for_slot("unknown.slot"), None);

        let err = rocx_commands::CommandError::BadRequest("bad".to_owned());
        let msg = super::localized_command_error(rocx_i18n::Locale::En, &err);
        assert!(!msg.is_empty());
    }

    #[test]
    fn export_slots_route_to_host_requested_actions_including_export_odt() {
        let mut state = build_protected_review_state(None, false);
        let mut cb = RecordingCallbacks::default();
        for (slot_id, expected) in [
            ("file.exportMarkdown", HostRequestedAction::ExportMarkdown),
            ("file.exportOdt", HostRequestedAction::ExportOdt),
            ("file.exportFodt", HostRequestedAction::ExportFodt),
            ("file.exportHwpx", HostRequestedAction::ExportHwpx),
            ("file.exportRtf", HostRequestedAction::ExportRtf),
            ("file.exportTxt", HostRequestedAction::ExportTxt),
            ("file.exportHtml", HostRequestedAction::ExportHtml),
            ("file.exportEpub", HostRequestedAction::ExportEpub),
            ("file.exportPdf", HostRequestedAction::ExportPdf),
        ] {
            let res = HostChromeRouter::activate_slot(&mut state, slot_id, None, &mut cb);
            assert_eq!(
                res,
                ChromeActivationResult::HostActionRequested {
                    slot_id,
                    action: expected,
                }
            );
        }
        assert_eq!(
            cb.host_actions,
            vec![
                ("file.exportMarkdown", HostRequestedAction::ExportMarkdown),
                ("file.exportOdt", HostRequestedAction::ExportOdt),
                ("file.exportFodt", HostRequestedAction::ExportFodt),
                ("file.exportHwpx", HostRequestedAction::ExportHwpx),
                ("file.exportRtf", HostRequestedAction::ExportRtf),
                ("file.exportTxt", HostRequestedAction::ExportTxt),
                ("file.exportHtml", HostRequestedAction::ExportHtml),
                ("file.exportEpub", HostRequestedAction::ExportEpub),
                ("file.exportPdf", HostRequestedAction::ExportPdf),
            ]
        );
        assert_eq!(
            super::dialog_for_slot("review.merge"),
            Some(ActiveDialog::MergeDocuments)
        );
        assert_eq!(
            super::dialog_for_slot("review.inspectPrivacy"),
            Some(ActiveDialog::PrivacyInspector)
        );
        assert_eq!(
            super::dialog_for_slot("review.redact"),
            Some(ActiveDialog::Redaction)
        );
        let _ = std::fs::remove_dir_all(state.profile.root());
    }

    fn verify_m14_slot_activations_and_parity(
        state: &mut DocumentWindowState,
        cb: &mut RecordingCallbacks,
    ) {
        use rocx_contracts::UiThemePreference;

        for slot_id in [
            "view.darkCanvas",
            "view.gridlines",
            "view.snapToGrid",
            "view.baselineGrid",
            "view.boundaries",
        ] {
            assert!(HostChromeRouter::slot_state(&state.session, &state.chrome, slot_id).active);
            let res = HostChromeRouter::activate_slot(state, slot_id, None, cb);
            assert!(matches!(
                res,
                ChromeActivationResult::Executed { changed: true, .. }
            ));
            assert!(!HostChromeRouter::slot_state(&state.session, &state.chrome, slot_id).active);
        }
        let theme_res = HostChromeRouter::activate_slot(
            state,
            "view.theme",
            Some(serde_json::json!("highContrastDark")),
            cb,
        );
        assert!(matches!(
            theme_res,
            ChromeActivationResult::Executed { changed: true, .. }
        ));
        assert_eq!(
            state.chrome.ui_theme_preference,
            UiThemePreference::HighContrastDark
        );

        let (rib_modern, cls_modern) = collect_ribbon_and_classic_slots(state);
        for slot_id in [
            "view.gridlines",
            "view.snapToGrid",
            "view.baselineGrid",
            "view.boundaries",
            "view.gridConfig",
        ] {
            assert!(
                rib_modern.contains_key(slot_id),
                "missing modern slot `{slot_id}`"
            );
            assert_eq!(
                rib_modern.get(slot_id),
                cls_modern.get(slot_id),
                "parity mismatch for `{slot_id}`"
            );
        }
        for excluded_classic_view in ["view.theme", "view.darkCanvas"] {
            assert!(rib_modern.contains_key(excluded_classic_view));
            assert!(!cls_modern.contains_key(excluded_classic_view));
        }

        HostChromeRouter::activate_slot(
            state,
            "view.chrome_mode",
            Some(serde_json::json!("classic")),
            cb,
        );
        let (rib_classic, cls_classic) = collect_ribbon_and_classic_slots(state);
        assert_eq!(
            rib_classic.get("view.gridlines"),
            cls_classic.get("view.gridlines")
        );
        assert!(!cls_classic.contains_key("view.theme"));
    }

    #[test]
    fn m14_settings_persist_and_sync_cleanly() {
        use rocx_contracts::{GridConfig, UiThemePreference};

        let legacy: DesktopSettings =
            serde_json::from_str("{}").expect("legacy empty JSON loads M14 defaults");
        assert_eq!(legacy.ui_theme_preference, UiThemePreference::System);
        assert!(!legacy.dark_canvas);
        assert!(!legacy.show_gridlines);
        assert!(!legacy.snap_to_grid);
        assert!(!legacy.show_baseline_grid);
        assert!(!legacy.show_boundaries);
        assert_eq!(legacy.grid_config, GridConfig::default());

        let root =
            std::env::temp_dir().join(format!("rocx-m14-settings-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let profile = ProfilePaths::from_root(&root);
        let _ = profile.ensure_initialized().unwrap();

        let custom = DesktopSettings {
            ui_theme_preference: UiThemePreference::Dark,
            dark_canvas: true,
            show_gridlines: true,
            snap_to_grid: true,
            show_baseline_grid: true,
            show_boundaries: true,
            grid_config: GridConfig {
                grid_spacing_pt: 24.0,
                baseline_step_pt: 16.0,
            },
            ..DesktopSettings::default()
        };
        custom.save(&profile.settings_path()).unwrap();
        let reloaded = DesktopSettings::load(&profile.settings_path()).unwrap();
        assert_eq!(reloaded, custom);

        let startup = crate::profile::load_startup_session_with_recovery(
            &crate::cli::CliArgs::default(),
            &profile,
            &reloaded,
            None,
        )
        .unwrap();
        let mut state = DocumentWindowState::from_startup(
            startup.session,
            profile.clone(),
            reloaded,
            startup.template_update,
            startup.sandbox_active,
        );
        assert_eq!(state.session.ui_theme_preference(), UiThemePreference::Dark);
        assert!(state.chrome.dark_canvas);
        assert!(state.chrome.show_gridlines);
        assert!(state.chrome.snap_to_grid);
        assert!(state.chrome.show_baseline_grid);
        assert!(state.chrome.show_boundaries);
        assert_eq!(state.chrome.grid_config.grid_spacing_pt, 24.0);

        let mut cb = RecordingCallbacks::default();
        verify_m14_slot_activations_and_parity(&mut state, &mut cb);

        state.sync_and_persist_settings().unwrap();
        let persisted = DesktopSettings::load(&profile.settings_path()).unwrap();
        assert_eq!(
            persisted.ui_theme_preference,
            UiThemePreference::HighContrastDark
        );
        assert!(!persisted.dark_canvas);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn m15_settings_router_parity_and_contextual_checks() {
        use rocx_contracts::UiScale;

        let root =
            std::env::temp_dir().join(format!("rocx-m15-settings-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let profile = ProfilePaths::from_root(&root);
        let _ = profile.ensure_initialized().unwrap();

        let custom = DesktopSettings {
            ui_scale: UiScale::new(1.25).unwrap(),
            show_style_spotlight: true,
            ribbon_collapsed: true,
            show_start_screen: false,
            ..DesktopSettings::default()
        };
        custom.save(&profile.settings_path()).unwrap();
        let reloaded = DesktopSettings::load(&profile.settings_path()).unwrap();
        assert_eq!(reloaded, custom);

        let startup = crate::profile::load_startup_session_with_recovery(
            &crate::cli::CliArgs::default(),
            &profile,
            &reloaded,
            None,
        )
        .unwrap();
        let mut state = DocumentWindowState::from_startup(
            startup.session,
            profile.clone(),
            reloaded,
            startup.template_update,
            startup.sandbox_active,
        );
        assert_eq!(state.session.ui_scale().factor(), 1.25);
        assert_eq!(state.chrome.ui_scale.factor(), 1.25);
        assert!(state.chrome.show_style_spotlight);
        assert!(state.chrome.ribbon_collapsed);

        let mut cb = RecordingCallbacks::default();
        assert!(matches!(
            HostChromeRouter::activate_slot(
                &mut state,
                "view.uiScale",
                Some(serde_json::json!(1.50)),
                &mut cb,
            ),
            ChromeActivationResult::Executed { changed: true, .. }
        ));
        assert!(matches!(
            HostChromeRouter::activate_slot(
                &mut state,
                "view.styleSpotlight",
                Some(serde_json::json!(false)),
                &mut cb,
            ),
            ChromeActivationResult::Executed { changed: true, .. }
        ));
        assert!(matches!(
            HostChromeRouter::activate_slot(
                &mut state,
                "view.ribbonCollapsed",
                Some(serde_json::json!(false)),
                &mut cb,
            ),
            ChromeActivationResult::Executed { changed: true, .. }
        ));
        assert_eq!(state.chrome.ui_scale.factor(), 1.50);
        assert!(!state.chrome.show_style_spotlight);
        assert!(!state.chrome.ribbon_collapsed);

        let (rib, cls) = collect_ribbon_and_classic_slots(&state);
        for slot_id in [
            "file.properties",
            "edit.goTo",
            "insert.symbol",
            "insert.dropCap",
            "view.styleSpotlight",
        ] {
            assert!(rib.contains_key(slot_id), "missing ribbon slot `{slot_id}`");
            assert_eq!(rib.get(slot_id), cls.get(slot_id), "parity `{slot_id}`");
        }
        for excluded_classic_view in ["view.uiScale", "view.ribbonCollapsed"] {
            assert!(rib.contains_key(excluded_classic_view));
            assert!(!cls.contains_key(excluded_classic_view));
        }

        state.sync_and_persist_settings().unwrap();
        let persisted = DesktopSettings::load(&profile.settings_path()).unwrap();
        assert_eq!(persisted.ui_scale.factor(), 1.50);
        assert!(!persisted.show_style_spotlight);
        assert!(!persisted.ribbon_collapsed);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn m15_equation_context_detects_active_omml_equation() {
        use rocx_contracts::CommandId;

        let mut session =
            rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default())
                .unwrap();
        assert!(!super::selection_in_equation(&session));
        session
            .execute_command(rocx_commands::CommandRequest::new(
                CommandId::new("insert.equation").unwrap(),
                serde_json::json!({ "linearText": "a+b" }),
            ))
            .unwrap();
        assert!(super::selection_in_equation(&session));
    }

    #[test]
    fn ribbon_collapse_qat_customization_and_contextual_tabs_project_cleanly() {
        use rocx_commands::DocumentSelection;
        use rocx_contracts::{CommandId, PartId};
        use rocx_layout::CaretPosition;
        use rocx_store::StoryScope;

        let root =
            std::env::temp_dir().join(format!("rocx-m15-task3-qat-ribbon-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let profile = ProfilePaths::from_root(&root);
        let _ = profile.ensure_initialized().unwrap();

        let custom = DesktopSettings {
            qat_slots: vec![
                "file.save".to_owned(),
                "bogus.unknown".to_owned(),
                "text.bold".to_owned(),
                "file.save".to_owned(),
            ],
            ribbon_collapsed: true,
            show_start_screen: false,
            ..DesktopSettings::default()
        };
        custom.save(&profile.settings_path()).unwrap();
        let reloaded = DesktopSettings::load(&profile.settings_path()).unwrap();
        assert_eq!(reloaded.qat_slots, vec!["file.save", "text.bold"]);
        assert!(reloaded.ribbon_collapsed);

        let startup = crate::profile::load_startup_session_with_recovery(
            &crate::cli::CliArgs::default(),
            &profile,
            &reloaded,
            None,
        )
        .unwrap();
        let mut state = DocumentWindowState::from_startup(
            startup.session,
            profile.clone(),
            reloaded,
            startup.template_update,
            startup.sandbox_active,
        );

        let qat = HostChromeRouter::project_qat_slots(&state.session, &state.chrome);
        let qat_ids: Vec<&str> = qat.iter().map(|s| s.descriptor.id).collect();
        assert_eq!(qat_ids, vec!["file.save", "text.bold"]);

        // Toggle ribbon_collapsed cleanly via slot router.
        let mut cb = RecordingCallbacks::default();
        assert!(state.chrome.ribbon_collapsed);
        HostChromeRouter::activate_slot(&mut state, "view.ribbonCollapsed", None, &mut cb);
        assert!(!state.chrome.ribbon_collapsed);
        HostChromeRouter::activate_slot(&mut state, "view.ribbonCollapsed", None, &mut cb);
        assert!(state.chrome.ribbon_collapsed);

        // Body story: Header & Footer and Equation contextual tabs must be hidden.
        let body_tabs = HostChromeRouter::project_ribbon_tabs(&state.session, &state.chrome);
        assert!(!body_tabs.iter().any(|t| t.id == "headerFooter"));
        assert!(!body_tabs.iter().any(|t| t.id == "equation"));

        // HeaderFooter story: Header & Footer contextual tab activates.
        state
            .session
            .execute_command(rocx_commands::CommandRequest::new(
                CommandId::new("insert.headerFooter").unwrap(),
                serde_json::json!({ "action": "create", "kind": "header", "type": "default" }),
            ))
            .unwrap();
        let hdr_part = PartId::new("word/header1.xml").unwrap();
        let hdr_p0 = state
            .session
            .package()
            .part(&hdr_part)
            .and_then(|p| {
                p.root
                    .children
                    .iter()
                    .find_map(|c| c.as_element().map(|e| e.id))
            })
            .expect("header paragraph");
        let hdr_rel = state
            .session
            .package()
            .relationships()
            .for_owner(Some(state.session.package().main_part_id()))
            .iter()
            .find(|r| r.raw_target == "header1.xml")
            .map(|r| r.id.clone())
            .expect("header rel");
        state
            .session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::HeaderFooter { rel_id: hdr_rel },
                CaretPosition {
                    part_id: hdr_part,
                    paragraph_id: hdr_p0,
                    utf16_offset: 0,
                },
            ))
            .unwrap();

        let hf_tabs = HostChromeRouter::project_ribbon_tabs(&state.session, &state.chrome);
        assert!(hf_tabs.iter().any(|t| t.id == "headerFooter"));

        // Close Header & Footer returns to Body and hides contextual tab.
        HostChromeRouter::activate_slot(&mut state, "headerFooter.close", None, &mut cb);
        let after_close_tabs = HostChromeRouter::project_ribbon_tabs(&state.session, &state.chrome);
        assert!(!after_close_tabs.iter().any(|t| t.id == "headerFooter"));

        // Equation in Body: Equation contextual tab activates.
        state
            .session
            .execute_command(rocx_commands::CommandRequest::new(
                CommandId::new("insert.equation").unwrap(),
                serde_json::json!({ "linearText": "x^2+1" }),
            ))
            .unwrap();
        let eq_tabs = HostChromeRouter::project_ribbon_tabs(&state.session, &state.chrome);
        assert!(eq_tabs.iter().any(|t| t.id == "equation"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn task7_dialogs_settings_and_insert_table_dialog_trigger_route_across_chrome() {
        let root = std::env::temp_dir().join(format!("rocx-router-t7-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let profile = ProfilePaths::from_root(&root);
        let settings = profile.ensure_initialized().expect("init");
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut cb = RecordingCallbacks::default();

        for (slot_id, payload, expected_dialog) in [
            ("app.settings", None, ActiveDialog::Settings),
            ("file.properties", None, ActiveDialog::DocumentProperties),
            ("edit.goTo", None, ActiveDialog::GoTo),
            ("insert.symbol", None, ActiveDialog::InsertSymbol),
            ("insert.dropCap", None, ActiveDialog::DropCap),
            ("layout.lineNumbers", None, ActiveDialog::LineNumbers),
            (
                "layout.lineNumbers",
                Some(serde_json::json!("options")),
                ActiveDialog::LineNumbers,
            ),
            (
                "insert.table",
                Some(serde_json::json!({ "dialog": true })),
                ActiveDialog::InsertTable,
            ),
        ] {
            let res = HostChromeRouter::activate_slot(&mut state, slot_id, payload, &mut cb);
            assert_eq!(
                res,
                ChromeActivationResult::DialogOpened {
                    slot_id,
                    dialog: expected_dialog,
                }
            );
            assert_eq!(state.chrome.active_dialog, expected_dialog);
        }

        // `app.settings` stays enabled even in ReadMode.
        state
            .session
            .set_view_mode(rocx_contracts::DocumentViewMode::ReadMode);
        assert!(
            HostChromeRouter::slot_state(&state.session, &state.chrome, "app.settings").enabled
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn preload_style_id_opens_style_dialogs_without_mutating_revision() {
        let root = std::env::temp_dir().join("rocx-preload-style-dialog-test");
        let _ = std::fs::remove_dir_all(&root);
        let tpl = rocx_store::embedded_default_normal_dotx();
        let pkg = rocx_store::new_document_from_template(&tpl, None, true).expect("template");
        let session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        let profile = crate::profile::ProfilePaths::from_root(root.clone());
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            crate::profile::DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut cb = RecordingCallbacks::default();
        let rev_before = state.session.store().revision();

        assert!(super::is_preload_only_style_dialog_payload(
            "table.style",
            Some(&serde_json::json!({ "styleId": "TableGrid" })),
        ));

        for (slot_id, sid, expected_dialog) in [
            ("styles.modify", "Heading1", ActiveDialog::ModifyStyle),
            (
                "table.editTableStyle",
                "TableGrid",
                ActiveDialog::TableStyle,
            ),
        ] {
            let res = HostChromeRouter::activate_slot(
                &mut state,
                slot_id,
                Some(serde_json::json!({ "styleId": sid })),
                &mut cb,
            );
            assert_eq!(
                res,
                ChromeActivationResult::DialogOpened {
                    slot_id,
                    dialog: expected_dialog,
                }
            );
            assert_eq!(state.chrome.active_dialog, expected_dialog);
            assert_eq!(state.session.store().revision(), rev_before);
        }

        // Full parameter objects still execute headless command mutations cleanly.
        let mut_res = HostChromeRouter::activate_slot(
            &mut state,
            "table.editTableStyle",
            Some(serde_json::json!({ "styleId": "TableGrid", "rowBandSize": 2 })),
            &mut cb,
        );
        assert_eq!(
            mut_res,
            ChromeActivationResult::Executed {
                slot_id: "table.editTableStyle",
                changed: true,
            }
        );
        assert_ne!(state.session.store().revision(), rev_before);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn line_numbers_slot_routes_presets_and_opens_dialog() {
        let root = std::env::temp_dir().join(format!("rocx-router-linenum-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let profile = ProfilePaths::from_root(&root);
        let settings = profile.ensure_initialized().expect("init");
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut cb = RecordingCallbacks::default();

        assert_eq!(
            HostChromeRouter::activate_slot(&mut state, "layout.lineNumbers", None, &mut cb),
            ChromeActivationResult::DialogOpened {
                slot_id: "layout.lineNumbers",
                dialog: ActiveDialog::LineNumbers,
            }
        );
        state.chrome.active_dialog = ActiveDialog::None;
        assert_eq!(
            HostChromeRouter::activate_slot(
                &mut state,
                "layout.lineNumbers",
                Some(serde_json::json!("options")),
                &mut cb,
            ),
            ChromeActivationResult::DialogOpened {
                slot_id: "layout.lineNumbers",
                dialog: ActiveDialog::LineNumbers,
            }
        );
        state.chrome.active_dialog = ActiveDialog::None;
        assert_eq!(
            HostChromeRouter::activate_slot(
                &mut state,
                "layout.lineNumbers",
                Some(serde_json::json!({ "mode": "options" })),
                &mut cb,
            ),
            ChromeActivationResult::DialogOpened {
                slot_id: "layout.lineNumbers",
                dialog: ActiveDialog::LineNumbers,
            }
        );
        state.chrome.active_dialog = ActiveDialog::None;
        assert_eq!(
            HostChromeRouter::activate_slot(
                &mut state,
                "layout.lineNumbers",
                Some(serde_json::json!("continuous")),
                &mut cb,
            ),
            ChromeActivationResult::Executed {
                slot_id: "layout.lineNumbers",
                changed: true,
            }
        );
        assert!(
            HostChromeRouter::slot_state(&state.session, &state.chrome, "layout.lineNumbers")
                .active
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn table_formula_slot_opens_dialog_in_table_and_is_disabled_outside_table() {
        let root = std::env::temp_dir().join(format!("rocx-router-tblform-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let profile = ProfilePaths::from_root(&root);
        let settings = profile.ensure_initialized().expect("init");
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut cb = RecordingCallbacks::default();

        assert!(
            !HostChromeRouter::slot_state(&state.session, &state.chrome, "table.formula").enabled
        );
        assert_eq!(
            super::dialog_for_slot("table.formula"),
            Some(ActiveDialog::TableFormula)
        );
        let _ = HostChromeRouter::activate_slot(
            &mut state,
            "insert.table",
            Some(serde_json::json!({ "rows": 2, "cols": 2 })),
            &mut cb,
        );
        assert!(
            HostChromeRouter::slot_state(&state.session, &state.chrome, "table.formula").enabled
        );
        assert_eq!(
            HostChromeRouter::activate_slot(&mut state, "table.formula", None, &mut cb),
            ChromeActivationResult::DialogOpened {
                slot_id: "table.formula",
                dialog: ActiveDialog::TableFormula,
            }
        );
        assert_eq!(state.chrome.active_dialog, ActiveDialog::TableFormula);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn table_sort_and_convert_slots_map_to_dialogs_and_respect_table_context() {
        let root = std::env::temp_dir().join(format!("rocx-router-tblsort-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let profile = ProfilePaths::from_root(&root);
        let settings = profile.ensure_initialized().expect("init");
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut cb = RecordingCallbacks::default();

        assert!(
            HostChromeRouter::slot_state(&state.session, &state.chrome, "table.convertTextToTable")
                .enabled
        );
        assert!(!HostChromeRouter::slot_state(&state.session, &state.chrome, "table.sort").enabled);
        assert!(
            !HostChromeRouter::slot_state(
                &state.session,
                &state.chrome,
                "table.convertTableToText"
            )
            .enabled
        );
        assert_eq!(
            super::dialog_for_slot("table.sort"),
            Some(ActiveDialog::TableSort)
        );
        assert_eq!(
            super::dialog_for_slot("table.convertTextToTable"),
            Some(ActiveDialog::ConvertTextTable {
                table_to_text: false
            })
        );
        assert_eq!(
            super::dialog_for_slot("table.convertTableToText"),
            Some(ActiveDialog::ConvertTextTable {
                table_to_text: true
            })
        );
        assert_eq!(
            HostChromeRouter::activate_slot(&mut state, "table.convertTextToTable", None, &mut cb),
            ChromeActivationResult::DialogOpened {
                slot_id: "table.convertTextToTable",
                dialog: ActiveDialog::ConvertTextTable {
                    table_to_text: false
                },
            }
        );

        let _ = HostChromeRouter::activate_slot(
            &mut state,
            "insert.table",
            Some(serde_json::json!({ "rows": 2, "cols": 2 })),
            &mut cb,
        );
        assert!(HostChromeRouter::slot_state(&state.session, &state.chrome, "table.sort").enabled);
        assert!(
            HostChromeRouter::slot_state(&state.session, &state.chrome, "table.convertTableToText")
                .enabled
        );
        assert_eq!(
            HostChromeRouter::activate_slot(&mut state, "table.sort", None, &mut cb),
            ChromeActivationResult::DialogOpened {
                slot_id: "table.sort",
                dialog: ActiveDialog::TableSort,
            }
        );
        assert_eq!(
            HostChromeRouter::activate_slot(&mut state, "table.convertTableToText", None, &mut cb),
            ChromeActivationResult::DialogOpened {
                slot_id: "table.convertTableToText",
                dialog: ActiveDialog::ConvertTextTable {
                    table_to_text: true
                },
            }
        );
        assert_eq!(
            HostChromeRouter::activate_slot(&mut state, "insert.markIndexEntry", None, &mut cb),
            ChromeActivationResult::DialogOpened {
                slot_id: "insert.markIndexEntry",
                dialog: ActiveDialog::MarkIndexEntry,
            }
        );
        assert_eq!(
            HostChromeRouter::activate_slot(&mut state, "insert.index", None, &mut cb),
            ChromeActivationResult::DialogOpened {
                slot_id: "insert.index",
                dialog: ActiveDialog::InsertIndex,
            }
        );
        assert_eq!(
            HostChromeRouter::activate_slot(&mut state, "index.applyConcordance", None, &mut cb),
            ChromeActivationResult::HostActionRequested {
                slot_id: "index.applyConcordance",
                action: HostRequestedAction::ApplyConcordance,
            }
        );
        assert_eq!(
            HostChromeRouter::activate_slot(
                &mut state,
                "bibliography.manageSources",
                None,
                &mut cb
            ),
            ChromeActivationResult::DialogOpened {
                slot_id: "bibliography.manageSources",
                dialog: ActiveDialog::ManageSources,
            }
        );
        assert_eq!(
            HostChromeRouter::activate_slot(
                &mut state,
                "bibliography.insertCitation",
                None,
                &mut cb
            ),
            ChromeActivationResult::DialogOpened {
                slot_id: "bibliography.insertCitation",
                dialog: ActiveDialog::InsertCitation,
            }
        );

        let _ = state
            .session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("review.setDocumentProtection").unwrap(),
                serde_json::json!({ "edit": "readOnly", "enforced": true }),
            ));
        assert!(
            !HostChromeRouter::slot_state(
                &state.session,
                &state.chrome,
                "bibliography.insertCitation"
            )
            .enabled
        );
        assert!(
            !HostChromeRouter::slot_state(&state.session, &state.chrome, "bibliography.style")
                .enabled
        );
        assert!(
            !HostChromeRouter::slot_state(
                &state.session,
                &state.chrome,
                "bibliography.insertBibliography"
            )
            .enabled
        );
        assert!(!HostChromeRouter::slot_state(&state.session, &state.chrome, "table.sort").enabled);
        assert!(
            !HostChromeRouter::slot_state(
                &state.session,
                &state.chrome,
                "table.convertTextToTable"
            )
            .enabled
        );
        assert!(
            !HostChromeRouter::slot_state(
                &state.session,
                &state.chrome,
                "table.convertTableToText"
            )
            .enabled
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn shape_context_tab_activates_only_for_wsp_and_opens_shape_dialogs() {
        let root = std::env::temp_dir().join(format!("rocx-router-shape-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let profile = ProfilePaths::from_root(&root);
        let settings = profile.ensure_initialized().expect("init");
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut cb = RecordingCallbacks::default();

        // Activating `insert.shape` with None opens InsertShape dialog.
        assert_eq!(
            HostChromeRouter::activate_slot(&mut state, "insert.shape", None, &mut cb),
            ChromeActivationResult::DialogOpened {
                slot_id: "insert.shape",
                dialog: ActiveDialog::InsertShape,
            }
        );

        // Activating `insert.textBox` inserts and selects a text box, revealing Shape Format tab and hiding Picture tab.
        assert_eq!(
            HostChromeRouter::activate_slot(&mut state, "insert.textBox", None, &mut cb),
            ChromeActivationResult::Executed {
                slot_id: "insert.textBox",
                changed: true,
            }
        );
        let tabs = HostChromeRouter::project_ribbon_tabs(&state.session, &state.chrome);
        assert!(tabs.iter().any(|t| t.id == "shape"));
        assert!(!tabs.iter().any(|t| t.id == "picture"));

        // Activating `shape.properties`, `shape.editText`, `shape.linkTextBox` opens ShapeProperties dialog.
        for slot_id in ["shape.properties", "shape.editText", "shape.linkTextBox"] {
            assert_eq!(
                HostChromeRouter::activate_slot(&mut state, slot_id, None, &mut cb),
                ChromeActivationResult::DialogOpened {
                    slot_id,
                    dialog: ActiveDialog::ShapeProperties,
                }
            );
        }
        assert_eq!(
            HostChromeRouter::activate_slot(&mut state, "shape.resize", None, &mut cb),
            ChromeActivationResult::DialogOpened {
                slot_id: "shape.resize",
                dialog: ActiveDialog::ShapeResize,
            }
        );
        assert_eq!(
            super::dialog_for_slot("image.resize"),
            Some(ActiveDialog::ImageResize)
        );
        assert_eq!(
            HostChromeRouter::activate_slot(&mut state, "insert.smartArt", None, &mut cb),
            ChromeActivationResult::DialogOpened {
                slot_id: "insert.smartArt",
                dialog: ActiveDialog::SmartArt,
            }
        );
        assert_eq!(
            HostChromeRouter::activate_slot(&mut state, "insert.barcode", None, &mut cb),
            ChromeActivationResult::DialogOpened {
                slot_id: "insert.barcode",
                dialog: ActiveDialog::InsertBarcode,
            }
        );
        assert_eq!(
            HostChromeRouter::activate_slot(
                &mut state,
                "insert.barcode",
                Some(serde_json::Value::String("qrCode".to_owned())),
                &mut cb,
            ),
            ChromeActivationResult::Executed {
                slot_id: "insert.barcode",
                changed: true,
            }
        );
        assert!(rocx_commands::selected_drawing_is_barcode(&state.session));
        assert_eq!(
            HostChromeRouter::activate_slot(
                &mut state,
                "insert.smartArt",
                Some(serde_json::Value::String("basicBlockList".to_owned())),
                &mut cb,
            ),
            ChromeActivationResult::Executed {
                slot_id: "insert.smartArt",
                changed: true,
            }
        );
        let sa_tabs = HostChromeRouter::project_ribbon_tabs(&state.session, &state.chrome);
        assert!(!sa_tabs.iter().any(|t| t.id == "picture"));
        assert!(!sa_tabs.iter().any(|t| t.id == "shape"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn equation_tools_ribbon_and_classic_slots_open_editor_or_remove() {
        let root = std::env::temp_dir().join(format!(
            "rocx-chrome-eq-tools-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let profile = ProfilePaths::from_root(&root);
        let settings = profile.ensure_initialized().expect("init");
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut cb = RecordingCallbacks::default();

        state
            .session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("insert.equation").unwrap(),
                serde_json::json!({ "latex": r"\frac{a}{b}", "display": false }),
            ))
            .unwrap();

        let tabs = HostChromeRouter::project_ribbon_tabs(&state.session, &state.chrome);
        let eq_tab = tabs
            .iter()
            .find(|t| t.id == "equation")
            .expect("equation tab projected when caret is in equation paragraph");
        let projected_ids: Vec<&str> = eq_tab
            .groups
            .iter()
            .flat_map(|g| g.slots.iter().map(|s| s.descriptor.id))
            .collect();
        for expected in [
            "equation.edit",
            "equation.fraction",
            "equation.sqrt",
            "equation.integral",
            "equation.sum",
            "equation.matrix",
            "equation.brackets",
            "equation.superscript",
            "equation.subscript",
            "equation.remove",
        ] {
            assert!(
                projected_ids.contains(&expected),
                "missing `{expected}` from projected Equation Tools tab"
            );
        }

        for slot_id in [
            "insert.equation",
            "equation.edit",
            "equation.fraction",
            "equation.sqrt",
            "equation.integral",
            "equation.sum",
            "equation.matrix",
            "equation.brackets",
            "equation.superscript",
            "equation.subscript",
        ] {
            assert_eq!(
                HostChromeRouter::activate_slot(&mut state, slot_id, None, &mut cb),
                ChromeActivationResult::DialogOpened {
                    slot_id,
                    dialog: ActiveDialog::Equation,
                }
            );
        }

        assert_eq!(
            HostChromeRouter::activate_slot(&mut state, "equation.remove", None, &mut cb),
            ChromeActivationResult::Executed {
                slot_id: "equation.remove",
                changed: true,
            }
        );
        assert!(!super::selection_in_equation(&state.session));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn m19_proofing_slots_open_expected_dialogs() {
        let root = std::env::temp_dir().join(format!(
            "rocx-chrome-m19-proofing-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let profile = ProfilePaths::from_root(&root);
        let settings = profile.ensure_initialized().expect("init");
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut cb = RecordingCallbacks::default();

        for (slot_id, expected_dialog) in [
            ("tools.thesaurus", ActiveDialog::Thesaurus),
            ("layout.hyphenation", ActiveDialog::Hyphenation),
            ("tools.dictionaries", ActiveDialog::Settings),
        ] {
            assert_eq!(super::dialog_for_slot(slot_id), Some(expected_dialog));
            let res = HostChromeRouter::activate_slot(&mut state, slot_id, None, &mut cb);
            assert_eq!(
                res,
                ChromeActivationResult::DialogOpened {
                    slot_id,
                    dialog: expected_dialog,
                }
            );
            state.chrome.active_dialog = ActiveDialog::None;
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn issue1_lightweight_headers_and_single_projections_match_full_projections() {
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut chrome = crate::state::DesktopChromeState::from_settings(
            &crate::profile::DesktopSettings::default(),
        );
        chrome.show_classic_standard_toolbar = true;
        chrome.show_classic_formatting_toolbar = false;
        chrome.show_classic_reviewing_toolbar = true;

        let full_tabs = HostChromeRouter::project_ribbon_tabs(&session, &chrome);
        let headers = HostChromeRouter::visible_ribbon_tab_headers(&session);
        let tab_ids = HostChromeRouter::visible_ribbon_tab_ids(&session);
        assert_eq!(headers.len(), full_tabs.len());
        assert_eq!(tab_ids.len(), full_tabs.len());
        for (idx, full) in full_tabs.iter().enumerate() {
            assert_eq!(headers[idx].id, full.id);
            assert_eq!(headers[idx].label, full.label);
            assert_eq!(tab_ids[idx], full.id);
            let single =
                HostChromeRouter::project_ribbon_tab(&session, &chrome, full.id).expect("single");
            assert_eq!(&single, full);
        }

        let full_menus = HostChromeRouter::project_classic_menus(&session, &chrome);
        let menu_headers = HostChromeRouter::visible_classic_menu_headers(&session);
        assert_eq!(menu_headers.len(), full_menus.len());
        for (idx, full) in full_menus.iter().enumerate() {
            assert_eq!(menu_headers[idx].id, full.id);
            assert_eq!(menu_headers[idx].label, full.label);
            let single =
                HostChromeRouter::project_classic_menu_at(&session, &chrome, idx).expect("menu");
            assert_eq!(&single, full);
        }

        let visible_toolbars =
            HostChromeRouter::project_visible_classic_toolbars(&session, &chrome);
        let ids: Vec<&str> = visible_toolbars.iter().map(|t| t.id).collect();
        assert_eq!(ids, vec!["standard", "reviewing"]);
    }

    #[test]
    fn file_exit_slot_is_enabled_even_in_read_only_and_dispatches_host_exit() {
        use rocx_commands::CommandRequest;
        use rocx_contracts::CommandId;

        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-router-exit-test"));
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );

        assert!(HostChromeRouter::slot_state(&state.session, &state.chrome, "file.exit").enabled);

        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("review.setDocumentProtection").unwrap(),
                serde_json::json!({ "edit": "readOnly", "enforced": true }),
            ))
            .expect("read-only protection");
        assert!(HostChromeRouter::slot_state(&state.session, &state.chrome, "file.exit").enabled);

        let mut cb = RecordingCallbacks::default();
        let res = HostChromeRouter::activate_slot(&mut state, "file.exit", None, &mut cb);
        assert_eq!(
            res,
            ChromeActivationResult::HostActionRequested {
                slot_id: "file.exit",
                action: HostRequestedAction::Exit,
            }
        );
        assert_eq!(
            cb.host_actions,
            vec![("file.exit", HostRequestedAction::Exit)]
        );
    }

    #[test]
    fn tools_font_viewer_slot_opens_font_viewer_dialog_even_in_read_only() {
        use rocx_commands::CommandRequest;
        use rocx_contracts::CommandId;

        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let profile =
            ProfilePaths::from_root(std::env::temp_dir().join("rocx-router-font-viewer-test"));
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );

        assert!(
            HostChromeRouter::slot_state(&state.session, &state.chrome, "tools.fontViewer").enabled
        );
        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("review.setDocumentProtection").unwrap(),
                serde_json::json!({ "edit": "readOnly", "enforced": true }),
            ))
            .expect("read-only protection");
        assert!(
            HostChromeRouter::slot_state(&state.session, &state.chrome, "tools.fontViewer").enabled
        );

        let mut cb = RecordingCallbacks::default();
        let res = HostChromeRouter::activate_slot(&mut state, "tools.fontViewer", None, &mut cb);
        assert_eq!(
            res,
            ChromeActivationResult::DialogOpened {
                slot_id: "tools.fontViewer",
                dialog: ActiveDialog::FontViewer,
            }
        );
        assert_eq!(state.chrome.active_dialog, ActiveDialog::FontViewer);
        assert_eq!(
            cb.dialogs,
            vec![("tools.fontViewer", ActiveDialog::FontViewer)]
        );
    }

    #[test]
    fn ribbon_group_dialog_launchers_resolve_to_valid_dialogs_and_reflect_live_state() {
        use rocx_commands::{CommandRequest, RIBBON_TABS, slot_descriptor};
        use rocx_contracts::CommandId;

        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let profile =
            ProfilePaths::from_root(std::env::temp_dir().join("rocx-router-launcher-test"));
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );

        let mut verified_groups = 0usize;
        for tab in RIBBON_TABS {
            if tab.is_backstage {
                continue;
            }
            for grp in tab.groups {
                let Some(target) = super::ribbon_group_dialog_launcher(grp.id) else {
                    continue;
                };
                verified_groups += 1;
                assert!(
                    slot_descriptor(target.slot_id).is_some(),
                    "unknown launcher slot `{}` for `{}`",
                    target.slot_id,
                    grp.id
                );
                if target.open_dialog_flag {
                    assert_eq!(target.slot_id, "insert.table");
                } else {
                    assert!(
                        super::dialog_for_slot(target.slot_id).is_some()
                            || target.slot_id == "app.settings",
                        "launcher slot `{}` for `{}` must map to a dialog",
                        target.slot_id,
                        grp.id
                    );
                }
            }
        }
        assert!(verified_groups >= 25);

        // Outside a table context, table.properties is disabled and the table tab is hidden.
        let tabs_before_table =
            HostChromeRouter::project_ribbon_tabs(&state.session, &state.chrome);
        assert!(!tabs_before_table.iter().any(|t| t.id == "table"));
        let projected_table_launcher =
            HostChromeRouter::project_slot(&state.session, &state.chrome, "table.properties")
                .expect("table.properties");
        assert!(!projected_table_launcher.state.enabled);

        let mut cb = RecordingCallbacks::default();
        for (group_id, expected_dialog) in [
            ("home.font", ActiveDialog::Font),
            ("home.paragraph", ActiveDialog::Paragraph),
            ("layout.pageSetup", ActiveDialog::PageSetup),
            ("insert.tables", ActiveDialog::InsertTable),
        ] {
            let target = super::ribbon_group_dialog_launcher(group_id).expect("launcher");
            let payload = target
                .open_dialog_flag
                .then(|| serde_json::json!({ "dialog": true }));
            let res = HostChromeRouter::activate_slot(&mut state, target.slot_id, payload, &mut cb);
            assert_eq!(
                res,
                ChromeActivationResult::DialogOpened {
                    slot_id: target.slot_id,
                    dialog: expected_dialog,
                }
            );
            state.chrome.active_dialog = ActiveDialog::None;
        }

        // Insert a 2x2 table so the contextual Table tab and its Properties launchers become enabled.
        let inserted = HostChromeRouter::activate_slot(
            &mut state,
            "insert.table",
            Some(serde_json::json!({ "rows": 2, "cols": 2, "insertAfter": true })),
            &mut cb,
        );
        assert!(matches!(
            inserted,
            ChromeActivationResult::Executed {
                slot_id: "insert.table",
                changed: true
            }
        ));
        let table_tab =
            HostChromeRouter::project_ribbon_tab(&state.session, &state.chrome, "table")
                .expect("contextual table tab visible");
        for group_id in ["table.style", "table.rowsColumns"] {
            let grp = table_tab
                .groups
                .iter()
                .find(|g| g.id == group_id)
                .expect("table group");
            assert!(
                grp.dialog_launcher
                    .as_ref()
                    .expect("table launcher")
                    .state
                    .enabled
            );
            let target = super::ribbon_group_dialog_launcher(group_id).expect("launcher");
            let res = HostChromeRouter::activate_slot(&mut state, target.slot_id, None, &mut cb);
            assert_eq!(
                res,
                ChromeActivationResult::DialogOpened {
                    slot_id: "table.properties",
                    dialog: ActiveDialog::TableProperties,
                }
            );
            state.chrome.active_dialog = ActiveDialog::None;
        }

        // Read-only protection disables editing dialog launchers like home.font while keeping
        // appearance/find launchers enabled.
        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("review.setDocumentProtection").unwrap(),
                serde_json::json!({ "edit": "readOnly", "enforced": true }),
            ))
            .expect("read-only");
        let home = HostChromeRouter::project_ribbon_tab(&state.session, &state.chrome, "home")
            .expect("home tab");
        let font_grp = home
            .groups
            .iter()
            .find(|g| g.id == "home.font")
            .expect("font");
        assert!(
            !font_grp
                .dialog_launcher
                .as_ref()
                .expect("font launcher")
                .state
                .enabled
        );
        let editing_grp = home
            .groups
            .iter()
            .find(|g| g.id == "home.editing")
            .expect("editing");
        assert!(
            editing_grp
                .dialog_launcher
                .as_ref()
                .expect("editing launcher")
                .state
                .enabled
        );
        let _ = std::fs::remove_dir_all(std::env::temp_dir().join("rocx-router-launcher-test"));
    }

    #[test]
    fn help_menu_slots_are_always_enabled_and_dispatch_host_actions() {
        use rocx_commands::CommandRequest;
        use rocx_contracts::CommandId;

        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-router-help-test"));
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );

        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("review.setDocumentProtection").unwrap(),
                serde_json::json!({ "edit": "readOnly", "enforced": true }),
            ))
            .expect("read-only protection");

        for (slot_id, expected_action) in [
            ("help.onlineHelp", HostRequestedAction::OpenOnlineHelp),
            ("help.howTo", HostRequestedAction::OpenHowToHelp),
            ("help.checkForUpdates", HostRequestedAction::CheckForUpdates),
        ] {
            assert!(
                HostChromeRouter::slot_state(&state.session, &state.chrome, slot_id).enabled,
                "`{slot_id}` must stay enabled in read-only mode"
            );
            let mut cb = RecordingCallbacks::default();
            let res = HostChromeRouter::activate_slot(&mut state, slot_id, None, &mut cb);
            assert_eq!(
                res,
                ChromeActivationResult::HostActionRequested {
                    slot_id,
                    action: expected_action,
                }
            );
            assert_eq!(cb.host_actions, vec![(slot_id, expected_action)]);
        }
        let _ = std::fs::remove_dir_all(std::env::temp_dir().join("rocx-router-help-test"));
    }

    #[test]
    fn check_for_updates_menu_item_is_community_only() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut chrome = crate::state::DesktopChromeState::from_settings(&DesktopSettings::default());
        assert!(chrome.updates_enabled);

        let community_menus = HostChromeRouter::project_classic_menus(&session, &chrome);
        let community_help = community_menus
            .iter()
            .find(|m| m.id == "help")
            .expect("community help menu");
        assert!(
            community_help.items.iter().any(|item| matches!(
                item,
                super::ProjectedClassicMenuItem::Slot(slot) if slot.descriptor.id == "help.checkForUpdates"
            )),
            "Community help menu must include help.checkForUpdates"
        );
        assert!(
            HostChromeRouter::slot_state(&session, &chrome, "help.checkForUpdates").enabled
        );

        chrome.updates_enabled = false;
        let pro_menus = HostChromeRouter::project_classic_menus(&session, &chrome);
        let pro_help = pro_menus
            .iter()
            .find(|m| m.id == "help")
            .expect("pro help menu");
        assert!(
            !pro_help.items.iter().any(|item| matches!(
                item,
                super::ProjectedClassicMenuItem::Slot(slot) if slot.descriptor.id == "help.checkForUpdates"
            )),
            "Non-community help menu must omit help.checkForUpdates"
        );
        assert!(
            !HostChromeRouter::slot_state(&session, &chrome, "help.checkForUpdates").enabled
        );
        let _ = &mut session;
    }

    #[test]
    fn menu_dialog_ellipsis_covers_dialog_and_file_picker_slots() {
        for sid in [
            "edit.find",
            "edit.replace",
            "edit.goTo",
            "file.open",
            "file.print",
            "file.exportPdf",
            "insert.image",
            "insert.shape",
            "table.properties",
            "table.splitCell",
        ] {
            assert!(
                super::slot_opens_dialog_in_menu(sid),
                "`{sid}` should require ellipsis in menus"
            );
        }
        for sid in [
            "file.save",
            "edit.copy",
            "layout.lineNumbers",
            "insert.table",
        ] {
            assert!(
                !super::slot_opens_dialog_in_menu(sid),
                "`{sid}` should not receive automatic menu ellipsis"
            );
        }
        assert_eq!(
            super::ensure_menu_ellipsis("Replace".to_owned()),
            "Replace…"
        );
        assert_eq!(
            super::ensure_menu_ellipsis("Table properties...".to_owned()),
            "Table properties…"
        );
        assert_eq!(super::ensure_menu_ellipsis("Font…".to_owned()), "Font…");
    }

    #[test]
    fn feature_visibility_prunes_ribbon_and_classic_menus() {
        use super::ProjectedClassicMenuItem;

        let root = std::env::temp_dir().join("rocx-router-vis-prune-test");
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let profile = ProfilePaths::from_root(root.clone());
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        state.chrome.feature_visibility = crate::feature_groups::FeatureVisibility::minimal();

        let tabs = HostChromeRouter::project_ribbon_tabs(&state.session, &state.chrome);
        let tab_ids: Vec<&'static str> = tabs.iter().map(|t| t.id).collect();
        assert!(tab_ids.contains(&"home"));
        assert!(tab_ids.contains(&"insert"));
        assert!(tab_ids.contains(&"layout"));
        assert!(tab_ids.contains(&"view"));
        assert!(
            !tab_ids.contains(&"design"),
            "Design tab has only DesignAndBackground slots and must prune in minimal mode"
        );
        assert!(
            !tab_ids.contains(&"references"),
            "References tab must prune when Scientific/LargeDocuments are off"
        );
        let review_tab = tabs
            .iter()
            .find(|t| t.id == "review")
            .expect("Review tab keeps core proofing (spelling/thesaurus/wordCount)");
        let review_slot_ids: Vec<&'static str> = review_tab
            .groups
            .iter()
            .flat_map(|g| g.slots.iter().map(|s| s.descriptor.id))
            .collect();
        assert!(review_slot_ids.contains(&"tools.spelling"));
        assert!(!review_slot_ids.contains(&"review.track_changes"));
        assert!(!review_slot_ids.contains(&"tools.language"));
        assert!(!review_slot_ids.contains(&"review.protectDocument"));
        assert_eq!(
            HostChromeRouter::visible_ribbon_tab_ids_for_chrome(&state.session, &state.chrome),
            tab_ids
        );

        let menus = HostChromeRouter::project_classic_menus(&state.session, &state.chrome);
        assert!(
            !menus.iter().any(|m| m.id == "references"),
            "Empty classic menus must prune in minimal mode"
        );
        for menu in &menus {
            assert!(
                !matches!(
                    menu.items.first(),
                    Some(ProjectedClassicMenuItem::Separator)
                ),
                "menu `{}` must not start with separator",
                menu.id
            );
            assert!(
                !matches!(menu.items.last(), Some(ProjectedClassicMenuItem::Separator)),
                "menu `{}` must not end with separator",
                menu.id
            );
            let has_dup_sep = menu.items.windows(2).any(|pair| {
                matches!(pair[0], ProjectedClassicMenuItem::Separator)
                    && matches!(pair[1], ProjectedClassicMenuItem::Separator)
            });
            assert!(!has_dup_sep, "menu `{}` must collapse separators", menu.id);
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn feature_visibility_blocks_hidden_slot_state_and_activation() {
        use super::ChromeActivationResult;

        let root = std::env::temp_dir().join("rocx-router-vis-block-test");
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let profile = ProfilePaths::from_root(root.clone());
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        state.chrome.feature_visibility = crate::feature_groups::FeatureVisibility::minimal();

        let hidden_state =
            HostChromeRouter::slot_state(&state.session, &state.chrome, "insert.equation");
        assert!(!hidden_state.enabled);
        let cat = rocx_i18n::catalog(state.session.locale());
        assert_eq!(
            hidden_state.disabled_reason,
            cat.translate("disabledReason.featureHidden")
        );

        let mut cb = RecordingCallbacks::default();
        assert_eq!(
            HostChromeRouter::activate_slot(&mut state, "insert.equation", None, &mut cb),
            ChromeActivationResult::Disabled {
                slot_id: "insert.equation",
                reason_key: "disabledReason.featureHidden",
                reason: cat.translate("disabledReason.featureHidden"),
            }
        );
        assert!(cb.dialogs.is_empty());

        let core_res = HostChromeRouter::activate_slot(&mut state, "edit.find", None, &mut cb);
        assert_eq!(
            core_res,
            ChromeActivationResult::DialogOpened {
                slot_id: "edit.find",
                dialog: ActiveDialog::FindReplace { replace: false },
            }
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn master_document_slots_route_show_document_insert_picker_toggle_lock_and_locked_errors() {
        use super::{ChromeActivationResult, HostRequestedAction};
        use rocx_commands::CommandRequest;
        use rocx_contracts::CommandId;
        use rocx_i18n::catalog;
        use serde_json::json;

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let root = std::env::temp_dir().join(format!("rocx-router-master-{nanos}"));
        std::fs::create_dir_all(&root).unwrap();
        let ch1 = root.join("ch1.docx");
        let ch2 = root.join("ch2.docx");
        let master = root.join("book.docx");
        for (p, txt) in [(&ch1, "Alpha"), (&ch2, "Beta")] {
            let mut s = EditorSession::new_blank(SessionConfig::default()).unwrap();
            s.execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": txt }),
            ))
            .unwrap();
            std::fs::write(p, s.package().to_bytes().unwrap()).unwrap();
        }

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("file.saveAs").unwrap(),
                json!({ "path": master.to_string_lossy() }),
            ))
            .unwrap();
        let profile = ProfilePaths::from_root(root.join("profile"));
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut cb = RecordingCallbacks::default();

        // 1. master.showDocument toggles Outline Master tools without mutating document.
        let show_res = HostChromeRouter::activate_slot(&mut state, "master.showDocument", None, &mut cb);
        assert_eq!(
            show_res,
            ChromeActivationResult::HostViewToggled {
                slot_id: "master.showDocument",
                active: true,
            }
        );
        assert!(state.chrome.outline_view.show_master_document_tools);
        assert!(HostChromeRouter::slot_state(&state.session, &state.chrome, "master.showDocument").active);

        // 2. master.insertSubDocument without targetPath requests HostRequestedAction::InsertMasterSubDocument.
        let pick_res = HostChromeRouter::activate_slot(
            &mut state,
            "master.insertSubDocument",
            Some(json!({ "insertAfterBlockId": 1 })),
            &mut cb,
        );
        assert_eq!(
            pick_res,
            ChromeActivationResult::HostActionRequested {
                slot_id: "master.insertSubDocument",
                action: HostRequestedAction::InsertMasterSubDocument,
            }
        );

        // 3. master.insertSubDocument with targetPath executes directly.
        for target in ["ch1.docx", "ch2.docx"] {
            let ins_res = HostChromeRouter::activate_slot(
                &mut state,
                "master.insertSubDocument",
                Some(json!({ "targetPath": target })),
                &mut cb,
            );
            assert!(matches!(
                ins_res,
                ChromeActivationResult::Executed {
                    slot_id: "master.insertSubDocument",
                    changed: true
                }
            ));
        }

        // 4. master.toggleLock with explicit relId locks collapsed subdoc, and merge surfaces subdocLockedError.
        let rel1 = rocx_store::list_master_subdocs(state.session.package())[0].rel_id.clone();
        let rel2 = rocx_store::list_master_subdocs(state.session.package())[1].rel_id.clone();
        let lock_res = HostChromeRouter::activate_slot(
            &mut state,
            "master.toggleLock",
            Some(json!({ "relId": rel1, "locked": true })),
            &mut cb,
        );
        assert!(matches!(
            lock_res,
            ChromeActivationResult::Executed {
                slot_id: "master.toggleLock",
                ..
            }
        ));
        assert!(state.session.subdoc_lock_state(&rel1));

        let merge_err = HostChromeRouter::activate_slot(
            &mut state,
            "master.mergeSubDocuments",
            Some(json!({ "relIds": [rel1, rel2] })),
            &mut cb,
        );
        assert_eq!(
            merge_err,
            ChromeActivationResult::Error {
                slot_id: "master.mergeSubDocuments",
                message: catalog(state.session.locale())
                    .translate("dialogs.masterDocument.subdocLockedError"),
            }
        );

        // 5. master.expandCollapse expands subdocuments, and edit inside locked subdoc surfaces subdocLockedError.
        let exp_res =
            HostChromeRouter::activate_slot(&mut state, "master.expandCollapse", None, &mut cb);
        assert!(matches!(
            exp_res,
            ChromeActivationResult::Executed {
                slot_id: "master.expandCollapse",
                changed: true
            }
        ));
        assert!(state.session.is_master_expanded());

        let locked_block = state.session.master_expansion_state().entries[0].owned_block_ids[0];
        let part_id = state.session.package().main_part_id().clone();
        state
            .session
            .set_selection(rocx_commands::DocumentSelection::collapsed(
                rocx_store::StoryScope::Body,
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id: locked_block,
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        let edit_err = state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "blocked" }),
            ))
            .unwrap_err();
        assert_eq!(
            super::localized_session_command_error(&state.session, "edit.insertText", &edit_err),
            catalog(state.session.locale()).translate("dialogs.masterDocument.subdocLockedError")
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn convert_to_master_slot_state_and_dialog_routing() {
        use rocx_commands::CommandRequest;
        use rocx_contracts::CommandId;
        use serde_json::json;

        assert_eq!(
            super::dialog_for_slot("master.convertToMaster"),
            Some(ActiveDialog::ConvertToMasterDocument)
        );

        let temp_dir = std::env::temp_dir().join(format!(
            "rocx-chrome-convert-master-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let profile = ProfilePaths::from_root(&temp_dir);
        let settings = profile.ensure_initialized().unwrap();
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Chapter 1" }),
            ))
            .unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );

        // Normal document: enabled.
        let normal_st = HostChromeRouter::slot_state(
            &state.session,
            &state.chrome,
            "master.convertToMaster",
        );
        assert!(normal_st.enabled);

        // Read-only mode: still enabled (non-destructive copy).
        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setEditorMode").unwrap(),
                json!({ "mode": "viewing" }),
            ))
            .unwrap();
        let ro_st = HostChromeRouter::slot_state(
            &state.session,
            &state.chrome,
            "master.convertToMaster",
        );
        assert!(ro_st.enabled);

        // Switch back to edit and insert a subdocument: disabled with alreadyMasterDocument.
        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setEditorMode").unwrap(),
                json!({ "mode": "editing" }),
            ))
            .unwrap();
        let mut cb = RecordingCallbacks::default();
        let ins_res = HostChromeRouter::activate_slot(
            &mut state,
            "master.insertSubDocument",
            Some(json!({ "targetPath": "chapter.docx" })),
            &mut cb,
        );
        assert!(matches!(
            ins_res,
            ChromeActivationResult::Executed {
                slot_id: "master.insertSubDocument",
                ..
            }
        ));
        let master_st = HostChromeRouter::slot_state(
            &state.session,
            &state.chrome,
            "master.convertToMaster",
        );
        assert!(!master_st.enabled);
        assert_eq!(
            master_st.reason_key,
            Some("disabledReason.alreadyMasterDocument")
        );

        // Hidden LargeDocuments feature group: disabled with featureHidden.
        state.chrome.feature_visibility.large_documents = false;
        let hidden_st = HostChromeRouter::slot_state(
            &state.session,
            &state.chrome,
            "master.convertToMaster",
        );
        assert!(!hidden_st.enabled);
        assert_eq!(hidden_st.reason_key, Some("disabledReason.featureHidden"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn master_apply_template_slot_state_and_dialog_routing() {
        use rocx_commands::CommandRequest;
        use rocx_contracts::CommandId;
        use serde_json::json;

        assert_eq!(
            super::dialog_for_slot("master.applyTemplateToAll"),
            Some(ActiveDialog::MasterApplyTemplate)
        );

        let temp_dir = std::env::temp_dir().join(format!(
            "rocx-chrome-master-template-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let profile = ProfilePaths::from_root(&temp_dir);
        let settings = profile.ensure_initialized().unwrap();
        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );

        // Plain document with no subdocuments: disabled.
        let plain_st = HostChromeRouter::slot_state(
            &state.session,
            &state.chrome,
            "master.applyTemplateToAll",
        );
        assert!(!plain_st.enabled);

        // Insert a subdocument: enabled.
        let mut cb = RecordingCallbacks::default();
        let ins_res = HostChromeRouter::activate_slot(
            &mut state,
            "master.insertSubDocument",
            Some(json!({ "targetPath": "chapter.docx" })),
            &mut cb,
        );
        assert!(matches!(
            ins_res,
            ChromeActivationResult::Executed {
                slot_id: "master.insertSubDocument",
                ..
            }
        ));
        let master_st = HostChromeRouter::slot_state(
            &state.session,
            &state.chrome,
            "master.applyTemplateToAll",
        );
        assert!(master_st.enabled);

        // Activating with None opens MasterApplyTemplate dialog.
        let dlg_res =
            HostChromeRouter::activate_slot(&mut state, "master.applyTemplateToAll", None, &mut cb);
        assert!(matches!(
            dlg_res,
            ChromeActivationResult::DialogOpened {
                slot_id: "master.applyTemplateToAll",
                dialog: ActiveDialog::MasterApplyTemplate,
            }
        ));
        assert_eq!(
            state.chrome.active_dialog,
            ActiveDialog::MasterApplyTemplate
        );

        // Read-only mode: disabled.
        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setEditorMode").unwrap(),
                json!({ "mode": "viewing" }),
            ))
            .unwrap();
        let ro_st = HostChromeRouter::slot_state(
            &state.session,
            &state.chrome,
            "master.applyTemplateToAll",
        );
        assert!(!ro_st.enabled);

        // Hidden LargeDocuments feature group: disabled with featureHidden.
        state.chrome.feature_visibility.large_documents = false;
        let hidden_st = HostChromeRouter::slot_state(
            &state.session,
            &state.chrome,
            "master.applyTemplateToAll",
        );
        assert!(!hidden_st.enabled);
        assert_eq!(hidden_st.reason_key, Some("disabledReason.featureHidden"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
