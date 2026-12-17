use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_i18n::Locale;

use super::{
    ProfileError, ProfilePaths, TEMPLATE_LANGUAGE_SUBFOLDERS, append_custom_word,
    default_profile_root_dir_with_env, load_custom_dictionary,
    resolve_template_language_folder_exact, template_language_folder_for_tag,
};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rocx_app_core_profile_{prefix}_{}_{}",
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
fn default_profile_root_dir_resolves_rocx_across_platforms() {
    use std::ffi::OsString;

    assert!(default_profile_root_dir_with_env(|_| None).is_err());
    assert!(default_profile_root_dir_with_env(|_| Some(OsString::new())).is_err());

    let resolved = ProfilePaths::resolve_default().expect("default profile dir");
    assert!(
        resolved.root().ends_with("Rocx"),
        "expected `{}` to end with `Rocx`",
        resolved.root().display()
    );

    #[cfg(target_os = "windows")]
    {
        let from_appdata = default_profile_root_dir_with_env(|k| match k {
            "APPDATA" => Some(OsString::from(r"C:\Users\alice\AppData\Roaming")),
            "USERPROFILE" => Some(OsString::from(r"C:\Users\ignored")),
            _ => None,
        })
        .expect("APPDATA resolves");
        assert_eq!(
            from_appdata,
            PathBuf::from(r"C:\Users\alice\AppData\Roaming\Rocx")
        );

        let from_userprofile = default_profile_root_dir_with_env(|k| match k {
            "APPDATA" => Some(OsString::new()),
            "USERPROFILE" => Some(OsString::from(r"C:\Users\alice")),
            _ => None,
        })
        .expect("USERPROFILE fallback resolves");
        assert_eq!(
            from_userprofile,
            PathBuf::from(r"C:\Users\alice\AppData\Roaming\Rocx")
        );
    }

    #[cfg(target_os = "macos")]
    {
        let mac = default_profile_root_dir_with_env(|k| {
            (k == "HOME").then(|| OsString::from("/Users/alice"))
        })
        .expect("HOME resolves");
        assert_eq!(
            mac,
            PathBuf::from("/Users/alice/Library/Application Support/Rocx")
        );
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let xdg = default_profile_root_dir_with_env(|k| match k {
            "XDG_DATA_HOME" => Some(OsString::from("/home/alice/.xdg-data")),
            "HOME" => Some(OsString::from("/home/ignored")),
            _ => None,
        })
        .expect("XDG_DATA_HOME resolves");
        assert_eq!(xdg, PathBuf::from("/home/alice/.xdg-data/Rocx"));

        let home_fallback = default_profile_root_dir_with_env(|k| match k {
            "XDG_DATA_HOME" => Some(OsString::new()),
            "HOME" => Some(OsString::from("/home/alice")),
            _ => None,
        })
        .expect("HOME fallback resolves");
        assert_eq!(
            home_fallback,
            PathBuf::from("/home/alice/.local/share/Rocx")
        );
    }

    let custom =
        ProfilePaths::resolve_default_for_app("RocxPro").expect("custom app profile dir resolves");
    assert!(custom.root().ends_with("RocxPro"));
    let explicit = PathBuf::from("custom-profile-dir");
    assert_eq!(
        ProfilePaths::from_cli_or_default_for_app(Some(&explicit), "RocxPro")
            .expect("explicit overrides app name")
            .root(),
        explicit.as_path()
    );
    assert_eq!(
        ProfilePaths::from_cli_or_default(Some(&explicit))
            .expect("explicit overrides default")
            .root(),
        explicit.as_path()
    );
    for invalid in ["", ".", "..", "a/b", "a\\b", "bad\0name"] {
        assert!(
            ProfilePaths::resolve_default_for_app(invalid).is_err(),
            "must reject invalid app_dir_name `{invalid}`"
        );
    }
}

#[test]
fn ensure_dirs_and_templates_initializes_layout_and_custom_dict_round_trips() {
    let temp = TempDirGuard::new("init");
    let profile = ProfilePaths::from_root(temp.path());
    profile
        .ensure_dirs_and_templates()
        .expect("init profile dirs and templates");

    assert!(profile.templates_dir().is_dir());
    assert!(profile.recovery_dir().is_dir());
    assert!(profile.crashes_dir().is_dir());
    assert!(profile.logs_dir().is_dir());
    assert!(profile.versions_dir().is_dir());
    assert!(profile.dictionaries_dir().is_dir());
    assert!(profile.compliance_dir().is_dir());
    assert!(profile.recent_thumbnails_dir().is_dir());
    assert!(profile.normal_template_path().is_file());
    assert_eq!(
        profile.templates_config().templates_dir.as_deref(),
        Some(profile.templates_dir().as_path())
    );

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

    let custom_sentinel = b"CUSTOM-ROOT-NORMAL-DOTX-BYTES";
    std::fs::write(profile.normal_template_path(), custom_sentinel).expect("write root normal");

    profile.ensure_dirs_and_templates().expect("init profile");
    let root_after = std::fs::read(profile.normal_template_path()).expect("read root normal");
    assert_eq!(root_after, custom_sentinel);

    assert_eq!(TEMPLATE_LANGUAGE_SUBFOLDERS.len(), 16);
    assert_eq!(template_language_folder_for_tag("en-GB"), "en-GB");
    assert_eq!(template_language_folder_for_tag("en-US"), "en");
    assert_eq!(template_language_folder_for_tag("de-DE"), "de");
    assert_eq!(resolve_template_language_folder_exact("ko-KR"), Some("ko"));
    assert_eq!(template_language_folder_for_tag("ko-KR"), "ko");
    assert_eq!(
        profile.locale_normal_template_path(Locale::Ko.bcp47_tag()),
        profile.templates_dir().join("ko").join("Normal.dotx")
    );
    assert!(
        profile
            .locale_normal_template_path(Locale::Ko.bcp47_tag())
            .is_file()
    );

    for tag in TEMPLATE_LANGUAGE_SUBFOLDERS {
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
fn logs_dir_creates_directory_and_rejects_symlinks() {
    let temp = TempDirGuard::new("logs_dir");
    let profile = ProfilePaths::from_root(temp.path().join("profile"));
    assert_eq!(profile.logs_dir(), temp.path().join("profile").join("logs"));

    let created = profile.ensure_logs_dir().expect("create logs dir");
    assert!(created.is_dir());
    assert_eq!(created, profile.logs_dir());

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
        Err(ProfileError::UnsafePath { .. })
    ));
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

    profile
        .ensure_dirs_and_templates()
        .expect("ensure initialized");

    assert_eq!(
        std::fs::read(&custom_path).expect("read sentinel"),
        sentinel,
        "existing customized template must never be overwritten"
    );

    let mut total_seeded = 0usize;
    for tag in TEMPLATE_LANGUAGE_SUBFOLDERS {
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
        assert!(matches!(err, ProfileError::UnsafePath { .. }));
    }
}

#[test]
fn updates_dir_creates_directory_and_rejects_symlinks() {
    let temp = TempDirGuard::new("updates_dir");
    let profile = ProfilePaths::from_root(temp.path().join("profile"));
    assert_eq!(
        profile.updates_dir(),
        temp.path().join("profile").join("updates")
    );

    let created = profile.ensure_updates_dir().expect("create updates dir");
    assert!(created.is_dir());
    assert_eq!(created, profile.updates_dir());

    let sym_profile = ProfilePaths::from_root(temp.path().join("sym_updates_profile"));
    std::fs::create_dir_all(sym_profile.root()).expect("mkdir sym profile");
    let real_target = temp.path().join("real_updates_target");
    std::fs::create_dir_all(&real_target).expect("mkdir target");

    #[cfg(windows)]
    {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(sym_profile.updates_dir())
            .arg(&real_target)
            .status()
            .expect("mklink /J");
        assert!(status.success());
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&real_target, sym_profile.updates_dir())
            .expect("symlink updates");
    }
    #[cfg(any(windows, unix))]
    assert!(matches!(
        sym_profile.ensure_updates_dir(),
        Err(ProfileError::UnsafePath { .. })
    ));
}
