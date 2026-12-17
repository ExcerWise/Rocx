use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_commands::{ChromeMode, SessionConfig};
use rocx_contracts::{DocumentViewMode, PageSpreadMode};
use rocx_i18n::Locale;
use rocx_io::FormatId;
use rocx_store::{PackageKind, embedded_default_normal_dotx};

use super::{
    DesktopSettings, DocumentPreviewSize, OpenAction, ProfilePaths, ProfilePathsDesktopExt as _,
    append_custom_word, load_custom_dictionary, load_startup_session, open_document_session,
};
use crate::cli::CliArgs;
use crate::limits::MAX_RECENT_FILES;

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rocx_profile_{prefix}_{}_{}",
            std::process::id(),
            seq
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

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
        locale: super::detect_system_locale(),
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
    use super::detect_system_locale_with;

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
    let blocked = super::add_and_save_custom_word(&profile, "confinedword", &mut confined_session);
    assert!(
        matches!(blocked, Err(super::ProfileError::UnsafePath { .. })),
        "expected UnsafePath outside write_roots, got {blocked:?}"
    );
    assert!(!profile.custom_dictionary_path().exists());

    // Allowed when profile root itself is within write_roots.
    let profile_allowed = ProfilePaths::from_root(write_dir.join("profile"));
    let allowed_dict = profile_allowed.custom_dictionary_path();
    if let Some(parent) = allowed_dict.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let allowed_word =
        super::add_and_save_custom_word(&profile_allowed, "allowedword", &mut confined_session)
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

    let m15_settings = DesktopSettings {
        ui_scale: rocx_contracts::UiScale::new(1.50).unwrap(),
        show_style_spotlight: true,
        ribbon_collapsed: true,
        show_start_screen: false,
        ..DesktopSettings::default()
    };
    let path = temp.path().join("m15_settings.json");
    m15_settings.save(&path).expect("save m15 settings");
    let reloaded = DesktopSettings::load(&path).expect("load m15 settings");
    assert_eq!(reloaded.ui_scale.factor(), 1.50);
    assert!(reloaded.show_style_spotlight);
    assert!(reloaded.ribbon_collapsed);
    assert!(!reloaded.show_start_screen);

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

    use super::{resolve_default_author, resolve_version_store};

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
        super::resolve_default_author_with_env(&custom, |_| None),
        AuthorIdentity {
            name: "Author".to_owned(),
            initials: "A".to_owned(),
        }
    );
    assert_eq!(
        super::resolve_default_author_with_env(&custom, |k| {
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

    use super::DesktopSettings;
    use crate::state::ActivePanel;
    use crate::ui::side_panes::{
        DEFAULT_PANE_WIDTH_PX, DetachedWindowBounds, MAX_PANE_WIDTH_PX, MIN_PANE_WIDTH_PX,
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
    assert!((DEFAULT_PANE_WIDTH_PX - 280.0).abs() < 1e-4);
}

fn seed_sv_user_dictionary_packs(profile: &ProfilePaths, settings: &DesktopSettings) {
    assert!(profile.dictionaries_dir().is_dir());
    assert!(profile.compliance_dir().is_dir());
    assert!(!settings.languagetool.enabled);
    assert!(settings.proofing_rules.check_spelling);
    assert!(settings.proofing_rules.check_grammar);
    assert!(settings.proofing_rules.check_style);
    assert!(settings.compliance.enabled);
    assert!(settings.compliance.check_writing);
    assert!(settings.compliance.check_orthography);
    assert!(settings.compliance.check_typography);

    std::fs::write(profile.dictionaries_dir().join("sv-SE.aff"), "SET UTF-8\n").expect("write aff");
    std::fs::write(
        profile.dictionaries_dir().join("sv-SE.dic"),
        "2\nhej\nvärlden\n",
    )
    .expect("write dic");
    std::fs::write(profile.dictionaries_dir().join("hyph_sv-SE.pat"), "1he\n").expect("write pat");
    std::fs::write(
        profile.dictionaries_dir().join("thesaurus_sv-SE.dat"),
        "UTF-8\nglad|1\n(adj)|lycklig|munter\n",
    )
    .expect("write dat");
}

fn assert_dictionaries_symlink_rejected(temp_root: &std::path::Path, reloaded: &DesktopSettings) {
    // Symlink/junction at `<profile>/dictionaries` must be strictly rejected.
    let sym_profile = ProfilePaths::from_root(temp_root.join("sym_profile"));
    std::fs::create_dir_all(sym_profile.root()).unwrap();
    let target_dir = temp_root.join("sym_dict_target");
    std::fs::create_dir_all(&target_dir).unwrap();
    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(sym_profile.dictionaries_dir())
            .arg(&target_dir)
            .status()
            .expect("mklink /J");
        assert!(status.success());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&target_dir, sym_profile.dictionaries_dir())
            .expect("symlink dictionaries");
    }
    assert!(sym_profile.ensure_initialized().is_err());
    assert!(load_startup_session(&CliArgs::default(), &sym_profile, reloaded).is_err());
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

    super::add_and_save_custom_word(&profile, "AlphaTerm", &mut startup.session)
        .expect("add custom word");
    assert!(
        super::remove_and_save_custom_word(&profile, "AlphaTerm", &mut startup.session)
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
    let err = super::install_and_persist_user_dictionary(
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
        super::install_and_persist_user_dictionary(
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
    let installed = super::install_and_persist_user_dictionary(
        &profile,
        &sv_tag,
        &aff_src,
        &dic_src,
        &mut session,
    )
    .expect("install sv-SE");
    assert_eq!(installed.language, "sv-SE");
    assert!(
        super::remove_and_delete_user_dictionary(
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
    assert!(super::remove_and_delete_user_dictionary(&sym_profile, &sv_tag, &mut session).is_err());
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
        super::install_and_persist_user_thesaurus_bytes(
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
        super::install_and_persist_user_thesaurus_bytes(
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
    let count = super::install_and_persist_user_thesaurus_bytes(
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
    super::sync_profile_user_dictionaries(&profile, &mut reloaded).expect("sync profile");
    let lookup = reloaded
        .proof()
        .lookup_thesaurus("schnell", &LanguageTag::parse("de-DE"))
        .expect("override loaded from profile dir");
    assert_eq!(lookup.senses[0].synonyms, vec!["rasch", "blitzschnell"]);

    // 4. Removing user override deletes file and reverts cleanly to bundled de thesaurus.
    assert!(
        super::remove_and_delete_user_thesaurus(&profile, &de_tag, &mut reloaded)
            .expect("remove user de thesaurus")
    );
    assert!(!profile.dictionaries_dir().join("thesaurus_de.dat").exists());
    assert!(!reloaded.proof().thesaurus().is_user_installed("de"));
    assert!(
        reloaded.proof().thesaurus().get("de").is_some(),
        "bundled de thesaurus must remain active after removing override"
    );
    // Bundled-only removal must be rejected.
    assert!(super::remove_and_delete_user_thesaurus(&profile, &de_tag, &mut reloaded).is_err());
}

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
    let (session, _) = super::open_document_session(&doc_path, OpenAction::CliOpen, &profile, cfg)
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
    let loaded = super::load_startup_session_with_fonts(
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
        super::DisplayWorkArea {
            uuid: Some("primary".to_owned()),
            visible_x: 0.0,
            visible_y: 0.0,
            visible_w: 1920.0,
            visible_h: 1040.0,
        },
        super::DisplayWorkArea {
            uuid: Some("left-monitor".to_owned()),
            visible_x: -1920.0,
            visible_y: -120.0,
            visible_w: 1920.0,
            visible_h: 1080.0,
        },
    ];

    // Restores negative coordinates on matching secondary monitor UUID.
    let saved_left = super::DialogWindowPlacement {
        display_uuid: Some("left-monitor".to_owned()),
        x_px: -1200.0,
        y_px: -40.0,
    };
    let (rect, idx) =
        super::resolve_dialog_window_bounds(Some(&saved_left), &displays, None, (640.0, 480.0));
    assert_eq!(idx, Some(1));
    assert_eq!(rect.x, -1200.0);
    assert_eq!(rect.y, -40.0);

    // Clamps partially off-screen saved bounds within that monitor's work area.
    let off_edge = super::DialogWindowPlacement {
        display_uuid: Some("primary".to_owned()),
        x_px: 1850.0,
        y_px: 980.0,
    };
    let (clamped, idx) =
        super::resolve_dialog_window_bounds(Some(&off_edge), &displays, None, (640.0, 480.0));
    assert_eq!(idx, Some(0));
    assert_eq!(clamped.x, 1920.0 - 640.0);
    assert_eq!(clamped.y, 1040.0 - 480.0);

    // Disconnected monitor falls back to centering on parent window's display.
    let disconnected = super::DialogWindowPlacement {
        display_uuid: Some("unplugged-monitor".to_owned()),
        x_px: 3000.0,
        y_px: 200.0,
    };
    let parent = super::RectF {
        x: -1800.0,
        y: 0.0,
        width: 1200.0,
        height: 800.0,
    };
    let (fallback, idx) = super::resolve_dialog_window_bounds(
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
    assert_eq!(super::AutoSaveInterval::Off.duration(), None);
    assert_eq!(
        super::AutoSaveInterval::Seconds10.duration(),
        Some(Duration::from_secs(10))
    );
    assert_eq!(
        super::AutoSaveInterval::Seconds30.duration(),
        Some(Duration::from_secs(30))
    );
    assert_eq!(
        super::AutoSaveInterval::Minutes1.duration(),
        Some(Duration::from_secs(60))
    );
    assert_eq!(
        super::AutoSaveInterval::Minutes5.duration(),
        Some(Duration::from_secs(300))
    );
    assert_eq!(
        super::AutoSaveInterval::Minutes10.duration(),
        Some(Duration::from_secs(600))
    );

    let decoded: super::DesktopSettings = serde_json::from_str("{}").expect("empty settings");
    assert_eq!(decoded.auto_save_interval, super::AutoSaveInterval::Off);

    let mut cfg = decoded;
    cfg.auto_save_interval = super::AutoSaveInterval::Minutes5;
    let round: super::DesktopSettings =
        serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
    assert_eq!(round.auto_save_interval, super::AutoSaveInterval::Minutes5);
}

#[test]
fn recent_shapes_sanitize_deduplicate_cap_and_roundtrip() {
    let mut settings = super::DesktopSettings::default();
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
        super::sanitize_recent_shapes(&raw),
        vec!["rect".to_owned(), "star5".to_owned()]
    );
}

#[test]
fn find_replace_history_sanitizes_deduplicates_caps_at_ten_and_roundtrips() {
    let mut settings = super::DesktopSettings::default();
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
    let reloaded = super::DesktopSettings::load(&path).expect("reload settings");
    assert_eq!(reloaded.recent_find_queries, settings.recent_find_queries);
    assert_eq!(
        reloaded.recent_replace_values,
        settings.recent_replace_values
    );

    let legacy: super::DesktopSettings = serde_json::from_str("{}").expect("legacy defaults");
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

    assert_eq!(super::TEMPLATE_LANGUAGE_SUBFOLDERS.len(), 16);
    assert_eq!(super::template_language_folder_for_tag("en-GB"), "en-GB");
    assert_eq!(super::template_language_folder_for_tag("en-US"), "en");
    assert_eq!(super::template_language_folder_for_tag("de-DE"), "de");
    assert_eq!(
        super::resolve_template_language_folder_exact("ko-KR"),
        Some("ko")
    );
    assert_eq!(super::template_language_folder_for_tag("ko-KR"), "ko");
    assert_eq!(
        profile.locale_normal_template_path(Locale::Ko.bcp47_tag()),
        profile.templates_dir().join("ko").join("Normal.dotx")
    );
    assert!(
        profile
            .locale_normal_template_path(Locale::Ko.bcp47_tag())
            .is_file()
    );

    for tag in super::TEMPLATE_LANGUAGE_SUBFOLDERS {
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
    let legacy: super::DesktopSettings =
        serde_json::from_str("{}").expect("legacy settings deserialize");
    assert_eq!(
        legacy.default_paste_mode,
        super::DefaultPasteMode::KeepSourceFormatting
    );
    assert_eq!(legacy.last_paste_special_mode, None);
    assert!(!legacy.has_custom_default_paste_mode);

    let temp = TempDirGuard::new("paste_special_settings_round_trip");
    let path = temp.path().join("settings.json");
    let custom = super::DesktopSettings {
        default_paste_mode: super::DefaultPasteMode::MergeFormatting,
        last_paste_special_mode: Some(super::DefaultPasteMode::KeepTextOnly),
        has_custom_default_paste_mode: true,
        ..super::DesktopSettings::default()
    };
    custom.save(&path).expect("save settings");

    let reloaded = super::DesktopSettings::load(&path).expect("reload settings");
    assert_eq!(
        reloaded.default_paste_mode,
        super::DefaultPasteMode::MergeFormatting
    );
    assert_eq!(
        reloaded.last_paste_special_mode,
        Some(super::DefaultPasteMode::KeepTextOnly)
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
        Err(super::ProfileError::UnsafePath { .. })
    ));
}

#[test]
fn master_doc_conversion_prompt_setting_defaults_false_and_roundtrips() {
    let legacy: super::DesktopSettings =
        serde_json::from_str("{}").expect("legacy settings deserialize");
    assert!(!legacy.suppress_master_doc_conversion_prompt);

    let temp = TempDirGuard::new("master_prompt_setting_roundtrip");
    let path = temp.path().join("settings.json");
    let suppressed = super::DesktopSettings {
        suppress_master_doc_conversion_prompt: true,
        ..super::DesktopSettings::default()
    };
    suppressed.save(&path).expect("save settings");

    let reloaded = super::DesktopSettings::load(&path).expect("reload settings");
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
        super::install_and_persist_user_dictionary_bundle(&profile, &entries, &mut session)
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
        super::install_and_persist_user_dictionary_bundle(&profile, &invalid_entries, &mut session)
            .is_err()
    );
    assert!(!profile.dictionaries_dir().join("kgp-BR.aff").exists());

    // Removing one member individually followed by bundle remove skips missing member cleanly.
    assert!(
        super::remove_and_delete_user_dictionary(
            &profile,
            &LanguageTag::parse("yrl-BR"),
            &mut session
        )
        .expect("remove single member")
    );
    let removed_count = super::remove_and_delete_user_dictionary_bundle(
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
    for tag in super::TEMPLATE_LANGUAGE_SUBFOLDERS {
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
        assert!(matches!(err, super::ProfileError::UnsafePath { .. }));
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
    raw.document_library.folders = (0..(super::MAX_DOCUMENT_LIBRARY_FOLDERS + 10))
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
        super::MAX_DOCUMENT_LIBRARY_FOLDERS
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
        document_library: super::DocumentLibrarySettings {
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
        PathBuf::from("c:/docs/work"),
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
        super::sanitize_dismissed_update_version(Some("  v0.2.5  ")),
        Some("0.2.5".to_owned())
    );
    assert_eq!(
        super::sanitize_dismissed_update_version(Some("1.10.3")),
        Some("1.10.3".to_owned())
    );
    assert_eq!(
        super::sanitize_dismissed_update_version(Some("not-a-version")),
        None
    );
    assert_eq!(super::sanitize_dismissed_update_version(Some("1.2")), None);
    assert_eq!(
        super::sanitize_dismissed_update_version(Some("1.2.3-beta")),
        None
    );
    assert_eq!(
        super::sanitize_dismissed_update_version(Some("1.2.3\0")),
        None
    );
    assert_eq!(
        super::sanitize_dismissed_update_version(Some(&"9".repeat(65))),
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
