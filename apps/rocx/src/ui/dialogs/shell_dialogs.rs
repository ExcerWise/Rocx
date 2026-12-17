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
    UiScale, UiThemePreference, validate_custom_properties_list,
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
    check_paragraph_with_languagetool, validate_languagetool_endpoint,
};
use rocx_store::{DocumentProtectionEdit, read_document_protection, read_paragraph_composer};
use serde_json::{Value, json};

use crate::feature_groups::{FeatureGroup, FeatureVisibility};
use crate::measurement::{
    LengthUnit, MeasurementSystem, eval_integer_usize, eval_length_pt, eval_percent, format_length,
    format_percent,
};
use crate::native_io::{
    BATCH_EXPORT_FORMATS, FileDialogKind, default_batch_export_dir, execute_batch_export,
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

/// Unicode symbol categories shown in [`InsertSymbolDialogState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SymbolCategory {
    #[default]
    Common,
    Currency,
    Math,
    Greek,
    Arrows,
    BoxShapes,
    Punctuation,
    LatinExt,
}

impl SymbolCategory {
    /// All 8 symbol categories in display order.
    pub const ALL: [Self; 8] = [
        Self::Common,
        Self::Currency,
        Self::Math,
        Self::Greek,
        Self::Arrows,
        Self::BoxShapes,
        Self::Punctuation,
        Self::LatinExt,
    ];

    /// Localized label key for this category.
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Common => "dialogs.insertSymbol.catCommon",
            Self::Currency => "dialogs.insertSymbol.catCurrency",
            Self::Math => "dialogs.insertSymbol.catMath",
            Self::Greek => "dialogs.insertSymbol.catGreek",
            Self::Arrows => "dialogs.insertSymbol.catArrows",
            Self::BoxShapes => "dialogs.insertSymbol.catBoxShapes",
            Self::Punctuation => "dialogs.insertSymbol.catPunctuation",
            Self::LatinExt => "dialogs.insertSymbol.catLatinExt",
        }
    }
}

/// Curated symbol palette entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SymbolEntry {
    pub glyph: &'static str,
    pub name: &'static str,
    pub codepoint: u32,
    pub category: SymbolCategory,
}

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
    install_identity_for_display_name,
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

/// Curated Unicode symbol catalog spanning all 8 categories.
pub const CURATED_SYMBOLS: &[SymbolEntry] = &[
    // Common Symbols
    sym("©", "Copyright Sign", 0x00A9, SymbolCategory::Common),
    sym("®", "Registered Sign", 0x00AE, SymbolCategory::Common),
    sym("™", "Trade Mark Sign", 0x2122, SymbolCategory::Common),
    sym("§", "Section Sign", 0x00A7, SymbolCategory::Common),
    sym("¶", "Pilcrow Sign", 0x00B6, SymbolCategory::Common),
    sym("†", "Dagger", 0x2020, SymbolCategory::Common),
    sym("‡", "Double Dagger", 0x2021, SymbolCategory::Common),
    sym("°", "Degree Sign", 0x00B0, SymbolCategory::Common),
    sym("±", "Plus-Minus Sign", 0x00B1, SymbolCategory::Common),
    sym("•", "Bullet", 0x2022, SymbolCategory::Common),
    sym("…", "Horizontal Ellipsis", 0x2026, SymbolCategory::Common),
    sym("—", "Em Dash", 0x2014, SymbolCategory::Common),
    sym("–", "En Dash", 0x2013, SymbolCategory::Common),
    sym("‰", "Per Mille Sign", 0x2030, SymbolCategory::Common),
    sym("№", "Numero Sign", 0x2116, SymbolCategory::Common),
    sym("✓", "Check Mark", 0x2713, SymbolCategory::Common),
    // Currency
    sym("$", "Dollar Sign", 0x0024, SymbolCategory::Currency),
    sym("€", "Euro Sign", 0x20AC, SymbolCategory::Currency),
    sym("£", "Pound Sign", 0x00A3, SymbolCategory::Currency),
    sym("¥", "Yen Sign", 0x00A5, SymbolCategory::Currency),
    sym("¢", "Cent Sign", 0x00A2, SymbolCategory::Currency),
    sym("₹", "Indian Rupee Sign", 0x20B9, SymbolCategory::Currency),
    sym("₩", "Won Sign", 0x20A9, SymbolCategory::Currency),
    sym("₽", "Ruble Sign", 0x20BD, SymbolCategory::Currency),
    sym("₪", "New Sheqel Sign", 0x20AA, SymbolCategory::Currency),
    sym("₿", "Bitcoin Sign", 0x20BF, SymbolCategory::Currency),
    sym("₣", "French Franc Sign", 0x20A3, SymbolCategory::Currency),
    sym("₺", "Turkish Lira Sign", 0x20BA, SymbolCategory::Currency),
    // Math Operators
    sym("×", "Multiplication Sign", 0x00D7, SymbolCategory::Math),
    sym("÷", "Division Sign", 0x00F7, SymbolCategory::Math),
    sym("≠", "Not Equal To", 0x2260, SymbolCategory::Math),
    sym("≈", "Almost Equal To", 0x2248, SymbolCategory::Math),
    sym("≡", "Identical To", 0x2261, SymbolCategory::Math),
    sym("≤", "Less-Than or Equal To", 0x2264, SymbolCategory::Math),
    sym(
        "≥",
        "Greater-Than or Equal To",
        0x2265,
        SymbolCategory::Math,
    ),
    sym("∞", "Infinity", 0x221E, SymbolCategory::Math),
    sym("√", "Square Root", 0x221A, SymbolCategory::Math),
    sym("∑", "N-Ary Summation", 0x2211, SymbolCategory::Math),
    sym("∏", "N-Ary Product", 0x220F, SymbolCategory::Math),
    sym("∫", "Integral", 0x222B, SymbolCategory::Math),
    sym("∂", "Partial Differential", 0x2202, SymbolCategory::Math),
    sym("∆", "Increment", 0x2206, SymbolCategory::Math),
    sym("∇", "Nabla", 0x2207, SymbolCategory::Math),
    sym("∈", "Element Of", 0x2208, SymbolCategory::Math),
    sym("∉", "Not an Element Of", 0x2209, SymbolCategory::Math),
    sym("∩", "Intersection", 0x2229, SymbolCategory::Math),
    sym("∪", "Union", 0x222A, SymbolCategory::Math),
    sym("∀", "For All", 0x2200, SymbolCategory::Math),
    sym("∃", "There Exists", 0x2203, SymbolCategory::Math),
    sym("∴", "Therefore", 0x2234, SymbolCategory::Math),
    // Greek
    sym(
        "α",
        "Greek Small Letter Alpha",
        0x03B1,
        SymbolCategory::Greek,
    ),
    sym(
        "β",
        "Greek Small Letter Beta",
        0x03B2,
        SymbolCategory::Greek,
    ),
    sym(
        "γ",
        "Greek Small Letter Gamma",
        0x03B3,
        SymbolCategory::Greek,
    ),
    sym(
        "δ",
        "Greek Small Letter Delta",
        0x03B4,
        SymbolCategory::Greek,
    ),
    sym(
        "ε",
        "Greek Small Letter Epsilon",
        0x03B5,
        SymbolCategory::Greek,
    ),
    sym(
        "ζ",
        "Greek Small Letter Zeta",
        0x03B6,
        SymbolCategory::Greek,
    ),
    sym("η", "Greek Small Letter Eta", 0x03B7, SymbolCategory::Greek),
    sym(
        "θ",
        "Greek Small Letter Theta",
        0x03B8,
        SymbolCategory::Greek,
    ),
    sym(
        "λ",
        "Greek Small Letter Lambda",
        0x03BB,
        SymbolCategory::Greek,
    ),
    sym("μ", "Greek Small Letter Mu", 0x03BC, SymbolCategory::Greek),
    sym("π", "Greek Small Letter Pi", 0x03C0, SymbolCategory::Greek),
    sym("ρ", "Greek Small Letter Rho", 0x03C1, SymbolCategory::Greek),
    sym(
        "σ",
        "Greek Small Letter Sigma",
        0x03C3,
        SymbolCategory::Greek,
    ),
    sym("τ", "Greek Small Letter Tau", 0x03C4, SymbolCategory::Greek),
    sym("φ", "Greek Small Letter Phi", 0x03C6, SymbolCategory::Greek),
    sym(
        "ω",
        "Greek Small Letter Omega",
        0x03C9,
        SymbolCategory::Greek,
    ),
    sym(
        "Δ",
        "Greek Capital Letter Delta",
        0x0394,
        SymbolCategory::Greek,
    ),
    sym(
        "Θ",
        "Greek Capital Letter Theta",
        0x0398,
        SymbolCategory::Greek,
    ),
    sym(
        "Λ",
        "Greek Capital Letter Lambda",
        0x039B,
        SymbolCategory::Greek,
    ),
    sym(
        "Σ",
        "Greek Capital Letter Sigma",
        0x03A3,
        SymbolCategory::Greek,
    ),
    sym(
        "Φ",
        "Greek Capital Letter Phi",
        0x03A6,
        SymbolCategory::Greek,
    ),
    sym(
        "Ψ",
        "Greek Capital Letter Psi",
        0x03A8,
        SymbolCategory::Greek,
    ),
    sym(
        "Ω",
        "Greek Capital Letter Omega",
        0x03A9,
        SymbolCategory::Greek,
    ),
    // Arrows
    sym("←", "Leftwards Arrow", 0x2190, SymbolCategory::Arrows),
    sym("→", "Rightwards Arrow", 0x2192, SymbolCategory::Arrows),
    sym("↑", "Upwards Arrow", 0x2191, SymbolCategory::Arrows),
    sym("↓", "Downwards Arrow", 0x2193, SymbolCategory::Arrows),
    sym("↔", "Left Right Arrow", 0x2194, SymbolCategory::Arrows),
    sym("↕", "Up Down Arrow", 0x2195, SymbolCategory::Arrows),
    sym("↖", "North West Arrow", 0x2196, SymbolCategory::Arrows),
    sym("↗", "North East Arrow", 0x2197, SymbolCategory::Arrows),
    sym("↘", "South East Arrow", 0x2198, SymbolCategory::Arrows),
    sym("↙", "South West Arrow", 0x2199, SymbolCategory::Arrows),
    sym(
        "⇐",
        "Leftwards Double Arrow",
        0x21D0,
        SymbolCategory::Arrows,
    ),
    sym(
        "⇒",
        "Rightwards Double Arrow",
        0x21D2,
        SymbolCategory::Arrows,
    ),
    sym(
        "⇔",
        "Left Right Double Arrow",
        0x21D4,
        SymbolCategory::Arrows,
    ),
    sym(
        "⇄",
        "Rightwards Over Leftwards",
        0x21C4,
        SymbolCategory::Arrows,
    ),
    sym(
        "↦",
        "Rightwards Arrow From Bar",
        0x21A6,
        SymbolCategory::Arrows,
    ),
    sym(
        "↵",
        "Downwards Arrow Corner Left",
        0x21B5,
        SymbolCategory::Arrows,
    ),
    // Box & Shapes
    sym(
        "─",
        "Box Drawings Light Horizontal",
        0x2500,
        SymbolCategory::BoxShapes,
    ),
    sym(
        "│",
        "Box Drawings Light Vertical",
        0x2502,
        SymbolCategory::BoxShapes,
    ),
    sym(
        "┌",
        "Box Drawings Light Down Right",
        0x250C,
        SymbolCategory::BoxShapes,
    ),
    sym(
        "┐",
        "Box Drawings Light Down Left",
        0x2510,
        SymbolCategory::BoxShapes,
    ),
    sym(
        "└",
        "Box Drawings Light Up Right",
        0x2514,
        SymbolCategory::BoxShapes,
    ),
    sym(
        "┘",
        "Box Drawings Light Up Left",
        0x2518,
        SymbolCategory::BoxShapes,
    ),
    sym(
        "┼",
        "Box Drawings Light Vertical Horizontal",
        0x253C,
        SymbolCategory::BoxShapes,
    ),
    sym(
        "═",
        "Box Drawings Double Horizontal",
        0x2550,
        SymbolCategory::BoxShapes,
    ),
    sym("■", "Black Square", 0x25A0, SymbolCategory::BoxShapes),
    sym("□", "White Square", 0x25A1, SymbolCategory::BoxShapes),
    sym(
        "▲",
        "Black Up-Pointing Triangle",
        0x25B2,
        SymbolCategory::BoxShapes,
    ),
    sym("●", "Black Circle", 0x25CF, SymbolCategory::BoxShapes),
    sym("○", "White Circle", 0x25CB, SymbolCategory::BoxShapes),
    sym("◆", "Black Diamond", 0x25C6, SymbolCategory::BoxShapes),
    sym("★", "Black Star", 0x2605, SymbolCategory::BoxShapes),
    sym(
        "☑",
        "Ballot Box With Check",
        0x2611,
        SymbolCategory::BoxShapes,
    ),
    sym("☐", "Ballot Box", 0x2610, SymbolCategory::BoxShapes),
    // Punctuation
    sym(
        "“",
        "Left Double Quotation Mark",
        0x201C,
        SymbolCategory::Punctuation,
    ),
    sym(
        "”",
        "Right Double Quotation Mark",
        0x201D,
        SymbolCategory::Punctuation,
    ),
    sym(
        "‘",
        "Left Single Quotation Mark",
        0x2018,
        SymbolCategory::Punctuation,
    ),
    sym(
        "’",
        "Right Single Quotation Mark",
        0x2019,
        SymbolCategory::Punctuation,
    ),
    sym(
        "«",
        "Left Double Angle Quote",
        0x00AB,
        SymbolCategory::Punctuation,
    ),
    sym(
        "»",
        "Right Double Angle Quote",
        0x00BB,
        SymbolCategory::Punctuation,
    ),
    sym(
        "‹",
        "Single Left Angle Quote",
        0x2039,
        SymbolCategory::Punctuation,
    ),
    sym(
        "›",
        "Single Right Angle Quote",
        0x203A,
        SymbolCategory::Punctuation,
    ),
    sym(
        "¡",
        "Inverted Exclamation Mark",
        0x00A1,
        SymbolCategory::Punctuation,
    ),
    sym(
        "¿",
        "Inverted Question Mark",
        0x00BF,
        SymbolCategory::Punctuation,
    ),
    sym("‽", "Interrobang", 0x203D, SymbolCategory::Punctuation),
    sym("※", "Reference Mark", 0x203B, SymbolCategory::Punctuation),
    sym(
        "‼",
        "Double Exclamation Mark",
        0x203C,
        SymbolCategory::Punctuation,
    ),
    sym(
        "‣",
        "Triangular Bullet",
        0x2023,
        SymbolCategory::Punctuation,
    ),
    sym("′", "Prime", 0x2032, SymbolCategory::Punctuation),
    sym("″", "Double Prime", 0x2033, SymbolCategory::Punctuation),
    // Latin Extended
    sym(
        "À",
        "Latin Capital A Grave",
        0x00C0,
        SymbolCategory::LatinExt,
    ),
    sym(
        "Á",
        "Latin Capital A Acute",
        0x00C1,
        SymbolCategory::LatinExt,
    ),
    sym(
        "Ä",
        "Latin Capital A Diaeresis",
        0x00C4,
        SymbolCategory::LatinExt,
    ),
    sym(
        "Å",
        "Latin Capital A Ring Above",
        0x00C5,
        SymbolCategory::LatinExt,
    ),
    sym(
        "Æ",
        "Latin Capital Letter AE",
        0x00C6,
        SymbolCategory::LatinExt,
    ),
    sym(
        "Ç",
        "Latin Capital C Cedilla",
        0x00C7,
        SymbolCategory::LatinExt,
    ),
    sym(
        "É",
        "Latin Capital E Acute",
        0x00C9,
        SymbolCategory::LatinExt,
    ),
    sym(
        "Ñ",
        "Latin Capital N Tilde",
        0x00D1,
        SymbolCategory::LatinExt,
    ),
    sym(
        "Ö",
        "Latin Capital O Diaeresis",
        0x00D6,
        SymbolCategory::LatinExt,
    ),
    sym(
        "Ø",
        "Latin Capital O Stroke",
        0x00D8,
        SymbolCategory::LatinExt,
    ),
    sym(
        "Ü",
        "Latin Capital U Diaeresis",
        0x00DC,
        SymbolCategory::LatinExt,
    ),
    sym("ß", "Latin Small Sharp S", 0x00DF, SymbolCategory::LatinExt),
    sym("é", "Latin Small E Acute", 0x00E9, SymbolCategory::LatinExt),
    sym("ñ", "Latin Small N Tilde", 0x00F1, SymbolCategory::LatinExt),
    sym(
        "œ",
        "Latin Small Ligature OE",
        0x0153,
        SymbolCategory::LatinExt,
    ),
    sym("š", "Latin Small S Caron", 0x0161, SymbolCategory::LatinExt),
];

/// Modal state backing `ActiveDialog::InsertSymbol`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertSymbolDialogState {
    pub category: SymbolCategory,
    pub search_query: String,
    pub selected_glyph: String,
    pub recent_symbols: Vec<String>,
    pub validation_error: Option<String>,
}

impl Default for InsertSymbolDialogState {
    fn default() -> Self {
        Self {
            category: SymbolCategory::Common,
            search_query: String::new(),
            selected_glyph: "©".to_owned(),
            recent_symbols: Vec::new(),
            validation_error: None,
        }
    }
}

impl InsertSymbolDialogState {
    /// Initializes `InsertSymbolDialogState` from persisted `DesktopSettings`.
    #[must_use]
    pub fn from_settings(settings: &DesktopSettings) -> Self {
        let recent_symbols = sanitize_recent_symbols(&settings.recent_symbols);
        let selected_glyph = recent_symbols
            .first()
            .cloned()
            .unwrap_or_else(|| "©".to_owned());
        Self {
            category: SymbolCategory::Common,
            search_query: String::new(),
            selected_glyph,
            recent_symbols,
            validation_error: None,
        }
    }

    /// Returns matching symbols for `search_query` (across all categories) or the active `category`.
    #[must_use]
    pub fn filtered_entries(&self) -> Vec<&'static SymbolEntry> {
        let trimmed = self.search_query.trim();
        if trimmed.is_empty() {
            return CURATED_SYMBOLS
                .iter()
                .filter(|entry| entry.category == self.category)
                .collect();
        }
        let lower = trimmed.to_ascii_lowercase();
        CURATED_SYMBOLS
            .iter()
            .filter(|entry| entry_matches_query(entry, trimmed, &lower))
            .collect()
    }

    /// Returns matching symbols filtered by both `search_query` / active `category` and `vis`.
    #[must_use]
    pub fn filtered_entries_for_visibility(
        &self,
        vis: &FeatureVisibility,
    ) -> Vec<&'static SymbolEntry> {
        self.filtered_entries()
            .into_iter()
            .filter(|entry| vis.is_symbol_category_visible(entry.category))
            .collect()
    }

    /// Looks up metadata for `selected_glyph` if present in `CURATED_SYMBOLS`.
    #[must_use]
    pub fn selected_metadata(&self) -> Option<&'static SymbolEntry> {
        CURATED_SYMBOLS
            .iter()
            .find(|entry| entry.glyph == self.selected_glyph)
    }

    /// Moves selection inside the 8-column symbol grid by `(delta_row, delta_col)`.
    pub fn select_by_arrow(&mut self, delta_row: isize, delta_col: isize) -> bool {
        let entries = self.filtered_entries();
        if entries.is_empty() {
            return false;
        }
        let cur = entries
            .iter()
            .position(|entry| entry.glyph == self.selected_glyph)
            .unwrap_or(0) as isize;
        let max_idx = (entries.len() - 1) as isize;
        let next = (cur + delta_row * SYMBOL_GRID_COLS as isize + delta_col).clamp(0, max_idx);
        let next_glyph = entries[next as usize].glyph.to_owned();
        let moved = next_glyph != self.selected_glyph;
        self.selected_glyph = next_glyph;
        self.validation_error = None;
        moved || entries.len() == 1
    }

    /// Builds `insert.symbol` command from `selected_glyph`.
    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let glyph = self.selected_glyph.as_str();
        if !crate::profile::is_valid_recent_symbol(glyph) {
            return Err(cat.translate("dialogs.validation.invalidNumber"));
        }
        Ok(cmd_req(
            "insert.symbol",
            json!({
                "symbol": glyph,
                "replaceSelection": true,
            }),
        ))
    }
}

/// Target element categories supported by `nav.goTo`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum GoToTargetKind {
    #[default]
    Page,
    Section,
    Line,
    Bookmark,
    Heading,
    Table,
    Graphic,
    Comment,
    Footnote,
    Endnote,
}

impl GoToTargetKind {
    /// All supported `Go To` targets in display order.
    pub const ALL: [Self; 10] = [
        Self::Page,
        Self::Section,
        Self::Line,
        Self::Bookmark,
        Self::Heading,
        Self::Table,
        Self::Graphic,
        Self::Comment,
        Self::Footnote,
        Self::Endnote,
    ];

    /// Canonical `kind` string expected by `nav.goTo`.
    #[must_use]
    pub const fn as_cmd_kind(self) -> &'static str {
        match self {
            Self::Page => "page",
            Self::Section => "section",
            Self::Line => "line",
            Self::Bookmark => "bookmark",
            Self::Heading => "heading",
            Self::Table => "table",
            Self::Graphic => "graphic",
            Self::Comment => "comment",
            Self::Footnote => "footnote",
            Self::Endnote => "endnote",
        }
    }

    /// Localized label key for this target.
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Page => "dialogs.goTo.targetPage",
            Self::Section => "dialogs.goTo.targetSection",
            Self::Line => "dialogs.goTo.targetLine",
            Self::Bookmark => "dialogs.goTo.targetBookmark",
            Self::Heading => "dialogs.goTo.targetHeading",
            Self::Table => "dialogs.goTo.targetTable",
            Self::Graphic => "dialogs.goTo.targetGraphic",
            Self::Comment => "dialogs.goTo.targetComment",
            Self::Footnote => "dialogs.goTo.targetFootnote",
            Self::Endnote => "dialogs.goTo.targetEndnote",
        }
    }

    /// Bundled Lucide icon representing this Go To target.
    #[must_use]
    pub const fn icon(self) -> IconName {
        match self {
            Self::Page => IconName::FileText,
            Self::Section => IconName::Columns2,
            Self::Line => IconName::ListOrdered,
            Self::Bookmark => IconName::Bookmark,
            Self::Heading => IconName::ListTree,
            Self::Table => IconName::Table,
            Self::Graphic => IconName::Image,
            Self::Comment => IconName::MessagesSquare,
            Self::Footnote => IconName::PanelBottomOpen,
            Self::Endnote => IconName::ListEnd,
        }
    }

    /// Returns `true` for document-defined targets that present a selectable object list.
    #[must_use]
    pub const fn uses_object_list(self) -> bool {
        !matches!(self, Self::Page | Self::Line)
    }
}

/// Selectable document entry displayed for document-defined `Go To` target kinds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoToObjectItem {
    pub label: String,
    pub detail: String,
    pub target_value: String,
    pub paragraph_id: Option<u64>,
    pub utf16_offset: Option<usize>,
}

/// Modal state backing `ActiveDialog::GoTo` (`Ctrl+G`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GoToDialogState {
    pub target_kind: GoToTargetKind,
    pub input_text: String,
    pub bookmarks: Vec<String>,
    pub objects_by_kind: std::collections::BTreeMap<GoToTargetKind, Vec<GoToObjectItem>>,
    pub selected_object_index: Option<usize>,
    pub validation_error: Option<String>,
}

impl GoToDialogState {
    fn default_input_for_target(&self, kind: GoToTargetKind) -> String {
        if kind == GoToTargetKind::Bookmark {
            self.bookmarks.first().cloned().unwrap_or_default()
        } else {
            "1".to_owned()
        }
    }

    /// Initializes `GoToDialogState` from `session` and previously remembered per-target values.
    #[must_use]
    pub fn prepare_from_session(
        session: &EditorSession,
        remembered: &std::collections::BTreeMap<GoToTargetKind, String>,
        last_target: GoToTargetKind,
    ) -> Self {
        let mut state = Self::from_session(session);
        state.target_kind = last_target;
        state.input_text = remembered
            .get(&last_target)
            .filter(|v| !v.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| state.default_input_for_target(last_target));
        state.sync_selection_from_input();
        state
    }

    fn sync_selection_from_input(&mut self) {
        if !self.target_kind.uses_object_list() {
            self.selected_object_index = None;
            return;
        }
        let items = self.objects_by_kind.get(&self.target_kind);
        let Some(items) = items else {
            self.selected_object_index = None;
            return;
        };
        if items.is_empty() {
            self.selected_object_index = None;
            return;
        }
        let needle = self.input_text.trim().trim_start_matches('#');
        let matched = items.iter().position(|item| item.target_value == needle);
        self.selected_object_index = matched.or(Some(0));
    }

    /// Populates selectable object lists from the document's `ObjectNavigatorModel`.
    pub fn populate_from_navigator(
        &mut self,
        nav: &crate::ui::object_navigator::ObjectNavigatorModel,
    ) {
        use crate::ui::object_navigator::NavigatorObjectKind;

        let map_cat = |cat_kind: NavigatorObjectKind| -> Vec<GoToObjectItem> {
            let Some(group) = nav.categories.iter().find(|g| g.kind == cat_kind) else {
                return Vec::new();
            };
            group
                .items
                .iter()
                .enumerate()
                .map(|(idx, item)| GoToObjectItem {
                    label: item.label.clone(),
                    detail: item.detail.clone(),
                    target_value: item
                        .bookmark_name
                        .clone()
                        .unwrap_or_else(|| (idx + 1).to_string()),
                    paragraph_id: item.target_paragraph_id.map(|id| id.0),
                    utf16_offset: None,
                })
                .collect()
        };

        self.objects_by_kind.insert(
            GoToTargetKind::Section,
            map_cat(NavigatorObjectKind::Sections),
        );
        let nav_bookmarks = map_cat(NavigatorObjectKind::Bookmarks);
        if !nav_bookmarks.is_empty() {
            self.objects_by_kind
                .insert(GoToTargetKind::Bookmark, nav_bookmarks);
        }
        self.objects_by_kind
            .insert(GoToTargetKind::Table, map_cat(NavigatorObjectKind::Tables));
        self.objects_by_kind.insert(
            GoToTargetKind::Graphic,
            map_cat(NavigatorObjectKind::Images),
        );
        self.objects_by_kind.insert(
            GoToTargetKind::Comment,
            map_cat(NavigatorObjectKind::Comments),
        );
        self.objects_by_kind.insert(
            GoToTargetKind::Footnote,
            map_cat(NavigatorObjectKind::Footnotes),
        );
        self.objects_by_kind.insert(
            GoToTargetKind::Endnote,
            map_cat(NavigatorObjectKind::Endnotes),
        );

        let headings: Vec<GoToObjectItem> = nav
            .heading_stats
            .iter()
            .enumerate()
            .map(|(idx, h)| GoToObjectItem {
                label: if h.title.is_empty() {
                    format!("Heading {}", idx + 1)
                } else {
                    h.title.clone()
                },
                detail: format!("H{}", h.level),
                target_value: (idx + 1).to_string(),
                paragraph_id: Some(h.target_paragraph_id.0),
                utf16_offset: Some(0),
            })
            .collect();
        self.objects_by_kind
            .insert(GoToTargetKind::Heading, headings);
        self.sync_selection_from_input();
    }

    /// Switches target category while persisting the outgoing value and restoring the saved one.
    pub fn switch_target(
        &mut self,
        next_kind: GoToTargetKind,
        remembered: &mut std::collections::BTreeMap<GoToTargetKind, String>,
        last_target: &mut GoToTargetKind,
    ) {
        if self.target_kind != next_kind {
            remembered.insert(self.target_kind, self.input_text.clone());
            self.target_kind = next_kind;
            *last_target = next_kind;
            self.input_text = remembered
                .get(&next_kind)
                .filter(|v| !v.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| self.default_input_for_target(next_kind));
            self.sync_selection_from_input();
        }
        self.validation_error = None;
    }

    /// Initializes `GoToDialogState` from `session` (loading sorted body bookmark names).
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let bookmarks: Vec<String> = session
            .store()
            .body()
            .index()
            .bookmarks()
            .keys()
            .cloned()
            .collect();
        let mut objects_by_kind = std::collections::BTreeMap::new();
        if !bookmarks.is_empty() {
            objects_by_kind.insert(
                GoToTargetKind::Bookmark,
                bookmarks
                    .iter()
                    .map(|name| GoToObjectItem {
                        label: name.clone(),
                        detail: String::new(),
                        target_value: name.clone(),
                        paragraph_id: None,
                        utf16_offset: None,
                    })
                    .collect(),
            );
        }
        Self {
            target_kind: GoToTargetKind::Page,
            input_text: "1".to_owned(),
            bookmarks,
            objects_by_kind,
            selected_object_index: None,
            validation_error: None,
        }
    }

    /// Builds an absolute, relative (`+N`/`-N`), selected object, or bookmark `nav.goTo` command.
    pub fn build_value_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        if self.target_kind.uses_object_list()
            && let Some(idx) = self.selected_object_index
            && let Some(item) = self
                .objects_by_kind
                .get(&self.target_kind)
                .and_then(|list| list.get(idx))
        {
            if self.target_kind == GoToTargetKind::Bookmark {
                return Ok(cmd_req(
                    "nav.goTo",
                    json!({
                        "kind": "bookmark",
                        "name": item.target_value,
                    }),
                ));
            }
            if let Some(pid) = item.paragraph_id {
                return Ok(cmd_req(
                    "nav.goTo",
                    json!({
                        "kind": self.target_kind.as_cmd_kind(),
                        "paragraphId": pid,
                        "utf16Offset": item.utf16_offset.unwrap_or(0),
                    }),
                ));
            }
            let num: u64 = item.target_value.parse().unwrap_or(1);
            return Ok(cmd_req(
                "nav.goTo",
                json!({
                    "kind": self.target_kind.as_cmd_kind(),
                    "value": num,
                }),
            ));
        }
        let trimmed = self.input_text.trim();
        if self.target_kind == GoToTargetKind::Bookmark {
            let name = trimmed.strip_prefix('#').unwrap_or(trimmed).trim();
            if name.is_empty() || name.chars().any(char::is_control) {
                return Err(cat.translate("dialogs.goTo.invalidInput"));
            }
            return Ok(cmd_req(
                "nav.goTo",
                json!({
                    "kind": "bookmark",
                    "name": name,
                }),
            ));
        }
        let Some(value) = parse_go_to_numeric_value(trimmed) else {
            return Err(cat.translate("dialogs.goTo.invalidInput"));
        };
        Ok(cmd_req(
            "nav.goTo",
            json!({
                "kind": self.target_kind.as_cmd_kind(),
                "value": value,
            }),
        ))
    }

    /// Builds a `previous` or `next` step `nav.goTo` command for `target_kind`.
    #[must_use]
    pub fn build_step_command(&self, next: bool) -> CommandRequest {
        cmd_req(
            "nav.goTo",
            json!({
                "kind": self.target_kind.as_cmd_kind(),
                "direction": if next { "next" } else { "prev" },
            }),
        )
    }
}

/// Modal state backing `ActiveDialog::DocumentProperties`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DocumentPropertiesDialogState {
    pub title: String,
    pub subject: String,
    pub author: String,
    pub keywords: String,
    pub description: String,
    pub category: String,
    pub first_page_number_text: String,
    pub initial_first_page_number: Option<u32>,
    pub custom_properties: Vec<DocumentCustomProperty>,
    pub initial_custom_properties: Vec<DocumentCustomProperty>,
    pub custom_new_name: String,
    pub custom_new_type: CustomPropertyType,
    pub custom_new_value: String,
    pub created: String,
    pub modified: String,
    pub last_modified_by: String,
    pub pages: usize,
    pub words: usize,
    pub chars_with_spaces: usize,
    pub paragraphs: usize,
    pub tables: usize,
    pub images: usize,
    pub is_read_only: bool,
    pub validation_error: Option<String>,
}

impl DocumentPropertiesDialogState {
    /// Populates metadata and live document statistics via `doc.getProperties`.
    #[must_use]
    pub fn from_session(session: &mut EditorSession) -> Self {
        let is_read_only = is_session_read_only(session);
        let session_author = session.author().name.clone();
        let Ok(out) = session.execute_command(cmd_req("doc.getProperties", json!({}))) else {
            return Self {
                is_read_only,
                ..Self::default()
            };
        };
        let core = &out.data["core"];
        let stats = &out.data["stats"];
        let initial_first_page_number = out
            .data
            .get("firstPageNumber")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok());
        let first_page_number_text =
            initial_first_page_number.map_or_else(String::new, |n| n.to_string());
        let custom_properties: Vec<DocumentCustomProperty> = out
            .data
            .get("custom")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        Self {
            title: json_str_field(core, "title"),
            subject: json_str_field(core, "subject"),
            author: resolve_docprops_author(
                json_str_field(core, "creator"),
                &session_author,
                is_read_only,
            ),
            keywords: json_str_field(core, "keywords"),
            description: json_str_field(core, "description"),
            category: json_str_field(core, "category"),
            first_page_number_text,
            initial_first_page_number,
            initial_custom_properties: custom_properties.clone(),
            custom_properties,
            custom_new_name: String::new(),
            custom_new_type: CustomPropertyType::Text,
            custom_new_value: String::new(),
            created: json_str_field(core, "created"),
            modified: json_str_field(core, "modified"),
            last_modified_by: json_str_field(core, "lastModifiedBy"),
            pages: json_usize_field(stats, "pages"),
            words: json_usize_field(stats, "words"),
            chars_with_spaces: json_usize_field(stats, "characters"),
            paragraphs: json_usize_field(stats, "paragraphs"),
            tables: json_usize_field(stats, "tables"),
            images: json_usize_field(stats, "images"),
            is_read_only,
            validation_error: None,
        }
    }

    /// Validates draft custom property inputs and appends to `custom_properties`.
    pub fn add_custom_property(&mut self, cat: &Catalog) -> bool {
        if self.is_read_only {
            self.validation_error = Some(cat.translate("dialogs.docProps.readOnlyNote"));
            return false;
        }
        let candidate = DocumentCustomProperty {
            name: self.custom_new_name.trim().to_owned(),
            prop_type: self.custom_new_type,
            value: self.custom_new_value.trim().to_owned(),
        };
        if candidate.validate().is_err()
            || self
                .custom_properties
                .iter()
                .any(|p| p.name.trim().eq_ignore_ascii_case(&candidate.name))
        {
            self.validation_error = Some(cat.translate("dialogs.docProps.customInvalid"));
            return false;
        }
        self.custom_properties.push(candidate);
        self.custom_new_name.clear();
        self.custom_new_value.clear();
        self.validation_error = None;
        true
    }

    /// Removes a custom property row at `idx` when editable.
    pub fn remove_custom_property(&mut self, idx: usize) {
        if !self.is_read_only && idx < self.custom_properties.len() {
            self.custom_properties.remove(idx);
            self.validation_error = None;
        }
    }

    /// Builds `doc.setProperties` after validating XML 1.0 safety, first page number, and custom props.
    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        if self.is_read_only {
            return Err(cat.translate("dialogs.docProps.readOnlyNote"));
        }
        for field in [
            &self.title,
            &self.subject,
            &self.author,
            &self.keywords,
            &self.description,
            &self.category,
        ] {
            if !is_valid_core_prop_text(field) {
                return Err(cat.translate("dialogs.docProps.invalidField"));
            }
        }
        let trimmed_fpn = self.first_page_number_text.trim();
        let first_page_number = if trimmed_fpn.is_empty() {
            None
        } else {
            let n = trimmed_fpn
                .parse::<u32>()
                .ok()
                .filter(|&v| (1..=10_000).contains(&v))
                .ok_or_else(|| cat.translate("dialogs.validation.invalidNumber"))?;
            Some(n)
        };
        validate_custom_properties_list(&self.custom_properties)
            .map_err(|_| cat.translate("dialogs.docProps.customInvalid"))?;

        let mut payload = serde_json::Map::new();
        payload.insert("title".to_owned(), json!(self.title));
        payload.insert("subject".to_owned(), json!(self.subject));
        payload.insert("creator".to_owned(), json!(self.author));
        payload.insert("keywords".to_owned(), json!(self.keywords));
        payload.insert("description".to_owned(), json!(self.description));
        payload.insert("category".to_owned(), json!(self.category));
        if first_page_number != self.initial_first_page_number {
            payload.insert("firstPageNumber".to_owned(), json!(first_page_number));
        }
        if self.custom_properties != self.initial_custom_properties {
            payload.insert("custom".to_owned(), json!(self.custom_properties));
        }
        Ok(cmd_req("doc.setProperties", Value::Object(payload)))
    }
}

/// Active tab inside the `Settings` dialog (`Ctrl+,`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SettingsTab {
    #[default]
    General,
    Appearance,
    Editing,
    Proofing,
    Keyboard,
    FileAssociations,
    Features,
}

impl SettingsTab {
    /// All 7 tabs in vertical rail order.
    pub const ALL: [Self; 7] = [
        Self::General,
        Self::Appearance,
        Self::Editing,
        Self::Proofing,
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

/// Host-only preference changes produced by [`SettingsDialogState`].
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsHostChanges {
    pub show_start_screen: bool,
    pub offer_master_doc_conversion: bool,
    pub auto_save_interval: AutoSaveInterval,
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
    pub offer_master_doc_conversion: bool,
    pub auto_save_interval: AutoSaveInterval,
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
            offer_master_doc_conversion: true,
            auto_save_interval: AutoSaveInterval::default(),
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
    pub validation_error: Option<String>,
}

impl Default for BatchExportDialogState {
    fn default() -> Self {
        let mut selected_formats = std::collections::BTreeSet::new();
        selected_formats.insert("pdf".to_owned());
        Self {
            selected_formats,
            output_dir: String::new(),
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
        if checked {
            self.selected_formats.insert(id.to_owned());
        } else {
            self.selected_formats.remove(id);
        }
        self.validation_error = None;
    }

    pub fn select_all(&mut self) {
        for spec in BATCH_EXPORT_FORMATS {
            self.selected_formats.insert(spec.id.to_owned());
        }
        self.validation_error = None;
    }

    pub fn clear_all(&mut self) {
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
