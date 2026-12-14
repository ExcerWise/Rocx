//! Vertical text direction types and Unicode UAX #50 vertical orientation support.

use serde::{Deserialize, Serialize};

/// OOXML WordprocessingML `w:textDirection` (`ST_TextDirection`) flow modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum TextDirection {
    /// Left-to-right characters, lines stacked top-to-bottom (`lrTb`).
    #[default]
    LrTb = 0,
    /// Top-to-bottom East Asian vertical, lines stacked right-to-left (`tbRl`).
    TbRl = 1,
    /// Bottom-to-top rotated 90 degrees CCW, lines stacked left-to-right (`btLr`).
    BtLr = 2,
    /// Horizontal flow with rotated glyphs (`lrTbV`).
    LrTbV = 3,
    /// Top-to-bottom rotated 90 degrees CW, lines stacked right-to-left (`tbRlV`).
    TbRlV = 4,
    /// Top-to-bottom Mongolian/East Asian vertical, lines stacked left-to-right (`tbLrV`).
    TbLrV = 5,
}

impl TextDirection {
    /// Parses an OOXML `w:textDirection/@w:val` attribute string.
    #[must_use]
    pub fn parse_wml(val: &str) -> Option<Self> {
        match val.trim() {
            "lrTb" | "lr" => Some(Self::LrTb),
            "tbRl" | "tb" => Some(Self::TbRl),
            "btLr" => Some(Self::BtLr),
            "lrTbV" | "lrV" => Some(Self::LrTbV),
            "tbRlV" | "tbV" => Some(Self::TbRlV),
            "tbLrV" | "tbLr" => Some(Self::TbLrV),
            _ => None,
        }
    }

    /// Returns the canonical WordprocessingML attribute string.
    #[must_use]
    pub const fn as_wml(self) -> &'static str {
        match self {
            Self::LrTb => "lrTb",
            Self::TbRl => "tbRl",
            Self::BtLr => "btLr",
            Self::LrTbV => "lrTbV",
            Self::TbRlV => "tbRlV",
            Self::TbLrV => "tbLrV",
        }
    }

    /// Converts from a compact 3-bit integer representation.
    #[must_use]
    pub const fn from_u8(raw: u8) -> Self {
        match raw {
            1 => Self::TbRl,
            2 => Self::BtLr,
            3 => Self::LrTbV,
            4 => Self::TbRlV,
            5 => Self::TbLrV,
            _ => Self::LrTb,
        }
    }

    /// Converts to the unified vertical layout mode.
    #[must_use]
    pub const fn to_layout_mode(self) -> VerticalLayoutMode {
        VerticalLayoutMode::from_text_direction(self)
    }

    /// Returns true if lines advance vertically rather than horizontally.
    #[must_use]
    pub const fn is_vertical_flow(self) -> bool {
        !matches!(self, Self::LrTb | Self::LrTbV)
    }

    /// Returns true if vertical columns stack right-to-left across the container.
    #[must_use]
    pub const fn stacks_right_to_left(self) -> bool {
        matches!(self, Self::TbRl | Self::TbRlV)
    }
}

/// OOXML DrawingML `a:bodyPr/@vert` (`ST_TextVerticalType`) values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum BodyTextVertical {
    /// Horizontal (`horz`).
    #[default]
    Horz = 0,
    /// Vertical top-to-bottom, lines right-to-left, all glyphs rotated 90 degrees CW (`vert`).
    Vert = 1,
    /// Vertical bottom-to-top, lines left-to-right, all glyphs rotated 90 degrees CCW (`vert270`).
    Vert270 = 2,
    /// East Asian vertical top-to-bottom, lines right-to-left, UAX #50 (`eaVert`).
    EaVert = 3,
    /// Mongolian/vertical top-to-bottom, lines left-to-right, UAX #50 (`mongolianVert`).
    MongolianVert = 4,
    /// WordArt vertical stacked upright, lines left-to-right (`wordArtVert`).
    WordArtVert = 5,
    /// WordArt vertical stacked upright, lines right-to-left (`wordArtVertRtl`).
    WordArtVertRtl = 6,
}

impl BodyTextVertical {
    /// Parses a DrawingML `a:bodyPr/@vert` attribute value.
    #[must_use]
    pub fn parse_dml(val: &str) -> Option<Self> {
        match val.trim() {
            "horz" => Some(Self::Horz),
            "vert" => Some(Self::Vert),
            "vert270" => Some(Self::Vert270),
            "eaVert" => Some(Self::EaVert),
            "mongolianVert" => Some(Self::MongolianVert),
            "wordArtVert" => Some(Self::WordArtVert),
            "wordArtVertRtl" => Some(Self::WordArtVertRtl),
            _ => None,
        }
    }

    /// Returns the canonical DrawingML attribute string.
    #[must_use]
    pub const fn as_dml(self) -> &'static str {
        match self {
            Self::Horz => "horz",
            Self::Vert => "vert",
            Self::Vert270 => "vert270",
            Self::EaVert => "eaVert",
            Self::MongolianVert => "mongolianVert",
            Self::WordArtVert => "wordArtVert",
            Self::WordArtVertRtl => "wordArtVertRtl",
        }
    }

    /// Maps this DrawingML setting to the unified vertical layout mode.
    #[must_use]
    pub const fn to_layout_mode(self) -> VerticalLayoutMode {
        VerticalLayoutMode::from_body_vert(self)
    }

    /// Maps this DrawingML setting to the closest WML `TextDirection`.
    #[must_use]
    pub const fn to_text_direction(self) -> TextDirection {
        match self {
            Self::Horz => TextDirection::LrTb,
            Self::Vert => TextDirection::TbRlV,
            Self::Vert270 => TextDirection::BtLr,
            Self::EaVert | Self::WordArtVertRtl => TextDirection::TbRl,
            Self::MongolianVert | Self::WordArtVert => TextDirection::TbLrV,
        }
    }

    /// Returns true if lines advance vertically rather than horizontally.
    #[must_use]
    pub const fn is_vertical(self) -> bool {
        !matches!(self, Self::Horz)
    }
}

/// Unified vertical layout and glyph orientation mode across WML and DrawingML.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum VerticalLayoutMode {
    /// Normal horizontal layout (`lrTb`, `horz`).
    #[default]
    Horizontal = 0,
    /// Top-to-bottom, lines stack R-to-L, UAX #50 upright EA + rotated Latin (`tbRl`, `eaVert`).
    VerticalUax50Rl = 1,
    /// Top-to-bottom, lines stack L-to-R, UAX #50 upright EA + rotated Latin (`tbLrV`, `mongolianVert`).
    VerticalUax50Lr = 2,
    /// Top-to-bottom, lines stack R-to-L, all glyphs rotated 90 degrees CW (`tbRlV`, `vert`).
    VerticalRotatedCwRl = 3,
    /// Bottom-to-top, lines stack L-to-R, all glyphs rotated 90 degrees CCW (`btLr`, `vert270`).
    VerticalRotatedCcwLr = 4,
    /// Horizontal flow L-to-R, glyphs rotated 90 degrees CCW (`lrTbV`).
    HorizontalRotatedCcw = 5,
    /// Top-to-bottom, lines stack L-to-R, all glyphs upright (`wordArtVert`).
    StackedUprightLr = 6,
    /// Top-to-bottom, lines stack R-to-L, all glyphs upright (`wordArtVertRtl`).
    StackedUprightRl = 7,
}

impl VerticalLayoutMode {
    /// Converts from a WML `TextDirection`.
    #[must_use]
    pub const fn from_text_direction(dir: TextDirection) -> Self {
        match dir {
            TextDirection::LrTb => Self::Horizontal,
            TextDirection::TbRl => Self::VerticalUax50Rl,
            TextDirection::BtLr => Self::VerticalRotatedCcwLr,
            TextDirection::LrTbV => Self::HorizontalRotatedCcw,
            TextDirection::TbRlV => Self::VerticalRotatedCwRl,
            TextDirection::TbLrV => Self::VerticalUax50Lr,
        }
    }

    /// Converts from a DrawingML `BodyTextVertical`.
    #[must_use]
    pub const fn from_body_vert(vert: BodyTextVertical) -> Self {
        match vert {
            BodyTextVertical::Horz => Self::Horizontal,
            BodyTextVertical::Vert => Self::VerticalRotatedCwRl,
            BodyTextVertical::Vert270 => Self::VerticalRotatedCcwLr,
            BodyTextVertical::EaVert => Self::VerticalUax50Rl,
            BodyTextVertical::MongolianVert => Self::VerticalUax50Lr,
            BodyTextVertical::WordArtVert => Self::StackedUprightLr,
            BodyTextVertical::WordArtVertRtl => Self::StackedUprightRl,
        }
    }

    /// Converts from a compact 3-bit value.
    #[must_use]
    pub const fn from_u8(raw: u8) -> Self {
        match raw {
            1 => Self::VerticalUax50Rl,
            2 => Self::VerticalUax50Lr,
            3 => Self::VerticalRotatedCwRl,
            4 => Self::VerticalRotatedCcwLr,
            5 => Self::HorizontalRotatedCcw,
            6 => Self::StackedUprightLr,
            7 => Self::StackedUprightRl,
            _ => Self::Horizontal,
        }
    }

    /// Returns true if inline reading progression is horizontal.
    #[must_use]
    pub const fn is_horizontal_flow(self) -> bool {
        matches!(self, Self::Horizontal | Self::HorizontalRotatedCcw)
    }

    /// Returns true if inline reading progression is vertical (columnar).
    #[must_use]
    pub const fn is_vertical_flow(self) -> bool {
        !self.is_horizontal_flow()
    }

    /// Returns true if inline reading advances top-to-bottom.
    #[must_use]
    pub const fn flows_top_to_bottom(self) -> bool {
        matches!(
            self,
            Self::VerticalUax50Rl
                | Self::VerticalUax50Lr
                | Self::VerticalRotatedCwRl
                | Self::StackedUprightLr
                | Self::StackedUprightRl
        )
    }

    /// Returns true if inline reading advances bottom-to-top.
    #[must_use]
    pub const fn flows_bottom_to_top(self) -> bool {
        matches!(self, Self::VerticalRotatedCcwLr)
    }

    /// Returns true if vertical lines stack right-to-left.
    #[must_use]
    pub const fn stacks_right_to_left(self) -> bool {
        matches!(
            self,
            Self::VerticalUax50Rl | Self::VerticalRotatedCwRl | Self::StackedUprightRl
        )
    }

    /// Returns true if vertical lines stack left-to-right.
    #[must_use]
    pub const fn stacks_left_to_right(self) -> bool {
        matches!(
            self,
            Self::VerticalUax50Lr | Self::VerticalRotatedCcwLr | Self::StackedUprightLr
        )
    }

    /// Returns true if character orientation follows UAX #50.
    #[must_use]
    pub const fn uses_uax50(self) -> bool {
        matches!(self, Self::VerticalUax50Rl | Self::VerticalUax50Lr)
    }

    /// Returns true if every glyph is kept upright regardless of script.
    #[must_use]
    pub const fn all_glyphs_upright(self) -> bool {
        matches!(self, Self::StackedUprightLr | Self::StackedUprightRl)
    }

    /// Returns true if every glyph is rotated 90 degrees clockwise.
    #[must_use]
    pub const fn all_glyphs_rotated_cw(self) -> bool {
        matches!(self, Self::VerticalRotatedCwRl)
    }

    /// Returns true if every glyph is rotated 90 degrees counter-clockwise.
    #[must_use]
    pub const fn all_glyphs_rotated_ccw(self) -> bool {
        matches!(
            self,
            Self::VerticalRotatedCcwLr | Self::HorizontalRotatedCcw
        )
    }
}

/// Unicode UAX #50 `Vertical_Orientation` property value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum VerticalOrientation {
    /// `R`: Rotated 90 degrees clockwise in vertical lines.
    Rotated = 0,
    /// `U`: Upright in vertical lines.
    Upright = 1,
    /// `Tu`: Upright using OpenType `vert` presentation glyph if present, upright fallback.
    TransformedUpright = 2,
    /// `Tr`: Upright using OpenType `vert` presentation glyph if present, rotated 90 degrees CW fallback.
    TransformedRotated = 3,
}

impl VerticalOrientation {
    /// Returns true for `U` or `Tu` (always upright without rotating).
    #[must_use]
    pub const fn is_always_upright(self) -> bool {
        matches!(self, Self::Upright | Self::TransformedUpright)
    }
}

/// Effective shaping and rotation action for a character segment in vertical layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum VerticalRunOrientation {
    /// Standard horizontal glyph orientation along a horizontal baseline.
    #[default]
    Horizontal = 0,
    /// Stacked upright vertically with `Direction::TopToBottom` and OpenType `vert`.
    UprightVertical = 1,
    /// Shaped horizontally and rotated 90 degrees clockwise in page coordinates.
    RotatedCw90 = 2,
    /// Shaped horizontally and rotated 90 degrees counter-clockwise in page coordinates.
    RotatedCcw90 = 3,
}

impl VerticalRunOrientation {
    /// Converts from a compact 2-bit integer value.
    #[must_use]
    pub const fn from_u8(raw: u8) -> Self {
        match raw {
            1 => Self::UprightVertical,
            2 => Self::RotatedCw90,
            3 => Self::RotatedCcw90,
            _ => Self::Horizontal,
        }
    }

    /// Returns the rotation angle in radians around the run baseline origin (page Y-down space).
    #[must_use]
    pub const fn rotation_radians(self) -> f64 {
        match self {
            Self::Horizontal | Self::UprightVertical => 0.0,
            Self::RotatedCw90 => core::f64::consts::FRAC_PI_2,
            Self::RotatedCcw90 => -core::f64::consts::FRAC_PI_2,
        }
    }

    /// Returns true if the run is shaped upright along a vertical top-to-bottom column.
    #[must_use]
    pub const fn is_upright_vertical(self) -> bool {
        matches!(self, Self::UprightVertical)
    }

    /// Returns true if the run uses a 90-degree CW or CCW transform relative to horizontal.
    #[must_use]
    pub const fn is_rotated(self) -> bool {
        matches!(self, Self::RotatedCw90 | Self::RotatedCcw90)
    }
}

/// Sorted inclusive codepoint range entry for UAX #50 overrides and upright blocks.
type CpRange = (u32, u32);

/// Explicit UAX #50 `Tu` (Transformed Upright) codepoint ranges.
const UAX50_TU_RANGES: &[CpRange] = &[
    (0x3001, 0x3002), // Ideographic comma, Ideographic full stop
    (0x3041, 0x3041), // Small Hiragana A
    (0x3043, 0x3043), // Small Hiragana I
    (0x3045, 0x3045), // Small Hiragana U
    (0x3047, 0x3047), // Small Hiragana E
    (0x3049, 0x3049), // Small Hiragana O
    (0x3063, 0x3063), // Small Hiragana TU
    (0x3083, 0x3083), // Small Hiragana YA
    (0x3085, 0x3085), // Small Hiragana YU
    (0x3087, 0x3087), // Small Hiragana YO
    (0x308E, 0x308E), // Small Hiragana WA
    (0x3095, 0x3096), // Small Hiragana KA, KE
    (0x309B, 0x309C), // Katakana-Hiragana voiced/semi-voiced marks
    (0x30A1, 0x30A1), // Small Katakana A
    (0x30A3, 0x30A3), // Small Katakana I
    (0x30A5, 0x30A5), // Small Katakana U
    (0x30A7, 0x30A7), // Small Katakana E
    (0x30A9, 0x30A9), // Small Katakana O
    (0x30C3, 0x30C3), // Small Katakana TU
    (0x30E3, 0x30E3), // Small Katakana YA
    (0x30E5, 0x30E5), // Small Katakana YU
    (0x30E7, 0x30E7), // Small Katakana YO
    (0x30EE, 0x30EE), // Small Katakana WA
    (0x30F5, 0x30F6), // Small Katakana KA, KE
    (0x3127, 0x3127), // Bopomofo I
    (0x322A, 0x322F), // Parenthesized ideographs (days)
    (0xFE50, 0xFE52), // Small comma, ideographic comma, full stop
    (0xFF01, 0xFF01), // Fullwidth exclamation mark
    (0xFF0C, 0xFF0C), // Fullwidth comma
    (0xFF0E, 0xFF0E), // Fullwidth full stop
    (0xFF1F, 0xFF1F), // Fullwidth question mark
];

/// Explicit UAX #50 `Tr` (Transformed or Rotated) codepoint ranges.
const UAX50_TR_RANGES: &[CpRange] = &[
    (0x2329, 0x232A), // Left/Right-pointing angle bracket
    (0x3008, 0x3011), // Angle, corner, and lenticular brackets
    (0x3014, 0x301F), // Tortoise/white brackets, wave dash, double prime quotation marks
    (0x3030, 0x3030), // Wavy dash
    (0x30A0, 0x30A0), // Katakana-Hiragana double hyphen
    (0x30FC, 0x30FC), // Prolonged sound mark
    (0xFE59, 0xFE5E), // Small parentheses/braces/tortoise brackets
    (0xFF08, 0xFF09), // Fullwidth parentheses
    (0xFF0D, 0xFF0D), // Fullwidth hyphen-minus
    (0xFF1A, 0xFF1D), // Fullwidth colon, semicolon, less-than, equals
    (0xFF1E, 0xFF1E), // Fullwidth greater-than
    (0xFF3B, 0xFF3B), // Fullwidth left square bracket
    (0xFF3D, 0xFF3D), // Fullwidth right square bracket
    (0xFF3F, 0xFF3F), // Fullwidth low line
    (0xFF5B, 0xFF60), // Fullwidth braces, vertical line, tilde, white parens
    (0xFFE3, 0xFFE3), // Fullwidth macron
];

/// UAX #50 `R` exceptions embedded inside otherwise upright CJK/symbol blocks.
const UAX50_R_EXCEPTIONS_IN_U: &[CpRange] = &[
    (0xFF40, 0xFF40), // Fullwidth grave accent
];

/// Sorted inclusive codepoint ranges for UAX #50 `U` (Upright) blocks.
const UAX50_U_RANGES: &[CpRange] = &[
    (0x00A7, 0x00A7), // Section sign
    (0x00A9, 0x00A9), // Copyright sign
    (0x00AE, 0x00AE), // Registered sign
    (0x00B1, 0x00B1), // Plus-minus sign
    (0x00BC, 0x00BE), // Vulgar fractions
    (0x00D7, 0x00D7), // Multiplication sign
    (0x00F7, 0x00F7), // Division sign
    (0x1100, 0x11FF), // Hangul Jamo
    (0x2016, 0x2016), // Double vertical line
    (0x2020, 0x2021), // Dagger, Double dagger
    (0x2030, 0x2031), // Per mille, Per ten thousand
    (0x203B, 0x203C), // Reference mark, Double exclamation mark
    (0x2042, 0x2042), // Asterism
    (0x2047, 0x2049), // Double question / question-exclamation
    (0x2051, 0x2051), // Two asterisks aligned vertically
    (0x20DD, 0x20E0), // Combining enclosing marks
    (0x2100, 0x214F), // Letterlike symbols
    (0x2150, 0x218B), // Number forms
    (0x2300, 0x2307), // Technical symbols
    (0x2312, 0x2312), // Arc
    (0x2460, 0x24FF), // Enclosed alphanumerics
    (0x25A0, 0x25FF), // Geometric shapes
    (0x2600, 0x27BF), // Miscellaneous symbols and Dingbats
    (0x2E80, 0x2FFF), // CJK Radicals, Kangxi Radicals, Ideographic Description
    (0x3000, 0x31EF), // CJK Symbols, Hiragana, Katakana, Bopomofo, Jamo, Kanbun, Strokes
    (0x31F0, 0x31FF), // Katakana Phonetic Extensions
    (0x3200, 0x4DFF), // Enclosed CJK, CJK Compat, Extension A, Yijing Hexagrams
    (0x4E00, 0x9FFF), // CJK Unified Ideographs
    (0xA000, 0xA4CF), // Yi Syllables and Radicals
    (0xA960, 0xA97F), // Hangul Jamo Extended-A
    (0xAC00, 0xD7FF), // Hangul Syllables and Jamo Extended-B
    (0xF900, 0xFAFF), // CJK Compatibility Ideographs
    (0xFE10, 0xFE1F), // Vertical Forms
    (0xFE30, 0xFE6F), // CJK Compatibility Forms and Small Form Variants
    (0xFF00, 0xFF5E), // Fullwidth ASCII variants
    (0xFFE0, 0xFFE6), // Fullwidth symbol variants
    (0x1F000, 0x1FAFF), // Mahjong, Domino, Playing Cards, Pictographs, Emoji
    (0x20000, 0x2FFFF), // CJK Unified Ideographs Extensions B-F
    (0x30000, 0x3FFFF), // CJK Unified Ideographs Extensions G-I
];

fn cp_in_sorted_ranges(cp: u32, ranges: &[CpRange]) -> bool {
    ranges
        .binary_search_by(|&(start, end)| {
            if cp < start {
                std::cmp::Ordering::Greater
            } else if cp > end {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// Returns the Unicode UAX #50 `Vertical_Orientation` property for `ch`.
#[must_use]
pub fn uax50_vertical_orientation(ch: char) -> VerticalOrientation {
    let cp = ch as u32;
    if cp < 0x00A7 {
        return VerticalOrientation::Rotated;
    }
    if cp_in_sorted_ranges(cp, UAX50_TR_RANGES) {
        return VerticalOrientation::TransformedRotated;
    }
    if cp_in_sorted_ranges(cp, UAX50_TU_RANGES) {
        return VerticalOrientation::TransformedUpright;
    }
    // Traditional Mongolian (U+1800..=U+18AF) has UAX #50 property `R` so
    // rotating 90 degrees CW renders Mongolian glyphs top-to-bottom vertically.
    if (0x1800..=0x18AF).contains(&cp) {
        return VerticalOrientation::Rotated;
    }
    if cp_in_sorted_ranges(cp, UAX50_R_EXCEPTIONS_IN_U) {
        return VerticalOrientation::Rotated;
    }
    if cp_in_sorted_ranges(cp, UAX50_U_RANGES) {
        return VerticalOrientation::Upright;
    }
    VerticalOrientation::Rotated
}

/// Resolves the orientation of a single character for a vertical layout mode.
///
/// For UAX #50 `Tr` characters, `tr_has_vert_subst` tells whether the active font's
/// GSUB `vert` feature maps the character to a vertical presentation glyph.
#[must_use]
pub fn resolve_char_run_orientation(
    ch: char,
    mode: VerticalLayoutMode,
    tr_has_vert_subst: bool,
) -> VerticalRunOrientation {
    match mode {
        VerticalLayoutMode::Horizontal => VerticalRunOrientation::Horizontal,
        VerticalLayoutMode::HorizontalRotatedCcw | VerticalLayoutMode::VerticalRotatedCcwLr => {
            VerticalRunOrientation::RotatedCcw90
        }
        VerticalLayoutMode::VerticalRotatedCwRl => VerticalRunOrientation::RotatedCw90,
        VerticalLayoutMode::StackedUprightLr | VerticalLayoutMode::StackedUprightRl => {
            VerticalRunOrientation::UprightVertical
        }
        VerticalLayoutMode::VerticalUax50Rl | VerticalLayoutMode::VerticalUax50Lr => {
            match uax50_vertical_orientation(ch) {
                VerticalOrientation::Upright | VerticalOrientation::TransformedUpright => {
                    VerticalRunOrientation::UprightVertical
                }
                VerticalOrientation::TransformedRotated if tr_has_vert_subst => {
                    VerticalRunOrientation::UprightVertical
                }
                VerticalOrientation::TransformedRotated | VerticalOrientation::Rotated => {
                    VerticalRunOrientation::RotatedCw90
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        BodyTextVertical, TextDirection, VerticalLayoutMode, VerticalOrientation,
        VerticalRunOrientation, resolve_char_run_orientation, uax50_vertical_orientation,
    };

    #[test]
    fn wml_and_dml_parsers_round_trip_all_variants() {
        let wml_cases = [
            ("lrTb", TextDirection::LrTb),
            ("tbRl", TextDirection::TbRl),
            ("btLr", TextDirection::BtLr),
            ("lrTbV", TextDirection::LrTbV),
            ("tbRlV", TextDirection::TbRlV),
            ("tbLrV", TextDirection::TbLrV),
        ];
        for (raw, expected) in wml_cases {
            let parsed = TextDirection::parse_wml(raw).expect("valid w:textDirection");
            assert_eq!(parsed, expected);
            assert_eq!(parsed.as_wml(), raw);
        }
        assert_eq!(TextDirection::parse_wml("lr"), Some(TextDirection::LrTb));
        assert_eq!(TextDirection::parse_wml("tb"), Some(TextDirection::TbRl));
        assert_eq!(TextDirection::parse_wml("tbV"), Some(TextDirection::TbRlV));
        assert_eq!(TextDirection::parse_wml("invalid"), None);

        let dml_cases = [
            ("horz", BodyTextVertical::Horz),
            ("vert", BodyTextVertical::Vert),
            ("vert270", BodyTextVertical::Vert270),
            ("eaVert", BodyTextVertical::EaVert),
            ("mongolianVert", BodyTextVertical::MongolianVert),
            ("wordArtVert", BodyTextVertical::WordArtVert),
            ("wordArtVertRtl", BodyTextVertical::WordArtVertRtl),
        ];
        for (raw, expected) in dml_cases {
            let parsed = BodyTextVertical::parse_dml(raw).expect("valid a:bodyPr/@vert");
            assert_eq!(parsed, expected);
            assert_eq!(parsed.as_dml(), raw);
        }
        assert_eq!(BodyTextVertical::parse_dml("unknown"), None);
    }

    #[test]
    fn compact_enum_sizes_fit_layout_budgets() {
        assert_eq!(std::mem::size_of::<TextDirection>(), 1);
        assert_eq!(std::mem::size_of::<Option<TextDirection>>(), 1);
        assert_eq!(std::mem::size_of::<BodyTextVertical>(), 1);
        assert_eq!(std::mem::size_of::<Option<BodyTextVertical>>(), 1);
        assert_eq!(std::mem::size_of::<VerticalLayoutMode>(), 1);
        assert_eq!(std::mem::size_of::<VerticalRunOrientation>(), 1);
    }

    #[test]
    fn uax50_orientation_classifies_scripts_and_cjk_punctuation() {
        assert_eq!(uax50_vertical_orientation('A'), VerticalOrientation::Rotated);
        assert_eq!(uax50_vertical_orientation('1'), VerticalOrientation::Rotated);
        assert_eq!(uax50_vertical_orientation('-'), VerticalOrientation::Rotated);
        assert_eq!(uax50_vertical_orientation('\u{1820}'), VerticalOrientation::Rotated); // Mongolian

        assert_eq!(uax50_vertical_orientation('あ'), VerticalOrientation::Upright);
        assert_eq!(uax50_vertical_orientation('カ'), VerticalOrientation::Upright);
        assert_eq!(uax50_vertical_orientation('漢'), VerticalOrientation::Upright);
        assert_eq!(uax50_vertical_orientation('가'), VerticalOrientation::Upright);
        assert_eq!(uax50_vertical_orientation('Ａ'), VerticalOrientation::Upright);
        assert_eq!(uax50_vertical_orientation('😀'), VerticalOrientation::Upright);

        assert_eq!(
            uax50_vertical_orientation('、'),
            VerticalOrientation::TransformedUpright
        );
        assert_eq!(
            uax50_vertical_orientation('。'),
            VerticalOrientation::TransformedUpright
        );
        assert_eq!(
            uax50_vertical_orientation('っ'),
            VerticalOrientation::TransformedUpright
        );

        assert_eq!(
            uax50_vertical_orientation('「'),
            VerticalOrientation::TransformedRotated
        );
        assert_eq!(
            uax50_vertical_orientation('ー'),
            VerticalOrientation::TransformedRotated
        );
        assert_eq!(
            uax50_vertical_orientation('（'),
            VerticalOrientation::TransformedRotated
        );
    }

    #[test]
    fn mode_resolution_distinguishes_uax50_and_all_rotated_modes() {
        let tb_rl = TextDirection::TbRl.to_layout_mode();
        assert!(tb_rl.is_vertical_flow());
        assert!(tb_rl.stacks_right_to_left());
        assert!(tb_rl.uses_uax50());
        assert_eq!(
            resolve_char_run_orientation('漢', tb_rl, false),
            VerticalRunOrientation::UprightVertical
        );
        assert_eq!(
            resolve_char_run_orientation('A', tb_rl, false),
            VerticalRunOrientation::RotatedCw90
        );
        assert_eq!(
            resolve_char_run_orientation('「', tb_rl, true),
            VerticalRunOrientation::UprightVertical
        );
        assert_eq!(
            resolve_char_run_orientation('「', tb_rl, false),
            VerticalRunOrientation::RotatedCw90
        );

        let bt_lr = TextDirection::BtLr.to_layout_mode();
        assert!(bt_lr.flows_bottom_to_top());
        assert!(bt_lr.stacks_left_to_right());
        assert_eq!(
            resolve_char_run_orientation('漢', bt_lr, true),
            VerticalRunOrientation::RotatedCcw90
        );

        let word_art = BodyTextVertical::WordArtVert.to_layout_mode();
        assert!(word_art.all_glyphs_upright());
        assert_eq!(
            resolve_char_run_orientation('A', word_art, false),
            VerticalRunOrientation::UprightVertical
        );
    }
}
