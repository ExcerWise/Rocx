use super::*;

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
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-router-launcher-test"));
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
            let Some(target) = super::super::ribbon_group_dialog_launcher(grp.id) else {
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
                    super::super::dialog_for_slot(target.slot_id).is_some()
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
    let tabs_before_table = HostChromeRouter::project_ribbon_tabs(&state.session, &state.chrome);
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
        let target = super::super::ribbon_group_dialog_launcher(group_id).expect("launcher");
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
    let table_tab = HostChromeRouter::project_ribbon_tab(&state.session, &state.chrome, "table")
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
        let target = super::super::ribbon_group_dialog_launcher(group_id).expect("launcher");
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
                super::super::ProjectedClassicMenuItem::Slot(slot) if slot.descriptor.id == "help.checkForUpdates"
            )),
            "Community help menu must include help.checkForUpdates"
        );
    assert!(HostChromeRouter::slot_state(&session, &chrome, "help.checkForUpdates").enabled);

    chrome.updates_enabled = false;
    let pro_menus = HostChromeRouter::project_classic_menus(&session, &chrome);
    let pro_help = pro_menus
        .iter()
        .find(|m| m.id == "help")
        .expect("pro help menu");
    assert!(
            !pro_help.items.iter().any(|item| matches!(
                item,
                super::super::ProjectedClassicMenuItem::Slot(slot) if slot.descriptor.id == "help.checkForUpdates"
            )),
            "Non-community help menu must omit help.checkForUpdates"
        );
    assert!(!HostChromeRouter::slot_state(&session, &chrome, "help.checkForUpdates").enabled);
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
            super::super::slot_opens_dialog_in_menu(sid),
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
            !super::super::slot_opens_dialog_in_menu(sid),
            "`{sid}` should not receive automatic menu ellipsis"
        );
    }
    assert_eq!(
        super::super::ensure_menu_ellipsis("Replace".to_owned()),
        "Replace…"
    );
    assert_eq!(
        super::super::ensure_menu_ellipsis("Table properties...".to_owned()),
        "Table properties…"
    );
    assert_eq!(
        super::super::ensure_menu_ellipsis("Font…".to_owned()),
        "Font…"
    );
}

#[test]
fn feature_visibility_prunes_ribbon_and_classic_menus() {
    use super::super::ProjectedClassicMenuItem;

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
    assert!(
        !tab_ids.contains(&"review"),
        "Review tab has only Reviewing slots and must prune in minimal mode"
    );
    let tools_tab = tabs
        .iter()
        .find(|t| t.id == "tools")
        .expect("Tools tab keeps core proofing, utilities, and settings");
    let tools_slot_ids: Vec<&'static str> = tools_tab
        .groups
        .iter()
        .flat_map(|g| g.slots.iter().map(|s| s.descriptor.id))
        .collect();
    assert!(tools_slot_ids.contains(&"tools.spelling"));
    assert!(tools_slot_ids.contains(&"tools.thesaurus"));
    assert!(tools_slot_ids.contains(&"tools.wordCount"));
    assert!(tools_slot_ids.contains(&"app.settings"));
    assert!(!tools_slot_ids.contains(&"tools.language"));
    assert!(!tools_slot_ids.contains(&"file.updateAttachedTemplate"));
    assert!(!tools_slot_ids.contains(&"master.manage"));
    assert!(!tools_slot_ids.contains(&"bibliography.manageSources"));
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
    use super::super::ChromeActivationResult;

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
    use super::super::{ChromeActivationResult, HostRequestedAction};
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
    let show_res =
        HostChromeRouter::activate_slot(&mut state, "master.showDocument", None, &mut cb);
    assert_eq!(
        show_res,
        ChromeActivationResult::HostViewToggled {
            slot_id: "master.showDocument",
            active: true,
        }
    );
    assert!(state.chrome.outline_view.show_master_document_tools);
    assert!(
        HostChromeRouter::slot_state(&state.session, &state.chrome, "master.showDocument").active
    );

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
    let rel1 = rocx_store::list_master_subdocs(state.session.package())[0]
        .rel_id
        .clone();
    let rel2 = rocx_store::list_master_subdocs(state.session.package())[1]
        .rel_id
        .clone();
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
        super::super::localized_session_command_error(&state.session, "edit.insertText", &edit_err),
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
        super::super::dialog_for_slot("master.convertToMaster"),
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
    let normal_st =
        HostChromeRouter::slot_state(&state.session, &state.chrome, "master.convertToMaster");
    assert!(normal_st.enabled);

    // Read-only mode: still enabled (non-destructive copy).
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("view.setEditorMode").unwrap(),
            json!({ "mode": "viewing" }),
        ))
        .unwrap();
    let ro_st =
        HostChromeRouter::slot_state(&state.session, &state.chrome, "master.convertToMaster");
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
    let master_st =
        HostChromeRouter::slot_state(&state.session, &state.chrome, "master.convertToMaster");
    assert!(!master_st.enabled);
    assert_eq!(
        master_st.reason_key,
        Some("disabledReason.alreadyMasterDocument")
    );

    // Hidden LargeDocuments feature group: disabled with featureHidden.
    state.chrome.feature_visibility.large_documents = false;
    let hidden_st =
        HostChromeRouter::slot_state(&state.session, &state.chrome, "master.convertToMaster");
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
        super::super::dialog_for_slot("master.applyTemplateToAll"),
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
    let plain_st =
        HostChromeRouter::slot_state(&state.session, &state.chrome, "master.applyTemplateToAll");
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
    let master_st =
        HostChromeRouter::slot_state(&state.session, &state.chrome, "master.applyTemplateToAll");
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
    let ro_st =
        HostChromeRouter::slot_state(&state.session, &state.chrome, "master.applyTemplateToAll");
    assert!(!ro_st.enabled);

    // Hidden LargeDocuments feature group: disabled with featureHidden.
    state.chrome.feature_visibility.large_documents = false;
    let hidden_st =
        HostChromeRouter::slot_state(&state.session, &state.chrome, "master.applyTemplateToAll");
    assert!(!hidden_st.enabled);
    assert_eq!(hidden_st.reason_key, Some("disabledReason.featureHidden"));

    let _ = std::fs::remove_dir_all(&temp_dir);
}
