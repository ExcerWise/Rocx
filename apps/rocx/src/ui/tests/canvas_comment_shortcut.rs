use super::*;

#[test]
fn canvas_comment_shortcut_opens_comments_panel_and_requests_composer_focus() {
    use crate::keymap_bridge::{KeyDispatch, translate_keystroke};
    use crate::state::{ActivePanel, DocumentWindowState};
    use crate::ui::apply_canvas_comment_shortcut;

    let ctrl_alt_m = gpui_kit::Keystroke {
        modifiers: gpui_kit::Modifiers {
            control: true,
            alt: true,
            ..gpui_kit::Modifiers::default()
        },
        key: "m".to_owned(),
        key_char: None,
    };
    let cmd_alt_m = gpui_kit::Keystroke {
        modifiers: gpui_kit::Modifiers {
            platform: true,
            alt: true,
            ..gpui_kit::Modifiers::default()
        },
        key: "m".to_owned(),
        key_char: None,
    };
    for (ks, platform) in [
        (ctrl_alt_m, rocx_commands::KeyPlatform::Windows),
        (cmd_alt_m, rocx_commands::KeyPlatform::MacOs),
    ] {
        match translate_keystroke(&ks, platform, false) {
            KeyDispatch::Shortcut(req) => {
                assert_eq!(req.command.as_str(), "comment.create");
                assert_eq!(req.params["text"], json!(""));
            }
            other => panic!("expected comment.create shortcut, got {other:?}"),
        }
    }

    let dir = std::env::temp_dir().join(format!("rocx-comment-shortcut-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let profile = ProfilePaths::from_root(dir.clone());
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let mut state = DocumentWindowState::from_startup(
        session,
        profile.clone(),
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let mut focus_composer = false;
    let mut focus_thread = false;

    let res = apply_canvas_comment_shortcut(&mut state, &mut focus_composer, &mut focus_thread);
    assert!(matches!(
        res,
        ChromeActivationResult::HostViewToggled {
            slot_id: "comment.new",
            active: true
        }
    ));
    assert_eq!(state.chrome.active_panel, ActivePanel::Comments);
    assert!(state.session.comments_pane_open());
    assert!(focus_composer);

    // Switching to another panel clears the composer focus flag cleanly.
    let mut cb = crate::chrome_router::NoopChromeCallbacks;
    let switch_res =
        HostChromeRouter::activate_slot(&mut state, "review.reviewing_pane", None, &mut cb);
    let _ = super::super::apply_comment_slot_activation(
        &mut state,
        "review.reviewing_pane",
        &switch_res,
        &mut focus_composer,
        &mut focus_thread,
    );
    assert_eq!(state.chrome.active_panel, ActivePanel::Reviewing);
    assert!(!focus_composer);

    // ReadOnly protection disables comment creation without opening Comments pane.
    let mut ro_pkg = state.session.package().clone();
    rocx_store::ensure_settings_part(&mut ro_pkg).unwrap();
    let prot = rocx_store::OoxmlElement {
        id: rocx_contracts::NodeId(0),
        kind: rocx_store::NodeKind::Generic,
        prefix_tag: rocx_store::PrefixTag::W,
        namespace: rocx_store::XmlNamespace::Wml,
        local_name: Arc::from("documentProtection"),
        meta: None,
        attributes: Box::new([
            rocx_store::OoxmlAttribute::new(
                rocx_store::XmlNamespace::Wml,
                Arc::from("edit"),
                Some(Arc::from("w")),
                "readOnly",
            ),
            rocx_store::OoxmlAttribute::new(
                rocx_store::XmlNamespace::Wml,
                Arc::from("enforcement"),
                Some(Arc::from("w")),
                "1",
            ),
        ]),
        children: Box::new([]),
    };
    rocx_store::upsert_settings_element(&mut ro_pkg, "documentProtection", Some(prot)).unwrap();
    let ro_bytes = ro_pkg.to_bytes().unwrap();
    let (ro_reloaded, _) =
        rocx_store::OoxmlPackage::from_bytes(&ro_bytes, &rocx_contracts::ResourceLimits::DEFAULT)
            .unwrap();
    let ro_session =
        EditorSession::from_package(ro_reloaded, None, SessionConfig::default()).unwrap();
    let mut ro_state = DocumentWindowState::from_startup(
        ro_session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let mut ro_focus_composer = false;
    let mut ro_focus_thread = false;
    let ro_res =
        apply_canvas_comment_shortcut(&mut ro_state, &mut ro_focus_composer, &mut ro_focus_thread);
    assert!(matches!(ro_res, ChromeActivationResult::Disabled { .. }));
    assert_eq!(ro_state.chrome.active_panel, ActivePanel::None);
    assert!(!ro_state.session.comments_pane_open());
    assert!(!ro_focus_composer);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn control_bridge_remote_version_mutations_signal_epoch_without_false_list_invalidation() {
    use std::sync::mpsc;
    use std::time::{SystemTime, UNIX_EPOCH};

    use rocx_commands::ControlClient;
    use rocx_store::TemplateUpdateOutcome;

    use crate::control_bridge::ControlBridge;
    use crate::profile::{ProfilePaths, resolve_version_store};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-remote-ver-{nanos}"));
    let profile = ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().unwrap();
    let sandbox = rocx_commands::PathSandbox::unrestricted();
    let vstore = resolve_version_store(&profile, &sandbox);
    let mut bridge = ControlBridge::start(root.clone(), 0, "remote-ver".to_owned()).unwrap();
    let addr = bridge.local_addr();

    let (cmd_tx, cmd_rx) = mpsc::channel::<(String, serde_json::Value)>();
    let (done_tx, done_rx) = mpsc::channel::<serde_json::Value>();
    let key_dir = root.clone();
    let worker = std::thread::spawn(move || {
        let mut client = ControlClient::connect_from_profile(addr, &key_dir, "remote-ver").unwrap();
        while let Ok((cmd, params)) = cmd_rx.recv() {
            let res = client
                .execute(CommandRequest::new(CommandId::new(&cmd).unwrap(), params))
                .unwrap();
            done_tx.send(res.data).unwrap();
        }
    });

    let mut session = EditorSession::new_blank(SessionConfig {
        version_store: vstore,
        ..SessionConfig::default()
    })
    .unwrap();
    let _ = session.ensure_layout().unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    let (list_empty, _) = drain_remote_command(
        &mut bridge,
        &mut state,
        &cmd_tx,
        &done_rx,
        "version.list",
        json!({}),
    );
    assert!(!list_empty.processed_change);
    assert!(!list_empty.version_history_changed);

    let (save_eff, save_data) = drain_remote_command(
        &mut bridge,
        &mut state,
        &cmd_tx,
        &done_rx,
        "version.saveNamed",
        json!({ "label": "Remote Milestone" }),
    );
    assert!(!save_eff.processed_change);
    assert!(save_eff.version_history_changed);
    let version_id = save_data["version"]["versionId"]
        .as_str()
        .unwrap()
        .to_owned();

    let (list_after_save, _) = drain_remote_command(
        &mut bridge,
        &mut state,
        &cmd_tx,
        &done_rx,
        "version.list",
        json!({}),
    );
    assert!(!list_after_save.processed_change);
    assert!(!list_after_save.version_history_changed);

    let (rename_eff, _) = drain_remote_command(
        &mut bridge,
        &mut state,
        &cmd_tx,
        &done_rx,
        "version.rename",
        json!({ "versionId": version_id, "label": "Renamed Remote" }),
    );
    assert!(!rename_eff.processed_change);
    assert!(rename_eff.version_history_changed);

    let (pin_eff, _) = drain_remote_command(
        &mut bridge,
        &mut state,
        &cmd_tx,
        &done_rx,
        "version.setPinned",
        json!({ "versionId": version_id, "pinned": false }),
    );
    assert!(!pin_eff.processed_change);
    assert!(pin_eff.version_history_changed);

    let (list_after_pin, _) = drain_remote_command(
        &mut bridge,
        &mut state,
        &cmd_tx,
        &done_rx,
        "version.list",
        json!({}),
    );
    assert!(!list_after_pin.processed_change);
    assert!(!list_after_pin.version_history_changed);

    let (del_eff, _) = drain_remote_command(
        &mut bridge,
        &mut state,
        &cmd_tx,
        &done_rx,
        "version.delete",
        json!({ "versionId": version_id }),
    );
    assert!(!del_eff.processed_change);
    assert!(del_eff.version_history_changed);

    let (list_after_del, _) = drain_remote_command(
        &mut bridge,
        &mut state,
        &cmd_tx,
        &done_rx,
        "version.list",
        json!({}),
    );
    assert!(!list_after_del.processed_change);
    assert!(!list_after_del.version_history_changed);

    drop(cmd_tx);
    worker.join().unwrap();
    bridge.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn document_switch_resets_version_inline_state_without_disturbing_same_doc_flows() {
    use std::sync::mpsc;
    use std::time::{SystemTime, UNIX_EPOCH};

    use rocx_commands::ControlClient;
    use rocx_store::TemplateUpdateOutcome;

    use crate::control_bridge::ControlBridge;
    use crate::profile::{ProfilePaths, resolve_version_store};

    assert!(super::super::is_document_switch_file_dialog(
        super::super::FileDialogKind::Open
    ));
    assert!(super::super::is_document_switch_file_dialog(
        super::super::FileDialogKind::NewFromTemplate
    ));
    assert!(!super::super::is_document_switch_file_dialog(
        super::super::FileDialogKind::InsertImage
    ));
    assert!(!super::super::is_document_switch_file_dialog(
        super::super::FileDialogKind::ReplaceImage
    ));
    assert!(!super::super::is_document_switch_file_dialog(
        super::super::FileDialogKind::WatermarkImage
    ));
    assert!(!super::super::is_document_switch_file_dialog(
        super::super::FileDialogKind::ImportStyles
    ));
    assert!(!super::super::is_document_switch_file_dialog(
        super::super::FileDialogKind::CompareDocx
    ));
    assert!(!super::super::is_document_switch_file_dialog(
        super::super::FileDialogKind::MergeDocx
    ));
    assert!(!super::super::is_document_switch_file_dialog(
        super::super::FileDialogKind::ExportRedactedPdf
    ));
    assert!(!super::super::is_document_switch_file_dialog(
        super::super::FileDialogKind::Concordance
    ));
    assert!(!super::super::is_document_switch_file_dialog(
        super::super::FileDialogKind::MasterSubDoc
    ));
    assert!(!super::super::is_document_switch_file_dialog(
        super::super::FileDialogKind::MasterTemplate
    ));

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-doc-switch-ver-{nanos}"));
    let profile = ProfilePaths::from_root(&root);
    let settings = profile.ensure_initialized().unwrap();
    let sandbox = rocx_commands::PathSandbox::unrestricted();
    let vstore = resolve_version_store(&profile, &sandbox);

    let doc_a = root.join("doc-a.docx");
    let doc_b = root.join("doc-b.docx");
    let tpl_c = root.join("tpl-c.dotx");
    write_sample_switch_docs(&doc_a, &doc_b, &tpl_c);

    let bridge = ControlBridge::start(root.clone(), 0, "doc-switch".to_owned()).unwrap();
    let addr = bridge.local_addr();
    let (cmd_tx, cmd_rx) = mpsc::channel::<(String, serde_json::Value)>();
    let (done_tx, done_rx) = mpsc::channel::<serde_json::Value>();
    let key_dir = root.clone();
    let worker = std::thread::spawn(move || {
        let mut client = ControlClient::connect_from_profile(addr, &key_dir, "doc-switch").unwrap();
        while let Ok((cmd, params)) = cmd_rx.recv() {
            let res = client
                .execute(CommandRequest::new(CommandId::new(&cmd).unwrap(), params))
                .unwrap();
            done_tx.send(res.data).unwrap();
        }
    });

    let mut session = EditorSession::new_blank(SessionConfig {
        version_store: vstore,
        ..SessionConfig::default()
    })
    .unwrap();
    let _ = session.ensure_layout().unwrap();
    let state = DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    let mut harness = VersionInlineTestHarness {
        bridge,
        state,
        cmd_tx: Some(cmd_tx),
        done_rx,
        worker: Some(worker),
        epoch: 0,
        pane_key: None,
        renaming_id: None,
        focus_rename: false,
        status_notice: None,
    };
    harness.assert_same_doc_flows(&doc_a);
    harness.assert_doc_switch_flows(&doc_b, &tpl_c);
    harness.shutdown();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn reveal_axis_offset_keeps_margin_and_clamps_to_bounds() {
    assert_eq!(
        reveal_axis_offset(100.0, 400.0, 150.0, 170.0, 24.0, 1000.0),
        None
    );
    assert_eq!(
        reveal_axis_offset(100.0, 400.0, 80.0, 100.0, 24.0, 1000.0),
        Some(56.0)
    );
    assert_eq!(
        reveal_axis_offset(100.0, 400.0, 500.0, 520.0, 24.0, 1000.0),
        Some(144.0)
    );
    assert_eq!(
        reveal_axis_offset(10.0, 400.0, 5.0, 20.0, 24.0, 1000.0),
        Some(0.0)
    );
    assert_eq!(
        reveal_axis_offset(600.0, 400.0, 1380.0, 1400.0, 24.0, 1000.0),
        Some(1000.0)
    );
    assert_eq!(reveal_axis_offset(0.0, 1.0, 50.0, 70.0, 24.0, 500.0), None);
    assert_eq!(
        reveal_axis_offset(100.0, 400.0, 123.7, 140.0, 24.0, 1000.0),
        None
    );
}

#[test]
fn page_scroll_offset_steps_and_clamps_cleanly() {
    assert_eq!(
        page_scroll_offset(0.0, 500.0, PageDirection::Down, 2000.0),
        450.0
    );
    assert_eq!(
        page_scroll_offset(1800.0, 500.0, PageDirection::Down, 2000.0),
        2000.0
    );
    assert_eq!(
        page_scroll_offset(1000.0, 500.0, PageDirection::Up, 2000.0),
        550.0
    );
    assert_eq!(
        page_scroll_offset(100.0, 500.0, PageDirection::Up, 2000.0),
        0.0
    );
    assert_eq!(
        page_scroll_offset(0.0, 500.0, PageDirection::Down, 0.0),
        0.0
    );
}

#[test]
fn reconcile_image_selection_panel_opens_restores_and_respects_manual_close() {
    use crate::state::ActivePanel;

    let img1 = Some(rocx_contracts::NodeId(101));
    let img2 = Some(rocx_contracts::NodeId(202));
    let mut last_selected = None;
    let mut panel_before = None;

    // Selecting an image when Styles panel was open remembers Styles and opens ImageSettings.
    assert_eq!(
        super::super::reconcile_image_selection_panel(
            ActivePanel::Styles,
            &mut last_selected,
            &mut panel_before,
            img1,
        ),
        Some(ActivePanel::ImageSettings)
    );
    assert_eq!(last_selected, img1);
    assert_eq!(panel_before, Some(ActivePanel::Styles));

    // Staying on img1 after user closes sidebar (`ActivePanel::None`) keeps it closed.
    assert_eq!(
        super::super::reconcile_image_selection_panel(
            ActivePanel::None,
            &mut last_selected,
            &mut panel_before,
            img1,
        ),
        None
    );

    // Selecting a different image re-opens ImageSettings.
    assert_eq!(
        super::super::reconcile_image_selection_panel(
            ActivePanel::None,
            &mut last_selected,
            &mut panel_before,
            img2,
        ),
        Some(ActivePanel::ImageSettings)
    );

    // Clearing selection when ImageSettings is open restores the remembered Styles panel.
    assert_eq!(
        super::super::reconcile_image_selection_panel(
            ActivePanel::ImageSettings,
            &mut last_selected,
            &mut panel_before,
            None,
        ),
        Some(ActivePanel::Styles)
    );
    assert_eq!(last_selected, None);
    assert_eq!(panel_before, None);

    // If user switched manually to Navigation while image was selected, deselecting keeps Navigation.
    assert_eq!(
        super::super::reconcile_image_selection_panel(
            ActivePanel::None,
            &mut last_selected,
            &mut panel_before,
            img1,
        ),
        Some(ActivePanel::ImageSettings)
    );
    assert_eq!(
        super::super::reconcile_image_selection_panel(
            ActivePanel::Navigation,
            &mut last_selected,
            &mut panel_before,
            None,
        ),
        None
    );
    assert_eq!(panel_before, None);
}

#[test]
fn selected_picture_node_for_sidebar_and_picture_tab_exclude_ole_and_media_cards() {
    use rocx_commands::{ContextKind, RIBBON_TABS, SessionConfig};
    use rocx_contracts::NodeId;

    let pic_tab = RIBBON_TABS
        .iter()
        .find(|t| t.context == Some(ContextKind::Picture))
        .expect("Picture ribbon tab");
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
    let img = session
        .execute_command(CommandRequest::new(
            CommandId::new("image.insert").unwrap(),
            json!({ "bytesBase64": png_b64, "contentType": "image/png" }),
        ))
        .expect("insert image");
    let pic_id = NodeId(img.data["drawingId"].as_u64().unwrap());
    let mut sel = session.selection().clone();
    sel.set_selected_drawing(Some(pic_id));
    session.set_selection(sel).unwrap();
    assert_eq!(
        super::super::selected_picture_node_for_sidebar(&session),
        Some(pic_id)
    );
    assert!(crate::chrome_router::ribbon_tab_visible(pic_tab, &session));

    // Selecting an inert <w:object> must suppress ImageSettings sidebar and Picture tab.
    let p0 = session.ordered_selection().start.paragraph_id;
    let ole = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.oleObject").unwrap(),
            json!({
                "filename": "memo.pdf",
                "bytesBase64": "JVBERi0xLjQK",
                "paragraphId": p0.0,
                "offset": 0,
            }),
        ))
        .expect("insert ole");
    let ole_id = NodeId(ole.data["nodeId"].as_u64().unwrap());
    let mut ole_sel = session.selection().clone();
    ole_sel.set_selected_drawing(Some(ole_id));
    session.set_selection(ole_sel).unwrap();
    assert_eq!(
        super::super::selected_picture_node_for_sidebar(&session),
        None
    );
    assert!(!crate::chrome_router::ribbon_tab_visible(pic_tab, &session));

    // Selecting an online media card must also suppress ImageSettings sidebar and Picture tab.
    let online = session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.media").unwrap(),
            json!({ "url": "https://example.com/clip.mp4", "title": "Clip" }),
        ))
        .expect("insert online media");
    let media_id = NodeId(online.data["nodeId"].as_u64().unwrap());
    let mut media_sel = session.selection().clone();
    media_sel.set_selected_drawing(Some(media_id));
    session.set_selection(media_sel).unwrap();
    assert_eq!(
        super::super::selected_picture_node_for_sidebar(&session),
        None
    );
    assert!(!crate::chrome_router::ribbon_tab_visible(pic_tab, &session));
}

#[test]
fn reconcile_image_selection_layout_and_escape_preserve_opposite_dock() {
    use rocx_contracts::{NodeId, PaneDockSide};

    use crate::state::ActivePanel;
    use crate::ui::ribbon::NavigationTabKind;
    use crate::ui::side_panes::{PaneDockLayout, open_panel_in_dock};

    let mut layout = PaneDockLayout::default();
    open_panel_in_dock(&mut layout, ActivePanel::Navigation, PaneDockSide::Left);
    open_panel_in_dock(&mut layout, ActivePanel::Comments, PaneDockSide::Right);

    let mut last_selected = None;
    let mut panel_before = None;
    assert!(super::super::reconcile_image_selection_layout(
        &mut layout,
        &mut last_selected,
        &mut panel_before,
        Some(NodeId(10)),
    ));
    assert_eq!(layout.left, ActivePanel::Navigation);
    assert_eq!(layout.right, ActivePanel::ImageSettings);
    assert_eq!(panel_before, Some(ActivePanel::Comments));

    assert!(super::super::reconcile_image_selection_layout(
        &mut layout,
        &mut last_selected,
        &mut panel_before,
        None,
    ));
    assert_eq!(layout.left, ActivePanel::Navigation);
    assert_eq!(layout.right, ActivePanel::Comments);
    assert_eq!(panel_before, None);

    // Escape in Find mode closes only Left Navigation while keeping Right Comments open.
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-dual-esc-test"));
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    state.open_panel_in_dock(ActivePanel::Navigation, PaneDockSide::Left);
    state.open_panel_in_dock(ActivePanel::Comments, PaneDockSide::Right);
    let mut nav_tab = NavigationTabKind::Find;
    assert!(super::super::handle_workspace_escape_action(
        &mut state,
        &mut nav_tab
    ));
    assert_eq!(state.chrome.pane_layout.left, ActivePanel::None);
    assert_eq!(state.chrome.pane_layout.right, ActivePanel::Comments);
    assert!(state.session.comments_pane_open());
    assert_eq!(nav_tab, NavigationTabKind::Headings);
}

#[test]
fn canvas_paint_options_forwards_show_paragraph_marks() {
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-canvas-marks-test"));
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    assert!(!state.chrome.show_paragraph_marks);
    assert!(!super::super::canvas_paint_options(&state).show_formatting_marks);

    state.chrome.show_paragraph_marks = true;
    assert!(super::super::canvas_paint_options(&state).show_formatting_marks);
}

#[test]
fn canvas_paint_options_resolves_document_page_background_color() {
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-canvas-bgcolor-test"));
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    assert_eq!(
        super::super::canvas_paint_options(&state).paper_color,
        super::super::Rgba8::WHITE
    );

    state
        .session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("design.pageColor").unwrap(),
            serde_json::json!({ "color": "#DDEBF7" }),
        ))
        .unwrap();
    assert_eq!(
        super::super::canvas_paint_options(&state).paper_color,
        super::super::Rgba8::rgb(0xDD, 0xEB, 0xF7)
    );

    state
        .session
        .execute_command(rocx_commands::CommandRequest::new(
            rocx_contracts::CommandId::new("design.pageColor").unwrap(),
            serde_json::json!({ "color": "clear" }),
        ))
        .unwrap();
    assert_eq!(
        super::super::canvas_paint_options(&state).paper_color,
        super::super::Rgba8::WHITE
    );
}
