use super::{
    ActiveDialog, ActivePanel, CLASSIC_MENUS, CLASSIC_TOOLBARS, ChromeActivationResult,
    ChromeHostCallbacks, ClassicMenuHeader, CommandId, DesktopChromeState, DocumentWindowState,
    EditorSession, HostChromeRouter, HostRequestedAction, ProjectedClassicMenu,
    ProjectedClassicMenuItem, ProjectedClassicToolbar, ProjectedRibbonTab, ProjectedSlot,
    RIBBON_TABS, RibbonTabHeader, SlotState, Value, catalog, classic_menu_visible,
    classic_menu_visible_for_chrome, collapse_menu_separators, engine_slot_state, execute_slot,
    host_enabled_state, is_line_numbers_options_payload, is_preload_only_style_dialog_payload,
    localized_session_command_error, project_classic_item, project_single_ribbon_tab,
    project_single_slot, ribbon_tab_visible, ribbon_tab_visible_for_chrome, sanitize_qat_slots,
    slot_descriptor, sync_panel_after_slot_exec, sync_status_after_slot_exec, try_always_dialog,
    try_host_action, try_host_dialog, try_host_view_toggle, try_review_panel_or_comment_open,
};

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
            "review.redactPreview" => host_enabled_state(chrome.show_redaction_preview),
            "review.redactArea" => {
                let can = CommandId::new("redact.addRect").map(|cmd| session.can_execute(&cmd));
                let cmd_ok = can.as_ref().is_ok_and(|state| state.enabled);
                let view_ok = !matches!(
                    session.view_mode(),
                    rocx_contracts::DocumentViewMode::Outline
                        | rocx_contracts::DocumentViewMode::PrintPreview
                        | rocx_contracts::DocumentViewMode::ReadMode
                );
                let enabled = cmd_ok && view_ok;
                let (reason_key, disabled_reason) = if !cmd_ok {
                    can.map_or((None, String::new()), |state| {
                        (state.reason_key, state.reason)
                    })
                } else {
                    (None, String::new())
                };
                SlotState {
                    enabled,
                    active: enabled && chrome.redaction_area_draw_mode,
                    reason_key,
                    disabled_reason,
                }
            }
            "view.navigationPane" => {
                host_enabled_state(chrome.is_panel_open(ActivePanel::Navigation))
            }
            "master.showDocument" => {
                host_enabled_state(chrome.outline_view.show_master_document_tools)
            }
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
            "file.print"
            | "file.startScreen"
            | "file.documentLibrary"
            | "file.exit"
            | "window.newWindow"
            | "help.onlineHelp"
            | "help.howTo"
            | "help.about"
            | "app.settings"
            | "tools.fontViewer"
            | "tools.mailMerge" => host_enabled_state(false),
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

    pub(super) fn build_projected_classic_toolbar(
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
                "redaction" => chrome.show_classic_redaction_toolbar,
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
            && value.as_ref().is_none_or(|v| v.get("targetPath").is_none())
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
