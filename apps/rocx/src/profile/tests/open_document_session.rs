use super::*;

#[test]
fn open_document_session_preserves_original_backup_copy_in_recovery_dir() {
    use rocx_recovery::{DocumentId, RecoveryConfig, RecoveryStore, RecoveryWorker};
    use rocx_store::OoxmlPackage;

    let temp = TempDirGuard::new("open-orig-bak");
    let profile = ProfilePaths::from_root(temp.path().join("profile"));
    let _ = profile.ensure_initialized().expect("init profile");

    let doc_path = temp.path().join("Source.docx");
    let orig_bytes = OoxmlPackage::new_blank().to_bytes().expect("blank docx");
    std::fs::write(&doc_path, &orig_bytes).expect("write source docx");

    let rec_store = RecoveryStore::new(profile.recovery_dir(), RecoveryConfig::default())
        .expect("recovery store");
    let worker = RecoveryWorker::spawn(rec_store.clone()).expect("spawn worker");
    let doc_id = DocumentId::new("startup_orig_doc").expect("doc id");

    let cfg = SessionConfig {
        document_id: Some(doc_id.clone()),
        recovery: Some(worker.handle()),
        ..SessionConfig::default()
    };
    let (session, _) =
        super::super::open_document_session(&doc_path, OpenAction::CliOpen, &profile, cfg)
            .expect("open document session");
    assert!(worker.handle().has_original_backup(&doc_id));

    drop(session);
    worker.shutdown();
}

#[test]
fn startup_with_document_shares_registry_and_starts_background_registration() {
    use std::sync::Arc;

    use rocx_fonts::{DiscoveryMode, FontRegistry};
    use rocx_store::OoxmlPackage;

    let temp = TempDirGuard::new("startup-doc-fonts");
    let profile = ProfilePaths::from_root(temp.path().join("profile"));
    let settings = profile.ensure_initialized().expect("init profile");

    let doc_path = temp.path().join("DocWithFonts.docx");
    std::fs::write(
        &doc_path,
        OoxmlPackage::new_blank().to_bytes().expect("blank docx"),
    )
    .expect("write doc");

    let shared_fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledAndSystem));
    let cli = CliArgs {
        open_path: Some(doc_path),
        ..CliArgs::default()
    };
    let loaded = super::super::load_startup_session_with_fonts(
        &cli,
        &profile,
        &settings,
        None,
        Arc::clone(&shared_fonts),
    )
    .expect("startup with document");

    assert!(Arc::ptr_eq(loaded.session.fonts_arc(), &shared_fonts));
    assert!(
        shared_fonts
            .spawn_background_system_registration(Vec::new())
            .is_none(),
        "document-open startup must trigger background system font registration after prewarming"
    );
}

#[test]
fn resolve_dialog_window_bounds_handles_multi_monitor_negative_coords_and_disconnected_fallback() {
    let displays = vec![
        super::super::DisplayWorkArea {
            uuid: Some("primary".to_owned()),
            visible_x: 0.0,
            visible_y: 0.0,
            visible_w: 1920.0,
            visible_h: 1040.0,
        },
        super::super::DisplayWorkArea {
            uuid: Some("left-monitor".to_owned()),
            visible_x: -1920.0,
            visible_y: -120.0,
            visible_w: 1920.0,
            visible_h: 1080.0,
        },
    ];

    // Restores negative coordinates on matching secondary monitor UUID.
    let saved_left = super::super::DialogWindowPlacement {
        display_uuid: Some("left-monitor".to_owned()),
        x_px: -1200.0,
        y_px: -40.0,
    };
    let (rect, idx) = super::super::resolve_dialog_window_bounds(
        Some(&saved_left),
        &displays,
        None,
        (640.0, 480.0),
    );
    assert_eq!(idx, Some(1));
    assert_eq!(rect.x, -1200.0);
    assert_eq!(rect.y, -40.0);

    // Clamps partially off-screen saved bounds within that monitor's work area.
    let off_edge = super::super::DialogWindowPlacement {
        display_uuid: Some("primary".to_owned()),
        x_px: 1850.0,
        y_px: 980.0,
    };
    let (clamped, idx) = super::super::resolve_dialog_window_bounds(
        Some(&off_edge),
        &displays,
        None,
        (640.0, 480.0),
    );
    assert_eq!(idx, Some(0));
    assert_eq!(clamped.x, 1920.0 - 640.0);
    assert_eq!(clamped.y, 1040.0 - 480.0);

    // Disconnected monitor falls back to centering on parent window's display.
    let disconnected = super::super::DialogWindowPlacement {
        display_uuid: Some("unplugged-monitor".to_owned()),
        x_px: 3000.0,
        y_px: 200.0,
    };
    let parent = super::super::RectF {
        x: -1800.0,
        y: 0.0,
        width: 1200.0,
        height: 800.0,
    };
    let (fallback, idx) = super::super::resolve_dialog_window_bounds(
        Some(&disconnected),
        &displays,
        Some(parent),
        (600.0, 400.0),
    );
    assert_eq!(idx, Some(1));
    assert_eq!(fallback.x, -1500.0);
    assert_eq!(fallback.y, 200.0);
}

#[test]
fn auto_save_interval_durations_and_settings_serde_default_to_off() {
    use std::time::Duration;
    assert_eq!(super::super::AutoSaveInterval::Off.duration(), None);
    assert_eq!(
        super::super::AutoSaveInterval::Seconds10.duration(),
        Some(Duration::from_secs(10))
    );
    assert_eq!(
        super::super::AutoSaveInterval::Seconds30.duration(),
        Some(Duration::from_secs(30))
    );
    assert_eq!(
        super::super::AutoSaveInterval::Minutes1.duration(),
        Some(Duration::from_secs(60))
    );
    assert_eq!(
        super::super::AutoSaveInterval::Minutes5.duration(),
        Some(Duration::from_secs(300))
    );
    assert_eq!(
        super::super::AutoSaveInterval::Minutes10.duration(),
        Some(Duration::from_secs(600))
    );

    let decoded: super::super::DesktopSettings =
        serde_json::from_str("{}").expect("empty settings");
    assert_eq!(
        decoded.auto_save_interval,
        super::super::AutoSaveInterval::Off
    );

    let mut cfg = decoded;
    cfg.auto_save_interval = super::super::AutoSaveInterval::Minutes5;
    let round: super::super::DesktopSettings =
        serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
    assert_eq!(
        round.auto_save_interval,
        super::super::AutoSaveInterval::Minutes5
    );
}

#[test]
fn recent_shapes_sanitize_deduplicate_cap_and_roundtrip() {
    let mut settings = super::super::DesktopSettings::default();
    assert!(!settings.record_recent_shape("unknown_template_xyz"));
    assert!(settings.record_recent_shape("line_arrow"));
    assert!(settings.record_recent_shape("rect"));
    assert!(settings.record_recent_shape("line_arrow"));
    assert_eq!(
        settings.recent_shapes,
        vec!["line_arrow".to_owned(), "rect".to_owned()]
    );

    let catalog = rocx_contracts::shape_template_catalog();
    for entry in catalog.entries().iter().take(20) {
        assert!(settings.record_recent_shape(&entry.id));
    }
    assert_eq!(
        settings.recent_shapes.len(),
        crate::limits::MAX_RECENT_SHAPES
    );

    let raw = vec![
        "bad_id".to_owned(),
        "rect".to_owned(),
        "rect".to_owned(),
        "star5".to_owned(),
    ];
    assert_eq!(
        super::super::sanitize_recent_shapes(&raw),
        vec!["rect".to_owned(), "star5".to_owned()]
    );
}

#[test]
fn find_replace_history_sanitizes_deduplicates_caps_at_ten_and_roundtrips() {
    let mut settings = super::super::DesktopSettings::default();
    assert!(!settings.record_recent_find_query(""));
    assert!(!settings.record_recent_find_query("bad\nline"));
    assert!(!settings.record_recent_find_query("bad\0nul"));
    let too_long = "x".repeat(crate::limits::MAX_FIND_REPLACE_HISTORY_ENTRY_BYTES + 1);
    assert!(!settings.record_recent_find_query(&too_long));
    assert!(settings.record_recent_find_query("  "));
    assert!(settings.record_recent_find_query("\t"));
    settings.recent_find_queries.clear();

    for idx in 1..=15 {
        assert!(settings.record_recent_find_query(&format!("q-{idx}")));
        assert!(settings.record_recent_replace_value(&format!("r-{idx}")));
    }
    assert_eq!(
        settings.recent_find_queries.len(),
        crate::limits::MAX_FIND_REPLACE_HISTORY
    );
    assert_eq!(
        settings.recent_replace_values.len(),
        crate::limits::MAX_FIND_REPLACE_HISTORY
    );
    assert_eq!(settings.recent_find_queries[0], "q-15");
    assert_eq!(settings.recent_find_queries[9], "q-6");

    assert!(settings.record_recent_find_query("q-8"));
    assert_eq!(settings.recent_find_queries[0], "q-8");
    assert_eq!(
        settings
            .recent_find_queries
            .iter()
            .filter(|v| *v == "q-8")
            .count(),
        1
    );

    let temp = TempDirGuard::new("find_replace_history");
    let path = temp.path().join("settings.json");
    settings.save(&path).expect("save settings");
    let reloaded = super::super::DesktopSettings::load(&path).expect("reload settings");
    assert_eq!(reloaded.recent_find_queries, settings.recent_find_queries);
    assert_eq!(
        reloaded.recent_replace_values,
        settings.recent_replace_values
    );

    let legacy: super::super::DesktopSettings =
        serde_json::from_str("{}").expect("legacy defaults");
    assert!(legacy.recent_find_queries.is_empty());
    assert!(legacy.recent_replace_values.is_empty());
}

#[test]
fn recent_thumbnails_dir_creates_cache_path_and_rejects_symlinks() {
    let temp = TempDirGuard::new("recent_thumbnails_dir");
    let profile = ProfilePaths::from_root(temp.path().join("profile"));
    assert_eq!(
        profile.recent_thumbnails_dir(),
        temp.path().join("profile").join("cache").join("thumbnails")
    );

    let dir = profile
        .ensure_recent_thumbnails_dir()
        .expect("ensure recent thumbnails dir");
    assert!(dir.is_dir());

    let sym_profile = ProfilePaths::from_root(temp.path().join("sym_profile"));
    std::fs::create_dir_all(sym_profile.root()).expect("mkdir sym profile");
    let real_target = temp.path().join("real_target");
    std::fs::create_dir_all(&real_target).expect("mkdir target");

    #[cfg(windows)]
    let linked =
        std::os::windows::fs::symlink_dir(&real_target, sym_profile.root().join("cache")).is_ok();
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&real_target, sym_profile.root().join("cache")).is_ok();
    #[cfg(not(any(windows, unix)))]
    let linked = false;

    if linked {
        assert!(sym_profile.ensure_recent_thumbnails_dir().is_err());
    }
}

#[test]
fn seed_locale_normal_dotx_preserves_existing_root_normal_dotx() {
    let temp = TempDirGuard::new("seed_locale_preserve");
    let profile = ProfilePaths::from_root(temp.path().join("profile"));
    std::fs::create_dir_all(profile.templates_dir()).expect("mkdir templates");

    // Pre-existing custom root Normal.dotx must not be overwritten.
    let custom_sentinel = b"CUSTOM-ROOT-NORMAL-DOTX-BYTES";
    std::fs::write(profile.normal_template_path(), custom_sentinel).expect("write root normal");

    let _settings = profile.ensure_initialized().expect("init profile");
    let root_after = std::fs::read(profile.normal_template_path()).expect("read root normal");
    assert_eq!(root_after, custom_sentinel);

    assert_eq!(super::super::TEMPLATE_LANGUAGE_SUBFOLDERS.len(), 16);
    assert_eq!(
        super::super::template_language_folder_for_tag("en-GB"),
        "en-GB"
    );
    assert_eq!(
        super::super::template_language_folder_for_tag("en-US"),
        "en"
    );
    assert_eq!(
        super::super::template_language_folder_for_tag("de-DE"),
        "de"
    );
    assert_eq!(
        super::super::resolve_template_language_folder_exact("ko-KR"),
        Some("ko")
    );
    assert_eq!(
        super::super::template_language_folder_for_tag("ko-KR"),
        "ko"
    );
    assert_eq!(
        profile.locale_normal_template_path(Locale::Ko.bcp47_tag()),
        profile.templates_dir().join("ko").join("Normal.dotx")
    );
    assert!(
        profile
            .locale_normal_template_path(Locale::Ko.bcp47_tag())
            .is_file()
    );

    for tag in super::super::TEMPLATE_LANGUAGE_SUBFOLDERS {
        let path = profile.locale_normal_template_path(tag);
        assert!(
            path.is_file(),
            "expected seeded Normal.dotx at {}",
            path.display()
        );
        let bytes = std::fs::read(&path).expect("read locale normal");
        let (pkg, _) =
            rocx_store::open_template_for_editing(&bytes, &rocx_contracts::ResourceLimits::DEFAULT)
                .expect("valid locale Normal.dotx");
        let body = pkg.main_part().root.children[0].as_element().expect("body");
        let sect = body
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| e.is_wml("sectPr"))
            .expect("sectPr");
        let pg_sz = sect
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| e.is_wml("pgSz"))
            .expect("pgSz");
        let expected = rocx_store::default_page_size_twips_for_lang(tag);
        assert_eq!(pg_sz.wml_attr("w"), Some(expected.0.to_string().as_str()));
        assert_eq!(pg_sz.wml_attr("h"), Some(expected.1.to_string().as_str()));
    }
}

#[test]
fn paste_special_settings_deserialize_with_legacy_defaults_and_round_trip() {
    let legacy: super::super::DesktopSettings =
        serde_json::from_str("{}").expect("legacy settings deserialize");
    assert_eq!(
        legacy.default_paste_mode,
        super::super::DefaultPasteMode::KeepSourceFormatting
    );
    assert_eq!(legacy.last_paste_special_mode, None);
    assert!(!legacy.has_custom_default_paste_mode);

    let temp = TempDirGuard::new("paste_special_settings_round_trip");
    let path = temp.path().join("settings.json");
    let custom = super::super::DesktopSettings {
        default_paste_mode: super::super::DefaultPasteMode::MergeFormatting,
        last_paste_special_mode: Some(super::super::DefaultPasteMode::KeepTextOnly),
        has_custom_default_paste_mode: true,
        ..super::super::DesktopSettings::default()
    };
    custom.save(&path).expect("save settings");

    let reloaded = super::super::DesktopSettings::load(&path).expect("reload settings");
    assert_eq!(
        reloaded.default_paste_mode,
        super::super::DefaultPasteMode::MergeFormatting
    );
    assert_eq!(
        reloaded.last_paste_special_mode,
        Some(super::super::DefaultPasteMode::KeepTextOnly)
    );
    assert!(reloaded.has_custom_default_paste_mode);
}

#[test]
fn logs_dir_creates_directory_and_rejects_symlinks() {
    let temp = TempDirGuard::new("logs_dir");
    let profile = ProfilePaths::from_root(temp.path().join("profile"));
    assert_eq!(profile.logs_dir(), temp.path().join("profile").join("logs"));

    let created = profile.ensure_logs_dir().expect("create logs dir");
    assert!(created.is_dir());
    assert_eq!(created, profile.logs_dir());

    let init_profile = ProfilePaths::from_root(temp.path().join("init_profile"));
    init_profile
        .ensure_initialized()
        .expect("ensure initialized");
    assert!(init_profile.logs_dir().is_dir());

    let sym_profile = ProfilePaths::from_root(temp.path().join("sym_profile"));
    std::fs::create_dir_all(sym_profile.root()).expect("mkdir sym profile");
    let real_target = temp.path().join("real_logs_target");
    std::fs::create_dir_all(&real_target).expect("mkdir target");

    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(sym_profile.logs_dir())
            .arg(&real_target)
            .status()
            .expect("mklink /J");
        assert!(status.success());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&real_target, sym_profile.logs_dir()).expect("symlink logs");
    }
    #[cfg(any(windows, unix))]
    assert!(matches!(
        sym_profile.ensure_logs_dir(),
        Err(super::super::ProfileError::UnsafePath { .. })
    ));
}

#[test]
fn master_doc_conversion_prompt_setting_defaults_false_and_roundtrips() {
    let legacy: super::super::DesktopSettings =
        serde_json::from_str("{}").expect("legacy settings deserialize");
    assert!(!legacy.suppress_master_doc_conversion_prompt);

    let temp = TempDirGuard::new("master_prompt_setting_roundtrip");
    let path = temp.path().join("settings.json");
    let suppressed = super::super::DesktopSettings {
        suppress_master_doc_conversion_prompt: true,
        ..super::super::DesktopSettings::default()
    };
    suppressed.save(&path).expect("save settings");

    let reloaded = super::super::DesktopSettings::load(&path).expect("reload settings");
    assert!(reloaded.suppress_master_doc_conversion_prompt);
}

#[test]
fn user_dictionary_bundle_installs_persists_rolls_back_and_removes_atomically() {
    use rocx_commands::{EditorSession, SessionConfig};
    use rocx_proof::LanguageTag;

    let temp = TempDirGuard::new("dict_bundle_lifecycle");
    let profile = ProfilePaths::from_root(temp.path().join("profile"));
    profile.ensure_initialized().expect("ensure profile dirs");
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");

    let entries = vec![
        crate::pack_download::DownloadedDictionaryEntry {
            language: LanguageTag::parse("yrl-BR"),
            aff: "SET UTF-8\n".to_owned(),
            dic: "1\nparana\n".to_owned(),
            word_count: 1,
        },
        crate::pack_download::DownloadedDictionaryEntry {
            language: LanguageTag::parse("gug"),
            aff: "SET UTF-8\n".to_owned(),
            dic: "1\nanduti\n".to_owned(),
            word_count: 1,
        },
    ];

    let installed =
        super::super::install_and_persist_user_dictionary_bundle(&profile, &entries, &mut session)
            .expect("install bundle");
    assert_eq!(installed.len(), 2);
    assert!(profile.dictionaries_dir().join("yrl-BR.aff").is_file());
    assert!(profile.dictionaries_dir().join("gug.dic").is_file());

    // Atomic failure on duplicate/invalid entry does not touch existing files on disk.
    let invalid_entries = vec![
        crate::pack_download::DownloadedDictionaryEntry {
            language: LanguageTag::parse("kgp-BR"),
            aff: "SET UTF-8\n".to_owned(),
            dic: "1\nkanhgag\n".to_owned(),
            word_count: 1,
        },
        crate::pack_download::DownloadedDictionaryEntry {
            language: LanguageTag::parse("tpn-BR"),
            aff: "SET UTF-8\n".to_owned(),
            dic: "not_a_count\n".to_owned(),
            word_count: 0,
        },
    ];
    assert!(
        super::super::install_and_persist_user_dictionary_bundle(
            &profile,
            &invalid_entries,
            &mut session
        )
        .is_err()
    );
    assert!(!profile.dictionaries_dir().join("kgp-BR.aff").exists());

    // Removing one member individually followed by bundle remove skips missing member cleanly.
    assert!(
        super::super::remove_and_delete_user_dictionary(
            &profile,
            &LanguageTag::parse("yrl-BR"),
            &mut session
        )
        .expect("remove single member")
    );
    let removed_count = super::super::remove_and_delete_user_dictionary_bundle(
        &profile,
        &[LanguageTag::parse("yrl-BR"), LanguageTag::parse("gug")],
        &mut session,
    )
    .expect("remove bundle");
    assert_eq!(removed_count, 1);
    assert!(!profile.dictionaries_dir().join("gug.aff").exists());
}

#[test]
fn seed_all_locale_gallery_templates_seeds_160_files_and_preserves_custom_edits() {
    let temp = TempDirGuard::new("seed_gallery_templates");
    let profile = ProfilePaths::from_root(temp.path().join("profile"));
    let en_dir = profile.locale_templates_dir("en");
    std::fs::create_dir_all(&en_dir).expect("mkdir en templates");

    let custom_path = en_dir.join("Modern-Resume.dotx");
    let sentinel = b"CUSTOM-USER-TEMPLATE-DO-NOT-OVERWRITE";
    std::fs::write(&custom_path, sentinel).expect("write sentinel");

    let _settings = profile.ensure_initialized().expect("ensure initialized");

    assert_eq!(
        std::fs::read(&custom_path).expect("read sentinel"),
        sentinel,
        "existing customized template must never be overwritten"
    );

    let mut total_seeded = 0usize;
    for tag in super::super::TEMPLATE_LANGUAGE_SUBFOLDERS {
        let dir = profile.locale_templates_dir(tag);
        assert!(dir.join("Normal.dotx").is_file());
        let specs = rocx_store::gallery_templates_for_lang(tag);
        assert_eq!(specs.len(), 10);
        for spec in specs {
            let path = dir.join(&spec.file_name);
            assert!(
                path.is_file(),
                "missing seeded gallery template {}",
                path.display()
            );
            total_seeded += 1;
        }
    }
    assert_eq!(total_seeded, 160);
}

#[test]
fn seed_locale_gallery_templates_rejects_symlink_target() {
    let temp = TempDirGuard::new("seed_gallery_symlink");
    let profile = ProfilePaths::from_root(temp.path().join("profile"));
    let en_dir = profile.locale_templates_dir("en");
    std::fs::create_dir_all(&en_dir).expect("mkdir en");
    let target = temp.path().join("outside.dotx");
    std::fs::write(&target, b"outside").expect("write outside");

    let specs = rocx_store::gallery_templates_for_lang("en");
    let link_path = en_dir.join(&specs[0].file_name);

    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(&target, &link_path).is_ok();
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&target, &link_path).is_ok();
    #[cfg(not(any(windows, unix)))]
    let linked = false;

    if linked {
        let err = profile
            .seed_locale_gallery_templates_if_absent("en")
            .expect_err("symlinked template path must be rejected");
        assert!(matches!(err, super::super::ProfileError::UnsafePath { .. }));
    }
}

#[test]
fn document_library_settings_roundtrip_dedup_and_caps() {
    let temp = TempDirGuard::new("doc_lib_settings");
    let settings_path = temp.path().join("settings.json");

    // Legacy settings JSON without `document_library` deserializes cleanly.
    std::fs::write(&settings_path, br#"{"show_start_screen": true}"#).expect("write legacy");
    let legacy = DesktopSettings::load(&settings_path).expect("load legacy");
    assert!(legacy.document_library.folders.is_empty());
    assert!(legacy.document_library.show_hidden_folders.is_empty());
    assert!(legacy.document_library.hidden_documents.is_empty());

    let mut raw = DesktopSettings::default();
    raw.document_library.folders = (0..(super::super::MAX_DOCUMENT_LIBRARY_FOLDERS + 10))
        .map(|i| PathBuf::from(format!("C:\\Docs\\Folder{i}")))
        .collect();
    raw.document_library.folders.insert(0, PathBuf::from(""));
    raw.document_library
        .folders
        .insert(1, PathBuf::from("c:/docs/folder0"));
    raw.document_library.show_hidden_folders = vec![
        PathBuf::from("C:\\Docs\\Folder0"),
        PathBuf::from("C:\\Docs\\Folder0"),
        PathBuf::from("bad\0path"),
    ];
    raw.document_library.hidden_documents = vec![
        PathBuf::from("C:\\Docs\\Folder0\\a.docx"),
        PathBuf::from("C:\\Docs\\Folder0\\a.docx"),
    ];

    raw.save(&settings_path).expect("save doc lib settings");
    let reloaded = DesktopSettings::load(&settings_path).expect("reload doc lib settings");
    assert_eq!(
        reloaded.document_library.folders.len(),
        super::super::MAX_DOCUMENT_LIBRARY_FOLDERS
    );
    assert_eq!(reloaded.document_library.show_hidden_folders.len(), 1);
    assert_eq!(reloaded.document_library.hidden_documents.len(), 1);
}

#[test]
fn document_preview_size_presets_match_medium_baseline_and_order() {
    assert_eq!(DocumentPreviewSize::default(), DocumentPreviewSize::Medium);
    assert_eq!(
        DocumentPreviewSize::Medium.thumbnail_dimensions_px(),
        (132.0, 170.0)
    );
    assert_eq!(DocumentPreviewSize::Medium.document_card_width_px(), 236.0);
    assert_eq!(DocumentPreviewSize::Medium.template_card_width_px(), 156.0);

    let (sw, sh) = DocumentPreviewSize::Small.thumbnail_dimensions_px();
    let (mw, mh) = DocumentPreviewSize::Medium.thumbnail_dimensions_px();
    let (lw, lh) = DocumentPreviewSize::Large.thumbnail_dimensions_px();
    assert!(sw < mw && mw < lw);
    assert!(sh < mh && mh < lh);
    assert!(
        DocumentPreviewSize::Small.document_card_width_px()
            < DocumentPreviewSize::Medium.document_card_width_px()
            && DocumentPreviewSize::Medium.document_card_width_px()
                < DocumentPreviewSize::Large.document_card_width_px()
    );
    assert!(
        DocumentPreviewSize::Small.template_card_width_px()
            < DocumentPreviewSize::Medium.template_card_width_px()
            && DocumentPreviewSize::Medium.template_card_width_px()
                < DocumentPreviewSize::Large.template_card_width_px()
    );

    for size in DocumentPreviewSize::ALL {
        let (tw, _) = size.thumbnail_dimensions_px();
        assert!(tw < size.document_card_width_px());
        assert!(tw < size.template_card_width_px());
    }
}

#[test]
fn desktop_settings_preview_sizes_roundtrip_and_default_when_missing() {
    let temp = TempDirGuard::new("preview_sizes_roundtrip");
    let settings_path = temp.path().join("settings.json");

    std::fs::write(&settings_path, b"{}").expect("write empty json");
    let empty = DesktopSettings::load(&settings_path).expect("load empty json");
    assert_eq!(empty.recent_preview_size, DocumentPreviewSize::Medium);
    assert_eq!(empty.templates_preview_size, DocumentPreviewSize::Medium);
    assert_eq!(
        empty.document_library.preview_size,
        DocumentPreviewSize::Medium
    );

    let custom = DesktopSettings {
        recent_preview_size: DocumentPreviewSize::Small,
        templates_preview_size: DocumentPreviewSize::Large,
        document_library: super::super::DocumentLibrarySettings {
            preview_size: DocumentPreviewSize::Large,
            ..Default::default()
        },
        ..Default::default()
    };
    custom.save(&settings_path).expect("save custom sizes");
    let reloaded = DesktopSettings::load(&settings_path).expect("reload custom sizes");
    assert_eq!(reloaded.recent_preview_size, DocumentPreviewSize::Small);
    assert_eq!(reloaded.templates_preview_size, DocumentPreviewSize::Large);
    assert_eq!(
        reloaded.document_library.preview_size,
        DocumentPreviewSize::Large
    );
}

#[test]
fn section_collapse_settings_roundtrip_and_sanitize() {
    let temp = TempDirGuard::new("section_collapse_roundtrip");
    let settings_path = temp.path().join("settings.json");

    std::fs::write(&settings_path, b"{}").expect("write empty json");
    let empty = DesktopSettings::load(&settings_path).expect("load empty json");
    assert!(!empty.recent_section_collapsed);
    assert!(!empty.templates_section_collapsed);
    assert!(empty.document_library.collapsed_folders.is_empty());

    let mut custom = DesktopSettings {
        recent_section_collapsed: true,
        templates_section_collapsed: true,
        ..Default::default()
    };
    custom.document_library.collapsed_folders = vec![
        PathBuf::from("C:\\Docs\\Work"),
        PathBuf::from(if cfg!(windows) {
            "c:/docs/work"
        } else {
            "C:\\Docs\\Work"
        }),
        PathBuf::from("bad\0path"),
        PathBuf::from("C:\\Docs\\Archive"),
    ];
    custom.save(&settings_path).expect("save collapse settings");

    let reloaded = DesktopSettings::load(&settings_path).expect("reload collapse settings");
    assert!(reloaded.recent_section_collapsed);
    assert!(reloaded.templates_section_collapsed);
    assert_eq!(
        reloaded.document_library.collapsed_folders,
        vec![
            PathBuf::from("C:\\Docs\\Work"),
            PathBuf::from("C:\\Docs\\Archive"),
        ]
    );
}

#[test]
fn toolbar_layouts_and_qat_slots_reconcile_across_save_and_load() {
    let temp = TempDirGuard::new("toolbar_qat_reconcile");
    let settings_path = temp.path().join("settings.json");

    // Saving custom qat_slots populates toolbar_layouts["qat"] automatically.
    let custom = DesktopSettings {
        qat_slots: vec![
            "file.save".to_owned(),
            "text.bold".to_owned(),
            "file.save".to_owned(),
        ],
        ..DesktopSettings::default()
    };
    custom.save(&settings_path).expect("save custom qat");
    let reloaded = DesktopSettings::load(&settings_path).expect("reload custom qat");
    assert_eq!(reloaded.qat_slots, vec!["file.save", "text.bold"]);
    assert_eq!(
        reloaded.toolbar_layouts.get("qat").unwrap(),
        &vec!["file.save".to_owned(), "text.bold".to_owned()]
    );

    // Partial JSON defining only toolbar_layouts.qat populates qat_slots on load.
    std::fs::write(
        &settings_path,
        br#"{"toolbar_layouts":{"qat":["edit.redo","text.italic"]}}"#,
    )
    .expect("write partial json");
    let partial = DesktopSettings::load(&settings_path).expect("load partial json");
    assert_eq!(partial.qat_slots, vec!["edit.redo", "text.italic"]);
    assert_eq!(
        partial.toolbar_layouts.get("qat").unwrap(),
        &vec!["edit.redo".to_owned(), "text.italic".to_owned()]
    );

    // Explicit empty QAT [] persists as empty rather than resetting to defaults.
    std::fs::write(&settings_path, br#"{"qat_slots":[]}"#).expect("write empty qat");
    let empty = DesktopSettings::load(&settings_path).expect("load empty qat");
    assert!(empty.qat_slots.is_empty());
    assert_eq!(
        empty.toolbar_layouts.get("qat").unwrap(),
        &Vec::<String>::new()
    );
}

#[test]
fn dismissed_update_version_roundtrips_and_sanitizes() {
    assert_eq!(
        super::super::sanitize_dismissed_update_version(Some("  v0.2.5  ")),
        Some("0.2.5".to_owned())
    );
    assert_eq!(
        super::super::sanitize_dismissed_update_version(Some("1.10.3")),
        Some("1.10.3".to_owned())
    );
    assert_eq!(
        super::super::sanitize_dismissed_update_version(Some("not-a-version")),
        None
    );
    assert_eq!(
        super::super::sanitize_dismissed_update_version(Some("1.2")),
        None
    );
    assert_eq!(
        super::super::sanitize_dismissed_update_version(Some("1.2.3-beta")),
        None
    );
    assert_eq!(
        super::super::sanitize_dismissed_update_version(Some("1.2.3\0")),
        None
    );
    assert_eq!(
        super::super::sanitize_dismissed_update_version(Some(&"9".repeat(65))),
        None
    );

    let temp = TempDirGuard::new("dismissed_update_version");
    let settings_path = temp.path().join("settings.json");
    std::fs::write(&settings_path, b"{}").expect("write legacy settings");
    let legacy = DesktopSettings::load(&settings_path).expect("load legacy");
    assert_eq!(legacy.dismissed_update_version, None);

    let custom = DesktopSettings {
        dismissed_update_version: Some("v0.3.0".to_owned()),
        ..Default::default()
    };
    custom.save(&settings_path).expect("save dismissed version");
    let reloaded = DesktopSettings::load(&settings_path).expect("reload dismissed version");
    assert_eq!(reloaded.dismissed_update_version.as_deref(), Some("0.3.0"));

    std::fs::write(
        &settings_path,
        br#"{"dismissed_update_version":"invalid\u0007ver"}"#,
    )
    .expect("write malformed");
    let sanitized = DesktopSettings::load(&settings_path).expect("load malformed");
    assert_eq!(sanitized.dismissed_update_version, None);
}
