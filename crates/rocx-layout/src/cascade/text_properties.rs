use super::{Deserialize, RgbColor, Serialize};

/// Run script vertical alignment (`w:vertAlign`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum VerticalAlign {
    #[default]
    Baseline = 0,
    Superscript = 1,
    Subscript = 2,
}

/// Run underline style (`ST_Underline`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum UnderlineStyle {
    #[default]
    None = 0,
    Single = 1,
    Words = 2,
    Double = 3,
    Thick = 4,
    Dotted = 5,
    DottedHeavy = 6,
    Dash = 7,
    DashedHeavy = 8,
    DashLong = 9,
    DashLongHeavy = 10,
    DotDash = 11,
    DashDotHeavy = 12,
    DotDotDash = 13,
    DashDotDotHeavy = 14,
    Wave = 15,
    WavyHeavy = 16,
    WavyDouble = 17,
}

impl UnderlineStyle {
    pub(crate) fn from_wml(raw: &str) -> Self {
        match raw {
            "single" => Self::Single,
            "words" => Self::Words,
            "double" => Self::Double,
            "thick" => Self::Thick,
            "dotted" => Self::Dotted,
            "dottedHeavy" => Self::DottedHeavy,
            "dash" => Self::Dash,
            "dashedHeavy" => Self::DashedHeavy,
            "dashLong" => Self::DashLong,
            "dashLongHeavy" => Self::DashLongHeavy,
            "dotDash" => Self::DotDash,
            "dashDotHeavy" => Self::DashDotHeavy,
            "dotDotDash" => Self::DotDotDash,
            "dashDotDotHeavy" => Self::DashDotDotHeavy,
            "wave" => Self::Wave,
            "wavyHeavy" => Self::WavyHeavy,
            "wavyDouble" => Self::WavyDouble,
            _ => Self::None,
        }
    }
}

/// Highlight color (`ST_HighlightColor`).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum HighlightColor {
    #[default]
    None = 0,
    Black = 1,
    Blue = 2,
    Cyan = 3,
    Green = 4,
    Magenta = 5,
    Red = 6,
    Yellow = 7,
    White = 8,
    DarkBlue = 9,
    DarkCyan = 10,
    DarkGreen = 11,
    DarkMagenta = 12,
    DarkRed = 13,
    DarkYellow = 14,
    DarkGray = 15,
    LightGray = 16,
}

impl HighlightColor {
    pub(crate) fn from_wml(raw: &str) -> Self {
        match raw {
            "black" => Self::Black,
            "blue" => Self::Blue,
            "cyan" => Self::Cyan,
            "green" => Self::Green,
            "magenta" => Self::Magenta,
            "red" => Self::Red,
            "yellow" => Self::Yellow,
            "white" => Self::White,
            "darkBlue" => Self::DarkBlue,
            "darkCyan" => Self::DarkCyan,
            "darkGreen" => Self::DarkGreen,
            "darkMagenta" => Self::DarkMagenta,
            "darkRed" => Self::DarkRed,
            "darkYellow" => Self::DarkYellow,
            "darkGray" => Self::DarkGray,
            "lightGray" => Self::LightGray,
            _ => Self::None,
        }
    }

    /// Converts this highlight color into its RGB value, or `None` for [`Self::None`].
    #[must_use]
    pub const fn to_rgb(self) -> Option<RgbColor> {
        match self {
            Self::None => None,
            Self::Black => Some(RgbColor::new(0, 0, 0)),
            Self::Blue => Some(RgbColor::new(0, 0, 255)),
            Self::Cyan => Some(RgbColor::new(0, 255, 255)),
            Self::Green => Some(RgbColor::new(0, 255, 0)),
            Self::Magenta => Some(RgbColor::new(255, 0, 255)),
            Self::Red => Some(RgbColor::new(255, 0, 0)),
            Self::Yellow => Some(RgbColor::new(255, 255, 0)),
            Self::White => Some(RgbColor::new(255, 255, 255)),
            Self::DarkBlue => Some(RgbColor::new(0, 0, 128)),
            Self::DarkCyan => Some(RgbColor::new(0, 128, 128)),
            Self::DarkGreen => Some(RgbColor::new(0, 128, 0)),
            Self::DarkMagenta => Some(RgbColor::new(128, 0, 128)),
            Self::DarkRed => Some(RgbColor::new(128, 0, 0)),
            Self::DarkYellow => Some(RgbColor::new(128, 128, 0)),
            Self::DarkGray => Some(RgbColor::new(128, 128, 128)),
            Self::LightGray => Some(RgbColor::new(192, 192, 192)),
        }
    }
}
