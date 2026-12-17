use super::*;

#[test]
fn view_set_editor_mode_viewing_blocks_mutations_without_dirtying() {
    use rocx_contracts::EditorMode;
    use rocx_store::read_document_protection;

    use crate::session::SessionConfig;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert_eq!(session.editor_mode(), EditorMode::Editing);
    assert!(!session.snapshot().dirty);

    assert!(set_editor_mode_test_cmd(&mut session, "viewing").expect("switch to viewing"));
    assert_eq!(session.editor_mode(), EditorMode::Viewing);
    assert_eq!(session.snapshot().editor_mode, EditorMode::Viewing);
    assert!(!session.snapshot().dirty);
    assert!(!read_document_protection(session.package()).enforced);

    for blocked_cmd in [
        "edit.insertText",
        "text.bold",
        "doc.replace",
        "comment.create",
        "review.toggleTrackChanges",
    ] {
        let can = session.can_execute(&CommandId::new(blocked_cmd).unwrap());
        assert!(!can.enabled, "{blocked_cmd} must be disabled in Viewing");
        assert_eq!(can.reason_key, Some("disabledReason.viewing"));
        let err = session
            .execute_command(CommandRequest::new(
                CommandId::new(blocked_cmd).unwrap(),
                json!({}),
            ))
            .expect_err("mutation rejected in Viewing");
        assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
    }

    assert!(
        session
            .can_execute(&CommandId::new("doc.find").unwrap())
            .enabled
    );
    assert!(set_editor_mode_test_cmd(&mut session, "editing").expect("back to editing"));
    assert_eq!(session.editor_mode(), EditorMode::Editing);
    assert!(!session.snapshot().dirty);
    assert!(
        session
            .can_execute(&CommandId::new("edit.insertText").unwrap())
            .enabled
    );

    session
        .execute_command(CommandRequest::new(
            CommandId::new("view.setViewMode").unwrap(),
            json!({ "mode": "readMode" }),
        ))
        .unwrap();
    set_editor_mode_test_cmd(&mut session, "editing").unwrap();
    assert_eq!(session.view_mode(), DocumentViewMode::PrintLayout);
}

#[test]
fn view_set_editor_mode_reviewing_toggles_tracking_and_preserves_across_viewing() {
    use rocx_contracts::{EditorMode, MarkupViewMode};

    use crate::session::SessionConfig;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session.set_markup_mode(MarkupViewMode::NoMarkup);
    session
        .execute_command(CommandRequest::new(
            CommandId::new("view.setViewMode").unwrap(),
            json!({ "mode": "readMode" }),
        ))
        .unwrap();

    assert!(set_editor_mode_test_cmd(&mut session, "reviewing").expect("switch to reviewing"));
    assert_eq!(session.editor_mode(), EditorMode::Reviewing);
    assert!(session.snapshot().track_revisions);
    assert_eq!(session.markup_mode(), MarkupViewMode::SimpleMarkup);
    assert_eq!(session.view_mode(), DocumentViewMode::PrintLayout);

    let rev_before = session.snapshot().revision;
    set_editor_mode_test_cmd(&mut session, "viewing").unwrap();
    assert_eq!(session.snapshot().revision, rev_before);
    assert_eq!(session.editor_mode(), EditorMode::Viewing);

    set_editor_mode_test_cmd(&mut session, "reviewing").unwrap();
    assert_eq!(session.snapshot().revision, rev_before);
    assert_eq!(session.editor_mode(), EditorMode::Reviewing);
    assert!(session.snapshot().track_revisions);

    set_editor_mode_test_cmd(&mut session, "editing").unwrap();
    assert_eq!(session.editor_mode(), EditorMode::Editing);
    assert!(!session.snapshot().track_revisions);
}

#[test]
fn view_set_editor_mode_respects_document_protection_and_rejects_bad_requests() {
    use rocx_contracts::EditorMode;

    use crate::session::SessionConfig;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "readOnly", "enforcement": true }),
        ))
        .unwrap();
    assert_eq!(session.editor_mode(), EditorMode::Viewing);
    for target in ["editing", "reviewing"] {
        let err = set_editor_mode_test_cmd(&mut session, target)
            .expect_err("readOnly rejects Editing/Reviewing");
        assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
    }

    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "none", "enforcement": false }),
        ))
        .unwrap();
    assert_eq!(session.editor_mode(), EditorMode::Editing);
    assert!(!session.is_viewing_mode());

    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "trackedChanges", "enforcement": true }),
        ))
        .unwrap();
    assert_eq!(session.editor_mode(), EditorMode::Reviewing);
    let err_edit = set_editor_mode_test_cmd(&mut session, "editing")
        .expect_err("trackedChanges rejects Editing");
    assert_eq!(err_edit.control_error_code(), ControlErrorCode::Rejected);
    set_editor_mode_test_cmd(&mut session, "viewing").unwrap();
    assert_eq!(session.editor_mode(), EditorMode::Viewing);
    set_editor_mode_test_cmd(&mut session, "reviewing").unwrap();
    assert_eq!(session.editor_mode(), EditorMode::Reviewing);

    for bad in [
        json!({}),
        json!({ "mode": "bogus" }),
        json!({ "mode": "editing", "extra": true }),
        json!({ "mode": 123 }),
    ] {
        let err = session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setEditorMode").unwrap(),
                bad,
            ))
            .expect_err("invalid mode payload rejected");
        assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
    }
}

#[test]
fn doc_set_default_tab_stop_updates_settings_and_rejects_invalid() {
    let pkg = OoxmlPackage::new_blank();
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let cmd_id = CommandId::new("doc.setDefaultTabStop").unwrap();

    let res = session
        .execute_command(CommandRequest::new(cmd_id.clone(), json!({ "pt": 18.0 })))
        .expect("set default tab stop in pt");
    assert_eq!(res.data["twips"], 360);
    assert_eq!(
        rocx_store::read_default_tab_stop_twips(session.package()),
        Some(360)
    );

    let res_tw = session
        .execute_command(CommandRequest::new(cmd_id.clone(), json!({ "twips": 720 })))
        .expect("set default tab stop in twips");
    assert_eq!(res_tw.data["twips"], 720);
    assert_eq!(
        rocx_store::read_default_tab_stop_twips(session.package()),
        Some(720)
    );

    for bad in [
        json!({}),
        json!({ "twips": 0 }),
        json!({ "pt": 2000.0 }),
        json!({ "twips": 360, "pt": 18.0 }),
    ] {
        assert!(
            session
                .execute_command(CommandRequest::new(cmd_id.clone(), bad))
                .is_err()
        );
    }
}

#[test]
fn doc_properties_supports_first_page_number_and_custom_properties_roundtrip() {
    let pkg = OoxmlPackage::new_blank();
    let mut session =
        EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
    let get_id = CommandId::new("doc.getProperties").unwrap();
    let set_id = CommandId::new("doc.setProperties").unwrap();

    let initial = session
        .execute_command(CommandRequest::new(get_id.clone(), json!({})))
        .expect("get initial");
    assert!(initial.data["firstPageNumber"].is_null());
    assert_eq!(initial.data["custom"].as_array().unwrap().len(), 0);

    let updated = session
        .execute_command(CommandRequest::new(
            set_id.clone(),
            json!({
                "firstPageNumber": 6,
                "custom": [
                    { "name": "Owner", "propType": "text", "value": "Ada" },
                    { "name": "Build", "propType": "number", "value": "7" },
                    { "name": "Approved", "propType": "boolean", "value": "true" },
                    { "name": "ReleaseDate", "propType": "date", "value": "2026-04-12" }
                ]
            }),
        ))
        .expect("set custom + firstPageNumber");
    assert_eq!(updated.data["firstPageNumber"], 6);
    assert_eq!(updated.data["custom"].as_array().unwrap().len(), 4);

    let reread = session
        .execute_command(CommandRequest::new(get_id.clone(), json!({})))
        .expect("get updated");
    assert_eq!(reread.data["firstPageNumber"], 6);
    assert_eq!(reread.data["custom"][0]["name"], "Owner");

    let cleared = session
        .execute_command(CommandRequest::new(
            set_id.clone(),
            json!({ "firstPageNumber": null, "custom": [] }),
        ))
        .expect("clear firstPageNumber and custom");
    assert!(cleared.data["firstPageNumber"].is_null());
    assert_eq!(cleared.data["custom"].as_array().unwrap().len(), 0);

    for bad in [
        json!({ "firstPageNumber": 0 }),
        json!({ "firstPageNumber": 10001 }),
        json!({ "firstPageNumber": "six" }),
        json!({ "custom": [{ "name": "Dup", "propType": "text", "value": "1" }, { "name": "dup", "propType": "text", "value": "2" }] }),
    ] {
        assert!(
            session
                .execute_command(CommandRequest::new(set_id.clone(), bad))
                .is_err()
        );
    }
}

#[test]
fn file_open_elevated_sandbox_tier_applies_elevated_xml_node_limit() {
    let root = TempDirGuard::new("elevated_open");
    let docx_path = root.path().join("sample.docx");
    let blank_bytes = EditorSession::new_blank(SessionConfig::default())
        .unwrap()
        .package()
        .to_bytes()
        .unwrap();
    std::fs::write(&docx_path, &blank_bytes).unwrap();

    let tight_limits = rocx_contracts::ResourceLimits {
        max_xml_nodes: 5,
        ..rocx_contracts::ResourceLimits::DEFAULT
    };
    let mut session = EditorSession::new_blank(SessionConfig {
        resource_limits: tight_limits,
        sandbox: crate::sandbox::PathSandbox::confined(
            vec![root.path().to_path_buf()],
            vec![root.path().to_path_buf()],
        ),
        ..SessionConfig::default()
    })
    .unwrap();

    let open_id = CommandId::new("file.open").unwrap();
    let std_err = session
        .execute_command(CommandRequest::new(
            open_id.clone(),
            json!({ "path": docx_path.to_string_lossy(), "sandboxTier": "standard" }),
        ))
        .expect_err("standard tier with tight max_xml_nodes must fail");
    assert!(matches!(
        std_err,
        CommandError::Io(rocx_io::IoError::LimitExceeded(_))
            | CommandError::Engine(rocx_contracts::EngineError::ResourceLimitExceeded(_))
    ));

    let ok = session
        .execute_command(CommandRequest::new(
            open_id,
            json!({ "path": docx_path.to_string_lossy(), "sandboxTier": "elevated" }),
        ))
        .expect("elevated tier must apply ResourceLimits::ELEVATED.max_xml_nodes");
    assert!(ok.changed);
}

#[test]
fn hwpx_save_as_export_open_and_loss_commands_round_trip() {
    assert_eq!(
        EditorSession::infer_format_from_path(Path::new("report.hwpx")),
        Some(FormatId::Hwpx)
    );
    assert_eq!(
        super::super::parse_import_format("HWPX").unwrap(),
        FormatId::Hwpx
    );
    assert_eq!(
        super::super::parse_export_format("hwpx").unwrap(),
        FormatId::Hwpx
    );

    let dir = TempDirGuard::new("hwpx_io_ops");
    let work_dir = dir.path().join("work");
    std::fs::create_dir_all(&work_dir).expect("create work dir");

    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![work_dir.clone()], vec![work_dir.clone()]),
        ..SessionConfig::default()
    })
    .expect("sandboxed session");
    session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "한컴 한글 HWPX 테스트" }),
        ))
        .expect("insert Korean text");

    let exported_path = work_dir.join("export.hwpx");
    let exp = session
        .execute_command(CommandRequest::new(
            CommandId::new("file.export").unwrap(),
            json!({ "path": exported_path.to_string_lossy() }),
        ))
        .expect("file.export hwpx");
    assert!(exp.data["bytes"].as_u64().unwrap_or(0) > 0);
    assert!(exported_path.exists());

    let loss = session
        .execute_command(CommandRequest::new(
            CommandId::new("file.inspectExportLoss").unwrap(),
            json!({ "format": "hwpx" }),
        ))
        .expect("file.inspectExportLoss hwpx");
    assert_eq!(loss.data["format"], "hwpx");

    let saved_path = work_dir.join("saved.hwpx");
    let saved = session
        .execute_command(CommandRequest::new(
            CommandId::new("file.saveAs").unwrap(),
            json!({ "path": saved_path.to_string_lossy() }),
        ))
        .expect("file.saveAs hwpx");
    assert!(
        saved.data["path"]
            .as_str()
            .is_some_and(|p| p.ends_with("saved.hwpx"))
    );
    assert!(saved_path.exists());
    assert!(!session.requires_save_as());
    assert_eq!(session.lifecycle().opened_format, FormatId::Hwpx);

    session
        .execute_command(CommandRequest::new(
            CommandId::new("file.open").unwrap(),
            json!({ "path": exported_path.to_string_lossy() }),
        ))
        .expect("file.open hwpx");
    assert_eq!(session.lifecycle().opened_format, FormatId::Hwpx);
    assert!(!session.requires_save_as());
}

#[test]
fn file_open_as_copy_leaves_document_untitled_and_unbound_across_formats() {
    let dir = TempDirGuard::new("open_as_copy_ops");
    let work_dir = dir.path().join("work");
    std::fs::create_dir_all(&work_dir).expect("create work dir");

    let mut writer = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![work_dir.clone()], vec![work_dir.clone()]),
        ..SessionConfig::default()
    })
    .expect("writer session");
    writer
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Copy source body text" }),
        ))
        .expect("insert text");

    let docx_path = work_dir.join("source.docx");
    writer
        .execute_command(CommandRequest::new(
            CommandId::new("file.saveAs").unwrap(),
            json!({ "path": docx_path.to_string_lossy() }),
        ))
        .expect("save docx");

    let odt_path = work_dir.join("source.odt");
    writer
        .execute_command(CommandRequest::new(
            CommandId::new("file.export").unwrap(),
            json!({ "path": odt_path.to_string_lossy() }),
        ))
        .expect("export odt");

    let md_path = work_dir.join("source.md");
    std::fs::write(&md_path, "# Copy Heading\n\nMarkdown copy text\n").expect("write md");

    let mut reader = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(vec![work_dir.clone()], vec![work_dir.clone()]),
        ..SessionConfig::default()
    })
    .expect("reader session");

    for path in [&docx_path, &odt_path, &md_path] {
        reader
            .execute_command(CommandRequest::new(
                CommandId::new("file.open").unwrap(),
                json!({
                    "path": path.to_string_lossy(),
                    "openAsCopy": true
                }),
            ))
            .expect("open as copy");
        assert_eq!(reader.lifecycle().source_path, None);
        assert_eq!(reader.lifecycle().display_name, None);
        assert!(reader.requires_save_as());

        let save_err = reader
            .execute_command(CommandRequest::new(
                CommandId::new("file.save").unwrap(),
                json!({}),
            ))
            .expect_err("direct save on untitled copy must be rejected");
        assert!(matches!(save_err, CommandError::Rejected(_)));
    }

    let summary = crate::session::compute_package_text_summary(reader.package());
    assert!(summary.word_count >= 3);
}
