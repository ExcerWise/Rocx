//! Per-user profile layout, `Normal.dotx` seeding, settings JSON, custom dictionary, and `.dotx` open rules.

use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use rocx_app_core::profile::{
    ProfileError, ProfilePaths, TEMPLATE_LANGUAGE_SUBFOLDERS, append_custom_word,
    load_custom_dictionary, resolve_template_language_folder_exact, save_custom_dictionary,
    template_language_folder_for_tag,
};
use rocx_app_core::profile::{
    ensure_dir_no_symlink, read_bounded_optional, read_bounded_required, reject_if_symlink,
    write_atomic_via_sibling_temp,
};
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
    collect_document_font_families, load_or_default_normal_template_for_lang,
    new_document_from_template,
};
use rocx_versioning::{VersionStore, VersionStoreConfig};
use serde::{Deserialize, Serialize};

use crate::cli::CliArgs;
use crate::feature_groups::FeatureVisibility;
use crate::limits::{
    MAX_DOCUMENT_LIBRARY_FOLDERS, MAX_DOCUMENT_LIBRARY_HIDDEN_DOCS,
    MAX_DOCUMENT_LIBRARY_SHOW_HIDDEN_SECTIONS, MAX_FIND_REPLACE_HISTORY,
    MAX_FIND_REPLACE_HISTORY_ENTRY_BYTES, MAX_RECENT_FILES, MAX_RECENT_SHAPES, MAX_RECENT_SYMBOLS,
    MAX_SETTINGS_JSON_BYTES,
};
use crate::measurement::MeasurementSystem;
use crate::pack_download::DownloadedDictionaryEntry;
use crate::state::ActivePanel;
use crate::ui::side_panes::{DEFAULT_PANE_WIDTH_PX, DetachedWindowBounds, clamp_stored_pane_width};
use crate::ui::toolbar_layout::{
    ToolbarLayouts, reconcile_loaded_qat_and_toolbar_layouts, sanitize_toolbar_layouts,
    sync_qat_into_toolbar_layouts,
};

/// Desktop profile initialization extension loading/seeding `settings.json` on top of [`ProfilePaths`].
pub trait ProfilePathsDesktopExt {
    /// Creates profile directories, seeds `Normal.dotx` and starter templates if absent,
    /// and loads or creates `settings.json`.
    fn ensure_initialized(&self) -> Result<DesktopSettings, ProfileError>;
}

impl ProfilePathsDesktopExt for ProfilePaths {
    fn ensure_initialized(&self) -> Result<DesktopSettings, ProfileError> {
        self.ensure_dirs_and_templates()?;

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

/// Persisted preview card & thumbnail size preset shared across Recent Files, Templates, and Document Library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DocumentPreviewSize {
    Small,
    #[default]
    Medium,
    Large,
}

impl DocumentPreviewSize {
    /// Display order of selectable preview size presets.
    pub const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];

    /// Logical `(width, height)` in pixels for the rendered first-page thumbnail box.
    #[must_use]
    pub const fn thumbnail_dimensions_px(self) -> (f32, f32) {
        match self {
            Self::Small => (88.0, 114.0),
            Self::Medium => (132.0, 170.0),
            Self::Large => (198.0, 255.0),
        }
    }

    /// Logical card width in pixels for Recent Documents and Document Library cards.
    #[must_use]
    pub const fn document_card_width_px(self) -> f32 {
        match self {
            Self::Small => 176.0,
            Self::Medium => 236.0,
            Self::Large => 296.0,
        }
    }

    /// Logical card width in pixels for template gallery cards on the Start Screen and File Backstage.
    #[must_use]
    pub const fn template_card_width_px(self) -> f32 {
        match self {
            Self::Small => 116.0,
            Self::Medium => 156.0,
            Self::Large => 222.0,
        }
    }

    /// Localization catalog key for this size preset label.
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Small => "previewSize.small",
            Self::Medium => "previewSize.medium",
            Self::Large => "previewSize.large",
        }
    }

    /// Stable lowercase suffix used to construct element IDs for size-selector buttons.
    #[must_use]
    pub const fn id_suffix(self) -> &'static str {
        match self {
            Self::Small => "small",
            Self::Medium => "medium",
            Self::Large => "large",
        }
    }
}

/// Persisted Document Library configuration (`folders`, per-folder `Show Hidden`, hidden documents, collapsed folders, and preview size).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DocumentLibrarySettings {
    pub folders: Vec<PathBuf>,
    /// Configured root and the relative path of a subtree removed from that root.
    pub excluded_subfolders: Vec<(PathBuf, PathBuf)>,
    pub show_hidden_folders: Vec<PathBuf>,
    pub hidden_documents: Vec<PathBuf>,
    pub collapsed_folders: Vec<PathBuf>,
    pub preview_size: DocumentPreviewSize,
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
    pub show_language_tags: bool,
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
    #[serde(default)]
    pub recent_preview_size: DocumentPreviewSize,
    #[serde(default)]
    pub templates_preview_size: DocumentPreviewSize,
    #[serde(default)]
    pub recent_section_collapsed: bool,
    #[serde(default)]
    pub templates_section_collapsed: bool,
    #[serde(default)]
    pub document_library: DocumentLibrarySettings,
    #[serde(default)]
    pub dismissed_update_version: Option<String>,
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
            show_language_tags: false,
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
            recent_preview_size: DocumentPreviewSize::default(),
            templates_preview_size: DocumentPreviewSize::default(),
            recent_section_collapsed: false,
            templates_section_collapsed: false,
            document_library: DocumentLibrarySettings::default(),
            dismissed_update_version: None,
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

fn normalize_library_path_key(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let trimmed = raw.trim();
    if cfg!(windows) {
        trimmed.replace('/', "\\").to_lowercase()
    } else {
        trimmed.to_owned()
    }
}

fn sanitize_library_path_list(raw: &[PathBuf], cap: usize) -> Vec<PathBuf> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(raw.len().min(cap));
    for path in raw {
        let s = path.to_string_lossy();
        let trimmed = s.trim();
        if trimmed.is_empty()
            || trimmed.len() > 4096
            || trimmed.chars().any(|c| c.is_control() || !is_xml10_char(c))
        {
            continue;
        }
        let key = normalize_library_path_key(path);
        if seen.insert(key) {
            out.push(PathBuf::from(trimmed));
            if out.len() >= cap {
                break;
            }
        }
    }
    out
}

/// Sanitizes and bounds persisted Document Library folders, `Show Hidden` flags, and hidden documents.
#[must_use]
pub fn sanitize_document_library_settings(
    raw: &DocumentLibrarySettings,
) -> DocumentLibrarySettings {
    let folders = sanitize_library_path_list(&raw.folders, MAX_DOCUMENT_LIBRARY_FOLDERS);
    let mut seen = BTreeSet::new();
    let excluded_subfolders = raw
        .excluded_subfolders
        .iter()
        .filter(|(root, relative)| {
            folders.contains(root)
                && !relative.as_os_str().is_empty()
                && relative
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
                && !relative.to_string_lossy().chars().any(char::is_control)
                && seen.insert((
                    normalize_library_path_key(root),
                    normalize_library_path_key(relative),
                ))
        })
        .cloned()
        .collect();
    DocumentLibrarySettings {
        folders,
        excluded_subfolders,
        show_hidden_folders: sanitize_library_path_list(
            &raw.show_hidden_folders,
            MAX_DOCUMENT_LIBRARY_SHOW_HIDDEN_SECTIONS,
        ),
        hidden_documents: sanitize_library_path_list(
            &raw.hidden_documents,
            MAX_DOCUMENT_LIBRARY_HIDDEN_DOCS,
        ),
        collapsed_folders: sanitize_library_path_list(
            &raw.collapsed_folders,
            MAX_DOCUMENT_LIBRARY_SHOW_HIDDEN_SECTIONS,
        ),
        preview_size: raw.preview_size,
    }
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

/// Sanitizes an optional persisted `dismissed_update_version` to a canonical `major.minor.patch` string.
#[must_use]
pub fn sanitize_dismissed_update_version(raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty()
        || raw.len() > 64
        || raw.chars().any(|c| c.is_control() || !is_xml10_char(c))
    {
        return None;
    }
    let stripped = raw.strip_prefix('v').unwrap_or(raw);
    let mut parts = stripped.split('.');
    let major: u64 = parts.next()?.parse().ok()?;
    let minor: u64 = parts.next()?.parse().ok()?;
    let patch: u64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(format!("{major}.{minor}.{patch}"))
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
                parsed.custom_shortcuts = parsed.custom_shortcuts.sanitized();
                reconcile_loaded_qat_and_toolbar_layouts(
                    &mut parsed.qat_slots,
                    &mut parsed.toolbar_layouts,
                );
                parsed.sanitize_pane_fields();
                parsed.sanitize_proofing_settings();
                parsed.document_library =
                    sanitize_document_library_settings(&parsed.document_library);
                parsed.dismissed_update_version =
                    sanitize_dismissed_update_version(parsed.dismissed_update_version.as_deref());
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
        sync_qat_into_toolbar_layouts(&sanitized.qat_slots, &mut sanitized.toolbar_layouts);
        sanitized.sanitize_pane_fields();
        sanitized.sanitize_proofing_settings();
        sanitized.document_library =
            sanitize_document_library_settings(&sanitized.document_library);
        sanitized.dismissed_update_version =
            sanitize_dismissed_update_version(sanitized.dismissed_update_version.as_deref());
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
    /// Open any supported document as an untitled, unbound copy (`--open-as-copy`).
    OpenAsCopy,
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
        OpenAction::EditTemplate | OpenAction::OpenAsCopy => TemplateOpenMode::EditTemplate,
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

    let template_update = if result.package.package_kind().is_document() {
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

    let session_source_path = if matches!(action, OpenAction::OpenAsCopy)
        || (matches!(result.format, FormatId::Dotx | FormatId::Dotm)
            && result.package.package_kind() == PackageKind::Document)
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
        show_language_tags: settings.show_language_tags,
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

    if let Some(copy_path) = &cli.open_as_copy {
        let (mut session, template_update) =
            open_document_session(copy_path, OpenAction::OpenAsCopy, profile, config)?;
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

#[cfg(test)]
mod tests;
