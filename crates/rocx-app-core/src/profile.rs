#![forbid(unsafe_code)]

//! Per-user profile directory layout, symlink-safe I/O helpers, `Normal.dotx` & starter template
//! seeding, and custom dictionary persistence.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_i18n::Locale;
use rocx_proof::CustomDictionary;
use rocx_store::{
    TemplatesConfig, build_gallery_template_dotx_bytes, embedded_default_normal_dotx_for_lang,
    gallery_templates_for_lang,
};
use thiserror::Error;

use crate::limits::{MAX_CUSTOM_DICT_BYTES, MAX_CUSTOM_DICT_WORDS};

static ATOMIC_TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

/// Errors returned during profile initialization, settings persistence, and startup document loading.
#[derive(Debug, Error)]
pub enum ProfileError {
    /// Filesystem I/O failure.
    #[error("profile I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// Settings JSON or custom dictionary exceeded bounds or failed parsing.
    #[error("invalid profile data: {0}")]
    InvalidData(String),
    /// Symlink or unsafe profile path rejected.
    #[error("unsafe profile path `{}`: {reason}", path.display())]
    UnsafePath {
        /// Offending path.
        path: PathBuf,
        /// Rejection reason.
        reason: String,
    },
    /// Underlying engine or document format failure during startup load.
    #[error("{0}")]
    Engine(String),
}

/// Platform-standard profile directory layout (`Templates/`, `recovery/`, `versions/`, `settings.json`, `custom-dictionary.txt`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfilePaths {
    root: PathBuf,
}

impl ProfilePaths {
    /// Resolves the platform-standard per-user profile root (`%APPDATA%\Rocx` / `~/Library/Application Support/Rocx`).
    pub fn resolve_default() -> Result<Self, ProfileError> {
        Self::resolve_default_for_app("Rocx")
    }

    /// Resolves the platform-standard per-user profile root for a specific application directory name.
    pub fn resolve_default_for_app(app_dir_name: &str) -> Result<Self, ProfileError> {
        let valid_name = validate_profile_dir_name(app_dir_name)?;
        let root = default_profile_root_dir_for_app(valid_name)?;
        Ok(Self { root })
    }

    /// Wraps an explicit profile directory root.
    #[must_use]
    pub fn from_root(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Resolves `--profile-dir` if supplied or falls back to [`Self::resolve_default`].
    pub fn from_cli_or_default(cli_dir: Option<&Path>) -> Result<Self, ProfileError> {
        Self::from_cli_or_default_for_app(cli_dir, "Rocx")
    }

    /// Resolves `--profile-dir` if supplied or falls back to [`Self::resolve_default_for_app`].
    pub fn from_cli_or_default_for_app(
        cli_dir: Option<&Path>,
        app_dir_name: &str,
    ) -> Result<Self, ProfileError> {
        match cli_dir {
            Some(dir) => Ok(Self::from_root(dir.to_path_buf())),
            None => Self::resolve_default_for_app(app_dir_name),
        }
    }

    /// Returns the profile root directory.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Returns `<profile>/Templates`.
    #[must_use]
    pub fn templates_dir(&self) -> PathBuf {
        self.root.join("Templates")
    }

    /// Returns `<profile>/Templates/<lang_folder>`.
    #[must_use]
    pub fn locale_templates_dir(&self, lang_tag: &str) -> PathBuf {
        self.templates_dir()
            .join(template_language_folder_for_tag(lang_tag))
    }

    /// Returns `<profile>/Templates/<lang_folder>/Normal.dotx`.
    #[must_use]
    pub fn locale_normal_template_path(&self, lang_tag: &str) -> PathBuf {
        self.locale_templates_dir(lang_tag).join("Normal.dotx")
    }

    /// Returns `<profile>/Templates/Normal.dotx`.
    #[must_use]
    pub fn normal_template_path(&self) -> PathBuf {
        self.templates_dir().join("Normal.dotx")
    }

    /// Returns `<profile>/recovery`.
    #[must_use]
    pub fn recovery_dir(&self) -> PathBuf {
        self.root.join("recovery")
    }

    /// Returns `<profile>/crashes`.
    #[must_use]
    pub fn crashes_dir(&self) -> PathBuf {
        self.root.join("crashes")
    }

    /// Returns `<profile>/logs`.
    #[must_use]
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    /// Ensures `<profile>/logs` exists without symbolic links.
    pub fn ensure_logs_dir(&self) -> Result<PathBuf, ProfileError> {
        ensure_dir_no_symlink(&self.root)?;
        let dir = self.logs_dir();
        ensure_dir_no_symlink(&dir)?;
        Ok(dir)
    }

    /// Returns `<profile>/updates`.
    #[must_use]
    pub fn updates_dir(&self) -> PathBuf {
        self.root.join("updates")
    }

    /// Ensures `<profile>/updates` exists without symbolic links.
    pub fn ensure_updates_dir(&self) -> Result<PathBuf, ProfileError> {
        ensure_dir_no_symlink(&self.root)?;
        let dir = self.updates_dir();
        ensure_dir_no_symlink(&dir)?;
        Ok(dir)
    }

    /// Returns `<profile>/versions`.
    #[must_use]
    pub fn versions_dir(&self) -> PathBuf {
        self.root.join("versions")
    }

    /// Returns `<profile>/settings.json`.
    #[must_use]
    pub fn settings_path(&self) -> PathBuf {
        self.root.join("settings.json")
    }

    /// Returns `<profile>/custom-dictionary.txt`.
    #[must_use]
    pub fn custom_dictionary_path(&self) -> PathBuf {
        self.root.join("custom-dictionary.txt")
    }

    /// Returns `<profile>/dictionaries`.
    #[must_use]
    pub fn dictionaries_dir(&self) -> PathBuf {
        self.root.join("dictionaries")
    }

    /// Returns `<profile>/compliance`.
    #[must_use]
    pub fn compliance_dir(&self) -> PathBuf {
        self.root.join("compliance")
    }

    /// Returns `<profile>/cache/thumbnails`.
    #[must_use]
    pub fn recent_thumbnails_dir(&self) -> PathBuf {
        self.root.join("cache").join("thumbnails")
    }

    /// Ensures `<profile>/cache/thumbnails` exists without symbolic links.
    pub fn ensure_recent_thumbnails_dir(&self) -> Result<PathBuf, ProfileError> {
        ensure_dir_no_symlink(&self.root)?;
        ensure_dir_no_symlink(&self.root.join("cache"))?;
        let dir = self.recent_thumbnails_dir();
        ensure_dir_no_symlink(&dir)?;
        Ok(dir)
    }

    /// Returns a [`TemplatesConfig`] rooted at [`Self::templates_dir`].
    #[must_use]
    pub fn templates_config(&self) -> TemplatesConfig {
        TemplatesConfig::with_dir(self.templates_dir())
    }

    /// Creates all profile directories without symbolic links and seeds `Normal.dotx` and starter
    /// gallery templates when absent.
    pub fn ensure_dirs_and_templates(&self) -> Result<(), ProfileError> {
        ensure_dir_no_symlink(&self.root)?;
        ensure_dir_no_symlink(&self.templates_dir())?;
        ensure_dir_no_symlink(&self.recovery_dir())?;
        ensure_dir_no_symlink(&self.crashes_dir())?;
        ensure_dir_no_symlink(&self.logs_dir())?;
        ensure_dir_no_symlink(&self.versions_dir())?;
        ensure_dir_no_symlink(&self.dictionaries_dir())?;
        ensure_dir_no_symlink(&self.compliance_dir())?;
        self.ensure_recent_thumbnails_dir()?;

        self.seed_normal_dotx_if_absent()?;
        self.seed_all_locale_normal_dotx_if_absent()?;
        self.seed_all_locale_gallery_templates_if_absent()?;
        Ok(())
    }

    fn seed_normal_dotx_if_absent(&self) -> Result<(), ProfileError> {
        seed_dotx_if_absent(&self.normal_template_path(), "en-US")
    }

    fn seed_all_locale_normal_dotx_if_absent(&self) -> Result<(), ProfileError> {
        for tag in TEMPLATE_LANGUAGE_SUBFOLDERS {
            let dir = self.templates_dir().join(tag);
            ensure_dir_no_symlink(&dir)?;
            seed_dotx_if_absent(&dir.join("Normal.dotx"), tag)?;
        }
        Ok(())
    }

    /// Seeds the 10 localized starter `.dotx` templates into `<profile>/Templates/<lang_folder>`
    /// when absent, preserving any existing user-customized template files.
    pub fn seed_locale_gallery_templates_if_absent(
        &self,
        lang_tag: &str,
    ) -> Result<(), ProfileError> {
        let dir = self.locale_templates_dir(lang_tag);
        ensure_dir_no_symlink(&dir)?;
        for spec in gallery_templates_for_lang(lang_tag) {
            let path = dir.join(&spec.file_name);
            seed_dotx_bytes_if_absent(&path, || {
                build_gallery_template_dotx_bytes(spec.id, spec.lang_folder)
                    .map_err(|e| ProfileError::Engine(e.to_string()))
            })?;
        }
        Ok(())
    }

    /// Seeds all 10 localized starter `.dotx` templates across all 16 language subfolders.
    pub fn seed_all_locale_gallery_templates_if_absent(&self) -> Result<(), ProfileError> {
        for tag in TEMPLATE_LANGUAGE_SUBFOLDERS {
            self.seed_locale_gallery_templates_if_absent(tag)?;
        }
        Ok(())
    }
}

/// Language indicator subfolders inside `<profile>/Templates` (`Locale::ALL` + `en-GB`).
pub const TEMPLATE_LANGUAGE_SUBFOLDERS: &[&str] = &[
    "ar", "de", "en", "en-GB", "es", "fr", "he", "hi", "id", "ja", "ko", "pl", "pt-BR", "ru", "tr",
    "zh-CN",
];

fn strip_lang_posix_suffix(tag: &str) -> &str {
    let trimmed = tag.trim();
    let before_mod = trimmed.split_once('@').map_or(trimmed, |(p, _)| p);
    before_mod.split_once('.').map_or(before_mod, |(p, _)| p)
}

/// Resolves a BCP-47/POSIX language tag to one of [`TEMPLATE_LANGUAGE_SUBFOLDERS`] when supported.
#[must_use]
pub fn resolve_template_language_folder_exact(lang_tag: &str) -> Option<&'static str> {
    let base = strip_lang_posix_suffix(lang_tag);
    if base.is_empty() {
        return None;
    }
    let mut parts = base.split(['-', '_']).filter(|s| !s.is_empty());
    let primary = parts.next()?;
    if primary.eq_ignore_ascii_case("en") {
        let region = parts.find(|sub| {
            (sub.len() == 2 && sub.bytes().all(|b| b.is_ascii_alphabetic()))
                || (sub.len() == 3 && sub.bytes().all(|b| b.is_ascii_digit()))
        });
        return match region {
            Some(r) if r.eq_ignore_ascii_case("GB") => Some("en-GB"),
            None => Some("en"),
            Some(r) if r.eq_ignore_ascii_case("US") => Some("en"),
            Some(_) => None,
        };
    }
    if primary.eq_ignore_ascii_case("ar") {
        Some("ar")
    } else if primary.eq_ignore_ascii_case("de") {
        Some("de")
    } else if primary.eq_ignore_ascii_case("es") {
        Some("es")
    } else if primary.eq_ignore_ascii_case("fr") {
        Some("fr")
    } else if primary.eq_ignore_ascii_case("he") || primary.eq_ignore_ascii_case("iw") {
        Some("he")
    } else if primary.eq_ignore_ascii_case("hi") {
        Some("hi")
    } else if primary.eq_ignore_ascii_case("id") || primary.eq_ignore_ascii_case("in") {
        Some("id")
    } else if primary.eq_ignore_ascii_case("ja") {
        Some("ja")
    } else if primary.eq_ignore_ascii_case("ko") {
        Some("ko")
    } else if primary.eq_ignore_ascii_case("pl") {
        Some("pl")
    } else if primary.eq_ignore_ascii_case("pt") {
        Some("pt-BR")
    } else if primary.eq_ignore_ascii_case("ru") {
        Some("ru")
    } else if primary.eq_ignore_ascii_case("tr") {
        Some("tr")
    } else if primary.eq_ignore_ascii_case("zh") {
        Some("zh-CN")
    } else {
        None
    }
}

/// Maps `lang_tag` to its canonical subfolder name inside `<profile>/Templates`, defaulting to `"en"`.
#[must_use]
pub fn template_language_folder_for_tag(lang_tag: &str) -> &'static str {
    resolve_template_language_folder_exact(lang_tag)
        .unwrap_or_else(|| Locale::from_bcp47(lang_tag).bcp47_tag())
}

fn seed_dotx_bytes_if_absent<F>(path: &Path, build_bytes: F) -> Result<(), ProfileError>
where
    F: FnOnce() -> Result<Vec<u8>, ProfileError>,
{
    reject_if_symlink(path)?;
    if std::fs::symlink_metadata(path).is_ok() {
        return Ok(());
    }
    let bytes = build_bytes()?;
    match OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(mut file) => {
            file.write_all(&bytes)?;
            Ok(())
        }
        Err(err) if err.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(err) => Err(ProfileError::Io(err)),
    }
}

fn seed_dotx_if_absent(path: &Path, lang_tag: &str) -> Result<(), ProfileError> {
    seed_dotx_bytes_if_absent(path, || {
        embedded_default_normal_dotx_for_lang(lang_tag)
            .to_bytes()
            .map_err(|e| ProfileError::Engine(e.to_string()))
    })
}

/// Validates a single-segment profile application directory name.
pub fn validate_profile_dir_name(app_dir_name: &str) -> Result<&str, ProfileError> {
    if app_dir_name.is_empty()
        || app_dir_name == "."
        || app_dir_name == ".."
        || app_dir_name.contains('/')
        || app_dir_name.contains('\\')
        || app_dir_name.chars().any(char::is_control)
    {
        return Err(ProfileError::InvalidData(format!(
            "invalid profile application directory name `{app_dir_name}`"
        )));
    }
    Ok(app_dir_name)
}

/// Resolves the platform-standard per-user profile root for `app_dir_name` from the process env.
pub fn default_profile_root_dir_for_app(app_dir_name: &str) -> Result<PathBuf, ProfileError> {
    default_profile_root_dir_with_env_for_app(app_dir_name, |key| std::env::var_os(key))
}

/// Testable helper resolving the `"Rocx"` profile root via a custom env reader.
pub fn default_profile_root_dir_with_env<F>(read_env: F) -> Result<PathBuf, ProfileError>
where
    F: FnMut(&str) -> Option<std::ffi::OsString>,
{
    default_profile_root_dir_with_env_for_app("Rocx", read_env)
}

/// Testable helper resolving the per-user profile root for `app_dir_name` via a custom env reader.
pub fn default_profile_root_dir_with_env_for_app<F>(
    app_dir_name: &str,
    mut read_env: F,
) -> Result<PathBuf, ProfileError>
where
    F: FnMut(&str) -> Option<std::ffi::OsString>,
{
    let app_dir_name = validate_profile_dir_name(app_dir_name)?;
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = read_env("APPDATA").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(appdata).join(app_dir_name));
        }
        if let Some(home) = read_env("USERPROFILE").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(home)
                .join("AppData")
                .join("Roaming")
                .join(app_dir_name));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = read_env("HOME").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join(app_dir_name));
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(xdg) = read_env("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(xdg).join(app_dir_name));
        }
        if let Some(home) = read_env("HOME").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(home)
                .join(".local")
                .join("share")
                .join(app_dir_name));
        }
    }
    Err(ProfileError::InvalidData(
        "unable to resolve user profile directory".to_owned(),
    ))
}

/// Loads sorted custom dictionary words from `path` (returning empty if missing).
pub fn load_custom_dictionary(path: &Path) -> Result<CustomDictionary, ProfileError> {
    reject_if_symlink(path)?;
    let Some(bytes) = read_bounded_optional(path, MAX_CUSTOM_DICT_BYTES)? else {
        return Ok(CustomDictionary::new());
    };
    let text = String::from_utf8(bytes).map_err(|e| {
        ProfileError::InvalidData(format!("custom dictionary is not valid UTF-8: {e}"))
    })?;
    let mut dict = CustomDictionary::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if dict.words().len() >= MAX_CUSTOM_DICT_WORDS {
            return Err(ProfileError::InvalidData(format!(
                "custom dictionary exceeds {MAX_CUSTOM_DICT_WORDS} words"
            )));
        }
        let _ = dict.add(trimmed);
    }
    Ok(dict)
}

/// Saves `dict` deterministically to `path` within `MAX_CUSTOM_DICT_BYTES`.
pub fn save_custom_dictionary(path: &Path, dict: &CustomDictionary) -> Result<(), ProfileError> {
    reject_if_symlink(path)?;
    if dict.words().len() > MAX_CUSTOM_DICT_WORDS {
        return Err(ProfileError::InvalidData(format!(
            "custom dictionary exceeds {MAX_CUSTOM_DICT_WORDS} words"
        )));
    }
    let mut content = String::new();
    for word in dict.words() {
        content.push_str(word);
        content.push('\n');
        if content.len() > MAX_CUSTOM_DICT_BYTES {
            return Err(ProfileError::InvalidData(format!(
                "custom dictionary exceeds {MAX_CUSTOM_DICT_BYTES} bytes"
            )));
        }
    }
    write_atomic_via_sibling_temp(path, content.as_bytes())
}

/// Loads `path`, inserts `word`, and persists the updated dictionary.
pub fn append_custom_word(path: &Path, word: &str) -> Result<CustomDictionary, ProfileError> {
    let mut dict = load_custom_dictionary(path)?;
    let normalized = CustomDictionary::normalize_word(word);
    if normalized.is_empty() {
        return Err(ProfileError::InvalidData(
            "custom dictionary word must not be empty".to_owned(),
        ));
    }
    if !dict.contains(&normalized) && dict.words().len() >= MAX_CUSTOM_DICT_WORDS {
        return Err(ProfileError::InvalidData(format!(
            "custom dictionary exceeds {MAX_CUSTOM_DICT_WORDS} words"
        )));
    }
    let _ = dict.add(&normalized);
    save_custom_dictionary(path, &dict)?;
    Ok(dict)
}

/// Returns [`ProfileError::UnsafePath`] if `path` exists as a symbolic link.
pub fn reject_if_symlink(path: &Path) -> Result<(), ProfileError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(ProfileError::UnsafePath {
            path: path.to_path_buf(),
            reason: "symbolic links are not permitted".to_owned(),
        }),
        Ok(_) => Ok(()),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(()),
        Err(err) => Err(ProfileError::Io(err)),
    }
}

/// Creates `dir` (and parents) and verifies `dir` is not a symbolic link.
pub fn ensure_dir_no_symlink(dir: &Path) -> Result<(), ProfileError> {
    reject_if_symlink(dir)?;
    std::fs::create_dir_all(dir)?;
    reject_if_symlink(dir)
}

/// Reads an optional regular file up to `max_bytes`, returning `Ok(None)` when absent.
pub fn read_bounded_optional(
    path: &Path,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, ProfileError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => read_bounded_from_meta(path, &meta, max_bytes).map(Some),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(ProfileError::Io(err)),
    }
}

/// Reads an existing regular file up to `max_bytes`.
pub fn read_bounded_required(path: &Path, max_bytes: usize) -> Result<Vec<u8>, ProfileError> {
    let meta = std::fs::symlink_metadata(path)?;
    read_bounded_from_meta(path, &meta, max_bytes)
}

fn read_bounded_from_meta(
    path: &Path,
    meta: &std::fs::Metadata,
    max_bytes: usize,
) -> Result<Vec<u8>, ProfileError> {
    if meta.file_type().is_symlink() {
        return Err(ProfileError::UnsafePath {
            path: path.to_path_buf(),
            reason: "symbolic links are not permitted".to_owned(),
        });
    }
    if !meta.is_file() {
        return Err(ProfileError::InvalidData(format!(
            "`{}` is not a regular file",
            path.display()
        )));
    }
    if meta.len() > max_bytes as u64 {
        return Err(ProfileError::InvalidData(format!(
            "`{}` exceeds byte cap ({max_bytes})",
            path.display()
        )));
    }
    let file = File::open(path)?;
    let mut buf = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0).min(max_bytes));
    let cap = u64::try_from(max_bytes.saturating_add(1)).unwrap_or(u64::MAX);
    file.take(cap).read_to_end(&mut buf)?;
    if buf.len() > max_bytes {
        return Err(ProfileError::InvalidData(format!(
            "`{}` exceeds byte cap ({max_bytes})",
            path.display()
        )));
    }
    Ok(buf)
}

/// Atomically writes `bytes` to `path` via a sibling temporary file and `sync_all`.
pub fn write_atomic_via_sibling_temp(path: &Path, bytes: &[u8]) -> Result<(), ProfileError> {
    reject_if_symlink(path)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        ensure_dir_no_symlink(parent)?;
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("profile");
    let tmp_path = loop {
        let seq = ATOMIC_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate =
            path.with_file_name(format!(".{file_name}.{}.{}.tmp", std::process::id(), seq));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut file) => {
                if let Err(err) = write_and_sync(&mut file, bytes) {
                    drop(file);
                    let _ = std::fs::remove_file(&candidate);
                    return Err(err);
                }
                break candidate;
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(ProfileError::Io(err)),
        }
    };
    if let Err(err) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(ProfileError::Io(err));
    }
    Ok(())
}

fn write_and_sync(file: &mut File, bytes: &[u8]) -> Result<(), ProfileError> {
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests;
