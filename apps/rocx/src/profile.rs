//! Per-user profile layout, `Normal.dotx` seeding, settings JSON, custom dictionary, and `.dotx` open rules.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_commands::{
    ChromeMode, CustomKeymap, DEFAULT_QAT_SLOTS, EditorSession, PathSandbox, SessionConfig,
    sanitize_qat_slots,
};
use rocx_contracts::{
    AuthorIdentity, ComplianceConfig, CompliancePackInfo, DictionaryPackInfo, DictionaryPackSource,
    DocumentViewMode, GridConfig, LanguageToolConfig, MAX_DISABLED_COMPLIANCE_RULES,
    PageSpreadMode, PaneDockSide, ProofRuleConfig, ResourceLimits, UiScale, UiThemePreference,
};
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_i18n::Locale;
use rocx_io::{FormatId, FormatRegistry, ImportOptions, TemplateOpenMode};
use rocx_proof::{
    CustomDictionary, HunspellDictionary, LanguageTag, MAX_COMPLIANCE_PACK_BYTES,
    MAX_DICTIONARY_BYTES, MAX_INSTALLED_DICTIONARIES, MAX_THESAURUS_BYTES, ProofError,
    ThesaurusIndex, validate_languagetool_endpoint,
};
use rocx_sandbox::SandboxedDocumentLoader;
use rocx_store::{
    PackageKind, TemplateUpdateOutcome, TemplatesConfig, apply_attached_template_on_open,
    build_gallery_template_dotx_bytes, collect_document_font_families,
    embedded_default_normal_dotx_for_lang, gallery_templates_for_lang,
    load_or_default_normal_template_for_lang, new_document_from_template,
};
use rocx_versioning::{VersionStore, VersionStoreConfig};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::cli::CliArgs;
use crate::feature_groups::FeatureVisibility;
use crate::limits::{
    MAX_CUSTOM_DICT_BYTES, MAX_CUSTOM_DICT_WORDS, MAX_FIND_REPLACE_HISTORY,
    MAX_FIND_REPLACE_HISTORY_ENTRY_BYTES, MAX_RECENT_FILES, MAX_RECENT_SHAPES, MAX_RECENT_SYMBOLS,
    MAX_SETTINGS_JSON_BYTES,
};
use crate::measurement::MeasurementSystem;
use crate::pack_download::DownloadedDictionaryEntry;
use crate::state::ActivePanel;
use crate::ui::side_panes::{DEFAULT_PANE_WIDTH_PX, DetachedWindowBounds, clamp_stored_pane_width};
use crate::ui::toolbar_layout::{ToolbarLayouts, sanitize_toolbar_layouts};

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
    pub(crate) fn ensure_recent_thumbnails_dir(&self) -> Result<PathBuf, ProfileError> {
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

    /// Creates profile directories, seeds `Normal.dotx` if absent, and loads or creates `settings.json`.
    pub fn ensure_initialized(&self) -> Result<DesktopSettings, ProfileError> {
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

        let settings_path = self.settings_path();
        reject_if_symlink(&settings_path)?;
        match std::fs::symlink_metadata(&settings_path) {
            Ok(_) => DesktopSettings::load(&settings_path),
            Err(err) if err.kind() == ErrorKind::NotFound => {
                let defaults = DesktopSettings {
                    locale: detect_system_locale(),
                    feature_visibility: FeatureVisibility::new_first_run(),
                    ..Default::default()
                };
                defaults.save(&settings_path)?;
                Ok(defaults)
            }
            Err(err) => Err(ProfileError::Io(err)),
        }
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

/// Resolves the startup template language folder tag from CLI locale, settings locale, and OS locale.
#[must_use]
pub(crate) fn resolve_startup_template_lang_tag(
    cli_locale: Option<Locale>,
    settings_locale: Locale,
    measurement_system: Option<MeasurementSystem>,
) -> &'static str {
    resolve_startup_template_lang_tag_with_os(
        cli_locale,
        settings_locale,
        measurement_system,
        sys_locale::get_locale,
    )
}

#[must_use]
pub(crate) fn resolve_startup_template_lang_tag_with_os<F>(
    cli_locale: Option<Locale>,
    settings_locale: Locale,
    measurement_system: Option<MeasurementSystem>,
    get_os_locale: F,
) -> &'static str
where
    F: FnOnce() -> Option<String>,
{
    let effective = cli_locale.unwrap_or(settings_locale);
    if effective != Locale::En {
        return effective.bcp47_tag();
    }
    if cli_locale.is_none()
        && measurement_system != Some(MeasurementSystem::Imperial)
        && let Some(os_tag) = get_os_locale()
        && resolve_template_language_folder_exact(&os_tag) == Some("en-GB")
    {
        return "en-GB";
    }
    "en"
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

/// Returns the default 5 core Quick Access Toolbar slot identifiers.
#[must_use]
pub fn default_qat_slots() -> Vec<String> {
    DEFAULT_QAT_SLOTS.iter().map(|s| (*s).to_owned()).collect()
}

const fn default_pane_width_px() -> f32 {
    DEFAULT_PANE_WIDTH_PX
}

const fn default_detached_previous_dock() -> PaneDockSide {
    PaneDockSide::Right
}

/// Default paste fidelity applied by standard `Paste` (`Ctrl+V`, toolbar, context menu, IME paste).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum DefaultPasteMode {
    #[default]
    KeepSourceFormatting = 0,
    MergeFormatting = 1,
    KeepTextOnly = 2,
}

impl DefaultPasteMode {
    /// Returns the wire `mode` string expected by `edit.paste`.
    #[must_use]
    pub const fn as_command_mode(self) -> &'static str {
        match self {
            Self::KeepSourceFormatting => "keepSourceFormatting",
            Self::MergeFormatting => "mergeFormatting",
            Self::KeepTextOnly => "keepTextOnly",
        }
    }

    /// Converts to [`rocx_commands::PasteMode`] for OS clipboard backend preparation.
    #[must_use]
    pub const fn to_paste_mode(self) -> rocx_commands::PasteMode {
        match self {
            Self::KeepSourceFormatting => rocx_commands::PasteMode::KeepSourceFormatting,
            Self::MergeFormatting => rocx_commands::PasteMode::MergeFormatting,
            Self::KeepTextOnly => rocx_commands::PasteMode::KeepTextOnly,
        }
    }
}

/// Auto-save interval preference for bound native `.docx` documents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AutoSaveInterval {
    #[default]
    Off,
    Seconds10,
    Seconds30,
    Minutes1,
    Minutes5,
    Minutes10,
}

impl AutoSaveInterval {
    /// All selectable auto-save intervals in display order.
    pub const ALL: [Self; 6] = [
        Self::Off,
        Self::Seconds10,
        Self::Seconds30,
        Self::Minutes1,
        Self::Minutes5,
        Self::Minutes10,
    ];

    /// Timer duration for this interval, or `None` when disabled.
    #[must_use]
    pub const fn duration(self) -> Option<std::time::Duration> {
        match self {
            Self::Off => None,
            Self::Seconds10 => Some(std::time::Duration::from_secs(10)),
            Self::Seconds30 => Some(std::time::Duration::from_secs(30)),
            Self::Minutes1 => Some(std::time::Duration::from_secs(60)),
            Self::Minutes5 => Some(std::time::Duration::from_secs(300)),
            Self::Minutes10 => Some(std::time::Duration::from_secs(600)),
        }
    }

    /// Localization key for this auto-save option.
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Off => "dialogs.settings.autoSaveOff",
            Self::Seconds10 => "dialogs.settings.autoSave10s",
            Self::Seconds30 => "dialogs.settings.autoSave30s",
            Self::Minutes1 => "dialogs.settings.autoSave1m",
            Self::Minutes5 => "dialogs.settings.autoSave5m",
            Self::Minutes10 => "dialogs.settings.autoSave10m",
        }
    }
}

/// Persisted top-left position and monitor UUID for a floating native dialog window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DialogWindowPlacement {
    pub display_uuid: Option<String>,
    pub x_px: f32,
    pub y_px: f32,
}

impl Default for DialogWindowPlacement {
    fn default() -> Self {
        Self {
            display_uuid: None,
            x_px: 0.0,
            y_px: 0.0,
        }
    }
}

/// Logical work-area bounds of an attached display monitor.
#[derive(Debug, Clone, PartialEq)]
pub struct DisplayWorkArea {
    pub uuid: Option<String>,
    pub visible_x: f32,
    pub visible_y: f32,
    pub visible_w: f32,
    pub visible_h: f32,
}

/// Logical screen rectangle (`x`, `y`, `width`, `height`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl RectF {
    fn area_overlap(self, other: Self) -> f32 {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = (self.x + self.width).min(other.x + other.width);
        let y1 = (self.y + self.height).min(other.y + other.height);
        (x1 - x0).max(0.0) * (y1 - y0).max(0.0)
    }
}

fn clamp_dialog_to_work_area(
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    area: &DisplayWorkArea,
) -> RectF {
    let clamped_w = width.min(area.visible_w.max(240.0)).max(240.0);
    let clamped_h = height.min(area.visible_h.max(160.0)).max(160.0);
    let max_x = (area.visible_x + area.visible_w - clamped_w).max(area.visible_x);
    let max_y = (area.visible_y + area.visible_h - clamped_h).max(area.visible_y);
    RectF {
        x: x.clamp(area.visible_x, max_x),
        y: y.clamp(area.visible_y, max_y),
        width: clamped_w,
        height: clamped_h,
    }
}

/// Resolves native dialog window bounds from saved multi-monitor placement, attached displays,
/// and parent workspace bounds, returning `(bounds, matched_display_index)`.
#[must_use]
pub fn resolve_dialog_window_bounds(
    saved: Option<&DialogWindowPlacement>,
    displays: &[DisplayWorkArea],
    parent_bounds: Option<RectF>,
    dialog_size: (f32, f32),
) -> (RectF, Option<usize>) {
    let width = dialog_size.0.max(240.0);
    let height = dialog_size.1.max(160.0);

    if displays.is_empty() {
        let fallback = match parent_bounds {
            Some(p) => RectF {
                x: p.x + (p.width - width) * 0.5,
                y: p.y + (p.height - height) * 0.5,
                width,
                height,
            },
            None => RectF {
                x: 100.0,
                y: 100.0,
                width,
                height,
            },
        };
        return (fallback, None);
    }

    if let Some(placed) = saved
        && placed.x_px.is_finite()
        && placed.y_px.is_finite()
    {
        let matched = placed
            .display_uuid
            .as_deref()
            .and_then(|uuid| {
                displays
                    .iter()
                    .position(|d| d.uuid.as_deref() == Some(uuid))
            })
            .or_else(|| {
                let probe_x = placed.x_px + 24.0;
                let probe_y = placed.y_px + 24.0;
                displays.iter().position(|d| {
                    probe_x >= d.visible_x
                        && probe_x <= d.visible_x + d.visible_w
                        && probe_y >= d.visible_y
                        && probe_y <= d.visible_y + d.visible_h
                })
            });
        if let Some(idx) = matched {
            return (
                clamp_dialog_to_work_area(placed.x_px, placed.y_px, width, height, &displays[idx]),
                Some(idx),
            );
        }
    }

    let parent_idx = parent_bounds
        .and_then(|pb| {
            displays
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| {
                    let area_a = pb.area_overlap(RectF {
                        x: a.visible_x,
                        y: a.visible_y,
                        width: a.visible_w,
                        height: a.visible_h,
                    });
                    let area_b = pb.area_overlap(RectF {
                        x: b.visible_x,
                        y: b.visible_y,
                        width: b.visible_w,
                        height: b.visible_h,
                    });
                    area_a.total_cmp(&area_b)
                })
                .map(|(i, _)| i)
        })
        .unwrap_or(0);
    let target = &displays[parent_idx];
    let (raw_x, raw_y) = match parent_bounds {
        Some(pb) => (
            pb.x + (pb.width - width) * 0.5,
            pb.y + (pb.height - height) * 0.5,
        ),
        None => (
            target.visible_x + (target.visible_w - width) * 0.5,
            target.visible_y + (target.visible_h - height) * 0.5,
        ),
    };
    (
        clamp_dialog_to_work_area(raw_x, raw_y, width, height, target),
        Some(parent_idx),
    )
}

/// Detects the application UI [`Locale`] from the OS locale or POSIX locale environment variables.
#[must_use]
pub fn detect_system_locale() -> Locale {
    detect_system_locale_with(sys_locale::get_locale, |key| std::env::var(key).ok())
}

/// Testable OS locale detection helper consulting `get_os_locale` then POSIX env vars,
/// falling back to [`Locale::En`].
#[must_use]
pub fn detect_system_locale_with<F, G>(get_os_locale: F, mut read_env: G) -> Locale
where
    F: FnOnce() -> Option<String>,
    G: FnMut(&str) -> Option<String>,
{
    if let Some(tag) = get_os_locale() {
        let trimmed = tag.trim();
        if !trimmed.is_empty() {
            return Locale::from_bcp47(trimmed);
        }
    }
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Some(tag) = read_env(key) {
            let trimmed = tag.trim();
            if !trimmed.is_empty() {
                return Locale::from_bcp47(trimmed);
            }
        }
    }
    Locale::En
}

/// Persisted desktop application preferences stored in `<profile>/settings.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DesktopSettings {
    pub chrome_mode: ChromeMode,
    pub locale: Locale,
    pub view_mode: DocumentViewMode,
    pub page_spread_mode: PageSpreadMode,
    pub hide_whitespace: bool,
    pub ui_theme_preference: UiThemePreference,
    pub dark_canvas: bool,
    pub show_gridlines: bool,
    pub snap_to_grid: bool,
    pub show_baseline_grid: bool,
    pub show_boundaries: bool,
    pub grid_config: GridConfig,
    pub ui_scale: UiScale,
    pub show_style_spotlight: bool,
    pub ribbon_collapsed: bool,
    #[serde(default = "default_qat_slots")]
    pub qat_slots: Vec<String>,
    pub show_start_screen: bool,
    pub show_ruler: bool,
    pub show_paragraph_marks: bool,
    pub show_navigation_pane: bool,
    pub show_styles_pane: bool,
    pub show_style_inspector: bool,
    pub left_panel: ActivePanel,
    pub right_panel: ActivePanel,
    #[serde(default = "default_pane_width_px")]
    pub left_panel_width_px: f32,
    #[serde(default = "default_pane_width_px")]
    pub right_panel_width_px: f32,
    pub detached_panel: ActivePanel,
    #[serde(default = "default_detached_previous_dock")]
    pub detached_previous_dock: PaneDockSide,
    pub detached_bounds: Option<DetachedWindowBounds>,
    pub show_classic_standard_toolbar: bool,
    pub show_classic_formatting_toolbar: bool,
    pub show_classic_reviewing_toolbar: bool,
    pub reviewer_author: Option<String>,
    pub recent_files: Vec<PathBuf>,
    pub pinned_recent_files: Vec<PathBuf>,
    #[serde(default)]
    pub recent_symbols: Vec<String>,
    #[serde(default)]
    pub recent_shapes: Vec<String>,
    #[serde(default)]
    pub measurement_system: Option<MeasurementSystem>,
    #[serde(default)]
    pub custom_shortcuts: CustomKeymap,
    #[serde(default)]
    pub proofing_rules: ProofRuleConfig,
    #[serde(default)]
    pub compliance: ComplianceConfig,
    #[serde(default)]
    pub languagetool: LanguageToolConfig,
    #[serde(default)]
    pub toolbar_layouts: ToolbarLayouts,
    #[serde(default)]
    pub default_paste_mode: DefaultPasteMode,
    #[serde(default)]
    pub last_paste_special_mode: Option<DefaultPasteMode>,
    #[serde(default)]
    pub has_custom_default_paste_mode: bool,
    #[serde(default)]
    pub auto_save_interval: AutoSaveInterval,
    #[serde(default)]
    pub dialog_positions: BTreeMap<String, DialogWindowPlacement>,
    #[serde(default)]
    pub recent_find_queries: Vec<String>,
    #[serde(default)]
    pub recent_replace_values: Vec<String>,
    #[serde(default)]
    pub feature_visibility: FeatureVisibility,
    #[serde(default)]
    pub suppress_master_doc_conversion_prompt: bool,
}

impl Default for DesktopSettings {
    fn default() -> Self {
        Self {
            chrome_mode: ChromeMode::ModernRibbon,
            locale: Locale::En,
            view_mode: DocumentViewMode::PrintLayout,
            page_spread_mode: PageSpreadMode::SinglePage,
            hide_whitespace: false,
            ui_theme_preference: UiThemePreference::System,
            dark_canvas: false,
            show_gridlines: false,
            snap_to_grid: false,
            show_baseline_grid: false,
            show_boundaries: false,
            grid_config: GridConfig::default(),
            ui_scale: UiScale::default(),
            show_style_spotlight: false,
            ribbon_collapsed: false,
            qat_slots: default_qat_slots(),
            show_start_screen: true,
            show_ruler: true,
            show_paragraph_marks: false,
            show_navigation_pane: false,
            show_styles_pane: false,
            show_style_inspector: false,
            left_panel: ActivePanel::None,
            right_panel: ActivePanel::None,
            left_panel_width_px: DEFAULT_PANE_WIDTH_PX,
            right_panel_width_px: DEFAULT_PANE_WIDTH_PX,
            detached_panel: ActivePanel::None,
            detached_previous_dock: PaneDockSide::Right,
            detached_bounds: None,
            show_classic_standard_toolbar: true,
            show_classic_formatting_toolbar: true,
            show_classic_reviewing_toolbar: false,
            reviewer_author: None,
            recent_files: Vec::new(),
            pinned_recent_files: Vec::new(),
            recent_symbols: Vec::new(),
            recent_shapes: Vec::new(),
            measurement_system: None,
            custom_shortcuts: CustomKeymap::default(),
            proofing_rules: ProofRuleConfig::default(),
            compliance: ComplianceConfig::default(),
            languagetool: LanguageToolConfig::default(),
            toolbar_layouts: ToolbarLayouts::new(),
            default_paste_mode: DefaultPasteMode::default(),
            last_paste_special_mode: None,
            has_custom_default_paste_mode: false,
            auto_save_interval: AutoSaveInterval::default(),
            dialog_positions: BTreeMap::new(),
            recent_find_queries: Vec::new(),
            recent_replace_values: Vec::new(),
            feature_visibility: FeatureVisibility::default(),
            suppress_master_doc_conversion_prompt: false,
        }
    }
}

/// Returns `true` when `ch` is a valid XML 1.0 character.
#[must_use]
pub const fn is_xml10_char(ch: char) -> bool {
    matches!(
        ch,
        '\u{0009}'
            | '\u{000A}'
            | '\u{000D}'
            | '\u{0020}'..='\u{D7FF}'
            | '\u{E000}'..='\u{FFFD}'
            | '\u{10000}'..='\u{10FFFF}'
    )
}

fn sanitize_rule_id_set(
    raw: &std::collections::BTreeSet<String>,
    cap: usize,
) -> std::collections::BTreeSet<String> {
    let mut clean = std::collections::BTreeSet::new();
    for rule in raw {
        let trimmed = rule.trim();
        if trimmed.is_empty()
            || trimmed.len() > 128
            || trimmed.chars().any(|c| c.is_control() || !is_xml10_char(c))
        {
            continue;
        }
        clean.insert(trimmed.to_owned());
        if clean.len() >= cap {
            break;
        }
    }
    clean
}

/// Validates a single symbol string for persistence (`<= 16` chars, `<= 64` bytes, no control chars, valid XML 1.0).
#[must_use]
pub fn is_valid_recent_symbol(raw: &str) -> bool {
    if raw.trim().is_empty() || raw.len() > 64 {
        return false;
    }
    let mut char_count = 0usize;
    for ch in raw.chars() {
        char_count += 1;
        if char_count > 16 || ch.is_control() || !is_xml10_char(ch) {
            return false;
        }
    }
    true
}

/// Sanitizes and deduplicates a persisted recent-symbol list, capping at [`MAX_RECENT_SYMBOLS`] (`16`).
#[must_use]
pub fn sanitize_recent_symbols(raw: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(raw.len().min(MAX_RECENT_SYMBOLS));
    for item in raw {
        if !is_valid_recent_symbol(item) {
            continue;
        }
        if out.iter().any(|existing| existing == item) {
            continue;
        }
        out.push(item.clone());
        if out.len() >= MAX_RECENT_SYMBOLS {
            break;
        }
    }
    out
}

/// Validates a shape template ID against the built-in catalog.
fn is_valid_recent_shape(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && rocx_contracts::shape_template_catalog()
            .find_by_id(id)
            .is_some()
}

/// Sanitizes and deduplicates a persisted recent-shape template ID list, capping at [`MAX_RECENT_SHAPES`].
#[must_use]
pub fn sanitize_recent_shapes(raw: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(raw.len().min(MAX_RECENT_SHAPES));
    for item in raw {
        if !is_valid_recent_shape(item) || out.iter().any(|existing| existing == item) {
            continue;
        }
        out.push(item.clone());
        if out.len() >= MAX_RECENT_SHAPES {
            break;
        }
    }
    out
}

fn is_valid_find_replace_history_entry(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= MAX_FIND_REPLACE_HISTORY_ENTRY_BYTES
        && raw
            .chars()
            .all(|ch| (!ch.is_control() || ch == '\t') && is_xml10_char(ch))
}

/// Sanitizes and deduplicates a persisted Find/Replace history list, capping at
/// [`MAX_FIND_REPLACE_HISTORY`] (`10`).
#[must_use]
pub fn sanitize_find_replace_history(raw: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(raw.len().min(MAX_FIND_REPLACE_HISTORY));
    for item in raw {
        if !is_valid_find_replace_history_entry(item) || out.iter().any(|existing| existing == item)
        {
            continue;
        }
        out.push(item.clone());
        if out.len() >= MAX_FIND_REPLACE_HISTORY {
            break;
        }
    }
    out
}

impl DesktopSettings {
    /// Sanitizes pane dock assignments, widths, and floating bounds loaded from or saved to disk.
    pub fn sanitize_pane_fields(&mut self) {
        if matches!(
            self.left_panel,
            ActivePanel::ImageSettings | ActivePanel::TableSettings
        ) {
            self.left_panel = ActivePanel::None;
        }
        if matches!(
            self.right_panel,
            ActivePanel::ImageSettings | ActivePanel::TableSettings
        ) {
            self.right_panel = ActivePanel::None;
        }
        if matches!(
            self.detached_panel,
            ActivePanel::ImageSettings | ActivePanel::TableSettings
        ) {
            self.detached_panel = ActivePanel::None;
        }
        if self.left_panel != ActivePanel::None && self.right_panel == self.left_panel {
            self.right_panel = ActivePanel::None;
        }
        if self.detached_panel != ActivePanel::None
            && (self.detached_panel == self.left_panel || self.detached_panel == self.right_panel)
        {
            self.detached_panel = ActivePanel::None;
        }
        self.left_panel_width_px = clamp_stored_pane_width(self.left_panel_width_px);
        self.right_panel_width_px = clamp_stored_pane_width(self.right_panel_width_px);
        self.detached_bounds = self.detached_bounds.map(DetachedWindowBounds::sanitized);
        self.dialog_positions.retain(|key, pos| {
            !key.trim().is_empty()
                && key.len() <= 64
                && pos.x_px.is_finite()
                && pos.y_px.is_finite()
        });
    }

    /// Sanitizes `proofing_rules`, `compliance`, and `languagetool` configuration loaded from or saved to disk.
    pub fn sanitize_proofing_settings(&mut self) {
        self.proofing_rules.disabled_rules =
            sanitize_rule_id_set(&self.proofing_rules.disabled_rules, 256);
        self.compliance.disabled_rules = sanitize_rule_id_set(
            &self.compliance.disabled_rules,
            MAX_DISABLED_COMPLIANCE_RULES,
        );

        self.languagetool.timeout_ms = self.languagetool.timeout_ms.clamp(
            LanguageToolConfig::MIN_TIMEOUT_MS,
            LanguageToolConfig::MAX_TIMEOUT_MS,
        );
        self.languagetool.endpoint = self.languagetool.endpoint.trim().to_owned();
        if self.languagetool.validate().is_err() {
            self.languagetool.endpoint = LanguageToolConfig::DEFAULT_ENDPOINT.to_owned();
            self.languagetool.allow_remote = false;
            self.languagetool.enabled = false;
        } else if self.languagetool.enabled
            && validate_languagetool_endpoint(&self.languagetool).is_err()
        {
            self.languagetool.enabled = false;
        }
    }

    /// Loads bounded `settings.json` from `path`, returning `Default` when missing.
    pub fn load(path: &Path) -> Result<Self, ProfileError> {
        reject_if_symlink(path)?;
        match read_bounded_optional(path, MAX_SETTINGS_JSON_BYTES)? {
            None => Ok(Self::default()),
            Some(bytes) => {
                let mut parsed: Self = serde_json::from_slice(&bytes).map_err(|e| {
                    ProfileError::InvalidData(format!("settings.json invalid: {e}"))
                })?;
                parsed.recent_files.truncate(MAX_RECENT_FILES);
                parsed.pinned_recent_files.truncate(MAX_RECENT_FILES);
                parsed.recent_symbols = sanitize_recent_symbols(&parsed.recent_symbols);
                parsed.recent_shapes = sanitize_recent_shapes(&parsed.recent_shapes);
                parsed.recent_find_queries =
                    sanitize_find_replace_history(&parsed.recent_find_queries);
                parsed.recent_replace_values =
                    sanitize_find_replace_history(&parsed.recent_replace_values);
                parsed.grid_config = parsed.grid_config.sanitized();
                parsed.ui_scale = parsed.ui_scale.sanitized();
                parsed.qat_slots = sanitize_qat_slots(&parsed.qat_slots);
                parsed.custom_shortcuts = parsed.custom_shortcuts.sanitized();
                parsed.toolbar_layouts = sanitize_toolbar_layouts(&parsed.toolbar_layouts);
                parsed.sanitize_pane_fields();
                parsed.sanitize_proofing_settings();
                Ok(parsed)
            }
        }
    }

    /// Persists `settings.json` atomically while enforcing `MAX_SETTINGS_JSON_BYTES`.
    pub fn save(&self, path: &Path) -> Result<(), ProfileError> {
        reject_if_symlink(path)?;
        let mut sanitized = self.clone();
        sanitized.recent_files.truncate(MAX_RECENT_FILES);
        sanitized.pinned_recent_files.truncate(MAX_RECENT_FILES);
        sanitized.recent_symbols = sanitize_recent_symbols(&sanitized.recent_symbols);
        sanitized.recent_shapes = sanitize_recent_shapes(&sanitized.recent_shapes);
        sanitized.recent_find_queries =
            sanitize_find_replace_history(&sanitized.recent_find_queries);
        sanitized.recent_replace_values =
            sanitize_find_replace_history(&sanitized.recent_replace_values);
        sanitized.qat_slots = sanitize_qat_slots(&sanitized.qat_slots);
        sanitized.custom_shortcuts = sanitized.custom_shortcuts.sanitized();
        sanitized.toolbar_layouts = sanitize_toolbar_layouts(&sanitized.toolbar_layouts);
        sanitized.sanitize_pane_fields();
        sanitized.sanitize_proofing_settings();
        let bytes = serde_json::to_vec_pretty(&sanitized)
            .map_err(|e| ProfileError::InvalidData(format!("settings.json encode failed: {e}")))?;
        if bytes.len() > MAX_SETTINGS_JSON_BYTES {
            return Err(ProfileError::InvalidData(format!(
                "settings.json size {} exceeds cap {MAX_SETTINGS_JSON_BYTES}",
                bytes.len()
            )));
        }
        write_atomic_via_sibling_temp(path, &bytes)
    }

    /// Prepends `path` to `recent_files`, deduplicating and capping at `MAX_RECENT_FILES`.
    pub fn record_recent_file(&mut self, path: PathBuf) {
        self.recent_files.retain(|existing| existing != &path);
        self.recent_files.insert(0, path);
        self.recent_files.truncate(MAX_RECENT_FILES);
    }

    /// Returns `true` when `path` is pinned in the Start Screen recent list.
    #[must_use]
    pub fn is_recent_pinned(&self, path: &Path) -> bool {
        self.pinned_recent_files
            .iter()
            .any(|existing| existing == path)
    }

    /// Toggles pin state for `path`, capping `pinned_recent_files` at `MAX_RECENT_FILES`.
    pub fn toggle_pin_recent_file(&mut self, path: &Path) -> bool {
        if self.is_recent_pinned(path) {
            self.pinned_recent_files.retain(|existing| existing != path);
            false
        } else {
            self.pinned_recent_files.insert(0, path.to_path_buf());
            self.pinned_recent_files.truncate(MAX_RECENT_FILES);
            true
        }
    }

    /// Removes `path` from both `recent_files` and `pinned_recent_files`.
    pub fn remove_recent_file(&mut self, path: &Path) {
        self.recent_files.retain(|existing| existing != path);
        self.pinned_recent_files.retain(|existing| existing != path);
    }

    /// Prepends `symbol` to `recent_symbols` when valid, deduplicating and capping at [`MAX_RECENT_SYMBOLS`].
    pub fn record_recent_symbol(&mut self, symbol: &str) -> bool {
        if !is_valid_recent_symbol(symbol) {
            return false;
        }
        self.recent_symbols.retain(|existing| existing != symbol);
        self.recent_symbols.insert(0, symbol.to_owned());
        self.recent_symbols = sanitize_recent_symbols(&self.recent_symbols);
        true
    }

    /// Prepends `template_id` to `recent_shapes` when valid, deduplicating and capping at [`MAX_RECENT_SHAPES`].
    pub fn record_recent_shape(&mut self, template_id: &str) -> bool {
        if !is_valid_recent_shape(template_id) {
            return false;
        }
        self.recent_shapes
            .retain(|existing| existing != template_id);
        self.recent_shapes.insert(0, template_id.to_owned());
        self.recent_shapes = sanitize_recent_shapes(&self.recent_shapes);
        true
    }

    /// Prepends `query` to `recent_find_queries` when valid, deduplicating and capping at
    /// [`MAX_FIND_REPLACE_HISTORY`].
    pub fn record_recent_find_query(&mut self, query: &str) -> bool {
        if !is_valid_find_replace_history_entry(query) {
            return false;
        }
        self.recent_find_queries
            .retain(|existing| existing != query);
        self.recent_find_queries.insert(0, query.to_owned());
        self.recent_find_queries = sanitize_find_replace_history(&self.recent_find_queries);
        true
    }

    /// Prepends `value` to `recent_replace_values` when valid, deduplicating and capping at
    /// [`MAX_FIND_REPLACE_HISTORY`].
    pub fn record_recent_replace_value(&mut self, value: &str) -> bool {
        if !is_valid_find_replace_history_entry(value) {
            return false;
        }
        self.recent_replace_values
            .retain(|existing| existing != value);
        self.recent_replace_values.insert(0, value.to_owned());
        self.recent_replace_values = sanitize_find_replace_history(&self.recent_replace_values);
        true
    }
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

/// Adds `word` to `session`'s active custom dictionary and persists it to `profile`'s dictionary file.
pub fn add_and_save_custom_word(
    profile: &ProfilePaths,
    word: &str,
    session: &mut EditorSession,
) -> Result<String, ProfileError> {
    let normalized = CustomDictionary::normalize_word(word);
    if normalized.is_empty() {
        return Err(ProfileError::InvalidData(
            "custom dictionary word must not be empty".to_owned(),
        ));
    }
    let dict_path = profile.custom_dictionary_path();
    let resolved_path = if session.sandbox().is_confined() {
        session
            .sandbox()
            .resolve_write_path(&dict_path)
            .map_err(|err| ProfileError::UnsafePath {
                path: dict_path,
                reason: err.to_string(),
            })?
    } else {
        dict_path
    };
    let _ = append_custom_word(&resolved_path, &normalized)?;
    let _ = session.proof_mut().add_custom_word(&normalized);
    Ok(normalized)
}

/// Removes `word` from `session`'s active custom dictionary and persists the change to `profile`.
pub fn remove_and_save_custom_word(
    profile: &ProfilePaths,
    word: &str,
    session: &mut EditorSession,
) -> Result<bool, ProfileError> {
    let normalized = CustomDictionary::normalize_word(word);
    if normalized.is_empty() {
        return Err(ProfileError::InvalidData(
            "custom dictionary word must not be empty".to_owned(),
        ));
    }
    let dict_path = profile.custom_dictionary_path();
    let resolved_path = if session.sandbox().is_confined() {
        session
            .sandbox()
            .resolve_write_path(&dict_path)
            .map_err(|err| ProfileError::UnsafePath {
                path: dict_path,
                reason: err.to_string(),
            })?
    } else {
        dict_path
    };
    let mut dict = load_custom_dictionary(&resolved_path)?;
    let removed_disk = dict.remove(&normalized);
    if removed_disk {
        save_custom_dictionary(&resolved_path, &dict)?;
    }
    let removed_mem = session.proof_mut().remove_custom_word(&normalized);
    Ok(removed_disk || removed_mem)
}

struct FileBackup {
    path: PathBuf,
    prev_bytes: Option<Vec<u8>>,
}

impl FileBackup {
    fn capture(path: &Path, max_bytes: usize) -> Result<Self, ProfileError> {
        reject_if_symlink(path)?;
        let prev_bytes = read_bounded_optional(path, max_bytes)?;
        Ok(Self {
            path: path.to_path_buf(),
            prev_bytes,
        })
    }

    fn rollback(&self) {
        match &self.prev_bytes {
            Some(bytes) => {
                let _ = write_atomic_via_sibling_temp(&self.path, bytes);
            }
            None => {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
}

/// Installs a user Hunspell `.aff`/`.dic` dictionary pair from files into `session` and persists it into `<profile>/dictionaries/`.
pub fn install_and_persist_user_dictionary(
    profile: &ProfilePaths,
    language: &LanguageTag,
    aff_path: &Path,
    dic_path: &Path,
    session: &mut EditorSession,
) -> Result<DictionaryPackInfo, ProfileError> {
    let read_aff = resolve_sandboxed_read_path(session.sandbox(), aff_path)?;
    let read_dic = resolve_sandboxed_read_path(session.sandbox(), dic_path)?;
    let aff_bytes = read_bounded_required(&read_aff, MAX_DICTIONARY_BYTES)?;
    let dic_bytes = read_bounded_required(&read_dic, MAX_DICTIONARY_BYTES)?;
    let aff = String::from_utf8(aff_bytes).map_err(|_| {
        ProfileError::InvalidData(format!(
            "dictionary file `{}` is not valid UTF-8",
            aff_path.display()
        ))
    })?;
    let dic = String::from_utf8(dic_bytes).map_err(|_| {
        ProfileError::InvalidData(format!(
            "dictionary file `{}` is not valid UTF-8",
            dic_path.display()
        ))
    })?;
    install_and_persist_user_dictionary_bytes(profile, language, &aff, &dic, session)
}

/// Validates, persists, and activates a UTF-8 Hunspell `.aff`/`.dic` pair under `<profile>/dictionaries/`.
pub fn install_and_persist_user_dictionary_bytes(
    profile: &ProfilePaths,
    language: &LanguageTag,
    aff: &str,
    dic: &str,
    session: &mut EditorSession,
) -> Result<DictionaryPackInfo, ProfileError> {
    if aff.len().saturating_add(dic.len()) > MAX_DICTIONARY_BYTES {
        return Err(ProfileError::InvalidData(format!(
            "dictionary exceeds byte cap ({MAX_DICTIONARY_BYTES})"
        )));
    }
    HunspellDictionary::from_aff_dic_bytes(aff, dic)
        .map_err(|e| ProfileError::InvalidData(e.to_string()))?;

    let dict_dir = profile.dictionaries_dir();
    let target_aff = dict_dir.join(format!("{}.aff", language.as_str()));
    let target_dic = dict_dir.join(format!("{}.dic", language.as_str()));
    let write_aff = resolve_sandboxed_write_path(session.sandbox(), &target_aff)?;
    let write_dic = resolve_sandboxed_write_path(session.sandbox(), &target_dic)?;
    ensure_dir_no_symlink(&dict_dir)?;
    let aff_backup = FileBackup::capture(&write_aff, MAX_DICTIONARY_BYTES)?;
    let dic_backup = FileBackup::capture(&write_dic, MAX_DICTIONARY_BYTES)?;

    write_atomic_via_sibling_temp(&write_aff, aff.as_bytes())?;
    if let Err(err) = write_atomic_via_sibling_temp(&write_dic, dic.as_bytes()) {
        aff_backup.rollback();
        return Err(err);
    }

    match session
        .proof_mut()
        .install_user_dictionary(language.clone(), aff, dic)
    {
        Ok(info) => Ok(info),
        Err(err) => {
            aff_backup.rollback();
            dic_backup.rollback();
            Err(ProfileError::InvalidData(err.to_string()))
        }
    }
}

/// Atomically validates, persists, and activates a multi-language Hunspell dictionary bundle under `<profile>/dictionaries/`.
pub fn install_and_persist_user_dictionary_bundle(
    profile: &ProfilePaths,
    entries: &[DownloadedDictionaryEntry],
    session: &mut EditorSession,
) -> Result<Vec<DictionaryPackInfo>, ProfileError> {
    if entries.is_empty() {
        return Err(ProfileError::InvalidData(
            "dictionary bundle contains no entries".to_owned(),
        ));
    }

    let mut projected_keys: BTreeSet<String> = session
        .proof()
        .list_dictionary_packs()
        .into_iter()
        .map(|p| p.language)
        .collect();
    let mut seen_bundle_keys = BTreeSet::new();
    for entry in entries {
        let key = entry.language.as_str().to_owned();
        if !seen_bundle_keys.insert(key.clone()) {
            return Err(ProfileError::InvalidData(format!(
                "duplicate language `{key}` in dictionary bundle"
            )));
        }
        if entry.aff.len().saturating_add(entry.dic.len()) > MAX_DICTIONARY_BYTES {
            return Err(ProfileError::InvalidData(format!(
                "dictionary `{key}` exceeds byte cap ({MAX_DICTIONARY_BYTES})"
            )));
        }
        HunspellDictionary::from_aff_dic_bytes(&entry.aff, &entry.dic)
            .map_err(|e| ProfileError::InvalidData(e.to_string()))?;
        projected_keys.insert(key);
    }

    if projected_keys.len() > MAX_INSTALLED_DICTIONARIES {
        return Err(ProfileError::InvalidData(format!(
            "installed dictionary count exceeds MAX_INSTALLED_DICTIONARIES ({MAX_INSTALLED_DICTIONARIES})"
        )));
    }

    let dict_dir = profile.dictionaries_dir();
    ensure_dir_no_symlink(&dict_dir)?;
    let mut backups = Vec::with_capacity(entries.len() * 2);
    for entry in entries {
        let key = entry.language.as_str();
        let write_aff = resolve_sandboxed_write_path(
            session.sandbox(),
            &dict_dir.join(format!("{key}.aff")),
        )?;
        let write_dic = resolve_sandboxed_write_path(
            session.sandbox(),
            &dict_dir.join(format!("{key}.dic")),
        )?;
        backups.push((
            FileBackup::capture(&write_aff, MAX_DICTIONARY_BYTES)?,
            FileBackup::capture(&write_dic, MAX_DICTIONARY_BYTES)?,
        ));
    }

    for (entry, (aff_backup, dic_backup)) in entries.iter().zip(backups.iter()) {
        if let Err(err) = write_atomic_via_sibling_temp(&aff_backup.path, entry.aff.as_bytes())
            .and_then(|()| write_atomic_via_sibling_temp(&dic_backup.path, entry.dic.as_bytes()))
        {
            rollback_dictionary_backups(&backups);
            return Err(err);
        }
    }

    let mut installed = Vec::with_capacity(entries.len());
    for entry in entries {
        match session.proof_mut().install_user_dictionary(
            entry.language.clone(),
            &entry.aff,
            &entry.dic,
        ) {
            Ok(info) => installed.push(info),
            Err(err) => {
                for prev in &installed {
                    let _ = session
                        .proof_mut()
                        .remove_user_dictionary(&LanguageTag::parse(&prev.language));
                }
                rollback_dictionary_backups(&backups);
                return Err(ProfileError::InvalidData(err.to_string()));
            }
        }
    }
    Ok(installed)
}

fn rollback_dictionary_backups(backups: &[(FileBackup, FileBackup)]) {
    for (aff_backup, dic_backup) in backups {
        aff_backup.rollback();
        dic_backup.rollback();
    }
}

/// Removes all user-installed member dictionaries belonging to a downloaded bundle, skipping already-absent members.
pub fn remove_and_delete_user_dictionary_bundle(
    profile: &ProfilePaths,
    languages: &[LanguageTag],
    session: &mut EditorSession,
) -> Result<usize, ProfileError> {
    let user_langs: BTreeSet<String> = session
        .proof()
        .list_dictionary_packs()
        .into_iter()
        .filter(|p| p.source == DictionaryPackSource::User)
        .map(|p| p.language)
        .collect();

    let mut removed = 0usize;
    for language in languages {
        if !user_langs.contains(language.as_str()) {
            continue;
        }
        if remove_and_delete_user_dictionary(profile, language, session)? {
            removed += 1;
        }
    }
    Ok(removed)
}

/// Removes a user-installed dictionary from `session` and deletes its `<profile>/dictionaries/<lang>.{aff,dic}` files if present.
pub fn remove_and_delete_user_dictionary(
    profile: &ProfilePaths,
    language: &LanguageTag,
    session: &mut EditorSession,
) -> Result<bool, ProfileError> {
    let pack = session
        .proof()
        .list_dictionary_packs()
        .into_iter()
        .find(|p| p.language == language.as_str());
    match pack {
        None => return Ok(false),
        Some(info) if info.source == DictionaryPackSource::Bundled => {
            return Err(ProfileError::InvalidData(format!(
                "cannot remove bundled dictionary pack '{}'",
                language.as_str()
            )));
        }
        Some(_) => {}
    }

    let dict_dir = profile.dictionaries_dir();
    reject_if_symlink(&dict_dir)?;
    let cand_aff = dict_dir.join(format!("{}.aff", language.as_str()));
    let cand_dic = dict_dir.join(format!("{}.dic", language.as_str()));
    let resolved_aff = resolve_sandboxed_write_path(session.sandbox(), &cand_aff)?;
    let resolved_dic = resolve_sandboxed_write_path(session.sandbox(), &cand_dic)?;
    let aff_backup = FileBackup::capture(&resolved_aff, MAX_DICTIONARY_BYTES)?;
    let dic_backup = FileBackup::capture(&resolved_dic, MAX_DICTIONARY_BYTES)?;

    if aff_backup.prev_bytes.is_some() {
        std::fs::remove_file(&aff_backup.path)?;
    }
    if dic_backup.prev_bytes.is_some()
        && let Err(err) = std::fs::remove_file(&dic_backup.path)
    {
        aff_backup.rollback();
        return Err(ProfileError::Io(err));
    }

    match session.proof_mut().remove_user_dictionary(language) {
        Ok(removed) => Ok(removed),
        Err(err) => {
            aff_backup.rollback();
            dic_backup.rollback();
            Err(ProfileError::InvalidData(err.to_string()))
        }
    }
}

/// Validates, persists, and activates a normalized MyThes `.dat` thesaurus pack under `<profile>/dictionaries/`.
///
/// Returns the number of distinct headwords indexed on success.
pub fn install_and_persist_user_thesaurus_bytes(
    profile: &ProfilePaths,
    language: &LanguageTag,
    raw_dat: &str,
    session: &mut EditorSession,
) -> Result<usize, ProfileError> {
    if raw_dat.len() > MAX_THESAURUS_BYTES {
        return Err(ProfileError::InvalidData(format!(
            "thesaurus exceeds byte cap ({MAX_THESAURUS_BYTES})"
        )));
    }
    let index = ThesaurusIndex::from_dat_str(raw_dat)
        .map_err(|e| ProfileError::InvalidData(e.to_string()))?;
    let headword_count = index.len();

    let dict_dir = profile.dictionaries_dir();
    let target_dat = dict_dir.join(format!("thesaurus_{}.dat", language.as_str()));
    let write_dat = resolve_sandboxed_write_path(session.sandbox(), &target_dat)?;
    ensure_dir_no_symlink(&dict_dir)?;
    let backup = FileBackup::capture(&write_dat, MAX_THESAURUS_BYTES)?;

    write_atomic_via_sibling_temp(&write_dat, raw_dat.as_bytes())?;
    match session
        .proof_mut()
        .thesaurus_mut()
        .install_user_thesaurus(language.clone(), raw_dat)
    {
        Ok(()) => {
            session.proof_mut().clear_cache();
            Ok(headword_count)
        }
        Err(err) => {
            backup.rollback();
            Err(ProfileError::InvalidData(err.to_string()))
        }
    }
}

/// Removes a user-installed thesaurus from `session` and deletes `<profile>/dictionaries/thesaurus_<lang>.dat`.
pub fn remove_and_delete_user_thesaurus(
    profile: &ProfilePaths,
    language: &LanguageTag,
    session: &mut EditorSession,
) -> Result<bool, ProfileError> {
    let key = language.as_str();
    if !session.proof().thesaurus().is_user_installed(key) {
        if session.proof().thesaurus().get(key).is_some() {
            return Err(ProfileError::InvalidData(format!(
                "cannot remove bundled thesaurus pack '{key}'"
            )));
        }
        return Ok(false);
    }

    let dict_dir = profile.dictionaries_dir();
    reject_if_symlink(&dict_dir)?;
    let cand_dat = dict_dir.join(format!("thesaurus_{key}.dat"));
    let resolved_dat = resolve_sandboxed_write_path(session.sandbox(), &cand_dat)?;
    let backup = FileBackup::capture(&resolved_dat, MAX_THESAURUS_BYTES)?;

    if backup.prev_bytes.is_some() {
        std::fs::remove_file(&backup.path)?;
    }

    match session
        .proof_mut()
        .thesaurus_mut()
        .remove_user_thesaurus(language)
    {
        Ok(removed) => {
            session.proof_mut().clear_cache();
            Ok(removed)
        }
        Err(err) => {
            backup.rollback();
            Err(ProfileError::InvalidData(err.to_string()))
        }
    }
}

/// Installs a user JSON compliance rule package into `session` and persists it into `<profile>/compliance/`.
pub fn install_and_persist_user_compliance_pack(
    profile: &ProfilePaths,
    json_path: &Path,
    session: &mut EditorSession,
) -> Result<CompliancePackInfo, ProfileError> {
    let read_path = resolve_sandboxed_read_path(session.sandbox(), json_path)?;
    let bytes = read_bounded_required(&read_path, MAX_COMPLIANCE_PACK_BYTES)?;
    let raw_json = String::from_utf8(bytes).map_err(|_| {
        ProfileError::InvalidData(format!(
            "compliance pack `{}` is not valid UTF-8",
            json_path.display()
        ))
    })?;
    let parsed = rocx_proof::parse_and_validate_pack(&raw_json)
        .map_err(|e| ProfileError::InvalidData(e.to_string()))?;

    let comp_dir = profile.compliance_dir();
    let target_json = comp_dir.join(format!("{}.json", parsed.0.as_str()));
    let write_json = resolve_sandboxed_write_path(session.sandbox(), &target_json)?;
    ensure_dir_no_symlink(&comp_dir)?;
    let backup = FileBackup::capture(&write_json, MAX_COMPLIANCE_PACK_BYTES)?;
    write_atomic_via_sibling_temp(&write_json, raw_json.as_bytes())?;

    match session
        .proof_mut()
        .install_user_compliance_pack_json(&raw_json)
    {
        Ok(info) => Ok(info),
        Err(err) => {
            backup.rollback();
            Err(ProfileError::InvalidData(err.to_string()))
        }
    }
}

/// Removes a user compliance rule package override from `session` and deletes `<profile>/compliance/<lang>.json` if present.
pub fn remove_and_delete_user_compliance_pack(
    profile: &ProfilePaths,
    language: &LanguageTag,
    session: &mut EditorSession,
) -> Result<bool, ProfileError> {
    let pack = session
        .proof()
        .list_compliance_packs()
        .into_iter()
        .find(|p| p.language == language.as_str());
    match pack {
        None => return Ok(false),
        Some(info) if info.source == DictionaryPackSource::Bundled => {
            return Err(ProfileError::InvalidData(format!(
                "cannot remove bundled compliance package '{}'",
                language.as_str()
            )));
        }
        Some(_) => {}
    }

    let comp_dir = profile.compliance_dir();
    reject_if_symlink(&comp_dir)?;
    let cand_json = comp_dir.join(format!("{}.json", language.as_str()));
    let resolved_json = resolve_sandboxed_write_path(session.sandbox(), &cand_json)?;
    let backup = FileBackup::capture(&resolved_json, MAX_COMPLIANCE_PACK_BYTES)?;
    if backup.prev_bytes.is_some() {
        std::fs::remove_file(&backup.path)?;
    }

    match session.proof_mut().remove_user_compliance_pack(language) {
        Ok(removed) => Ok(removed),
        Err(err) => {
            backup.rollback();
            Err(ProfileError::InvalidData(err.to_string()))
        }
    }
}

fn resolve_sandboxed_read_path(
    sandbox: &PathSandbox,
    path: &Path,
) -> Result<PathBuf, ProfileError> {
    if sandbox.is_confined() {
        sandbox
            .resolve_read_path(path)
            .map_err(|err| ProfileError::UnsafePath {
                path: path.to_path_buf(),
                reason: err.to_string(),
            })
    } else {
        Ok(path.to_path_buf())
    }
}

fn resolve_sandboxed_write_path(
    sandbox: &PathSandbox,
    path: &Path,
) -> Result<PathBuf, ProfileError> {
    if sandbox.is_confined() {
        sandbox
            .resolve_write_path(path)
            .map_err(|err| ProfileError::UnsafePath {
                path: path.to_path_buf(),
                reason: err.to_string(),
            })
    } else {
        Ok(path.to_path_buf())
    }
}

/// Determines how `.dotx` templates and documents are opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenAction {
    /// New blank document from `Templates/Normal.dotx`.
    Blank,
    /// CLI / OS shell open (`.dotx` opens as an untitled `.docx` document).
    CliOpen,
    /// Explicit "New from Template" (`.dotx` spawns an untitled `.docx` document).
    NewFromTemplate,
    /// Explicit `File -> Open` template edit (`.dotx` stays `FormatId::Dotx` bound to path).
    EditTemplate,
}

/// Result of opening the startup [`EditorSession`] for a window.
pub struct StartupLoadResult {
    pub session: EditorSession,
    pub template_update: TemplateUpdateOutcome,
    pub sandbox_active: bool,
}

/// Opens a document or template at `path` honoring `OpenAction` `.dotx` rules and `<w:attachedTemplate>` inspection.
pub fn open_document_session(
    path: &Path,
    action: OpenAction,
    profile: &ProfilePaths,
    config: SessionConfig,
) -> Result<(EditorSession, TemplateUpdateOutcome), ProfileError> {
    let resolved =
        config
            .sandbox
            .resolve_read_path(path)
            .map_err(|e| ProfileError::UnsafePath {
                path: path.to_path_buf(),
                reason: e.to_string(),
            })?;
    let bytes = read_bounded_required(&resolved, config.resource_limits.max_package_bytes)?;
    let registry = config
        .format_registry
        .clone()
        .unwrap_or_else(|| Arc::new(FormatRegistry::with_builtin_codecs()));
    let ext = path.extension().and_then(|s| s.to_str());
    let template_open_mode = match action {
        OpenAction::EditTemplate => TemplateOpenMode::EditTemplate,
        OpenAction::Blank | OpenAction::CliOpen | OpenAction::NewFromTemplate => {
            TemplateOpenMode::OpenAsNewDocument
        }
    };
    let opts = ImportOptions {
        limits: config.resource_limits,
        template_open_mode,
        source_path: Some(path.to_path_buf()),
        ..ImportOptions::default()
    };
    let mut result = registry
        .import_with_auto_detect(&bytes, ext, None, &opts)
        .map_err(|e| ProfileError::Engine(e.to_string()))?;

    let template_update = if result.package.package_kind() == PackageKind::Document {
        let trusted_dir = resolve_confined_templates_dir(profile, &config.sandbox);
        apply_attached_template_on_open(
            &mut result.package,
            trusted_dir.as_deref().unwrap_or_else(|| Path::new("")),
            &config.resource_limits,
            false,
        )
        .map_err(|e| ProfileError::Engine(e.to_string()))?
    } else {
        TemplateUpdateOutcome::NoAttachedTemplate
    };

    if let Some(fonts) = config.font_registry.as_ref()
        && fonts.mode() == DiscoveryMode::BundledAndSystem
    {
        let doc_fonts = collect_document_font_families(&result.package);
        let _ = fonts.prewarm_families(&doc_fonts);
        let _ = fonts.spawn_background_system_registration(Vec::new());
    }

    let session_source_path = if result.format == FormatId::Dotx
        && result.package.package_kind() == PackageKind::Document
    {
        None
    } else {
        Some(path.to_path_buf())
    };
    let mut session = EditorSession::from_import_result_with_bytes(
        result,
        session_source_path,
        Some(bytes),
        config,
    )
    .map_err(|e| ProfileError::Engine(e.to_string()))?;
    sync_profile_custom_dictionary(profile, &mut session)?;
    sync_profile_user_dictionaries(profile, &mut session)?;
    if session.markup_mode() == rocx_contracts::MarkupViewMode::NoMarkup
        && !rocx_store::list_comments(session.package()).is_empty()
    {
        session.set_markup_mode(rocx_contracts::MarkupViewMode::SimpleMarkup);
    }
    Ok((session, template_update))
}

/// Initializes the startup [`EditorSession`] from CLI arguments, profile templates, and automation sandbox roots.
pub fn load_startup_session(
    cli: &CliArgs,
    profile: &ProfilePaths,
    settings: &DesktopSettings,
) -> Result<StartupLoadResult, ProfileError> {
    load_startup_session_with_recovery(cli, profile, settings, None)
}

/// Resolves the local profile [`VersionStore`] when `<profile>/versions` is permitted by `sandbox`
/// and passes symlink/directory safety validation.
#[must_use]
pub fn resolve_version_store(
    profile: &ProfilePaths,
    sandbox: &PathSandbox,
) -> Option<Arc<VersionStore>> {
    if reject_if_symlink(profile.root()).is_err() {
        return None;
    }
    let versions_dir = profile.versions_dir();
    let write_probe = versions_dir.join(".sandbox-probe");
    if sandbox.resolve_write_path(&write_probe).is_err() {
        return None;
    }
    VersionStore::new(VersionStoreConfig::with_versions_root(versions_dir))
        .ok()
        .map(Arc::new)
}

/// Resolves the active reviewer [`AuthorIdentity`] from `settings.reviewer_author`,
/// falling back to the OS username environment variable and finally `"Author"`.
#[must_use]
pub fn resolve_default_author(settings: &DesktopSettings) -> AuthorIdentity {
    resolve_default_author_with_env(settings, |key| std::env::var(key).ok())
}

fn resolve_default_author_with_env<F>(settings: &DesktopSettings, mut read_env: F) -> AuthorIdentity
where
    F: FnMut(&str) -> Option<String>,
{
    if let Some(configured) = settings.reviewer_author.as_deref()
        && let Ok(author) = AuthorIdentity::new(configured, None)
    {
        return author;
    }
    #[cfg(target_os = "windows")]
    const ENV_KEYS: &[&str] = &["USERNAME", "USER", "LOGNAME"];
    #[cfg(not(target_os = "windows"))]
    const ENV_KEYS: &[&str] = &["USER", "LOGNAME", "USERNAME"];
    for key in ENV_KEYS {
        if let Some(candidate) = read_env(key)
            && let Ok(author) = AuthorIdentity::new(candidate, None)
        {
            return author;
        }
    }
    AuthorIdentity {
        name: "Author".to_owned(),
        initials: "A".to_owned(),
    }
}

/// Initializes the startup [`EditorSession`] with an optional [`rocx_recovery::RecoveryHandle`].
pub fn load_startup_session_with_recovery(
    cli: &CliArgs,
    profile: &ProfilePaths,
    settings: &DesktopSettings,
    recovery: Option<rocx_recovery::RecoveryHandle>,
) -> Result<StartupLoadResult, ProfileError> {
    load_startup_session_with_fonts(
        cli,
        profile,
        settings,
        recovery,
        Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)),
    )
}

/// Initializes the startup [`EditorSession`] using a caller-supplied shared [`FontRegistry`].
pub fn load_startup_session_with_fonts(
    cli: &CliArgs,
    profile: &ProfilePaths,
    settings: &DesktopSettings,
    recovery: Option<rocx_recovery::RecoveryHandle>,
    font_registry: Arc<FontRegistry>,
) -> Result<StartupLoadResult, ProfileError> {
    load_startup_session_with_registries(
        cli,
        profile,
        settings,
        recovery,
        font_registry,
        None,
        None,
    )
}

/// Initializes the startup [`EditorSession`] using caller-supplied shared [`FontRegistry`],
/// optional [`FormatRegistry`], and optional [`SandboxedDocumentLoader`].
pub fn load_startup_session_with_registries(
    cli: &CliArgs,
    profile: &ProfilePaths,
    settings: &DesktopSettings,
    recovery: Option<rocx_recovery::RecoveryHandle>,
    font_registry: Arc<FontRegistry>,
    format_registry: Option<Arc<FormatRegistry>>,
    sandbox_loader: Option<Arc<SandboxedDocumentLoader>>,
) -> Result<StartupLoadResult, ProfileError> {
    let (sandbox, sandbox_active) = build_startup_sandbox(cli)?;
    let version_store = resolve_version_store(profile, &sandbox);
    let author = resolve_default_author(settings);
    let discovery_mode = font_registry.mode();
    let config = SessionConfig {
        font_registry: Some(Arc::clone(&font_registry)),
        discovery_mode,
        format_registry,
        sandbox_loader,
        locale: cli.locale.unwrap_or(settings.locale),
        chrome_mode: cli.chrome_mode.unwrap_or(settings.chrome_mode),
        view_mode: settings.view_mode,
        page_spread_mode: settings.page_spread_mode,
        hide_whitespace: settings.hide_whitespace,
        ui_theme_preference: settings.ui_theme_preference,
        dark_canvas: settings.dark_canvas,
        show_gridlines: settings.show_gridlines,
        snap_to_grid: settings.snap_to_grid,
        show_baseline_grid: settings.show_baseline_grid,
        show_boundaries: settings.show_boundaries,
        grid_config: settings.grid_config.sanitized(),
        ui_scale: settings.ui_scale.sanitized(),
        show_style_spotlight: settings.show_style_spotlight,
        ribbon_collapsed: settings.ribbon_collapsed,
        resource_limits: ResourceLimits::DEFAULT,
        recovery,
        sandbox,
        author,
        version_store,
        ..SessionConfig::default()
    };

    if let Some(tpl_path) = &cli.new_from_template {
        let (mut session, template_update) =
            open_document_session(tpl_path, OpenAction::NewFromTemplate, profile, config)?;
        sync_profile_proofing_settings(settings, &mut session);
        return Ok(StartupLoadResult {
            session,
            template_update,
            sandbox_active,
        });
    }

    if let Some(open_path) = &cli.open_path {
        let action = if cli.edit_template {
            OpenAction::EditTemplate
        } else {
            OpenAction::CliOpen
        };
        let (mut session, template_update) =
            open_document_session(open_path, action, profile, config)?;
        sync_profile_proofing_settings(settings, &mut session);
        return Ok(StartupLoadResult {
            session,
            template_update,
            sandbox_active,
        });
    }

    let startup_lang =
        resolve_startup_template_lang_tag(cli.locale, settings.locale, settings.measurement_system);
    let templates_cfg =
        match resolve_confined_templates_dir_for_lang(profile, &config.sandbox, startup_lang) {
            Some(dir) => TemplatesConfig::with_dir(dir),
            None => TemplatesConfig {
                templates_dir: None,
                normal_template_filename: "Normal.dotx".to_owned(),
            },
        };
    let (tpl, _warnings) = load_or_default_normal_template_for_lang(
        &templates_cfg,
        startup_lang,
        &config.resource_limits,
    )
    .map_err(|e| ProfileError::Engine(e.to_string()))?;
    let pkg = new_document_from_template(&tpl, None, true)
        .map_err(|e| ProfileError::Engine(e.to_string()))?;
    if font_registry.mode() == DiscoveryMode::BundledAndSystem {
        let doc_fonts = collect_document_font_families(&pkg);
        let _ = font_registry.prewarm_families(&doc_fonts);
        let _ = font_registry.spawn_background_system_registration(Vec::new());
    }
    let mut session = EditorSession::from_package(pkg, None, config)
        .map_err(|e| ProfileError::Engine(e.to_string()))?;
    sync_profile_custom_dictionary(profile, &mut session)?;
    sync_profile_user_dictionaries(profile, &mut session)?;
    sync_profile_proofing_settings(settings, &mut session);
    if session.markup_mode() == rocx_contracts::MarkupViewMode::NoMarkup
        && !rocx_store::list_comments(session.package()).is_empty()
    {
        session.set_markup_mode(rocx_contracts::MarkupViewMode::SimpleMarkup);
    }
    Ok(StartupLoadResult {
        session,
        template_update: TemplateUpdateOutcome::NoAttachedTemplate,
        sandbox_active,
    })
}

fn resolve_confined_templates_dir_for_lang(
    profile: &ProfilePaths,
    sandbox: &PathSandbox,
    lang_tag: &str,
) -> Option<PathBuf> {
    let locale_dir = profile.locale_templates_dir(lang_tag);
    let locale_normal = locale_dir.join("Normal.dotx");
    if std::fs::symlink_metadata(&locale_normal).is_ok() {
        if !sandbox.is_confined() {
            return Some(locale_dir);
        }
        if let Ok(resolved) = sandbox.resolve_read_dir(&locale_dir) {
            return Some(strip_verbatim_disk_prefix(resolved));
        }
    }
    resolve_confined_templates_dir(profile, sandbox)
}

fn resolve_confined_templates_dir(
    profile: &ProfilePaths,
    sandbox: &PathSandbox,
) -> Option<PathBuf> {
    let dir = profile.templates_dir();
    if !sandbox.is_confined() {
        return Some(dir);
    }
    sandbox
        .resolve_read_dir(&dir)
        .ok()
        .map(strip_verbatim_disk_prefix)
}

fn strip_verbatim_disk_prefix(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if let Some(Component::Prefix(prefix)) = path.components().next()
            && matches!(prefix.kind(), Prefix::VerbatimDisk(_))
            && let Some(s) = path.to_str()
            && s.len() < 248
            && let Some(rest) = s.strip_prefix(r"\\?\")
        {
            return PathBuf::from(rest);
        }
    }
    path
}

fn validate_profile_dir_name(app_dir_name: &str) -> Result<&str, ProfileError> {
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

fn default_profile_root_dir_for_app(app_dir_name: &str) -> Result<PathBuf, ProfileError> {
    default_profile_root_dir_with_env_for_app(app_dir_name, |key| std::env::var_os(key))
}

#[cfg(test)]
fn default_profile_root_dir_with_env<F>(read_env: F) -> Result<PathBuf, ProfileError>
where
    F: FnMut(&str) -> Option<std::ffi::OsString>,
{
    default_profile_root_dir_with_env_for_app("Rocx", read_env)
}

fn default_profile_root_dir_with_env_for_app<F>(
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

pub fn build_startup_sandbox(cli: &CliArgs) -> Result<(PathSandbox, bool), ProfileError> {
    if !cli.automation_confined
        && cli.automation_read_roots.is_empty()
        && cli.automation_write_roots.is_empty()
    {
        return Ok((PathSandbox::unrestricted(), false));
    }
    let sandbox = PathSandbox::confined(
        cli.automation_read_roots.clone(),
        cli.automation_write_roots.clone(),
    );
    Ok((sandbox, true))
}

pub fn sync_profile_custom_dictionary(
    profile: &ProfilePaths,
    session: &mut EditorSession,
) -> Result<(), ProfileError> {
    let dict_path = profile.custom_dictionary_path();
    let resolved = if session.sandbox().is_confined() {
        let Ok(path) = session.sandbox().resolve_read_path(&dict_path) else {
            return Ok(());
        };
        path
    } else {
        dict_path
    };
    let dict = load_custom_dictionary(&resolved)?;
    for word in dict.words() {
        let _ = session.proof_mut().custom_dictionary_mut().add(word);
    }
    Ok(())
}

fn map_proof_pack_error(dir: &Path, err: ProofError) -> ProfileError {
    let msg = err.to_string();
    if msg.contains("symlink") || msg.contains("symbolic link") {
        ProfileError::UnsafePath {
            path: dir.to_path_buf(),
            reason: msg,
        }
    } else {
        ProfileError::InvalidData(msg)
    }
}

/// Auto-loads user `.aff`/`.dic`, `hyph_*.pat`/`.dic`, and `thesaurus_*.dat` packs from `<profile>/dictionaries/`.
pub fn sync_profile_user_dictionaries(
    profile: &ProfilePaths,
    session: &mut EditorSession,
) -> Result<(), ProfileError> {
    let dir = profile.dictionaries_dir();
    reject_if_symlink(&dir)?;
    match std::fs::symlink_metadata(&dir) {
        Ok(_) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(ProfileError::Io(err)),
    }
    let resolved_dir = if session.sandbox().is_confined() {
        let Ok(resolved) = session.sandbox().resolve_read_dir(&dir) else {
            return Ok(());
        };
        strip_verbatim_disk_prefix(resolved)
    } else {
        dir.clone()
    };

    let _ = session
        .proof_mut()
        .load_user_dictionaries_from_dir(&resolved_dir)
        .map_err(|e| map_proof_pack_error(&dir, e))?;
    let loaded_pats = session
        .proof_mut()
        .hyphenators_mut()
        .load_user_patterns_from_dir(&resolved_dir)
        .map_err(|e| map_proof_pack_error(&dir, e))?;
    let loaded_thes = session
        .proof_mut()
        .thesaurus_mut()
        .load_user_thesauri_from_dir(&resolved_dir)
        .map_err(|e| map_proof_pack_error(&dir, e))?;
    if !loaded_pats.is_empty() || !loaded_thes.is_empty() {
        session.proof_mut().clear_cache();
    }
    sync_profile_user_compliance_packs(profile, session)?;
    Ok(())
}

/// Auto-loads user `*.json` compliance rule packages from `<profile>/compliance/`.
pub fn sync_profile_user_compliance_packs(
    profile: &ProfilePaths,
    session: &mut EditorSession,
) -> Result<(), ProfileError> {
    let dir = profile.compliance_dir();
    reject_if_symlink(&dir)?;
    match std::fs::symlink_metadata(&dir) {
        Ok(_) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(ProfileError::Io(err)),
    }
    let resolved_dir = if session.sandbox().is_confined() {
        let Ok(resolved) = session.sandbox().resolve_read_dir(&dir) else {
            return Ok(());
        };
        strip_verbatim_disk_prefix(resolved)
    } else {
        dir.clone()
    };
    let _ = session
        .proof_mut()
        .load_user_compliance_packs_from_dir(&resolved_dir)
        .map_err(|e| map_proof_pack_error(&dir, e))?;
    Ok(())
}

/// Synchronizes persisted grammar/style, compliance, and LanguageTool settings into `session.proof_mut()`.
pub fn sync_profile_proofing_settings(settings: &DesktopSettings, session: &mut EditorSession) {
    let mut clean = settings.clone();
    clean.sanitize_proofing_settings();
    session.proof_mut().set_rule_config(clean.proofing_rules);
    session.proof_mut().set_compliance_config(clean.compliance);
    let _ = session
        .proof_mut()
        .set_languagetool_config(clean.languagetool);
}

fn reject_if_symlink(path: &Path) -> Result<(), ProfileError> {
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

fn ensure_dir_no_symlink(dir: &Path) -> Result<(), ProfileError> {
    reject_if_symlink(dir)?;
    std::fs::create_dir_all(dir)?;
    reject_if_symlink(dir)
}

fn read_bounded_optional(path: &Path, max_bytes: usize) -> Result<Option<Vec<u8>>, ProfileError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => read_bounded_from_meta(path, &meta, max_bytes).map(Some),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(ProfileError::Io(err)),
    }
}

fn read_bounded_required(path: &Path, max_bytes: usize) -> Result<Vec<u8>, ProfileError> {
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

fn write_atomic_via_sibling_temp(path: &Path, bytes: &[u8]) -> Result<(), ProfileError> {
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
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_commands::{ChromeMode, SessionConfig};
    use rocx_contracts::{DocumentViewMode, PageSpreadMode};
    use rocx_i18n::Locale;
    use rocx_io::FormatId;
    use rocx_store::{PackageKind, embedded_default_normal_dotx};

    use super::{
        DesktopSettings, OpenAction, ProfilePaths, append_custom_word, load_custom_dictionary,
        load_startup_session, open_document_session,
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
            super::add_and_save_custom_word(&profile, "confinedword", &mut confined_session);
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
    fn default_profile_root_dir_resolves_rocx_across_platforms() {
        use std::ffi::OsString;

        assert!(super::default_profile_root_dir_with_env(|_| None).is_err());
        assert!(super::default_profile_root_dir_with_env(|_| Some(OsString::new())).is_err());

        let resolved = ProfilePaths::resolve_default().expect("default profile dir");
        assert!(
            resolved.root().ends_with("Rocx"),
            "expected `{}` to end with `Rocx`",
            resolved.root().display()
        );

        #[cfg(target_os = "windows")]
        {
            let from_appdata = super::default_profile_root_dir_with_env(|k| match k {
                "APPDATA" => Some(OsString::from(r"C:\Users\alice\AppData\Roaming")),
                "USERPROFILE" => Some(OsString::from(r"C:\Users\ignored")),
                _ => None,
            })
            .expect("APPDATA resolves");
            assert_eq!(
                from_appdata,
                PathBuf::from(r"C:\Users\alice\AppData\Roaming\Rocx")
            );

            let from_userprofile = super::default_profile_root_dir_with_env(|k| match k {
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
            let mac = super::default_profile_root_dir_with_env(|k| {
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
            let xdg = super::default_profile_root_dir_with_env(|k| match k {
                "XDG_DATA_HOME" => Some(OsString::from("/home/alice/.xdg-data")),
                "HOME" => Some(OsString::from("/home/ignored")),
                _ => None,
            })
            .expect("XDG_DATA_HOME resolves");
            assert_eq!(xdg, PathBuf::from("/home/alice/.xdg-data/Rocx"));

            let home_fallback = super::default_profile_root_dir_with_env(|k| match k {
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

        let custom = ProfilePaths::resolve_default_for_app("RocxPro")
            .expect("custom app profile dir resolves");
        assert!(custom.root().ends_with("RocxPro"));
        let explicit = PathBuf::from("custom-profile-dir");
        assert_eq!(
            ProfilePaths::from_cli_or_default_for_app(Some(&explicit), "RocxPro")
                .expect("explicit overrides app name")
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

        std::fs::write(profile.dictionaries_dir().join("sv-SE.aff"), "SET UTF-8\n")
            .expect("write aff");
        std::fs::write(
            profile.dictionaries_dir().join("sv-SE.dic"),
            "2\nhej\nvärlden\n",
        )
        .expect("write dic");
        std::fs::write(profile.dictionaries_dir().join("hyph_sv-SE.pat"), "1he\n")
            .expect("write pat");
        std::fs::write(
            profile.dictionaries_dir().join("thesaurus_sv-SE.dat"),
            "UTF-8\nglad|1\n(adj)|lycklig|munter\n",
        )
        .expect("write dat");
    }

    fn assert_dictionaries_symlink_rejected(
        temp_root: &std::path::Path,
        reloaded: &DesktopSettings,
    ) {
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
            !session
                .proof()
                .list_dictionary_packs()
                .iter()
                .any(|p| p.language == "sv-SE"),
            "failed disk persist must not leave sv-SE installed in memory"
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
            std::os::unix::fs::symlink(&sym_target, sym_profile.dictionaries_dir())
                .expect("symlink");
        }
        assert!(
            super::remove_and_delete_user_dictionary(&sym_profile, &sv_tag, &mut session).is_err()
        );
        assert!(
            session
                .proof()
                .list_dictionary_packs()
                .iter()
                .any(|p| p.language == "sv-SE"),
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
        assert!(
            !profile
                .dictionaries_dir()
                .join("thesaurus_de.dat")
                .exists()
        );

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
        assert!(profile.dictionaries_dir().join("thesaurus_de.dat").is_file());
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
        assert!(
            !profile
                .dictionaries_dir()
                .join("thesaurus_de.dat")
                .exists()
        );
        assert!(!reloaded.proof().thesaurus().is_user_installed("de"));
        assert!(
            reloaded.proof().thesaurus().get("de").is_some(),
            "bundled de thesaurus must remain active after removing override"
        );
        // Bundled-only removal must be rejected.
        assert!(
            super::remove_and_delete_user_thesaurus(&profile, &de_tag, &mut reloaded).is_err()
        );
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
        let (session, _) =
            super::open_document_session(&doc_path, OpenAction::CliOpen, &profile, cfg)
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
    fn resolve_dialog_window_bounds_handles_multi_monitor_negative_coords_and_disconnected_fallback()
     {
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
            std::os::windows::fs::symlink_dir(&real_target, sym_profile.root().join("cache"))
                .is_ok();
        #[cfg(unix)]
        let linked =
            std::os::unix::fs::symlink(&real_target, sym_profile.root().join("cache")).is_ok();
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
            let (pkg, _) = rocx_store::open_template_for_editing(
                &bytes,
                &rocx_contracts::ResourceLimits::DEFAULT,
            )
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
            super::install_and_persist_user_dictionary_bundle(
                &profile,
                &invalid_entries,
                &mut session
            )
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
}
