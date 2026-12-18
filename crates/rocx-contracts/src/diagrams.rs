use super::{Deserialize, EngineError, Serialize, is_valid_xml10_char};

/// Supported SmartArt diagram layout families (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum SmartArtLayoutKind {
    /// Stacked rectangular block list (default).
    #[default]
    BasicBlockList = 0,
    /// Horizontal connected process flow.
    BasicProcess = 1,
    /// Circular process cycle.
    BasicCycle = 2,
    /// Top-down organization / hierarchy tree.
    Hierarchy = 3,
    /// 2x2 quadrant matrix.
    BasicMatrix = 4,
    /// Stacked pyramid diagram.
    BasicPyramid = 5,
    /// Overlapping radial Venn / relationship circles.
    RadialVenn = 6,
    /// Organization chart with assistant and subordinate branching.
    OrgChart = 7,
    /// Chevron-accent process flow.
    ChevronProcess = 8,
    /// Picture-accent card list.
    PictureAccentList = 9,
    /// Vertical spine timeline with milestone callouts.
    VerticalTimeline = 10,
}

impl SmartArtLayoutKind {
    /// Returns the canonical layout identifier string.
    #[must_use]
    pub const fn as_id_str(self) -> &'static str {
        match self {
            Self::BasicBlockList => "basicBlockList",
            Self::BasicProcess => "basicProcess",
            Self::BasicCycle => "basicCycle",
            Self::Hierarchy => "hierarchy",
            Self::BasicMatrix => "basicMatrix",
            Self::BasicPyramid => "basicPyramid",
            Self::RadialVenn => "radialVenn",
            Self::OrgChart => "orgChart",
            Self::ChevronProcess => "chevronProcess",
            Self::PictureAccentList => "pictureAccentList",
            Self::VerticalTimeline => "verticalTimeline",
        }
    }

    /// Parses a SmartArt layout identifier string (case-insensitive).
    #[must_use]
    pub fn from_id_str(val: &str) -> Option<Self> {
        match val.trim().to_ascii_lowercase().as_str() {
            "basicblocklist" | "basic_block_list" => Some(Self::BasicBlockList),
            "basicprocess" | "basic_process" => Some(Self::BasicProcess),
            "basiccycle" | "basic_cycle" => Some(Self::BasicCycle),
            "hierarchy" => Some(Self::Hierarchy),
            "basicmatrix" | "basic_matrix" => Some(Self::BasicMatrix),
            "basicpyramid" | "basic_pyramid" => Some(Self::BasicPyramid),
            "radialvenn" | "radial_venn" | "venn" | "basicvenn" | "basic_venn" | "radial" => {
                Some(Self::RadialVenn)
            }
            "orgchart" | "org_chart" | "organizationchart" | "organization_chart" => {
                Some(Self::OrgChart)
            }
            "chevronprocess"
            | "chevron_process"
            | "chevron"
            | "chevronaccentprocess"
            | "chevron_accent_process" => Some(Self::ChevronProcess),
            "pictureaccentlist" | "picture_accent_list" | "accentprocess" | "accent_process" => {
                Some(Self::PictureAccentList)
            }
            "verticaltimeline" | "vertical_timeline" | "timeline" | "basictimeline"
            | "basic_timeline" => Some(Self::VerticalTimeline),
            _ => None,
        }
    }
}

/// SmartArt diagram color palette theme preset (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum SmartArtColorPalette {
    /// Theme Accent 1 gradient/monotone sequence (default).
    #[default]
    Accent1 = 0,
    /// Distinct multi-accent colorful palette.
    Colorful = 1,
    /// Theme Accent 2 sequence.
    Accent2 = 2,
    /// Theme Accent 3 sequence.
    Accent3 = 3,
    /// Neutral grayscale monochrome palette.
    Monochrome = 4,
    /// High-contrast accessibility palette.
    HighContrast = 5,
}

impl SmartArtColorPalette {
    /// Returns the canonical palette identifier string.
    #[must_use]
    pub const fn as_id_str(self) -> &'static str {
        match self {
            Self::Accent1 => "accent1",
            Self::Colorful => "colorful",
            Self::Accent2 => "accent2",
            Self::Accent3 => "accent3",
            Self::Monochrome => "monochrome",
            Self::HighContrast => "highContrast",
        }
    }

    /// Parses a SmartArt color palette identifier string (case-insensitive).
    #[must_use]
    pub fn from_id_str(val: &str) -> Option<Self> {
        match val.trim().to_ascii_lowercase().as_str() {
            "accent1" => Some(Self::Accent1),
            "colorful" => Some(Self::Colorful),
            "accent2" => Some(Self::Accent2),
            "accent3" => Some(Self::Accent3),
            "monochrome" => Some(Self::Monochrome),
            "highcontrast" | "high_contrast" => Some(Self::HighContrast),
            _ => None,
        }
    }
}

/// Supported barcode / 2D matrix symbology (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum BarcodeSymbology {
    /// ISO/IEC 18004 QR Code (default).
    #[default]
    QrCode = 0,
    /// Code 128 linear barcode.
    Code128 = 1,
    /// EAN-13 retail linear barcode.
    Ean13 = 2,
    /// Code 39 linear barcode.
    Code39 = 3,
}

/// QR code Reed-Solomon error correction level (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum QrErrorCorrection {
    /// Low (~7% recovery).
    L = 0,
    /// Medium (~15% recovery, default).
    #[default]
    M = 1,
    /// Quartile (~25% recovery).
    Q = 2,
    /// High (~30% recovery).
    H = 3,
}

/// Client-side input validation rule attached to a content control / form field.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub enum FormValidationRule {
    /// No validation constraint applied (default).
    #[default]
    None,
    /// Email address format check.
    Email,
    /// Telephone number format check.
    Phone,
    /// Postal / ZIP code format check.
    ZipCode,
    /// Inclusive numeric bounds check (`min <= val <= max`).
    NumberRange {
        /// Optional inclusive lower bound (must be finite).
        min: Option<f64>,
        /// Optional inclusive upper bound (must be finite and `>= min`).
        max: Option<f64>,
    },
    /// Bounded regular-expression validation rule (`pattern` <= 256 bytes).
    Regex {
        /// Regular expression pattern (`1..=256` UTF-8 bytes).
        pattern: String,
        /// Optional custom validation message.
        message: Option<String>,
    },
    /// Country-specific postal code.
    PostalCode(crate::PostalCountry),
}

impl FormValidationRule {
    /// Maximum UTF-8 byte length permitted for [`Self::Regex`] patterns.
    pub const MAX_REGEX_BYTES: usize = 256;

    /// Validates numeric bounds and regex pattern limits.
    pub fn validate(&self) -> Result<(), EngineError> {
        match self {
            Self::None | Self::Email | Self::Phone | Self::ZipCode | Self::PostalCode(_) => Ok(()),
            Self::NumberRange { min, max } => {
                if let Some(lo) = *min
                    && !lo.is_finite()
                {
                    return Err(EngineError::InvalidDimension(format!(
                        "form validation min bound {lo} must be finite"
                    )));
                }
                if let Some(hi) = *max
                    && !hi.is_finite()
                {
                    return Err(EngineError::InvalidDimension(format!(
                        "form validation max bound {hi} must be finite"
                    )));
                }
                if let (Some(lo), Some(hi)) = (*min, *max)
                    && lo > hi
                {
                    return Err(EngineError::InvalidDimension(format!(
                        "form validation range {lo}..={hi} cannot be inverted"
                    )));
                }
                Ok(())
            }
            Self::Regex { pattern, message } => {
                if pattern.is_empty() {
                    return Err(EngineError::InvalidIdentifier(
                        "form validation regex pattern cannot be empty".to_owned(),
                    ));
                }
                if pattern.len() > Self::MAX_REGEX_BYTES {
                    return Err(EngineError::ResourceLimitExceeded(format!(
                        "form validation regex pattern ({} bytes) exceeds {} bytes",
                        pattern.len(),
                        Self::MAX_REGEX_BYTES
                    )));
                }
                if !pattern.chars().all(is_valid_xml10_char) {
                    return Err(EngineError::InvalidIdentifier(
                        "form validation regex pattern contains invalid XML 1.0 characters"
                            .to_owned(),
                    ));
                }
                if let Some(msg) = message.as_deref()
                    && !msg.chars().all(is_valid_xml10_char)
                {
                    return Err(EngineError::InvalidIdentifier(
                        "form validation message contains invalid XML 1.0 characters".to_owned(),
                    ));
                }
                Ok(())
            }
        }
    }
}
