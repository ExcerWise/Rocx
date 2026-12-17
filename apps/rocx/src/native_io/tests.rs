use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use rocx_commands::{
    ChromeMode, ClipboardPayload, CommandRequest, DocumentSelection, EditorSession,
    MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_IMAGE_BYTES, PasteMode, PathSandbox, SessionConfig,
};
use rocx_contracts::CommandId;
use rocx_i18n::Locale;
use rocx_io::FormatId;
use rocx_layout::CaretPosition;
use rocx_layout::limits::MAX_IMAGE_DIMENSION_PX;
use rocx_store::StoryScope;
use serde_json::json;

use super::{
    FileDialogKind, NativeIoError, OsClipboardBackend, SdiLaunchSpec, build_sdi_args,
    default_save_target_for_session, execute_export, execute_import_styles, execute_insert_image,
    execute_new_blank_document, execute_new_from_template, execute_open_file,
    execute_replace_image, execute_save_as, execute_save_as_detailed, execute_save_direct,
    execute_save_direct_detailed, extract_html_fragment, file_filters_for_kind, paste_from_backend,
    png_to_rgba_image, rgba_image_to_png, scan_personal_templates, sync_copy_or_cut,
};
use crate::profile::{DesktopSettings, ProfilePaths, ProfilePathsDesktopExt as _};
use crate::state::DocumentWindowState;

#[derive(Default)]
struct MockClipboard {
    stored: ClipboardPayload,
}

impl OsClipboardBackend for MockClipboard {
    fn read_payload(&mut self) -> Result<ClipboardPayload, NativeIoError> {
        Ok(self.stored.clone())
    }

    fn write_payload(&mut self, payload: &ClipboardPayload) -> Result<(), NativeIoError> {
        self.stored = payload.clone();
        Ok(())
    }
}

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

    let docx_fallback = super::default_docx_save_target(&md_session);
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

    assert!(super::is_odt_path(std::path::Path::new("report.odt")));
    assert!(super::is_odt_path(std::path::Path::new("REPORT.ODT")));
    assert!(!super::is_odt_path(std::path::Path::new("doc.docx")));
    assert!(!super::is_odt_path(std::path::Path::new("noext")));

    let profile = ProfilePaths::from_root(PathBuf::from("test-profile-odt"));
    let mut odt_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    odt_session.lifecycle_mut().opened_format = FormatId::Odt;
    odt_session.lifecycle_mut().lossy_source = false;
    odt_session.lifecycle_mut().source_path = Some(PathBuf::from("report.odt"));
    odt_session.lifecycle_mut().display_name = Some("report.odt".to_owned());

    let odt_target = default_save_target_for_session(&odt_session, &profile, false);
    assert_eq!(odt_target.kind, FileDialogKind::SaveAsOdt);
    assert_eq!(odt_target.file_name, "report.odt");

    let odt_docx_fallback = super::default_docx_save_target(&odt_session);
    assert_eq!(odt_docx_fallback.kind, FileDialogKind::SaveAs);
    assert_eq!(odt_docx_fallback.file_name, "report.docx");

    let odt_exp = super::default_export_target(&odt_session, "odt");
    assert_eq!(odt_exp.kind, FileDialogKind::ExportOdt);
    assert_eq!(odt_exp.file_name, "report.odt");

    let parsed_odt = super::parse_save_outcome(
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

    let parsed_absent = super::parse_save_outcome(&json!({}), PathBuf::from("fallback.odt"));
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
    assert!(args.contains(&"classic".to_owned()));
    assert!(!args.iter().any(|a| a == "--control"));
    assert!(!args.iter().any(|a| a == "--smoke-exit-ms"));
    assert!(!args.iter().any(|a| a == "--automation-confined"));

    // Verify `--` path guard protects leading `--` filenames through `parse_cli_args`.
    let mut argv = vec!["rocx".to_owned()];
    argv.extend(args);
    let parsed = crate::cli::parse_cli_args(argv).expect("parse SDI args with -- path guard");
    assert_eq!(parsed.open_path, Some(PathBuf::from("--a & b.docx")));

    // Verify confined state propagates sandbox confinement and roots through CLI round-trip.
    let confined_spec = super::sdi_spec_from_state(&state);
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
    let empty_spec = super::sdi_spec_from_state(&empty_state);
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
    super::execute_open_file_as_copy(&mut state, &allowed_file).expect("open as copy");
    assert_eq!(state.session.lifecycle().source_path, None);
    assert_eq!(state.session.lifecycle().display_name, None);
    assert!(state.session.requires_save_as());
    assert_eq!(state.settings.recent_files, before_recents);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn optional_clipboard_error_treats_missing_html_unknown_and_conversion_as_absent_while_propagating_occupied()
 {
    assert!(super::map_optional_clipboard_error(arboard::Error::ContentNotAvailable).is_ok());
    assert!(super::map_optional_clipboard_error(arboard::Error::ConversionFailure).is_ok());
    assert!(
        super::map_optional_clipboard_error(arboard::Error::Unknown {
            description: "failed to read clipboard string".to_owned(),
        })
        .is_ok()
    );
    assert!(matches!(
        super::map_optional_clipboard_error(arboard::Error::ClipboardNotSupported),
        Err(NativeIoError::ClipboardUnavailable(_))
    ));
    assert!(matches!(
        super::map_optional_clipboard_error(arboard::Error::ClipboardOccupied),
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
    assert!(!super::os_matches_session_clipboard(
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
    let same_req = super::prepare_paste_command(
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
    let diff_req = super::prepare_paste_command(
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
    assert!(!super::os_matches_session_clipboard(
        &ext_png_clip.stored,
        session.last_clipboard()
    ));
    let ext_png_req = super::prepare_paste_command(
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
        super::normalize_bounded_clipboard_text(huge_crlf),
        Err(NativeIoError::PayloadTooLarge(_))
    ));
    assert_eq!(
        super::normalize_bounded_clipboard_text("a\r\nb\rc".to_owned()).unwrap(),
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

    assert!(super::is_markdown_path(std::path::Path::new("notes.md")));
    assert!(super::is_markdown_path(std::path::Path::new(
        "README.MARKDOWN"
    )));
    assert!(!super::is_markdown_path(std::path::Path::new("doc.docx")));
    assert!(!super::is_markdown_path(std::path::Path::new("noext")));

    let _ = super::image_mime_for_path(std::path::Path::new("scan.tiff")).unwrap();
    let _ = super::image_mime_for_path(std::path::Path::new("SCAN.TIF")).unwrap();
    assert_eq!(
        super::image_mime_for_path(std::path::Path::new("photo.jxl")).unwrap(),
        "image/jxl"
    );
    assert_eq!(
        super::image_mime_for_path(std::path::Path::new("PHOTO.JXL")).unwrap(),
        "image/jxl"
    );
    assert!(super::image_mime_for_path(std::path::Path::new("bad.exe")).is_err());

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
    let docx_t = super::default_docx_save_target(&s);
    assert!(docx_t.file_name.ends_with(".docx"));
    let tpl_t = default_save_target_for_session(&s, &profile, true);
    assert!(tpl_t.file_name.ends_with(".dotx"));
    let md_exp = super::default_export_target(&s, "md");
    assert_eq!(md_exp.kind, FileDialogKind::ExportMarkdown);
    let pdf_exp = super::default_export_target(&s, "pdf");
    assert_eq!(pdf_exp.kind, FileDialogKind::ExportPdf);
}

#[test]
fn fodt_path_detection_and_export_targets() {
    assert!(super::is_fodt_path(std::path::Path::new("flat.fodt")));
    assert!(super::is_fodt_path(std::path::Path::new("FLAT.FODT")));
    assert!(!super::is_fodt_path(std::path::Path::new("doc.odt")));

    let s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let fodt_exp = super::default_export_target(&s, "fodt");
    assert_eq!(fodt_exp.kind, FileDialogKind::ExportFodt);
    assert!(fodt_exp.file_name.ends_with(".fodt"));
    assert!(!file_filters_for_kind(FileDialogKind::SaveAsFodt).is_empty());
    assert!(!file_filters_for_kind(FileDialogKind::ExportFodt).is_empty());
}

#[test]
fn hwpx_path_detection_and_export_targets() {
    assert!(super::is_hwpx_path(std::path::Path::new("report.hwpx")));
    assert!(super::is_hwpx_path(std::path::Path::new("REPORT.HWPX")));
    assert!(!super::is_hwpx_path(std::path::Path::new("doc.docx")));

    let s = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let hwpx_exp = super::default_export_target(&s, "hwpx");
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
        super::default_export_target(&s, "rtf").kind,
        FileDialogKind::ExportRtf
    );
    assert_eq!(
        super::default_export_target(&s, "txt").kind,
        FileDialogKind::ExportTxt
    );
    assert_eq!(
        super::default_export_target(&s, "html").kind,
        FileDialogKind::ExportHtml
    );
    assert_eq!(
        super::default_export_target(&s, "epub").kind,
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
        super::execute_apply_concordance(&mut state, &conc_outside),
        Err(super::NativeIoError::SandboxBlocked(_))
    ));
    assert!(matches!(
        super::execute_apply_concordance(
            &mut state,
            std::path::Path::new(r"\\server\share\evil.tsv")
        ),
        Err(super::NativeIoError::SandboxBlocked(_))
    ));
    super::execute_apply_concordance(&mut state, &conc_ok).unwrap();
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

    let err = super::execute_open_file(&mut state, &target_doc).unwrap_err();
    assert!(matches!(err, super::NativeIoError::SandboxLoadFailed(_)));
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
    super::execute_open_file_with_retry(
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

    assert!(super::execute_batch_export(&mut state, &out_dir, &[]).is_err());
    assert!(super::execute_batch_export(&mut state, &root.join("missing-dir"), &["pdf"]).is_err());

    let report = super::execute_batch_export(&mut state, &out_dir, &["md", "txt", "pdf"])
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
    let resolved_ch1 = super::resolve_master_subdoc_target(Some(master_path.as_path()), "ch1.docx")
        .expect("sibling relative subdoc should resolve");
    assert_eq!(resolved_ch1, ch1_path);

    // Nested relative path with mixed separators
    let resolved_ch2 = super::resolve_master_subdoc_target(
        Some(master_path.as_path()),
        "chapters/part1\\ch2.docx",
    )
    .expect("nested relative subdoc should resolve");
    assert_eq!(resolved_ch2, ch2_path);

    // Absolute path
    let abs_str = ch2_path.to_string_lossy().into_owned();
    let resolved_abs = super::resolve_master_subdoc_target(None, &abs_str)
        .expect("absolute path should resolve without master_source");
    assert_eq!(resolved_abs, ch2_path);

    // file:// URI
    let file_uri_path = ch1_path.to_string_lossy().replace('\\', "/");
    let file_uri = if file_uri_path.starts_with('/') {
        format!("file://{file_uri_path}")
    } else {
        format!("file:///{file_uri_path}")
    };
    let resolved_uri = super::resolve_master_subdoc_target(None, &file_uri)
        .expect("file:// URI subdoc should resolve");
    assert_eq!(resolved_uri, ch1_path);

    // Missing file returns descriptive error
    let missing_err =
        super::resolve_master_subdoc_target(Some(master_path.as_path()), "missing.docx")
            .unwrap_err();
    assert!(
        missing_err.contains("missing.docx") || missing_err.to_lowercase().contains("not found"),
        "unexpected missing file error: {missing_err}"
    );

    // Unsaved master (None) with relative path returns descriptive error
    let unsaved_err =
        super::resolve_master_subdoc_target(None, "chapters/part1/ch2.docx").unwrap_err();
    assert!(
        unsaved_err.to_lowercase().contains("saved")
            || unsaved_err.to_lowercase().contains("relative"),
        "unexpected unsaved master error: {unsaved_err}"
    );

    // Empty path returns descriptive error
    assert!(super::resolve_master_subdoc_target(Some(master_path.as_path()), "   ").is_err());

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
        super::resolve_master_subdoc_target(Some(master_path.as_path()), "Chapter%201.docx")
            .expect("%20 relative target should resolve");
    assert_eq!(resolved_pct, chapter_space);

    let resolved_parent = super::resolve_master_subdoc_target(
        Some(master_path.as_path()),
        "../shared%20docs/Appendix%20A.docx",
    )
    .expect("../ + %20 relative target should resolve");
    assert_eq!(resolved_parent, shared_chapter);

    let disp = super::display_path_for_master_subdoc(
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
    let resolved_uri = super::resolve_master_subdoc_target(None, &file_uri)
        .expect("file:/// URI with %20 should resolve");
    assert_eq!(resolved_uri, chapter_space);

    assert!(
        super::resolve_master_subdoc_target(
            Some(master_path.as_path()),
            "https://example.com/ch1.docx",
        )
        .is_err()
    );
    assert!(
        super::resolve_master_subdoc_target(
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
    assert!(!super::prepare_template_directory(
        &profile, &denied, &target
    ));
    assert!(!target.exists());
    let unrestricted = PathSandbox::unrestricted();
    assert!(super::prepare_template_directory(
        &profile,
        &unrestricted,
        &target
    ));
    assert!(target.is_dir());
    assert!(!super::prepare_template_directory(
        &profile, &denied, &target
    ));
    let outside = tmp.path().join("other");
    assert!(!super::prepare_template_directory(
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

    let en_us_found = super::scan_personal_templates_for_language(&profile, &sandbox, "en-US");
    assert!(en_us_found.contains(&profile.locale_normal_template_path("en-US")));
    assert!(en_us_found.contains(&en_custom));
    assert!(!en_us_found.contains(&en_gb_custom));
    assert!(!en_us_found.contains(&de_custom));
    assert!(!en_us_found.contains(&fr_custom));

    let en_gb_found = super::scan_personal_templates_for_language(&profile, &sandbox, "en-GB");
    assert!(en_gb_found.contains(&profile.locale_normal_template_path("en-GB")));
    assert!(en_gb_found.contains(&en_gb_custom));
    assert!(!en_gb_found.contains(&en_custom));
    assert!(!en_gb_found.contains(&de_custom));

    let de_found = super::scan_personal_templates_for_language(&profile, &sandbox, "de-DE");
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
    assert!(super::open_folder_in_file_manager(&missing).is_err());

    let regular_file = root.join("app.log");
    std::fs::write(&regular_file, b"log line").expect("write file");
    assert!(super::open_folder_in_file_manager(&regular_file).is_err());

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
        super::open_folder_in_file_manager(&link_path),
        Err(super::NativeIoError::SandboxBlocked(_))
    ));

    let cmd = super::build_open_folder_command(&link_target);
    let args: Vec<_> = cmd.get_args().collect();
    assert_eq!(args, vec![link_target.as_os_str()]);

    let _ = std::fs::remove_dir_all(&root);
}
