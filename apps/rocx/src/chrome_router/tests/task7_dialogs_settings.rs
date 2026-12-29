use super::*;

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
    assert!(HostChromeRouter::slot_state(&state.session, &state.chrome, "app.settings").enabled);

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

    assert!(super::super::is_preload_only_style_dialog_payload(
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
        HostChromeRouter::slot_state(&state.session, &state.chrome, "layout.lineNumbers").active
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

    assert!(!HostChromeRouter::slot_state(&state.session, &state.chrome, "table.formula").enabled);
    assert_eq!(
        super::super::dialog_for_slot("table.formula"),
        Some(ActiveDialog::TableFormula)
    );
    let _ = HostChromeRouter::activate_slot(
        &mut state,
        "insert.table",
        Some(serde_json::json!({ "rows": 2, "cols": 2 })),
        &mut cb,
    );
    assert!(HostChromeRouter::slot_state(&state.session, &state.chrome, "table.formula").enabled);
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
        !HostChromeRouter::slot_state(&state.session, &state.chrome, "table.convertTableToText")
            .enabled
    );
    assert_eq!(
        super::super::dialog_for_slot("table.sort"),
        Some(ActiveDialog::TableSort)
    );
    assert_eq!(
        super::super::dialog_for_slot("table.convertTextToTable"),
        Some(ActiveDialog::ConvertTextTable {
            table_to_text: false
        })
    );
    assert_eq!(
        super::super::dialog_for_slot("table.convertTableToText"),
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
        HostChromeRouter::activate_slot(&mut state, "bibliography.manageSources", None, &mut cb),
        ChromeActivationResult::DialogOpened {
            slot_id: "bibliography.manageSources",
            dialog: ActiveDialog::ManageSources,
        }
    );
    assert_eq!(
        HostChromeRouter::activate_slot(&mut state, "bibliography.insertCitation", None, &mut cb),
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
        !HostChromeRouter::slot_state(&state.session, &state.chrome, "bibliography.insertCitation")
            .enabled
    );
    assert!(
        !HostChromeRouter::slot_state(&state.session, &state.chrome, "bibliography.style").enabled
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
        !HostChromeRouter::slot_state(&state.session, &state.chrome, "table.convertTextToTable")
            .enabled
    );
    assert!(
        !HostChromeRouter::slot_state(&state.session, &state.chrome, "table.convertTableToText")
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
        super::super::dialog_for_slot("image.resize"),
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
    assert!(!super::super::selection_in_equation(&state.session));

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
        assert_eq!(
            super::super::dialog_for_slot(slot_id),
            Some(expected_dialog)
        );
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
    chrome.show_classic_redaction_toolbar = false;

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

    let visible_toolbars = HostChromeRouter::project_visible_classic_toolbars(&session, &chrome);
    let ids: Vec<&str> = visible_toolbars.iter().map(|t| t.id).collect();
    assert_eq!(ids, vec!["standard", "reviewing"]);
}

#[test]
fn redact_area_slot_projects_view_mode_gating_and_clears_image_crop_mode() {
    let root = std::env::temp_dir().join("rocx-redact-area-slot-test");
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

    let initial = HostChromeRouter::slot_state(&state.session, &state.chrome, "review.redactArea");
    assert!(initial.enabled);
    assert!(!initial.active);

    state.chrome.image_crop_mode = true;
    let res = HostChromeRouter::activate_slot(&mut state, "review.redactArea", None, &mut cb);
    assert_eq!(
        res,
        ChromeActivationResult::HostViewToggled {
            slot_id: "review.redactArea",
            active: true,
        }
    );
    assert!(state.chrome.redaction_area_draw_mode);
    assert!(!state.chrome.image_crop_mode);
    assert!(
        HostChromeRouter::slot_state(&state.session, &state.chrome, "review.redactArea").active
    );

    for disabled_mode in [
        rocx_contracts::DocumentViewMode::Outline,
        rocx_contracts::DocumentViewMode::PrintPreview,
        rocx_contracts::DocumentViewMode::ReadMode,
    ] {
        state.session.set_view_mode(disabled_mode);
        let projected =
            HostChromeRouter::slot_state(&state.session, &state.chrome, "review.redactArea");
        assert!(!projected.enabled, "expected disabled in {disabled_mode:?}");
        assert!(!projected.active, "expected inactive in {disabled_mode:?}");
    }

    let _ = std::fs::remove_dir_all(&root);
}
