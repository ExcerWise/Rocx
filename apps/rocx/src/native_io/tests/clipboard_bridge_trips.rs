use super::*;

#[test]
fn clipboard_bridge_round_trips_rich_text_html_and_rgba_png() {
    let mut src = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let para = src.store_mut().body().index().paragraphs()[0];
    src.execute_command(CommandRequest::new(
        CommandId::new("edit.insertText").unwrap(),
        json!({ "text": "Hello Rich" }),
    ))
    .unwrap();
    src.set_selection(
        DocumentSelection::new(
            StoryScope::Body,
            CaretPosition {
                part_id: src.package().main_part_id().clone(),
                paragraph_id: para,
                utf16_offset: 0,
            },
            CaretPosition {
                part_id: src.package().main_part_id().clone(),
                paragraph_id: para,
                utf16_offset: 10,
            },
        )
        .unwrap(),
    )
    .unwrap();
    src.execute_command(CommandRequest::new(
        CommandId::new("text.bold").unwrap(),
        json!({}),
    ))
    .unwrap();

    let mut os_clip = MockClipboard::default();
    sync_copy_or_cut(&mut src, false, &mut os_clip).unwrap();
    assert_eq!(os_clip.stored.plain_text.as_deref(), Some("Hello Rich"));
    let html = os_clip.stored.word_html.as_deref().unwrap();
    assert!(!extract_html_fragment(html).is_empty());

    let mut dst = EditorSession::new_blank(SessionConfig::default()).unwrap();
    paste_from_backend(&mut dst, PasteMode::KeepSourceFormatting, &mut os_clip).unwrap();
    assert_eq!(dst.snapshot().word_count, 2);

    // Also verify RGBA8 <-> PNG round-trip & image paste injection (`pngBase64`).
    let rgba = vec![
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
    ];
    let png = rgba_image_to_png(2, 2, &rgba).unwrap();
    let (w, h, decoded) = png_to_rgba_image(&png).unwrap();
    assert_eq!((w, h), (2, 2));
    assert_eq!(decoded, rgba);

    let mut img_clip = MockClipboard {
        stored: ClipboardPayload {
            plain_text: None,
            word_html: None,
            ooxml_fragment: None,
            png_bytes: Some(png),
        },
    };
    let mut img_dst = EditorSession::new_blank(SessionConfig::default()).unwrap();
    paste_from_backend(&mut img_dst, PasteMode::KeepSourceFormatting, &mut img_clip).unwrap();
    let has_drawing = img_dst.store_mut().body().index().drawings().len() == 1;
    assert!(has_drawing, "expected pasted PNG to insert drawing node");
}

#[test]
fn clipboard_bridge_enforces_size_and_dimension_limits() {
    let oversized = vec![b'a'; MAX_CLIPBOARD_BYTES + 1];
    let text_too_big = String::from_utf8(oversized).unwrap();
    let mut clip = MockClipboard {
        stored: ClipboardPayload {
            plain_text: Some(text_too_big),
            word_html: None,
            ooxml_fragment: None,
            png_bytes: None,
        },
    };
    let mut dst = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(matches!(
        paste_from_backend(&mut dst, PasteMode::KeepTextOnly, &mut clip),
        Err(NativeIoError::PayloadTooLarge(_))
    ));

    let bad_dim = rgba_image_to_png((MAX_IMAGE_DIMENSION_PX + 1) as usize, 1, &[0; 4]);
    assert!(matches!(bad_dim, Err(NativeIoError::InvalidImage(_))));

    let too_big_png = vec![0u8; MAX_CLIPBOARD_IMAGE_BYTES + 1];
    assert!(matches!(
        png_to_rgba_image(&too_big_png),
        Err(NativeIoError::PayloadTooLarge(_))
    ));
}

#[test]
fn file_dialog_filters_cover_docx_dotx_md_pdf_and_default_save_as_for_lossy_call4() {
    let open_filters = file_filters_for_kind(FileDialogKind::Open);
    let open_exts: Vec<&str> = open_filters
        .iter()
        .flat_map(|f| f.extensions.iter().copied())
        .collect();
    for expected in ["docx", "dotx", "md", "markdown", "odt", "pdf"] {
        assert!(open_exts.contains(&expected), "missing Open ext {expected}");
    }
    let cmp_filters = file_filters_for_kind(FileDialogKind::CompareDocx);
    assert_eq!(cmp_filters.len(), 1);
    assert_eq!(cmp_filters[0].extensions, &["docx"]);

    let save_as_filters = file_filters_for_kind(FileDialogKind::SaveAs);
    let save_as_exts: Vec<&str> = save_as_filters
        .iter()
        .flat_map(|f| f.extensions.iter().copied())
        .collect();
    for expected in ["docx", "odt", "md", "markdown", "dotx"] {
        assert!(
            save_as_exts.contains(&expected),
            "missing SaveAs ext {expected}"
        );
    }
    let save_as_md_filters = file_filters_for_kind(FileDialogKind::SaveAsMarkdown);
    assert_eq!(save_as_md_filters[0].extensions, &["md", "markdown"]);

    let profile = ProfilePaths::from_root(PathBuf::from("test-profile"));

    // Lossy PDF import must still default Save As to `.docx`.
    let mut pdf_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    pdf_session.lifecycle_mut().opened_format = FormatId::Pdf;
    pdf_session.lifecycle_mut().lossy_source = true;
    pdf_session.lifecycle_mut().display_name = Some("scan.pdf".to_owned());
    let pdf_target = default_save_target_for_session(&pdf_session, &profile, false);
    assert_eq!(pdf_target.kind, FileDialogKind::SaveAs);
    assert_eq!(pdf_target.file_name, "scan.docx");

    // Native Markdown opened from disk defaults Save As to `.md` with SaveAsMarkdown filter order,
    // while `default_docx_save_target` suggests `.docx`.
    let mut md_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    md_session.lifecycle_mut().opened_format = FormatId::Markdown;
    md_session.lifecycle_mut().lossy_source = false;
    md_session.lifecycle_mut().source_path = Some(PathBuf::from("notes.md"));
    md_session.lifecycle_mut().display_name = Some("notes.md".to_owned());

    let md_target = default_save_target_for_session(&md_session, &profile, false);
    assert_eq!(md_target.kind, FileDialogKind::SaveAsMarkdown);
    assert_eq!(md_target.file_name, "notes.md");

    let docx_fallback = super::super::default_docx_save_target(&md_session);
    assert_eq!(docx_fallback.kind, FileDialogKind::SaveAs);
    assert_eq!(docx_fallback.file_name, "notes.docx");

    let tpl_target = default_save_target_for_session(&md_session, &profile, true);
    assert_eq!(tpl_target.kind, FileDialogKind::SaveAsTemplate);
    assert_eq!(tpl_target.file_name, "notes.dotx");
    assert_eq!(
        tpl_target.directory.as_deref(),
        Some(profile.locale_templates_dir("en").as_path())
    );
    md_session
        .execute_command(CommandRequest::new(
            CommandId::new("proof.setRunLanguage").unwrap(),
            json!({"scope":"document", "lang":"de-DE"}),
        ))
        .unwrap();
    let target = default_save_target_for_session(&md_session, &profile, true);
    assert_eq!(target.directory, Some(profile.locale_templates_dir("de")));
}

#[test]
fn odt_file_dialog_filters_detection_default_save_as_and_outcome_parsing() {
    let open_filters = file_filters_for_kind(FileDialogKind::Open);
    assert!(
        open_filters
            .iter()
            .any(|f| f.label == "OpenDocument Text" && f.extensions == ["odt"])
    );
    assert!(
        file_filters_for_kind(FileDialogKind::SaveAsMarkdown)
            .iter()
            .any(|f| f.extensions == ["odt"])
    );

    let save_as_odt_filters = file_filters_for_kind(FileDialogKind::SaveAsOdt);
    assert_eq!(save_as_odt_filters[0].extensions, &["odt"]);
    let save_as_odt_exts: Vec<&str> = save_as_odt_filters
        .iter()
        .flat_map(|f| f.extensions.iter().copied())
        .collect();
    for expected in ["odt", "docx", "md", "markdown", "dotx"] {
        assert!(
            save_as_odt_exts.contains(&expected),
            "missing SaveAsOdt ext {expected}"
        );
    }

    let export_odt_filters = file_filters_for_kind(FileDialogKind::ExportOdt);
    assert_eq!(export_odt_filters.len(), 1);
    assert_eq!(export_odt_filters[0].extensions, &["odt"]);

    assert!(super::super::is_odt_path(std::path::Path::new(
        "report.odt"
    )));
    assert!(super::super::is_odt_path(std::path::Path::new(
        "REPORT.ODT"
    )));
    assert!(!super::super::is_odt_path(std::path::Path::new("doc.docx")));
    assert!(!super::super::is_odt_path(std::path::Path::new("noext")));

    let profile = ProfilePaths::from_root(PathBuf::from("test-profile-odt"));
    let mut odt_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    odt_session.lifecycle_mut().opened_format = FormatId::Odt;
    odt_session.lifecycle_mut().lossy_source = false;
    odt_session.lifecycle_mut().source_path = Some(PathBuf::from("report.odt"));
    odt_session.lifecycle_mut().display_name = Some("report.odt".to_owned());

    let odt_target = default_save_target_for_session(&odt_session, &profile, false);
    assert_eq!(odt_target.kind, FileDialogKind::SaveAsOdt);
    assert_eq!(odt_target.file_name, "report.odt");

    let odt_docx_fallback = super::super::default_docx_save_target(&odt_session);
    assert_eq!(odt_docx_fallback.kind, FileDialogKind::SaveAs);
    assert_eq!(odt_docx_fallback.file_name, "report.docx");

    let odt_exp = super::super::default_export_target(&odt_session, "odt");
    assert_eq!(odt_exp.kind, FileDialogKind::ExportOdt);
    assert_eq!(odt_exp.file_name, "report.odt");

    let parsed_odt = super::super::parse_save_outcome(
        &json!({
            "path": "report.odt",
            "syncedFromMarkdown": false,
            "syncedFromOdt": true,
            "strippedCategories": ["mathEquations"],
        }),
        PathBuf::from("fallback.odt"),
    );
    assert!(parsed_odt.synced_from_odt);
    assert!(!parsed_odt.synced_from_markdown);
    assert_eq!(parsed_odt.stripped_categories, vec!["mathEquations"]);

    let parsed_absent = super::super::parse_save_outcome(&json!({}), PathBuf::from("fallback.odt"));
    assert!(!parsed_absent.synced_from_odt);
    assert!(!parsed_absent.synced_from_markdown);
}

#[test]
fn native_io_respects_path_sandbox_and_builds_safe_sdi_args() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-nio-{nanos}"));
    let allowed_dir = root.join("allowed");
    let outside_dir = root.join("outside");
    std::fs::create_dir_all(&allowed_dir).unwrap();
    std::fs::create_dir_all(&outside_dir).unwrap();

    let outside_file = outside_dir.join("secret.docx");
    std::fs::write(&outside_file, b"not-allowed").unwrap();

    let sandbox = PathSandbox::confined(vec![allowed_dir.clone()], vec![allowed_dir.clone()]);
    let session = EditorSession::new_blank(SessionConfig {
        sandbox,
        ..SessionConfig::default()
    })
    .unwrap();
    let profile = ProfilePaths::from_root(root.join("profile"));
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );

    assert!(matches!(
        execute_open_file(&mut state, &outside_file),
        Err(NativeIoError::SandboxBlocked(_))
    ));
    assert!(matches!(
        execute_save_as(&mut state, &outside_dir.join("out.docx"), false),
        Err(NativeIoError::SandboxBlocked(_))
    ));

    let spec = SdiLaunchSpec {
        profile_dir: PathBuf::from("C:\\tmp\\prof"),
        workspace: Some(PathBuf::from("C:\\tmp\\acme.workspace")),
        open_path: Some(PathBuf::from("--a & b.docx")),
        open_as_copy: None,
        new_from_template: None,
        edit_template: false,
        locale: Some(Locale::En),
        chrome_mode: Some(ChromeMode::ClassicMenus),
        confined: false,
        read_roots: Vec::new(),
        write_roots: Vec::new(),
    };
    let args: Vec<String> = build_sdi_args(&spec)
        .into_iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert!(args.contains(&"--profile-dir".to_owned()));
    assert!(
        args.windows(2)
            .any(|w| w == ["--workspace", "C:\\tmp\\acme.workspace"])
    );
    assert!(args.contains(&"classic".to_owned()));
    assert!(!args.iter().any(|a| a == "--control"));
    assert!(!args.iter().any(|a| a == "--smoke-exit-ms"));
    assert!(!args.iter().any(|a| a == "--automation-confined"));

    // Verify `--` path guard protects leading `--` filenames through `parse_cli_args`.
    let mut argv = vec!["rocx".to_owned()];
    argv.extend(args);
    let parsed = crate::cli::parse_cli_args(argv).expect("parse SDI args with -- path guard");
    assert_eq!(
        parsed.workspace,
        Some(PathBuf::from("C:\\tmp\\acme.workspace").into_boxed_path())
    );
    assert_eq!(parsed.open_path, Some(PathBuf::from("--a & b.docx")));

    // Verify confined state propagates sandbox confinement and roots through CLI round-trip.
    let confined_spec = super::super::sdi_spec_from_state(&state);
    assert!(confined_spec.confined);
    assert_eq!(
        confined_spec.read_roots,
        state.session.sandbox().read_roots()
    );
    assert_eq!(
        confined_spec.write_roots,
        state.session.sandbox().write_roots()
    );
    let mut confined_argv = vec!["rocx".to_owned()];
    confined_argv.extend(
        build_sdi_args(&confined_spec)
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned()),
    );
    let parsed_confined = crate::cli::parse_cli_args(confined_argv).expect("parse confined SDI");
    let (rebuilt_sandbox, rebuilt_active) =
        crate::profile::build_startup_sandbox(&parsed_confined).expect("rebuild sandbox");
    assert!(rebuilt_active);
    assert!(rebuilt_sandbox.is_confined());
    assert_eq!(
        rebuilt_sandbox.read_roots(),
        state.session.sandbox().read_roots()
    );
    assert_eq!(
        rebuilt_sandbox.write_roots(),
        state.session.sandbox().write_roots()
    );
    assert!(rebuilt_sandbox.resolve_read_path(&outside_file).is_err());

    // Empty-roots confined sandbox still spawns confined child (never unrestricted).
    let empty_confined_session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(Vec::new(), Vec::new()),
        ..SessionConfig::default()
    })
    .unwrap();
    let empty_state = DocumentWindowState::from_startup(
        empty_confined_session,
        ProfilePaths::from_root(root.join("profile2")),
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );
    let empty_spec = super::super::sdi_spec_from_state(&empty_state);
    let mut empty_argv = vec!["rocx".to_owned()];
    empty_argv.extend(
        build_sdi_args(&empty_spec)
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned()),
    );
    let parsed_empty = crate::cli::parse_cli_args(empty_argv).expect("parse empty confined");
    let (rebuilt_empty, empty_active) =
        crate::profile::build_startup_sandbox(&parsed_empty).expect("rebuild empty sandbox");
    assert!(empty_active);
    assert!(rebuilt_empty.is_confined());
    assert!(rebuilt_empty.read_roots().is_empty());
    assert!(rebuilt_empty.write_roots().is_empty());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn sdi_open_as_copy_and_execute_open_file_as_copy_leave_doc_untitled() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-nio-copy-{nanos}"));
    let allowed_dir = root.join("allowed");
    std::fs::create_dir_all(&allowed_dir).unwrap();

    let copy_spec = SdiLaunchSpec {
        profile_dir: PathBuf::from("C:\\tmp\\prof"),
        workspace: None,
        open_path: None,
        open_as_copy: Some(PathBuf::from("Copy Source.docx")),
        new_from_template: None,
        edit_template: false,
        locale: Some(Locale::En),
        chrome_mode: Some(ChromeMode::ModernRibbon),
        confined: false,
        read_roots: Vec::new(),
        write_roots: Vec::new(),
    };
    let mut copy_argv = vec!["rocx".to_owned()];
    copy_argv.extend(
        build_sdi_args(&copy_spec)
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned()),
    );
    let parsed_copy = crate::cli::parse_cli_args(copy_argv).expect("parse copy SDI args");
    assert_eq!(
        parsed_copy.open_as_copy,
        Some(PathBuf::from("Copy Source.docx"))
    );

    let sandbox = PathSandbox::confined(vec![allowed_dir.clone()], vec![allowed_dir.clone()]);
    let session = EditorSession::new_blank(SessionConfig {
        sandbox,
        ..SessionConfig::default()
    })
    .unwrap();
    let profile = ProfilePaths::from_root(root.join("profile"));
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        true,
    );

    let allowed_file = allowed_dir.join("copy_source.docx");
    std::fs::write(
        &allowed_file,
        rocx_store::OoxmlPackage::new_blank().to_bytes().unwrap(),
    )
    .unwrap();
    let before_recents = state.settings.recent_files.clone();
    super::super::execute_open_file_as_copy(&mut state, &allowed_file).expect("open as copy");
    assert_eq!(state.session.lifecycle().source_path, None);
    assert_eq!(state.session.lifecycle().display_name, None);
    assert!(state.session.requires_save_as());
    assert_eq!(state.settings.recent_files, before_recents);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn optional_clipboard_error_treats_missing_html_unknown_and_conversion_as_absent_while_propagating_occupied()
 {
    assert!(
        super::super::map_optional_clipboard_error(arboard::Error::ContentNotAvailable).is_ok()
    );
    assert!(super::super::map_optional_clipboard_error(arboard::Error::ConversionFailure).is_ok());
    assert!(
        super::super::map_optional_clipboard_error(arboard::Error::Unknown {
            description: "failed to read clipboard string".to_owned(),
        })
        .is_ok()
    );
    assert!(matches!(
        super::super::map_optional_clipboard_error(arboard::Error::ClipboardNotSupported),
        Err(NativeIoError::ClipboardUnavailable(_))
    ));
    assert!(matches!(
        super::super::map_optional_clipboard_error(arboard::Error::ClipboardOccupied),
        Err(NativeIoError::ClipboardUnavailable(_))
    ));
}

#[test]
fn os_clipboard_matching_rejects_empty_and_mismatched_images_while_matching_reencoded_png() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let png_a = rgba_image_to_png(1, 1, &[255, 0, 0, 255]).unwrap();
    let png_b = rgba_image_to_png(1, 1, &[0, 255, 0, 255]).unwrap();

    session.set_last_clipboard(Some(ClipboardPayload {
        plain_text: None,
        word_html: Some("<!--StartFragment--><img src=\"img.png\"><!--EndFragment-->".to_owned()),
        ooxml_fragment: Some("<pkg:package/>".to_owned()),
        png_bytes: Some(png_a.clone()),
    }));

    // Empty OS clipboard must never match or paste stale `session.last_clipboard()`.
    let mut empty_clip = MockClipboard::default();
    assert!(!super::super::os_matches_session_clipboard(
        &ClipboardPayload::default(),
        session.last_clipboard()
    ));
    let empty_outcome = paste_from_backend(
        &mut session,
        PasteMode::KeepSourceFormatting,
        &mut empty_clip,
    )
    .unwrap();
    assert!(!empty_outcome.changed);
    assert!(session.store_mut().body().index().drawings().is_empty());

    // Same image pixels with word_html=None on OS side matches & preserves ooxmlFragment.
    let (w, h, rgba) = png_to_rgba_image(&png_a).unwrap();
    let reencoded_png = rgba_image_to_png(w, h, &rgba).unwrap();
    let mut same_img_clip = MockClipboard {
        stored: ClipboardPayload {
            plain_text: None,
            word_html: None,
            ooxml_fragment: None,
            png_bytes: Some(reencoded_png),
        },
    };
    let same_req = super::super::prepare_paste_command(
        &session,
        PasteMode::KeepSourceFormatting,
        CommandRequest::new(CommandId::new("edit.paste").unwrap(), json!({})),
        &mut same_img_clip,
    )
    .unwrap();
    assert!(same_req.params.get("pngBase64").is_none());

    // Different OS image bytes must inject new pngBase64 rather than pasting stale internal image.
    let mut other_img_clip = MockClipboard {
        stored: ClipboardPayload {
            plain_text: None,
            word_html: None,
            ooxml_fragment: None,
            png_bytes: Some(png_b),
        },
    };
    let diff_req = super::super::prepare_paste_command(
        &session,
        PasteMode::KeepSourceFormatting,
        CommandRequest::new(CommandId::new("edit.paste").unwrap(), json!({})),
        &mut other_img_clip,
    )
    .unwrap();
    assert!(diff_req.params["pngBase64"].as_str().is_some());

    // External app adding PNG alongside unchanged text must NOT falsely match session text copy.
    session.set_last_clipboard(Some(ClipboardPayload {
        plain_text: Some("Same text".to_owned()),
        word_html: None,
        ooxml_fragment: Some("<pkg:package/>".to_owned()),
        png_bytes: None,
    }));
    let mut ext_png_clip = MockClipboard {
        stored: ClipboardPayload {
            plain_text: Some("Same text".to_owned()),
            word_html: None,
            ooxml_fragment: None,
            png_bytes: Some(png_a),
        },
    };
    assert!(!super::super::os_matches_session_clipboard(
        &ext_png_clip.stored,
        session.last_clipboard()
    ));
    let ext_png_req = super::super::prepare_paste_command(
        &session,
        PasteMode::KeepSourceFormatting,
        CommandRequest::new(CommandId::new("edit.paste").unwrap(), json!({})),
        &mut ext_png_clip,
    )
    .unwrap();
    assert!(ext_png_req.params["pngBase64"].as_str().is_some());

    // Huge raw clipboard text with CRLF exceeding MAX_CLIPBOARD_BYTES must be rejected pre-normalize.
    let crlf_pairs = MAX_CLIPBOARD_BYTES / 2 + 1;
    let huge_crlf = "\r\n".repeat(crlf_pairs);
    assert!(huge_crlf.len() > MAX_CLIPBOARD_BYTES);
    assert!(matches!(
        super::super::normalize_bounded_clipboard_text(huge_crlf),
        Err(NativeIoError::PayloadTooLarge(_))
    ));
    assert_eq!(
        super::super::normalize_bounded_clipboard_text("a\r\nb\rc".to_owned()).unwrap(),
        Some("a\nb\nc".to_owned())
    );
}

#[test]
fn execute_open_file_opens_dotx_with_edit_template_bound_to_path() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-open-dotx-{nanos}"));
    let profile = ProfilePaths::from_root(root.join("profile"));
    let settings = profile.ensure_initialized().unwrap();
    let tpl_path = root.join("Custom.dotx");

    let mut writer = EditorSession::new_blank(SessionConfig::default()).unwrap();
    writer
        .execute_command(CommandRequest::new(
            CommandId::new("file.saveAs").unwrap(),
            json!({ "path": tpl_path.to_string_lossy(), "format": "dotx" }),
        ))
        .unwrap();

    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    execute_open_file(&mut state, &tpl_path).unwrap();
    assert_eq!(state.session.lifecycle().opened_format, FormatId::Dotx);
    assert_eq!(
        state.session.lifecycle().source_path.as_deref(),
        Some(tpl_path.as_path())
    );
    assert!(!state.session.requires_save_as());

    let _ = std::fs::remove_dir_all(&root);
}
