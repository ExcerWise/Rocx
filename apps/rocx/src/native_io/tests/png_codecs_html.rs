use super::*;

#[test]
fn png_codecs_html_fragment_markdown_detection_and_save_targets() {
    assert!(matches!(
        rgba_image_to_png(0, 1, &[]),
        Err(NativeIoError::InvalidImage(_))
    ));
    assert!(matches!(
        rgba_image_to_png(2, 2, &[0, 0, 0, 255]),
        Err(NativeIoError::InvalidImage(_))
    ));
    assert!(matches!(
        png_to_rgba_image(&[]),
        Err(NativeIoError::PayloadTooLarge(_))
    ));
    assert!(matches!(
        png_to_rgba_image(b"not-a-png"),
        Err(NativeIoError::InvalidImage(_))
    ));

    assert_eq!(
        extract_html_fragment("<html><!--StartFragment--><b>Hi</b><!--EndFragment--></html>"),
        "<b>Hi</b>"
    );
    assert_eq!(
        extract_html_fragment("<!--StartFragment--><i>Open"),
        "<i>Open"
    );
    assert_eq!(extract_html_fragment("  <p>Plain</p> "), "<p>Plain</p>");

    assert!(super::super::is_markdown_path(std::path::Path::new(
        "notes.md"
    )));
    assert!(super::super::is_markdown_path(std::path::Path::new(
        "README.MARKDOWN"
    )));
    assert!(!super::super::is_markdown_path(std::path::Path::new(
        "doc.docx"
    )));
    assert!(!super::super::is_markdown_path(std::path::Path::new(
        "noext"
    )));

    let _ = super::super::image_mime_for_path(std::path::Path::new("scan.tiff")).unwrap();
    let _ = super::super::image_mime_for_path(std::path::Path::new("SCAN.TIF")).unwrap();
    assert_eq!(
        super::super::image_mime_for_path(std::path::Path::new("photo.jxl")).unwrap(),
        "image/jxl"
    );
    assert_eq!(
        super::super::image_mime_for_path(std::path::Path::new("PHOTO.JXL")).unwrap(),
        "image/jxl"
    );
    assert!(super::super::image_mime_for_path(std::path::Path::new("bad.exe")).is_err());

    for kind in [
        FileDialogKind::Open,
        FileDialogKind::SaveAs,
        FileDialogKind::SaveAsMarkdown,
        FileDialogKind::SaveAsOdt,
        FileDialogKind::SaveAsFodt,
        FileDialogKind::SaveAsHwpx,
        FileDialogKind::SaveAsTemplate,
        FileDialogKind::NewFromTemplate,
        FileDialogKind::ExportMarkdown,
        FileDialogKind::ExportOdt,
        FileDialogKind::ExportFodt,
        FileDialogKind::ExportHwpx,
        FileDialogKind::ExportPdf,
        FileDialogKind::InsertImage,
        FileDialogKind::ReplaceImage,
        FileDialogKind::WatermarkImage,
        FileDialogKind::ImportStyles,
        FileDialogKind::CompareDocx,
        FileDialogKind::Concordance,
        FileDialogKind::MailMergeData,
        FileDialogKind::MasterSubDoc,
        FileDialogKind::MasterTemplate,
        FileDialogKind::OleAttachment,
        FileDialogKind::EmbeddedMedia,
        FileDialogKind::MediaPoster,
        FileDialogKind::ExtractMedia,
    ] {
        assert!(!file_filters_for_kind(kind).is_empty());
    }

    let s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-native-targets"));
    let docx_t = super::super::default_docx_save_target(&s);
    assert!(docx_t.file_name.ends_with(".docx"));
    let tpl_t = default_save_target_for_session(&s, &profile, true);
    assert!(tpl_t.file_name.ends_with(".dotx"));
    let md_exp = super::super::default_export_target(&s, "md");
    assert_eq!(md_exp.kind, FileDialogKind::ExportMarkdown);
    let pdf_exp = super::super::default_export_target(&s, "pdf");
    assert_eq!(pdf_exp.kind, FileDialogKind::ExportPdf);
}

#[test]
fn fodt_path_detection_and_export_targets() {
    assert!(super::super::is_fodt_path(std::path::Path::new(
        "flat.fodt"
    )));
    assert!(super::super::is_fodt_path(std::path::Path::new(
        "FLAT.FODT"
    )));
    assert!(!super::super::is_fodt_path(std::path::Path::new("doc.odt")));

    let s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let fodt_exp = super::super::default_export_target(&s, "fodt");
    assert_eq!(fodt_exp.kind, FileDialogKind::ExportFodt);
    assert!(fodt_exp.file_name.ends_with(".fodt"));
    assert!(!file_filters_for_kind(FileDialogKind::SaveAsFodt).is_empty());
    assert!(!file_filters_for_kind(FileDialogKind::ExportFodt).is_empty());
}

#[test]
fn hwpx_path_detection_and_export_targets() {
    assert!(super::super::is_hwpx_path(std::path::Path::new(
        "report.hwpx"
    )));
    assert!(super::super::is_hwpx_path(std::path::Path::new(
        "REPORT.HWPX"
    )));
    assert!(!super::super::is_hwpx_path(std::path::Path::new(
        "doc.docx"
    )));

    let s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let hwpx_exp = super::super::default_export_target(&s, "hwpx");
    assert_eq!(hwpx_exp.kind, FileDialogKind::ExportHwpx);
    assert!(hwpx_exp.file_name.ends_with(".hwpx"));
    assert!(!file_filters_for_kind(FileDialogKind::SaveAsHwpx).is_empty());
    assert!(!file_filters_for_kind(FileDialogKind::ExportHwpx).is_empty());
}

#[test]
fn m20_open_and_export_filters_cover_rtf_txt_html_epub_merge_and_redact() {
    for kind in [
        FileDialogKind::ExportRedactedPdf,
        FileDialogKind::ExportRtf,
        FileDialogKind::ExportTxt,
        FileDialogKind::ExportHtml,
        FileDialogKind::ExportEpub,
        FileDialogKind::MergeDocx,
    ] {
        assert!(!file_filters_for_kind(kind).is_empty());
    }

    let open_exts: Vec<&str> = file_filters_for_kind(FileDialogKind::Open)
        .iter()
        .flat_map(|spec| spec.extensions.iter().copied())
        .collect();
    for ext in ["hwpx", "rtf", "txt", "html", "htm", "epub"] {
        assert!(open_exts.contains(&ext), "open filters missing .{ext}");
    }

    let s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert_eq!(
        super::super::default_export_target(&s, "rtf").kind,
        FileDialogKind::ExportRtf
    );
    assert_eq!(
        super::super::default_export_target(&s, "txt").kind,
        FileDialogKind::ExportTxt
    );
    assert_eq!(
        super::super::default_export_target(&s, "html").kind,
        FileDialogKind::ExportHtml
    );
    assert_eq!(
        super::super::default_export_target(&s, "epub").kind,
        FileDialogKind::ExportEpub
    );
    assert_eq!(
        file_filters_for_kind(FileDialogKind::ExportRedactedPdf)[0].extensions,
        &["pdf"]
    );
    assert_eq!(
        file_filters_for_kind(FileDialogKind::MergeDocx)[0].extensions,
        &["docx"]
    );
}

#[test]
fn native_io_file_workflows_markdown_roundtrip_export_images_styles_and_templates() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-native-wf-{nanos}"));
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let profile = ProfilePaths::from_root(root.join("profile"));
    let settings = profile.ensure_initialized().unwrap();
    let tpl_dir = profile.templates_dir();

    let sandbox = PathSandbox::confined(
        vec![work.clone(), tpl_dir.clone()],
        vec![work.clone(), tpl_dir.clone()],
    );
    let session = EditorSession::new_blank(SessionConfig {
        sandbox,
        ..SessionConfig::default()
    })
    .unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    let templates = scan_personal_templates(&state.profile, state.session.sandbox());
    assert!(!templates.is_empty());

    execute_new_blank_document(&mut state).unwrap();
    let normal_tpl = tpl_dir.join("Normal.dotx");
    if normal_tpl.exists() {
        execute_new_from_template(&mut state, &normal_tpl).unwrap();
        execute_import_styles(&mut state, &normal_tpl).unwrap();
    }

    // Insert styled content -> SaveAs Markdown returns stripped categories, Save direct syncs cleanly.
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Hello markdown" }),
        ))
        .unwrap();
    let md_path = work.join("notes.md");
    let md_out = execute_save_as_detailed(&mut state, &md_path, false).unwrap();
    assert_eq!(
        std::fs::canonicalize(&md_out.path).unwrap(),
        std::fs::canonicalize(&md_path).unwrap()
    );
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.selectAll").unwrap(),
            json!({}),
        ))
        .unwrap();
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("text.underline").unwrap(),
            json!({ "value": "single" }),
        ))
        .unwrap();
    let direct_md = execute_save_direct_detailed(&mut state).unwrap();
    assert!(direct_md.synced_from_markdown);
    assert!(!direct_md.stripped_categories.is_empty());

    let md_target = default_save_target_for_session(&state.session, &state.profile, false);
    assert_eq!(md_target.kind, FileDialogKind::SaveAsMarkdown);
    assert!(md_target.file_name.ends_with(".md"));

    let odt_path = work.join("notes.odt");
    let odt_out = execute_save_as_detailed(&mut state, &odt_path, false).unwrap();
    assert_eq!(
        std::fs::canonicalize(&odt_out.path).unwrap(),
        std::fs::canonicalize(&odt_path).unwrap()
    );
    assert!(!odt_out.synced_from_odt);
    let odt_target = default_save_target_for_session(&state.session, &state.profile, false);
    assert_eq!(odt_target.kind, FileDialogKind::SaveAsOdt);
    assert!(odt_target.file_name.ends_with(".odt"));

    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("insert.equation").unwrap(),
            json!({ "linearText": "x+y=z" }),
        ))
        .unwrap();
    let direct_odt = execute_save_direct_detailed(&mut state).unwrap();
    assert!(direct_odt.synced_from_odt);
    assert!(!direct_odt.synced_from_markdown);
    assert!(
        direct_odt
            .stripped_categories
            .contains(&"mathEquations".to_owned())
    );

    let docx_path = work.join("doc.docx");
    assert_eq!(
        std::fs::canonicalize(execute_save_as(&mut state, &docx_path, false).unwrap()).unwrap(),
        std::fs::canonicalize(&docx_path).unwrap()
    );
    assert_eq!(
        std::fs::canonicalize(execute_save_direct(&mut state).unwrap()).unwrap(),
        std::fs::canonicalize(&docx_path).unwrap()
    );

    let exp_pdf = work.join("out.pdf");
    assert_eq!(
        std::fs::canonicalize(execute_export(&mut state, &exp_pdf, "pdf").unwrap()).unwrap(),
        std::fs::canonicalize(&exp_pdf).unwrap()
    );
    let exp_md = work.join("out.md");
    assert_eq!(
        std::fs::canonicalize(execute_export(&mut state, &exp_md, "md").unwrap()).unwrap(),
        std::fs::canonicalize(&exp_md).unwrap()
    );
    let exp_odt = work.join("out.odt");
    assert_eq!(
        std::fs::canonicalize(execute_export(&mut state, &exp_odt, "odt").unwrap()).unwrap(),
        std::fs::canonicalize(&exp_odt).unwrap()
    );

    let img_bytes = rgba_image_to_png(1, 1, &[255, 0, 0, 255]).unwrap();
    let png_path = work.join("pixel.png");
    std::fs::write(&png_path, img_bytes).unwrap();
    execute_insert_image(&mut state, &png_path).unwrap();

    let replace_rgba = [0u8, 255, 0, 255].repeat(8);
    let replacement_bytes = rgba_image_to_png(4, 2, &replace_rgba).unwrap();
    let replace_path = work.join("replace.png");
    std::fs::write(&replace_path, &replacement_bytes).unwrap();
    execute_replace_image(&mut state, &replace_path, false).unwrap();
    assert!(
        state
            .session
            .package()
            .raw_parts()
            .values()
            .any(|b| b == &replacement_bytes)
    );

    let bad_img_path = work.join("bad.xyz");
    std::fs::write(&bad_img_path, b"x").unwrap();
    assert!(matches!(
        execute_insert_image(&mut state, &bad_img_path),
        Err(NativeIoError::InvalidImage(_))
    ));
    assert!(matches!(
        execute_replace_image(&mut state, &bad_img_path, true),
        Err(NativeIoError::InvalidImage(_))
    ));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn native_io_apply_concordance_enforces_sandbox_and_marks_entries() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-native-conc-{nanos}"));
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let profile = ProfilePaths::from_root(root.join("profile"));
    let settings = profile.ensure_initialized().unwrap();

    let sandbox = PathSandbox::confined(vec![work.clone()], vec![work.clone()]);
    let session = EditorSession::new_blank(SessionConfig {
        sandbox,
        ..SessionConfig::default()
    })
    .unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Widget here." }),
        ))
        .unwrap();

    let conc_ok = work.join("index_terms.tsv");
    std::fs::write(&conc_ok, "Widget\tComponents:Widget\n").unwrap();
    let conc_outside = root.join("outside.tsv");
    std::fs::write(&conc_outside, "Widget\tOutside\n").unwrap();

    assert!(matches!(
        super::super::execute_apply_concordance(&mut state, &conc_outside),
        Err(super::super::NativeIoError::SandboxBlocked(_))
    ));
    assert!(matches!(
        super::super::execute_apply_concordance(
            &mut state,
            std::path::Path::new(r"\\server\share\evil.tsv")
        ),
        Err(super::super::NativeIoError::SandboxBlocked(_))
    ));
    super::super::execute_apply_concordance(&mut state, &conc_ok).unwrap();
    let xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(state.session.package().main_part()).unwrap(),
    )
    .unwrap();
    assert!(xml.contains("Components:Widget"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn failed_sandboxed_open_preserves_active_document_and_clears_on_retry_success() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-native-sb-retry-{nanos}"));
    std::fs::create_dir_all(&root).unwrap();
    let profile = ProfilePaths::from_root(root.join("profile"));
    let settings = profile.ensure_initialized().unwrap();

    let bad_loader = std::sync::Arc::new(rocx_sandbox::SandboxedDocumentLoader::with_worker_exe(
        root.join("missing-worker.exe"),
    ));
    let failing_session = EditorSession::new_blank(SessionConfig {
        sandbox_loader: Some(bad_loader),
        ..SessionConfig::default()
    })
    .unwrap();
    let mut state = DocumentWindowState::from_startup(
        failing_session,
        profile.clone(),
        settings.clone(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Keep me intact." }),
        ))
        .unwrap();

    let target_doc = root.join("sample.docx");
    std::fs::write(
        &target_doc,
        rocx_store::embedded_default_normal_dotx()
            .to_bytes()
            .unwrap(),
    )
    .unwrap();

    let err = super::super::execute_open_file(&mut state, &target_doc).unwrap_err();
    assert!(matches!(
        err,
        super::super::NativeIoError::SandboxLoadFailed(_)
    ));
    let pending = state
        .pending_sandbox_retry
        .clone()
        .expect("pending retry must be recorded");
    assert_eq!(
        pending.kind,
        rocx_sandbox::SandboxFailureKind::SandboxUnavailable
    );
    assert_eq!(pending.last_tier, rocx_sandbox::RetryTier::Standard);
    assert!(!pending.skip_embedded_media);
    assert!(!state.dismissed_banners.sandbox_load_failed);
    let intact_xml = String::from_utf8(
        rocx_store::serialize_ooxml_part(state.session.package().main_part()).unwrap(),
    )
    .unwrap();
    assert!(intact_xml.contains("Keep me intact."));

    let mut ok_state = DocumentWindowState::from_startup(
        EditorSession::new_blank(SessionConfig::default()).unwrap(),
        profile,
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    ok_state.pending_sandbox_retry = Some(pending);
    ok_state.dismissed_banners.sandbox_load_failed = true;
    super::super::execute_open_file_with_retry(
        &mut ok_state,
        &target_doc,
        rocx_sandbox::RetryTier::Elevated,
        true,
    )
    .expect("retry open with working loader succeeds");
    assert!(ok_state.pending_sandbox_retry.is_none());
    assert!(!ok_state.dismissed_banners.sandbox_load_failed);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn issue11_execute_batch_export_writes_selected_formats_and_validates_inputs() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-issue11-batch-export-{nanos}"));
    let out_dir = root.join("exports");
    std::fs::create_dir_all(&out_dir).unwrap();

    let profile = ProfilePaths::from_root(root.join("profile"));
    let settings = profile.ensure_initialized().unwrap();
    let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Batch export smoke test" }),
        ))
        .unwrap();

    assert!(super::super::execute_batch_export(&mut state, &out_dir, &[]).is_err());
    assert!(
        super::super::execute_batch_export(&mut state, &root.join("missing-dir"), &["pdf"])
            .is_err()
    );

    let report = super::super::execute_batch_export(&mut state, &out_dir, &["md", "txt", "pdf"])
        .expect("batch export should succeed");
    assert!(report.errors.is_empty(), "errors: {:?}", report.errors);
    assert_eq!(report.written.len(), 3);
    for written in &report.written {
        assert!(
            written.is_file(),
            "missing exported file {}",
            written.display()
        );
    }
    assert!(out_dir.join("Untitled.md").is_file());
    assert!(out_dir.join("Untitled.txt").is_file());
    assert!(out_dir.join("Untitled.pdf").is_file());
    let original = std::fs::read(out_dir.join("Untitled.md")).unwrap();
    let mixed =
        super::super::execute_batch_export(&mut state, &out_dir, &["md", "fodt", "odt", "odt"])
            .unwrap();
    assert_eq!(mixed.errors.len(), 1);
    assert_eq!(mixed.errors[0].0, "md");
    assert_eq!(mixed.written.len(), 2);
    assert_eq!(
        std::fs::read(out_dir.join("Untitled.md")).unwrap(),
        original
    );
    let flat = std::fs::read_to_string(out_dir.join("Untitled.fodt")).unwrap();
    assert!(flat.contains("office:document") && flat.contains("Batch export smoke test"));
    assert!(
        std::fs::read(out_dir.join("Untitled.odt"))
            .unwrap()
            .starts_with(b"PK")
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn native_io_insert_jxl_image_succeeds_within_sandbox() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-native-jxl-{nanos}"));
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let profile = ProfilePaths::from_root(root.join("profile"));
    let settings = profile.ensure_initialized().unwrap();
    let sandbox = PathSandbox::confined(vec![work.clone()], vec![work.clone()]);
    let session = EditorSession::new_blank(SessionConfig {
        sandbox,
        ..SessionConfig::default()
    })
    .unwrap();
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        settings,
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );

    let png_bytes = rgba_image_to_png(4, 4, &[12, 180, 240, 255].repeat(16)).unwrap();
    let jxl_bytes = rocx_paint_ir::compress_raster_image(
        &png_bytes,
        &rocx_paint_ir::ImageCompressionOptions {
            target_ppi: None,
            format: rocx_contracts::ImageCompressionFormat::Jxl,
            jxl_quality: Some(90),
            ..rocx_paint_ir::ImageCompressionOptions::default()
        },
    )
    .unwrap()
    .bytes;
    let jxl_path = work.join("sample.jxl");
    std::fs::write(&jxl_path, &jxl_bytes).unwrap();
    execute_insert_image(&mut state, &jxl_path).unwrap();
    assert!(
        state
            .session
            .package()
            .raw_parts()
            .keys()
            .any(|id| id.as_str().ends_with(".jxl"))
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn resolve_master_subdoc_target_handles_relative_and_missing_paths() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-master-subdoc-{nanos}"));
    let nested_dir = root.join("chapters").join("part1");
    std::fs::create_dir_all(&nested_dir).unwrap();

    let master_path = root.join("book.docx");
    let ch1_path = root.join("ch1.docx");
    let ch2_path = nested_dir.join("ch2.docx");
    std::fs::write(&master_path, b"master").unwrap();
    std::fs::write(&ch1_path, b"ch1").unwrap();
    std::fs::write(&ch2_path, b"ch2").unwrap();

    // Direct relative sibling path
    let resolved_ch1 =
        super::super::resolve_master_subdoc_target(Some(master_path.as_path()), "ch1.docx")
            .expect("sibling relative subdoc should resolve");
    assert_eq!(resolved_ch1, ch1_path);

    // Nested relative path with mixed separators
    let resolved_ch2 = super::super::resolve_master_subdoc_target(
        Some(master_path.as_path()),
        "chapters/part1\\ch2.docx",
    )
    .expect("nested relative subdoc should resolve");
    assert_eq!(resolved_ch2, ch2_path);

    // Absolute path
    let abs_str = ch2_path.to_string_lossy().into_owned();
    let resolved_abs = super::super::resolve_master_subdoc_target(None, &abs_str)
        .expect("absolute path should resolve without master_source");
    assert_eq!(resolved_abs, ch2_path);

    // file:// URI
    let file_uri_path = ch1_path.to_string_lossy().replace('\\', "/");
    let file_uri = if file_uri_path.starts_with('/') {
        format!("file://{file_uri_path}")
    } else {
        format!("file:///{file_uri_path}")
    };
    let resolved_uri = super::super::resolve_master_subdoc_target(None, &file_uri)
        .expect("file:// URI subdoc should resolve");
    assert_eq!(resolved_uri, ch1_path);

    // Missing file returns descriptive error
    let missing_err =
        super::super::resolve_master_subdoc_target(Some(master_path.as_path()), "missing.docx")
            .unwrap_err();
    assert!(
        missing_err.contains("missing.docx") || missing_err.to_lowercase().contains("not found"),
        "unexpected missing file error: {missing_err}"
    );

    // Unsaved master (None) with relative path returns descriptive error
    let unsaved_err =
        super::super::resolve_master_subdoc_target(None, "chapters/part1/ch2.docx").unwrap_err();
    assert!(
        unsaved_err.to_lowercase().contains("saved")
            || unsaved_err.to_lowercase().contains("relative"),
        "unexpected unsaved master error: {unsaved_err}"
    );

    // Empty path returns descriptive error
    assert!(
        super::super::resolve_master_subdoc_target(Some(master_path.as_path()), "   ").is_err()
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn resolve_master_subdoc_target_decodes_percent_escapes_parent_dirs_and_rejects_unsafe_uris() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-master-uri-{nanos}"));
    let vol_dir = root.join("vol1");
    let shared_dir = root.join("shared docs");
    std::fs::create_dir_all(&vol_dir).unwrap();
    std::fs::create_dir_all(&shared_dir).unwrap();

    let master_path = vol_dir.join("book.docx");
    let chapter_space = vol_dir.join("Chapter 1.docx");
    let shared_chapter = shared_dir.join("Appendix A.docx");
    std::fs::write(&master_path, b"master").unwrap();
    std::fs::write(&chapter_space, b"ch1").unwrap();
    std::fs::write(&shared_chapter, b"app").unwrap();

    let resolved_pct =
        super::super::resolve_master_subdoc_target(Some(master_path.as_path()), "Chapter%201.docx")
            .expect("%20 relative target should resolve");
    assert_eq!(resolved_pct, chapter_space);

    let resolved_parent = super::super::resolve_master_subdoc_target(
        Some(master_path.as_path()),
        "../shared%20docs/Appendix%20A.docx",
    )
    .expect("../ + %20 relative target should resolve");
    assert_eq!(resolved_parent, shared_chapter);

    let disp = super::super::display_path_for_master_subdoc(
        Some(master_path.as_path()),
        "../shared%20docs/Appendix%20A.docx",
    );
    assert_eq!(disp, shared_chapter);

    let encoded_uri_path = chapter_space
        .to_string_lossy()
        .replace('\\', "/")
        .replace(' ', "%20");
    let file_uri = if encoded_uri_path.starts_with('/') {
        format!("file://{encoded_uri_path}")
    } else {
        format!("file:///{encoded_uri_path}")
    };
    let resolved_uri = super::super::resolve_master_subdoc_target(None, &file_uri)
        .expect("file:/// URI with %20 should resolve");
    assert_eq!(resolved_uri, chapter_space);

    assert!(
        super::super::resolve_master_subdoc_target(
            Some(master_path.as_path()),
            "https://example.com/ch1.docx",
        )
        .is_err()
    );
    assert!(
        super::super::resolve_master_subdoc_target(
            Some(master_path.as_path()),
            r"\\server\share\ch1.docx",
        )
        .is_err()
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn template_save_prepares_only_an_allowed_language_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let profile = ProfilePaths::from_root(tmp.path().to_owned());
    let target = profile.locale_templates_dir("de-DE");
    let denied = PathSandbox::confined(vec![tmp.path().into()], vec![]);
    assert!(!super::super::prepare_template_directory(
        &profile, &denied, &target
    ));
    assert!(!target.exists());
    let unrestricted = PathSandbox::unrestricted();
    assert!(super::super::prepare_template_directory(
        &profile,
        &unrestricted,
        &target
    ));
    assert!(target.is_dir());
    assert!(!super::super::prepare_template_directory(
        &profile, &denied, &target
    ));
    let outside = tmp.path().join("other");
    assert!(!super::super::prepare_template_directory(
        &profile,
        &unrestricted,
        &outside
    ));
    assert!(!outside.exists());
}

#[test]
fn scan_personal_templates_filters_by_active_language_subfolder() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-scan-lang-{nanos}"));
    let profile = ProfilePaths::from_root(root.join("profile"));
    profile.ensure_initialized().expect("init profile");

    let dotx_bytes = rocx_store::embedded_default_normal_dotx()
        .to_bytes()
        .expect("dotx bytes");
    let en_custom = profile.locale_templates_dir("en-US").join("USMemo.dotx");
    let en_gb_custom = profile.locale_templates_dir("en-GB").join("UKReport.dotx");
    let de_custom = profile.locale_templates_dir("de-DE").join("Brief.dotx");
    let fr_custom = profile.locale_templates_dir("fr").join("Rapport.dotx");
    std::fs::write(&en_custom, &dotx_bytes).unwrap();
    std::fs::write(&en_gb_custom, &dotx_bytes).unwrap();
    std::fs::write(&de_custom, &dotx_bytes).unwrap();
    std::fs::write(&fr_custom, &dotx_bytes).unwrap();

    let sandbox = PathSandbox::unrestricted();

    let en_us_found =
        super::super::scan_personal_templates_for_language(&profile, &sandbox, "en-US");
    assert!(en_us_found.contains(&profile.locale_normal_template_path("en-US")));
    assert!(en_us_found.contains(&en_custom));
    assert!(!en_us_found.contains(&en_gb_custom));
    assert!(!en_us_found.contains(&de_custom));
    assert!(!en_us_found.contains(&fr_custom));

    let en_gb_found =
        super::super::scan_personal_templates_for_language(&profile, &sandbox, "en-GB");
    assert!(en_gb_found.contains(&profile.locale_normal_template_path("en-GB")));
    assert!(en_gb_found.contains(&en_gb_custom));
    assert!(!en_gb_found.contains(&en_custom));
    assert!(!en_gb_found.contains(&de_custom));

    let de_found = super::super::scan_personal_templates_for_language(&profile, &sandbox, "de-DE");
    assert!(de_found.contains(&profile.locale_normal_template_path("de")));
    assert!(de_found.contains(&de_custom));
    assert!(!de_found.contains(&en_custom));
    assert!(!de_found.contains(&fr_custom));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn open_folder_in_file_manager_rejects_missing_or_file_path() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-open-folder-{nanos}"));
    std::fs::create_dir_all(&root).expect("mkdir root");

    let missing = root.join("missing");
    assert!(super::super::open_folder_in_file_manager(&missing).is_err());

    let regular_file = root.join("app.log");
    std::fs::write(&regular_file, b"log line").expect("write file");
    assert!(super::super::open_folder_in_file_manager(&regular_file).is_err());

    let link_target = root.join("real_dir");
    std::fs::create_dir_all(&link_target).expect("mkdir target");
    let link_path = root.join("sym_dir");
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link_path)
            .arg(&link_target)
            .status()
            .expect("mklink /J");
        assert!(status.success());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&link_target, &link_path).expect("symlink dir");
    }
    #[cfg(any(windows, unix))]
    assert!(matches!(
        super::super::open_folder_in_file_manager(&link_path),
        Err(super::super::NativeIoError::SandboxBlocked(_))
    ));

    let cmd = super::super::build_open_folder_command(&link_target);
    let args: Vec<_> = cmd.get_args().collect();
    assert_eq!(args, vec![link_target.as_os_str()]);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn localized_file_filter_labels_and_batch_export_collision_guards() {
    use rocx_i18n::Locale;
    let labels = [
        "Supported Documents",
        "Word Template",
        "OpenDocument Text",
        "Flat OpenDocument Text",
        "Hancom Hangul",
        "Rich Text Format",
        "Plain Text",
        "Web Page (HTML)",
        "EPUB E-Book",
        "Markdown",
        "Markdown Document",
        "All Files",
        "Mail Merge Data Sources (CSV, TSV, JSON, Excel)",
        "Concordance Files",
        "Embedded Attachments & Media",
        "Inert Attachments",
        "Custom Unknown Filter",
    ];
    for label in labels {
        let spec = super::super::FileFilterSpec {
            label,
            extensions: &["xyz"],
        };
        assert_eq!(
            super::super::execute::localized_filter_label(&spec, Locale::En),
            label
        );
        let de = super::super::execute::localized_filter_label(&spec, Locale::De);
        let ar = super::super::execute::localized_filter_label(&spec, Locale::Ar);
        assert!(!de.is_empty() && !de.ends_with('…'), "de={de:?}");
        assert!(!ar.is_empty() && !ar.ends_with('…'), "ar={ar:?}");
    }

    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("source.docx");
    let blank = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let docx_bytes = blank.store().package().to_bytes().unwrap();
    std::fs::write(&src, &docx_bytes).unwrap();
    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(
            vec![root.path().to_path_buf()],
            vec![root.path().to_path_buf()],
        ),
        ..SessionConfig::default()
    })
    .unwrap();
    session.open_file(&src).unwrap();
    let src_txt = root.path().join("source.txt");
    std::fs::write(&src_txt, b"hello").unwrap();
    let profile = ProfilePaths::from_root(root.path().join("profile"));
    let mut state = DocumentWindowState::from_startup(
        session,
        profile,
        crate::profile::DesktopSettings::default(),
        rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
        false,
    );
    let _dlg = super::super::execute::build_async_file_dialog(
        Locale::De,
        FileDialogKind::ExportOdt,
        "Export",
        Some(root.path()),
        Some("copy.odt"),
        None,
    );
    // Empty format list and missing directory fail cleanly.
    assert!(
        super::super::execute::execute_batch_export_approved(&mut state, root.path(), &[], &[])
            .is_err()
    );
    assert!(
        super::super::execute::execute_batch_export_approved(
            &mut state,
            &root.path().join("missing"),
            &["txt"],
            &[]
        )
        .is_err()
    );
    // Existing unapproved output is preserved; approved output replaces cleanly.
    let md_path = root.path().join("source.md");
    std::fs::write(&md_path, b"keep-me").unwrap();
    let blocked = super::super::execute::execute_batch_export_approved(
        &mut state,
        root.path(),
        &["txt", "md"],
        &[],
    )
    .unwrap();
    assert!(blocked.written.is_empty());
    assert_eq!(blocked.errors.len(), 2);
    assert_eq!(std::fs::read(&src_txt).unwrap(), b"hello");
    assert_eq!(std::fs::read(&md_path).unwrap(), b"keep-me");
    let approved_md = md_path.canonicalize().unwrap();
    let replaced = super::super::execute::execute_batch_export_approved(
        &mut state,
        root.path(),
        &["md"],
        &[md_path.clone()],
    )
    .unwrap();
    assert_eq!(replaced.written.len(), 1);
    assert_eq!(replaced.written[0].canonicalize().unwrap(), approved_md);
    assert!(replaced.errors.is_empty());

    // Verify batch_export_targets derives stem from source_path in registry order.
    let targets = super::super::execute::batch_export_targets(&state, root.path(), &["txt", "md"]);
    assert_eq!(targets.len(), 2);
    assert!(targets.contains(&("txt", root.path().join("source.txt"))));
    assert!(targets.contains(&("md", root.path().join("source.md"))));
}
