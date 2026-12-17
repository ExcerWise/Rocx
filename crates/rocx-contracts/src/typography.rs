use super::{Deserialize, EngineError, Serialize};

/// Drop cap placement mode (`1` byte, `ECMA-376 §17.3.1.11` `ST_DropCap`).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum DropCapMode {
    /// No drop cap applied (default).
    #[default]
    None = 0,
    /// Dropped within paragraph text lines (`dropCap="drop"`).
    Dropped = 1,
    /// Placed in the left/start margin (`dropCap="margin"`).
    InMargin = 2,
}

/// Paragraph drop cap configuration (`w:framePr` `w:dropCap` / `w:lines` / `w:hSpace`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DropCapSpec {
    /// Drop cap placement mode.
    pub mode: DropCapMode,
    /// Number of vertical body lines spanned by the drop cap (`1..=10`, default `3`).
    pub lines: u8,
    /// Horizontal gap between drop cap frame and body text in twips (`0..=1440`, default `0`).
    pub distance_twips: i32,
    /// Number of leading characters included in the drop cap (`1..=10`, default `1`).
    pub char_count: u8,
    /// Optional explicit font family override for the drop cap paragraph.
    pub font_family: Option<String>,
}

impl DropCapSpec {
    /// Minimum allowed drop cap line height.
    pub const MIN_LINES: u8 = 1;
    /// Maximum allowed drop cap line height.
    pub const MAX_LINES: u8 = 10;
    /// Default drop cap line height (`3` lines).
    pub const DEFAULT_LINES: u8 = 3;
    /// Maximum allowed gap between drop cap and body text in twips (`1 inch`).
    pub const MAX_DISTANCE_TWIPS: i32 = 1440;
    /// Minimum allowed character count in a drop cap.
    pub const MIN_CHARS: u8 = 1;
    /// Maximum allowed character count in a drop cap.
    pub const MAX_CHARS: u8 = 10;

    /// Validates drop cap bounds and optional font family identifier safety.
    pub fn validate(&self) -> Result<(), EngineError> {
        if !(Self::MIN_LINES..=Self::MAX_LINES).contains(&self.lines) {
            return Err(EngineError::InvalidDimension(format!(
                "drop cap lines {} must be in {}..={}",
                self.lines,
                Self::MIN_LINES,
                Self::MAX_LINES
            )));
        }
        if !(0..=Self::MAX_DISTANCE_TWIPS).contains(&self.distance_twips) {
            return Err(EngineError::InvalidDimension(format!(
                "drop cap distance {} twips must be in 0..={}",
                self.distance_twips,
                Self::MAX_DISTANCE_TWIPS
            )));
        }
        if !(Self::MIN_CHARS..=Self::MAX_CHARS).contains(&self.char_count) {
            return Err(EngineError::InvalidDimension(format!(
                "drop cap char count {} must be in {}..={}",
                self.char_count,
                Self::MIN_CHARS,
                Self::MAX_CHARS
            )));
        }
        if let Some(font) = self.font_family.as_deref()
            && (font.trim().is_empty() || font.chars().any(char::is_control))
        {
            return Err(EngineError::InvalidIdentifier(
                "drop cap font family must be non-empty and free of control characters".to_owned(),
            ));
        }
        Ok(())
    }
}

impl Default for DropCapSpec {
    fn default() -> Self {
        Self {
            mode: DropCapMode::None,
            lines: Self::DEFAULT_LINES,
            distance_twips: 0,
            char_count: Self::MIN_CHARS,
            font_family: None,
        }
    }
}

/// Paragraph line-breaking composer mode (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum ParagraphComposerMode {
    /// Greedy single-line first-fit composer (Word-compatible default).
    #[default]
    Greedy = 0,
    /// Knuth-Plass whole-paragraph optimal raggedness/justification composer.
    MultiLine = 1,
}

/// OpenType ligature selection (`[MS-DOCX]` `w14:ST_Ligatures`, `1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum OpenTypeLigatures {
    /// Disable all ligatures (`"none"`).
    #[default]
    None = 0,
    /// Standard ligatures (`"standard"`).
    Standard = 1,
    /// Contextual ligatures (`"contextual"`).
    Contextual = 2,
    /// Historical ligatures (`"historical"`).
    Historical = 3,
    /// Discretionary ligatures (`"discretional"`).
    Discretional = 4,
    /// Standard + contextual ligatures (`"standardContextual"`).
    StandardContextual = 5,
    /// Standard + historical ligatures (`"standardHistorical"`).
    StandardHistorical = 6,
    /// Contextual + historical ligatures (`"contextualHistorical"`).
    ContextualHistorical = 7,
    /// Standard + discretionary ligatures (`"standardDiscretional"`).
    StandardDiscretional = 8,
    /// Contextual + discretionary ligatures (`"contextualDiscretional"`).
    ContextualDiscretional = 9,
    /// Historical + discretionary ligatures (`"historicalDiscretional"`).
    HistoricalDiscretional = 10,
    /// Standard + contextual + historical ligatures (`"standardContextualHistorical"`).
    StandardContextualHistorical = 11,
    /// Standard + contextual + discretionary ligatures (`"standardContextualDiscretional"`).
    StandardContextualDiscretional = 12,
    /// Standard + historical + discretionary ligatures (`"standardHistoricalDiscretional"`).
    StandardHistoricalDiscretional = 13,
    /// Contextual + historical + discretionary ligatures (`"contextualHistoricalDiscretional"`).
    ContextualHistoricalDiscretional = 14,
    /// All four ligature categories (`"all"`).
    All = 15,
}

impl OpenTypeLigatures {
    /// Returns the exact `[MS-DOCX]` `w14:ligatures/@w14:val` attribute token.
    #[must_use]
    pub const fn as_w14_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Standard => "standard",
            Self::Contextual => "contextual",
            Self::Historical => "historical",
            Self::Discretional => "discretional",
            Self::StandardContextual => "standardContextual",
            Self::StandardHistorical => "standardHistorical",
            Self::ContextualHistorical => "contextualHistorical",
            Self::StandardDiscretional => "standardDiscretional",
            Self::ContextualDiscretional => "contextualDiscretional",
            Self::HistoricalDiscretional => "historicalDiscretional",
            Self::StandardContextualHistorical => "standardContextualHistorical",
            Self::StandardContextualDiscretional => "standardContextualDiscretional",
            Self::StandardHistoricalDiscretional => "standardHistoricalDiscretional",
            Self::ContextualHistoricalDiscretional => "contextualHistoricalDiscretional",
            Self::All => "all",
        }
    }

    /// Parses a `[MS-DOCX]` `w14:ligatures/@w14:val` token into an [`OpenTypeLigatures`] variant.
    #[must_use]
    pub fn from_w14_str(val: &str) -> Option<Self> {
        match val {
            "none" => Some(Self::None),
            "standard" => Some(Self::Standard),
            "contextual" => Some(Self::Contextual),
            "historical" => Some(Self::Historical),
            "discretional" => Some(Self::Discretional),
            "standardContextual" => Some(Self::StandardContextual),
            "standardHistorical" => Some(Self::StandardHistorical),
            "contextualHistorical" => Some(Self::ContextualHistorical),
            "standardDiscretional" => Some(Self::StandardDiscretional),
            "contextualDiscretional" => Some(Self::ContextualDiscretional),
            "historicalDiscretional" => Some(Self::HistoricalDiscretional),
            "standardContextualHistorical" => Some(Self::StandardContextualHistorical),
            "standardContextualDiscretional" => Some(Self::StandardContextualDiscretional),
            "standardHistoricalDiscretional" => Some(Self::StandardHistoricalDiscretional),
            "contextualHistoricalDiscretional" => Some(Self::ContextualHistoricalDiscretional),
            "all" => Some(Self::All),
            _ => None,
        }
    }
}

/// OpenType figure/number form (`[MS-DOCX]` `w14:ST_NumForm`, `1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum OpenTypeNumForm {
    /// Font default figure style (`"default"`).
    #[default]
    Default = 0,
    /// Lining figures (`"lining"` / `lnum`).
    Lining = 1,
    /// Old-style / lowercase figures (`"oldStyle"` / `onum`).
    OldStyle = 2,
}

impl OpenTypeNumForm {
    /// Returns the `[MS-DOCX]` `w14:numForm/@w14:val` token.
    #[must_use]
    pub const fn as_w14_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Lining => "lining",
            Self::OldStyle => "oldStyle",
        }
    }

    /// Parses a `[MS-DOCX]` `w14:numForm/@w14:val` token.
    #[must_use]
    pub fn from_w14_str(val: &str) -> Option<Self> {
        match val {
            "default" => Some(Self::Default),
            "lining" => Some(Self::Lining),
            "oldStyle" => Some(Self::OldStyle),
            _ => None,
        }
    }
}

/// OpenType figure/number spacing (`[MS-DOCX]` `w14:ST_NumSpacing`, `1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum OpenTypeNumSpacing {
    /// Font default figure spacing (`"default"`).
    #[default]
    Default = 0,
    /// Proportional figures (`"proportional"` / `pnum`).
    Proportional = 1,
    /// Tabular / fixed-width figures (`"tabular"` / `tnum`).
    Tabular = 2,
}

impl OpenTypeNumSpacing {
    /// Returns the `[MS-DOCX]` `w14:numSpacing/@w14:val` token.
    #[must_use]
    pub const fn as_w14_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Proportional => "proportional",
            Self::Tabular => "tabular",
        }
    }

    /// Parses a `[MS-DOCX]` `w14:numSpacing/@w14:val` token.
    #[must_use]
    pub fn from_w14_str(val: &str) -> Option<Self> {
        match val {
            "default" => Some(Self::Default),
            "proportional" => Some(Self::Proportional),
            "tabular" => Some(Self::Tabular),
            _ => None,
        }
    }
}

/// Compact OpenType run typography settings (`8` bytes).
///
/// `stylistic_sets` stores a bitmask where bit `i` (`0..20`) corresponds to OpenType stylistic
/// set `ss{i+1:02}` (`ss01`..`ss20`). Bits `>= 20` are masked off by [`Self::STYLISTIC_SETS_MASK`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenTypeFeatureSettings {
    /// Optional explicit `w14:ligatures` setting.
    pub ligatures: Option<OpenTypeLigatures>,
    /// `w14:numForm` setting.
    pub num_form: OpenTypeNumForm,
    /// `w14:numSpacing` setting.
    pub num_spacing: OpenTypeNumSpacing,
    /// Optional explicit `w14:cntxtAlts` setting.
    pub contextual_alternates: Option<bool>,
    /// Bitmask of enabled stylistic sets (`ss01..=ss20` in bits `0..20`).
    pub stylistic_sets: u32,
}

impl OpenTypeFeatureSettings {
    /// Bitmask covering the 20 OpenType stylistic sets (`ss01`..`ss20`).
    pub const STYLISTIC_SETS_MASK: u32 = (1 << 20) - 1;

    /// Returns `stylistic_sets` masked to valid bits `0..20`.
    #[must_use]
    pub const fn masked_stylistic_sets(&self) -> u32 {
        self.stylistic_sets & Self::STYLISTIC_SETS_MASK
    }

    /// Returns a copy with bits `>= 20` cleared from `stylistic_sets`.
    #[must_use]
    pub const fn sanitized(mut self) -> Self {
        self.stylistic_sets &= Self::STYLISTIC_SETS_MASK;
        self
    }

    /// Returns `true` when all OpenType overrides are unset/default (ignoring bits `>= 20`).
    #[must_use]
    pub const fn is_default(&self) -> bool {
        self.ligatures.is_none()
            && matches!(self.num_form, OpenTypeNumForm::Default)
            && matches!(self.num_spacing, OpenTypeNumSpacing::Default)
            && self.contextual_alternates.is_none()
            && self.masked_stylistic_sets() == 0
    }
}

/// Validated OpenType variable-font axis coordinate (`8` bytes).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FontVariationCoord {
    /// 4-byte printable ASCII OpenType axis tag (for example `*b"wght"`).
    pub tag: [u8; 4],
    /// Finite axis coordinate value.
    pub value: f32,
}

impl FontVariationCoord {
    /// Constructs a validated [`FontVariationCoord`] from a 4-byte tag and finite value.
    pub fn new(tag: [u8; 4], value: f32) -> Result<Self, EngineError> {
        let valid_bytes = tag.iter().all(|b| (0x20..=0x7E).contains(b));
        let all_spaces = tag.iter().all(|b| *b == b' ');
        if !valid_bytes || all_spaces {
            return Err(EngineError::InvalidIdentifier(
                "variation axis tag must contain 4 printable ASCII bytes and not be blank"
                    .to_owned(),
            ));
        }
        if !value.is_finite() {
            return Err(EngineError::InvalidDimension(format!(
                "variation axis value {value} must be finite"
            )));
        }
        Ok(Self { tag, value })
    }

    /// Returns the 4-character axis tag string.
    #[must_use]
    pub fn tag_str(&self) -> String {
        std::str::from_utf8(&self.tag)
            .map(str::to_owned)
            .unwrap_or_else(|_| String::from_utf8_lossy(&self.tag).into_owned())
    }

    /// Parses a 4-character ASCII axis tag string and finite coordinate value.
    pub fn from_tag_str(tag: &str, value: f32) -> Result<Self, EngineError> {
        let bytes = tag.as_bytes();
        if bytes.len() != 4 || !tag.is_ascii() {
            return Err(EngineError::InvalidIdentifier(format!(
                "variation axis tag `{tag}` must be exactly 4 ASCII characters"
            )));
        }
        let arr: [u8; 4] = [bytes[0], bytes[1], bytes[2], bytes[3]];
        Self::new(arr, value)
    }
}
