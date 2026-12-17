use super::{Deserialize, Serialize};

/// Duplex sheet binding mode for physical printing (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum DuplexMode {
    /// Print on one side of each sheet (default).
    #[default]
    Simplex = 0,
    /// Print double-sided flipping along the long edge.
    LongEdge = 1,
    /// Print double-sided flipping along the short edge.
    ShortEdge = 2,
}

impl DuplexMode {
    /// Returns the canonical camelCase identifier string for this duplex mode.
    #[must_use]
    pub const fn as_id_str(self) -> &'static str {
        match self {
            Self::Simplex => "simplex",
            Self::LongEdge => "longEdge",
            Self::ShortEdge => "shortEdge",
        }
    }

    /// Parses a duplex mode identifier (case-insensitive).
    #[must_use]
    pub fn from_id_str(val: &str) -> Option<Self> {
        match val.trim().to_ascii_lowercase().as_str() {
            "simplex" | "one_sided" | "one-sided" => Some(Self::Simplex),
            "longedge" | "long_edge" | "long-edge" => Some(Self::LongEdge),
            "shortedge" | "short_edge" | "short-edge" => Some(Self::ShortEdge),
            _ => None,
        }
    }
}

/// Color output transform applied during print rendering (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum PrintColorMode {
    /// Full color output (default).
    #[default]
    Color = 0,
    /// Luminance grayscale conversion for vectors and images.
    Grayscale = 1,
    /// Pure black text with grayscale/high-contrast graphics.
    BlackTextOnly = 2,
}

impl PrintColorMode {
    /// Returns the canonical camelCase identifier string for this print color mode.
    #[must_use]
    pub const fn as_id_str(self) -> &'static str {
        match self {
            Self::Color => "color",
            Self::Grayscale => "grayscale",
            Self::BlackTextOnly => "blackTextOnly",
        }
    }

    /// Parses a print color mode identifier (case-insensitive).
    #[must_use]
    pub fn from_id_str(val: &str) -> Option<Self> {
        match val.trim().to_ascii_lowercase().as_str() {
            "color" => Some(Self::Color),
            "grayscale" | "greyscale" => Some(Self::Grayscale),
            "blacktextonly" | "black_text_only" | "black-text-only" => Some(Self::BlackTextOnly),
            _ => None,
        }
    }
}

/// Comment placement policy for printed output (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum PrintCommentsMode {
    /// Omit comments from printed output (default).
    #[default]
    None = 0,
    /// Render comment callouts in a margin column beside pages.
    InMargins = 1,
    /// Render comments at the foot of each referenced page.
    EndOfPage = 2,
    /// Append a collected comments summary at the end of the document.
    EndOfDocument = 3,
}

impl PrintCommentsMode {
    /// Returns the canonical camelCase identifier string for this print comments mode.
    #[must_use]
    pub const fn as_id_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::InMargins => "inMargins",
            Self::EndOfPage => "endOfPage",
            Self::EndOfDocument => "endOfDocument",
        }
    }

    /// Parses a print comments mode identifier (case-insensitive).
    #[must_use]
    pub fn from_id_str(val: &str) -> Option<Self> {
        match val.trim().to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "inmargins" | "in_margins" | "in-margins" => Some(Self::InMargins),
            "endofpage" | "end_of_page" | "end-of-page" => Some(Self::EndOfPage),
            "endofdocument" | "end_of_document" | "end-of-document" => Some(Self::EndOfDocument),
            _ => None,
        }
    }
}
