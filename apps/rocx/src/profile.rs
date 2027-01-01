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
    DocumentViewMode, GridConfig, LanguageToolConfig, MAX_DISABLED_COMPLIANCE_PACKS,
    MAX_DISABLED_COMPLIANCE_RULES, MAX_ENABLED_COMPLIANCE_PACKS, MAX_ENABLED_COMPLIANCE_RULES,
    PageSpreadMode, PaneDockSide, ProofRuleConfig, ResourceLimits, UiScale, UiThemePreference,
    WordCountMethod, ZOTERO_DEFAULT_LOCAL_ENDPOINT, ZOTERO_DEFAULT_LOCALE, ZOTERO_DEFAULT_STYLE_ID,
    ZOTERO_MAX_TIMEOUT_MS, ZOTERO_MIN_TIMEOUT_MS, ZoteroConfig,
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

mod dialog_window_bounds;
pub(crate) use self::dialog_window_bounds::resolve_startup_template_lang_tag;
pub use self::dialog_window_bounds::{
    add_and_save_custom_word, default_qat_slots, detect_system_locale, detect_system_locale_with,
    export_compliance_pack_to_file, install_and_persist_user_compliance_pack,
    install_and_persist_user_dictionary, install_and_persist_user_dictionary_bundle,
    install_and_persist_user_dictionary_bytes, install_and_persist_user_thesaurus_bytes,
    is_valid_recent_symbol, is_xml10_char, remove_and_delete_user_compliance_pack,
    remove_and_delete_user_compliance_pack_by_id, remove_and_delete_user_dictionary,
    remove_and_delete_user_dictionary_bundle, remove_and_delete_user_thesaurus,
    remove_and_save_custom_word, resolve_dialog_window_bounds, sanitize_dismissed_update_version,
    sanitize_document_library_settings, sanitize_find_replace_history, sanitize_recent_shapes,
    sanitize_recent_symbols,
};
use self::dialog_window_bounds::{
    default_detached_previous_dock, default_pane_width_px, is_valid_find_replace_history_entry,
    is_valid_recent_shape, sanitize_rule_id_set,
};

mod startup_session_registries;
#[cfg(test)]
use self::startup_session_registries::resolve_default_author_with_env;
pub use self::startup_session_registries::{
    build_startup_sandbox, load_startup_session, load_startup_session_with_fonts,
    load_startup_session_with_recovery, load_startup_session_with_registries,
    open_document_session, resolve_default_author, resolve_version_store,
    sync_profile_custom_dictionary, sync_profile_proofing_settings,
    sync_profile_user_compliance_packs, sync_profile_user_dictionaries,
    sync_profile_zotero_settings,
};
use self::startup_session_registries::{resolve_sandboxed_read_path, resolve_sandboxed_write_path};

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

/// Field used to order documents within each Document Library section.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DocumentLibrarySortField {
    #[default]
    Filename,
    Date,
    Size,
    Status,
    Tags,
}

impl DocumentLibrarySortField {
    /// Sort fields available in every edition.
    pub const ALL_BASIC: [Self; 3] = [Self::Filename, Self::Date, Self::Size];
    /// Sort fields available when the edition provides document Status and Tags metadata.
    pub const ALL_WITH_PRO: [Self; 5] = [
        Self::Filename,
        Self::Date,
        Self::Size,
        Self::Status,
        Self::Tags,
    ];

    /// Localization catalog key for this sort field label.
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Filename => "documentLibrary.sort.filename",
            Self::Date => "documentLibrary.sort.date",
            Self::Size => "documentLibrary.sort.size",
            Self::Status => "documentLibrary.sort.status",
            Self::Tags => "documentLibrary.sort.tags",
        }
    }

    /// Stable lowercase suffix used to construct element IDs for sort controls.
    #[must_use]
    pub const fn id_suffix(self) -> &'static str {
        match self {
            Self::Filename => "filename",
            Self::Date => "date",
            Self::Size => "size",
            Self::Status => "status",
            Self::Tags => "tags",
        }
    }

    /// Falls back to [`Self::Filename`] for edition-only fields when unsupported.
    #[must_use]
    pub const fn effective_for_edition(self, supports_status_tags: bool) -> Self {
        match self {
            Self::Status | Self::Tags if !supports_status_tags => Self::Filename,
            other => other,
        }
    }
}

/// Sort direction used within each Document Library section.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DocumentLibrarySortDirection {
    #[default]
    Ascending,
    Descending,
}

impl DocumentLibrarySortDirection {
    /// Localization catalog key for this sort direction tooltip/label.
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Ascending => "documentLibrary.sort.ascending",
            Self::Descending => "documentLibrary.sort.descending",
        }
    }

    /// Stable lowercase suffix used to construct element IDs for direction controls.
    #[must_use]
    pub const fn id_suffix(self) -> &'static str {
        match self {
            Self::Ascending => "asc",
            Self::Descending => "desc",
        }
    }

    /// Flips between ascending and descending sort order.
    #[must_use]
    pub const fn toggle(self) -> Self {
        match self {
            Self::Ascending => Self::Descending,
            Self::Descending => Self::Ascending,
        }
    }
}

/// Persisted Document Library configuration (`folders`, per-folder `Show Hidden`, hidden documents, collapsed folders, preview size, and sort order).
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
    #[serde(default)]
    pub sort_field: DocumentLibrarySortField,
    #[serde(default)]
    pub sort_direction: DocumentLibrarySortDirection,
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
    pub filter_fonts_by_language: bool,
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
    #[serde(default = "default_show_classic_redaction_toolbar")]
    pub show_classic_redaction_toolbar: bool,
    #[serde(default = "crate::ui::classic::default_classic_toolbar_rows")]
    pub classic_toolbar_rows: Vec<Vec<String>>,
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
    pub zotero: ZoteroConfig,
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
    pub word_count_method: WordCountMethod,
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

const fn default_show_classic_redaction_toolbar() -> bool {
    true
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
            filter_fonts_by_language: false,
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
            show_classic_redaction_toolbar: true,
            classic_toolbar_rows: crate::ui::classic::default_classic_toolbar_rows(),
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
            zotero: ZoteroConfig::default(),
            toolbar_layouts: ToolbarLayouts::new(),
            default_paste_mode: DefaultPasteMode::default(),
            last_paste_special_mode: None,
            has_custom_default_paste_mode: false,
            auto_save_interval: AutoSaveInterval::default(),
            word_count_method: WordCountMethod::Uax29,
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
        self.compliance.enabled_rules =
            sanitize_rule_id_set(&self.compliance.enabled_rules, MAX_ENABLED_COMPLIANCE_RULES);
        self.compliance.disabled_packs = sanitize_rule_id_set(
            &self.compliance.disabled_packs,
            MAX_DISABLED_COMPLIANCE_PACKS,
        );
        self.compliance.enabled_packs =
            sanitize_rule_id_set(&self.compliance.enabled_packs, MAX_ENABLED_COMPLIANCE_PACKS);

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

    /// Sanitizes non-secret `zotero` integration settings loaded from or saved to disk.
    pub fn sanitize_zotero_settings(&mut self) {
        self.zotero.timeout_ms = self
            .zotero
            .timeout_ms
            .clamp(ZOTERO_MIN_TIMEOUT_MS, ZOTERO_MAX_TIMEOUT_MS);
        self.zotero.local_endpoint = self.zotero.local_endpoint.trim().to_owned();
        if self.zotero.local_endpoint.is_empty() || self.zotero.validate().is_err() {
            self.zotero.local_endpoint = ZOTERO_DEFAULT_LOCAL_ENDPOINT.to_owned();
            self.zotero.allow_remote_local = false;
        }
        if self.zotero.default_style_id.trim().is_empty() {
            self.zotero.default_style_id = ZOTERO_DEFAULT_STYLE_ID.to_owned();
        }
        if self.zotero.default_locale.trim().is_empty() {
            self.zotero.default_locale = ZOTERO_DEFAULT_LOCALE.to_owned();
        }
        self.zotero.web_user_id = self.zotero.web_user_id.trim().to_owned();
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
                parsed.classic_toolbar_rows =
                    crate::ui::classic::sanitize_classic_toolbar_rows(&parsed.classic_toolbar_rows);
                parsed.sanitize_pane_fields();
                parsed.sanitize_proofing_settings();
                parsed.sanitize_zotero_settings();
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
        sanitized.classic_toolbar_rows =
            crate::ui::classic::sanitize_classic_toolbar_rows(&sanitized.classic_toolbar_rows);
        sync_qat_into_toolbar_layouts(&sanitized.qat_slots, &mut sanitized.toolbar_layouts);
        sanitized.sanitize_pane_fields();
        sanitized.sanitize_proofing_settings();
        sanitized.sanitize_zotero_settings();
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

/// Settings keys that always remain global or are persisted separately per workspace.
pub const WORKSPACE_EXCLUDED_SETTING_KEYS: &[&str] = &[
    "document_library",
    "dismissed_update_version",
    "dialog_positions",
    "recent_files",
    "pinned_recent_files",
];

/// Merges sparse workspace `overrides` and optional workspace `doc_library` onto `global`
/// settings, returning a sanitized effective [`DesktopSettings`] without mutating `global`.
///
/// Each workspace owns its own `document_library`; when `doc_library` is `None`, the workspace
/// starts with an empty [`DocumentLibrarySettings`] rather than inheriting global folders.
#[must_use]
pub fn merge_workspace_settings(
    global: &DesktopSettings,
    overrides: &serde_json::Map<String, serde_json::Value>,
    doc_library: Option<&serde_json::Value>,
) -> DesktopSettings {
    let mut base = match serde_json::to_value(global) {
        Ok(serde_json::Value::Object(map)) => map,
        _ => return global.clone(),
    };
    for (key, value) in overrides {
        if !WORKSPACE_EXCLUDED_SETTING_KEYS.contains(&key.as_str()) && base.contains_key(key) {
            base.insert(key.clone(), value.clone());
        }
    }
    let library_value = doc_library.cloned().unwrap_or_else(|| {
        serde_json::to_value(DocumentLibrarySettings::default()).unwrap_or_default()
    });
    base.insert("document_library".to_owned(), library_value);

    let mut merged: DesktopSettings = serde_json::from_value(serde_json::Value::Object(base))
        .unwrap_or_else(|_| {
            let mut fallback = global.clone();
            fallback.document_library = doc_library
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            fallback
        });
    merged.sanitize_proofing_settings();
    merged.sanitize_pane_fields();
    merged.qat_slots = sanitize_qat_slots(&merged.qat_slots);
    merged.toolbar_layouts = sanitize_toolbar_layouts(&merged.toolbar_layouts);
    merged.classic_toolbar_rows =
        crate::ui::classic::sanitize_classic_toolbar_rows(&merged.classic_toolbar_rows);
    merged
}

/// Computes the sparse workspace settings override map comparing `effective` against
/// `global_baseline`, preserving explicit overrides from `prior_overrides` that remain unchanged.
#[must_use]
pub fn diff_workspace_settings(
    global_baseline: &DesktopSettings,
    effective: &DesktopSettings,
    prior_overrides: &serde_json::Map<String, serde_json::Value>,
) -> serde_json::Map<String, serde_json::Value> {
    let (Ok(serde_json::Value::Object(base)), Ok(serde_json::Value::Object(curr))) = (
        serde_json::to_value(global_baseline),
        serde_json::to_value(effective),
    ) else {
        return prior_overrides.clone();
    };
    let mut out = serde_json::Map::new();
    for (key, value) in curr {
        if WORKSPACE_EXCLUDED_SETTING_KEYS.contains(&key.as_str()) {
            continue;
        }
        let differs_from_global = base.get(&key) != Some(&value);
        let retained_override = prior_overrides.get(&key) == Some(&value);
        if differs_from_global || retained_override {
            out.insert(key, value);
        }
    }
    out
}

#[cfg(test)]
mod tests;
