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

const fn sym(
    glyph: &'static str,
    name: &'static str,
    codepoint: u32,
    category: SymbolCategory,
) -> SymbolEntry {
    SymbolEntry {
        glyph,
        name,
        codepoint,
        category,
    }
}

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

fn entry_matches_query(entry: &SymbolEntry, raw_trimmed: &str, lower: &str) -> bool {
    if entry.glyph == raw_trimmed || entry.name.to_ascii_lowercase().contains(lower) {
        return true;
    }
    let hex = format!("{:04x}", entry.codepoint);
    let prefixed = format!("u+{hex}");
    let query_hex = lower.strip_prefix("u+").unwrap_or(lower);
    prefixed.contains(lower) || (!query_hex.is_empty() && hex.contains(query_hex))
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

fn parse_go_to_numeric_value(raw: &str) -> Option<Value> {
    if raw.is_empty() {
        return None;
    }
    if let Some(rest) = raw.strip_prefix('+').or_else(|| raw.strip_prefix('-')) {
        let sign = &raw[..1];
        let offset: u64 = rest.trim().parse().ok()?;
        if offset == 0 {
            return None;
        }
        return Some(Value::String(format!("{sign}{offset}")));
    }
    let abs: u64 = raw.parse().ok()?;
    if abs == 0 {
        return None;
    }
    Some(json!(abs))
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

fn json_str_field(val: &Value, key: &str) -> String {
    val.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn json_usize_field(val: &Value, key: &str) -> usize {
    val.get(key)
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0)
}

fn is_valid_core_prop_text(raw: &str) -> bool {
    raw.len() <= MAX_CORE_PROP_BYTES && raw.chars().all(is_xml10_char)
}

fn is_session_read_only(session: &EditorSession) -> bool {
    if matches!(
        session.view_mode(),
        DocumentViewMode::ReadMode | DocumentViewMode::PrintPreview
    ) {
        return true;
    }
    let prot = read_document_protection(session.package());
    prot.enforced
        && matches!(
            prot.edit,
            DocumentProtectionEdit::ReadOnly
                | DocumentProtectionEdit::Comments
                | DocumentProtectionEdit::Forms
        )
}

fn resolve_docprops_author(
    stored_creator: String,
    session_author: &str,
    is_read_only: bool,
) -> String {
    if !stored_creator.trim().is_empty() || is_read_only {
        return stored_creator;
    }
    let trimmed = session_author.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("author") {
        stored_creator
    } else {
        trimmed.to_owned()
    }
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

const fn import_warning_kind_key(kind: ImportWarningKind) -> &'static str {
    match kind {
        ImportWarningKind::Loss => "dialogs.importNotices.kindLoss",
        ImportWarningKind::UnreadablePart => "dialogs.importNotices.kindUnreadable",
        ImportWarningKind::Repair => "dialogs.importNotices.kindRepair",
        ImportWarningKind::Truncated => "dialogs.importNotices.kindTruncated",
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

fn build_import_notices_list_card(notice: &ImportWarning, cat: &Catalog, cx: &App) -> AnyElement {
    let kind_lbl = cat.translate(import_warning_kind_key(notice.kind));
    v_flex()
        .w_full()
        .min_w_0()
        .gap_1()
        .p_2()
        .rounded_sm()
        .bg(cx.theme().secondary.opacity(0.45))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.35))
                        .font_weight(FontWeight::SEMIBOLD)
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(kind_lbl),
                )
                .when_some(
                    notice.part.as_deref().filter(|s| !s.is_empty()),
                    |hdr, part| {
                        hdr.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .line_height(gpui_kit::relative(1.4))
                                .text_color(cx.theme().muted_foreground)
                                .child(fmt_key(
                                    cat,
                                    "dialogs.importNotices.partPrefix",
                                    &[("part", part)],
                                )),
                        )
                    },
                ),
        )
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .child(notice.message.clone()),
        )
        .into_any_element()
}

fn import_notices_scroll_viewport()
-> impl gpui_kit::ParentElement + gpui_kit::Styled + gpui_kit::IntoElement {
    v_flex()
        .w_full()
        .min_w_0()
        .max_h(px(IMPORT_NOTICES_LIST_MAX_HEIGHT_PX))
        .overflow_y_scrollbar()
        .p_2()
        .pr(px(super::DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_2()
}

fn wrap_import_notices_outer_frame(
    list: impl gpui_kit::IntoElement,
    border: gpui_kit::Hsla,
    bg: gpui_kit::Hsla,
) -> gpui_kit::Div {
    div()
        .w_full()
        .min_w_0()
        .rounded_md()
        .border_1()
        .border_color(border)
        .bg(bg)
        .overflow_hidden()
        .child(list)
}

pub(super) fn build_import_notices_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.import_notices;
    let total_s = st.notices.len().to_string();
    let mut body = vec![
        div()
            .text_sm()
            .line_height(gpui_kit::relative(1.4))
            .font_weight(FontWeight::MEDIUM)
            .child(fmt_key(
                cat,
                "dialogs.importNotices.summary",
                &[("count", &total_s)],
            ))
            .into_any_element(),
    ];
    if let Some(status) = st.status_notice.as_deref()
        && let Some(banner) = info_banner(Some(status), cx)
    {
        body.push(banner);
    }

    let mut filter_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for filter in ImportNoticeFilter::ALL {
        let count = st.notices.iter().filter(|n| filter.matches(n.kind)).count();
        let label = format!("{} ({count})", cat.translate(filter.label_key()));
        let w = weak.clone();
        filter_row = filter_row.child(
            option_pill(
                SharedString::from(format!("imp-notice-filter-{filter:?}")),
                label,
                st.filter == filter,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |v, cx| {
                    v.dialog_host.import_notices.filter = filter;
                    cx.notify();
                });
            }),
        );
    }
    body.push(filter_row.into_any_element());

    let filtered = st.filtered_notices();
    let mut list = import_notices_scroll_viewport();
    if filtered.is_empty() {
        list = list.child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.importNotices.empty")),
        );
    } else {
        for notice in filtered {
            list = list.child(build_import_notices_list_card(notice, cat, cx));
        }
    }
    body.push(
        wrap_import_notices_outer_frame(list, cx.theme().border, cx.theme().background)
            .into_any_element(),
    );

    let w_copy = weak.clone();
    let w_close = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .items_center()
        .gap_3()
        .w_full()
        .child(
            Button::new("dlg-import-notices-copy")
                .outline()
                .icon(lucide_15_icon(IconName::Copy))
                .label(cat.translate("dialogs.importNotices.copyDetails"))
                .disabled(st.notices.is_empty())
                .on_click(move |_, _, app| {
                    let _ = w_copy.update(app, |view, cx| {
                        let c = rocx_i18n::catalog(view.state.session.locale());
                        let report = view.dialog_host.import_notices.to_plain_text_report(c);
                        if let Ok(mut cb) = arboard::Clipboard::new()
                            && cb.set_text(report).is_ok()
                        {
                            view.dialog_host.import_notices.status_notice =
                                Some(c.translate("dialogs.importNotices.copied"));
                        }
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("dlg-close")
                .primary()
                .label(cat.translate("common.close"))
                .on_click(move |_, window, app| {
                    let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
                }),
        )
        .into_any_element();

    (body, footer)
}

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

fn parse_ui_scale_pct(raw: &str, cat: &Catalog) -> Result<f32, String> {
    let pct = eval_percent(raw).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    let min_pct = f64::from(UiScale::MIN) * 100.0;
    let max_pct = f64::from(UiScale::MAX) * 100.0;
    if !pct.is_finite() || pct < min_pct || pct > max_pct {
        return Err(fmt_key(
            cat,
            "dialogs.validation.outOfRange",
            &[("min", "75%"), ("max", "200%")],
        ));
    }
    Ok((pct / 100.0) as f32)
}

fn parse_grid_pt(raw: &str, cat: &Catalog) -> Result<f32, String> {
    let pt = eval_length_pt(raw, LengthUnit::Pt)
        .map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    let min_pt = f64::from(GridConfig::MIN_SPACING_PT);
    let max_pt = f64::from(GridConfig::MAX_SPACING_PT);
    if !pt.is_finite() || pt < min_pt || pt > max_pt {
        return Err(fmt_key(
            cat,
            "dialogs.validation.outOfRange",
            &[("min", "4 pt"), ("max", "144 pt")],
        ));
    }
    Ok(pt as f32)
}

impl SettingsDialogState {
    /// Captures active preferences from `DocumentWindowState`.
    #[must_use]
    pub fn from_state(state: &DocumentWindowState) -> Self {
        let session = &state.session;
        let grid = session.grid_config().sanitized();
        let dir = match session.direction_override() {
            None => DirectionChoice::Auto,
            Some(TextDirection::Ltr) => DirectionChoice::Ltr,
            Some(TextDirection::Rtl) => DirectionChoice::Rtl,
        };
        let dict_words = load_custom_dictionary(&state.profile.custom_dictionary_path())
            .map(|d| d.words().iter().cloned().collect())
            .unwrap_or_else(|_| {
                session
                    .proof()
                    .custom_dictionary()
                    .words()
                    .iter()
                    .cloned()
                    .collect()
            });
        let author = state
            .settings
            .reviewer_author
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| session.author().name.clone());
        let custom_shortcuts = state.settings.custom_shortcuts.sanitized();
        let initial_action_id = list_effective_shortcuts(
            crate::keymap_bridge::current_key_platform(),
            &custom_shortcuts,
        )
        .into_iter()
        .find(|e| {
            state
                .chrome
                .feature_visibility
                .is_command_visible(&e.command)
        })
        .map(|e| e.action_id);
        let composer_mode = read_paragraph_composer(session.package());
        let composer_editable = CommandId::new("doc.setParagraphComposer")
            .is_ok_and(|id| session.can_execute(&id).enabled);
        let lt_cfg = session.proof().languagetool_config().clone();
        let assoc_identity = install_identity_for_display_name(state.edition_display_name);
        let file_associations = query_current_user_associations(
            assoc_identity,
            std::env::current_exe().ok().as_deref(),
        )
        .unwrap_or_default();
        Self {
            tab: SettingsTab::General,
            show_start_screen: state.settings.show_start_screen,
            offer_master_doc_conversion: !state.settings.suppress_master_doc_conversion_prompt,
            auto_save_interval: state.settings.auto_save_interval,
            chrome_mode: session.chrome_mode(),
            ribbon_collapsed: session.ribbon_collapsed(),
            measurement_system: state.measurement_system,
            locale: session.locale(),
            direction: dir,
            theme: session.ui_theme_preference(),
            dark_canvas: session.dark_canvas(),
            ui_scale_pct_text: format_percent(f64::from(session.ui_scale().factor() * 100.0)),
            grid_spacing_pt_text: format_length(f64::from(grid.grid_spacing_pt), LengthUnit::Pt),
            baseline_step_pt_text: format_length(f64::from(grid.baseline_step_pt), LengthUnit::Pt),
            show_gridlines: session.show_gridlines(),
            snap_to_grid: session.snap_to_grid(),
            show_baseline_grid: session.show_baseline_grid(),
            show_boundaries: session.show_boundaries(),
            show_style_spotlight: session.show_style_spotlight(),
            show_language_tags: session.show_language_tags(),
            initial_composer_mode: composer_mode,
            composer_mode,
            composer_editable,
            qat_slots: sanitize_qat_slots(&state.chrome.qat_slots),
            reviewer_author: author,
            dictionary_packs: session.proof().list_dictionary_packs(),
            user_thesaurus_locales: session
                .proof()
                .thesaurus()
                .user_installed_locales()
                .into_iter()
                .collect(),
            pack_catalog_open: false,
            pack_catalog_filter: PackCatalogFilter::All,
            expanded_bundle_id: None,
            bundle_selected_languages: BTreeMap::new(),
            downloading_pack_id: None,
            pack_download_status: None,
            pending_install_aff_path: None,
            dictionary_install_guidance: None,
            custom_dict_words: dict_words,
            new_dict_word: String::new(),
            proofing_rules: session.proof().rule_config().clone(),
            languagetool_enabled: lt_cfg.enabled,
            languagetool_endpoint: lt_cfg.endpoint,
            languagetool_allow_remote: lt_cfg.allow_remote,
            languagetool_timeout_ms_text: lt_cfg.timeout_ms.to_string(),
            languagetool_test_status: None,
            custom_shortcuts,
            keyboard_search_query: String::new(),
            selected_shortcut_action_id: initial_action_id,
            capturing_shortcut: false,
            pending_conflict: None,
            file_associations,
            file_associations_status: None,
            file_associations_error: None,
            feature_visibility: state.chrome.feature_visibility,
            validation_error: None,
        }
    }

    /// Applies an association preset in `Settings -> File Associations`.
    pub fn apply_association_preset(&mut self, preset: AssociationPreset) {
        self.file_associations = AssociationSelection::from_preset(preset);
        self.file_associations_status = None;
        self.file_associations_error = None;
    }

    /// Toggles a single document format in `Settings -> File Associations`.
    pub fn toggle_association_format(&mut self, format: FormatId) {
        let enabled = !self.file_associations.contains(&format);
        self.file_associations.set_enabled(format, enabled);
        self.file_associations_status = None;
        self.file_associations_error = None;
    }

    /// Registers or clears the selected OS document-type associations for `edition_display_name`.
    pub fn apply_file_associations(&mut self, edition_display_name: &str, cat: &Catalog) {
        let identity = install_identity_for_display_name(edition_display_name);
        let exe = std::env::current_exe().ok();
        match apply_current_user_associations(
            identity,
            exe.as_deref(),
            self.file_associations.clone(),
        ) {
            Ok(report) => {
                let count = report.registered_formats.len().to_string();
                self.file_associations_status = Some(fmt_key(
                    cat,
                    "dialogs.settings.assocAppliedStatus",
                    &[("count", count.as_str())],
                ));
                self.file_associations_error = None;
            }
            Err(err) => {
                let msg = err.to_string();
                self.file_associations_status = None;
                self.file_associations_error = Some(fmt_key(
                    cat,
                    "dialogs.settings.assocErrorStatus",
                    &[("message", msg.as_str())],
                ));
            }
        }
    }

    /// Returns host-only preference changes without re-running validation.
    #[must_use]
    pub fn host_changes(&self) -> SettingsHostChanges {
        let trimmed_author = self.reviewer_author.trim();
        let reviewer_author = (!trimmed_author.is_empty()).then(|| trimmed_author.to_owned());
        let timeout_ms = eval_integer_usize(&self.languagetool_timeout_ms_text)
            .ok()
            .and_then(|n| u32::try_from(n).ok())
            .unwrap_or(LanguageToolConfig::DEFAULT_TIMEOUT_MS)
            .clamp(
                LanguageToolConfig::MIN_TIMEOUT_MS,
                LanguageToolConfig::MAX_TIMEOUT_MS,
            );
        SettingsHostChanges {
            show_start_screen: self.show_start_screen,
            offer_master_doc_conversion: self.offer_master_doc_conversion,
            auto_save_interval: self.auto_save_interval,
            measurement_system: self.measurement_system,
            qat_slots: sanitize_qat_slots(&self.qat_slots),
            reviewer_author,
            custom_shortcuts: self.custom_shortcuts.sanitized(),
            proofing_rules: self.proofing_rules.clone(),
            languagetool: LanguageToolConfig {
                enabled: self.languagetool_enabled,
                endpoint: self.languagetool_endpoint.trim().to_owned(),
                allow_remote: self.languagetool_allow_remote,
                timeout_ms,
            },
            feature_visibility: self.feature_visibility,
        }
    }

    /// Returns effective shortcuts matching `keyboard_search_query` on `platform`.
    #[must_use]
    pub fn filtered_shortcuts(
        &self,
        platform: KeyPlatform,
        cat: &Catalog,
    ) -> Vec<EffectiveShortcutEntry> {
        let visible: Vec<EffectiveShortcutEntry> =
            list_effective_shortcuts(platform, &self.custom_shortcuts)
                .into_iter()
                .filter(|entry| self.feature_visibility.is_command_visible(&entry.command))
                .collect();
        let q = self.keyboard_search_query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return visible;
        }
        visible
            .into_iter()
            .filter(|entry| {
                let label = shortcut_command_label(&entry.command, &entry.params_json, cat)
                    .to_ascii_lowercase();
                let cmd_lower = entry.command.to_ascii_lowercase();
                let chord_lower = entry
                    .effective_chord
                    .map(|c| format_chord(platform, c).to_ascii_lowercase())
                    .unwrap_or_default();
                label.contains(&q) || cmd_lower.contains(&q) || chord_lower.contains(&q)
            })
            .collect()
    }

    /// Ensures `selected_shortcut_action_id` points to a valid entry in `filtered_shortcuts`.
    pub fn ensure_valid_keyboard_selection(&mut self, platform: KeyPlatform, cat: &Catalog) {
        let entries = self.filtered_shortcuts(platform, cat);
        if let Some(selected) = &self.selected_shortcut_action_id
            && entries.iter().any(|e| &e.action_id == selected)
        {
            return;
        }
        self.selected_shortcut_action_id = entries.into_iter().next().map(|e| e.action_id);
        self.pending_conflict = None;
        self.capturing_shortcut = false;
    }

    /// Returns the currently selected effective shortcut row on `platform`.
    #[must_use]
    pub fn selected_shortcut_entry(&self, platform: KeyPlatform) -> Option<EffectiveShortcutEntry> {
        let target_id = self.selected_shortcut_action_id.as_deref()?;
        list_effective_shortcuts(platform, &self.custom_shortcuts)
            .into_iter()
            .find(|e| {
                e.action_id == target_id && self.feature_visibility.is_command_visible(&e.command)
            })
    }

    /// Validates and stages a newly captured `chord` for the selected shortcut row.
    pub fn handle_captured_chord(
        &mut self,
        platform: KeyPlatform,
        chord: ShortcutKeyChord,
        cat: &Catalog,
    ) {
        if CustomKeymap::validate_chord(chord).is_err() {
            self.validation_error = Some(cat.translate("dialogs.settings.keyboardInvalidChord"));
            self.pending_conflict = None;
            return;
        }
        let Some(entry) = self.selected_shortcut_entry(platform) else {
            self.capturing_shortcut = false;
            return;
        };
        match self.custom_shortcuts.bind_shortcut(
            platform,
            &entry.command,
            &entry.params_json,
            chord,
            false,
        ) {
            Ok(None) => {
                self.capturing_shortcut = false;
                self.pending_conflict = None;
                self.validation_error = None;
            }
            Ok(Some(conflict)) => {
                self.capturing_shortcut = false;
                self.pending_conflict = Some(conflict);
                self.validation_error = None;
            }
            Err(err) => {
                self.capturing_shortcut = false;
                self.pending_conflict = None;
                self.validation_error = Some(err);
            }
        }
    }

    /// Confirms reassigning the conflicting chord in `pending_conflict` to the selected action.
    pub fn confirm_reassign_conflict(&mut self, platform: KeyPlatform) {
        let Some(conflict) = self.pending_conflict.take() else {
            return;
        };
        let Some(entry) = self.selected_shortcut_entry(platform) else {
            return;
        };
        match self.custom_shortcuts.bind_shortcut(
            platform,
            &entry.command,
            &entry.params_json,
            conflict.chord,
            true,
        ) {
            Ok(_) => {
                self.capturing_shortcut = false;
                self.validation_error = None;
            }
            Err(err) => {
                self.validation_error = Some(err);
            }
        }
    }

    /// Explicitly unbinds the currently selected shortcut row.
    pub fn unbind_selected_shortcut(&mut self, platform: KeyPlatform) {
        let Some(entry) = self.selected_shortcut_entry(platform) else {
            return;
        };
        match self
            .custom_shortcuts
            .unbind_shortcut(&entry.command, &entry.params_json)
        {
            Ok(()) => {
                self.capturing_shortcut = false;
                self.pending_conflict = None;
                self.validation_error = None;
            }
            Err(err) => {
                self.validation_error = Some(err);
            }
        }
    }

    /// Restores the currently selected shortcut row to its default chord.
    pub fn reset_selected_shortcut(&mut self) {
        if let Some(action_id) = &self.selected_shortcut_action_id {
            self.custom_shortcuts.reset_action(action_id);
        }
        self.capturing_shortcut = false;
        self.pending_conflict = None;
        self.validation_error = None;
    }

    /// Clears all custom keyboard shortcut overrides back to defaults.
    pub fn reset_all_shortcuts(&mut self) {
        self.custom_shortcuts.reset_all();
        self.capturing_shortcut = false;
        self.pending_conflict = None;
        self.validation_error = None;
    }

    /// Toggles `slot_id` in the staged Quick Access Toolbar list.
    pub fn toggle_qat_slot(&mut self, slot_id: &str) {
        let Some(&canonical) = QAT_CUSTOMIZABLE_SLOTS.iter().find(|&&s| s == slot_id) else {
            return;
        };
        if let Some(pos) = self.qat_slots.iter().position(|s| s == canonical) {
            self.qat_slots.remove(pos);
        } else {
            self.qat_slots.push(canonical.to_owned());
        }
        self.qat_slots = sanitize_qat_slots(&self.qat_slots);
    }

    /// Validates `new_dict_word` and adds it to the user custom dictionary immediately.
    pub fn add_dictionary_word(
        &mut self,
        profile: &ProfilePaths,
        session: &mut EditorSession,
        cat: &Catalog,
    ) -> Result<String, String> {
        let word = self.new_dict_word.trim().to_owned();
        if word.is_empty() || word.chars().any(|c| c.is_whitespace() || c.is_control()) {
            let err = cat.translate("dialogs.settings.customDictAddError");
            self.validation_error = Some(err.clone());
            return Err(err);
        }
        let added = add_and_save_custom_word(profile, &word, session).map_err(|e| e.to_string())?;
        self.custom_dict_words = session
            .proof()
            .custom_dictionary()
            .words()
            .iter()
            .cloned()
            .collect();
        self.new_dict_word.clear();
        self.validation_error = None;
        Ok(added)
    }

    /// Removes `word` from the user custom dictionary immediately and persists the change.
    pub fn remove_dictionary_word(
        &mut self,
        profile: &ProfilePaths,
        word: &str,
        session: &mut EditorSession,
    ) -> Result<bool, String> {
        let removed =
            remove_and_save_custom_word(profile, word, session).map_err(|e| e.to_string())?;
        self.custom_dict_words = session
            .proof()
            .custom_dictionary()
            .words()
            .iter()
            .cloned()
            .collect();
        self.validation_error = None;
        Ok(removed)
    }

    /// Refreshes the active installed dictionary and user thesaurus pack summaries from `session`.
    pub fn refresh_dictionary_packs(&mut self, session: &EditorSession) {
        self.dictionary_packs = session.proof().list_dictionary_packs();
        self.user_thesaurus_locales = session
            .proof()
            .thesaurus()
            .user_installed_locales()
            .into_iter()
            .collect();
    }

    /// Returns `true` when `language` is currently installed as a user Hunspell dictionary.
    #[must_use]
    pub fn is_user_dictionary_installed(&self, language: &str) -> bool {
        self.dictionary_packs
            .iter()
            .any(|p| p.language == language && p.source == DictionaryPackSource::User)
    }

    /// Returns how many member languages of a bundle pack are currently installed as user dictionaries.
    #[must_use]
    pub fn installed_bundle_member_count(&self, spec: &DownloadablePackSpec) -> usize {
        spec.members
            .iter()
            .filter(|m| self.is_user_dictionary_installed(m.language))
            .count()
    }

    /// Returns the active language selection set for `spec` (defaulting to uninstalled members if unset).
    #[must_use]
    pub fn selected_bundle_languages(&self, spec: &DownloadablePackSpec) -> BTreeSet<String> {
        if let Some(selected) = self.bundle_selected_languages.get(spec.id) {
            return selected.clone();
        }
        default_bundle_selection(self, spec)
    }

    /// Expands or collapses the member selection panel for a multi-language bundle pack.
    pub fn toggle_bundle_picker(&mut self, spec: &DownloadablePackSpec) {
        if self.expanded_bundle_id.as_deref() == Some(spec.id) {
            self.expanded_bundle_id = None;
            return;
        }
        self.expanded_bundle_id = Some(spec.id.to_owned());
        let initial = default_bundle_selection(self, spec);
        self.bundle_selected_languages
            .entry(spec.id.to_owned())
            .or_insert(initial);
    }

    /// Toggles whether `language` is selected for installation from `spec`.
    pub fn toggle_bundle_language(&mut self, spec: &DownloadablePackSpec, language: &str) {
        let initial = default_bundle_selection(self, spec);
        let entry = self
            .bundle_selected_languages
            .entry(spec.id.to_owned())
            .or_insert(initial);
        if !entry.remove(language) {
            entry.insert(language.to_owned());
        }
    }

    /// Selects every member language of `spec`.
    pub fn select_all_bundle_languages(&mut self, spec: &DownloadablePackSpec) {
        let all = spec
            .members
            .iter()
            .map(|m| m.language.to_owned())
            .collect();
        self.bundle_selected_languages
            .insert(spec.id.to_owned(), all);
    }

    /// Clears all selected languages for `pack_id`.
    pub fn clear_bundle_languages(&mut self, pack_id: &str) {
        self.bundle_selected_languages
            .insert(pack_id.to_owned(), BTreeSet::new());
    }

    /// Returns `true` when `spec` is currently installed as a user pack/override.
    #[must_use]
    pub fn is_catalog_pack_installed(&self, spec: &DownloadablePackSpec) -> bool {
        match spec.kind {
            PackKind::Dictionary => self.is_user_dictionary_installed(spec.language),
            PackKind::DictionaryBundle => {
                !spec.members.is_empty()
                    && self.installed_bundle_member_count(spec) == spec.members.len()
            }
            PackKind::Thesaurus => self.user_thesaurus_locales.contains(spec.language),
        }
    }

    /// Returns the downloadable catalog packs matching [`Self::pack_catalog_filter`].
    #[must_use]
    pub fn filtered_catalog_packs(&self) -> Vec<&'static DownloadablePackSpec> {
        EXTENDED_PACK_CATALOG
            .iter()
            .filter(|spec| match self.pack_catalog_filter {
                PackCatalogFilter::All => true,
                PackCatalogFilter::Dictionaries => {
                    matches!(spec.kind, PackKind::Dictionary | PackKind::DictionaryBundle)
                }
                PackCatalogFilter::Thesauri => spec.kind == PackKind::Thesaurus,
            })
            .collect()
    }

    /// Persists and activates a downloaded extended pack payload, updating status and pack lists.
    pub fn apply_downloaded_pack(
        &mut self,
        profile: &ProfilePaths,
        spec: &DownloadablePackSpec,
        payload: DownloadedPackPayload,
        session: &mut EditorSession,
        cat: &Catalog,
    ) -> Result<String, String> {
        let msg = match payload {
            DownloadedPackPayload::Dictionary {
                language, aff, dic, ..
            } => {
                let info = install_and_persist_user_dictionary_bytes(
                    profile, &language, &aff, &dic, session,
                )
                .map_err(|e| e.to_string())?;
                let count_str = info.word_count.to_string();
                fmt_key(
                    cat,
                    "dialogs.settings.proofingCatalogInstalledDict",
                    &[("name", spec.display_name), ("count", &count_str)],
                )
            }
            DownloadedPackPayload::DictionaryBundle { entries } => {
                let installed =
                    install_and_persist_user_dictionary_bundle(profile, &entries, session)
                        .map_err(|e| e.to_string())?;
                let lang_str = installed.len().to_string();
                let count_str: usize = installed.iter().map(|i| i.word_count).sum();
                let count_fmt = count_str.to_string();
                fmt_key(
                    cat,
                    "dialogs.settings.proofingCatalogInstalledBundle",
                    &[
                        ("name", spec.display_name),
                        ("languages", &lang_str),
                        ("count", &count_fmt),
                    ],
                )
            }
            DownloadedPackPayload::Thesaurus { language, dat, .. } => {
                let count =
                    install_and_persist_user_thesaurus_bytes(profile, &language, &dat, session)
                        .map_err(|e| e.to_string())?;
                let count_str = count.to_string();
                fmt_key(
                    cat,
                    "dialogs.settings.proofingCatalogInstalledThes",
                    &[("name", spec.display_name), ("count", &count_str)],
                )
            }
        };
        self.refresh_dictionary_packs(session);
        if spec.kind == PackKind::DictionaryBundle {
            if self.is_catalog_pack_installed(spec) {
                self.bundle_selected_languages.remove(spec.id);
                if self.expanded_bundle_id.as_deref() == Some(spec.id) {
                    self.expanded_bundle_id = None;
                }
            } else {
                let remaining = default_bundle_selection(self, spec);
                self.bundle_selected_languages
                    .insert(spec.id.to_owned(), remaining);
            }
        }
        self.pack_download_status = Some(Ok(msg.clone()));
        self.validation_error = None;
        Ok(msg)
    }

    /// Removes a downloaded extended dictionary or thesaurus pack and refreshes active lists.
    pub fn remove_extended_pack(
        &mut self,
        profile: &ProfilePaths,
        spec: &DownloadablePackSpec,
        session: &mut EditorSession,
        cat: &Catalog,
    ) -> Result<bool, String> {
        let tag = LanguageTag::parse(spec.language);
        let removed = match spec.kind {
            PackKind::Dictionary => remove_and_delete_user_dictionary(profile, &tag, session)
                .map_err(|e| e.to_string())?,
            PackKind::DictionaryBundle => {
                let tags: Vec<LanguageTag> = spec
                    .members
                    .iter()
                    .map(|m| LanguageTag::parse(m.language))
                    .collect();
                remove_and_delete_user_dictionary_bundle(profile, &tags, session)
                    .map_err(|e| e.to_string())?
                    > 0
            }
            PackKind::Thesaurus => remove_and_delete_user_thesaurus(profile, &tag, session)
                .map_err(|e| e.to_string())?,
        };
        self.refresh_dictionary_packs(session);
        if spec.kind == PackKind::DictionaryBundle {
            self.bundle_selected_languages.remove(spec.id);
        }
        if removed {
            let msg = fmt_key(
                cat,
                "dialogs.settings.proofingCatalogRemoved",
                &[("name", spec.display_name)],
            );
            self.pack_download_status = Some(Ok(msg));
        }
        self.validation_error = None;
        Ok(removed)
    }

    /// Installs a user Hunspell `.aff`/`.dic` dictionary pack and persists it under `<profile>/dictionaries/`.
    pub fn install_dictionary_pair(
        &mut self,
        profile: &ProfilePaths,
        language: &LanguageTag,
        aff_path: &std::path::Path,
        dic_path: &std::path::Path,
        session: &mut EditorSession,
    ) -> Result<DictionaryPackInfo, String> {
        let info =
            install_and_persist_user_dictionary(profile, language, aff_path, dic_path, session)
                .map_err(|e| e.to_string())?;
        self.refresh_dictionary_packs(session);
        self.dictionary_install_guidance = None;
        self.validation_error = None;
        Ok(info)
    }

    /// Removes a user-installed dictionary pack from `session` and `<profile>/dictionaries/`.
    pub fn remove_dictionary_pack(
        &mut self,
        profile: &ProfilePaths,
        language: &str,
        session: &mut EditorSession,
    ) -> Result<bool, String> {
        let tag = LanguageTag::parse(language);
        let removed =
            remove_and_delete_user_dictionary(profile, &tag, session).map_err(|e| e.to_string())?;
        self.refresh_dictionary_packs(session);
        self.dictionary_install_guidance = None;
        self.validation_error = None;
        Ok(removed)
    }

    /// Enables or disables a single built-in grammar/style rule identifier.
    pub fn toggle_proofing_rule(&mut self, rule_id: &str, enabled: bool) {
        let trimmed = rule_id.trim();
        if trimmed.is_empty() {
            return;
        }
        if enabled {
            self.proofing_rules.disabled_rules.remove(trimmed);
        } else {
            self.proofing_rules
                .disabled_rules
                .insert(trimmed.to_owned());
        }
        self.validation_error = None;
    }

    fn parse_languagetool_config_raw(&self, cat: &Catalog) -> Result<LanguageToolConfig, String> {
        let raw_timeout = eval_integer_usize(&self.languagetool_timeout_ms_text)
            .map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
        let timeout_ms = u32::try_from(raw_timeout)
            .map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
        if !(LanguageToolConfig::MIN_TIMEOUT_MS..=LanguageToolConfig::MAX_TIMEOUT_MS)
            .contains(&timeout_ms)
        {
            return Err(fmt_key(
                cat,
                "dialogs.validation.outOfRange",
                &[
                    ("min", &LanguageToolConfig::MIN_TIMEOUT_MS.to_string()),
                    ("max", &LanguageToolConfig::MAX_TIMEOUT_MS.to_string()),
                ],
            ));
        }
        let cfg = LanguageToolConfig {
            enabled: self.languagetool_enabled,
            endpoint: self.languagetool_endpoint.trim().to_owned(),
            allow_remote: self.languagetool_allow_remote,
            timeout_ms,
        };
        cfg.validate().map_err(|e| e.to_string())?;
        Ok(cfg)
    }

    /// Parses and validates the staged [`LanguageToolConfig`].
    pub fn build_languagetool_config(&self, cat: &Catalog) -> Result<LanguageToolConfig, String> {
        let cfg = self.parse_languagetool_config_raw(cat)?;
        if cfg.enabled {
            validate_languagetool_endpoint(&cfg).map_err(|e| e.to_string())?;
        }
        Ok(cfg)
    }

    /// Tests connectivity to the staged LanguageTool endpoint using `transport`.
    pub fn test_languagetool_connection_with(
        &mut self,
        transport: &dyn LanguageToolTransport,
        cat: &Catalog,
    ) -> Result<String, String> {
        let mut cfg = match self.parse_languagetool_config_raw(cat) {
            Ok(cfg) => cfg,
            Err(err) => {
                self.languagetool_test_status = Some(Err(err.clone()));
                return Err(err);
            }
        };
        cfg.enabled = true;
        if let Err(err) = validate_languagetool_endpoint(&cfg) {
            let msg = fmt_key(
                cat,
                "dialogs.settings.proofingLtInvalidEndpoint",
                &[("reason", &err.to_string())],
            );
            self.languagetool_test_status = Some(Err(msg.clone()));
            return Err(msg);
        }
        let outcome = run_languagetool_connection_probe(transport, &cfg, cat);
        self.languagetool_test_status = Some(outcome.clone());
        outcome
    }

    /// Produces canonical session commands plus host-only preference updates.
    pub fn build_commands_and_changes(
        &self,
        cat: &Catalog,
    ) -> Result<(Vec<CommandRequest>, SettingsHostChanges), String> {
        let scale = parse_ui_scale_pct(&self.ui_scale_pct_text, cat)?;
        let grid_pt = parse_grid_pt(&self.grid_spacing_pt_text, cat)?;
        let base_pt = parse_grid_pt(&self.baseline_step_pt_text, cat)?;
        let lt_cfg = self.build_languagetool_config(cat)?;

        let chrome_str = match self.chrome_mode {
            ChromeMode::ModernRibbon => "modernRibbon",
            ChromeMode::ClassicMenus => "classicMenus",
        };
        let theme_str = match self.theme {
            UiThemePreference::System => "system",
            UiThemePreference::Light => "light",
            UiThemePreference::Dark => "dark",
            UiThemePreference::HighContrastDark => "highContrastDark",
        };

        // Note: `view.set_locale` resets `direction_override`, so always apply `view.direction` after it.
        let trimmed_author = self.reviewer_author.trim();
        if !trimmed_author.is_empty() {
            AuthorIdentity::new(trimmed_author, None).map_err(|e| e.to_string())?;
        }
        let mut cmds = vec![
            cmd_req("view.chrome_mode", json!({ "mode": chrome_str })),
            cmd_req(
                "view.set_locale",
                json!({ "locale": self.locale.bcp47_tag() }),
            ),
            cmd_req(
                "view.direction",
                json!({ "direction": self.direction.as_cmd_str() }),
            ),
            cmd_req("view.setTheme", json!({ "theme": theme_str })),
            cmd_req(
                "view.toggleDarkCanvas",
                json!({ "darkCanvas": self.dark_canvas }),
            ),
            cmd_req(
                "view.toggleRibbonCollapsed",
                json!({ "collapsed": self.ribbon_collapsed }),
            ),
            cmd_req("view.setUiScale", json!({ "scale": scale })),
            cmd_req(
                "view.setGridConfig",
                json!({ "gridSpacingPt": grid_pt, "baselineStepPt": base_pt }),
            ),
            cmd_req(
                "view.toggleGridlines",
                json!({ "showGridlines": self.show_gridlines }),
            ),
            cmd_req(
                "view.toggleSnapToGrid",
                json!({ "snapToGrid": self.snap_to_grid }),
            ),
            cmd_req(
                "view.toggleBaselineGrid",
                json!({ "showBaselineGrid": self.show_baseline_grid }),
            ),
            cmd_req(
                "view.toggleBoundaries",
                json!({ "showBoundaries": self.show_boundaries }),
            ),
            cmd_req(
                "view.toggleStyleSpotlight",
                json!({ "showStyleSpotlight": self.show_style_spotlight }),
            ),
            cmd_req(
                "view.toggleLanguageTags",
                json!({ "showLanguageTags": self.show_language_tags }),
            ),
        ];
        let disabled_rules: Vec<&str> = self
            .proofing_rules
            .disabled_rules
            .iter()
            .map(String::as_str)
            .collect();
        cmds.push(cmd_req(
            "proof.setGrammarConfig",
            json!({
                "checkSpelling": self.proofing_rules.check_spelling,
                "checkGrammar": self.proofing_rules.check_grammar,
                "checkStyle": self.proofing_rules.check_style,
                "disabledRules": disabled_rules,
                "languageTool": {
                    "enabled": lt_cfg.enabled,
                    "endpoint": lt_cfg.endpoint,
                    "allowRemote": lt_cfg.allow_remote,
                    "timeoutMs": lt_cfg.timeout_ms,
                },
            }),
        ));
        if self.composer_mode != self.initial_composer_mode {
            let mode_str = match self.composer_mode {
                ParagraphComposerMode::Greedy => "greedy",
                ParagraphComposerMode::MultiLine => "multiLine",
            };
            cmds.push(cmd_req(
                "doc.setParagraphComposer",
                json!({ "mode": mode_str }),
            ));
        }
        Ok((cmds, self.host_changes()))
    }
}

/// Persists [`SettingsHostChanges`] into `DocumentWindowState` (pure state transition without GPUI).
pub(super) fn apply_settings_changes_to_state(
    state: &mut DocumentWindowState,
    changes: &SettingsHostChanges,
) {
    state.settings.show_start_screen = changes.show_start_screen;
    state.settings.suppress_master_doc_conversion_prompt = !changes.offer_master_doc_conversion;
    state.settings.auto_save_interval = changes.auto_save_interval;
    state.measurement_system = changes.measurement_system;
    state.settings.measurement_system = Some(changes.measurement_system);
    state.chrome.qat_slots = sanitize_qat_slots(&changes.qat_slots);
    crate::ui::toolbar_layout::sync_qat_into_toolbar_layouts(
        &state.chrome.qat_slots,
        &mut state.chrome.toolbar_layouts,
    );
    state.settings.reviewer_author = changes.reviewer_author.clone();
    state.settings.custom_shortcuts = changes.custom_shortcuts.sanitized();
    state.settings.proofing_rules = changes.proofing_rules.clone();
    state.settings.languagetool = changes.languagetool.clone();
    state.chrome.feature_visibility = changes.feature_visibility;
    state.settings.feature_visibility = changes.feature_visibility;
    state.reconcile_hidden_features();
    let author_name = changes
        .reviewer_author
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| "Author".to_owned(), ToOwned::to_owned);
    if let Ok(identity) = AuthorIdentity::new(author_name, None) {
        state.session.set_author(identity);
    }
    state.sync_chrome_from_session();
    let _ = state.sync_and_persist_settings();
}

/// Synchronizes GPUI layout direction, theme, UI scale, and visual caches after Settings commit.
pub(super) fn sync_workspace_after_settings_commit(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    ws.sync_layout_direction(cx);
    let pref = ws.state.session.ui_theme_preference();
    if ws.last_applied_theme != Some(pref) {
        ws.last_applied_theme = Some(pref);
        ws.last_applied_ui_scale = None;
        crate::ui::theme::apply_ui_theme_preference(pref, cx);
    }
    ws.sync_ui_scale(window, cx);
    ws.invalidate_visual_settings_caches();
    ws.restart_auto_save_task(cx);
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

/// Populates a `PopupMenu` with an interactive `10 × 8` table grid plus `"Insert Table…"`.
pub fn populate_table_grid_popup_menu(
    menu: PopupMenu,
    enabled: bool,
    cat: &Catalog,
    dispatch: SlotDispatcher,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let grid_state = Rc::new(Cell::new(TableGridPickerState::default()));
    let clicked_cell = Rc::new(Cell::new(None::<(usize, usize)>));
    let menu_weak = cx.entity().downgrade();
    let loc = cat.locale();
    let grid_render = Rc::clone(&grid_state);
    let clicked_render = Rc::clone(&clicked_cell);
    let grid_click = Rc::clone(&grid_state);
    let clicked_click = Rc::clone(&clicked_cell);
    let d_grid = dispatch.clone();
    let d_more = dispatch;
    let more_label = cat.translate("dialogs.insertTable.moreAction");

    menu.item(
        PopupMenuItem::element(move |_, cx| {
            render_table_grid_element(
                catalog(loc),
                Rc::clone(&grid_render),
                Rc::clone(&clicked_render),
                menu_weak.clone(),
                enabled,
                cx,
            )
        })
        .disabled(!enabled)
        .on_click(move |_, win, app| {
            let cell = clicked_click.take().or_else(|| grid_click.get().hovered);
            if let Some((rows, cols)) = cell
                && let Some(payload) = TableGridPickerState::insert_payload(rows, cols)
            {
                d_grid("insert.table", Some(payload), win, app);
            }
        }),
    )
    .separator()
    .item(
        PopupMenuItem::new(more_label)
            .icon(lucide_15_icon(IconName::Table))
            .disabled(!enabled)
            .on_click(move |_, win, app| {
                d_more("insert.table", Some(json!({ "dialog": true })), win, app);
            }),
    )
}

fn render_table_grid_element(
    cat: &Catalog,
    grid_state: Rc<Cell<TableGridPickerState>>,
    clicked_cell: Rc<Cell<Option<(usize, usize)>>>,
    menu_weak: WeakEntity<PopupMenu>,
    enabled: bool,
    cx: &App,
) -> AnyElement {
    let cur = grid_state.get();
    let caption = cur.caption(cat);
    let hovered_cell = cur.hovered;

    let mut container = v_flex().gap_1p5().p_1().child(
        div()
            .text_xs()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().foreground)
            .child(caption),
    );
    for row in 1..=TABLE_GRID_MAX_ROWS {
        let mut row_el = h_flex().flex_row_dir(cx).gap(px(2.0));
        for col in 1..=TABLE_GRID_MAX_COLS {
            let active = hovered_cell.is_some_and(|(hr, hc)| row <= hr && col <= hc);
            let gs = Rc::clone(&grid_state);
            let mw = menu_weak.clone();
            let cc = Rc::clone(&clicked_cell);
            let bg = if active {
                cx.theme().primary.opacity(0.28)
            } else {
                cx.theme().background
            };
            let border = if active {
                cx.theme().primary
            } else {
                cx.theme().border
            };
            row_el = row_el.child(
                div()
                    .id(SharedString::from(format!("tbl-cell-{row}-{col}")))
                    .w(px(16.0))
                    .h(px(16.0))
                    .rounded(px(2.0))
                    .border_1()
                    .border_color(border)
                    .bg(bg)
                    .when(enabled, |el| {
                        el.cursor_pointer()
                            .on_hover(move |is_hovered, _, app| {
                                if *is_hovered {
                                    let mut next = gs.get();
                                    next.hover(row, col);
                                    gs.set(next);
                                    let _ = mw.update(app, |_, menu_cx| menu_cx.notify());
                                }
                            })
                            .on_mouse_down(MouseButton::Left, move |_, _, _| {
                                cc.set(Some((row, col)));
                            })
                    }),
            );
        }
        container = container.child(row_el);
    }
    container.into_any_element()
}

// --- Settings Dialog Builder ---

pub(super) fn build_settings_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.settings;
    let mut rail = v_flex().w(px(168.0)).gap_1().pr_2();
    for tab in SettingsTab::ALL {
        let w = weak.clone();
        let active = st.tab == tab;
        rail = rail.child(
            Button::new(SharedString::from(format!("settings-tab-{tab:?}")))
                .icon(lucide_15_icon(tab.icon()))
                .label(cat.translate(tab.label_key()))
                .small()
                .w_full()
                .justify_start()
                .when(active, |b| b.primary())
                .when(!active, |b| b.ghost())
                .on_click(move |_, _, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.settings.tab = tab;
                        view.dialog_host.settings.capturing_shortcut = false;
                        view.dialog_host.settings.pending_conflict = None;
                        view.dialog_host.settings.validation_error = None;
                        cx.notify();
                    });
                }),
        );
    }

    let tab_body = match st.tab {
        SettingsTab::General => build_settings_general_tab(st, &weak, cat, cx),
        SettingsTab::Appearance => build_settings_appearance_tab(ws, &weak, cat, cx),
        SettingsTab::Editing => build_settings_editing_tab(ws, &weak, cat, cx),
        SettingsTab::Proofing => build_settings_proofing_tab(ws, &weak, cat, cx),
        SettingsTab::Keyboard => build_settings_keyboard_tab(ws, &weak, cat, cx),
        SettingsTab::FileAssociations => build_settings_file_associations_tab(st, &weak, cat, cx),
        SettingsTab::Features => build_settings_features_tab(st, &weak, cat, cx),
    };

    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .min_w_0()
            .items_stretch()
            .gap_4()
            .child(rail.flex_shrink_0())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(0.0))
                    .border_l_1()
                    .border_color(cx.theme().border)
                    .child(
                        v_flex()
                            .id("settings-tab-scroll")
                            .size_full()
                            .overflow_y_scrollbar()
                            .pl_4()
                            .pt(px(2.0))
                            .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
                            .pb_2()
                            .gap_2()
                            .children(tab_body),
                    ),
            )
            .into_any_element(),
    );

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                super::confirm_and_close_dialog(view, ActiveDialog::Settings, window, cx);
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn build_settings_general_tab(
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let w_start = weak.clone();
    let start_cb = render_checkbox_line(
        "settings-start-screen",
        cat.translate("dialogs.settings.showStartScreen"),
        st.show_start_screen,
        move |checked, _, app| {
            let _ = w_start.update(app, |v, cx| {
                v.dialog_host.settings.show_start_screen = *checked;
                cx.notify();
            });
        },
    );

    let w_master_offer = weak.clone();
    let master_offer_cb = render_checkbox_line(
        "settings-offer-master-conversion",
        cat.translate("dialogs.settings.offerMasterDocConversion"),
        st.offer_master_doc_conversion,
        move |checked, _, app| {
            let _ = w_master_offer.update(app, |v, cx| {
                v.dialog_host.settings.offer_master_doc_conversion = *checked;
                cx.notify();
            });
        },
    );

    let chrome_opts = [
        (
            ChromeMode::ModernRibbon,
            cat.translate("desktop.chromeModeModern"),
        ),
        (
            ChromeMode::ClassicMenus,
            cat.translate("desktop.chromeModeClassic"),
        ),
    ];
    let w_chrome = weak.clone();
    let chrome_row = render_radio_selector(
        "settings-chrome-radio",
        &chrome_opts,
        st.chrome_mode,
        true,
        move |mode, _, app| {
            let _ = w_chrome.update(app, |v, cx| {
                v.dialog_host.settings.chrome_mode = mode;
                cx.notify();
            });
        },
        cx,
    );

    let unit_opts = [
        (
            MeasurementSystem::Metric,
            cat.translate("dialogs.settings.measurementMetric"),
        ),
        (
            MeasurementSystem::Imperial,
            cat.translate("dialogs.settings.measurementImperial"),
        ),
    ];
    let w_unit = weak.clone();
    let unit_row = render_radio_selector(
        "settings-unit-radio",
        &unit_opts,
        st.measurement_system,
        true,
        move |sys, _, app| {
            let _ = w_unit.update(app, |v, cx| {
                v.dialog_host.settings.measurement_system = sys;
                cx.notify();
            });
        },
        cx,
    );

    let dir_opts = [
        DirectionChoice::Auto,
        DirectionChoice::Ltr,
        DirectionChoice::Rtl,
    ]
    .map(|dir| (dir, cat.translate(dir.label_key())));
    let w_dir = weak.clone();
    let dir_row = render_radio_selector(
        "settings-dir-radio",
        &dir_opts,
        st.direction,
        true,
        move |dir, _, app| {
            let _ = w_dir.update(app, |v, cx| {
                v.dialog_host.settings.direction = dir;
                cx.notify();
            });
        },
        cx,
    );

    let lang_opts: Vec<(Locale, String)> = Locale::ALL
        .iter()
        .map(|&loc| (loc, locale_display_name(loc).to_owned()))
        .collect();
    let w_lang = weak.clone();
    let lang_row = render_dropdown_selector(
        "settings-lang-dd",
        &lang_opts,
        st.locale,
        220.0,
        move |loc, _, app| {
            let _ = w_lang.update(app, |v, cx| {
                v.dialog_host.settings.locale = loc;
                v.dialog_host.settings.direction = DirectionChoice::Auto;
                cx.notify();
            });
        },
        cx,
    );

    let auto_save_opts: Vec<(AutoSaveInterval, String)> = AutoSaveInterval::ALL
        .iter()
        .map(|&interval| (interval, cat.translate(interval.label_key())))
        .collect();
    let w_autosave = weak.clone();
    let auto_save_row = render_dropdown_selector(
        "settings-autosave-dd",
        &auto_save_opts,
        st.auto_save_interval,
        200.0,
        move |interval, _, app| {
            let _ = w_autosave.update(app, |v, cx| {
                v.dialog_host.settings.auto_save_interval = interval;
                cx.notify();
            });
        },
        cx,
    );

    let mut items = vec![
        section_heading(cat.translate("dialogs.settings.generalTab"), cx),
        start_cb,
        master_offer_cb,
        form_row(
            cat.translate("dialogs.settings.autoSaveInterval"),
            auto_save_row,
            cx,
        ),
        form_row(cat.translate("dialogs.settings.chromeMode"), chrome_row, cx),
        form_row(
            cat.translate("dialogs.settings.measurementUnit"),
            unit_row,
            cx,
        ),
    ];
    let show_direction = st
        .feature_visibility
        .is_enabled(FeatureGroup::MultiLanguage)
        || st.direction == DirectionChoice::Rtl
        || st.locale.direction() == TextDirection::Rtl;
    if show_direction {
        items.push(form_row(
            cat.translate("dialogs.settings.interfaceDirection"),
            dir_row,
            cx,
        ));
    }
    items.push(form_row(
        cat.translate("desktop.interfaceLanguage"),
        lang_row,
        cx,
    ));
    items
}

fn build_settings_appearance_tab(
    ws: &AppWorkspaceView,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let st = &ws.dialog_host.settings;
    let theme_opts = [
        (UiThemePreference::System, cat.translate("view.themeSystem")),
        (UiThemePreference::Light, cat.translate("view.themeLight")),
        (UiThemePreference::Dark, cat.translate("view.themeDark")),
        (
            UiThemePreference::HighContrastDark,
            cat.translate("view.themeHighContrastDark"),
        ),
    ];
    let w_theme = weak.clone();
    let theme_row = render_dropdown_selector(
        "settings-theme-dd",
        &theme_opts,
        st.theme,
        220.0,
        move |pref, _, app| {
            let _ = w_theme.update(app, |v, cx| {
                v.dialog_host.settings.theme = pref;
                cx.notify();
            });
        },
        cx,
    );

    let w_dark = weak.clone();
    let dark_cb = render_checkbox_line(
        "settings-dark-canvas",
        cat.translate("dialogs.settings.darkCanvas"),
        st.dark_canvas,
        move |checked, _, app| {
            let _ = w_dark.update(app, |v, cx| {
                v.dialog_host.settings.dark_canvas = *checked;
                cx.notify();
            });
        },
    );

    let w_ribbon = weak.clone();
    let ribbon_cb = render_checkbox_line(
        "settings-ribbon-collapsed",
        cat.translate("view.ribbonCollapsed"),
        st.ribbon_collapsed,
        move |checked, _, app| {
            let _ = w_ribbon.update(app, |v, cx| {
                v.dialog_host.settings.ribbon_collapsed = *checked;
                cx.notify();
            });
        },
    );

    let stepper = render_numeric_stepper(
        &ws.dialog_host,
        weak.clone(),
        NumericStepperConfig {
            key: "settings.ui_scale",
            kind: StepperValueKind::Percent {
                step: 5.0,
                min: 75.0,
                max: 200.0,
            },
            system: st.measurement_system,
            width_px: 136.0,
            cat,
        },
        cx,
    );
    let scale_labels: Vec<String> = [75, 100, 125, 150, 200]
        .into_iter()
        .map(|pct| format!("{pct}%"))
        .collect();
    let selected_scale_idx = scale_labels
        .iter()
        .position(|label| st.ui_scale_pct_text.trim() == label);
    let scale_labels_cb = scale_labels.clone();
    let w_scale = weak.clone();
    let preset_row = h_flex()
        .flex_row_dir(cx)
        .child(render_dropdown_index_selector(
            "settings-scale-dd",
            &scale_labels,
            selected_scale_idx,
            140.0,
            move |idx, window, app| {
                if let Some(val) = scale_labels_cb.get(idx) {
                    let _ = w_scale.update(app, |v, cx| {
                        v.dialog_host.settings.ui_scale_pct_text = val.clone();
                        v.dialog_host
                            .set_input_text("settings.ui_scale", val, window, cx);
                        v.dialog_host.settings.validation_error = None;
                        cx.notify();
                    });
                }
            },
            cx,
        ));

    vec![
        section_heading(cat.translate("dialogs.settings.appearanceTab"), cx),
        form_row(cat.translate("view.theme"), theme_row, cx),
        dark_cb,
        ribbon_cb,
        form_row(cat.translate("view.uiScale"), stepper, cx),
        preset_row.into_any_element(),
    ]
}

fn build_settings_editing_tab(
    ws: &AppWorkspaceView,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let st = &ws.dialog_host.settings;
    let host = &ws.dialog_host;

    let grid_spacing_row = form_row(
        cat.translate("dialogs.settings.gridSpacingPt"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "settings.grid_spacing",
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 2.0,
                    min_pt: f64::from(GridConfig::MIN_SPACING_PT),
                    max_pt: f64::from(GridConfig::MAX_SPACING_PT),
                },
                system: st.measurement_system,
                width_px: 150.0,
                cat,
            },
            cx,
        ),
        cx,
    );
    let baseline_step_row = form_row(
        cat.translate("dialogs.settings.baselineStepPt"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "settings.baseline_step",
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 2.0,
                    min_pt: f64::from(GridConfig::MIN_SPACING_PT),
                    max_pt: f64::from(GridConfig::MAX_SPACING_PT),
                },
                system: st.measurement_system,
                width_px: 150.0,
                cat,
            },
            cx,
        ),
        cx,
    );

    let w1 = weak.clone();
    let w2 = weak.clone();
    let w3 = weak.clone();
    let w4 = weak.clone();
    let w5 = weak.clone();
    let w_reset = weak.clone();

    let mut qat_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .w_full()
        .min_w_0()
        .gap_1p5();
    for slot_id in QAT_CUSTOMIZABLE_SLOTS
        .iter()
        .copied()
        .filter(|id| st.feature_visibility.is_slot_visible(id))
    {
        let label = slot_descriptor(slot_id)
            .map(|d| cat.translate(d.label_key))
            .unwrap_or_else(|| (*slot_id).to_owned());
        let active = st.qat_slots.iter().any(|s| s == slot_id);
        let w = weak.clone();
        qat_row = qat_row.child(
            option_pill(
                SharedString::from(format!("settings-qat-{slot_id}")),
                label,
                active,
                cx,
            )
            .icon(lucide_15_icon(slot_icon(slot_id)))
            .on_click(move |_, _, app| {
                let _ = w.update(app, |v, cx| {
                    v.dialog_host.settings.toggle_qat_slot(slot_id);
                    cx.notify();
                });
            }),
        );
    }

    let show_grid_controls = st
        .feature_visibility
        .is_enabled(FeatureGroup::ShapesAndObjects)
        || st
            .feature_visibility
            .is_enabled(FeatureGroup::DesktopPublishing);
    let mut items = vec![section_heading(
        cat.translate("dialogs.settings.editingTab"),
        cx,
    )];
    if show_grid_controls {
        items.push(grid_spacing_row);
        items.push(baseline_step_row);
        items.push(render_checkbox_line(
            "settings-gridlines",
            cat.translate("view.gridlines"),
            st.show_gridlines,
            move |checked, _, app| {
                let _ = w1.update(app, |v, cx| {
                    v.dialog_host.settings.show_gridlines = *checked;
                    cx.notify();
                });
            },
        ));
        items.push(render_checkbox_line(
            "settings-snap-grid",
            cat.translate("view.snapToGrid"),
            st.snap_to_grid,
            move |checked, _, app| {
                let _ = w2.update(app, |v, cx| {
                    v.dialog_host.settings.snap_to_grid = *checked;
                    cx.notify();
                });
            },
        ));
        items.push(render_checkbox_line(
            "settings-baseline-grid",
            cat.translate("view.baselineGrid"),
            st.show_baseline_grid,
            move |checked, _, app| {
                let _ = w3.update(app, |v, cx| {
                    v.dialog_host.settings.show_baseline_grid = *checked;
                    cx.notify();
                });
            },
        ));
    }
    items.push(render_checkbox_line(
        "settings-boundaries",
        cat.translate("view.boundaries"),
        st.show_boundaries,
        move |checked, _, app| {
            let _ = w4.update(app, |v, cx| {
                v.dialog_host.settings.show_boundaries = *checked;
                cx.notify();
            });
        },
    ));
    if st
        .feature_visibility
        .is_enabled(FeatureGroup::StylesAndTemplates)
    {
        items.push(render_checkbox_line(
            "settings-spotlight",
            cat.translate("view.styleSpotlight"),
            st.show_style_spotlight,
            move |checked, _, app| {
                let _ = w5.update(app, |v, cx| {
                    v.dialog_host.settings.show_style_spotlight = *checked;
                    cx.notify();
                });
            },
        ));
    }
    if st
        .feature_visibility
        .is_enabled(FeatureGroup::MultiLanguage)
    {
        let w_lang_tags = weak.clone();
        items.push(render_checkbox_line(
            "settings-language-tags",
            cat.translate("view.languageTags"),
            st.show_language_tags,
            move |checked, _, app| {
                let _ = w_lang_tags.update(app, |v, cx| {
                    v.dialog_host.settings.show_language_tags = *checked;
                    cx.notify();
                });
            },
        ));
        items.push(form_row(
            cat.translate("composer.mode"),
            build_settings_composer_pills(st, weak.clone(), cat, cx),
            cx,
        ));
    }
    items.push(section_heading(cat.translate("qat.title"), cx));
    items.push(qat_row.into_any_element());
    items.push(
        Button::new("settings-qat-reset")
            .icon(lucide_15_icon(IconName::RotateCcw))
            .label(cat.translate("qat.resetDefaults"))
            .small()
            .outline()
            .on_click(move |_, _, app| {
                let _ = w_reset.update(app, |v, cx| {
                    v.dialog_host.settings.qat_slots = default_qat_slots();
                    cx.notify();
                });
            })
            .into_any_element(),
    );
    items
}

fn build_settings_composer_pills(
    st: &SettingsDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let items = [
        (
            ParagraphComposerMode::Greedy,
            cat.translate("composer.greedy"),
        ),
        (
            ParagraphComposerMode::MultiLine,
            cat.translate("composer.multiLine"),
        ),
    ];
    let disabled = [!st.composer_editable, !st.composer_editable];
    render_radio_selector_with_disabled(
        "settings-composer-radio",
        &items,
        st.composer_mode,
        true,
        &disabled,
        move |mode, _, app| {
            let _ = weak.update(app, |v, cx| {
                v.dialog_host.settings.composer_mode = mode;
                cx.notify();
            });
        },
        cx,
    )
}

fn build_settings_proofing_tab(
    ws: &AppWorkspaceView,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let st = &ws.dialog_host.settings;
    let host = &ws.dialog_host;
    let mut left_items = Vec::new();
    if st.feature_visibility.is_enabled(FeatureGroup::Reviewing) {
        left_items.push(form_row(
            cat.translate("dialogs.settings.authorName"),
            input_control_full_width(host, "settings.author"),
            cx,
        ));
    }
    if st
        .feature_visibility
        .is_enabled(FeatureGroup::MultiLanguage)
    {
        build_settings_dictionaries_section(&mut left_items, st, weak, cat, cx);
    }
    build_settings_custom_dict_section(&mut left_items, st, host, weak, cat, cx);

    let mut right_items = Vec::new();
    build_settings_grammar_rules_section(&mut right_items, st, weak, cat, cx);
    build_settings_languagetool_section(&mut right_items, st, host, weak, cat, cx);

    vec![
        section_heading(cat.translate("dialogs.settings.proofingTab"), cx),
        h_flex()
            .flex_row_dir(cx)
            .w_full()
            .min_w_0()
            .items_start()
            .gap_4()
            .child(v_flex().flex_1().min_w_0().gap_2().children(left_items))
            .child(v_flex().flex_1().min_w_0().gap_2().children(right_items))
            .into_any_element(),
    ]
}

fn build_settings_dictionaries_section(
    items: &mut Vec<AnyElement>,
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) {
    let w_install = weak.clone();
    let w_catalog = weak.clone();
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .justify_between()
            .items_center()
            .flex_wrap()
            .gap_1p5()
            .pt_1p5()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("dialogs.settings.proofingDictionariesHeading")),
            )
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .items_center()
                    .gap_1p5()
                    .child(
                        Button::new("settings-toggle-pack-catalog")
                            .small()
                            .when(st.pack_catalog_open, |b| b.primary())
                            .when(!st.pack_catalog_open, |b| b.outline())
                            .icon(lucide_15_icon(IconName::Download))
                            .label(cat.translate("dialogs.settings.proofingDownloadPacks"))
                            .on_click(move |_, _, app| {
                                let _ = w_catalog.update(app, |view, cx| {
                                    view.dialog_host.settings.pack_catalog_open =
                                        !view.dialog_host.settings.pack_catalog_open;
                                    cx.notify();
                                });
                            }),
                    )
                    .child(
                        Button::new("settings-install-dict-pack")
                            .small()
                            .outline()
                            .icon(lucide_15_icon(IconName::Plus))
                            .label(cat.translate("dialogs.settings.proofingInstallDict"))
                            .on_click(move |_, window, app| {
                                let _ = w_install.update(app, |view, cx| {
                                    view.dialog_host.settings.pending_install_aff_path = None;
                                    view.dialog_host.settings.dictionary_install_guidance = None;
                                    view.open_native_file_dialog(
                                        FileDialogKind::InstallDictionary,
                                        window,
                                        cx,
                                    );
                                });
                            }),
                    ),
            )
            .into_any_element(),
    );
    if let Some(guidance) = st
        .dictionary_install_guidance
        .as_deref()
        .filter(|s| !s.is_empty())
    {
        items.push(
            div()
                .text_xs()
                .px_2p5()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().primary)
                .text_color(cx.theme().foreground)
                .child(guidance.to_owned())
                .into_any_element(),
        );
    }

    let mut list = v_flex()
        .w_full()
        .max_h(px(110.0))
        .overflow_y_scrollbar()
        .p_2()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1();
    for (idx, pack) in st.dictionary_packs.iter().enumerate() {
        list = list.child(render_dictionary_pack_row(idx, pack, weak, cat, cx));
    }
    items.push(
        div()
            .w_full()
            .min_w_0()
            .max_h(px(110.0))
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .overflow_hidden()
            .child(list)
            .into_any_element(),
    );

    if st.pack_catalog_open {
        build_extended_pack_catalog_panel(items, st, weak, cat, cx);
    }
}

fn format_catalog_size(cat: &Catalog, approx_size_kb: u32) -> String {
    if approx_size_kb >= 1024 {
        let mb = (f64::from(approx_size_kb) / 1024.0 * 10.0).round() / 10.0;
        let size_str = format!("{mb:.1}");
        fmt_key(cat, "dialogs.settings.proofingCatalogSizeMb", &[("size", &size_str)])
    } else {
        let size_str = approx_size_kb.to_string();
        fmt_key(cat, "dialogs.settings.proofingCatalogSizeKb", &[("size", &size_str)])
    }
}

fn build_extended_pack_catalog_panel(
    items: &mut Vec<AnyElement>,
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) {
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .justify_between()
            .items_center()
            .flex_wrap()
            .gap_1p5()
            .pt_1()
            .child(
                div()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("dialogs.settings.proofingCatalogHeading")),
            )
            .child(render_catalog_filter_bar(st.pack_catalog_filter, weak, cat, cx))
            .into_any_element(),
    );

    if let Some(status) = &st.pack_download_status {
        let (msg, is_err) = match status {
            Ok(ok) => (ok.as_str(), false),
            Err(err) => (err.as_str(), true),
        };
        items.push(
            div()
                .text_xs()
                .px_2p5()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(if is_err {
                    cx.theme().danger
                } else {
                    cx.theme().primary
                })
                .text_color(cx.theme().foreground)
                .child(msg.to_owned())
                .into_any_element(),
        );
    }

    let mut list = v_flex()
        .w_full()
        .max_h(px(180.0))
        .overflow_y_scrollbar()
        .p_2()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1p5();
    for (idx, spec) in st.filtered_catalog_packs().into_iter().enumerate() {
        list = list.child(render_catalog_pack_row(idx, spec, st, weak, cat, cx));
    }
    items.push(
        div()
            .w_full()
            .min_w_0()
            .max_h(px(180.0))
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .overflow_hidden()
            .child(list)
            .into_any_element(),
    );

    if let Some(expanded_id) = &st.expanded_bundle_id
        && let Some(bundle_spec) = st
            .filtered_catalog_packs()
            .into_iter()
            .find(|s| s.id == expanded_id && s.kind == PackKind::DictionaryBundle)
    {
        items.push(render_bundle_member_picker_panel(
            bundle_spec,
            st,
            weak,
            cat,
            cx,
        ));
    }
}

fn default_bundle_selection(
    st: &SettingsDialogState,
    spec: &DownloadablePackSpec,
) -> BTreeSet<String> {
    let uninstalled: BTreeSet<String> = spec
        .members
        .iter()
        .filter(|m| !st.is_user_dictionary_installed(m.language))
        .map(|m| m.language.to_owned())
        .collect();
    if uninstalled.is_empty() {
        spec.members
            .iter()
            .map(|m| m.language.to_owned())
            .collect()
    } else {
        uninstalled
    }
}

fn render_catalog_filter_bar(
    active: PackCatalogFilter,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let filters = [
        (
            "settings-catalog-filter-all",
            PackCatalogFilter::All,
            cat.translate("dialogs.settings.proofingCatalogAll"),
        ),
        (
            "settings-catalog-filter-dicts",
            PackCatalogFilter::Dictionaries,
            cat.translate("dialogs.settings.proofingCatalogDictionaries"),
        ),
        (
            "settings-catalog-filter-thes",
            PackCatalogFilter::Thesauri,
            cat.translate("dialogs.settings.proofingCatalogThesauri"),
        ),
    ];
    let mut bar = h_flex().flex_row_dir(cx).items_center().gap_1();
    for (id, filter, label) in filters {
        let is_active = active == filter;
        let w = weak.clone();
        bar = bar.child(
            Button::new(id)
                .xsmall()
                .when(is_active, |b| b.primary())
                .when(!is_active, |b| b.outline())
                .label(label)
                .on_click(move |_, _, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.settings.pack_catalog_filter = filter;
                        cx.notify();
                    });
                }),
        );
    }
    bar.into_any_element()
}

fn render_catalog_pack_row(
    idx: usize,
    spec: &'static DownloadablePackSpec,
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let kind_label = match spec.kind {
        PackKind::Dictionary => cat.translate("dialogs.settings.proofingCatalogDictionaries"),
        PackKind::DictionaryBundle => cat.translate("dialogs.settings.proofingCatalogBundleTag"),
        PackKind::Thesaurus => cat.translate("dialogs.settings.proofingThesaurusTag"),
    };
    let size_label = format_catalog_size(cat, spec.approx_size_kb);

    let meta = h_flex()
        .flex_row_dir(cx)
        .flex_1()
        .min_w_0()
        .items_center()
        .flex_wrap()
        .gap_1()
        .child(
            div()
                .text_xs()
                .py_0p5()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(spec.language),
        )
        .child(
            div()
                .text_xs()
                .py_0p5()
                .text_color(cx.theme().foreground)
                .child(spec.display_name),
        )
        .child(render_compact_tag(kind_label, false, cx))
        .child(render_compact_tag(spec.license.to_owned(), false, cx))
        .child(
            div()
                .text_xs()
                .py_0p5()
                .text_color(cx.theme().muted_foreground)
                .child(size_label),
        );

    let actions = if spec.kind == PackKind::DictionaryBundle {
        render_bundle_pack_actions(idx, spec, st, weak, cat, cx)
    } else {
        render_single_pack_actions(idx, spec, st, weak, cat, cx)
    };

    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .justify_between()
        .items_center()
        .gap_2()
        .child(meta)
        .child(actions)
        .into_any_element()
}

fn render_single_pack_actions(
    idx: usize,
    spec: &'static DownloadablePackSpec,
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let is_installed = st.is_catalog_pack_installed(spec);
    let is_downloading = st.downloading_pack_id.as_deref() == Some(spec.id);
    let any_downloading = st.downloading_pack_id.is_some();
    let mut actions = h_flex().flex_row_dir(cx).items_center().gap_1();
    if is_downloading {
        actions = actions.child(render_downloading_button(idx, cat));
    } else if is_installed {
        actions = actions
            .child(render_compact_tag(
                cat.translate("dialogs.settings.proofingCatalogInstalled"),
                true,
                cx,
            ))
            .child(render_remove_pack_button(idx, spec, any_downloading, weak, cat));
    } else {
        let w_dl = weak.clone();
        actions = actions.child(
            Button::new(SharedString::from(format!("settings-dl-pack-{idx}")))
                .xsmall()
                .outline()
                .disabled(any_downloading)
                .icon(lucide_15_icon(IconName::Download))
                .label(cat.translate("dialogs.settings.proofingCatalogDownload"))
                .on_click(move |_, _, app| {
                    let _ = w_dl.update(app, |view, cx| {
                        start_extended_pack_download(view, spec, cx);
                    });
                }),
        );
    }
    actions.into_any_element()
}

fn render_bundle_pack_actions(
    idx: usize,
    spec: &'static DownloadablePackSpec,
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let installed_count = st.installed_bundle_member_count(spec);
    let total_count = spec.members.len();
    let is_downloading = st.downloading_pack_id.as_deref() == Some(spec.id);
    let any_downloading = st.downloading_pack_id.is_some();
    let is_expanded = st.expanded_bundle_id.as_deref() == Some(spec.id);

    let mut actions = h_flex().flex_row_dir(cx).items_center().gap_1();
    if is_downloading {
        return actions.child(render_downloading_button(idx, cat)).into_any_element();
    }
    if installed_count == total_count && total_count > 0 {
        actions = actions.child(render_compact_tag(
            cat.translate("dialogs.settings.proofingCatalogInstalled"),
            true,
            cx,
        ));
    } else if installed_count > 0 {
        let installed_str = installed_count.to_string();
        let total_str = total_count.to_string();
        let partial_label = fmt_key(
            cat,
            "dialogs.settings.proofingCatalogPartialInstalled",
            &[("installed", &installed_str), ("total", &total_str)],
        );
        actions = actions.child(render_compact_tag(partial_label, true, cx));
    }

    let w_pick = weak.clone();
    actions = actions.child(
        Button::new(SharedString::from(format!("settings-pick-bundle-{idx}")))
            .xsmall()
            .when(is_expanded, |b| b.primary())
            .when(!is_expanded, |b| b.outline())
            .disabled(any_downloading)
            .label(cat.translate("dialogs.settings.proofingCatalogSelectLanguages"))
            .on_click(move |_, _, app| {
                let _ = w_pick.update(app, |view, cx| {
                    view.dialog_host.settings.toggle_bundle_picker(spec);
                    cx.notify();
                });
            }),
    );

    if installed_count > 0 {
        actions = actions.child(render_remove_pack_button(idx, spec, any_downloading, weak, cat));
    }
    actions.into_any_element()
}

fn render_downloading_button(idx: usize, cat: &Catalog) -> Button {
    Button::new(SharedString::from(format!("settings-dl-pack-{idx}")))
        .xsmall()
        .outline()
        .disabled(true)
        .label(cat.translate("dialogs.settings.proofingCatalogDownloading"))
}

fn render_remove_pack_button(
    idx: usize,
    spec: &'static DownloadablePackSpec,
    disabled: bool,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
) -> Button {
    let w_rm = weak.clone();
    Button::new(SharedString::from(format!("settings-rm-ext-{idx}")))
        .xsmall()
        .ghost()
        .disabled(disabled)
        .icon(lucide_15_icon(IconName::Trash))
        .label(cat.translate("dialogs.settings.proofingRemoveDict"))
        .on_click(move |_, _, app| {
            let _ = w_rm.update(app, |view, cx| {
                let profile = view.state.profile.clone();
                let c = catalog(view.state.session.locale());
                match view.dialog_host.settings.remove_extended_pack(
                    &profile,
                    spec,
                    &mut view.state.session,
                    c,
                ) {
                    Ok(_) => view.invalidate_document_caches(),
                    Err(err) => {
                        view.dialog_host.settings.pack_download_status = Some(Err(err));
                    }
                }
                cx.notify();
            });
        })
}

fn render_bundle_member_picker_panel(
    spec: &'static DownloadablePackSpec,
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let selected = st.selected_bundle_languages(spec);
    let any_downloading = st.downloading_pack_id.is_some();
    let count_str = selected.len().to_string();
    let install_label = fmt_key(
        cat,
        "dialogs.settings.proofingCatalogInstallSelected",
        &[("count", &count_str)],
    );

    let w_all = weak.clone();
    let w_clr = weak.clone();
    let w_inst = weak.clone();
    let selected_for_install = selected.clone();

    let header = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .justify_between()
        .items_center()
        .flex_wrap()
        .gap_1()
        .px_2p5()
        .py_1p5()
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .text_xs()
                .py_0p5()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(spec.display_name),
        )
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .child(
                    Button::new("settings-bundle-select-all")
                        .xsmall()
                        .outline()
                        .disabled(any_downloading)
                        .label(cat.translate("dialogs.settings.proofingCatalogSelectAll"))
                        .on_click(move |_, _, app| {
                            let _ = w_all.update(app, |view, cx| {
                                view.dialog_host.settings.select_all_bundle_languages(spec);
                                cx.notify();
                            });
                        }),
                )
                .child(
                    Button::new("settings-bundle-clear")
                        .xsmall()
                        .outline()
                        .disabled(any_downloading)
                        .label(cat.translate("dialogs.settings.proofingCatalogClearSelection"))
                        .on_click(move |_, _, app| {
                            let _ = w_clr.update(app, |view, cx| {
                                view.dialog_host.settings.clear_bundle_languages(spec.id);
                                cx.notify();
                            });
                        }),
                )
                .child(
                    Button::new("settings-bundle-install-selected")
                        .xsmall()
                        .primary()
                        .disabled(any_downloading || selected.is_empty())
                        .icon(lucide_15_icon(IconName::Download))
                        .label(install_label)
                        .on_click(move |_, _, app| {
                            let sel = selected_for_install.clone();
                            let _ = w_inst.update(app, |view, cx| {
                                start_extended_pack_download_filtered(view, spec, Some(sel), cx);
                            });
                        }),
                ),
        );

    let mut list = v_flex()
        .w_full()
        .max_h(px(160.0))
        .overflow_y_scrollbar()
        .p_2()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1();
    for (idx, member) in spec.members.iter().enumerate() {
        list = list.child(render_bundle_member_row(
            idx, spec, member, st, weak, cat, cx,
        ));
    }

    v_flex()
        .w_full()
        .min_w_0()
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .overflow_hidden()
        .child(header)
        .child(list)
        .into_any_element()
}

fn render_bundle_member_row(
    idx: usize,
    spec: &'static DownloadablePackSpec,
    member: &'static rocx_proof::BundleMemberSpec,
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let checked = st.selected_bundle_languages(spec).contains(member.language);
    let installed = st.is_user_dictionary_installed(member.language);
    let w_cb = weak.clone();
    let lang = member.language;
    let mut row = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_2()
        .child(
            Checkbox::new(("settings-bundle-member-cb", idx))
                .checked(checked)
                .accessibility_label(member.display_name)
                .on_click(move |_, _, app| {
                    let _ = w_cb.update(app, |view, cx| {
                        view.dialog_host.settings.toggle_bundle_language(spec, lang);
                        cx.notify();
                    });
                }),
        )
        .child(
            div()
                .text_xs()
                .py_0p5()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(member.language),
        )
        .child(
            div()
                .text_xs()
                .py_0p5()
                .flex_1()
                .min_w_0()
                .text_color(cx.theme().foreground)
                .child(member.display_name),
        );
    if installed {
        row = row.child(render_compact_tag(
            cat.translate("dialogs.settings.proofingCatalogInstalled"),
            true,
            cx,
        ));
    }
    row.into_any_element()
}

fn start_extended_pack_download(
    ws: &mut AppWorkspaceView,
    spec: &'static DownloadablePackSpec,
    cx: &mut Context<AppWorkspaceView>,
) {
    start_extended_pack_download_filtered(ws, spec, None, cx);
}

fn start_extended_pack_download_filtered(
    ws: &mut AppWorkspaceView,
    spec: &'static DownloadablePackSpec,
    selected_languages: Option<BTreeSet<String>>,
    cx: &mut Context<AppWorkspaceView>,
) {
    if ws.dialog_host.settings.downloading_pack_id.is_some() {
        return;
    }
    let locale = ws.state.session.locale();
    ws.dialog_host.settings.downloading_pack_id = Some(spec.id.to_owned());
    ws.dialog_host.settings.pack_download_status = None;
    cx.notify();

    cx.spawn(async move |weak, cx| {
        let res = cx
            .background_executor()
            .spawn(async move {
                let fetcher = UreqPackFetcher::new();
                download_and_prepare_pack_filtered(&fetcher, spec, selected_languages.as_ref())
            })
            .await;
        let _ = weak.update(cx, |view, cx| {
            view.dialog_host.settings.downloading_pack_id = None;
            let cat = catalog(locale);
            match res {
                Ok(payload) => {
                    let profile = view.state.profile.clone();
                    match view.dialog_host.settings.apply_downloaded_pack(
                        &profile,
                        spec,
                        payload,
                        &mut view.state.session,
                        cat,
                    ) {
                        Ok(_) => view.invalidate_document_caches(),
                        Err(err) => {
                            let msg = fmt_key(
                                cat,
                                "dialogs.settings.proofingCatalogError",
                                &[("reason", &err)],
                            );
                            view.dialog_host.settings.pack_download_status = Some(Err(msg));
                        }
                    }
                }
                Err(err) => {
                    let msg = fmt_key(
                        cat,
                        "dialogs.settings.proofingCatalogError",
                        &[("reason", &err.to_string())],
                    );
                    view.dialog_host.settings.pack_download_status = Some(Err(msg));
                }
            }
            cx.notify();
        });
    })
    .detach();
}

fn render_dictionary_pack_row(
    idx: usize,
    pack: &DictionaryPackInfo,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let is_user = pack.source == DictionaryPackSource::User;
    let source_lbl = if is_user {
        cat.translate("dialogs.settings.proofingUser")
    } else {
        cat.translate("dialogs.settings.proofingBundled")
    };
    let count_str = pack.word_count.to_string();
    let word_lbl = fmt_key(
        cat,
        "dialogs.settings.proofingWordCount",
        &[("count", &count_str)],
    );

    let mut left = h_flex()
        .flex_row_dir(cx)
        .flex_1()
        .min_w_0()
        .items_center()
        .flex_wrap()
        .gap_1p5()
        .child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(pack.language.clone()),
        )
        .child(render_compact_tag(source_lbl, is_user, cx))
        .child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(word_lbl),
        );
    if pack.has_hyphenation {
        left = left.child(render_compact_tag(
            cat.translate("dialogs.settings.proofingHyphenationTag"),
            false,
            cx,
        ));
    }
    if pack.has_thesaurus {
        left = left.child(render_compact_tag(
            cat.translate("dialogs.settings.proofingThesaurusTag"),
            false,
            cx,
        ));
    }

    let mut row = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .justify_between()
        .items_center()
        .gap_2()
        .child(left);
    if is_user {
        let lang_owned = pack.language.clone();
        let w_rm = weak.clone();
        row = row.child(
            Button::new(SharedString::from(format!("settings-rm-pack-{idx}")))
                .xsmall()
                .ghost()
                .icon(lucide_15_icon(IconName::Trash))
                .label(cat.translate("dialogs.settings.proofingRemoveDict"))
                .on_click(move |_, _, app| {
                    let _ = w_rm.update(app, |view, cx| {
                        let profile = view.state.profile.clone();
                        match view.dialog_host.settings.remove_dictionary_pack(
                            &profile,
                            &lang_owned,
                            &mut view.state.session,
                        ) {
                            Ok(_) => view.invalidate_document_caches(),
                            Err(err) => {
                                view.dialog_host.settings.validation_error = Some(err);
                            }
                        }
                        cx.notify();
                    });
                }),
        );
    }
    row.into_any_element()
}

fn render_compact_tag(label: String, accent: bool, cx: &App) -> AnyElement {
    div()
        .px_1p5()
        .py_0p5()
        .rounded(px(4.0))
        .border_1()
        .border_color(if accent {
            cx.theme().primary
        } else {
            cx.theme().border
        })
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(label)
        .into_any_element()
}

fn build_settings_custom_dict_section(
    items: &mut Vec<AnyElement>,
    st: &SettingsDialogState,
    host: &super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) {
    let w_add = weak.clone();
    let count_str = st.custom_dict_words.len().to_string();
    let count_label = fmt_key(
        cat,
        "dialogs.settings.customDictCount",
        &[("count", &count_str)],
    );

    let add_row = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(input_control_full_width(host, "settings.dict_word")),
        )
        .child(
            Button::new("settings-add-dict-word")
                .icon(lucide_15_icon(IconName::Plus))
                .label(cat.translate("dialogs.settings.addDictionaryWord"))
                .small()
                .outline()
                .on_click(move |_, window, app| {
                    let _ = w_add.update(app, |view, cx| {
                        let c = catalog(view.state.session.locale());
                        let profile = view.state.profile.clone();
                        let res = view.dialog_host.settings.add_dictionary_word(
                            &profile,
                            &mut view.state.session,
                            c,
                        );
                        if res.is_ok() {
                            view.dialog_host
                                .set_input_text("settings.dict_word", "", window, cx);
                            view.invalidate_document_caches();
                        }
                        cx.notify();
                    });
                }),
        );

    let word_list = v_flex()
        .w_full()
        .max_h(px(110.0))
        .overflow_y_scrollbar()
        .p_2()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_1()
        .children(
            st.custom_dict_words
                .iter()
                .take(100)
                .enumerate()
                .map(|(idx, word)| {
                    let w_del = weak.clone();
                    let word_owned = word.clone();
                    h_flex()
                        .flex_row_dir(cx)
                        .justify_between()
                        .items_center()
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().foreground)
                                .child(word.clone()),
                        )
                        .child(
                            Button::new(SharedString::from(format!("settings-rm-word-{idx}")))
                                .xsmall()
                                .ghost()
                                .icon(lucide_15_icon(IconName::X))
                                .tooltip(cat.translate("dialogs.settings.proofingRemoveDict"))
                                .on_click(move |_, _, app| {
                                    let _ = w_del.update(app, |view, cx| {
                                        let profile = view.state.profile.clone();
                                        match view.dialog_host.settings.remove_dictionary_word(
                                            &profile,
                                            &word_owned,
                                            &mut view.state.session,
                                        ) {
                                            Ok(_) => view.invalidate_document_caches(),
                                            Err(err) => {
                                                view.dialog_host.settings.validation_error =
                                                    Some(err);
                                            }
                                        }
                                        cx.notify();
                                    });
                                }),
                        )
                }),
        );

    items.push(
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(count_label)
            .into_any_element(),
    );
    items.push(add_row.into_any_element());
    items.push(
        div()
            .w_full()
            .min_w_0()
            .max_h(px(110.0))
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .overflow_hidden()
            .child(word_list)
            .into_any_element(),
    );
}

fn build_settings_grammar_rules_section(
    items: &mut Vec<AnyElement>,
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) {
    items.push(section_heading(
        cat.translate("dialogs.settings.proofingGrammarHeading"),
        cx,
    ));
    let w_sp = weak.clone();
    items.push(render_checkbox_line(
        "settings-proof-spelling",
        cat.translate("dialogs.settings.proofingCheckSpelling"),
        st.proofing_rules.check_spelling,
        move |checked, _, app| {
            let _ = w_sp.update(app, |v, cx| {
                v.dialog_host.settings.proofing_rules.check_spelling = *checked;
                cx.notify();
            });
        },
    ));
    let w_gr = weak.clone();
    items.push(render_checkbox_line(
        "settings-proof-grammar",
        cat.translate("dialogs.settings.proofingCheckGrammar"),
        st.proofing_rules.check_grammar,
        move |checked, _, app| {
            let _ = w_gr.update(app, |v, cx| {
                v.dialog_host.settings.proofing_rules.check_grammar = *checked;
                cx.notify();
            });
        },
    ));
    let w_st = weak.clone();
    items.push(render_checkbox_line(
        "settings-proof-style",
        cat.translate("dialogs.settings.proofingCheckStyle"),
        st.proofing_rules.check_style,
        move |checked, _, app| {
            let _ = w_st.update(app, |v, cx| {
                v.dialog_host.settings.proofing_rules.check_style = *checked;
                cx.notify();
            });
        },
    ));

    let mut rules_list = v_flex()
        .w_full()
        .min_w_0()
        .max_h(px(124.0))
        .overflow_y_scrollbar()
        .p_2()
        .pr(px(super::DIALOG_SCROLLBAR_GUTTER_PX))
        .pb_2()
        .gap_1p5();
    for meta in builtin_rule_metadata() {
        let rule_id = meta.id;
        let enabled = !st.proofing_rules.disabled_rules.contains(rule_id);
        let cat_tag = match meta.category {
            ProofCategory::Grammar => cat.translate("proofing.categoryGrammar"),
            ProofCategory::Style => cat.translate("proofing.categoryStyle"),
            ProofCategory::Spelling => cat.translate("proofing.categorySpelling"),
            ProofCategory::Compliance => cat.translate("proofing.categoryCompliance"),
        };
        let w_rule = weak.clone();
        rules_list = rules_list.child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap_0p5()
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .w_full()
                        .min_w_0()
                        .justify_between()
                        .items_center()
                        .gap_2()
                        .child(div().flex_1().min_w_0().child(render_checkbox_line(
                            rule_id,
                            cat.translate(meta.title_key),
                            enabled,
                            move |checked, _, app| {
                                let _ = w_rule.update(app, |v, cx| {
                                    v.dialog_host
                                        .settings
                                        .toggle_proofing_rule(rule_id, *checked);
                                    cx.notify();
                                });
                            },
                        )))
                        .child(render_compact_tag(cat_tag, false, cx)),
                )
                .child(
                    div()
                        .pl_6()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(cat.translate(meta.description_key)),
                ),
        );
    }
    items.push(
        div()
            .w_full()
            .min_w_0()
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .overflow_hidden()
            .child(rules_list)
            .into_any_element(),
    );
}

fn build_settings_languagetool_section(
    items: &mut Vec<AnyElement>,
    st: &SettingsDialogState,
    host: &super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) {
    items.push(section_heading(
        cat.translate("dialogs.settings.proofingLanguageToolHeading"),
        cx,
    ));
    let w_en = weak.clone();
    items.push(render_checkbox_line(
        "settings-lt-enable",
        cat.translate("dialogs.settings.proofingLtEnable"),
        st.languagetool_enabled,
        move |checked, _, app| {
            let _ = w_en.update(app, |v, cx| {
                v.dialog_host.settings.languagetool_enabled = *checked;
                v.dialog_host.settings.validation_error = None;
                cx.notify();
            });
        },
    ));
    items.push(form_row(
        cat.translate("dialogs.settings.proofingLtEndpoint"),
        input_control_full_width(host, "settings.lt_endpoint"),
        cx,
    ));
    let w_rem = weak.clone();
    items.push(render_checkbox_line(
        "settings-lt-remote",
        cat.translate("dialogs.settings.proofingAllowRemote"),
        st.languagetool_allow_remote,
        move |checked, _, app| {
            let _ = w_rem.update(app, |v, cx| {
                v.dialog_host.settings.languagetool_allow_remote = *checked;
                v.dialog_host.settings.validation_error = None;
                cx.notify();
            });
        },
    ));
    if st.languagetool_allow_remote {
        items.extend(info_banner(
            Some(&cat.translate("dialogs.settings.proofingAllowRemoteWarning")),
            cx,
        ));
    }
    let w_test = weak.clone();
    items.push(form_row(
        cat.translate("dialogs.settings.proofingLtTimeout"),
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "settings.lt_timeout",
                kind: StepperValueKind::Integer {
                    step: 500,
                    min: i32::try_from(LanguageToolConfig::MIN_TIMEOUT_MS).unwrap_or(100),
                    max: i32::try_from(LanguageToolConfig::MAX_TIMEOUT_MS).unwrap_or(30_000),
                },
                system: st.measurement_system,
                cat,
                width_px: 150.0,
            },
            cx,
        ),
        cx,
    ));
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .w_full()
            .justify_start()
            .child(
                Button::new("settings-lt-test")
                    .small()
                    .outline()
                    .icon(lucide_15_icon(IconName::Globe))
                    .label(cat.translate("dialogs.settings.proofingLtTest"))
                    .on_click(move |_, _, app| {
                        let _ = w_test.update(app, |view, cx| {
                            trigger_languagetool_connection_test(view, cx);
                        });
                    }),
            )
            .into_any_element(),
    );

    match &st.languagetool_test_status {
        Some(Ok(msg)) => items.extend(info_banner(Some(msg), cx)),
        Some(Err(err)) => items.extend(error_banner(Some(err), cx)),
        None => {}
    }
}

fn run_languagetool_connection_probe(
    transport: &dyn LanguageToolTransport,
    cfg: &LanguageToolConfig,
    cat: &Catalog,
) -> Result<String, String> {
    let runs = [ProofRunInput {
        text: "Hello world.",
        lang: Some("en-US"),
        no_proof: false,
    }];
    match check_paragraph_with_languagetool(transport, cfg, NodeId(1), &runs) {
        Ok(report) if report.degraded_reason.is_none() => Ok(fmt_key(
            cat,
            "dialogs.settings.proofingLtConnected",
            &[("endpoint", &cfg.endpoint)],
        )),
        Ok(report) => Err(fmt_key(
            cat,
            "dialogs.settings.proofingLtUnreachable",
            &[("reason", &report.degraded_reason.unwrap_or_default())],
        )),
        Err(err) => Err(fmt_key(
            cat,
            "dialogs.settings.proofingLtUnreachable",
            &[("reason", &err.to_string())],
        )),
    }
}

fn trigger_languagetool_connection_test(
    ws: &mut AppWorkspaceView,
    cx: &mut Context<AppWorkspaceView>,
) {
    let locale = ws.state.session.locale();
    let cat = catalog(locale);
    let mut cfg = match ws.dialog_host.settings.parse_languagetool_config_raw(cat) {
        Ok(c) => c,
        Err(err) => {
            ws.dialog_host.settings.languagetool_test_status = Some(Err(err));
            cx.notify();
            return;
        }
    };
    cfg.enabled = true;
    if let Err(err) = validate_languagetool_endpoint(&cfg) {
        let msg = fmt_key(
            cat,
            "dialogs.settings.proofingLtInvalidEndpoint",
            &[("reason", &err.to_string())],
        );
        ws.dialog_host.settings.languagetool_test_status = Some(Err(msg));
        cx.notify();
        return;
    }
    ws.dialog_host.settings.languagetool_test_status = None;
    cx.spawn(async move |weak, cx| {
        let res = cx
            .background_executor()
            .spawn(async move {
                run_languagetool_connection_probe(&LoopbackHttpTransport, &cfg, catalog(locale))
            })
            .await;
        let _ = weak.update(cx, |view, cx| {
            view.dialog_host.settings.languagetool_test_status = Some(res);
            cx.notify();
        });
    })
    .detach();
}

/// Parses a normalized BCP-47 language tag from a dictionary filename stem (e.g. `sv_SE` -> `sv-SE`).
pub(crate) fn parse_bcp47_pack_tag(stem: &str) -> Result<LanguageTag, String> {
    rocx_proof::parse_strict_bcp47_tag(stem).map_err(|err| err.to_string())
}

fn validate_aff_filename_tag(st: &mut SettingsDialogState, aff_path: &std::path::Path) -> bool {
    let stem = aff_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    if let Err(err) = parse_bcp47_pack_tag(stem) {
        st.pending_install_aff_path = None;
        st.dictionary_install_guidance = None;
        st.validation_error = Some(err);
        return false;
    }
    true
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PickedDictionaryStep {
    InstallPair(std::path::PathBuf, std::path::PathBuf),
    OpenDicPicker,
    HandledError,
}

pub(crate) fn resolve_picked_dictionary_pair(
    st: &mut SettingsDialogState,
    kind: FileDialogKind,
    path: &std::path::Path,
    cat: &Catalog,
) -> PickedDictionaryStep {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_owned();
    match kind {
        FileDialogKind::InstallDictionary => {
            if ext == "aff" {
                if !validate_aff_filename_tag(st, path) {
                    return PickedDictionaryStep::HandledError;
                }
                let sibling = path.with_extension("dic");
                if sibling.is_file() {
                    st.pending_install_aff_path = None;
                    st.dictionary_install_guidance = None;
                    st.validation_error = None;
                    PickedDictionaryStep::InstallPair(path.to_path_buf(), sibling)
                } else {
                    st.pending_install_aff_path = Some(path.to_path_buf());
                    st.dictionary_install_guidance = Some(fmt_key(
                        cat,
                        "dialogs.settings.proofingInstallPickDic",
                        &[("aff", &file_name)],
                    ));
                    st.validation_error = None;
                    PickedDictionaryStep::OpenDicPicker
                }
            } else if ext == "dic" {
                let sibling = path.with_extension("aff");
                if sibling.is_file() {
                    if !validate_aff_filename_tag(st, &sibling) {
                        return PickedDictionaryStep::HandledError;
                    }
                    st.pending_install_aff_path = None;
                    st.dictionary_install_guidance = None;
                    st.validation_error = None;
                    PickedDictionaryStep::InstallPair(sibling, path.to_path_buf())
                } else {
                    st.pending_install_aff_path = None;
                    st.dictionary_install_guidance = None;
                    st.validation_error = Some(fmt_key(
                        cat,
                        "dialogs.settings.proofingInstallPickAff",
                        &[("dic", &file_name)],
                    ));
                    PickedDictionaryStep::HandledError
                }
            } else {
                st.pending_install_aff_path = None;
                st.dictionary_install_guidance = None;
                st.validation_error = Some(cat.translate("canvas.dropReasonUnsupported"));
                PickedDictionaryStep::HandledError
            }
        }
        FileDialogKind::InstallDictionaryDic => {
            st.dictionary_install_guidance = None;
            let Some(aff) = st.pending_install_aff_path.take() else {
                return PickedDictionaryStep::HandledError;
            };
            if ext != "dic" {
                st.validation_error = Some(cat.translate("canvas.dropReasonUnsupported"));
                return PickedDictionaryStep::HandledError;
            }
            if !validate_aff_filename_tag(st, &aff) {
                return PickedDictionaryStep::HandledError;
            }
            st.validation_error = None;
            PickedDictionaryStep::InstallPair(aff, path.to_path_buf())
        }
        _ => PickedDictionaryStep::HandledError,
    }
}

/// Completes a user `.aff`/`.dic` dictionary pack installation triggered from Settings -> Proofing.
pub(crate) fn apply_picked_dictionary_file(
    ws: &mut AppWorkspaceView,
    kind: FileDialogKind,
    path: &std::path::Path,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let cat = catalog(ws.state.session.locale());
    let (aff_path, dic_path) =
        match resolve_picked_dictionary_pair(&mut ws.dialog_host.settings, kind, path, cat) {
            PickedDictionaryStep::InstallPair(aff, dic) => (aff, dic),
            PickedDictionaryStep::OpenDicPicker => {
                ws.open_native_file_dialog(FileDialogKind::InstallDictionaryDic, window, cx);
                cx.notify();
                return;
            }
            PickedDictionaryStep::HandledError => {
                cx.notify();
                return;
            }
        };

    let stem = aff_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let tag = match parse_bcp47_pack_tag(stem) {
        Ok(t) => t,
        Err(err) => {
            ws.dialog_host.settings.validation_error = Some(err);
            cx.notify();
            return;
        }
    };
    let profile = ws.state.profile.clone();
    match ws.dialog_host.settings.install_dictionary_pair(
        &profile,
        &tag,
        &aff_path,
        &dic_path,
        &mut ws.state.session,
    ) {
        Ok(_) => ws.invalidate_document_caches(),
        Err(err) => ws.dialog_host.settings.validation_error = Some(err),
    }
    cx.notify();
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

fn translate_slot_label(slot_id: &str, cat: &Catalog) -> Option<String> {
    slot_descriptor(slot_id).map(|d| cat.translate(d.label_key))
}

fn lookup_param_command_label(command: &str, params_json: &str, cat: &Catalog) -> Option<String> {
    let params = serde_json::from_str::<Value>(params_json).ok()?;
    match command {
        "paragraph.align" => match params["align"].as_str() {
            Some("left") => translate_slot_label("paragraph.alignLeft", cat),
            Some("center") => translate_slot_label("paragraph.alignCenter", cat),
            Some("right") => translate_slot_label("paragraph.alignRight", cat),
            Some("both") => translate_slot_label("paragraph.alignJustify", cat),
            _ => None,
        },
        "edit.paste" => match params["mode"].as_str() {
            Some("keepTextOnly") => Some(cat.translate("contextMenu.pasteWithoutFormatting")),
            _ => Some(cat.translate("contextMenu.paste")),
        },
        "paragraph.lineSpacing" => params["multiple"]
            .as_f64()
            .map(|mult| format!("{} ({mult}×)", cat.translate("lineSpacing.label"))),
        "paragraph.indent" => params["deltaTwips"].as_i64().and_then(|delta| {
            let slot_id = if delta < 0 {
                "paragraph.decreaseIndent"
            } else {
                "paragraph.increaseIndent"
            };
            translate_slot_label(slot_id, cat)
        }),
        "paragraph.listToggle" => {
            let slot_id = match params["kind"].as_str() {
                Some("ordered" | "numbered") => "paragraph.listOrdered",
                _ => "paragraph.listBullet",
            };
            translate_slot_label(slot_id, cat)
        }
        _ => None,
    }
}

fn shortcut_command_label(command: &str, params_json: &str, cat: &Catalog) -> String {
    if let Some(param_label) = lookup_param_command_label(command, params_json, cat) {
        return param_label;
    }
    if let Some(desc) = slot_descriptor(command) {
        return cat.translate(desc.label_key);
    }
    if let Some((_, key)) = COMMAND_LABEL_KEYS.iter().find(|&&(cmd, _)| cmd == command) {
        let translated = cat.translate(key);
        if !translated.starts_with("??") {
            return translated;
        }
    }
    let direct = cat.translate(command);
    if !direct.starts_with("??") {
        return direct;
    }
    command.to_owned()
}

fn build_keyboard_command_table(
    st: &SettingsDialogState,
    entries: &[EffectiveShortcutEntry],
    platform: KeyPlatform,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let header = h_flex()
        .flex_row_dir(cx)
        .justify_between()
        .px_2p5()
        .py_1()
        .border_b_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().secondary)
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(cat.translate("dialogs.settings.keyboardCommandCol"))
        .child(cat.translate("dialogs.settings.keyboardShortcutCol"));

    let mut list = v_flex().max_h(px(176.0)).overflow_y_scrollbar();
    if entries.is_empty() {
        list = list.child(
            div()
                .p_3()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.settings.keyboardEmptySearch")),
        );
    } else {
        for (idx, entry) in entries.iter().enumerate() {
            let selected =
                st.selected_shortcut_action_id.as_deref() == Some(entry.action_id.as_str());
            let label = shortcut_command_label(&entry.command, &entry.params_json, cat);
            let chord_text = entry
                .effective_chord
                .map(|c| format_chord(platform, c))
                .unwrap_or_else(|| cat.translate("dialogs.settings.keyboardUnbound"));
            let w = weak.clone();
            let action_id = entry.action_id.clone();

            let mut badge_row = h_flex().flex_row_dir(cx).items_center().gap_1p5();
            if entry.is_customized {
                badge_row = badge_row.child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .bg(cx.theme().primary.opacity(0.14))
                        .text_xs()
                        .text_color(cx.theme().primary)
                        .child(cat.translate("dialogs.settings.keyboardCustomBadge")),
                );
            }
            badge_row = badge_row.child(
                div()
                    .px_2()
                    .py_0p5()
                    .rounded_sm()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if entry.effective_chord.is_some() {
                        cx.theme().foreground
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(chord_text),
            );

            list = list.child(
                h_flex()
                    .id(SharedString::from(format!("settings-kbd-row-{idx}")))
                    .flex_row_dir(cx)
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2p5()
                    .py_1p5()
                    .cursor_pointer()
                    .border_b_1()
                    .border_color(cx.theme().border.opacity(0.5))
                    .bg(if selected {
                        cx.theme().primary.opacity(0.14)
                    } else {
                        cx.theme().background
                    })
                    .on_click(move |_, _, app| {
                        let _ = w.update(app, |view, cx| {
                            view.dialog_host.settings.selected_shortcut_action_id =
                                Some(action_id.clone());
                            view.dialog_host.settings.capturing_shortcut = false;
                            view.dialog_host.settings.pending_conflict = None;
                            view.dialog_host.settings.validation_error = None;
                            cx.notify();
                        });
                    })
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(cx.theme().foreground)
                                    .child(label),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(entry.command.clone()),
                            ),
                    )
                    .child(badge_row),
            );
        }
    }

    v_flex()
        .w_full()
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .overflow_hidden()
        .child(header)
        .child(list)
        .into_any_element()
}

fn handle_recorder_key_down(
    view: &mut AppWorkspaceView,
    ev: &KeyDownEvent,
    window: &mut Window,
    cx: &mut gpui_kit::Context<AppWorkspaceView>,
) {
    if !view.dialog_host.settings.capturing_shortcut {
        let mods = &ev.keystroke.modifiers;
        let key_lower = ev.keystroke.key.trim().to_ascii_lowercase();
        if !mods.control
            && !mods.alt
            && !mods.platform
            && !mods.shift
            && matches!(key_lower.as_str(), "enter" | "return" | "space" | " ")
        {
            view.dialog_host.settings.capturing_shortcut = true;
            view.dialog_host.settings.pending_conflict = None;
            view.dialog_host.settings.validation_error = None;
            cx.stop_propagation();
            window.prevent_default();
            cx.notify();
        }
        return;
    }
    if crate::keymap_bridge::is_escape_key(&ev.keystroke.key) {
        view.dialog_host.settings.capturing_shortcut = false;
        view.dialog_host.settings.pending_conflict = None;
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
        return;
    }
    let plat = crate::keymap_bridge::current_key_platform();
    if crate::keymap_bridge::is_windows_alt_gr_text(&ev.keystroke, plat) {
        cx.stop_propagation();
        window.prevent_default();
        return;
    }
    if let Some(chord) = crate::keymap_bridge::gpui_keystroke_to_chord(&ev.keystroke, plat) {
        let c = catalog(view.state.session.locale());
        view.dialog_host
            .settings
            .handle_captured_chord(plat, chord, c);
        cx.stop_propagation();
        window.prevent_default();
        cx.notify();
    }
}

fn build_keyboard_recorder_box(
    ws: &AppWorkspaceView,
    selected: Option<&EffectiveShortcutEntry>,
    platform: KeyPlatform,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let st = &ws.dialog_host.settings;
    let Some(entry) = selected else {
        return div()
            .w_full()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("dialogs.settings.keyboardNoSelection"))
            .into_any_element();
    };

    let prompt = if st.capturing_shortcut {
        cat.translate("dialogs.settings.keyboardCapturing")
    } else if let Some(chord) = entry.effective_chord {
        format!(
            "{} — {}",
            format_chord(platform, chord),
            cat.translate("dialogs.settings.keyboardCapturePrompt")
        )
    } else {
        cat.translate("dialogs.settings.keyboardCapturePrompt")
    };

    let w_click = weak.clone();
    let w_key = weak.clone();
    let mut box_el = h_flex()
        .id("settings-kbd-recorder")
        .tab_index(0)
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .w_full()
        .px_3()
        .py_2()
        .rounded_md()
        .border_1()
        .border_color(if st.capturing_shortcut {
            cx.theme().primary
        } else {
            cx.theme().border
        })
        .bg(if st.capturing_shortcut {
            cx.theme().primary.opacity(0.08)
        } else {
            cx.theme().secondary
        })
        .cursor_pointer()
        .text_xs()
        .text_color(cx.theme().foreground)
        .child(prompt)
        .on_mouse_down(MouseButton::Left, move |_, window, app| {
            let _ = w_click.update(app, |view, cx| {
                view.dialog_host.settings.capturing_shortcut = true;
                view.dialog_host.settings.pending_conflict = None;
                view.dialog_host.settings.validation_error = None;
                if let Some(focus) = view.dialog_host.keyboard_recorder_focus.clone() {
                    window.focus(&focus, cx);
                }
                cx.notify();
            });
        })
        .on_key_down(move |ev: &KeyDownEvent, window, app| {
            let _ = w_key.update(app, |view, cx| {
                handle_recorder_key_down(view, ev, window, cx);
            });
        });
    if let Some(focus) = &ws.dialog_host.keyboard_recorder_focus {
        box_el = box_el.track_focus(focus);
    }
    box_el.into_any_element()
}

fn build_keyboard_conflict_banner(
    conflict: &ShortcutConflict,
    platform: KeyPlatform,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let chord_str = format_chord(platform, conflict.chord);
    let cmd_label = shortcut_command_label(
        &conflict.existing_command,
        &conflict.existing_params_json,
        cat,
    );
    let msg = fmt_key(
        cat,
        "dialogs.settings.keyboardConflictWarn",
        &[("chord", &chord_str), ("command", &cmd_label)],
    );
    let w_reassign = weak.clone();
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_2()
        .w_full()
        .px_3()
        .py_1p5()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().danger)
        .bg(cx.theme().danger.opacity(0.12))
        .child(
            div()
                .flex_1()
                .text_xs()
                .text_color(cx.theme().foreground)
                .child(msg),
        )
        .child(
            Button::new("settings-kbd-reassign")
                .icon(lucide_15_icon(IconName::Check))
                .label(cat.translate("dialogs.settings.keyboardReassign"))
                .small()
                .primary()
                .on_click(move |_, _, app| {
                    let _ = w_reassign.update(app, |view, cx| {
                        let plat = crate::keymap_bridge::current_key_platform();
                        view.dialog_host.settings.confirm_reassign_conflict(plat);
                        cx.notify();
                    });
                }),
        )
        .into_any_element()
}

fn build_keyboard_action_row(
    st: &SettingsDialogState,
    selected: Option<&EffectiveShortcutEntry>,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let can_unbind = selected.is_some_and(|e| e.effective_chord.is_some());
    let can_reset_selected = selected.is_some_and(|e| e.is_customized);
    let can_reset_all = !st.custom_shortcuts.overrides.is_empty();
    let w_unbind = weak.clone();
    let w_reset_sel = weak.clone();
    let w_reset_all = weak.clone();

    h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .gap_2()
        .child(
            Button::new("settings-kbd-unbind")
                .icon(lucide_15_icon(IconName::X))
                .label(cat.translate("dialogs.settings.keyboardUnbind"))
                .small()
                .outline()
                .disabled(!can_unbind)
                .on_click(move |_, _, app| {
                    let _ = w_unbind.update(app, |view, cx| {
                        let plat = crate::keymap_bridge::current_key_platform();
                        view.dialog_host.settings.unbind_selected_shortcut(plat);
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("settings-kbd-reset-selected")
                .icon(lucide_15_icon(IconName::RotateCcw))
                .label(cat.translate("dialogs.settings.keyboardResetSelected"))
                .small()
                .outline()
                .disabled(!can_reset_selected)
                .on_click(move |_, _, app| {
                    let _ = w_reset_sel.update(app, |view, cx| {
                        view.dialog_host.settings.reset_selected_shortcut();
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("settings-kbd-reset-all")
                .icon(lucide_15_icon(IconName::RotateCcw))
                .label(cat.translate("dialogs.settings.keyboardResetAll"))
                .small()
                .outline()
                .disabled(!can_reset_all)
                .on_click(move |_, _, app| {
                    let _ = w_reset_all.update(app, |view, cx| {
                        view.dialog_host.settings.reset_all_shortcuts();
                        cx.notify();
                    });
                }),
        )
        .into_any_element()
}

fn build_settings_keyboard_tab(
    ws: &AppWorkspaceView,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let st = &ws.dialog_host.settings;
    let platform = crate::keymap_bridge::current_key_platform();
    let filtered = st.filtered_shortcuts(platform, cat);
    let selected = st.selected_shortcut_entry(platform);

    let search_row = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_2()
        .child(lucide_15_icon(IconName::Search).text_color(cx.theme().muted_foreground))
        .child(div().flex_1().min_w_0().child(input_control_full_width(
            &ws.dialog_host,
            "settings.keyboard_search",
        )));

    let mut rows = vec![section_heading(
        cat.translate("dialogs.settings.keyboardTab"),
        cx,
    )];
    rows.extend(info_banner(
        Some(&cat.translate("dialogs.settings.keyboardHookHint")),
        cx,
    ));
    rows.push(search_row.into_any_element());
    rows.push(build_keyboard_command_table(
        st, &filtered, platform, weak, cat, cx,
    ));
    rows.push(build_keyboard_recorder_box(
        ws,
        selected.as_ref(),
        platform,
        weak,
        cat,
        cx,
    ));
    if let Some(conflict) = &st.pending_conflict {
        rows.push(build_keyboard_conflict_banner(
            conflict, platform, weak, cat, cx,
        ));
    }
    rows.push(build_keyboard_action_row(
        st,
        selected.as_ref(),
        weak,
        cat,
        cx,
    ));
    rows
}

fn install_identity_for_display_name(display_name: &str) -> InstallIdentity {
    let mut id = InstallIdentity::community(env!("CARGO_PKG_VERSION"));
    if display_name != rocx_contracts::EditionInfo::COMMUNITY.display_name {
        let slug = display_name.to_ascii_lowercase().replace(' ', "-");
        id.bundle_id = format!("dev.hefaistos68.{slug}");
        id.prog_id_prefix = display_name.replace(' ', "");
        id.app_folder_name = display_name.to_owned();
        id.registered_app_name = display_name.to_owned();
    }
    id
}

fn build_assoc_preset_row(
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let active = st.file_associations.matching_preset();
    let presets = [
        (
            Some(AssociationPreset::Recommended),
            cat.translate("dialogs.settings.assocPresetRecommended"),
        ),
        (
            Some(AssociationPreset::Office),
            cat.translate("dialogs.settings.assocPresetOffice"),
        ),
        (
            Some(AssociationPreset::All),
            cat.translate("dialogs.settings.assocPresetAll"),
        ),
        (
            Some(AssociationPreset::None),
            cat.translate("dialogs.settings.assocPresetNone"),
        ),
    ];
    let w = weak.clone();
    h_flex()
        .flex_row_dir(cx)
        .child(render_dropdown_selector(
            "settings-assoc-dd",
            &presets,
            active,
            220.0,
            move |preset_opt, _, app| {
                if let Some(preset) = preset_opt {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.settings.apply_association_preset(preset);
                        cx.notify();
                    });
                }
            },
            cx,
        ))
        .into_any_element()
}

fn build_assoc_format_groups(
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let mut container = v_flex().gap_2();
    for group in AssociationGroup::ALL {
        let mut group_box = v_flex().gap_1().child(
            div()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate(group.label_key())),
        );
        for spec in ASSOCIATION_CATALOG.iter().filter(|s| s.group == group) {
            let exts = spec
                .extensions
                .iter()
                .map(|e| format!(".{e}"))
                .collect::<Vec<_>>()
                .join(", ");
            let label = format!("{} ({exts})", spec.display_name);
            let checked = st.file_associations.contains(&spec.format);
            let fmt = spec.format.clone();
            let w = weak.clone();
            group_box = group_box.child(super::render_checkbox_line(
                SharedString::from(format!("settings-assoc-{}", spec.id)),
                label,
                checked,
                move |_, _, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host
                            .settings
                            .toggle_association_format(fmt.clone());
                        cx.notify();
                    });
                },
            ));
        }
        container = container.child(group_box);
    }
    div()
        .w_full()
        .min_w_0()
        .max_h(px(260.0))
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .overflow_hidden()
        .child(
            div()
                .w_full()
                .max_h(px(260.0))
                .overflow_y_scrollbar()
                .p_2()
                .pr(px(super::DIALOG_SCROLLBAR_GUTTER_PX))
                .pb_2()
                .child(container),
        )
        .into_any_element()
}

fn build_assoc_action_row(
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_apply = weak.clone();
    let mut row = h_flex().flex_row_dir(cx).gap_2().pt_2().child(
        Button::new("settings-assoc-apply")
            .outline()
            .small()
            .label(cat.translate("dialogs.settings.assocApply"))
            .on_click(move |_, _, app| {
                let _ = w_apply.update(app, |view, cx| {
                    let display_name = view.state.edition_display_name;
                    let c = catalog(view.state.session.locale());
                    view.dialog_host
                        .settings
                        .apply_file_associations(display_name, c);
                    cx.notify();
                });
            }),
    );

    if PlatformKind::current() == PlatformKind::Windows {
        let w_win = weak.clone();
        row = row.child(
            Button::new("settings-assoc-win-defaults")
                .outline()
                .small()
                .label(cat.translate("dialogs.settings.assocOpenOsDefaults"))
                .on_click(move |_, _, app| {
                    let _ = w_win.update(app, |view, _| {
                        let identity =
                            install_identity_for_display_name(view.state.edition_display_name);
                        let _ = open_current_user_default_apps_settings(identity);
                    });
                }),
        );
    }
    row.into_any_element()
}

fn build_settings_file_associations_tab(
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let mut rows = vec![
        section_heading(
            cat.translate("dialogs.settings.fileAssociationsHeading"),
            cx,
        ),
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("dialogs.settings.fileAssociationsSubtitle"))
            .into_any_element(),
    ];
    rows.extend(error_banner(st.file_associations_error.as_deref(), cx));
    rows.extend(info_banner(st.file_associations_status.as_deref(), cx));
    rows.push(build_assoc_preset_row(st, weak, cat, cx));
    rows.push(build_assoc_format_groups(st, weak, cat, cx));
    rows.push(build_assoc_action_row(weak, cat, cx));
    rows
}

fn build_settings_features_tab(
    st: &SettingsDialogState,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let theme = cx.theme();
    let w_all = weak.clone();
    let w_min = weak.clone();
    let w_wiz = weak.clone();

    let actions = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(
            Button::new("settings-features-enable-all")
                .small()
                .outline()
                .label(cat.translate("dialogs.settings.featuresEnableAll"))
                .on_click(move |_, _, app| {
                    let _ = w_all.update(app, |v, cx| {
                        let completed = v
                            .dialog_host
                            .settings
                            .feature_visibility
                            .onboarding_completed;
                        v.dialog_host.settings.feature_visibility = FeatureVisibility {
                            onboarding_completed: completed,
                            ..FeatureVisibility::all_enabled()
                        };
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("settings-features-minimal")
                .small()
                .outline()
                .label(cat.translate("dialogs.settings.featuresMinimal"))
                .on_click(move |_, _, app| {
                    let _ = w_min.update(app, |v, cx| {
                        let completed = v
                            .dialog_host
                            .settings
                            .feature_visibility
                            .onboarding_completed;
                        v.dialog_host.settings.feature_visibility = FeatureVisibility {
                            onboarding_completed: completed,
                            ..FeatureVisibility::minimal()
                        };
                        cx.notify();
                    });
                }),
        )
        .child(
            Button::new("settings-features-run-wizard")
                .small()
                .primary()
                .icon(lucide_15_icon(IconName::Sparkles))
                .label(cat.translate("dialogs.settings.featuresRunWizard"))
                .on_click(move |_, window, app| {
                    let _ = w_wiz.update(app, |v, cx| {
                        let vis = v.dialog_host.settings.feature_visibility;
                        v.dialog_host.onboarding =
                            super::onboarding_dialog::OnboardingWizardDialogState::from_visibility(
                                vis,
                                v.state.session.locale(),
                                false,
                            );
                        v.dialog_host.pending_preserve_dialog =
                            Some(ActiveDialog::OnboardingWizard);
                        v.open_dialog_for_kind(ActiveDialog::OnboardingWizard, window, cx);
                    });
                }),
        );

    let mut group_list = v_flex().w_full().gap_1p5();
    for group in FeatureGroup::ALL {
        let enabled = st.feature_visibility.is_enabled(group);
        let w_row = weak.clone();
        let w_cb = weak.clone();
        group_list = group_list.child(
            div()
                .id(("settings-feature-row", group as usize))
                .w_full()
                .cursor_pointer()
                .rounded_md()
                .border_1()
                .border_color(if enabled { theme.ring } else { theme.border })
                .bg(if enabled {
                    theme.accent
                } else {
                    theme.secondary
                })
                .px_2p5()
                .py_2()
                .on_click(move |_, _, app| {
                    let _ = w_row.update(app, |v, cx| {
                        let next = !v.dialog_host.settings.feature_visibility.is_enabled(group);
                        v.dialog_host
                            .settings
                            .feature_visibility
                            .set_enabled(group, next);
                        cx.notify();
                    });
                })
                .child(
                    h_flex()
                        .flex_row_dir(cx)
                        .w_full()
                        .items_start()
                        .justify_between()
                        .gap_3()
                        .child(
                            h_flex()
                                .flex_row_dir(cx)
                                .flex_1()
                                .min_w_0()
                                .items_start()
                                .gap_2p5()
                                .child(
                                    div()
                                        .pt(px(2.0))
                                        .text_color(if enabled {
                                            theme.primary
                                        } else {
                                            theme.muted_foreground
                                        })
                                        .child(lucide_15_icon(group.icon())),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_0p5()
                                        .child(
                                            div()
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .line_height(gpui_kit::relative(1.4))
                                                .text_color(theme.foreground)
                                                .child(cat.translate(group.label_key())),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .line_height(gpui_kit::relative(1.4))
                                                .text_color(theme.muted_foreground)
                                                .child(cat.translate(group.description_key())),
                                        ),
                                ),
                        )
                        .child(
                            div().flex_shrink_0().pt(px(2.0)).child(
                                Checkbox::new(("settings-feature-cb", group as usize))
                                    .checked(enabled)
                                    .accessibility_label(cat.translate(group.label_key()))
                                    .on_click(move |_, _, app| {
                                        let _ = w_cb.update(app, |v, cx| {
                                            let next = !v
                                                .dialog_host
                                                .settings
                                                .feature_visibility
                                                .is_enabled(group);
                                            v.dialog_host
                                                .settings
                                                .feature_visibility
                                                .set_enabled(group, next);
                                            cx.notify();
                                        });
                                    }),
                            ),
                        ),
                ),
        );
    }

    vec![
        section_heading(cat.translate("dialogs.settings.featuresTab"), cx),
        div()
            .text_xs()
            .line_height(gpui_kit::relative(1.45))
            .text_color(theme.muted_foreground)
            .child(cat.translate("dialogs.settings.featuresSubtitle"))
            .into_any_element(),
        actions.into_any_element(),
        div()
            .w_full()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.background)
            .p_2()
            .child(group_list)
            .into_any_element(),
    ]
}

// --- Insert Symbol Dialog Builder ---

pub(super) fn build_insert_symbol_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.insert_symbol;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    body.push(form_row(
        cat.translate("desktop.find"),
        input_control_full_width(host, "sym.search"),
        cx,
    ));

    let mut panel_body = Vec::new();
    if !st.recent_symbols.is_empty() {
        let mut rec_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
        for (idx, glyph) in st.recent_symbols.iter().enumerate() {
            let w = weak.clone();
            let g = glyph.clone();
            let selected = st.selected_glyph == *glyph;
            rec_row = rec_row.child(
                option_pill(
                    SharedString::from(format!("sym-recent-{idx}")),
                    glyph.clone(),
                    selected,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.insert_symbol.selected_glyph = g.clone();
                        view.dialog_host.insert_symbol.validation_error = None;
                        if let Some(focus) = view.dialog_host.symbol_grid_focus.clone() {
                            window.focus(&focus, cx);
                        }
                        cx.notify();
                    });
                }),
            );
        }
        panel_body.push(form_row(
            cat.translate("dialogs.insertSymbol.recentHeading"),
            rec_row,
            cx,
        ));
    }

    let vis = ws.state.chrome.feature_visibility;
    if st.search_query.trim().is_empty() {
        let mut cat_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
        for category in SymbolCategory::ALL
            .into_iter()
            .filter(|&c| vis.is_symbol_category_visible(c))
        {
            let w = weak.clone();
            cat_row = cat_row.child(
                option_pill(
                    SharedString::from(format!("sym-cat-{category:?}")),
                    cat.translate(category.label_key()),
                    st.category == category,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w.update(app, |view, cx| {
                        view.dialog_host.insert_symbol.category = category;
                        let vis = view.state.chrome.feature_visibility;
                        if let Some(first) = view
                            .dialog_host
                            .insert_symbol
                            .filtered_entries_for_visibility(&vis)
                            .first()
                        {
                            view.dialog_host.insert_symbol.selected_glyph = first.glyph.to_owned();
                        }
                        if let Some(focus) = view.dialog_host.symbol_grid_focus.clone() {
                            window.focus(&focus, cx);
                        }
                        cx.notify();
                    });
                }),
            );
        }
        panel_body.push(cat_row.into_any_element());
    }

    let entries = st.filtered_entries_for_visibility(&vis);
    let grid_box = build_symbol_grid_box(ws, &entries, &weak, cat, cx);
    panel_body.push(grid_box);

    let selected_info = match st.selected_metadata() {
        Some(meta) => format!("{}  {}  (U+{:04X})", meta.glyph, meta.name, meta.codepoint),
        None => st.selected_glyph.clone(),
    };
    panel_body.push(form_row(
        cat.translate("dialogs.insertSymbol.selectedCodepoint"),
        div()
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(cx.theme().foreground)
            .child(selected_info),
        cx,
    ));
    body.push(scrollable_tab_panel("sym-tab-scroll", panel_body));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                super::confirm_and_close_dialog(view, ActiveDialog::InsertSymbol, window, cx);
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

fn build_symbol_grid_box(
    ws: &AppWorkspaceView,
    entries: &[&'static SymbolEntry],
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let st = &ws.dialog_host.insert_symbol;
    if entries.is_empty() {
        return div()
            .p_3()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .child(cat.translate("dialogs.insertSymbol.emptySearch"))
            .into_any_element();
    }

    let mut grid = v_flex().gap_1p5();
    for (row_idx, chunk) in entries.chunks(SYMBOL_GRID_COLS).enumerate() {
        let mut row_el = h_flex().flex_row_dir(cx).gap_1p5();
        for (col_idx, entry) in chunk.iter().enumerate() {
            let active = st.selected_glyph == entry.glyph;
            let w = weak.clone();
            let glyph = entry.glyph.to_owned();
            row_el = row_el.child(
                div()
                    .id(SharedString::from(format!("sym-cell-{row_idx}-{col_idx}")))
                    .w(px(42.0))
                    .h(px(34.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_md()
                    .border_1()
                    .border_color(if active {
                        cx.theme().primary
                    } else {
                        cx.theme().border
                    })
                    .bg(if active {
                        cx.theme().primary.opacity(0.18)
                    } else {
                        cx.theme().background
                    })
                    .cursor_pointer()
                    .text_size(px(21.0))
                    .line_height(gpui_kit::relative(1.1))
                    .text_color(cx.theme().foreground)
                    .child(entry.glyph)
                    .on_click(move |_, window, app| {
                        let _ = w.update(app, |view, cx| {
                            view.dialog_host.insert_symbol.selected_glyph = glyph.clone();
                            view.dialog_host.insert_symbol.validation_error = None;
                            if let Some(focus) = view.dialog_host.symbol_grid_focus.clone() {
                                window.focus(&focus, cx);
                            }
                            cx.notify();
                        });
                    }),
            );
        }
        grid = grid.child(row_el);
    }

    let w_key = weak.clone();
    let w_mouse = weak.clone();
    let mut box_el = v_flex()
        .id("symbol-grid-nav")
        .tab_index(0)
        .size_full()
        .overflow_y_scrollbar()
        .p_2()
        .pr(px(super::DIALOG_SCROLLBAR_GUTTER_PX))
        .child(grid)
        .on_mouse_down(MouseButton::Left, move |_, window, app| {
            let _ = w_mouse.update(app, |view, cx| {
                if let Some(focus) = view.dialog_host.symbol_grid_focus.clone() {
                    window.focus(&focus, cx);
                }
            });
        })
        .on_key_down(move |ev: &KeyDownEvent, window, app| {
            let key = ev.keystroke.key.as_str();
            let step = match key {
                "left" | "arrowleft" => Some((0, -1)),
                "right" | "arrowright" => Some((0, 1)),
                "up" | "arrowup" => Some((-1, 0)),
                "down" | "arrowdown" => Some((1, 0)),
                _ => None,
            };
            let _ = w_key.update(app, |view, cx| {
                if let Some((dr, dc)) = step {
                    view.dialog_host.insert_symbol.select_by_arrow(dr, dc);
                    window.prevent_default();
                    cx.notify();
                } else if key == "enter" || key == "return" {
                    window.prevent_default();
                    super::confirm_and_close_dialog(view, ActiveDialog::InsertSymbol, window, cx);
                }
            });
        });
    if let Some(focus) = &ws.dialog_host.symbol_grid_focus {
        box_el = box_el.track_focus(focus);
    }
    div()
        .w_full()
        .max_h(px(210.0))
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .overflow_hidden()
        .child(box_el)
        .into_any_element()
}

// --- Go To Dialog Builder ---

pub(super) fn build_go_to_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.go_to;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let cur_kind = st.target_kind;
    let vis = ws.state.chrome.feature_visibility;
    let mut icon_bar = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for kind in GoToTargetKind::ALL
        .into_iter()
        .filter(|&k| vis.is_goto_target_visible(k))
    {
        let w = weak.clone();
        let selected = cur_kind == kind;
        let label = cat.translate(kind.label_key());
        let btn = Button::new(SharedString::from(format!("goto-kind-{kind:?}")))
            .small()
            .w(px(36.0))
            .h(px(30.0))
            .p_0()
            .icon(lucide_15_icon(kind.icon()))
            .tooltip(label);
        let btn = if selected {
            btn.primary()
        } else {
            btn.outline()
        };
        icon_bar = icon_bar.child(btn.on_click(move |_, window, app| {
            let _ = w.update(app, |view, cx| {
                let host = &mut view.dialog_host;
                host.go_to.switch_target(
                    kind,
                    &mut host.go_to_last_values,
                    &mut host.go_to_last_target,
                );
                let val = host.go_to.input_text.clone();
                host.set_input_text("goto.value", &val, window, cx);
                cx.notify();
            });
        }));
    }

    let mut panel_col = v_flex()
        .w_full()
        .min_w_0()
        .flex_1()
        .justify_between()
        .gap_2p5();
    let mut top_section = v_flex()
        .w_full()
        .min_w_0()
        .gap_2()
        .child(section_heading(
            format!(
                "{}: {}",
                cat.translate("dialogs.goTo.targetKind"),
                cat.translate(cur_kind.label_key())
            ),
            cx,
        ))
        .child(icon_bar);

    if cur_kind.uses_object_list() {
        let items = st
            .objects_by_kind
            .get(&cur_kind)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let mut list = v_flex()
            .size_full()
            .p_1p5()
            .pr(px(super::DIALOG_SCROLLBAR_GUTTER_PX))
            .gap_1()
            .overflow_y_scrollbar();
        if items.is_empty() {
            list = list.child(
                div()
                    .p_2()
                    .text_xs()
                    .line_height(gpui_kit::relative(1.4))
                    .text_color(cx.theme().muted_foreground)
                    .child("—"),
            );
        } else {
            for (idx, item) in items.iter().enumerate() {
                let w_sel = weak.clone();
                let selected = st.selected_object_index == Some(idx);
                let target_val = item.target_value.clone();
                let row = h_flex()
                    .id(SharedString::from(format!("goto-obj-{idx}")))
                    .flex_row_dir(cx)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(if selected {
                        cx.theme().primary
                    } else {
                        cx.theme().background
                    })
                    .text_color(if selected {
                        cx.theme().primary_foreground
                    } else {
                        cx.theme().foreground
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .line_height(gpui_kit::relative(1.4))
                            .truncate()
                            .child(item.label.clone()),
                    )
                    .when(!item.detail.is_empty(), |this| {
                        this.child(
                            div()
                                .flex_none()
                                .text_xs()
                                .line_height(gpui_kit::relative(1.4))
                                .opacity(0.8)
                                .child(item.detail.clone()),
                        )
                    })
                    .on_click(move |_, window, app| {
                        let _ = w_sel.update(app, |view, cx| {
                            view.dialog_host.go_to.selected_object_index = Some(idx);
                            view.dialog_host.go_to.input_text = target_val.clone();
                            view.dialog_host
                                .go_to_last_values
                                .insert(cur_kind, target_val.clone());
                            view.dialog_host
                                .set_input_text("goto.value", &target_val, window, cx);
                            view.dialog_host.go_to.validation_error = None;
                            cx.notify();
                        });
                    });
                list = list.child(row);
            }
        }
        top_section = top_section.child(
            div()
                .w_full()
                .h(px(160.0))
                .flex_shrink_0()
                .border_1()
                .border_color(cx.theme().border)
                .rounded_md()
                .overflow_hidden()
                .child(list),
        );
    } else {
        let goto_value_control = super::steppers_previews::wrap_numeric_input_with_scroll(
            weak.clone(),
            host,
            "goto.value",
            None,
            super::steppers_previews::StepperValueKind::Integer {
                step: 1,
                min: 1,
                max: 100_000,
            },
            crate::measurement::MeasurementSystem::Metric,
        );
        top_section = top_section
            .child(form_row(
                cat.translate("dialogs.goTo.valueLabel"),
                goto_value_control,
                cx,
            ))
            .child(
                div()
                    .text_xs()
                    .line_height(gpui_kit::relative(1.4))
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate("dialogs.goTo.hintNumber")),
            );
    }

    let w_prev = weak.clone();
    let w_next = weak.clone();
    let w_ok = weak.clone();
    let w_close = weak;
    let action_row = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .justify_between()
        .items_center()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_2()
                .child(
                    super::mnemonics::button_with_mnemonic(
                        "goto-prev",
                        Some('P'),
                        &cat.translate("dialogs.goTo.previous"),
                        super::mnemonics::current_dialog_show_mnemonics(),
                        cx,
                    )
                    .icon(lucide_15_icon(IconName::ChevronLeft))
                    .small()
                    .outline()
                    .on_click(move |_, window, app| {
                        let _ = w_prev.update(app, |view, cx| {
                            run_go_to_step(view, false, window, cx);
                        });
                    }),
                )
                .child(
                    super::mnemonics::button_with_mnemonic(
                        "goto-next",
                        Some('N'),
                        &cat.translate("dialogs.goTo.next"),
                        super::mnemonics::current_dialog_show_mnemonics(),
                        cx,
                    )
                    .icon(lucide_15_icon(IconName::ChevronRight))
                    .small()
                    .outline()
                    .on_click(move |_, window, app| {
                        let _ = w_next.update(app, |view, cx| {
                            run_go_to_step(view, true, window, cx);
                        });
                    }),
                ),
        )
        .child(
            super::mnemonics::button_with_mnemonic(
                "dlg-ok",
                Some('G'),
                &cat.translate("dialogs.goTo.dialogTitle"),
                super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .icon(lucide_15_icon(IconName::TextSearch))
            .small()
            .primary()
            .on_click(move |_, window, app| {
                let _ = w_ok.update(app, |view, cx| {
                    super::confirm_and_close_dialog(view, ActiveDialog::GoTo, window, cx);
                });
            }),
        );

    panel_col = panel_col.child(top_section).child(action_row);
    body.push(scrollable_tab_panel(
        "goto-tab-scroll",
        vec![panel_col.into_any_element()],
    ));

    let footer = dialog_footer_close_only(cat, cx, move |window, app| {
        let _ = w_close.update(app, |view, cx| close_active_modal(view, window, cx));
    });
    (body, footer)
}

pub(super) fn run_go_to_step(
    ws: &mut AppWorkspaceView,
    next: bool,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let cmd = ws.dialog_host.go_to.build_step_command(next);
    match apply_dialog_commands(ws, &[cmd], window, cx) {
        Ok(()) => {
            ws.dialog_host.go_to.validation_error = None;
            ws.scroll_to_caret_after_navigation();
        }
        Err(err) => {
            ws.dialog_host.go_to.validation_error = Some(err);
        }
    }
    cx.notify();
}

// --- Document Properties Dialog Builder ---

#[derive(Debug, Clone, Copy, PartialEq)]
struct DocPropsFieldSpec {
    label_key: &'static str,
    input_key: &'static str,
    disabled: bool,
}

fn docprops_metadata_field_specs(st: &DocumentPropertiesDialogState) -> [DocPropsFieldSpec; 6] {
    let ro = st.is_read_only;
    [
        DocPropsFieldSpec {
            label_key: "dialogs.docProps.title",
            input_key: "docprops.title",
            disabled: ro,
        },
        DocPropsFieldSpec {
            label_key: "dialogs.docProps.subject",
            input_key: "docprops.subject",
            disabled: ro,
        },
        DocPropsFieldSpec {
            label_key: "dialogs.docProps.author",
            input_key: "docprops.author",
            disabled: ro,
        },
        DocPropsFieldSpec {
            label_key: "dialogs.docProps.category",
            input_key: "docprops.category",
            disabled: ro,
        },
        DocPropsFieldSpec {
            label_key: "dialogs.docProps.keywords",
            input_key: "docprops.keywords",
            disabled: ro,
        },
        DocPropsFieldSpec {
            label_key: "dialogs.docProps.description",
            input_key: "docprops.description",
            disabled: ro,
        },
    ]
}

pub(super) fn build_document_properties_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.document_properties;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    if st.is_read_only {
        body.extend(info_banner(
            Some(&cat.translate("dialogs.docProps.readOnlyNote")),
            cx,
        ));
    }

    let mut scroll_items = Vec::new();
    scroll_items.push(section_heading(
        cat.translate("dialogs.docProps.metadataSection"),
        cx,
    ));
    let [title, subject, author, category, keywords, description] =
        docprops_metadata_field_specs(st);
    let render_stacked_field = |spec: DocPropsFieldSpec| {
        v_flex()
            .w_full()
            .min_w_0()
            .gap_0p5()
            .child(
                div()
                    .text_xs()
                    .line_height(gpui_kit::relative(1.4))
                    .text_color(cx.theme().muted_foreground)
                    .child(cat.translate(spec.label_key)),
            )
            .child(input_control_full_width_disabled(
                host,
                spec.input_key,
                spec.disabled,
            ))
            .into_any_element()
    };
    let fpn_control = if st.is_read_only {
        input_control_full_width_disabled(host, "docprops.first_page_number", true)
    } else {
        render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "docprops.first_page_number",
                kind: StepperValueKind::Integer {
                    step: 1,
                    min: 1,
                    max: 10_000,
                },
                system: ws.state.measurement_system,
                width_px: 156.0,
                cat,
            },
            cx,
        )
    };
    scroll_items.push(
        v_flex()
            .w_full()
            .min_w_0()
            .gap_1()
            .child(form_grid_pair(
                render_stacked_field(title),
                render_stacked_field(subject),
                cx,
            ))
            .child(form_grid_pair(
                render_stacked_field(author),
                render_stacked_field(category),
                cx,
            ))
            .child(form_grid_pair(
                render_stacked_field(keywords),
                render_stacked_field(description),
                cx,
            ))
            .child(form_row(
                cat.translate("dialogs.docProps.firstPageNumber"),
                fpn_control,
                cx,
            ))
            .into_any_element(),
    );
    build_document_properties_custom_section(&mut scroll_items, st, host, weak.clone(), cat, cx);
    scroll_items.push(render_docprops_timestamps_and_stats(st, cat, cx));

    body.push(
        v_flex()
            .id("docprops-body-scroll")
            .w_full()
            .min_w_0()
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scrollbar()
            .pl(px(3.0))
            .pt(px(2.0))
            .pr(px(super::DIALOG_SCROLLBAR_GUTTER_PX))
            .pb_2()
            .gap_1p5()
            .children(scroll_items)
            .into_any_element(),
    );

    let footer = if st.is_read_only {
        dialog_footer_close_only(cat, cx, move |window, app| {
            let _ = weak.update(app, |view, cx| close_active_modal(view, window, cx));
        })
    } else {
        let w_ok = weak.clone();
        let w_cancel = weak;
        dialog_footer_ok_cancel(
            cat,
            cx,
            move |window, app| {
                let _ = w_ok.update(app, |view, cx| {
                    let c = catalog(view.state.session.locale());
                    match view.dialog_host.document_properties.to_command(c) {
                        Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                        Err(err) => {
                            view.dialog_host.document_properties.validation_error = Some(err);
                            cx.notify();
                        }
                    }
                });
            },
            move |window, app| {
                let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
            },
        )
    };
    (body, footer)
}

fn render_docprops_timestamps_and_stats(
    st: &DocumentPropertiesDialogState,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let dash = "—";
    let ts_col = v_flex()
        .w(px(220.0))
        .flex_shrink_0()
        .gap_1()
        .child(section_heading(
            cat.translate("dialogs.docProps.timestampsSection"),
            cx,
        ))
        .child(
            v_flex()
                .w_full()
                .min_w_0()
                .gap_1()
                .child(stat_row(
                    cat.translate("dialogs.docProps.created"),
                    if st.created.is_empty() {
                        dash
                    } else {
                        &st.created
                    },
                    cx,
                ))
                .child(stat_row(
                    cat.translate("dialogs.docProps.modified"),
                    if st.modified.is_empty() {
                        dash
                    } else {
                        &st.modified
                    },
                    cx,
                ))
                .child(stat_row(
                    cat.translate("dialogs.docProps.lastModifiedBy"),
                    if st.last_modified_by.is_empty() {
                        dash
                    } else {
                        &st.last_modified_by
                    },
                    cx,
                )),
        )
        .into_any_element();

    let stats_left = v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(stat_row(
            cat.translate("wordCount.pages"),
            &st.pages.to_string(),
            cx,
        ))
        .child(stat_row(
            cat.translate("wordCount.words"),
            &st.words.to_string(),
            cx,
        ))
        .child(stat_row(
            cat.translate("wordCount.charsWithSpaces"),
            &st.chars_with_spaces.to_string(),
            cx,
        ));
    let stats_right = v_flex()
        .w(px(145.0))
        .flex_shrink_0()
        .gap_1()
        .child(stat_row(
            cat.translate("wordCount.paragraphs"),
            &st.paragraphs.to_string(),
            cx,
        ))
        .child(stat_row(
            cat.translate("navigator.tables"),
            &st.tables.to_string(),
            cx,
        ))
        .child(stat_row(
            cat.translate("navigator.images"),
            &st.images.to_string(),
            cx,
        ));
    let stats_col = v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(section_heading(
            cat.translate("dialogs.docProps.statsSection"),
            cx,
        ))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .items_start()
                .gap_4()
                .child(stats_left)
                .child(stats_right),
        )
        .into_any_element();
    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_start()
        .gap_4()
        .child(ts_col)
        .child(stats_col)
        .into_any_element()
}

fn custom_prop_type_label(cat: &Catalog, prop_type: CustomPropertyType) -> String {
    match prop_type {
        CustomPropertyType::Text => cat.translate("dialogs.docProps.customTypeText"),
        CustomPropertyType::Number => cat.translate("dialogs.docProps.customTypeNumber"),
        CustomPropertyType::Date => cat.translate("dialogs.docProps.customTypeDate"),
        CustomPropertyType::Boolean => cat.translate("dialogs.docProps.customTypeBoolean"),
    }
}

fn build_document_properties_custom_section(
    body: &mut Vec<AnyElement>,
    st: &DocumentPropertiesDialogState,
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) {
    body.push(section_heading(
        cat.translate("dialogs.docProps.customSection"),
        cx,
    ));
    let mut rows = v_flex().w_full().min_w_0().gap_1p5();
    if st.custom_properties.is_empty() {
        rows = rows.child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(cat.translate("dialogs.docProps.customEmpty")),
        );
    } else {
        for (idx, item) in st.custom_properties.iter().enumerate() {
            let mut row = h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .w(px(150.0))
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(item.name.clone()),
                )
                .child(
                    div()
                        .w(px(76.0))
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(custom_prop_type_label(cat, item.prop_type)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_xs()
                        .truncate()
                        .child(item.value.clone()),
                );
            if !st.is_read_only {
                let w_del = weak.clone();
                row = row.child(
                    Button::new(SharedString::from(format!("docprops-custom-del-{idx}")))
                        .icon(lucide_15_icon(IconName::Trash))
                        .tooltip(cat.translate("dialogs.docProps.customRemove"))
                        .small()
                        .outline()
                        .flex_shrink_0()
                        .on_click(move |_, _, app| {
                            let _ = w_del.update(app, |view, cx| {
                                view.dialog_host
                                    .document_properties
                                    .remove_custom_property(idx);
                                cx.notify();
                            });
                        }),
                );
            }
            rows = rows.child(row);
        }
    }
    body.push(
        div()
            .w_full()
            .min_w_0()
            .h(px(96.0))
            .flex_shrink_0()
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .overflow_hidden()
            .child(
                div()
                    .id("docprops-custom-scroll")
                    .size_full()
                    .overflow_y_scrollbar()
                    .p_2()
                    .pr(px(super::DIALOG_SCROLLBAR_GUTTER_PX + 6.0))
                    .child(rows),
            )
            .into_any_element(),
    );

    if st.is_read_only {
        return;
    }
    let types = [
        CustomPropertyType::Text,
        CustomPropertyType::Number,
        CustomPropertyType::Date,
        CustomPropertyType::Boolean,
    ];
    let type_options: Vec<(CustomPropertyType, String)> = types
        .into_iter()
        .map(|kind| (kind, custom_prop_type_label(cat, kind)))
        .collect();
    let w_t = weak.clone();
    let type_dd = render_dropdown_selector(
        "docprops-ct-dd",
        &type_options,
        st.custom_new_type,
        160.0,
        move |kind, _, app| {
            let _ = w_t.update(app, |view, cx| {
                view.dialog_host.document_properties.custom_new_type = kind;
                view.dialog_host.document_properties.validation_error = None;
                cx.notify();
            });
        },
        cx,
    );
    let w_add = weak;
    let add_grid = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_2()
        .child(
            div()
                .w(px(160.0))
                .child(input_control_full_width(host, "docprops.custom_name")),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(input_control_full_width(host, "docprops.custom_value")),
        )
        .child(
            Button::new("docprops-custom-add")
                .icon(lucide_15_icon(IconName::Plus))
                .label(cat.translate("dialogs.docProps.customAdd"))
                .small()
                .outline()
                .on_click(move |_, window, app| {
                    let _ = w_add.update(app, |view, cx| {
                        let c = catalog(view.state.session.locale());
                        if view.dialog_host.document_properties.add_custom_property(c) {
                            view.dialog_host
                                .set_input_text("docprops.custom_name", "", window, cx);
                            view.dialog_host.set_input_text(
                                "docprops.custom_value",
                                "",
                                window,
                                cx,
                            );
                        }
                        cx.notify();
                    });
                }),
        )
        .into_any_element();
    body.push(form_row(
        cat.translate("dialogs.docProps.customType"),
        type_dd,
        cx,
    ));
    body.push(add_grid);
}

fn stat_row(label: String, value: &str, cx: &App) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .justify_between()
        .gap_2()
        .text_xs()
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(cx.theme().muted_foreground)
                .child(label),
        )
        .child(
            div()
                .flex_shrink_0()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(cx.theme().foreground)
                .child(value.to_owned()),
        )
        .into_any_element()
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

pub(super) fn execute_batch_export_dialog(ws: &mut AppWorkspaceView, cat: &Catalog) -> bool {
    let (dir, formats) = match ws.dialog_host.batch_export.validate(cat) {
        Ok(pair) => pair,
        Err(err) => {
            ws.dialog_host.batch_export.validation_error = Some(err);
            return false;
        }
    };
    match execute_batch_export(&mut ws.state, &dir, &formats) {
        Ok(report) if report.errors.is_empty() => {
            ws.dialog_host.batch_export.validation_error = None;
            true
        }
        Ok(report) => {
            let msg = report
                .errors
                .into_iter()
                .map(|(fmt, err)| format!("{fmt}: {err}"))
                .collect::<Vec<_>>()
                .join("; ");
            ws.dialog_host.batch_export.validation_error = Some(msg);
            false
        }
        Err(err) => {
            ws.dialog_host.batch_export.validation_error = Some(err.to_string());
            false
        }
    }
}

pub(super) fn build_batch_export_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.batch_export;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let w_all = weak.clone();
    let w_none = weak.clone();
    body.push(
        h_flex()
            .flex_row_dir(cx)
            .w_full()
            .justify_between()
            .items_center()
            .child(section_heading(
                cat.translate("dialogs.batchExport.formatsHeading"),
                cx,
            ))
            .child(
                h_flex()
                    .flex_row_dir(cx)
                    .gap_1p5()
                    .child(
                        Button::new("batch-export-select-all")
                            .small()
                            .outline()
                            .label(cat.translate("dialogs.batchExport.selectAll"))
                            .on_click(move |_, _, app| {
                                let _ = w_all.update(app, |view, cx| {
                                    view.dialog_host.batch_export.select_all();
                                    cx.notify();
                                });
                            }),
                    )
                    .child(
                        Button::new("batch-export-select-none")
                            .small()
                            .outline()
                            .label(cat.translate("dialogs.batchExport.selectNone"))
                            .on_click(move |_, _, app| {
                                let _ = w_none.update(app, |view, cx| {
                                    view.dialog_host.batch_export.clear_all();
                                    cx.notify();
                                });
                            }),
                    ),
            )
            .into_any_element(),
    );

    let mut fmt_box = v_flex()
        .w_full()
        .min_w_0()
        .border_1()
        .border_color(cx.theme().border)
        .rounded_md()
        .p_2p5()
        .gap_1p5();
    for pair in BATCH_EXPORT_FORMATS.chunks(2) {
        let left_spec = pair[0];
        let w_left = weak.clone();
        let left_cb = render_checkbox_line(
            left_spec.id,
            cat.translate(left_spec.label_key),
            st.is_selected(left_spec.id),
            move |checked, _, app| {
                let _ = w_left.update(app, |view, cx| {
                    view.dialog_host
                        .batch_export
                        .toggle_format(left_spec.id, *checked);
                    cx.notify();
                });
            },
        );
        let right_cb = if let Some(right_spec) = pair.get(1) {
            let w_right = weak.clone();
            render_checkbox_line(
                right_spec.id,
                cat.translate(right_spec.label_key),
                st.is_selected(right_spec.id),
                move |checked, _, app| {
                    let _ = w_right.update(app, |view, cx| {
                        view.dialog_host
                            .batch_export
                            .toggle_format(right_spec.id, *checked);
                        cx.notify();
                    });
                },
            )
        } else {
            div().into_any_element()
        };
        fmt_box = fmt_box.child(form_grid_pair(left_cb, right_cb, cx));
    }
    body.push(fmt_box.into_any_element());

    let w_browse = weak.clone();
    body.push(form_row(
        cat.translate("dialogs.batchExport.targetFolder"),
        h_flex()
            .flex_row_dir(cx)
            .w_full()
            .min_w_0()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(input_control_full_width(host, "batch_export.dir")),
            )
            .child(
                Button::new("batch-export-browse")
                    .small()
                    .flex_shrink_0()
                    .outline()
                    .icon(lucide_15_icon(IconName::FolderOpen))
                    .label(cat.translate("dialogs.batchExport.browse"))
                    .on_click(move |_, window, app| {
                        let _ = w_browse.update(app, |view, cx| {
                            view.open_native_folder_dialog_for_batch_export(window, cx);
                        });
                    }),
            ),
        cx,
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .justify_end()
        .gap_2()
        .child(
            super::mnemonics::button_with_mnemonic(
                "dlg-cancel",
                Some('C'),
                &cat.translate("common.cancel"),
                super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .small()
            .outline()
            .on_click(move |_, window, app| {
                let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
            }),
        )
        .child(
            super::mnemonics::button_with_mnemonic(
                "dlg-ok",
                Some('A'),
                &cat.translate("dialogs.batchExport.exportButton"),
                super::mnemonics::current_dialog_show_mnemonics(),
                cx,
            )
            .icon(lucide_15_icon(IconName::FolderOutput))
            .small()
            .primary()
            .on_click(move |_, window, app| {
                let _ = w_ok.update(app, |view, cx| {
                    super::confirm_and_close_dialog(view, ActiveDialog::BatchExport, window, cx);
                });
            }),
        )
        .into_any_element();
    (body, footer)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_commands::{ChromeMode, EditorSession, SessionConfig};
    use rocx_contracts::{DocumentViewMode, UiThemePreference};
    use rocx_i18n::{Locale, catalog};
    use rocx_store::{TemplateUpdateOutcome, read_core_properties};

    use crate::measurement::MeasurementSystem;
    use crate::profile::{DesktopSettings, ProfilePaths, ProfilePathsDesktopExt as _};
    use crate::state::DocumentWindowState;

    use super::{
        DirectionChoice, DocumentPropertiesDialogState, GoToDialogState, GoToTargetKind,
        InsertSymbolDialogState, SettingsDialogState, SettingsTab, SymbolCategory,
        TableGridPickerState,
    };

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rocx-shell-dlg-{prefix}-{}-{seq}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp test dir");
            Self(dir)
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn verify_symbol_and_goto_core(cat: &rocx_i18n::Catalog, settings: &DesktopSettings) {
        let mut sym = InsertSymbolDialogState::from_settings(settings);
        assert_eq!(sym.recent_symbols, vec!["§", "€"]);
        sym.search_query = "U+20AC".to_owned();
        let filtered = sym.filtered_entries();
        assert!(!filtered.is_empty(), "U+20AC must match Euro sign");
        assert_eq!(filtered[0].glyph, "€");
        sym.search_query.clear();
        sym.category = SymbolCategory::Common;
        let common = sym.filtered_entries();
        assert!(common.len() > 8);
        sym.selected_glyph = common[0].glyph.to_owned();
        assert!(sym.select_by_arrow(1, 0));
        assert_eq!(sym.selected_glyph, common[8].glyph);
        let sym_cmd = sym.to_command(cat).expect("valid symbol command");
        assert_eq!(sym_cmd.command.as_str(), "insert.symbol");

        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut goto = GoToDialogState::from_session(&session);
        goto.target_kind = GoToTargetKind::Page;
        goto.input_text = "+2".to_owned();
        let rel_cmd = goto.build_value_command(cat).expect("relative goto");
        assert_eq!(rel_cmd.command.as_str(), "nav.goTo");
        assert_eq!(rel_cmd.params["value"], "+2");
        goto.input_text = "invalid_num".to_owned();
        assert!(goto.build_value_command(cat).is_err());

        goto.target_kind = GoToTargetKind::Bookmark;
        goto.input_text = "#Intro".to_owned();
        let bm_cmd = goto.build_value_command(cat).expect("bookmark goto");
        assert_eq!(bm_cmd.params["kind"], "bookmark");
        assert_eq!(bm_cmd.params["name"], "Intro");
        assert_eq!(goto.build_step_command(true).params["direction"], "next");
    }

    fn verify_docprops_settings_and_table_core(cat: &rocx_i18n::Catalog, profile: &ProfilePaths) {
        let mut prop_session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut props = DocumentPropertiesDialogState::from_session(&mut prop_session);
        assert!(props.paragraphs >= 1);
        props.title = "Quarterly Report".to_owned();
        props.author = "Ada Lovelace".to_owned();
        let prop_cmd = props.to_command(cat).expect("valid doc.setProperties");
        assert_eq!(prop_cmd.command.as_str(), "doc.setProperties");
        assert_eq!(prop_cmd.params["title"], "Quarterly Report");
        prop_session
            .execute_command(prop_cmd)
            .expect("commit properties");
        assert_eq!(
            read_core_properties(prop_session.package())
                .title
                .as_deref(),
            Some("Quarterly Report")
        );
        props.keywords = "x".repeat(5000);
        assert!(props.to_command(cat).is_err(), "must reject > 4 KiB");
        props.keywords = "ok\u{0001}".to_owned();
        assert!(props.to_command(cat).is_err(), "must reject XML 1.0 ctrl");

        assert_eq!(SettingsTab::ALL.len(), 7);
        assert!(SettingsTab::ALL.contains(&SettingsTab::Keyboard));
        assert!(SettingsTab::ALL.contains(&SettingsTab::FileAssociations));
        assert!(SettingsTab::ALL.contains(&SettingsTab::Features));
        assert_eq!(
            SettingsTab::Features.label_key(),
            "dialogs.settings.featuresTab"
        );
        assert_eq!(
            SettingsTab::FileAssociations.label_key(),
            "dialogs.settings.fileAssociationsTab"
        );
        let win_state = DocumentWindowState::from_startup(
            prop_session,
            profile.clone(),
            DesktopSettings::default(),
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut cfg = SettingsDialogState::from_state(&win_state);
        cfg.apply_association_preset(rocx_install::AssociationPreset::Recommended);
        assert!(cfg.file_associations.contains(&rocx_io::FormatId::Docx));
        assert!(cfg.file_associations.contains(&rocx_io::FormatId::Dotx));
        assert!(!cfg.file_associations.contains(&rocx_io::FormatId::Docm));
        assert!(!cfg.file_associations.contains(&rocx_io::FormatId::Dotm));
        assert!(!cfg.file_associations.contains(&rocx_io::FormatId::Pdf));
        cfg.apply_association_preset(rocx_install::AssociationPreset::Office);
        assert!(cfg.file_associations.contains(&rocx_io::FormatId::Docm));
        assert!(cfg.file_associations.contains(&rocx_io::FormatId::Dotm));
        cfg.toggle_association_format(rocx_io::FormatId::Pdf);
        assert!(cfg.file_associations.contains(&rocx_io::FormatId::Pdf));
        cfg.apply_association_preset(rocx_install::AssociationPreset::None);
        assert!(cfg.file_associations.is_empty());

        cfg.ui_scale_pct_text = "125%".to_owned();
        let (cmds, _) = cfg.build_commands_and_changes(cat).expect("valid settings");
        assert!(
            cmds.iter().any(|c| c.command.as_str() == "view.setUiScale"),
            "settings must emit view.setUiScale"
        );
        cfg.ui_scale_pct_text = "300%".to_owned();
        assert!(cfg.build_commands_and_changes(cat).is_err());

        verify_table_grid_core(cat);
    }

    fn verify_table_grid_core(cat: &rocx_i18n::Catalog) {
        let mut grid = TableGridPickerState::default();
        grid.hover(8, 10);
        assert_eq!(grid.hovered, Some((8, 10)));
        assert!(grid.caption(cat).contains("10") && grid.caption(cat).contains('8'));
        let payload = TableGridPickerState::insert_payload(8, 10).expect("10x8 valid");
        assert_eq!(payload["rows"], 8);
        assert_eq!(payload["cols"], 10);
        assert!(TableGridPickerState::insert_payload(9, 10).is_none());
        assert!(TableGridPickerState::insert_payload(8, 11).is_none());
    }

    #[test]
    fn shell_dialogs_symbol_goto_properties_settings_and_table_grid_validate_and_dispatch() {
        let cat = catalog(Locale::En);
        let tmp = TempDirGuard::new("t7");
        let profile = ProfilePaths::from_root(&tmp.0);
        let mut settings = profile.ensure_initialized().expect("init profile");
        settings.recent_symbols = vec!["§".to_owned(), "€".to_owned()];

        verify_symbol_and_goto_core(cat, &settings);
        verify_docprops_settings_and_table_core(cat, &profile);
    }

    fn verify_recent_symbols_and_symbol_edges(
        cat: &rocx_i18n::Catalog,
        profile: &ProfilePaths,
        mut settings: DesktopSettings,
    ) -> DesktopSettings {
        for i in 0..20 {
            let ch = char::from_u32(0x03B1 + i).expect("greek");
            assert!(settings.record_recent_symbol(&ch.to_string()));
        }
        settings.recent_symbols.push("\u{0000}bad".to_owned());
        settings.recent_symbols.push("   ".to_owned());
        let path = profile.settings_path();
        settings.save(&path).expect("save bounded symbols");
        let loaded = DesktopSettings::load(&path).expect("load sanitized symbols");
        assert_eq!(loaded.recent_symbols.len(), 16);
        assert!(loaded.recent_symbols.iter().all(|s| !s.contains('\0')));

        let mut sym = InsertSymbolDialogState::from_settings(&loaded);
        sym.search_query = "Copyright".to_owned();
        assert_eq!(sym.filtered_entries()[0].glyph, "©");
        sym.search_query.clear();
        for category in SymbolCategory::ALL {
            sym.category = category;
            assert!(!sym.filtered_entries().is_empty());
        }
        sym.category = SymbolCategory::Common;
        sym.selected_glyph = sym.filtered_entries()[8].glyph.to_owned();
        assert!(sym.select_by_arrow(-1, 0));
        assert_eq!(sym.selected_glyph, sym.filtered_entries()[0].glyph);
        sym.selected_glyph = "\u{0007}".to_owned();
        assert!(sym.to_command(cat).is_err());
        loaded
    }

    fn verify_goto_and_readonly_docprops_edges(cat: &rocx_i18n::Catalog) {
        verify_goto_target_edges(cat);
        verify_docprops_and_custom_props_edges(cat);
    }

    fn verify_goto_target_edges(cat: &rocx_i18n::Catalog) {
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut goto = GoToDialogState::from_session(&session);
        for kind in GoToTargetKind::ALL {
            goto.target_kind = kind;
            assert!(!kind.as_cmd_kind().is_empty());
            assert!(!cat.translate(kind.label_key()).starts_with("??"));
            let _ = kind.icon();
            assert_eq!(
                kind.uses_object_list(),
                !matches!(kind, GoToTargetKind::Page | GoToTargetKind::Line)
            );
        }
        let mut nav = crate::ui::object_navigator::ObjectNavigatorModel::default();
        nav.categories
            .push(crate::ui::object_navigator::NavigatorCategoryGroup {
                kind: crate::ui::object_navigator::NavigatorObjectKind::Tables,
                total_count: 1,
                items: vec![crate::ui::object_navigator::NavigatorObjectItem {
                    kind: crate::ui::object_navigator::NavigatorObjectKind::Tables,
                    index: 0,
                    label: "Table 1 (3x2)".to_owned(),
                    detail: "p. 2".to_owned(),
                    target_paragraph_id: Some(rocx_contracts::NodeId(42)),
                    target_node_id: None,
                    target_part_id: None,
                    bookmark_name: None,
                    page_index: Some(1),
                }],
            });
        goto.populate_from_navigator(&nav);
        goto.target_kind = GoToTargetKind::Table;
        goto.selected_object_index = Some(0);
        let table_cmd = goto.build_value_command(cat).expect("selected table cmd");
        assert_eq!(table_cmd.params["paragraphId"], 42);
        goto.selected_object_index = None;
        goto.target_kind = GoToTargetKind::Page;
        goto.input_text = "0".to_owned();
        assert!(goto.build_value_command(cat).is_err());
        goto.input_text = "+0".to_owned();
        assert!(goto.build_value_command(cat).is_err());
        goto.input_text = "1".to_owned();
        assert_eq!(
            goto.build_value_command(cat).expect("page 1").params["value"],
            1
        );
        goto.target_kind = GoToTargetKind::Bookmark;
        goto.input_text = " # ".to_owned();
        assert!(goto.build_value_command(cat).is_err());

        let mut remembered = std::collections::BTreeMap::new();
        let mut last_target = GoToTargetKind::Page;
        let mut g_state = GoToDialogState::prepare_from_session(&session, &remembered, last_target);
        assert_eq!(g_state.target_kind, GoToTargetKind::Page);
        assert_eq!(g_state.input_text, "1");
        g_state.input_text = "5".to_owned();
        g_state.switch_target(GoToTargetKind::Section, &mut remembered, &mut last_target);
        assert_eq!(g_state.target_kind, GoToTargetKind::Section);
        assert_eq!(g_state.input_text, "1");
        g_state.input_text = "3".to_owned();
        g_state.switch_target(GoToTargetKind::Page, &mut remembered, &mut last_target);
        assert_eq!(g_state.input_text, "5");
        remembered.insert(GoToTargetKind::Page, "5".to_owned());
        last_target = GoToTargetKind::Section;
        remembered.insert(GoToTargetKind::Section, "3".to_owned());
        let reopened = GoToDialogState::prepare_from_session(&session, &remembered, last_target);
        assert_eq!(reopened.target_kind, GoToTargetKind::Section);
        assert_eq!(reopened.input_text, "3");
    }

    fn verify_docprops_and_custom_props_edges(cat: &rocx_i18n::Catalog) {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank2");
        session.set_view_mode(DocumentViewMode::ReadMode);
        let ro_props = DocumentPropertiesDialogState::from_session(&mut session);
        assert!(ro_props.is_read_only);
        assert!(ro_props.to_command(cat).is_err());

        let mut props_session = EditorSession::new_blank(SessionConfig::default()).expect("blank3");
        let mut dp = DocumentPropertiesDialogState::from_session(&mut props_session);
        dp.title = "Saved Title".to_owned();
        dp.keywords = "alpha, beta".to_owned();
        dp.first_page_number_text = "4".to_owned();
        dp.custom_new_name = "Project".to_owned();
        dp.custom_new_type = rocx_contracts::CustomPropertyType::Text;
        dp.custom_new_value = "Rocx".to_owned();
        assert!(dp.add_custom_property(cat));
        dp.custom_new_name = "Count".to_owned();
        dp.custom_new_type = rocx_contracts::CustomPropertyType::Number;
        dp.custom_new_value = "not-a-number".to_owned();
        assert!(!dp.add_custom_property(cat));
        assert!(dp.validation_error.is_some());
        dp.custom_new_value = "9".to_owned();
        assert!(dp.add_custom_property(cat));

        props_session
            .execute_command(dp.to_command(cat).expect("cmd"))
            .expect("commit");
        let dp_reloaded = DocumentPropertiesDialogState::from_session(&mut props_session);
        assert_eq!(dp_reloaded.title, "Saved Title");
        assert_eq!(dp_reloaded.keywords, "alpha, beta");
        assert_eq!(dp_reloaded.first_page_number_text, "4");
        assert_eq!(dp_reloaded.initial_first_page_number, Some(4));
        assert_eq!(dp_reloaded.custom_properties.len(), 2);
        assert_eq!(dp_reloaded.custom_properties[0].name, "Project");
    }

    fn verify_settings_execution_and_persistence_edges(
        cat: &rocx_i18n::Catalog,
        profile: &ProfilePaths,
        loaded: DesktopSettings,
    ) {
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut state = DocumentWindowState::from_startup(
            session,
            profile.clone(),
            loaded,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut cfg = SettingsDialogState::from_state(&state);
        cfg.locale = Locale::Ar;
        cfg.direction = DirectionChoice::Ltr;
        cfg.chrome_mode = ChromeMode::ClassicMenus;
        cfg.measurement_system = MeasurementSystem::Imperial;
        cfg.theme = UiThemePreference::Dark;
        cfg.dark_canvas = true;
        cfg.show_gridlines = true;
        cfg.snap_to_grid = true;
        cfg.show_baseline_grid = true;
        cfg.show_boundaries = true;
        cfg.show_style_spotlight = true;
        cfg.composer_mode = rocx_contracts::ParagraphComposerMode::MultiLine;
        cfg.grid_spacing_pt_text = "18 pt".to_owned();
        cfg.baseline_step_pt_text = "14 pt".to_owned();
        cfg.ui_scale_pct_text = "150%".to_owned();
        cfg.reviewer_author = "Grace Hopper".to_owned();
        cfg.new_dict_word = "RocxWordTest".to_owned();
        cfg.add_dictionary_word(profile, &mut state.session, cat)
            .expect("add custom dict word");
        assert!(cfg.custom_dict_words.iter().any(|w| w == "rocxwordtest"));
        cfg.new_dict_word = "two words".to_owned();
        assert!(
            cfg.add_dictionary_word(profile, &mut state.session, cat)
                .is_err()
        );

        let (cmds, host_changes) = cfg.build_commands_and_changes(cat).expect("build cmds");
        for cmd in cmds {
            state
                .session
                .execute_command(cmd)
                .expect("exec setting cmd");
        }
        assert_eq!(state.session.locale(), Locale::Ar);
        assert_eq!(state.session.direction(), rocx_i18n::TextDirection::Ltr);
        assert_eq!(state.session.chrome_mode(), ChromeMode::ClassicMenus);
        assert_eq!(state.session.ui_theme_preference(), UiThemePreference::Dark);
        assert_eq!(
            rocx_store::read_paragraph_composer(state.session.package()),
            rocx_contracts::ParagraphComposerMode::MultiLine
        );
        assert!((state.session.ui_scale().factor() - 1.5).abs() < 0.01);
        assert_eq!(host_changes.measurement_system, MeasurementSystem::Imperial);
        assert_eq!(
            host_changes.reviewer_author.as_deref(),
            Some("Grace Hopper")
        );

        cfg.grid_spacing_pt_text = "2 pt".to_owned();
        assert!(cfg.build_commands_and_changes(cat).is_err());

        let mut grid = TableGridPickerState::default();
        grid.hover(3, 4);
        assert_eq!(grid.hovered, Some((3, 4)));
        grid.hover(0, 4);
        assert_eq!(grid.hovered, None);
        assert_eq!(
            grid.caption(cat),
            cat.translate("dialogs.insertTable.dialogTitle")
        );

        state.measurement_system = MeasurementSystem::Imperial;
        state.settings.measurement_system = Some(MeasurementSystem::Imperial);
        state
            .sync_and_persist_settings()
            .expect("persist measurement");
        let reloaded = DesktopSettings::load(&profile.settings_path()).expect("reload settings");
        assert_eq!(
            reloaded.measurement_system,
            Some(MeasurementSystem::Imperial)
        );
        let restored = DocumentWindowState::from_startup(
            EditorSession::new_blank(SessionConfig::default()).expect("blank2"),
            profile.clone(),
            reloaded,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        assert_eq!(restored.measurement_system, MeasurementSystem::Imperial);
    }

    #[test]
    fn symbol_recent_persistence_goto_edges_docprops_readonly_and_settings_tabs_edge_cases() {
        let cat = catalog(Locale::En);
        let tmp = TempDirGuard::new("edges");
        let profile = ProfilePaths::from_root(&tmp.0);
        let settings = profile.ensure_initialized().expect("init");
        let loaded = verify_recent_symbols_and_symbol_edges(cat, &profile, settings);
        verify_goto_and_readonly_docprops_edges(cat);
        verify_settings_execution_and_persistence_edges(cat, &profile, loaded);
    }

    #[test]
    fn shell_dialogs_ui_i18n_keys_resolve_cleanly_across_all_locales() {
        const KEYS: &[&str] = &[
            "common.close",
            "desktop.chromeModeClassic",
            "desktop.chromeModeModern",
            "desktop.find",
            "desktop.interfaceLanguage",
            "desktop.replace",
            "dialogs.docProps.author",
            "dialogs.docProps.category",
            "dialogs.docProps.created",
            "dialogs.docProps.description",
            "dialogs.docProps.invalidField",
            "dialogs.docProps.keywords",
            "dialogs.docProps.lastModifiedBy",
            "dialogs.docProps.metadataSection",
            "dialogs.docProps.modified",
            "dialogs.docProps.readOnlyNote",
            "dialogs.docProps.statsSection",
            "dialogs.docProps.subject",
            "dialogs.docProps.timestampsSection",
            "dialogs.docProps.title",
            "dialogs.goTo.bookmarkName",
            "dialogs.goTo.dialogTitle",
            "dialogs.goTo.hintBookmark",
            "dialogs.goTo.hintNumber",
            "dialogs.goTo.invalidInput",
            "dialogs.goTo.next",
            "dialogs.goTo.previous",
            "dialogs.goTo.targetBookmark",
            "dialogs.goTo.targetComment",
            "dialogs.goTo.targetEndnote",
            "dialogs.goTo.targetFootnote",
            "dialogs.goTo.targetGraphic",
            "dialogs.goTo.targetHeading",
            "dialogs.goTo.targetKind",
            "dialogs.goTo.targetLine",
            "dialogs.goTo.targetPage",
            "dialogs.goTo.targetSection",
            "dialogs.goTo.targetTable",
            "dialogs.goTo.valueLabel",
            "dialogs.insertSymbol.catArrows",
            "dialogs.insertSymbol.catBoxShapes",
            "dialogs.insertSymbol.catCommon",
            "dialogs.insertSymbol.catCurrency",
            "dialogs.insertSymbol.catGreek",
            "dialogs.insertSymbol.catLatinExt",
            "dialogs.insertSymbol.catMath",
            "dialogs.insertSymbol.catPunctuation",
            "dialogs.insertSymbol.emptySearch",
            "dialogs.insertSymbol.recentHeading",
            "dialogs.insertSymbol.selectedCodepoint",
            "dialogs.insertTable.dialogTitle",
            "dialogs.insertTable.moreAction",
            "dialogs.settings.addDictionaryWord",
            "dialogs.settings.appearanceTab",
            "dialogs.settings.authorName",
            "dialogs.settings.baselineStepPt",
            "dialogs.settings.chromeMode",
            "dialogs.settings.customDictAddError",
            "dialogs.settings.darkCanvas",
            "dialogs.settings.dialogTitle",
            "dialogs.settings.directionAuto",
            "dialogs.settings.directionLtr",
            "dialogs.settings.directionRtl",
            "dialogs.settings.editingTab",
            "dialogs.settings.generalTab",
            "dialogs.settings.gridSpacingPt",
            "dialogs.settings.interfaceDirection",
            "dialogs.settings.keyboardCapturePrompt",
            "dialogs.settings.keyboardCapturing",
            "dialogs.settings.keyboardCommandCol",
            "dialogs.settings.keyboardConflictWarn",
            "dialogs.settings.keyboardCustomBadge",
            "dialogs.settings.keyboardEmptySearch",
            "dialogs.settings.keyboardHookHint",
            "dialogs.settings.keyboardInvalidChord",
            "dialogs.settings.keyboardNoSelection",
            "dialogs.settings.keyboardReassign",
            "dialogs.settings.keyboardResetAll",
            "dialogs.settings.keyboardResetSelected",
            "dialogs.settings.keyboardSearchPlaceholder",
            "dialogs.settings.keyboardShortcutCol",
            "dialogs.settings.keyboardTab",
            "dialogs.settings.keyboardUnbind",
            "dialogs.settings.keyboardUnbound",
            "dialogs.settings.measurementImperial",
            "dialogs.settings.measurementMetric",
            "dialogs.settings.measurementUnit",
            "dialogs.settings.proofingTab",
            "dialogs.settings.showStartScreen",
            "dialogs.validation.invalidNumber",
            "navigator.images",
            "navigator.tables",
            "qat.resetDefaults",
            "qat.title",
            "view.baselineGrid",
            "view.boundaries",
            "view.gridlines",
            "view.snapToGrid",
            "view.styleSpotlight",
            "view.theme",
            "view.themeDark",
            "view.themeHighContrastDark",
            "view.themeLight",
            "view.themeSystem",
            "view.uiScale",
            "wordCount.charsWithSpaces",
            "wordCount.pages",
            "wordCount.paragraphs",
            "wordCount.words",
        ];

        for locale in Locale::ALL {
            let cat = catalog(locale);
            for key in KEYS {
                let text = cat.translate(key);
                assert!(
                    !text.trim().is_empty() && !text.starts_with("??"),
                    "missing shell_dialogs key `{key}` in {locale:?}: {text}"
                );
            }
        }
    }

    #[test]
    fn settings_keyboard_tab_search_capture_conflict_reassign_unbind_reset_and_persistence() {
        use rocx_commands::{KeyCode, KeyModifiers, KeyPlatform, ShortcutKeyChord};

        let cat = catalog(Locale::En);
        let tmp = TempDirGuard::new("kbd-tab");
        let profile = ProfilePaths::from_root(&tmp.0);
        let settings = profile.ensure_initialized().expect("init");
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut state = DocumentWindowState::from_startup(
            session,
            profile.clone(),
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );

        let mut cfg = SettingsDialogState::from_state(&state);
        cfg.tab = SettingsTab::Keyboard;

        // Search by command id, localized label, or chord.
        cfg.keyboard_search_query = "text.bold".to_owned();
        let bold_matches = cfg.filtered_shortcuts(KeyPlatform::Windows, cat);
        assert_eq!(bold_matches.len(), 1);
        assert_eq!(bold_matches[0].action_id, "text.bold");

        cfg.keyboard_search_query = "Ctrl+I".to_owned();
        let italic_matches = cfg.filtered_shortcuts(KeyPlatform::Windows, cat);
        assert!(italic_matches.iter().any(|e| e.action_id == "text.italic"));

        // Select text.bold and reject bare char capture.
        cfg.keyboard_search_query.clear();
        cfg.selected_shortcut_action_id = Some("text.bold".to_owned());
        cfg.capturing_shortcut = true;
        cfg.handle_captured_chord(
            KeyPlatform::Windows,
            ShortcutKeyChord {
                modifiers: KeyModifiers::NONE,
                key: KeyCode::Char('a'),
            },
            cat,
        );
        assert!(cfg.validation_error.is_some());

        // Capture conflicting Ctrl+I -> populates pending_conflict; confirm_reassign_conflict resolves.
        let ctrl_i = ShortcutKeyChord {
            modifiers: KeyModifiers::PRIMARY,
            key: KeyCode::Char('i'),
        };
        cfg.handle_captured_chord(KeyPlatform::Windows, ctrl_i, cat);
        let conflict = cfg.pending_conflict.clone().expect("conflict expected");
        assert_eq!(conflict.existing_command, "text.italic");
        cfg.confirm_reassign_conflict(KeyPlatform::Windows);
        assert!(cfg.pending_conflict.is_none());
        assert_eq!(
            cfg.selected_shortcut_entry(KeyPlatform::Windows)
                .expect("bold entry")
                .effective_chord,
            Some(ctrl_i)
        );

        // Commit via apply_settings_changes_to_state and verify persistence on disk.
        let (_, changes) = cfg.build_commands_and_changes(cat).expect("valid settings");
        super::apply_settings_changes_to_state(&mut state, &changes);
        let reloaded = DesktopSettings::load(&profile.settings_path()).expect("reload");
        assert_eq!(
            reloaded
                .custom_shortcuts
                .overrides
                .get("text.bold")
                .and_then(|o| o.chord),
            Some(ctrl_i)
        );
        assert_eq!(
            reloaded
                .custom_shortcuts
                .overrides
                .get("text.italic")
                .map(|o| o.chord),
            Some(None)
        );

        // Unbind, Reset Selected, Reset All Defaults.
        let mut cfg2 = SettingsDialogState::from_state(&state);
        cfg2.selected_shortcut_action_id = Some("text.bold".to_owned());
        cfg2.unbind_selected_shortcut(KeyPlatform::Windows);
        assert_eq!(
            cfg2.selected_shortcut_entry(KeyPlatform::Windows)
                .expect("bold unbound")
                .effective_chord,
            None
        );
        cfg2.reset_selected_shortcut();
        assert_eq!(
            cfg2.selected_shortcut_entry(KeyPlatform::Windows)
                .expect("bold reset")
                .effective_chord,
            Some(ShortcutKeyChord {
                modifiers: KeyModifiers::PRIMARY,
                key: KeyCode::Char('b'),
            })
        );
        cfg2.reset_all_shortcuts();
        assert!(cfg2.custom_shortcuts.overrides.is_empty());

        // Command labels resolve cleanly for parameterized and ui.* commands.
        assert!(
            !super::shortcut_command_label("paragraph.align", r#"{"align":"center"}"#, cat)
                .is_empty()
        );
        assert!(!super::shortcut_command_label("ui.openFind", "{}", cat).is_empty());
    }

    #[test]
    fn keyboard_shortcut_labels_resolve_without_sentinels_across_all_14_locales() {
        use rocx_commands::{CustomKeymap, KeyPlatform, list_effective_shortcuts};

        let defaults = CustomKeymap::default();
        for locale in Locale::ALL {
            let cat = catalog(locale);
            for &(cmd, key) in super::COMMAND_LABEL_KEYS {
                let translated = cat.translate(key);
                assert!(
                    !translated.trim().is_empty() && !translated.starts_with("??"),
                    "broken COMMAND_LABEL_KEYS entry ({cmd:?}, {key:?}) in {locale:?}: {translated}"
                );
                let label = super::shortcut_command_label(cmd, "{}", cat);
                assert!(
                    !label.trim().is_empty() && !label.contains("??") && label != cmd,
                    "command `{cmd}` fell back to sentinel or raw id in {locale:?}: {label}"
                );
            }

            for platform in [KeyPlatform::Windows, KeyPlatform::MacOs] {
                for entry in list_effective_shortcuts(platform, &defaults) {
                    let label =
                        super::shortcut_command_label(&entry.command, &entry.params_json, cat);
                    assert!(
                        !label.trim().is_empty()
                            && !label.contains("??")
                            && !label.contains("Plain Text"),
                        "shortcut `{}` ({}) produced bad label in {locale:?}: {label}",
                        entry.command,
                        entry.params_json
                    );
                }
            }

            for (cmd, params) in [
                ("edit.paste", r#"{"mode":"keepSourceFormatting"}"#),
                ("edit.paste", r#"{"mode":"keepTextOnly"}"#),
                ("paragraph.lineSpacing", r#"{"multiple":1.5}"#),
                ("paragraph.indent", r#"{"deltaTwips":720}"#),
                ("paragraph.indent", r#"{"deltaTwips":-720}"#),
                ("paragraph.listToggle", r#"{"kind":"bullet"}"#),
            ] {
                let label = super::shortcut_command_label(cmd, params, cat);
                assert!(
                    !label.trim().is_empty()
                        && !label.contains("??")
                        && !label.contains("Plain Text")
                        && label != cmd,
                    "parameterized shortcut `{cmd}` {params} failed in {locale:?}: {label}"
                );
            }
        }
    }

    #[test]
    fn keyboard_selection_follows_filtered_results_and_clears_when_empty() {
        use rocx_commands::KeyPlatform;

        let cat = catalog(Locale::En);
        let mut cfg = SettingsDialogState {
            selected_shortcut_action_id: Some("text.bold".to_owned()),
            capturing_shortcut: true,
            ..SettingsDialogState::default()
        };

        // Search hiding `text.bold` advances selection to first matching filtered row and stops capture.
        cfg.keyboard_search_query = "Ctrl+I".to_owned();
        cfg.ensure_valid_keyboard_selection(KeyPlatform::Windows, cat);
        assert_ne!(
            cfg.selected_shortcut_action_id.as_deref(),
            Some("text.bold")
        );
        let selected_id = cfg
            .selected_shortcut_action_id
            .clone()
            .expect("matching row selected");
        let filtered_ids: Vec<String> = cfg
            .filtered_shortcuts(KeyPlatform::Windows, cat)
            .into_iter()
            .map(|e| e.action_id)
            .collect();
        assert!(filtered_ids.contains(&selected_id));
        assert_eq!(selected_id, filtered_ids[0]);
        assert!(!cfg.capturing_shortcut);
        assert!(cfg.pending_conflict.is_none());

        // Search matching zero rows clears selection so Unbind/capture cannot mutate a hidden command.
        cfg.keyboard_search_query = "no-matching-command-xyz-123".to_owned();
        cfg.ensure_valid_keyboard_selection(KeyPlatform::Windows, cat);
        assert_eq!(cfg.selected_shortcut_action_id, None);
        assert_eq!(cfg.selected_shortcut_entry(KeyPlatform::Windows), None);
        cfg.unbind_selected_shortcut(KeyPlatform::Windows);
        assert!(cfg.custom_shortcuts.overrides.is_empty());
    }

    #[test]
    fn document_properties_metadata_fields_are_disabled_when_read_only() {
        let mut st = DocumentPropertiesDialogState::default();
        assert!(
            super::docprops_metadata_field_specs(&st)
                .iter()
                .all(|f| !f.disabled)
        );
        st.is_read_only = true;
        let specs = super::docprops_metadata_field_specs(&st);
        assert_eq!(specs.len(), 6);
        assert!(specs.iter().all(|f| f.disabled));

        let cat = catalog(Locale::En);
        let mut custom_st = DocumentPropertiesDialogState {
            created: "2026-01-01".to_owned(),
            modified: "2026-01-02".to_owned(),
            last_modified_by: "Tester".to_owned(),
            pages: 3,
            words: 420,
            chars_with_spaces: 2400,
            paragraphs: 12,
            tables: 2,
            images: 1,
            ..Default::default()
        };
        custom_st.custom_new_name = "   ".to_owned();
        custom_st.custom_new_value = "val".to_owned();
        assert!(!custom_st.add_custom_property(cat));
        assert!(custom_st.validation_error.is_some());
        custom_st.custom_new_name = "Test".to_owned();
        custom_st.custom_new_value = "x".to_owned();
        assert!(custom_st.add_custom_property(cat));
        assert!(custom_st.validation_error.is_none());
        assert_eq!(custom_st.custom_properties.len(), 1);
        custom_st.remove_custom_property(0);
        assert!(custom_st.custom_properties.is_empty());
        assert_eq!(custom_st.pages, 3);
        assert_eq!(custom_st.words, 420);
        assert_eq!(custom_st.last_modified_by, "Tester");

        assert_eq!(
            super::resolve_docprops_author("Existing Author".to_owned(), "andreas", false),
            "Existing Author"
        );
        assert_eq!(
            super::resolve_docprops_author(String::new(), "andreas", false),
            "andreas"
        );
        assert_eq!(
            super::resolve_docprops_author(String::new(), "Author", false),
            ""
        );
        assert_eq!(
            super::resolve_docprops_author(String::new(), "andreas", true),
            ""
        );

        let cfg = SessionConfig {
            author: rocx_contracts::AuthorIdentity::new("jsmith", None).expect("author identity"),
            ..SessionConfig::default()
        };
        let mut session = EditorSession::new_blank(cfg).expect("session");
        let loaded = DocumentPropertiesDialogState::from_session(&mut session);
        assert_eq!(loaded.author, "jsmith");
    }

    #[test]
    fn settings_proofing_tab_manages_packs_rules_and_languagetool_validation() {
        use rocx_contracts::LanguageToolConfig;
        use rocx_proof::{LanguageTag, LanguageToolTransport, ProofError};

        struct MockLtTransport {
            response: Result<Vec<u8>, String>,
        }

        impl LanguageToolTransport for MockLtTransport {
            fn post_check(
                &self,
                _cfg: &LanguageToolConfig,
                _form_body: &str,
            ) -> Result<Vec<u8>, ProofError> {
                match &self.response {
                    Ok(bytes) => Ok(bytes.clone()),
                    Err(msg) => Err(ProofError::LanguageTool(msg.clone())),
                }
            }
        }

        assert_eq!(
            super::parse_bcp47_pack_tag("sv_SE").expect("sv_SE"),
            LanguageTag::parse("sv-SE")
        );
        assert_eq!(
            super::parse_bcp47_pack_tag("fr").expect("fr"),
            LanguageTag::parse("fr")
        );
        for bad in ["", "x", "123", "und", "en--US"] {
            assert!(
                super::parse_bcp47_pack_tag(bad).is_err(),
                "expected invalid BCP-47 filename `{bad}` to error"
            );
        }

        let cat = catalog(Locale::En);
        let tmp = TempDirGuard::new("m19_proofing");
        let profile = ProfilePaths::from_root(&tmp.0);
        profile.ensure_initialized().expect("init profile");
        let aff_src = profile.root().join("fr_FR.aff");
        let dic_src = profile.root().join("fr_FR.dic");
        std::fs::write(&aff_src, "SET UTF-8\nTRY esianrtolcdugmphbyfvkwz'\n").expect("aff");
        std::fs::write(&dic_src, "2\nbonjour\nmonde\n").expect("dic");

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut cfg = SettingsDialogState::default();
        let fr_tag = super::parse_bcp47_pack_tag("fr_FR").expect("fr-FR");
        let installed = cfg
            .install_dictionary_pair(&profile, &fr_tag, &aff_src, &dic_src, &mut session)
            .expect("install fr-FR pack");
        assert_eq!(installed.language, "fr-FR");
        assert!(cfg.dictionary_packs.iter().any(|p| {
            p.language == "fr-FR" && p.source == rocx_contracts::DictionaryPackSource::User
        }));
        assert!(profile.dictionaries_dir().join("fr-FR.aff").is_file());
        assert!(profile.dictionaries_dir().join("fr-FR.dic").is_file());

        assert!(
            cfg.remove_dictionary_pack(&profile, "fr-FR", &mut session)
                .expect("remove pack")
        );
        assert!(!profile.dictionaries_dir().join("fr-FR.aff").exists());

        // Timeout bounds & endpoint SSRF checks
        cfg.languagetool_timeout_ms_text = "50".to_owned();
        assert!(cfg.build_languagetool_config(cat).is_err());
        cfg.languagetool_timeout_ms_text = "50000".to_owned();
        assert!(cfg.build_languagetool_config(cat).is_err());
        cfg.languagetool_timeout_ms_text = "100".to_owned();
        assert_eq!(
            cfg.build_languagetool_config(cat)
                .expect("min bound")
                .timeout_ms,
            100
        );
        cfg.languagetool_timeout_ms_text = "2500".to_owned();
        cfg.languagetool_enabled = true;
        cfg.languagetool_allow_remote = false;
        cfg.languagetool_endpoint = "https://api.languagetool.org/v2/check".to_owned();
        assert!(cfg.build_languagetool_config(cat).is_err());

        let unreachable_mock = MockLtTransport {
            response: Err("connection refused".to_owned()),
        };
        assert!(
            cfg.test_languagetool_connection_with(&unreachable_mock, cat)
                .is_err()
        );
        assert!(matches!(cfg.languagetool_test_status, Some(Err(_))));

        cfg.languagetool_endpoint = "http://example.com:8081/v2/check".to_owned();
        assert!(
            cfg.test_languagetool_connection_with(&unreachable_mock, cat)
                .is_err()
        );
        assert!(matches!(cfg.languagetool_test_status, Some(Err(_))));

        cfg.languagetool_endpoint = "http://127.0.0.1:8081/v2/check".to_owned();
        assert!(
            cfg.test_languagetool_connection_with(&unreachable_mock, cat)
                .is_err()
        );
        let ok_mock = MockLtTransport {
            response: Ok(br#"{"matches":[]}"#.to_vec()),
        };
        let ok_msg = cfg
            .test_languagetool_connection_with(&ok_mock, cat)
            .expect("loopback connected");
        assert!(ok_msg.contains("127.0.0.1:8081"));
        assert!(matches!(cfg.languagetool_test_status, Some(Ok(_))));

        let _ = std::fs::remove_dir_all(profile.root());
    }

    #[test]
    fn dictionary_pack_picker_formats_guidance_and_errors_without_placeholders() {
        let cat = catalog(Locale::En);
        let tmp = TempDirGuard::new("m19_dict_picker");
        let dir = &tmp.0;
        let only_aff = dir.join("sv_SE.aff");
        let only_dic = dir.join("de_CH.dic");
        let other_dic = dir.join("custom.dic");
        let bad_ext = dir.join("notes.txt");
        std::fs::write(&only_aff, "SET UTF-8\n").expect("write aff");
        std::fs::write(&only_dic, "1\nhallo\n").expect("write dic");
        std::fs::write(&other_dic, "1\nhej\n").expect("write other dic");
        std::fs::write(&bad_ext, "nope").expect("write txt");

        let mut cfg = SettingsDialogState::default();

        // 1. Picking .aff without sibling .dic opens second picker and sets formatted guidance.
        let step1 = super::resolve_picked_dictionary_pair(
            &mut cfg,
            super::FileDialogKind::InstallDictionary,
            &only_aff,
            cat,
        );
        assert_eq!(step1, super::PickedDictionaryStep::OpenDicPicker);
        assert_eq!(
            cfg.pending_install_aff_path.as_deref(),
            Some(only_aff.as_path())
        );
        assert!(cfg.validation_error.is_none());
        let guidance = cfg
            .dictionary_install_guidance
            .as_deref()
            .expect("guidance");
        assert!(guidance.contains("sv_SE.aff"), "guidance `{guidance}`");
        assert!(guidance.contains(".dic"), "guidance `{guidance}`");
        assert!(!guidance.contains('{') && !guidance.contains('}'));

        // Completing second step clears guidance and pairs (.aff, .dic).
        let step2 = super::resolve_picked_dictionary_pair(
            &mut cfg,
            super::FileDialogKind::InstallDictionaryDic,
            &other_dic,
            cat,
        );
        assert_eq!(
            step2,
            super::PickedDictionaryStep::InstallPair(only_aff.clone(), other_dic.clone())
        );
        assert!(cfg.dictionary_install_guidance.is_none());
        assert!(cfg.pending_install_aff_path.is_none());
        assert!(cfg.validation_error.is_none());

        // 2. Picking .dic without sibling .aff sets formatted .aff error with zero placeholders.
        let step3 = super::resolve_picked_dictionary_pair(
            &mut cfg,
            super::FileDialogKind::InstallDictionary,
            &only_dic,
            cat,
        );
        assert_eq!(step3, super::PickedDictionaryStep::HandledError);
        let err = cfg.validation_error.as_deref().expect("missing aff error");
        assert!(err.contains("de_CH.dic"), "err `{err}`");
        assert!(err.contains(".aff"), "err `{err}`");
        assert!(!err.contains('{') && !err.contains('}'));

        // 3. Picking .dic when sibling .aff exists pairs automatically.
        let pair_aff = dir.join("de_CH.aff");
        std::fs::write(&pair_aff, "SET UTF-8\n").expect("write matching aff");
        let step4 = super::resolve_picked_dictionary_pair(
            &mut cfg,
            super::FileDialogKind::InstallDictionary,
            &only_dic,
            cat,
        );
        assert_eq!(
            step4,
            super::PickedDictionaryStep::InstallPair(pair_aff, only_dic)
        );
        assert!(cfg.validation_error.is_none());

        // 4. Unsupported extension surfaces localized error.
        let step5 = super::resolve_picked_dictionary_pair(
            &mut cfg,
            super::FileDialogKind::InstallDictionary,
            &bad_ext,
            cat,
        );
        assert_eq!(step5, super::PickedDictionaryStep::HandledError);
        assert!(cfg.validation_error.is_some());
    }

    #[test]
    fn dictionary_picker_rejects_non_bcp47_stems_instead_of_collapsing_to_primary() {
        for bogus in ["my-custom-dict", "en-dictionary", "en-US-custom", "zh-Hans"] {
            assert!(
                super::parse_bcp47_pack_tag(bogus).is_err(),
                "bogus filename stem `{bogus}` must be rejected instead of collapsing"
            );
        }
        assert_eq!(
            super::parse_bcp47_pack_tag("zh_Hans_CN").expect("zh_Hans_CN"),
            rocx_proof::LanguageTag::parse("zh-CN")
        );
        assert_eq!(
            super::parse_bcp47_pack_tag("es_419").expect("es_419"),
            rocx_proof::LanguageTag::parse("es-419")
        );

        let cat = catalog(Locale::En);
        let tmp = TempDirGuard::new("m19_bogus_dict_stem");
        let aff = tmp.0.join("my-custom-dict.aff");
        let dic = tmp.0.join("my-custom-dict.dic");
        std::fs::write(&aff, "SET UTF-8\n").expect("write aff");
        std::fs::write(&dic, "1\nhello\n").expect("write dic");
        let mut cfg = SettingsDialogState::default();
        let step = super::resolve_picked_dictionary_pair(
            &mut cfg,
            super::FileDialogKind::InstallDictionary,
            &aff,
            cat,
        );
        assert_eq!(step, super::PickedDictionaryStep::HandledError);
        assert!(cfg.validation_error.is_some());
    }

    #[test]
    fn extended_pack_catalog_state_filters_installs_and_removes_packs() {
        let tmp = TempDirGuard::new("ext_pack_catalog");
        let profile = ProfilePaths::from_root(tmp.0.join("profile"));
        profile.ensure_initialized().expect("init profile");
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cat = catalog(Locale::En);

        let mut cfg = SettingsDialogState::default();
        cfg.refresh_dictionary_packs(&session);

        assert_eq!(cfg.filtered_catalog_packs().len(), 25);
        cfg.pack_catalog_filter = super::PackCatalogFilter::Dictionaries;
        assert_eq!(cfg.filtered_catalog_packs().len(), 15);
        cfg.pack_catalog_filter = super::PackCatalogFilter::Thesauri;
        assert_eq!(cfg.filtered_catalog_packs().len(), 10);
        cfg.pack_catalog_filter = super::PackCatalogFilter::All;

        let kb = super::format_catalog_size(cat, 620);
        assert!(kb.contains("620") && !kb.contains('{'));
        let mb = super::format_catalog_size(cat, 4689);
        assert!(mb.contains("4.6") && !mb.contains('{'));

        // Install extended dictionary (standalone pl-PL) and verify state + removal.
        let pl_spec = rocx_proof::find_catalog_pack("dict-pl-PL").expect("dict-pl-PL");
        assert!(!cfg.is_catalog_pack_installed(pl_spec));
        let dict_payload = crate::pack_download::DownloadedPackPayload::Dictionary {
            language: rocx_proof::LanguageTag::parse("pl-PL"),
            aff: "SET UTF-8\nTRY aeiou\n".to_owned(),
            dic: "2\ndom\nszybki\n".to_owned(),
            word_count: 2,
        };
        let dict_msg = cfg
            .apply_downloaded_pack(&profile, pl_spec, dict_payload, &mut session, cat)
            .expect("apply dict");
        assert!(dict_msg.contains("Polish") && dict_msg.contains('2') && !dict_msg.contains('{'));
        assert!(cfg.is_catalog_pack_installed(pl_spec));
        assert!(
            cfg.remove_extended_pack(&profile, pl_spec, &mut session, cat)
                .expect("remove pl-PL")
        );
        assert!(!cfg.is_catalog_pack_installed(pl_spec));

        // Install extended thesaurus override (de) and verify state + removal reverts to bundled.
        let de_thes = rocx_proof::find_catalog_pack("thes-de").expect("thes-de");
        assert!(!cfg.is_catalog_pack_installed(de_thes));
        let thes_payload = crate::pack_download::DownloadedPackPayload::Thesaurus {
            language: rocx_proof::LanguageTag::parse("de"),
            dat: "UTF-8\nschnell|1\n(adj)|rasch|blitzschnell\n".to_owned(),
            headword_count: 1,
        };
        let thes_msg = cfg
            .apply_downloaded_pack(&profile, de_thes, thes_payload, &mut session, cat)
            .expect("apply de thesaurus");
        assert!(
            thes_msg.contains("German Thesaurus")
                && thes_msg.contains('1')
                && !thes_msg.contains('{')
        );
        assert!(cfg.is_catalog_pack_installed(de_thes));
        assert!(
            cfg.remove_extended_pack(&profile, de_thes, &mut session, cat)
                .expect("remove de thesaurus")
        );
        assert!(!cfg.is_catalog_pack_installed(de_thes));
        assert!(session.proof().thesaurus().get("de").is_some());

        // Install multi-language Brazilian Indigenous bundle, test partial removal & restore, then full removal.
        let br_spec =
            rocx_proof::find_catalog_pack("pack-br-indigenous").expect("pack-br-indigenous");
        assert!(!cfg.is_catalog_pack_installed(br_spec));
        let bundle_entries: Vec<crate::pack_download::DownloadedDictionaryEntry> = br_spec
            .members
            .iter()
            .map(|m| crate::pack_download::DownloadedDictionaryEntry {
                language: rocx_proof::LanguageTag::parse(m.language),
                aff: "SET UTF-8\n".to_owned(),
                dic: "1\nparana\n".to_owned(),
                word_count: 1,
            })
            .collect();
        let bundle_msg = cfg
            .apply_downloaded_pack(
                &profile,
                br_spec,
                crate::pack_download::DownloadedPackPayload::DictionaryBundle {
                    entries: bundle_entries.clone(),
                },
                &mut session,
                cat,
            )
            .expect("apply bundle");
        assert!(bundle_msg.contains("Brazilian Indigenous") && !bundle_msg.contains('{'));
        assert!(cfg.is_catalog_pack_installed(br_spec));

        assert!(
            crate::profile::remove_and_delete_user_dictionary(
                &profile,
                &rocx_proof::LanguageTag::parse("yrl-BR"),
                &mut session
            )
            .expect("remove single member")
        );
        cfg.refresh_dictionary_packs(&session);
        assert!(!cfg.is_catalog_pack_installed(br_spec));

        assert!(
            cfg.remove_extended_pack(&profile, br_spec, &mut session, cat)
                .expect("remove remaining bundle")
        );
        assert!(!cfg.is_catalog_pack_installed(br_spec));
    }

    #[test]
    fn selective_bundle_picker_selects_partially_installs_and_removes_languages() {
        let tmp = TempDirGuard::new("selective_bundle_picker");
        let profile = ProfilePaths::from_root(tmp.0.join("profile"));
        profile.ensure_initialized().expect("init profile");
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cat = catalog(Locale::En);
        let mut cfg = SettingsDialogState::default();
        cfg.refresh_dictionary_packs(&session);

        let na_spec =
            rocx_proof::find_catalog_pack("pack-na-indigenous").expect("pack-na-indigenous");
        assert_eq!(cfg.installed_bundle_member_count(na_spec), 0);
        cfg.toggle_bundle_picker(na_spec);
        assert_eq!(cfg.expanded_bundle_id.as_deref(), Some("pack-na-indigenous"));
        assert_eq!(
            cfg.selected_bundle_languages(na_spec).len(),
            na_spec.members.len()
        );

        cfg.clear_bundle_languages(na_spec.id);
        assert!(cfg.selected_bundle_languages(na_spec).is_empty());
        cfg.toggle_bundle_language(na_spec, "nv-US");
        cfg.toggle_bundle_language(na_spec, "chr-US");
        assert_eq!(cfg.selected_bundle_languages(na_spec).len(), 2);

        let partial_entries = vec![
            crate::pack_download::DownloadedDictionaryEntry {
                language: rocx_proof::LanguageTag::parse("chr-US"),
                aff: "SET UTF-8\n".to_owned(),
                dic: "1\n\u{13A0}\u{13A2}\n".to_owned(),
                word_count: 1,
            },
            crate::pack_download::DownloadedDictionaryEntry {
                language: rocx_proof::LanguageTag::parse("nv-US"),
                aff: "SET UTF-8\n".to_owned(),
                dic: "1\nabid\n".to_owned(),
                word_count: 1,
            },
        ];
        cfg.apply_downloaded_pack(
            &profile,
            na_spec,
            crate::pack_download::DownloadedPackPayload::DictionaryBundle {
                entries: partial_entries,
            },
            &mut session,
            cat,
        )
        .expect("apply partial NA bundle");
        assert_eq!(cfg.installed_bundle_member_count(na_spec), 2);
        assert!(!cfg.is_catalog_pack_installed(na_spec));
        assert!(!cfg.selected_bundle_languages(na_spec).contains("nv-US"));

        let add_one = vec![crate::pack_download::DownloadedDictionaryEntry {
            language: rocx_proof::LanguageTag::parse("lkt-US"),
            aff: "SET UTF-8\n".to_owned(),
            dic: "1\nLakȟóta\n".to_owned(),
            word_count: 1,
        }];
        cfg.apply_downloaded_pack(
            &profile,
            na_spec,
            crate::pack_download::DownloadedPackPayload::DictionaryBundle { entries: add_one },
            &mut session,
            cat,
        )
        .expect("install 3rd language");
        assert_eq!(cfg.installed_bundle_member_count(na_spec), 3);

        cfg.select_all_bundle_languages(na_spec);
        assert_eq!(
            cfg.selected_bundle_languages(na_spec).len(),
            na_spec.members.len()
        );
        cfg.toggle_bundle_picker(na_spec);
        assert!(cfg.expanded_bundle_id.is_none());

        assert!(
            cfg.remove_extended_pack(&profile, na_spec, &mut session, cat)
                .expect("remove partial NA bundle")
        );
        assert_eq!(cfg.installed_bundle_member_count(na_spec), 0);
    }

    #[test]
    fn import_notices_state_filters_and_formats_report() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let notices = vec![
            rocx_contracts::ImportWarning {
                kind: rocx_contracts::ImportWarningKind::Loss,
                part: Some("word/document.xml".to_owned()),
                message: "SmartArt dropped".to_owned(),
            },
            rocx_contracts::ImportWarning {
                kind: rocx_contracts::ImportWarningKind::Repair,
                part: None,
                message: "Missing style fallback".to_owned(),
            },
        ];
        session.lifecycle_mut().import_warnings = notices;
        let mut st = super::ImportNoticesDialogState::from_session(&session);
        assert_eq!(st.filtered_notices().len(), 2);
        st.filter = super::ImportNoticeFilter::Loss;
        assert_eq!(st.filtered_notices().len(), 1);
        assert_eq!(st.filtered_notices()[0].message, "SmartArt dropped");
        st.filter = super::ImportNoticeFilter::Truncated;
        assert!(st.filtered_notices().is_empty());

        let cat = catalog(Locale::En);
        let report = st.to_plain_text_report(cat);
        assert!(report.contains("SmartArt dropped"));
        assert!(report.contains("word/document.xml"));
        assert!(report.contains("Missing style fallback"));
    }

    #[test]
    fn import_notices_list_container_places_border_on_outer_wrapper_and_reserves_gutter() {
        use gpui_kit::{Hsla, Length, Overflow, Styled as _, div, px};

        let mut viewport = super::import_notices_scroll_viewport();
        let vp_style = viewport.style();
        assert!(
            vp_style.border_widths.top.is_none()
                && vp_style.border_widths.right.is_none()
                && vp_style.border_widths.bottom.is_none()
                && vp_style.border_widths.left.is_none(),
            "scrolling ImportNotices viewport must not carry borders that scroll with contents"
        );
        assert_eq!(
            vp_style.padding.right,
            Some(px(super::super::DIALOG_SCROLLBAR_GUTTER_PX).into()),
            "scrolling ImportNotices viewport must preserve 16px right scrollbar gutter after p_2()"
        );
        assert_eq!(
            vp_style.max_size.height,
            Some(Length::from(px(super::IMPORT_NOTICES_LIST_MAX_HEIGHT_PX)))
        );

        let mut outer =
            super::wrap_import_notices_outer_frame(div(), Hsla::default(), Hsla::default());
        let outer_style = outer.style();
        assert!(
            outer_style.border_widths.top.is_some()
                && outer_style.border_widths.right.is_some()
                && outer_style.border_widths.bottom.is_some()
                && outer_style.border_widths.left.is_some(),
            "outer non-scrolling wrapper must own the border"
        );
        assert_eq!(outer_style.overflow.y, Some(Overflow::Hidden));
    }

    #[test]
    fn settings_round_trips_ribbon_collapsed_and_auto_save_interval() {
        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            ProfilePaths::from_root(std::env::temp_dir().join("rocx-settings-autosave-test")),
            DesktopSettings::default(),
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut dlg = SettingsDialogState::from_state(&state);
        assert!(!dlg.ribbon_collapsed);
        assert_eq!(dlg.auto_save_interval, super::AutoSaveInterval::Off);

        dlg.ribbon_collapsed = true;
        dlg.auto_save_interval = super::AutoSaveInterval::Seconds30;
        let cat = catalog(Locale::En);
        let (cmds, changes) = dlg.build_commands_and_changes(cat).expect("build settings");
        assert!(cmds.iter().any(|c| {
            c.command.as_str() == "view.toggleRibbonCollapsed"
                && c.params["collapsed"] == serde_json::json!(true)
        }));
        super::apply_settings_changes_to_state(&mut state, &changes);
        assert_eq!(
            state.settings.auto_save_interval,
            super::AutoSaveInterval::Seconds30
        );
    }

    #[test]
    fn settings_features_roundtrip_shortcuts_and_symbol_filtering() {
        use super::{FeatureGroup, FeatureVisibility};

        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            ProfilePaths::from_root(std::env::temp_dir().join("rocx-settings-features-test")),
            DesktopSettings::default(),
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        state.chrome.active_ribbon_tab = "design";
        state.chrome.active_panel = crate::state::ActivePanel::Reviewing;

        let mut dlg = SettingsDialogState::from_state(&state);
        assert!(dlg.feature_visibility.is_enabled(FeatureGroup::Reviewing));
        let full_shortcuts = dlg.filtered_shortcuts(
            crate::keymap_bridge::current_key_platform(),
            catalog(Locale::En),
        );

        dlg.feature_visibility = FeatureVisibility::minimal();
        let minimal_shortcuts = dlg.filtered_shortcuts(
            crate::keymap_bridge::current_key_platform(),
            catalog(Locale::En),
        );
        assert!(
            minimal_shortcuts.len() < full_shortcuts.len(),
            "hiding feature groups must filter out shortcuts bound to hidden commands"
        );
        assert!(
            !minimal_shortcuts
                .iter()
                .any(|e| e.command == "review.toggleTrackChanges")
        );

        let cat = catalog(Locale::En);
        let (_, changes) = dlg.build_commands_and_changes(cat).expect("build settings");
        super::apply_settings_changes_to_state(&mut state, &changes);
        assert!(
            !state
                .chrome
                .feature_visibility
                .is_enabled(FeatureGroup::Reviewing)
        );
        assert!(
            !state
                .settings
                .feature_visibility
                .is_enabled(FeatureGroup::Reviewing)
        );
        assert_eq!(state.chrome.active_ribbon_tab, "home");
        assert_eq!(state.chrome.active_panel, crate::state::ActivePanel::None);

        let mut sym = InsertSymbolDialogState::from_settings(&state.settings);
        sym.category = SymbolCategory::Math;
        assert!(
            sym.filtered_entries_for_visibility(&FeatureVisibility::minimal())
                .is_empty(),
            "Math symbols must be hidden when Math feature group is disabled"
        );
        assert!(
            !sym.filtered_entries_for_visibility(&FeatureVisibility::all_enabled())
                .is_empty()
        );
    }

    #[test]
    fn settings_offer_master_doc_conversion_inverts_and_persists_suppress_flag() {
        let dir = TempDirGuard::new("offer_master_setting");
        let profile = ProfilePaths::from_root(&dir.0);
        let settings = profile.ensure_initialized().unwrap();
        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile.clone(),
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        assert!(!state.settings.suppress_master_doc_conversion_prompt);

        let mut dlg = SettingsDialogState::from_state(&state);
        assert!(dlg.offer_master_doc_conversion);

        dlg.offer_master_doc_conversion = false;
        let changes = dlg.host_changes();
        assert!(!changes.offer_master_doc_conversion);

        super::apply_settings_changes_to_state(&mut state, &changes);
        assert!(state.settings.suppress_master_doc_conversion_prompt);
        let reloaded = profile.ensure_initialized().unwrap();
        assert!(reloaded.suppress_master_doc_conversion_prompt);

        let dlg2 = SettingsDialogState::from_state(&state);
        assert!(!dlg2.offer_master_doc_conversion);
    }

    #[test]
    fn settings_dialog_qat_customization_and_reset_sync_toolbar_layouts_and_persist() {
        let dir = TempDirGuard::new("settings_qat_sync");
        let profile = ProfilePaths::from_root(&dir.0);
        let settings = profile.ensure_initialized().unwrap();
        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile.clone(),
            settings,
            TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );

        let mut dlg = SettingsDialogState::from_state(&state);
        dlg.toggle_qat_slot("text.bold");
        super::apply_settings_changes_to_state(&mut state, &dlg.host_changes());
        assert!(state.chrome.qat_slots.iter().any(|s| s == "text.bold"));
        assert_eq!(
            state.chrome.toolbar_layouts.get("qat").unwrap(),
            &state.chrome.qat_slots
        );

        let reloaded = DesktopSettings::load(&profile.settings_path()).unwrap();
        assert!(reloaded.qat_slots.iter().any(|s| s == "text.bold"));
        assert_eq!(
            reloaded.toolbar_layouts.get("qat").unwrap(),
            &reloaded.qat_slots
        );

        // Resetting QAT back to defaults removes toolbar_layouts["qat"] and persists.
        let mut dlg_reset = SettingsDialogState::from_state(&state);
        dlg_reset.qat_slots = crate::profile::default_qat_slots();
        super::apply_settings_changes_to_state(&mut state, &dlg_reset.host_changes());
        assert!(!state.chrome.toolbar_layouts.contains_key("qat"));

        let reloaded_reset = DesktopSettings::load(&profile.settings_path()).unwrap();
        assert_eq!(reloaded_reset.qat_slots, crate::profile::default_qat_slots());
        assert!(!reloaded_reset.toolbar_layouts.contains_key("qat"));
    }
}
