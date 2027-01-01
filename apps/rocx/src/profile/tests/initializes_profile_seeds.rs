use super::*;

#[test]
fn initializes_profile_seeds_normal_dotx_and_round_trips_settings_and_custom_dict() {
    let temp = TempDirGuard::new("init");
    let profile = ProfilePaths::from_root(temp.path());
    let mut settings = profile.ensure_initialized().expect("init profile");

    assert!(profile.templates_dir().is_dir());
    assert!(profile.recovery_dir().is_dir());
    assert!(profile.crashes_dir().is_dir());
    assert!(profile.normal_template_path().is_file());
    assert!(profile.settings_path().is_file());
    let mut expected = DesktopSettings {
        locale: super::super::detect_system_locale(),
        ..DesktopSettings::default()
    };
    expected.feature_visibility.onboarding_completed = false;
    assert_eq!(settings, expected);

    // Bounded recent files capped at MAX_RECENT_FILES (16) and deduplicated.
    for i in 0..24 {
        settings.record_recent_file(temp.path().join(format!("doc_{i}.docx")));
    }
    settings.record_recent_file(temp.path().join("doc_5.docx"));
    assert_eq!(settings.recent_files.len(), MAX_RECENT_FILES);
    assert_eq!(settings.recent_files[0], temp.path().join("doc_5.docx"));

    settings.chrome_mode = ChromeMode::ClassicMenus;
    settings.locale = Locale::Ja;
    settings
        .save(&profile.settings_path())
        .expect("save settings");
    let reloaded = DesktopSettings::load(&profile.settings_path()).expect("reload settings");
    assert_eq!(reloaded, settings);

    // Custom dictionary round-trip in deterministic sorted order.
    let dict_path = profile.custom_dictionary_path();
    assert!(load_custom_dictionary(&dict_path).unwrap().is_empty());
    append_custom_word(&dict_path, "RocxTerm").unwrap();
    append_custom_word(&dict_path, "AlphaTerm").unwrap();
    let dict = load_custom_dictionary(&dict_path).unwrap();
    assert!(dict.contains("rocxterm"));
    assert!(dict.contains("alphaterm"));
    let raw = std::fs::read_to_string(&dict_path).unwrap();
    assert_eq!(raw, "alphaterm\nrocxterm\n");
}

#[test]
fn detect_system_locale_resolves_os_env_and_fallback() {
    use super::super::detect_system_locale_with;

    assert_eq!(
        detect_system_locale_with(|| Some("de-DE".to_owned()), |_| Some("fr_FR".to_owned())),
        Locale::De
    );
    assert_eq!(
        detect_system_locale_with(|| Some("pt_BR".to_owned()), |_| None),
        Locale::PtBr
    );
    assert_eq!(
        detect_system_locale_with(|| Some("ar-EG".to_owned()), |_| None),
        Locale::Ar
    );
    assert_eq!(
        detect_system_locale_with(|| Some("zh-Hans-CN".to_owned()), |_| None),
        Locale::ZhCn
    );
    assert_eq!(
        detect_system_locale_with(
            || Some("   ".to_owned()),
            |k| { (k == "LC_ALL").then(|| "de_DE.UTF-8".to_owned()) }
        ),
        Locale::De
    );
    assert_eq!(
        detect_system_locale_with(|| None, |k| (k == "LANG").then(|| "ja_JP.UTF-8".to_owned())),
        Locale::Ja
    );
    assert_eq!(detect_system_locale_with(|| None, |_| None), Locale::En);
    assert_eq!(
        detect_system_locale_with(|| Some("xx-Unknown".to_owned()), |_| None),
        Locale::En
    );
}

#[test]
fn dotx_cli_open_creates_untitled_docx_while_edit_template_opens_dotx_bound_to_path() {
    let temp = TempDirGuard::new("dotx_rules");
    let profile = ProfilePaths::from_root(temp.path().join("profile"));
    let settings = profile.ensure_initialized().expect("init profile");

    let tpl_path = temp.path().join("Corporate.dotx");
    std::fs::write(
        &tpl_path,
        embedded_default_normal_dotx().to_bytes().unwrap(),
    )
    .unwrap();

    // Opening .dotx via CLI creates an untitled FormatId::Docx session.
    let cli_res = load_startup_session(
        &CliArgs {
            open_path: Some(tpl_path.clone()),
            ..CliArgs::default()
        },
        &profile,
        &settings,
    )
    .expect("CLI open .dotx");
    assert!(cli_res.session.requires_save_as());
    assert_eq!(cli_res.session.lifecycle().source_path, None);
    assert_eq!(cli_res.session.lifecycle().display_name, None);
    assert_eq!(cli_res.session.lifecycle().opened_format, FormatId::Docx);
    assert_eq!(
        cli_res.session.package().package_kind(),
        PackageKind::Document
    );

    let new_from_tpl = load_startup_session(
        &CliArgs {
            new_from_template: Some(tpl_path.clone()),
            ..CliArgs::default()
        },
        &profile,
        &settings,
    )
    .expect("CLI --new-from-template .dotx");
    assert!(new_from_tpl.session.requires_save_as());
    assert_eq!(new_from_tpl.session.lifecycle().source_path, None);
    assert_eq!(new_from_tpl.session.lifecycle().display_name, None);
    assert_eq!(
        new_from_tpl.session.lifecycle().opened_format,
        FormatId::Docx
    );

    let open_copy = load_startup_session(
        &CliArgs {
            open_as_copy: Some(tpl_path.clone()),
            ..CliArgs::default()
        },
        &profile,
        &settings,
    )
    .expect("CLI --open-as-copy");
    assert!(open_copy.session.requires_save_as());
    assert_eq!(open_copy.session.lifecycle().source_path, None);
    assert_eq!(open_copy.session.lifecycle().display_name, None);

    // Opening .dotx via OpenAction::EditTemplate binds path and keeps FormatId::Dotx.
    let (edit_session, _) = open_document_session(
        &tpl_path,
        OpenAction::EditTemplate,
        &profile,
        SessionConfig::default(),
    )
    .expect("EditTemplate open .dotx");
    assert!(!edit_session.requires_save_as());
    assert_eq!(edit_session.lifecycle().source_path, Some(tpl_path));
    assert_eq!(
        edit_session.lifecycle().display_name.as_deref(),
        Some("Corporate.dotx")
    );
    assert_eq!(edit_session.lifecycle().opened_format, FormatId::Dotx);
    assert_eq!(edit_session.package().package_kind(), PackageKind::Template);
}

#[test]
fn attached_template_update_is_blocked_outside_confined_read_roots() {
    use std::sync::Arc;

    use rocx_contracts::{NodeId, ResourceLimits};
    use rocx_store::{
        NodeKind, OoxmlElement, PrefixTag, StyleDefinition, StyleKind, StyleOp,
        TemplateUpdateOutcome, TreePackageStore, XmlNamespace, get_style,
        new_document_from_template, upsert_settings_element,
    };

    let temp = TempDirGuard::new("sandbox_tpl");
    let profile = ProfilePaths::from_root(temp.path().join("profile"));
    let settings = profile.ensure_initialized().expect("init profile");

    let read_dir = temp.path().join("read_root");
    let write_dir = temp.path().join("write_root");
    std::fs::create_dir_all(&read_dir).unwrap();
    std::fs::create_dir_all(&write_dir).unwrap();

    // Seed profile Normal.dotx with a canary style so write-root-only confinement proves
    // blank startup also does not read profile/Templates outside read_roots.
    let custom_normal = {
        let mut s = TreePackageStore::new(embedded_default_normal_dotx());
        s.apply_style_op(StyleOp::CreateStyle(StyleDefinition::new(
            StyleKind::Paragraph,
            "WriteOnlyLeakStyle",
            "WriteOnlyLeakStyle",
        )))
        .unwrap();
        s.package().clone()
    };
    std::fs::write(
        profile.normal_template_path(),
        custom_normal.to_bytes().unwrap(),
    )
    .unwrap();

    // Create Corp.dotx in profile/Templates with a distinct style, and a document inside
    // read_dir referencing it with <w:updateStylesOnOpen/>.
    let corp_tpl_path = profile.templates_dir().join("Corp.dotx");
    let tpl_v1 = embedded_default_normal_dotx();
    let tpl_v2 = {
        let mut s = TreePackageStore::new(tpl_v1.clone());
        s.apply_style_op(StyleOp::CreateStyle(StyleDefinition::new(
            StyleKind::Paragraph,
            "SandboxLeakStyle",
            "SandboxLeakStyle",
        )))
        .unwrap();
        s.package().clone()
    };
    std::fs::write(&corp_tpl_path, tpl_v2.to_bytes().unwrap()).unwrap();

    let mut doc_pkg = new_document_from_template(&tpl_v1, Some(&corp_tpl_path), false).unwrap();
    let upd = OoxmlElement {
        id: NodeId(0),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("updateStylesOnOpen"),
        meta: None,
        attributes: Box::new([]),
        children: Box::new([]),
    };
    upsert_settings_element(&mut doc_pkg, "updateStylesOnOpen", Some(upd)).unwrap();
    let doc_path = read_dir.join("attached.docx");
    std::fs::write(&doc_path, doc_pkg.to_bytes().unwrap()).unwrap();

    // 1) Unrestricted open updates from profile/Templates/Corp.dotx.
    let unrestricted = load_startup_session(
        &CliArgs {
            open_path: Some(doc_path.clone()),
            ..CliArgs::default()
        },
        &profile,
        &settings,
    )
    .expect("unrestricted open");
    assert!(matches!(
        unrestricted.template_update,
        TemplateUpdateOutcome::UpdatedFromTemplate { .. }
    ));
    assert!(get_style(unrestricted.session.package(), "SandboxLeakStyle").is_some());

    // 2) Confined to --automation-read-root (excluding profile/Templates) must NOT auto-read Corp.dotx.
    let confined_ro = load_startup_session(
        &CliArgs {
            open_path: Some(doc_path),
            automation_read_roots: vec![read_dir],
            automation_write_roots: vec![write_dir.clone()],
            automation_confined: true,
            ..CliArgs::default()
        },
        &profile,
        &settings,
    )
    .expect("confined read-root open");
    assert!(confined_ro.sandbox_active);
    assert!(
        matches!(
            confined_ro.template_update,
            TemplateUpdateOutcome::RequiresUserConsent { .. }
        ),
        "expected RequiresUserConsent outside read_roots, got {:?}",
        confined_ro.template_update
    );
    assert!(get_style(confined_ro.session.package(), "SandboxLeakStyle").is_none());

    // 3) Confined with ONLY --automation-write-root (empty read_roots) must NOT read profile/Templates/Normal.dotx.
    let write_only = load_startup_session(
        &CliArgs {
            automation_write_roots: vec![write_dir.clone()],
            ..CliArgs::default()
        },
        &profile,
        &settings,
    )
    .expect("write-only blank startup");
    assert!(write_only.sandbox_active);
    assert!(get_style(write_only.session.package(), "WriteOnlyLeakStyle").is_none());
    let _ = ResourceLimits::DEFAULT;

    // 4) Confined session rejects writing profile custom dictionary outside write_roots.
    let mut confined_session = write_only.session;
    let blocked =
        super::super::add_and_save_custom_word(&profile, "confinedword", &mut confined_session);
    assert!(
        matches!(blocked, Err(super::super::ProfileError::UnsafePath { .. })),
        "expected UnsafePath outside write_roots, got {blocked:?}"
    );
    assert!(!profile.custom_dictionary_path().exists());

    // Allowed when profile root itself is within write_roots.
    let profile_allowed = ProfilePaths::from_root(write_dir.join("profile"));
    let allowed_dict = profile_allowed.custom_dictionary_path();
    if let Some(parent) = allowed_dict.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let allowed_word = super::super::add_and_save_custom_word(
        &profile_allowed,
        "allowedword",
        &mut confined_session,
    )
    .expect("write inside write_roots succeeds");
    assert_eq!(allowed_word, "allowedword");
    assert!(
        load_custom_dictionary(&allowed_dict)
            .unwrap()
            .contains("allowedword")
    );
}

#[test]
fn m15_desktop_settings_defaults_roundtrip_and_sanitization() {
    let temp = TempDirGuard::new("m15_settings");
    let legacy: DesktopSettings =
        serde_json::from_str(r#"{"chrome_mode":"ClassicMenus","locale":"Fr"}"#)
            .expect("deserialize legacy settings");
    assert_eq!(legacy.ui_scale.factor(), 1.0);
    assert!(!legacy.show_style_spotlight);
    assert!(!legacy.ribbon_collapsed);
    assert!(legacy.show_start_screen);
    assert!(!legacy.filter_fonts_by_language);

    let m15_settings = DesktopSettings {
        ui_scale: rocx_contracts::UiScale::new(1.50).unwrap(),
        show_style_spotlight: true,
        ribbon_collapsed: true,
        show_start_screen: false,
        filter_fonts_by_language: true,
        ..DesktopSettings::default()
    };
    let path = temp.path().join("m15_settings.json");
    m15_settings.save(&path).expect("save m15 settings");
    let reloaded = DesktopSettings::load(&path).expect("load m15 settings");
    assert_eq!(reloaded.ui_scale.factor(), 1.50);
    assert!(reloaded.show_style_spotlight);
    assert!(reloaded.ribbon_collapsed);
    assert!(!reloaded.show_start_screen);
    assert!(reloaded.filter_fonts_by_language);

    let bad_scale_path = temp.path().join("bad_scale_settings.json");
    std::fs::write(&bad_scale_path, r#"{"ui_scale": 9.5}"#).expect("write bad scale");
    let clamped = DesktopSettings::load(&bad_scale_path).expect("load sanitized");
    assert_eq!(clamped.ui_scale.factor(), rocx_contracts::UiScale::MAX);

    let mut pinned_settings = DesktopSettings::default();
    let doc_a = temp.path().join("a.docx");
    let doc_b = temp.path().join("b.docx");
    pinned_settings.record_recent_file(doc_a.clone());
    pinned_settings.record_recent_file(doc_b.clone());
    assert!(pinned_settings.toggle_pin_recent_file(&doc_a));
    assert!(pinned_settings.is_recent_pinned(&doc_a));
    assert!(!pinned_settings.toggle_pin_recent_file(&doc_a));
    assert!(!pinned_settings.is_recent_pinned(&doc_a));
    assert!(pinned_settings.toggle_pin_recent_file(&doc_b));
    pinned_settings.remove_recent_file(&doc_b);
    assert!(!pinned_settings.recent_files.contains(&doc_b));
    assert!(!pinned_settings.is_recent_pinned(&doc_b));
}

#[test]
fn profile_initializes_versions_dir_and_confines_version_store_to_sandbox() {
    use rocx_commands::PathSandbox;
    use rocx_contracts::AuthorIdentity;

    use super::super::{resolve_default_author, resolve_version_store};

    let temp = TempDirGuard::new("versions_sandbox");
    let profile_root = temp.path().join("profile");
    let profile = ProfilePaths::from_root(&profile_root);
    let settings = profile.ensure_initialized().expect("init profile");

    assert!(profile.versions_dir().is_dir());
    assert_eq!(profile.versions_dir(), profile_root.join("versions"));
    assert!(!settings.show_classic_reviewing_toolbar);
    assert_eq!(settings.reviewer_author, None);

    // Old settings.json without M8/M13 fields deserializes with defaults.
    let legacy: DesktopSettings =
        serde_json::from_str(r#"{"chrome_mode":"ClassicMenus","locale":"Fr"}"#)
            .expect("deserialize legacy settings");
    assert!(!legacy.show_classic_reviewing_toolbar);
    assert_eq!(legacy.reviewer_author, None);
    assert_eq!(legacy.view_mode, DocumentViewMode::PrintLayout);
    assert_eq!(legacy.page_spread_mode, PageSpreadMode::SinglePage);
    assert!(!legacy.hide_whitespace);

    // M13 view/spread/whitespace settings roundtrip cleanly.
    let m13_settings = DesktopSettings {
        view_mode: DocumentViewMode::WebLayout,
        page_spread_mode: PageSpreadMode::MultiPage,
        hide_whitespace: true,
        ..DesktopSettings::default()
    };
    let m13_path = temp.path().join("m13_settings.json");
    m13_settings.save(&m13_path).expect("save m13 settings");
    let reloaded = DesktopSettings::load(&m13_path).expect("load m13 settings");
    assert_eq!(reloaded.view_mode, DocumentViewMode::WebLayout);
    assert_eq!(reloaded.page_spread_mode, PageSpreadMode::MultiPage);
    assert!(reloaded.hide_whitespace);

    // Unrestricted sandbox resolves VersionStore cleanly.
    assert!(resolve_version_store(&profile, &PathSandbox::unrestricted()).is_some());

    // Confined sandbox forbidding `<profile>/versions` returns None.
    let outside_write = temp.path().join("other_write");
    std::fs::create_dir_all(&outside_write).unwrap();
    let forbidding_sandbox = PathSandbox::confined(vec![], vec![outside_write.clone()]);
    assert!(resolve_version_store(&profile, &forbidding_sandbox).is_none());

    // Confined sandbox allowing `<profile>/versions` inside write_roots succeeds.
    let allowed_profile = ProfilePaths::from_root(outside_write.join("allowed_profile"));
    let allowed_settings = allowed_profile
        .ensure_initialized()
        .expect("init allowed profile");
    let allowing_sandbox = PathSandbox::confined(vec![], vec![outside_write.clone()]);
    assert!(resolve_version_store(&allowed_profile, &allowing_sandbox).is_some());

    // Unsafe symlink/junction at `<profile>/versions` is rejected.
    let symlink_profile = ProfilePaths::from_root(temp.path().join("symlink_profile"));
    std::fs::create_dir_all(symlink_profile.root()).unwrap();
    let target_dir = temp.path().join("sym_target");
    std::fs::create_dir_all(&target_dir).unwrap();
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(symlink_profile.versions_dir())
            .arg(&target_dir)
            .status()
            .expect("mklink /J");
        assert!(status.success());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&target_dir, symlink_profile.versions_dir())
            .expect("symlink versions");
    }
    assert!(resolve_version_store(&symlink_profile, &PathSandbox::unrestricted()).is_none());

    // `resolve_default_author` validates configured reviewer_author and falls back cleanly.
    let mut custom = DesktopSettings {
        reviewer_author: Some("  Alice Reviewer  ".to_owned()),
        ..allowed_settings
    };
    assert_eq!(
        resolve_default_author(&custom),
        AuthorIdentity::new("Alice Reviewer", None).unwrap()
    );
    custom.reviewer_author = Some(" \n\t ".to_owned());
    let fallback = resolve_default_author(&custom);
    assert!(!fallback.name.trim().is_empty());
    assert_eq!(
        super::super::resolve_default_author_with_env(&custom, |_| None),
        AuthorIdentity {
            name: "Author".to_owned(),
            initials: "A".to_owned(),
        }
    );
    assert_eq!(
        super::super::resolve_default_author_with_env(&custom, |k| {
            (k == "USER").then(|| "Jane Doe".to_owned())
        }),
        AuthorIdentity {
            name: "Jane Doe".to_owned(),
            initials: "JD".to_owned(),
        }
    );

    // Startup session wires version_store and author according to sandbox & settings.
    let unrestricted_startup =
        load_startup_session(&CliArgs::default(), &profile, &custom).unwrap();
    assert!(unrestricted_startup.session.version_store().is_some());
    assert_eq!(unrestricted_startup.session.author(), &fallback);

    let confined_startup = load_startup_session(
        &CliArgs {
            automation_confined: true,
            ..CliArgs::default()
        },
        &profile,
        &custom,
    )
    .unwrap();
    assert!(confined_startup.session.version_store().is_none());
}

#[test]
fn settings_roundtrips_and_sanitizes_dual_dock_and_detached_bounds() {
    use rocx_contracts::PaneDockSide;

    use super::super::DesktopSettings;
    use crate::state::ActivePanel;
    use crate::ui::side_panes::{
        DEFAULT_PANE_WIDTH_PX, DetachedWindowBounds, MAX_PANE_WIDTH_PX, MIN_PANE_WIDTH_PX,
        SIDE_PANE_SCROLLBAR_GUTTER_PX,
    };

    let temp = TempDirGuard::new("dual_dock_settings");
    let path = temp.path().join("settings.json");

    let settings = DesktopSettings {
        left_panel: ActivePanel::Navigation,
        right_panel: ActivePanel::Comments,
        left_panel_width_px: 310.0,
        right_panel_width_px: 415.0,
        detached_panel: ActivePanel::Styles,
        detached_previous_dock: PaneDockSide::Right,
        detached_bounds: Some(DetachedWindowBounds::new(40.0, 50.0, 340.0, 500.0)),
        ..DesktopSettings::default()
    };
    settings.save(&path).expect("save dual dock settings");

    let reloaded = DesktopSettings::load(&path).expect("load dual dock settings");
    assert_eq!(reloaded.left_panel, ActivePanel::Navigation);
    assert_eq!(reloaded.right_panel, ActivePanel::Comments);
    assert!((reloaded.left_panel_width_px - 310.0).abs() < 1e-4);
    assert!((reloaded.right_panel_width_px - 415.0).abs() < 1e-4);
    assert_eq!(reloaded.detached_panel, ActivePanel::Styles);
    assert_eq!(reloaded.detached_previous_dock, PaneDockSide::Right);
    assert_eq!(
        reloaded.detached_bounds,
        Some(DetachedWindowBounds::new(40.0, 50.0, 340.0, 500.0))
    );

    // Hostile / duplicate / out-of-range settings sanitize cleanly on load.
    std::fs::write(
            &path,
            r#"{
              "left_panel": "Navigation",
              "right_panel": "Navigation",
              "left_panel_width_px": 50.0,
              "right_panel_width_px": 9999.0,
              "detached_panel": "ImageSettings",
              "detached_bounds": { "x_px": -100.0, "y_px": 25.0, "width_px": 900.0, "height_px": 80.0 }
            }"#,
        )
        .expect("write hostile json");
    let sanitized = DesktopSettings::load(&path).expect("load sanitized");
    assert_eq!(sanitized.left_panel, ActivePanel::Navigation);
    assert_eq!(sanitized.right_panel, ActivePanel::None);
    assert!((sanitized.left_panel_width_px - MIN_PANE_WIDTH_PX).abs() < 1e-4);
    assert!((sanitized.right_panel_width_px - MAX_PANE_WIDTH_PX).abs() < 1e-4);
    assert_eq!(sanitized.detached_panel, ActivePanel::None);
    let bounds = sanitized.detached_bounds.expect("bounds sanitized");
    assert!(bounds.x_px >= 0.0);
    assert!((bounds.width_px - MAX_PANE_WIDTH_PX).abs() < 1e-4);
    assert!((DEFAULT_PANE_WIDTH_PX - (280.0 + SIDE_PANE_SCROLLBAR_GUTTER_PX)).abs() < 1e-4);

    // Known edition-supplied panel variants round-trip while unknown future variants degrade
    // gracefully to `ActivePanel::None` instead of failing profile startup.
    std::fs::write(
        &path,
        r#"{
          "left_panel": "Navigation",
          "right_panel": "EditionSidePanel",
          "detached_panel": "FutureEditionPanel"
        }"#,
    )
    .expect("write shared-profile json");
    let shared = DesktopSettings::load(&path).expect("load shared-profile settings");
    assert_eq!(shared.left_panel, ActivePanel::Navigation);
    assert_eq!(shared.right_panel, ActivePanel::EditionSidePanel);
    assert_eq!(shared.detached_panel, ActivePanel::None);

    // Non-string panel values remain rejected as invalid JSON data.
    std::fs::write(&path, r#"{ "right_panel": 42 }"#).expect("write malformed panel json");
    assert!(DesktopSettings::load(&path).is_err());
}

#[test]
fn profile_loads_user_dictionaries_and_persists_proofing_settings() {
    use rocx_contracts::{DictionaryPackSource, LanguageToolConfig, ProofRuleConfig};
    use rocx_proof::LanguageTag;

    let temp = TempDirGuard::new("m19_packs_and_settings");
    let profile = ProfilePaths::from_root(temp.path().join("profile"));
    let mut settings = profile.ensure_initialized().expect("init profile");
    seed_sv_user_dictionary_packs(&profile, &settings);

    settings.proofing_rules = ProofRuleConfig {
        check_spelling: true,
        check_grammar: true,
        check_style: false,
        disabled_rules: ["style.passive_voice".to_owned()].into_iter().collect(),
    };
    std::fs::write(
            profile.compliance_dir().join("sv-SE.json"),
            r#"{
  "id": "compliance.sv-SE",
  "version": "1.0.0",
  "language": "sv-SE",
  "sources": ["W3C Typography"],
  "rules": [
    {
      "id": "compliance.sv-SE.typography.double_space",
      "domain": "typography",
      "title": "Double space",
      "description": "Avoid double ASCII spaces.",
      "sourceRef": "W3C",
      "autoFixSafe": true,
      "matcher": { "kind": "literal", "pattern": "  ", "replacement": " ", "caseSensitive": true, "wholeWord": false }
    }
  ]
}"#,
        )
        .expect("write custom compliance pack");
    settings.compliance = rocx_contracts::ComplianceConfig {
        enabled: true,
        check_writing: false,
        check_orthography: true,
        check_typography: true,
        disabled_rules: [
            "  compliance.en-US.writing.in_order_to  ".to_owned(),
            "   ".to_owned(),
        ]
        .into_iter()
        .collect(),
        ..Default::default()
    };
    settings.languagetool = LanguageToolConfig {
        enabled: false,
        endpoint: "http://127.0.0.1:8081/v2/check".to_owned(),
        allow_remote: false,
        timeout_ms: 4500,
    };
    settings
        .save(&profile.settings_path())
        .expect("save settings");
    let reloaded = DesktopSettings::load(&profile.settings_path()).expect("reload settings");
    assert_eq!(reloaded.proofing_rules, settings.proofing_rules);
    assert_eq!(reloaded.languagetool, settings.languagetool);
    assert!(!reloaded.compliance.check_writing);
    assert!(
        reloaded
            .compliance
            .disabled_rules
            .contains("compliance.en-US.writing.in_order_to")
    );
    assert_eq!(reloaded.compliance.disabled_rules.len(), 1);

    let mut startup =
        load_startup_session(&CliArgs::default(), &profile, &reloaded).expect("startup");
    assert!(
        startup
            .session
            .proof()
            .list_compliance_packs()
            .iter()
            .any(|p| p.language == "sv-SE" && p.source == DictionaryPackSource::User)
    );
    assert_eq!(
        startup.session.proof().compliance_config(),
        &reloaded.compliance
    );
    let packs = startup.session.proof().list_dictionary_packs();
    let sv_pack = packs
        .iter()
        .find(|p| p.language == "sv-SE")
        .expect("sv-SE user pack loaded");
    assert_eq!(sv_pack.source, DictionaryPackSource::User);
    assert!(sv_pack.has_hyphenation);
    assert!(sv_pack.has_thesaurus);

    let thes = startup
        .session
        .proof()
        .lookup_thesaurus("glad", &LanguageTag::parse("sv-SE"))
        .expect("sv-SE user thesaurus lookup");
    assert!(thes.senses[0].synonyms.iter().any(|s| s == "lycklig"));
    assert_eq!(
        startup.session.proof().rule_config(),
        &reloaded.proofing_rules
    );
    assert!(!startup.session.proof().languagetool_config().enabled);

    super::super::add_and_save_custom_word(&profile, "AlphaTerm", &mut startup.session)
        .expect("add custom word");
    assert!(
        super::super::remove_and_save_custom_word(&profile, "AlphaTerm", &mut startup.session)
            .expect("remove custom word")
    );
    assert!(
        !startup
            .session
            .proof()
            .custom_dictionary()
            .contains("alphaterm")
    );
    let disk = load_custom_dictionary(&profile.custom_dictionary_path()).expect("reload dict");
    assert!(!disk.contains("alphaterm"));

    assert_dictionaries_symlink_rejected(temp.path(), &reloaded);
}

#[test]
fn install_and_remove_user_dictionary_are_atomic_on_failure() {
    use rocx_commands::EditorSession;
    use rocx_proof::LanguageTag;

    let temp = TempDirGuard::new("m19_dict_atomic");
    let profile = ProfilePaths::from_root(temp.path().join("profile"));
    profile.ensure_initialized().expect("init profile");

    let src_dir = temp.path().join("src");
    std::fs::create_dir_all(&src_dir).expect("src dir");
    let aff_src = src_dir.join("sv_SE.aff");
    let dic_src = src_dir.join("sv_SE.dic");
    std::fs::write(&aff_src, "SET UTF-8\nTRY esianrtolcdugmphbyfvkwz\n").expect("aff");
    std::fs::write(&dic_src, "1\nhej\n").expect("dic");
    let sv_tag = LanguageTag::parse("sv-SE");

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");

    // 1. Blocked .dic target (existing non-empty dir) causes .dic write to fail after .aff write ->
    //    must roll back .aff (no orphan) and never mutate session.proof().
    let blocked_dic = profile.dictionaries_dir().join("sv-SE.dic");
    std::fs::create_dir_all(blocked_dic.join("keep")).expect("blocking dir");
    let err = super::super::install_and_persist_user_dictionary(
        &profile,
        &sv_tag,
        &aff_src,
        &dic_src,
        &mut session,
    )
    .expect_err("blocked .dic target must fail");
    assert!(!err.to_string().is_empty());
    assert!(
        !profile.dictionaries_dir().join("sv-SE.aff").exists(),
        "orphan sv-SE.aff must be rolled back"
    );
    assert!(
        !session.proof().list_dictionary_packs().iter().any(
            |p| p.language == "sv-SE" && p.source == rocx_contracts::DictionaryPackSource::User
        ),
        "failed disk persist must not leave a Swedish override in memory"
    );
    std::fs::remove_dir_all(&blocked_dic).expect("cleanup blocking dir");

    // 2. Malformed Hunspell dictionary fails before creating disk files or memory entry.
    let bad_dic = src_dir.join("bad.dic");
    std::fs::write(&bad_dic, [0xFF, 0xFE, 0x00]).expect("invalid utf8 dic");
    assert!(
        super::super::install_and_persist_user_dictionary(
            &profile,
            &sv_tag,
            &aff_src,
            &bad_dic,
            &mut session,
        )
        .is_err()
    );
    assert!(!profile.dictionaries_dir().join("sv-SE.aff").exists());

    // 3. Valid install succeeds, and bundled pack removal errors before touching disk.
    let installed = super::super::install_and_persist_user_dictionary(
        &profile,
        &sv_tag,
        &aff_src,
        &dic_src,
        &mut session,
    )
    .expect("install sv-SE");
    assert_eq!(installed.language, "sv-SE");
    assert!(
        super::super::remove_and_delete_user_dictionary(
            &profile,
            &LanguageTag::parse("en-US"),
            &mut session,
        )
        .is_err()
    );

    // 4. Symlinked dictionaries dir rejects install and remove BEFORE mutating session memory.
    let sym_profile = ProfilePaths::from_root(temp.path().join("sym_atomic"));
    std::fs::create_dir_all(sym_profile.root()).expect("sym root");
    let sym_target = temp.path().join("sym_target");
    std::fs::create_dir_all(&sym_target).expect("sym target");
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(sym_profile.dictionaries_dir())
            .arg(&sym_target)
            .status()
            .expect("mklink /J");
        assert!(status.success());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&sym_target, sym_profile.dictionaries_dir()).expect("symlink");
    }
    assert!(
        super::super::remove_and_delete_user_dictionary(&sym_profile, &sv_tag, &mut session)
            .is_err()
    );
    assert!(
        session.proof().list_dictionary_packs().iter().any(
            |p| p.language == "sv-SE" && p.source == rocx_contracts::DictionaryPackSource::User
        ),
        "failed remove under symlinked dir must preserve in-memory dictionary state"
    );
}

#[test]
fn install_and_remove_user_thesaurus_are_atomic_and_persist_across_sync() {
    use rocx_commands::EditorSession;
    use rocx_proof::LanguageTag;

    let temp = TempDirGuard::new("m19_thes_atomic");
    let profile = ProfilePaths::from_root(temp.path().join("profile"));
    profile.ensure_initialized().expect("init profile");

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let de_tag = LanguageTag::parse("de");

    // 1. Invalid payload fails without creating disk file.
    assert!(
        super::super::install_and_persist_user_thesaurus_bytes(
            &profile,
            &de_tag,
            "malformed\n",
            &mut session,
        )
        .is_err()
    );
    assert!(!profile.dictionaries_dir().join("thesaurus_de.dat").exists());

    // 2. Blocked target dir causes failure before mutating session memory.
    let blocked = profile.dictionaries_dir().join("thesaurus_de.dat");
    std::fs::create_dir_all(blocked.join("keep")).expect("blocking dir");
    assert!(
        super::super::install_and_persist_user_thesaurus_bytes(
            &profile,
            &de_tag,
            "UTF-8\nschnell|1\n(adj)|rasch|flink\n",
            &mut session,
        )
        .is_err()
    );
    assert!(!session.proof().thesaurus().is_user_installed("de"));
    std::fs::remove_dir_all(&blocked).expect("cleanup blocking dir");

    // 3. Valid override installs, persists on disk, and survives fresh sync_profile_user_dictionaries.
    let count = super::super::install_and_persist_user_thesaurus_bytes(
        &profile,
        &de_tag,
        "UTF-8\nschnell|1\n(adj)|rasch|blitzschnell\n",
        &mut session,
    )
    .expect("install user de thesaurus");
    assert_eq!(count, 1);
    assert!(
        profile
            .dictionaries_dir()
            .join("thesaurus_de.dat")
            .is_file()
    );
    assert!(session.proof().thesaurus().is_user_installed("de"));

    let mut reloaded = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    super::super::sync_profile_user_dictionaries(&profile, &mut reloaded).expect("sync profile");
    let lookup = reloaded
        .proof()
        .lookup_thesaurus("schnell", &LanguageTag::parse("de-DE"))
        .expect("override loaded from profile dir");
    assert_eq!(lookup.senses[0].synonyms, vec!["rasch", "blitzschnell"]);

    // 4. Removing user override deletes file and reverts cleanly to bundled de thesaurus.
    assert!(
        super::super::remove_and_delete_user_thesaurus(&profile, &de_tag, &mut reloaded)
            .expect("remove user de thesaurus")
    );
    assert!(!profile.dictionaries_dir().join("thesaurus_de.dat").exists());
    assert!(!reloaded.proof().thesaurus().is_user_installed("de"));
    assert!(
        reloaded.proof().thesaurus().get("de").is_some(),
        "bundled de thesaurus must remain active after removing override"
    );
    // Bundled-only removal must be rejected.
    assert!(
        super::super::remove_and_delete_user_thesaurus(&profile, &de_tag, &mut reloaded).is_err()
    );
}
