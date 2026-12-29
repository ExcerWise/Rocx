#![forbid(unsafe_code)]

//! Shell, Symbol, Go To, Document Properties, Settings, and `10 × 8` Table Grid dialogs.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement as _, IntoElement as _, KeyDownEvent,
    MouseButton, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    WeakEntity, Window, div, px,
};
use rocx_commands::{
    ChromeMode, CommandRequest, CustomKeymap, EditorSession, EffectiveShortcutEntry, KeyPlatform,
    QAT_CUSTOMIZABLE_SLOTS, ShortcutConflict, ShortcutKeyChord, format_chord,
    list_effective_shortcuts, sanitize_qat_slots, slot_descriptor,
};
use rocx_contracts::{
    AuthorIdentity, CommandId, CustomPropertyType, DictionaryPackInfo, DictionaryPackSource,
    DocumentCustomProperty, DocumentViewMode, GridConfig, ImportWarning, ImportWarningKind,
    LanguageToolConfig, MAX_CORE_PROP_BYTES, NodeId, ParagraphComposerMode, ProofRuleConfig,
    UiScale, UiThemePreference, WordCountMethod, validate_custom_properties_list,
};
use rocx_i18n::{Catalog, Locale, TextDirection, catalog};
use rocx_install::{
    ASSOCIATION_CATALOG, AssociationGroup, AssociationPreset, AssociationSelection,
    InstallIdentity, PlatformKind, apply_current_user_associations,
    open_current_user_default_apps_settings, query_current_user_associations,
};
use rocx_io::FormatId;
use rocx_proof::{
    DownloadablePackSpec, EXTENDED_PACK_CATALOG, LanguageTag, LanguageToolTransport,
    LoopbackHttpTransport, PackKind, ProofCategory, ProofRunInput, builtin_rule_metadata,
    catalog_language_display_name, check_paragraph_with_languagetool,
    validate_languagetool_endpoint,
};
use rocx_store::{DocumentProtectionEdit, read_document_protection, read_paragraph_composer};
use serde_json::{Value, json};

use crate::feature_groups::{FeatureGroup, FeatureVisibility};
use crate::measurement::{
    LengthUnit, MeasurementSystem, eval_integer_usize, eval_length_pt, eval_percent, format_length,
    format_percent,
};
use crate::native_io::{
    BATCH_EXPORT_FORMATS, FileDialogKind, batch_export_targets, default_batch_export_dir,
    execute_batch_export_approved,
};
use crate::pack_download::{
    DownloadedPackPayload, UreqPackFetcher, download_and_prepare_pack_filtered,
};
use crate::profile::{
    AutoSaveInterval, DesktopSettings, ProfilePaths, add_and_save_custom_word, default_qat_slots,
    install_and_persist_user_dictionary, install_and_persist_user_dictionary_bundle,
    install_and_persist_user_dictionary_bytes, install_and_persist_user_thesaurus_bytes,
    is_xml10_char, load_custom_dictionary, remove_and_delete_user_dictionary,
    remove_and_delete_user_dictionary_bundle, remove_and_delete_user_thesaurus,
    remove_and_save_custom_word, sanitize_recent_symbols,
};
use crate::state::{ActiveDialog, DocumentWindowState};
use crate::ui::slot_widgets::{locale_display_name, lucide_15_icon, slot_icon};
use crate::ui::{AppWorkspaceView, SlotDispatcher};

use super::steppers_previews::{NumericStepperConfig, StepperValueKind, render_numeric_stepper};
use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, apply_and_close_dialog, apply_dialog_commands, close_active_modal,
    cmd_req, dialog_footer_close_only, dialog_footer_ok_cancel, error_banner, fmt_key,
    form_grid_pair, form_row, info_banner, input_control_full_width,
    input_control_full_width_disabled, option_pill, render_checkbox_line,
    render_dropdown_index_selector, render_dropdown_selector, render_radio_selector,
    render_radio_selector_with_disabled, scrollable_tab_panel, section_heading,
};

/// Maximum columns in the interactive `10 × 8` table grid popover.
pub const TABLE_GRID_MAX_COLS: usize = 10;
/// Maximum rows in the interactive `10 × 8` table grid popover.
pub const TABLE_GRID_MAX_ROWS: usize = 8;
/// Number of symbol grid columns inside `Insert Symbol`.
pub const SYMBOL_GRID_COLS: usize = 8;

mod symbols;
pub use self::symbols::{CURATED_SYMBOLS, InsertSymbolDialogState, SymbolCategory, SymbolEntry};

mod from_state_ops;

mod import_notices_dialog;
pub use self::import_notices_dialog::populate_table_grid_popup_menu;
pub(super) use self::import_notices_dialog::{
    apply_settings_changes_to_state, build_import_notices_dialog,
    sync_workspace_after_settings_commit,
};
use self::import_notices_dialog::{
    entry_matches_query, import_warning_kind_key, is_session_read_only, is_valid_core_prop_text,
    json_str_field, json_usize_field, parse_go_to_numeric_value, parse_grid_pt, parse_ui_scale_pct,
    resolve_docprops_author, sym,
};
#[cfg(test)]
use self::import_notices_dialog::{
    import_notices_scroll_viewport, wrap_import_notices_outer_frame,
};

mod settings;
pub(super) use self::settings::build_settings_dialog;
#[cfg(test)]
pub(super) use self::settings::build_settings_proofing_tab;
#[cfg(test)]
use self::settings::{dictionary_list_scroll_viewport, wrap_dictionary_list_outer_frame};

mod settings_references;
use self::settings_references::build_settings_references_tab;

mod pack;
#[cfg(test)]
use self::pack::format_catalog_size;
use self::pack::{
    build_extended_pack_catalog_panel, default_bundle_selection, render_compact_tag,
    render_dictionary_pack_row,
};

mod keyboard_command_table;
pub(crate) use self::keyboard_command_table::apply_picked_dictionary_file;
use self::keyboard_command_table::{
    build_keyboard_command_table, build_settings_custom_dict_section,
    build_settings_grammar_rules_section, build_settings_languagetool_section,
    run_languagetool_connection_probe, shortcut_command_label,
};
#[cfg(test)]
pub(crate) use self::keyboard_command_table::{
    parse_bcp47_pack_tag, resolve_picked_dictionary_pair,
};

mod settings_features_tab;
use self::settings_features_tab::{
    build_settings_features_tab, build_settings_file_associations_tab, build_settings_keyboard_tab,
    install_identity_for_display_name, install_identity_for_edition,
};

mod dialog;
#[cfg(test)]
use self::dialog::docprops_metadata_field_specs;
pub(super) use self::dialog::{
    build_document_properties_dialog, build_go_to_dialog, build_insert_symbol_dialog,
    run_go_to_step,
};

mod batch_export_dialog;
pub(super) use self::batch_export_dialog::{
    build_batch_export_dialog, execute_batch_export_dialog,
};
use self::batch_export_dialog::{
    build_document_properties_custom_section, render_docprops_timestamps_and_stats,
};

mod go_to;
pub use self::go_to::{GoToDialogState, GoToObjectItem, GoToTargetKind};

mod document_properties;
pub use self::document_properties::DocumentPropertiesDialogState;

/// Active tab inside the `Settings` dialog (`Ctrl+,`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SettingsTab {
    #[default]
    General,
    Appearance,
    Editing,
    Proofing,
    References,
    Keyboard,
    FileAssociations,
    Features,
}

impl SettingsTab {
    /// All 8 tabs in vertical rail order.
    pub const ALL: [Self; 8] = [
        Self::General,
        Self::Appearance,
        Self::Editing,
        Self::Proofing,
        Self::References,
        Self::Keyboard,
        Self::FileAssociations,
        Self::Features,
    ];

    /// Localized label key for this tab.
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::General => "dialogs.settings.generalTab",
            Self::Appearance => "dialogs.settings.appearanceTab",
            Self::Editing => "dialogs.settings.editingTab",
            Self::Proofing => "dialogs.settings.proofingTab",
            Self::References => "dialogs.settings.referencesTab",
            Self::Keyboard => "dialogs.settings.keyboardTab",
            Self::FileAssociations => "dialogs.settings.fileAssociationsTab",
            Self::Features => "dialogs.settings.featuresTab",
        }
    }

    const fn icon(self) -> IconName {
        match self {
            Self::General => IconName::SlidersHorizontal,
            Self::Appearance => IconName::Palette,
            Self::Editing => IconName::FilePenLine,
            Self::Proofing => IconName::SpellCheck,
            Self::References => IconName::BookOpen,
            Self::Keyboard => IconName::Settings,
            Self::FileAssociations => IconName::FileText,
            Self::Features => IconName::Sparkles,
        }
    }
}

/// Interface direction selector inside `Settings -> General`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DirectionChoice {
    #[default]
    Auto,
    Ltr,
    Rtl,
}

impl DirectionChoice {
    const fn as_cmd_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Ltr => "ltr",
            Self::Rtl => "rtl",
        }
    }

    const fn label_key(self) -> &'static str {
        match self {
            Self::Auto => "dialogs.settings.directionAuto",
            Self::Ltr => "dialogs.settings.directionLtr",
            Self::Rtl => "dialogs.settings.directionRtl",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImportNoticeFilter {
    #[default]
    All,
    Loss,
    UnreadablePart,
    Repair,
    Truncated,
}

impl ImportNoticeFilter {
    const ALL: [Self; 5] = [
        Self::All,
        Self::Loss,
        Self::UnreadablePart,
        Self::Repair,
        Self::Truncated,
    ];

    fn matches(self, kind: ImportWarningKind) -> bool {
        match self {
            Self::All => true,
            Self::Loss => kind == ImportWarningKind::Loss,
            Self::UnreadablePart => kind == ImportWarningKind::UnreadablePart,
            Self::Repair => kind == ImportWarningKind::Repair,
            Self::Truncated => kind == ImportWarningKind::Truncated,
        }
    }

    const fn label_key(self) -> &'static str {
        match self {
            Self::All => "dialogs.importNotices.filterAll",
            Self::Loss => "dialogs.importNotices.kindLoss",
            Self::UnreadablePart => "dialogs.importNotices.kindUnreadable",
            Self::Repair => "dialogs.importNotices.kindRepair",
            Self::Truncated => "dialogs.importNotices.kindTruncated",
        }
    }
}

/// Modal state backing `ActiveDialog::ImportNotices`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ImportNoticesDialogState {
    pub notices: Vec<ImportWarning>,
    pub filter: ImportNoticeFilter,
    pub status_notice: Option<String>,
}

impl ImportNoticesDialogState {
    /// Captures non-fatal import warnings from `session`.
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        Self {
            notices: session.lifecycle().import_warnings.clone(),
            filter: ImportNoticeFilter::All,
            status_notice: None,
        }
    }

    /// Returns notices matching the active category filter.
    #[must_use]
    pub fn filtered_notices(&self) -> Vec<&ImportWarning> {
        self.notices
            .iter()
            .filter(|w| self.filter.matches(w.kind))
            .collect()
    }

    /// Formats all recorded import warnings into a plain-text clipboard report.
    #[must_use]
    pub fn to_plain_text_report(&self, cat: &Catalog) -> String {
        let mut lines = Vec::with_capacity(self.notices.len() + 1);
        let count_s = self.notices.len().to_string();
        lines.push(fmt_key(
            cat,
            "dialogs.importNotices.summary",
            &[("count", &count_s)],
        ));
        for notice in &self.notices {
            let kind_lbl = cat.translate(import_warning_kind_key(notice.kind));
            if let Some(part) = notice.part.as_deref().filter(|s| !s.is_empty()) {
                lines.push(format!("[{kind_lbl}] ({part}) {}", notice.message));
            } else {
                lines.push(format!("[{kind_lbl}] {}", notice.message));
            }
        }
        lines.join("\n")
    }
}

const IMPORT_NOTICES_LIST_MAX_HEIGHT_PX: f32 = 280.0;
const DICTIONARY_LIST_MAX_HEIGHT_PX: f32 = 180.0;

/// Host-only preference changes produced by [`SettingsDialogState`].
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsHostChanges {
    pub show_start_screen: bool,
    pub filter_fonts_by_language: bool,
    pub offer_master_doc_conversion: bool,
    pub auto_save_interval: AutoSaveInterval,
    pub word_count_method: WordCountMethod,
    pub measurement_system: MeasurementSystem,
    pub qat_slots: Vec<String>,
    pub reviewer_author: Option<String>,
    pub custom_shortcuts: CustomKeymap,
    pub proofing_rules: ProofRuleConfig,
    pub languagetool: LanguageToolConfig,
    pub feature_visibility: FeatureVisibility,
}

/// Filter applied to the downloadable extended proofing pack catalog in `Settings -> Proofing`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PackCatalogFilter {
    /// Show both extended dictionaries and extended thesauri.
    #[default]
    All,
    /// Show only extended Hunspell dictionaries.
    Dictionaries,
    /// Show only extended MyThes thesauri.
    Thesauri,
}

/// Modal state backing `ActiveDialog::Settings` (`Ctrl+,`).
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsDialogState {
    pub tab: SettingsTab,
    pub show_start_screen: bool,
    pub filter_fonts_by_language: bool,
    pub offer_master_doc_conversion: bool,
    pub auto_save_interval: AutoSaveInterval,
    pub word_count_method: WordCountMethod,
    pub chrome_mode: ChromeMode,
    pub ribbon_collapsed: bool,
    pub measurement_system: MeasurementSystem,
    pub locale: Locale,
    pub direction: DirectionChoice,
    pub theme: UiThemePreference,
    pub dark_canvas: bool,
    pub ui_scale_pct_text: String,
    pub grid_spacing_pt_text: String,
    pub baseline_step_pt_text: String,
    pub show_gridlines: bool,
    pub snap_to_grid: bool,
    pub show_baseline_grid: bool,
    pub show_boundaries: bool,
    pub show_style_spotlight: bool,
    pub show_language_tags: bool,
    pub initial_composer_mode: ParagraphComposerMode,
    pub composer_mode: ParagraphComposerMode,
    pub composer_editable: bool,
    pub qat_slots: Vec<String>,
    pub reviewer_author: String,
    pub dictionary_packs: Vec<DictionaryPackInfo>,
    pub user_thesaurus_locales: BTreeSet<String>,
    pub pack_catalog_open: bool,
    pub pack_catalog_filter: PackCatalogFilter,
    pub expanded_bundle_id: Option<String>,
    pub bundle_selected_languages: BTreeMap<String, BTreeSet<String>>,
    pub downloading_pack_id: Option<String>,
    pub pack_download_status: Option<Result<String, String>>,
    pub pending_install_aff_path: Option<std::path::PathBuf>,
    pub dictionary_install_guidance: Option<String>,
    pub custom_dict_words: Vec<String>,
    pub new_dict_word: String,
    pub proofing_rules: ProofRuleConfig,
    pub languagetool_enabled: bool,
    pub languagetool_endpoint: String,
    pub languagetool_allow_remote: bool,
    pub languagetool_timeout_ms_text: String,
    pub languagetool_test_status: Option<Result<String, String>>,
    pub custom_shortcuts: CustomKeymap,
    pub keyboard_search_query: String,
    pub selected_shortcut_action_id: Option<String>,
    pub capturing_shortcut: bool,
    pub pending_conflict: Option<ShortcutConflict>,
    pub file_associations: AssociationSelection,
    pub file_associations_status: Option<String>,
    pub file_associations_error: Option<String>,
    pub feature_visibility: FeatureVisibility,
    pub validation_error: Option<String>,
}

impl Default for SettingsDialogState {
    fn default() -> Self {
        let lt = LanguageToolConfig::default();
        Self {
            tab: SettingsTab::General,
            show_start_screen: true,
            filter_fonts_by_language: false,
            offer_master_doc_conversion: true,
            auto_save_interval: AutoSaveInterval::default(),
            word_count_method: WordCountMethod::Uax29,
            chrome_mode: ChromeMode::ModernRibbon,
            ribbon_collapsed: false,
            measurement_system: MeasurementSystem::Metric,
            locale: Locale::En,
            direction: DirectionChoice::Auto,
            theme: UiThemePreference::System,
            dark_canvas: false,
            ui_scale_pct_text: "100%".to_owned(),
            grid_spacing_pt_text: "12 pt".to_owned(),
            baseline_step_pt_text: "12 pt".to_owned(),
            show_gridlines: false,
            snap_to_grid: false,
            show_baseline_grid: false,
            show_boundaries: false,
            show_style_spotlight: false,
            show_language_tags: false,
            initial_composer_mode: ParagraphComposerMode::Greedy,
            composer_mode: ParagraphComposerMode::Greedy,
            composer_editable: true,
            qat_slots: default_qat_slots(),
            reviewer_author: String::new(),
            dictionary_packs: Vec::new(),
            user_thesaurus_locales: BTreeSet::new(),
            pack_catalog_open: false,
            pack_catalog_filter: PackCatalogFilter::All,
            expanded_bundle_id: None,
            bundle_selected_languages: BTreeMap::new(),
            downloading_pack_id: None,
            pack_download_status: None,
            pending_install_aff_path: None,
            dictionary_install_guidance: None,
            custom_dict_words: Vec::new(),
            new_dict_word: String::new(),
            proofing_rules: ProofRuleConfig::default(),
            languagetool_enabled: lt.enabled,
            languagetool_endpoint: lt.endpoint,
            languagetool_allow_remote: lt.allow_remote,
            languagetool_timeout_ms_text: lt.timeout_ms.to_string(),
            languagetool_test_status: None,
            custom_shortcuts: CustomKeymap::default(),
            keyboard_search_query: String::new(),
            selected_shortcut_action_id: None,
            capturing_shortcut: false,
            pending_conflict: None,
            file_associations: AssociationSelection::empty(),
            file_associations_status: None,
            file_associations_error: None,
            feature_visibility: FeatureVisibility::all_enabled(),
            validation_error: None,
        }
    }
}

/// Interactive `10 × 8` table grid picker state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TableGridPickerState {
    pub hovered: Option<(usize, usize)>,
}

impl TableGridPickerState {
    /// Sets active `(rows, cols)` highlight (`1..=8` rows, `1..=10` cols).
    pub fn hover(&mut self, rows: usize, cols: usize) {
        if rows == 0 || cols == 0 {
            self.hovered = None;
        } else {
            self.hovered = Some((
                rows.clamp(1, TABLE_GRID_MAX_ROWS),
                cols.clamp(1, TABLE_GRID_MAX_COLS),
            ));
        }
    }

    /// Returns localized `"{cols} × {rows} Table"` caption for the current hover state.
    #[must_use]
    pub fn caption(&self, cat: &Catalog) -> String {
        match self.hovered {
            Some((rows, cols)) => {
                let c_str = cols.to_string();
                let r_str = rows.to_string();
                fmt_key(
                    cat,
                    "dialogs.insertTable.gridCaption",
                    &[("cols", &c_str), ("rows", &r_str)],
                )
            }
            None => cat.translate("dialogs.insertTable.dialogTitle"),
        }
    }

    /// Returns `table.insert` command payload for `(rows, cols)` when in `1..=8` × `1..=10`.
    #[must_use]
    pub fn insert_payload(rows: usize, cols: usize) -> Option<Value> {
        if !(1..=TABLE_GRID_MAX_ROWS).contains(&rows) || !(1..=TABLE_GRID_MAX_COLS).contains(&cols)
        {
            return None;
        }
        Some(json!({ "rows": rows, "cols": cols, "insertAfter": true }))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PickedDictionaryStep {
    InstallPair(std::path::PathBuf, std::path::PathBuf),
    OpenDicPicker,
    HandledError,
}

const COMMAND_LABEL_KEYS: &[(&str, &str)] = &[
    ("file.newBlank", "startScreen.newBlank"),
    ("ui.openFile", "toolbar.open"),
    ("ui.openSaveAs", "desktop.fileSaveAs"),
    ("ui.openPrint", "toolbar.print"),
    ("ui.openFind", "desktop.find"),
    ("ui.openReplace", "desktop.replace"),
    ("ui.openHyperlink", "formattingBar.insertLink"),
    ("ui.openBookmark", "toolbar.bookmark"),
    ("ui.openGoTo", "dialogs.goTo.dialogTitle"),
    ("ui.openSettings", "dialogs.settings.dialogTitle"),
    ("view.toggleFullScreen", "view.fullScreen"),
    ("view.toggleRibbonCollapsed", "view.ribbonCollapsed"),
    ("view.set_zoom", "zoom.zoomLevel"),
    ("text.clearFormatting", "formattingBar.clearFormatting"),
    ("text.subscript", "formattingBar.subscript"),
    ("text.superscript", "formattingBar.superscript"),
    ("edit.selectAll", "desktop.selectAll"),
    ("edit.formatPainterToggle", "formattingBar.formatPainter"),
    ("edit.formatPainterApply", "contextMenu.pasteFormatting"),
    ("edit.insertPageBreak", "toolbar.pageBreak"),
    ("review.toggleTrackChanges", "review.trackChanges"),
    ("comment.create", "comments.newComment"),
    ("proof.checkDocument", "proofing.spellingTitle"),
    ("proof.thesaurusLookup", "dialogs.thesaurus.title"),
    ("insert.footnote", "toolbar.insertFootnote"),
    ("insert.endnote", "toolbar.insertEndnote"),
];

// --- Document Properties Dialog Builder ---

#[derive(Debug, Clone, Copy, PartialEq)]
struct DocPropsFieldSpec {
    label_key: &'static str,
    input_key: &'static str,
    disabled: bool,
}

// --- Batch Multi-Format Export Dialog ---

/// Modal state backing [`ActiveDialog::BatchExport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchExportDialogState {
    pub selected_formats: std::collections::BTreeSet<String>,
    pub output_dir: String,
    pub overwrite: Option<(u64, Vec<std::path::PathBuf>, Vec<std::path::PathBuf>)>,
    pub report: crate::native_io::BatchExportReport,
    pub validation_error: Option<String>,
}

impl Default for BatchExportDialogState {
    fn default() -> Self {
        let mut selected_formats = std::collections::BTreeSet::new();
        selected_formats.insert("pdf".to_owned());
        Self {
            selected_formats,
            output_dir: String::new(),
            overwrite: None,
            report: Default::default(),
            validation_error: None,
        }
    }
}

impl BatchExportDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let mut st = Self::default();
        if let Some(dir) = default_batch_export_dir(session) {
            st.output_dir = dir.to_string_lossy().into_owned();
        }
        st
    }

    #[must_use]
    pub fn is_selected(&self, id: &str) -> bool {
        self.selected_formats.contains(id)
    }

    pub fn toggle_format(&mut self, id: &str, checked: bool) {
        self.overwrite = None;
        if checked {
            self.selected_formats.insert(id.to_owned());
        } else {
            self.selected_formats.remove(id);
        }
        self.validation_error = None;
    }

    pub fn select_all(&mut self) {
        self.overwrite = None;
        for spec in BATCH_EXPORT_FORMATS {
            self.selected_formats.insert(spec.id.to_owned());
        }
        self.validation_error = None;
    }

    pub fn clear_all(&mut self) {
        self.overwrite = None;
        self.selected_formats.clear();
        self.validation_error = None;
    }

    pub fn validate(
        &self,
        cat: &Catalog,
    ) -> Result<(std::path::PathBuf, Vec<&'static str>), String> {
        let formats: Vec<&'static str> = BATCH_EXPORT_FORMATS
            .iter()
            .filter(|spec| self.selected_formats.contains(spec.id))
            .map(|spec| spec.id)
            .collect();
        if formats.is_empty() {
            return Err(cat.translate("dialogs.batchExport.noFormats"));
        }
        let dir = self.output_dir.trim();
        if dir.is_empty() || !std::path::Path::new(dir).is_dir() {
            return Err(cat.translate("dialogs.batchExport.emptyDir"));
        }
        Ok((std::path::PathBuf::from(dir), formats))
    }
}

#[cfg(test)]
mod tests;
