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

mod initializes_profile_seeds;
mod open_document_session;

#[test]
fn workspace_settings_merge_and_sparse_diff_round_trip() {
    let mut global = DesktopSettings {
        dark_canvas: false,
        locale: Locale::En,
        chrome_mode: ChromeMode::ModernRibbon,
        ..Default::default()
    };
    global
        .document_library
        .folders
        .push(PathBuf::from("C:\\global-docs"));
    global.recent_files.push(PathBuf::from("C:\\global.docx"));

    // Fresh workspace gets an empty document_library rather than inheriting global folders.
    let mut overrides = serde_json::Map::new();
    overrides.insert("dark_canvas".to_owned(), serde_json::json!(true));
    overrides.insert("chrome_mode".to_owned(), serde_json::json!("ClassicMenus"));
    // Excluded global-only key must be ignored even if present in overrides.
    overrides.insert(
        "recent_files".to_owned(),
        serde_json::json!(["C:\\sneaky.docx"]),
    );
    let merged = super::merge_workspace_settings(&global, &overrides, None);
    assert!(merged.dark_canvas);
    assert_eq!(merged.chrome_mode, ChromeMode::ClassicMenus);
    assert!(merged.document_library.folders.is_empty());
    assert_eq!(merged.recent_files, vec![PathBuf::from("C:\\global.docx")]);

    // Sparse diff captures only overridden keys and omits excluded keys.
    let diff = super::diff_workspace_settings(&global, &merged, &serde_json::Map::new());
    assert_eq!(diff.get("dark_canvas"), Some(&serde_json::json!(true)));
    assert_eq!(
        diff.get("chrome_mode"),
        Some(&serde_json::json!("ClassicMenus"))
    );
    assert!(!diff.contains_key("document_library"));
    assert!(!diff.contains_key("recent_files"));
    assert!(!diff.contains_key("locale"));

    // Passing explicit workspace document_library restores only workspace folders.
    let ws_lib = serde_json::json!({ "folders": ["C:\\ws-docs"] });
    let merged_with_lib = super::merge_workspace_settings(&global, &diff, Some(&ws_lib));
    assert_eq!(
        merged_with_lib.document_library.folders,
        vec![PathBuf::from("C:\\ws-docs")]
    );
}

#[test]
fn word_count_method_defaults_to_uax29_and_participates_in_workspace_overrides() {
    use rocx_contracts::WordCountMethod;

    // Legacy settings.json without word_count_method defaults cleanly to Uax29.
    let legacy: DesktopSettings = serde_json::from_str("{}").expect("empty settings json");
    assert_eq!(legacy.word_count_method, WordCountMethod::Uax29);

    let global = DesktopSettings {
        word_count_method: WordCountMethod::Uax29,
        ..Default::default()
    };
    let mut overrides = serde_json::Map::new();
    overrides.insert(
        "word_count_method".to_owned(),
        serde_json::json!("microsoftWord"),
    );

    let merged = super::merge_workspace_settings(&global, &overrides, None);
    assert_eq!(merged.word_count_method, WordCountMethod::MicrosoftWord);

    let diff = super::diff_workspace_settings(&global, &merged, &serde_json::Map::new());
    assert_eq!(
        diff.get("word_count_method"),
        Some(&serde_json::json!("microsoftWord"))
    );
}
