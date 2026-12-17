use super::{
    Catalog, CommandRequest, DesktopSettings, FeatureVisibility, SYMBOL_GRID_COLS, cmd_req,
    entry_matches_query, json, sanitize_recent_symbols, sym,
};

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
