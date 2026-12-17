use super::{Deserialize, Serialize};

/// Emphasis mark placed over/under (or beside in vertical text) run characters (`w:em`, `1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum EmphasisMark {
    /// No emphasis mark (`none`).
    #[default]
    None = 0,
    /// Solid dot (`dot`).
    Dot = 1,
    /// Sesame/comma mark (`comma`).
    Comma = 2,
    /// Open circle (`circle`).
    Circle = 3,
    /// Solid dot below (`underDot`).
    UnderDot = 4,
}

impl EmphasisMark {
    /// Parses an OOXML `ST_Em` attribute value (`w:em/@w:val`).
    #[must_use]
    pub fn from_wml(raw: &str) -> Option<Self> {
        match raw.trim() {
            "none" => Some(Self::None),
            "dot" => Some(Self::Dot),
            "comma" => Some(Self::Comma),
            "circle" => Some(Self::Circle),
            "underDot" => Some(Self::UnderDot),
            _ => None,
        }
    }

    /// Returns the canonical OOXML `ST_Em` attribute value.
    #[must_use]
    pub const fn as_wml(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Dot => "dot",
            Self::Comma => "comma",
            Self::Circle => "circle",
            Self::UnderDot => "underDot",
        }
    }

    /// Packs into a compact 3-bit value (`0..=4`).
    #[must_use]
    pub const fn from_u8(raw: u8) -> Self {
        match raw {
            1 => Self::Dot,
            2 => Self::Comma,
            3 => Self::Circle,
            4 => Self::UnderDot,
            _ => Self::None,
        }
    }
}

/// Phonetic guide alignment mode (`w:rubyPr/w:rubyAlign`, `ST_RubyAlign`, `1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum RubyAlign {
    /// Center shorter guide/base text (`center`).
    #[default]
    Center = 0,
    /// Distribute characters edge-to-edge (`distributeLetter`).
    DistributeLetter = 1,
    /// Distribute with 1:2:1 outer/inner spacing (`distributeSpace`).
    DistributeSpace = 2,
    /// Align to start/left (`left`).
    Left = 3,
    /// Align to end/right (`right`).
    Right = 4,
    /// Place vertically on right (`rightVertical`).
    RightVertical = 5,
}

impl RubyAlign {
    /// Parses an OOXML `ST_RubyAlign` attribute value.
    #[must_use]
    pub fn from_wml(raw: &str) -> Option<Self> {
        match raw.trim() {
            "center" => Some(Self::Center),
            "distributeLetter" => Some(Self::DistributeLetter),
            "distributeSpace" => Some(Self::DistributeSpace),
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "rightVertical" => Some(Self::RightVertical),
            _ => None,
        }
    }

    /// Returns the canonical OOXML `ST_RubyAlign` string.
    #[must_use]
    pub const fn as_wml(self) -> &'static str {
        match self {
            Self::Center => "center",
            Self::DistributeLetter => "distributeLetter",
            Self::DistributeSpace => "distributeSpace",
            Self::Left => "left",
            Self::Right => "right",
            Self::RightVertical => "rightVertical",
        }
    }
}

/// Specification for authoring/updating a `<w:ruby>` phonetic guide element.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RubySpec {
    /// Phonetic guide annotation text (`w:rt`).
    pub rt_text: String,
    /// Optional replacement/inserted base text (`w:rubyBase`); when `None` during insert, uses selected range text.
    pub base_text: Option<String>,
    /// Ruby alignment (`w:rubyAlign`).
    pub align: RubyAlign,
    /// Ruby annotation font size in half-points (`w:hps`, e.g., `10` = 5pt).
    pub hps: u16,
    /// Vertical raise from base baseline to ruby baseline in half-points (`w:hpsRaise`, e.g., `18` = 9pt).
    pub hps_raise: u16,
    /// Base text font size in half-points (`w:hpsBaseText`, e.g., `20` = 10pt).
    pub hps_base_text: u16,
    /// Language tag (`w:lid`, e.g., `"ja-JP"`).
    pub lid: String,
}

impl Default for RubySpec {
    fn default() -> Self {
        Self {
            rt_text: String::new(),
            base_text: None,
            align: RubyAlign::DistributeSpace,
            hps: 10,
            hps_raise: 18,
            hps_base_text: 20,
            lid: "ja-JP".to_owned(),
        }
    }
}

/// Enclosing brackets around combined two-lines-in-one text (`w:eastAsianLayout/@w:combineBrackets`).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum CombineBrackets {
    /// No brackets (`none`).
    #[default]
    None = 0,
    /// Round parentheses `(...)` (`round`).
    Round = 1,
    /// Square brackets `[...]` (`square`).
    Square = 2,
    /// Angle brackets `<...>` (`angle`).
    Angle = 3,
    /// Curly braces `{...}` (`curly`).
    Curly = 4,
}

impl CombineBrackets {
    /// Parses an OOXML `ST_CombineBrackets` attribute value.
    #[must_use]
    pub fn from_wml(raw: &str) -> Option<Self> {
        match raw.trim() {
            "none" => Some(Self::None),
            "round" => Some(Self::Round),
            "square" => Some(Self::Square),
            "angle" => Some(Self::Angle),
            "curly" => Some(Self::Curly),
            _ => None,
        }
    }

    /// Returns the canonical OOXML `ST_CombineBrackets` string.
    #[must_use]
    pub const fn as_wml(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Round => "round",
            Self::Square => "square",
            Self::Angle => "angle",
            Self::Curly => "curly",
        }
    }

    /// Returns the opening and closing bracket strings, or `None` for `None`.
    #[must_use]
    pub const fn bracket_pair(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::None => None,
            Self::Round => Some(("(", ")")),
            Self::Square => Some(("[", "]")),
            Self::Angle => Some(("<", ">")),
            Self::Curly => Some(("{", "}")),
        }
    }
}

/// East Asian run layout controls (`w:rPr/w:eastAsianLayout`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct EastAsianLayoutSpec {
    /// Optional group identifier linking adjacent runs (`w:id`).
    pub id: Option<i32>,
    /// Two-lines-in-one combined characters (`w:combine`).
    pub combine: bool,
    /// Enclosing brackets for `combine` (`w:combineBrackets`).
    pub combine_brackets: CombineBrackets,
    /// Horizontal-in-vertical (Tate-chu-yoko) within vertical text flow (`w:vert`).
    pub vert: bool,
    /// Compress horizontal-in-vertical text to fit line height (`w:vertCompress`).
    pub vert_compress: bool,
}

/// Target fit-text run width specification (`w:rPr/w:fitText`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FitTextSpec {
    /// Target run width in points (`w:val` twips / 20.0).
    pub width_pt: f32,
    /// Optional group identifier linking adjacent runs (`w:id`).
    pub id: Option<i32>,
}
