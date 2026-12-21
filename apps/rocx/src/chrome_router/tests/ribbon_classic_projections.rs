use super::*;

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

#[test]
fn contextual_tabs_remain_visible_with_parity_under_tracking_and_readonly_and_save_routes_save_as()
{
    assert_contextual_tab_parity("trackRevisions", "disabledReason.trackedOnly", true);
    assert_contextual_tab_parity("readOnly", "disabledReason.viewing", false);
    assert_lossy_and_dotx_save_routes_save_as();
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
        HostChromeRouter::slot_state(&state.session, &state.chrome, "view.navigationPane").active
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
        !HostChromeRouter::slot_state(&state.session, &state.chrome, "view.navigationPane").active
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
    let tools_tab_pos = ribbon_ids.iter().position(|id| *id == "tools").unwrap();
    let view_pos = ribbon_ids.iter().position(|id| *id == "view").unwrap();
    assert_eq!(rev_pos, ref_pos + 1);
    assert_eq!(tools_tab_pos, rev_pos + 1);
    assert_eq!(view_pos, tools_tab_pos + 1);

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

    assert!(!super::super::selection_in_table(&session));
    session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("table.insert").unwrap(),
            serde_json::json!({ "rows": 1, "cols": 1 }),
        ))
        .unwrap();
    let tbl_id = session.store().body().index().tables()[0];
    let tbl = rocx_store::ops::find_element_in_part(session.package().main_part(), tbl_id).unwrap();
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
    assert!(super::super::selection_in_table(&session));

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
            super::super::dialog_for_slot(slot).is_some(),
            "missing dialog for {slot}"
        );
    }
    assert_eq!(super::super::dialog_for_slot("unknown.slot"), None);

    let err = rocx_commands::CommandError::BadRequest("bad".to_owned());
    let msg = super::super::localized_command_error(rocx_i18n::Locale::En, &err);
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
        super::super::dialog_for_slot("review.merge"),
        Some(ActiveDialog::MergeDocuments)
    );
    assert_eq!(
        super::super::dialog_for_slot("review.inspectPrivacy"),
        Some(ActiveDialog::PrivacyInspector)
    );
    assert_eq!(
        super::super::dialog_for_slot("review.redact"),
        Some(ActiveDialog::Redaction)
    );
    let _ = std::fs::remove_dir_all(state.profile.root());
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

    let root = std::env::temp_dir().join(format!("rocx-m14-settings-test-{}", std::process::id()));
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

    let root = std::env::temp_dir().join(format!("rocx-m15-settings-test-{}", std::process::id()));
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
        rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default()).unwrap();
    assert!(!super::super::selection_in_equation(&session));
    session
        .execute_command(rocx_commands::CommandRequest::new(
            CommandId::new("insert.equation").unwrap(),
            serde_json::json!({ "linearText": "a+b" }),
        ))
        .unwrap();
    assert!(super::super::selection_in_equation(&session));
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
