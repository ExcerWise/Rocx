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
mod tests;
