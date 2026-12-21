use super::*;

#[test]
fn keytips_classic_mnemonics_and_f6_landmark_traversal_work_across_modes() {
    use std::collections::BTreeSet;

    use rocx_commands::{CLASSIC_MENUS, DEFAULT_QAT_SLOTS, RIBBON_TABS};

    use super::super::keytips::{
        KeyTipLayer, KeyTipState, KeyTipStepOutcome, WorkspaceFocusRegion,
        WorkspaceRegionAvailability, classic_menu_index_for_mnemonic, cycle_workspace_region,
        parse_mnemonic, resolve_keytip_step, tab_keytip_entries, tab_slot_keytip_entries,
    };

    let qat: Vec<String> = DEFAULT_QAT_SLOTS.iter().map(|s| (*s).to_owned()).collect();
    let all_tab_ids: Vec<&'static str> = RIBBON_TABS.iter().map(|t| t.id).collect();
    let top_tabs = tab_keytip_entries(&all_tab_ids);
    let top_codes: BTreeSet<&str> = top_tabs.iter().map(|e| e.code).collect();
    assert_eq!(top_codes.len(), top_tabs.len());

    for tab in RIBBON_TABS {
        let entries = tab_slot_keytip_entries(tab.id);
        let codes: BTreeSet<&str> = entries.iter().map(|e| e.code).collect();
        assert_eq!(codes.len(), entries.len(), "duplicate code in {}", tab.id);
    }

    let mut kt = KeyTipState::default();
    assert!(kt.toggle_top_bar());
    assert_eq!(kt.layer, KeyTipLayer::TopBar);
    assert_eq!(
        resolve_keytip_step(&mut kt, "h", &qat, &all_tab_ids),
        KeyTipStepOutcome::SelectTab("home")
    );
    assert_eq!(kt.layer, KeyTipLayer::TabCommands("home"));
    assert_eq!(
        resolve_keytip_step(&mut kt, "escape", &qat, &all_tab_ids),
        KeyTipStepOutcome::SteppedBack
    );
    assert_eq!(kt.layer, KeyTipLayer::TopBar);
    assert_eq!(
        resolve_keytip_step(&mut kt, "h", &qat, &all_tab_ids),
        KeyTipStepOutcome::SelectTab("home")
    );
    assert_eq!(
        resolve_keytip_step(&mut kt, "b", &qat, &all_tab_ids),
        KeyTipStepOutcome::ActivateSlot("text.bold")
    );
    assert!(!kt.active);

    assert_eq!(parse_mnemonic("&File"), ("File".to_owned(), Some((0, 'F'))));
    assert_eq!(
        parse_mnemonic("F&ormat"),
        ("Format".to_owned(), Some((1, 'O')))
    );
    let menu_ids: Vec<&str> = CLASSIC_MENUS.iter().map(|m| m.id).collect();
    assert_eq!(classic_menu_index_for_mnemonic(&menu_ids, 'f'), Some(0));
    assert_eq!(classic_menu_index_for_mnemonic(&menu_ids, 'r'), Some(7));

    let all_avail = WorkspaceRegionAvailability {
        chrome: true,
        left_pane: true,
        canvas: true,
        right_pane: true,
        status_bar: true,
    };
    assert_eq!(
        cycle_workspace_region(WorkspaceFocusRegion::Chrome, false, all_avail),
        WorkspaceFocusRegion::LeftPane
    );
    assert_eq!(
        cycle_workspace_region(WorkspaceFocusRegion::StatusBar, false, all_avail),
        WorkspaceFocusRegion::Chrome
    );
    assert_eq!(
        cycle_workspace_region(WorkspaceFocusRegion::Chrome, true, all_avail),
        WorkspaceFocusRegion::StatusBar
    );

    let full_screen_avail = WorkspaceRegionAvailability {
        chrome: false,
        left_pane: false,
        canvas: true,
        right_pane: true,
        status_bar: false,
    };
    assert_eq!(
        cycle_workspace_region(WorkspaceFocusRegion::Canvas, false, full_screen_avail),
        WorkspaceFocusRegion::RightPane
    );
    assert_eq!(
        cycle_workspace_region(WorkspaceFocusRegion::RightPane, false, full_screen_avail),
        WorkspaceFocusRegion::Canvas
    );
}

#[test]
fn collapsed_ribbon_flyout_stays_open_while_buffering_keytips_and_unwinds_cleanly() {
    use rocx_commands::{DEFAULT_QAT_SLOTS, RIBBON_TABS};

    use super::super::keytips::{KeyTipLayer, KeyTipState, KeyTipStepOutcome, resolve_keytip_step};

    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.start_screen.visible = false;
    chrome.ribbon_collapsed = true;
    let qat: Vec<String> = DEFAULT_QAT_SLOTS.iter().map(|s| (*s).to_owned()).collect();
    let tab_ids: Vec<&'static str> = RIBBON_TABS.iter().map(|t| t.id).collect();

    let mut kt = KeyTipState::default();
    assert!(kt.toggle_top_bar());

    // Alt -> H opens Home tab flyout.
    let out_h = resolve_keytip_step(&mut kt, "h", &qat, &tab_ids);
    assert_eq!(out_h, KeyTipStepOutcome::SelectTab("home"));
    super::super::update_collapsed_flyout_after_keytip(&mut chrome, &kt, &out_h);
    assert_eq!(chrome.ribbon_flyout_tab, Some("home"));

    // Typing 'P' buffers "P" (for "PB") and MUST keep the collapsed flyout open.
    let out_p = resolve_keytip_step(&mut kt, "p", &qat, &tab_ids);
    assert_eq!(out_p, KeyTipStepOutcome::Buffering);
    super::super::update_collapsed_flyout_after_keytip(&mut chrome, &kt, &out_p);
    assert_eq!(chrome.ribbon_flyout_tab, Some("home"));

    // First Escape clears buffer "P" while staying in TabCommands("home"): flyout stays open.
    let out_esc1 = resolve_keytip_step(&mut kt, "escape", &qat, &tab_ids);
    assert_eq!(out_esc1, KeyTipStepOutcome::SteppedBack);
    assert_eq!(kt.layer, KeyTipLayer::TabCommands("home"));
    super::super::update_collapsed_flyout_after_keytip(&mut chrome, &kt, &out_esc1);
    assert_eq!(chrome.ribbon_flyout_tab, Some("home"));

    // Second Escape steps back to TopBar: flyout closes cleanly.
    let out_esc2 = resolve_keytip_step(&mut kt, "escape", &qat, &tab_ids);
    assert_eq!(out_esc2, KeyTipStepOutcome::SteppedBack);
    assert_eq!(kt.layer, KeyTipLayer::TopBar);
    super::super::update_collapsed_flyout_after_keytip(&mut chrome, &kt, &out_esc2);
    assert_eq!(chrome.ribbon_flyout_tab, None);
}

#[test]
fn start_screen_dismissal_transitions_focus_to_canvas_only_when_closing() {
    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.start_screen.visible = true;
    assert_eq!(
        super::super::dismiss_start_screen_state(&mut chrome),
        Some(super::super::BackstageFocusTarget::Canvas)
    );
    assert!(!chrome.start_screen.visible);

    // Dismissing again while already hidden returns None without stealing focus.
    assert_eq!(super::super::dismiss_start_screen_state(&mut chrome), None);

    // Escape on Document Library returns to Start Screen when opened from Start Screen,
    // or to Canvas when opened during active editing.
    chrome.document_library.visible = true;
    chrome.document_library.return_to_start_screen = true;
    assert_eq!(
        super::super::handle_workspace_escape_state(&mut chrome),
        (
            true,
            Some(super::super::BackstageFocusTarget::WorkspaceRoot)
        )
    );
    assert!(!chrome.document_library.visible);
    assert!(chrome.start_screen.visible);

    chrome.start_screen.visible = false;
    chrome.document_library.visible = true;
    chrome.document_library.return_to_start_screen = false;
    assert_eq!(
        super::super::handle_workspace_escape_state(&mut chrome),
        (true, Some(super::super::BackstageFocusTarget::Canvas))
    );
    assert!(!chrome.document_library.visible);
    assert!(!chrome.start_screen.visible);
}

#[test]
fn save_start_screen_settings_state_persists_settings_and_returns_to_all() {
    let dir = std::env::temp_dir().join(format!("rocx-save-start-settings-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let profile = ProfilePaths::from_root(dir.clone());
    let settings = profile.ensure_initialized().expect("init profile");
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank session");
    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    state.chrome.start_screen.visible = true;
    state.chrome.start_screen.selected_category = super::super::StartScreenCategory::Settings;
    state.settings.show_start_screen = false;

    super::super::save_start_screen_settings_state(&mut state).expect("save settings");
    assert_eq!(
        state.chrome.start_screen.selected_category,
        super::super::StartScreenCategory::All
    );
    let reloaded = DesktopSettings::load(&profile.settings_path()).expect("reload settings");
    assert!(!reloaded.show_start_screen);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn image_sidebar_command_errors_localize_across_all_14_locales() {
    use rocx_commands::CommandError;
    use rocx_i18n::Locale;
    use rocx_store::StoreRejection;

    let err = CommandError::Rejected(StoreRejection::DocumentProtected);
    let raw = err.to_string();
    let en_msg = super::super::localized_command_error(Locale::En, &err);
    assert!(!en_msg.trim().is_empty() && !en_msg.contains("??"));
    assert_ne!(en_msg, raw);

    for locale in Locale::ALL {
        let msg = super::super::localized_command_error(locale, &err);
        assert!(
            !msg.trim().is_empty() && !msg.contains("??"),
            "broken image error localization in {locale:?}: {msg}"
        );
        if locale != Locale::En {
            assert_ne!(
                msg, raw,
                "image command error stayed raw English in {locale:?}: {msg}"
            );
            assert_ne!(
                msg, en_msg,
                "image command error matched English in {locale:?}: {msg}"
            );
        }
    }
}

#[test]
fn escape_action_cancels_sticky_format_painter() {
    let root = std::env::temp_dir().join("rocx-sticky-painter-escape-test");
    let _ = std::fs::remove_dir_all(&root);
    let profile = ProfilePaths::from_root(root.clone());
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let mut nav_tab = super::super::NavigationTabKind::Headings;

    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.formatPainterToggle").unwrap(),
            serde_json::json!({ "sticky": true }),
        ))
        .unwrap();
    assert!(state.session.format_painter().active);
    assert!(state.session.format_painter().sticky);

    assert!(super::super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
    assert!(!state.session.format_painter().active);
    assert!(!state.session.format_painter().sticky);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn form_canvas_interaction_dialog_and_object_navigator_m18_round_trip() {
    use rocx_i18n::{Locale, catalog};
    use rocx_store::{ContentControlListItem, ContentControlLock, list_document_content_controls};

    use super::super::{NavigatorObjectKind, collect_object_navigator, jump_to_navigator_object};

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

    // 1) ActiveDialog::ContentControl inserts checkbox (tabIndex 1) and dropdown (tabIndex 2) and email text (tabIndex 3).
    let mut cc_chk =
        super::super::dialogs::formatting_dialogs::ContentControlDialogState::from_session(
            &session, None,
        );
    cc_chk.kind = super::super::dialogs::formatting_dialogs::ContentControlDialogKind::Checkbox;
    cc_chk.alias = "Agree".to_owned();
    cc_chk.tag = "agree".to_owned();
    cc_chk.tab_index_text = "1".to_owned();
    cc_chk.checked = false;
    let chk_cmds = cc_chk.to_commands(catalog(Locale::En)).unwrap();
    for cmd in chk_cmds {
        session.execute_command(cmd).unwrap();
    }

    let mut cc_dd =
        super::super::dialogs::formatting_dialogs::ContentControlDialogState::from_session(
            &session, None,
        );
    cc_dd.kind = super::super::dialogs::formatting_dialogs::ContentControlDialogKind::DropDownList;
    cc_dd.alias = "Role".to_owned();
    cc_dd.tag = "role".to_owned();
    cc_dd.tab_index_text = "2".to_owned();
    cc_dd.items = vec![
        ContentControlListItem {
            display_text: "Editor".to_owned(),
            value: "editor".to_owned(),
        },
        ContentControlListItem {
            display_text: "Reviewer".to_owned(),
            value: "reviewer".to_owned(),
        },
    ];
    for cmd in cc_dd.to_commands(catalog(Locale::En)).unwrap() {
        session.execute_command(cmd).unwrap();
    }

    let mut cc_txt =
        super::super::dialogs::formatting_dialogs::ContentControlDialogState::from_session(
            &session, None,
        );
    cc_txt.kind = super::super::dialogs::formatting_dialogs::ContentControlDialogKind::PlainText;
    cc_txt.alias = "Email".to_owned();
    cc_txt.tag = "email".to_owned();
    cc_txt.tab_index_text = "3".to_owned();
    cc_txt.required = true;
    cc_txt.validation_kind =
        super::super::dialogs::formatting_dialogs::ContentControlValidationKind::Email;
    cc_txt.sample_value = "invalid".to_owned();
    assert!(cc_txt.live_validation_error().is_some());
    cc_txt.sample_value = "ada@rocx.dev".to_owned();
    assert!(cc_txt.live_validation_error().is_none());
    for cmd in cc_txt.to_commands(catalog(Locale::En)).unwrap() {
        session.execute_command(cmd).unwrap();
    }

    // 2) Canvas direct click toggles checkbox & opens dropdown inline picker dispatching insert.setContentControlValue.
    let controls = list_document_content_controls(session.package());
    let chk_id = controls[0].sdt_id;
    let dd_id = controls[1].sdt_id;
    let layout = session.ensure_layout().unwrap().clone();
    let (chk_page, chk_pt) =
        super::super::canvas_interaction::sdt_control_center_on_page(&layout, chk_id)
            .expect("checkbox layout rect");
    let chk_outcome =
        super::super::canvas_interaction::apply_canvas_form_click(&mut session, chk_page, chk_pt);
    assert!(matches!(
        chk_outcome,
        Some(
            super::super::canvas_interaction::CanvasFormClickOutcome::CheckboxToggled {
                checked: true,
                ..
            }
        )
    ));

    let layout2 = session.ensure_layout().unwrap().clone();
    let (dd_page, dd_pt) =
        super::super::canvas_interaction::sdt_control_center_on_page(&layout2, dd_id)
            .expect("dropdown layout rect");
    let dd_outcome =
        super::super::canvas_interaction::apply_canvas_form_click(&mut session, dd_page, dd_pt);
    let Some(super::super::canvas_interaction::CanvasFormClickOutcome::OpenPicker(picker)) =
        dd_outcome
    else {
        panic!("expected inline dropdown picker, got {dd_outcome:?}");
    };
    assert_eq!(picker.sdt_id, dd_id);
    super::super::canvas_interaction::apply_inline_form_picker_choice(
        &mut session,
        &picker,
        "reviewer",
    )
    .unwrap();
    assert_eq!(
        list_document_content_controls(session.package())[1].current_value,
        "Reviewer"
    );

    // 3) Tab / Shift+Tab navigates in tabIndex order (dd_id -> txt_id -> dd_id).
    assert!(super::super::canvas_interaction::try_handle_form_tab_key(&mut session, true).unwrap());
    assert_eq!(session.selection().selected_sdt(), Some(controls[2].sdt_id));
    assert!(
        super::super::canvas_interaction::try_handle_form_tab_key(&mut session, false).unwrap()
    );
    assert_eq!(session.selection().selected_sdt(), Some(dd_id));

    // 4) Edit existing control properties via ContentControlDialogState (set lock & validation).
    let mut cc_edit =
        super::super::dialogs::formatting_dialogs::ContentControlDialogState::from_session(
            &session,
            Some(chk_id),
        );
    assert_eq!(cc_edit.editing_sdt_id, Some(chk_id));
    cc_edit.lock = ContentControlLock::ContentLocked;
    cc_edit.alias = "Locked Agree".to_owned();
    for cmd in cc_edit.to_commands(catalog(Locale::En)).unwrap() {
        session.execute_command(cmd).unwrap();
    }
    assert_eq!(
        list_document_content_controls(session.package())[0].lock,
        ContentControlLock::ContentLocked
    );
    assert_eq!(
        crate::chrome_router::dialog_for_slot("form.properties"),
        Some(ActiveDialog::ContentControl)
    );
    assert_eq!(
        crate::chrome_router::dialog_for_slot("insert.contentControl"),
        Some(ActiveDialog::ContentControl)
    );

    // 5) Object Navigator lists Shapes/Text Boxes, SmartArt, Equations, Media/OLE, and Form Controls + click navigation.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.shape").unwrap(),
            serde_json::json!({ "preset": "star5" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.smartArt").unwrap(),
            serde_json::json!({ "layout": "basicProcess" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.equation").unwrap(),
            serde_json::json!({ "latex": "\\frac{a}{b}" }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.media").unwrap(),
            serde_json::json!({ "url": "https://example.com/clip.mp4", "label": "Clip" }),
        ))
        .unwrap();

    let nav_layout = session.ensure_layout().unwrap().clone();
    let nav_model = collect_object_navigator(&mut session, Some(&nav_layout));
    assert!(nav_model.count(NavigatorObjectKind::ShapesAndTextBoxes) >= 1);
    assert!(nav_model.count(NavigatorObjectKind::SmartArt) >= 1);
    assert!(nav_model.count(NavigatorObjectKind::Equations) >= 1);
    assert!(nav_model.count(NavigatorObjectKind::MediaOle) >= 1);
    assert!(nav_model.count(NavigatorObjectKind::FormControls) >= 3);

    for kind in [
        NavigatorObjectKind::ShapesAndTextBoxes,
        NavigatorObjectKind::SmartArt,
        NavigatorObjectKind::Equations,
        NavigatorObjectKind::MediaOle,
        NavigatorObjectKind::FormControls,
    ] {
        let item = &nav_model.items(kind)[0];
        jump_to_navigator_object(&mut session, item).expect("jump succeeds");
    }
}

#[test]
fn issue6_dropped_images_insert_in_forward_order() {
    let dir = std::env::temp_dir().join(format!(
        "rocx-issue6-drop-order-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let make_png = |w: u32, h: u32, path: std::path::PathBuf| {
        let mut img = image::RgbaImage::new(w, h);
        for p in img.pixels_mut() {
            *p = image::Rgba([20, 80, 160, 255]);
        }
        img.save(&path).unwrap();
        path
    };
    let p1 = make_png(16, 16, dir.join("01-first.png"));
    let p2 = make_png(32, 16, dir.join("02-second.png"));
    let p3 = make_png(48, 16, dir.join("03-third.png"));

    let profile = crate::profile::ProfilePaths::from_root(dir.join("profile"));
    let settings = profile.ensure_initialized().unwrap();
    let session = EditorSession::new_blank(rocx_commands::SessionConfig::default()).unwrap();
    let mut state = crate::state::DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let outcome = super::super::execute_dropped_paths_on_state(&mut state, &[p1, p2, p3], None);
    assert_eq!(
        outcome,
        super::super::DroppedPathsExecOutcome::InsertedImages
    );

    let list = state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("doc.listObjects").unwrap(),
            serde_json::json!({}),
        ))
        .unwrap();
    let images = list.data["images"].as_array().expect("images array");
    assert_eq!(images.len(), 3);
    let node_ids: Vec<u64> = images
        .iter()
        .map(|e| e["nodeId"].as_u64().unwrap_or(0))
        .collect();
    assert!(
        node_ids[0] > 0 && node_ids[0] < node_ids[1] && node_ids[1] < node_ids[2],
        "expected document pre-order nodeIds to match forward drop order [img1, img2, img3], got {node_ids:?}"
    );
    fn find_extent_cx(elem: &rocx_store::OoxmlElement) -> Option<u64> {
        if elem.local_name.as_ref() == "extent"
            && let Some(cx) = elem
                .attributes
                .iter()
                .find(|a| a.local_name.as_ref() == "cx")
                .and_then(|a| a.value.parse::<u64>().ok())
        {
            return Some(cx);
        }
        for child in &elem.children {
            if let rocx_store::OoxmlNode::Element(ce) = child
                && let Some(cx) = find_extent_cx(ce)
            {
                return Some(cx);
            }
        }
        None
    }

    let part = state.session.package().main_part();
    let mut cxs = Vec::with_capacity(3);
    for nid in node_ids {
        let drawing = rocx_store::ops::find_element_in_part(part, rocx_contracts::NodeId(nid))
            .expect("drawing element in main part");
        cxs.push(find_extent_cx(drawing).expect("wp:extent cx on drawing"));
    }
    assert!(
        cxs[0] > 0 && cxs[0] < cxs[1] && cxs[1] < cxs[2],
        "expected strictly increasing extent cx for [16px, 32px, 48px] in forward order, got {cxs:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn should_auto_save_docx_guards_non_docx_clean_unsaved_read_only_and_off() {
    use crate::profile::AutoSaveInterval;
    use rocx_io::FormatId;

    assert!(super::super::should_auto_save_docx(
        AutoSaveInterval::Seconds10,
        true,
        false,
        FormatId::Docx,
        false,
        false
    ));
    assert!(!super::super::should_auto_save_docx(
        AutoSaveInterval::Off,
        true,
        false,
        FormatId::Docx,
        false,
        false
    ));
    assert!(!super::super::should_auto_save_docx(
        AutoSaveInterval::Seconds10,
        false,
        false,
        FormatId::Docx,
        false,
        false
    ));
    assert!(!super::super::should_auto_save_docx(
        AutoSaveInterval::Seconds10,
        true,
        true,
        FormatId::Docx,
        false,
        false
    ));
    assert!(!super::super::should_auto_save_docx(
        AutoSaveInterval::Seconds10,
        true,
        false,
        FormatId::Odt,
        false,
        false
    ));
    assert!(!super::super::should_auto_save_docx(
        AutoSaveInterval::Seconds10,
        true,
        false,
        FormatId::Pdf,
        false,
        false
    ));
    assert!(!super::super::should_auto_save_docx(
        AutoSaveInterval::Seconds10,
        true,
        false,
        FormatId::Rtf,
        false,
        false
    ));
    assert!(!super::super::should_auto_save_docx(
        AutoSaveInterval::Seconds10,
        true,
        false,
        FormatId::Docx,
        true,
        false
    ));
    assert!(!super::super::should_auto_save_docx(
        AutoSaveInterval::Seconds10,
        true,
        false,
        FormatId::Docx,
        false,
        true
    ));
}

#[test]
fn file_exit_slot_routes_to_host_exit_and_respects_unsaved_changes_guard() {
    use crate::chrome_router::HostRequestedAction;
    use crate::state::PendingLifecycleAction;

    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-ui-exit-test"));
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    let mut cb = NoopChromeCallbacks;
    let res = HostChromeRouter::activate_slot(&mut state, "file.exit", None, &mut cb);
    assert_eq!(
        res,
        ChromeActivationResult::HostActionRequested {
            slot_id: "file.exit",
            action: HostRequestedAction::Exit,
        }
    );

    assert!(state.request_window_close());
    assert_eq!(state.chrome.active_dialog, ActiveDialog::None);

    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "unsaved" }),
        ))
        .expect("insert text");
    assert!(state.is_dirty());
    assert!(!state.request_window_close());
    assert_eq!(
        state.chrome.active_dialog,
        ActiveDialog::UnsavedChangesPrompt
    );
    assert_eq!(
        state.pending_lifecycle_action,
        Some(PendingLifecycleAction::CloseWindow)
    );

    assert_eq!(
        state.confirm_discard_for_pending(None),
        Some(PendingLifecycleAction::CloseWindow)
    );
    assert!(state.close_confirmed);
    assert!(state.request_window_close());
}

#[test]
fn launch_master_subdoc_sdi_sets_open_path_and_reports_errors() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-ui-master-launch-{nanos}"));
    let chapters = root.join("chapters");
    std::fs::create_dir_all(&chapters).unwrap();
    let master_path = root.join("master.docx");
    let ch1_path = chapters.join("ch1.docx");
    std::fs::write(&master_path, b"master").unwrap();
    std::fs::write(&ch1_path, b"ch1").unwrap();

    let session = EditorSession::from_package(
        rocx_store::OoxmlPackage::new_blank(),
        Some(master_path),
        SessionConfig::default(),
    )
    .expect("from_package");
    let profile = ProfilePaths::from_root(root.join("profile"));
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    state.chrome.last_status_banner = Some("stale notice".to_owned());

    let mut captured_spec = None;
    let launched =
        super::super::launch_master_subdoc_sdi_with(&mut state, "chapters/ch1.docx", |spec| {
            captured_spec = Some(spec.clone());
            Ok(42)
        });
    assert!(launched);
    assert_eq!(
        captured_spec.as_ref().and_then(|s| s.open_path.as_ref()),
        Some(&ch1_path)
    );
    assert!(state.chrome.last_status_banner.is_none());

    // Missing file reports descriptive non-fatal banner without calling spawner.
    let mut spawn_called = false;
    let missing =
        super::super::launch_master_subdoc_sdi_with(&mut state, "chapters/missing.docx", |_| {
            spawn_called = true;
            Ok(1)
        });
    assert!(!missing);
    assert!(!spawn_called);
    assert!(state.chrome.last_status_banner.is_some());

    // Spawn error reports banner cleanly.
    let spawn_err =
        super::super::launch_master_subdoc_sdi_with(&mut state, "chapters/ch1.docx", |_| {
            Err(crate::native_io::NativeIoError::SpawnFailed(
                "denied".to_owned(),
            ))
        });
    assert!(!spawn_err);
    assert!(
        state
            .chrome
            .last_status_banner
            .as_deref()
            .is_some_and(|msg| msg.contains("denied"))
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dialog_close_focus_target_returns_to_workspace_root_for_full_window_overlays() {
    let mut chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    chrome.start_screen.visible = false;
    chrome.document_library.visible = false;
    chrome.backstage_open = false;
    assert!(!super::super::dialogs::dialog_close_returns_to_workspace_root(&chrome));

    chrome.start_screen.visible = true;
    assert!(super::super::dialogs::dialog_close_returns_to_workspace_root(&chrome));

    chrome.start_screen.visible = false;
    chrome.document_library.visible = true;
    assert!(super::super::dialogs::dialog_close_returns_to_workspace_root(&chrome));

    chrome.document_library.visible = false;
    chrome.backstage_open = true;
    assert!(super::super::dialogs::dialog_close_returns_to_workspace_root(&chrome));
}
