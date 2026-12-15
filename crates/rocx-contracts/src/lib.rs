#![forbid(unsafe_code)]

//! Layer 0 shared contract primitives for `Rocx`: Word/DrawingML units,
//! validated identifiers, engine error/warning types, and security trust-boundary helpers.

pub mod edition;
pub mod errors;
pub mod ids;
pub mod review;
pub mod security;
pub mod shape_templates;
pub mod telemetry;
pub mod units;

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

pub use edition::EditionInfo;

pub use errors::{
    ControlErrorCode, EngineError, ImportWarning, ImportWarningKind, RejectionReason,
};
pub use ids::{CommandId, NodeId, PartId, RevisionId, SlotId};
pub use review::{
    AuthorColorIndex, AuthorIdentity, CommentAnchorSpan, CommentThreadId, MarkupFilter,
    MarkupViewMode, RevisionChangeId, RevisionDecoration, RevisionKind,
};
pub use security::{
    CommunityCryptoProvider, CommunityPasswordVerifier, CommunitySecurityProviders,
    CommunitySignatureProvider, OoxmlCryptoProvider, OoxmlSignatureProvider,
    OoxmlSignatureSummary, OoxmlSigningRequest, ProtectionPasswordTuple,
    ProtectionPasswordVerifier, ResourceLimits, SecretCredential, SecurityProviders,
    SignatureVerificationState, TemplateTargetPolicy, classify_attached_template_target,
    sanitize_hyperlink_url,
};
pub use shape_templates::{
    ShapeTemplateCatalog, ShapeTemplateCategory, ShapeTemplateEntry, parse_svg_to_bez_path,
    shape_template_catalog,
};
pub use telemetry::{
    FidelityDiagnosticEntry, FidelityDiagnosticKind, FidelityDiagnostics, MAX_DIAGNOSTIC_KEYS,
    TELEMETRY_SCHEMA_VERSION, TelemetryLogRecord, TelemetryOperation,
};
pub use units::{Angle60k, Emu, HalfPoints, PageMargins, PageSize, Percentage1000, Points, Twips};

/// Canonical document canvas view mode (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum DocumentViewMode {
    /// Paginated print layout with headers, footers, margins, and page breaks (default).
    #[default]
    PrintLayout = 0,
    /// Continuous full-width web-style flow layout without page breaks.
    WebLayout = 1,
    /// Simplified draft editing layout focusing on body text flow.
    Draft = 2,
    /// Collapsible heading-level outline structure view.
    Outline = 3,
    /// Distraction-free reading layout.
    ReadMode = 4,
    /// Multi-page print preview sheet grid.
    PrintPreview = 5,
}

/// Interactive editor authoring mode (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum EditorMode {
    /// Full document editing (default).
    #[default]
    Editing = 0,
    /// Tracked authoring suggestions enabled (`<w:trackRevisions/>`).
    Reviewing = 1,
    /// Read-only viewing without mutating the document.
    Viewing = 2,
}

impl EditorMode {
    /// Returns the canonical wire identifier for this editor mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Editing => "editing",
            Self::Reviewing => "reviewing",
            Self::Viewing => "viewing",
        }
    }

    /// Parses a canonical or PascalCase editor mode identifier.
    #[must_use]
    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw {
            "editing" | "Editing" => Some(Self::Editing),
            "reviewing" | "Reviewing" => Some(Self::Reviewing),
            "viewing" | "Viewing" => Some(Self::Viewing),
            _ => None,
        }
    }
}

/// Multi-page spread arrangement for paginated views (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum PageSpreadMode {
    /// Single vertical column of pages (default).
    #[default]
    SinglePage = 0,
    /// Responsive multi-page grid based on viewport width and zoom.
    MultiPage = 1,
    /// Paired facing pages (cover page 1, then even/odd spreads).
    BookView = 2,
}

/// Split-pane arrangement for the document editing canvas (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum SplitViewMode {
    /// Single unified editing canvas (default).
    #[default]
    None = 0,
    /// Horizontal divider splitting the canvas into top and bottom panes.
    TopBottom = 1,
    /// Vertical divider splitting the canvas into left and right side-by-side panes.
    SideBySide = 2,
}

impl SplitViewMode {
    /// Returns `true` when any split-pane layout is active.
    #[must_use]
    pub const fn is_active(self) -> bool {
        !matches!(self, Self::None)
    }

    /// Returns `true` when the canvas is split top/bottom.
    #[must_use]
    pub const fn is_top_bottom(self) -> bool {
        matches!(self, Self::TopBottom)
    }

    /// Returns `true` when the canvas is split side-by-side.
    #[must_use]
    pub const fn is_side_by_side(self) -> bool {
        matches!(self, Self::SideBySide)
    }

    /// Returns the canonical wire identifier for this split view mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::TopBottom => "topBottom",
            Self::SideBySide => "sideBySide",
        }
    }

    /// Parses a canonical or PascalCase split view mode identifier.
    #[must_use]
    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw {
            "none" | "None" => Some(Self::None),
            "topBottom" | "TopBottom" => Some(Self::TopBottom),
            "sideBySide" | "SideBySide" => Some(Self::SideBySide),
            _ => None,
        }
    }
}

/// Sheet grid density used in [`DocumentViewMode::PrintPreview`] (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum PrintPreviewGrid {
    /// One page per preview sheet (default).
    #[default]
    Single = 0,
    /// Two pages per preview sheet (2-up).
    TwoUp = 1,
    /// Four pages per preview sheet (2x2).
    FourUp = 2,
    /// Six pages per preview sheet (3x2).
    SixUp = 3,
    /// Paired facing-page book spread preview.
    BookSpread = 4,
}

/// Desktop UI chrome theme preference (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum UiThemePreference {
    /// Follow host operating system light/dark preference (default).
    #[default]
    System = 0,
    /// Light Office-style chrome.
    Light = 1,
    /// Dark charcoal chrome.
    Dark = 2,
    /// High-contrast dark chrome for accessibility.
    HighContrastDark = 3,
}

/// Tab stop alignment kind cycled by the horizontal ruler selector (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum RulerTabAlignment {
    /// Left-aligned tab stop (default).
    #[default]
    Left = 0,
    /// Centered tab stop.
    Center = 1,
    /// Right-aligned tab stop.
    Right = 2,
    /// Decimal-point-aligned tab stop.
    Decimal = 3,
    /// Vertical bar tab stop.
    Bar = 4,
}

/// Page gridlines and baseline grid spacing configuration (`8` bytes).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GridConfig {
    /// Horizontal/vertical page grid spacing in points (`4.0..=144.0`, default `18.0`).
    pub grid_spacing_pt: f32,
    /// Baseline grid vertical step in points (`4.0..=144.0`, default `14.0`).
    pub baseline_step_pt: f32,
}

impl GridConfig {
    /// Minimum allowed grid or baseline spacing in points.
    pub const MIN_SPACING_PT: f32 = 4.0;
    /// Maximum allowed grid or baseline spacing in points.
    pub const MAX_SPACING_PT: f32 = 144.0;
    /// Default page gridline spacing in points (`0.25 in`).
    pub const DEFAULT_GRID_SPACING_PT: f32 = 18.0;
    /// Default baseline grid step in points.
    pub const DEFAULT_BASELINE_STEP_PT: f32 = 14.0;

    /// Constructs a validated [`GridConfig`], rejecting non-finite or out-of-range spacing.
    pub fn new(grid_spacing_pt: f32, baseline_step_pt: f32) -> Result<Self, EngineError> {
        if !grid_spacing_pt.is_finite()
            || !(Self::MIN_SPACING_PT..=Self::MAX_SPACING_PT).contains(&grid_spacing_pt)
        {
            return Err(EngineError::InvalidDimension(format!(
                "grid spacing {grid_spacing_pt} pt must be finite in {}..={}",
                Self::MIN_SPACING_PT,
                Self::MAX_SPACING_PT
            )));
        }
        if !baseline_step_pt.is_finite()
            || !(Self::MIN_SPACING_PT..=Self::MAX_SPACING_PT).contains(&baseline_step_pt)
        {
            return Err(EngineError::InvalidDimension(format!(
                "baseline step {baseline_step_pt} pt must be finite in {}..={}",
                Self::MIN_SPACING_PT,
                Self::MAX_SPACING_PT
            )));
        }
        Ok(Self {
            grid_spacing_pt,
            baseline_step_pt,
        })
    }

    /// Returns a copy with non-finite values reset to defaults and finite values clamped to `4.0..=144.0`.
    #[must_use]
    pub fn sanitized(self) -> Self {
        let grid_spacing_pt = if self.grid_spacing_pt.is_finite() {
            self.grid_spacing_pt
                .clamp(Self::MIN_SPACING_PT, Self::MAX_SPACING_PT)
        } else {
            Self::DEFAULT_GRID_SPACING_PT
        };
        let baseline_step_pt = if self.baseline_step_pt.is_finite() {
            self.baseline_step_pt
                .clamp(Self::MIN_SPACING_PT, Self::MAX_SPACING_PT)
        } else {
            Self::DEFAULT_BASELINE_STEP_PT
        };
        Self {
            grid_spacing_pt,
            baseline_step_pt,
        }
    }
}

impl Default for GridConfig {
    fn default() -> Self {
        Self {
            grid_spacing_pt: Self::DEFAULT_GRID_SPACING_PT,
            baseline_step_pt: Self::DEFAULT_BASELINE_STEP_PT,
        }
    }
}

/// Compact boolean flags for page canvas visual aids (`5` bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VisualAidFlags {
    /// Render the page canvas background in dark mode when a dark UI theme is active.
    pub dark_canvas: bool,
    /// Show page gridlines overlay on the document canvas.
    pub show_gridlines: bool,
    /// Snap moved/resized objects to the page grid.
    pub snap_to_grid: bool,
    /// Show typographic baseline grid overlay on pages.
    pub show_baseline_grid: bool,
    /// Show subtle margin/text/table boundary outlines.
    pub show_boundaries: bool,
}

/// Horizontal dock side for desktop workspace side panes (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum PaneDockSide {
    /// Left side of the document canvas (default for Navigation).
    #[default]
    Left = 0,
    /// Right side of the document canvas (default for Styles/Comments/Reviewing).
    Right = 1,
}

/// Independent UI chrome scale multiplier (`0.75..=2.00`, default `1.00`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UiScale(f32);

impl UiScale {
    /// Minimum permitted UI chrome scale multiplier (`75%`).
    pub const MIN: f32 = 0.75;
    /// Maximum permitted UI chrome scale multiplier (`200%`).
    pub const MAX: f32 = 2.00;
    /// Default UI chrome scale multiplier (`100%`).
    pub const DEFAULT: f32 = 1.00;
    /// Standard desktop UI scale presets.
    pub const PRESETS: [f32; 8] = [0.75, 0.90, 1.00, 1.15, 1.25, 1.50, 1.75, 2.00];

    /// Constructs a validated [`UiScale`], rejecting non-finite or out-of-range factors.
    pub fn new(factor: f32) -> Result<Self, EngineError> {
        if !factor.is_finite() || !(Self::MIN..=Self::MAX).contains(&factor) {
            return Err(EngineError::InvalidDimension(format!(
                "UI scale {factor} must be finite in {}..={}",
                Self::MIN,
                Self::MAX
            )));
        }
        Ok(Self(factor))
    }

    /// Wraps a raw scale value without validation (typically followed by [`Self::sanitized`]).
    #[must_use]
    pub const fn from_unchecked(factor: f32) -> Self {
        Self(factor)
    }

    /// Returns the raw scale multiplier (`0.75..=2.00` when validated or sanitized).
    #[must_use]
    pub const fn factor(self) -> f32 {
        self.0
    }

    /// Returns a copy with non-finite values reset to `1.00` and finite values clamped to `0.75..=2.00`.
    #[must_use]
    pub fn sanitized(self) -> Self {
        if self.0.is_finite() {
            Self(self.0.clamp(Self::MIN, Self::MAX))
        } else {
            Self(Self::DEFAULT)
        }
    }
}

impl Default for UiScale {
    fn default() -> Self {
        Self(Self::DEFAULT)
    }
}

/// Maximum UTF-8 byte length permitted for each [`DocumentCoreProperties`] string field (`4 KiB`).
pub const MAX_CORE_PROP_BYTES: usize = 4096;
/// Maximum number of custom document properties in `docProps/custom.xml`.
pub const MAX_CUSTOM_PROPERTIES: usize = 256;
/// Maximum UTF-8 byte length permitted for a custom property name.
pub const MAX_CUSTOM_PROP_NAME_BYTES: usize = 256;

#[inline]
const fn is_valid_xml10_char(c: char) -> bool {
    matches!(
        c as u32,
        0x09 | 0x0A | 0x0D | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
    )
}

fn validate_core_prop_field(name: &str, value: Option<&str>) -> Result<(), EngineError> {
    let Some(text) = value else {
        return Ok(());
    };
    if text.len() > MAX_CORE_PROP_BYTES {
        return Err(EngineError::ResourceLimitExceeded(format!(
            "core property `{name}` ({} bytes) exceeds {MAX_CORE_PROP_BYTES} bytes",
            text.len()
        )));
    }
    if !text.chars().all(is_valid_xml10_char) {
        return Err(EngineError::InvalidIdentifier(format!(
            "core property `{name}` contains invalid XML 1.0 characters"
        )));
    }
    Ok(())
}

fn sanitize_core_prop_field(value: Option<String>) -> Option<String> {
    let raw = value?;
    let mut out = String::with_capacity(raw.len().min(MAX_CORE_PROP_BYTES));
    for ch in raw.chars().filter(|&c| is_valid_xml10_char(c)) {
        if out.len().saturating_add(ch.len_utf8()) > MAX_CORE_PROP_BYTES {
            break;
        }
        out.push(ch);
    }
    Some(out)
}

/// OPC Dublin Core & package core properties stored in `docProps/core.xml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DocumentCoreProperties {
    /// `<dc:title>`
    pub title: Option<String>,
    /// `<dc:subject>`
    pub subject: Option<String>,
    /// `<dc:creator>`
    pub creator: Option<String>,
    /// `<cp:keywords>`
    pub keywords: Option<String>,
    /// `<dc:description>`
    pub description: Option<String>,
    /// `<cp:category>`
    pub category: Option<String>,
    /// `<cp:lastModifiedBy>`
    pub last_modified_by: Option<String>,
    /// `<dcterms:created>` (W3CDTF timestamp string)
    pub created: Option<String>,
    /// `<dcterms:modified>` (W3CDTF timestamp string)
    pub modified: Option<String>,
}

impl DocumentCoreProperties {
    /// Validates every populated field against `MAX_CORE_PROP_BYTES` and XML 1.0 safety.
    pub fn validate(&self) -> Result<(), EngineError> {
        for (name, val) in [
            ("title", self.title.as_deref()),
            ("subject", self.subject.as_deref()),
            ("creator", self.creator.as_deref()),
            ("keywords", self.keywords.as_deref()),
            ("description", self.description.as_deref()),
            ("category", self.category.as_deref()),
            ("lastModifiedBy", self.last_modified_by.as_deref()),
            ("created", self.created.as_deref()),
            ("modified", self.modified.as_deref()),
        ] {
            validate_core_prop_field(name, val)?;
        }
        Ok(())
    }

    /// Returns a copy with XML-invalid characters stripped and fields truncated to `<= MAX_CORE_PROP_BYTES`.
    #[must_use]
    pub fn sanitized(self) -> Self {
        Self {
            title: sanitize_core_prop_field(self.title),
            subject: sanitize_core_prop_field(self.subject),
            creator: sanitize_core_prop_field(self.creator),
            keywords: sanitize_core_prop_field(self.keywords),
            description: sanitize_core_prop_field(self.description),
            category: sanitize_core_prop_field(self.category),
            last_modified_by: sanitize_core_prop_field(self.last_modified_by),
            created: sanitize_core_prop_field(self.created),
            modified: sanitize_core_prop_field(self.modified),
        }
    }
}

/// Value type stored in an OOXML `docProps/custom.xml` property (`vt:*`).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum CustomPropertyType {
    /// Text string (`<vt:lpwstr>`).
    #[default]
    Text = 0,
    /// Numeric value (`<vt:r8>` / `<vt:i4>`).
    Number = 1,
    /// ISO-8601 / W3CDTF timestamp (`<vt:filetime>`).
    Date = 2,
    /// Boolean value (`<vt:bool>`).
    Boolean = 3,
}

/// Single custom document property entry stored in `docProps/custom.xml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentCustomProperty {
    /// Property name (`property/@name`).
    pub name: String,
    /// Value variant (`vt:*`).
    pub prop_type: CustomPropertyType,
    /// Serialized property value text.
    pub value: String,
}

fn is_valid_iso_date_prefix(raw: &str) -> bool {
    let b = raw.as_bytes();
    b.len() >= 10
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit)
}

impl DocumentCustomProperty {
    /// Validates property name, length bounds, XML 1.0 safety, and typed value syntax.
    pub fn validate(&self) -> Result<(), EngineError> {
        let trimmed_name = self.name.trim();
        if trimmed_name.is_empty() {
            return Err(EngineError::InvalidIdentifier(
                "custom property name must not be empty".to_owned(),
            ));
        }
        if self.name.len() > MAX_CUSTOM_PROP_NAME_BYTES {
            return Err(EngineError::ResourceLimitExceeded(format!(
                "custom property name `{trimmed_name}` exceeds {MAX_CUSTOM_PROP_NAME_BYTES} bytes"
            )));
        }
        if !self.name.chars().all(is_valid_xml10_char) {
            return Err(EngineError::InvalidIdentifier(
                "custom property name contains invalid XML 1.0 characters".to_owned(),
            ));
        }
        if matches!(
            trimmed_name.to_ascii_lowercase().as_str(),
            "__proto__" | "constructor" | "prototype"
        ) {
            return Err(EngineError::InvalidIdentifier(format!(
                "reserved custom property name `{trimmed_name}`"
            )));
        }
        validate_core_prop_field(trimmed_name, Some(&self.value))?;
        let trimmed_val = self.value.trim();
        match self.prop_type {
            CustomPropertyType::Text => Ok(()),
            CustomPropertyType::Number => {
                if trimmed_val.parse::<f64>().is_ok_and(f64::is_finite) {
                    Ok(())
                } else {
                    Err(EngineError::InvalidIdentifier(format!(
                        "custom property `{trimmed_name}` must be a finite number"
                    )))
                }
            }
            CustomPropertyType::Boolean => {
                if matches!(
                    trimmed_val.to_ascii_lowercase().as_str(),
                    "true" | "false" | "1" | "0"
                ) {
                    Ok(())
                } else {
                    Err(EngineError::InvalidIdentifier(format!(
                        "custom property `{trimmed_name}` must be true or false"
                    )))
                }
            }
            CustomPropertyType::Date => {
                if is_valid_iso_date_prefix(trimmed_val) {
                    Ok(())
                } else {
                    Err(EngineError::InvalidIdentifier(format!(
                        "custom property `{trimmed_name}` must be a YYYY-MM-DD date/timestamp"
                    )))
                }
            }
        }
    }
}

/// Validates an entire collection of custom properties (`<= MAX_CUSTOM_PROPERTIES`, unique names).
pub fn validate_custom_properties_list(
    props: &[DocumentCustomProperty],
) -> Result<(), EngineError> {
    if props.len() > MAX_CUSTOM_PROPERTIES {
        return Err(EngineError::ResourceLimitExceeded(format!(
            "custom property count {} exceeds {MAX_CUSTOM_PROPERTIES}",
            props.len()
        )));
    }
    let mut seen = std::collections::BTreeSet::new();
    for entry in props {
        entry.validate()?;
        let key = entry.name.trim().to_ascii_lowercase();
        if !seen.insert(key) {
            return Err(EngineError::InvalidIdentifier(format!(
                "duplicate custom property name `{}`",
                entry.name.trim()
            )));
        }
    }
    Ok(())
}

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

/// Maximum number of variable-font variation coordinates stored per run.
pub const MAX_VARIATION_AXES: usize = 8;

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

/// Pattern matching mode used by Find & Replace (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum FindMatchMode {
    /// Plain literal substring matching (default).
    #[default]
    Literal = 0,
    /// Regular expression matching.
    Regex = 1,
    /// Word-style wildcard pattern matching.
    Wildcard = 2,
}

/// Document search scope for Find & Replace (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum FindScope {
    /// Active story only (default).
    #[default]
    ActiveStory = 0,
    /// All document stories (main body, headers, footers, footnotes, endnotes).
    AllStories = 1,
    /// Comments story only.
    Comments = 2,
    /// All document stories plus comments.
    DocumentAndComments = 3,
}

/// Section line-numbering restart rule (`w:lnNumType/@w:restart`, `1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum LineNumberRestart {
    /// Restart line numbering on each new page (`"newPage"`, default).
    #[default]
    NewPage = 0,
    /// Restart line numbering at each new section (`"newSection"`).
    NewSection = 1,
    /// Continue line numbering continuously from the previous section (`"continuous"`).
    Continuous = 2,
}

impl LineNumberRestart {
    /// Returns the OOXML `w:lnNumType/@w:restart` attribute token.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::NewPage => "newPage",
            Self::NewSection => "newSection",
            Self::Continuous => "continuous",
        }
    }

    /// Parses an OOXML `w:lnNumType/@w:restart` token into a [`LineNumberRestart`].
    #[must_use]
    pub fn from_wml_str(val: &str) -> Option<Self> {
        match val {
            "newPage" => Some(Self::NewPage),
            "newSection" => Some(Self::NewSection),
            "continuous" => Some(Self::Continuous),
            _ => None,
        }
    }
}

/// Section line numbering configuration (`w:sectPr/w:lnNumType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LineNumberingSpec {
    /// Line increment at which numbers are displayed (`1..=100`, default `1`).
    pub count_by: u16,
    /// Starting line number (`1..=32_767`, default `1`).
    pub start: u32,
    /// Optional distance from text to line numbers in twips (`0..=14_400`).
    pub distance_twips: Option<i32>,
    /// Page/section/continuous restart rule.
    pub restart: LineNumberRestart,
}

impl LineNumberingSpec {
    /// Minimum allowed line-number display increment.
    pub const MIN_COUNT_BY: u16 = 1;
    /// Maximum allowed line-number display increment.
    pub const MAX_COUNT_BY: u16 = 100;
    /// Minimum allowed starting line number.
    pub const MIN_START: u32 = 1;
    /// Maximum allowed starting line number.
    pub const MAX_START: u32 = 32_767;
    /// Maximum allowed distance between text and line numbers in twips (`10 inches`).
    pub const MAX_DISTANCE_TWIPS: i32 = 14_400;

    /// Validates line numbering bounds.
    pub fn validate(&self) -> Result<(), EngineError> {
        if !(Self::MIN_COUNT_BY..=Self::MAX_COUNT_BY).contains(&self.count_by) {
            return Err(EngineError::InvalidDimension(format!(
                "line numbering count_by {} must be in {}..={}",
                self.count_by,
                Self::MIN_COUNT_BY,
                Self::MAX_COUNT_BY
            )));
        }
        if !(Self::MIN_START..=Self::MAX_START).contains(&self.start) {
            return Err(EngineError::InvalidDimension(format!(
                "line numbering start {} must be in {}..={}",
                self.start,
                Self::MIN_START,
                Self::MAX_START
            )));
        }
        if let Some(distance) = self.distance_twips
            && !(0..=Self::MAX_DISTANCE_TWIPS).contains(&distance)
        {
            return Err(EngineError::InvalidDimension(format!(
                "line numbering distance {distance} twips must be in 0..={}",
                Self::MAX_DISTANCE_TWIPS
            )));
        }
        Ok(())
    }
}

impl Default for LineNumberingSpec {
    fn default() -> Self {
        Self {
            count_by: Self::MIN_COUNT_BY,
            start: Self::MIN_START,
            distance_twips: None,
            restart: LineNumberRestart::NewPage,
        }
    }
}

/// Supported bibliographic citation and reference formatting styles (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum CitationStyle {
    /// American Psychological Association style (default).
    #[default]
    Apa = 0,
    /// Modern Language Association style.
    Mla = 1,
    /// Chicago Manual of Style.
    Chicago = 2,
    /// Institute of Electrical and Electronics Engineers style.
    Ieee = 3,
    /// Harvard author-date style.
    Harvard = 4,
    /// ISO 690 international standard style.
    Iso690 = 5,
}

impl CitationStyle {
    /// Returns the canonical identifier string for this citation style.
    #[must_use]
    pub const fn as_id_str(self) -> &'static str {
        match self {
            Self::Apa => "apa",
            Self::Mla => "mla",
            Self::Chicago => "chicago",
            Self::Ieee => "ieee",
            Self::Harvard => "harvard",
            Self::Iso690 => "iso690",
        }
    }

    /// Parses a citation style identifier string (case-insensitive).
    #[must_use]
    pub fn from_id_str(val: &str) -> Option<Self> {
        match val.trim().to_ascii_lowercase().as_str() {
            "apa" => Some(Self::Apa),
            "mla" => Some(Self::Mla),
            "chicago" => Some(Self::Chicago),
            "ieee" => Some(Self::Ieee),
            "harvard" => Some(Self::Harvard),
            "iso690" | "iso-690" => Some(Self::Iso690),
            _ => None,
        }
    }

    /// Returns the human-readable display name of this citation style.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Apa => "APA",
            Self::Mla => "MLA",
            Self::Chicago => "Chicago",
            Self::Ieee => "IEEE",
            Self::Harvard => "Harvard",
            Self::Iso690 => "ISO 690",
        }
    }
}

/// Column value interpretation used when sorting table rows (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum TableSortType {
    /// Lexicographical case-folded text sort (default).
    #[default]
    Text = 0,
    /// Numeric value sort.
    Number = 1,
    /// Calendar date sort.
    Date = 2,
}

/// Sort ordering direction for table row sorting (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum TableSortDirection {
    /// Ascending order (`A` to `Z`, smallest to largest, default).
    #[default]
    Ascending = 0,
    /// Descending order (`Z` to `A`, largest to smallest).
    Descending = 1,
}

/// Delimiter used when converting plain text paragraphs into table columns.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum TextTableSeparator {
    /// Tab character delimiter (`\t`, default).
    #[default]
    Tab,
    /// Comma character delimiter (`,`).
    Comma,
    /// Paragraph break delimiter (single-column table).
    Paragraph,
    /// Custom non-control delimiter character.
    Other(char),
}

impl TextTableSeparator {
    /// Validates that a custom separator is not an ASCII or Unicode control character.
    pub fn validate(&self) -> Result<(), EngineError> {
        if let Self::Other(ch) = *self
            && (('\0'..='\x1f').contains(&ch) || ch.is_control())
        {
            return Err(EngineError::InvalidIdentifier(format!(
                "text-to-table separator U+{:04X} cannot be a control character",
                ch as u32
            )));
        }
        Ok(())
    }
}

/// Image color adjustment mode (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum ImageColorMode {
    /// Unmodified original image colors (default).
    #[default]
    Normal = 0,
    /// Desaturated grayscale luminance rendering.
    Grayscale = 1,
    /// High-contrast bilevel black-and-white threshold rendering.
    BlackWhite = 2,
    /// Lightened, reduced-contrast washout watermark rendering.
    Washout = 3,
    /// Warm sepia tone rendering.
    Sepia = 4,
    /// Inverted RGB channel rendering.
    Invert = 5,
}

impl ImageColorMode {
    /// Returns the canonical identifier string for this color mode.
    #[must_use]
    pub const fn as_id_str(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Grayscale => "grayscale",
            Self::BlackWhite => "blackWhite",
            Self::Washout => "washout",
            Self::Sepia => "sepia",
            Self::Invert => "invert",
        }
    }

    /// Parses a color mode identifier string (case-insensitive).
    #[must_use]
    pub fn from_id_str(val: &str) -> Option<Self> {
        match val.trim().to_ascii_lowercase().as_str() {
            "normal" => Some(Self::Normal),
            "grayscale" => Some(Self::Grayscale),
            "blackwhite" | "black_white" | "black-white" => Some(Self::BlackWhite),
            "washout" => Some(Self::Washout),
            "sepia" => Some(Self::Sepia),
            "invert" => Some(Self::Invert),
            _ => None,
        }
    }
}

fn validate_effect_offset(name: &str, value: i16) -> Result<(), EngineError> {
    if !(ImageEffectsSpec::MIN_OFFSET..=ImageEffectsSpec::MAX_OFFSET).contains(&value) {
        return Err(EngineError::InvalidDimension(format!(
            "image effect `{name}` value {value} must be in {}..={}",
            ImageEffectsSpec::MIN_OFFSET,
            ImageEffectsSpec::MAX_OFFSET
        )));
    }
    Ok(())
}

/// Word 2010+ `<a14:imgEffect>` artistic filter kind (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum ArtisticImageEffect {
    /// No artistic filter applied (default).
    #[default]
    None = 0,
    /// `<a14:artisticBlur>` soft focus blur.
    Blur = 1,
    /// `<a14:artisticGrayscale>` artistic grayscale.
    Grayscale = 2,
    /// `<a14:artisticInvert>` color inversion.
    Invert = 3,
    /// `<a14:artisticLightScreen>` halftone light-screen grid.
    LightScreen = 4,
    /// `<a14:artisticMarker>` quantized marker posterization.
    Marker = 5,
    /// `<a14:artisticMosaicBubbles>` mosaic cell quantization.
    MosaicBubbles = 6,
    /// `<a14:artisticPencilGrayscale>` grayscale edge-enhanced pencil sketch.
    PencilGrayscale = 7,
    /// `<a14:artisticPencilSketch>` color-tinted edge-enhanced pencil sketch.
    PencilSketch = 8,
    /// `<a14:artisticGlowEdges>` neon edge highlight.
    GlowEdges = 9,
    /// `<a14:artisticSharpenSoften>` directional sharpen or soften filter.
    SharpenSoften = 10,
    /// `<a14:artisticBrightnessContrast>` brightness/contrast adjustment.
    BrightnessContrast = 11,
    /// `<a14:artisticColorTemperature>` white-balance Kelvin shift.
    ColorTemperature = 12,
    /// `<a14:artisticSaturation>` saturation multiplier.
    Saturation = 13,
}

impl ArtisticImageEffect {
    /// Parses an `<a14:imgEffect>` child local element name.
    #[must_use]
    pub fn from_a14_local_name(name: &str) -> Option<Self> {
        match name.trim() {
            "artisticBlur" => Some(Self::Blur),
            "artisticGrayscale" => Some(Self::Grayscale),
            "artisticInvert" => Some(Self::Invert),
            "artisticLightScreen" => Some(Self::LightScreen),
            "artisticMarker" => Some(Self::Marker),
            "artisticMosaicBubbles" => Some(Self::MosaicBubbles),
            "artisticPencilGrayscale" => Some(Self::PencilGrayscale),
            "artisticPencilSketch" => Some(Self::PencilSketch),
            "artisticGlowEdges" => Some(Self::GlowEdges),
            "artisticSharpenSoften" => Some(Self::SharpenSoften),
            "artisticBrightnessContrast" => Some(Self::BrightnessContrast),
            "artisticColorTemperature" => Some(Self::ColorTemperature),
            "artisticSaturation" => Some(Self::Saturation),
            _ => None,
        }
    }
}

/// Non-destructive raster image tone, channel, color-mode, and artistic effect specification.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImageEffectsSpec {
    /// Color adjustment preset mode.
    pub color_mode: ImageColorMode,
    /// Brightness adjustment offset (`-100..=100`, default `0`).
    pub brightness: i16,
    /// Contrast adjustment offset (`-100..=100`, default `0`).
    pub contrast: i16,
    /// Saturation adjustment offset (`-100..=100`, default `0`).
    pub saturation: i16,
    /// Finite gamma curve exponent (`0.10..=10.0`, default `1.0`).
    pub gamma: f32,
    /// Red channel offset (`-100..=100`, default `0`).
    pub red_offset: i16,
    /// Green channel offset (`-100..=100`, default `0`).
    pub green_offset: i16,
    /// Blue channel offset (`-100..=100`, default `0`).
    pub blue_offset: i16,
    /// Luminance cutoff (`0..=255`, default `128`) used in [`ImageColorMode::BlackWhite`].
    pub bilevel_threshold: u8,
    /// Optional `<a:duotone>` dark/light RGBA8 endpoint pair mapping luminance `0..=255`.
    pub duotone: Option<[[u8; 4]; 2]>,
    /// Optional `<a:clrChange>` source RGBA8 key color (`clrFrom`).
    pub color_change_from: Option<[u8; 4]>,
    /// Optional `<a:clrChange>` replacement RGBA8 color (`clrTo`).
    pub color_change_to: Option<[u8; 4]>,
    /// Optional `<a:clrRepl>` solid replacement RGBA8 color preserving alpha.
    pub color_replace: Option<[u8; 4]>,
    /// DrawingML `<a:hsl>` hue rotation in degrees (`-360..=360`, default `0`).
    pub hue_shift_deg: i16,
    /// DrawingML `<a:hsl>` luminance shift (`-100..=100`, default `0`).
    pub lum_shift: i16,
    /// DrawingML `<a:tint>` hue angle in degrees (`0..=360`, default `0`).
    pub tint_hue_deg: i16,
    /// DrawingML `<a:tint>` intensity (`-100..=100`, default `0`).
    pub tint_amount: i16,
    /// DrawingML `<a:blur>` radius in pixels (`0.0..=64.0`, default `0.0`).
    pub blur_radius_px: f32,
    /// Optional Word 2010+ `<a14:imgEffect>` artistic filter.
    pub artistic_effect: ArtisticImageEffect,
    /// Primary integer parameter for [`Self::artistic_effect`].
    pub artistic_param: i16,
    /// Secondary integer parameter for [`Self::artistic_effect`].
    pub artistic_param2: i16,
}

impl ImageEffectsSpec {
    /// Minimum allowed tone or RGB channel offset.
    pub const MIN_OFFSET: i16 = -100;
    /// Maximum allowed tone or RGB channel offset.
    pub const MAX_OFFSET: i16 = 100;
    /// Minimum allowed gamma exponent.
    pub const MIN_GAMMA: f32 = 0.10;
    /// Maximum allowed gamma exponent.
    pub const MAX_GAMMA: f32 = 10.0;
    /// Default neutral gamma exponent.
    pub const DEFAULT_GAMMA: f32 = 1.0;
    /// Default midpoint threshold for [`ImageColorMode::BlackWhite`].
    pub const DEFAULT_BILEVEL_THRESHOLD: u8 = 128;
    /// Maximum allowed DrawingML blur radius in pixels.
    pub const MAX_BLUR_RADIUS_PX: f32 = 64.0;

    /// Returns `true` when this specification represents a no-op visual adjustment.
    #[must_use]
    pub fn is_identity(&self) -> bool {
        self.color_mode == ImageColorMode::Normal
            && self.brightness == 0
            && self.contrast == 0
            && self.saturation == 0
            && (self.gamma - Self::DEFAULT_GAMMA).abs() < 1e-6
            && self.red_offset == 0
            && self.green_offset == 0
            && self.blue_offset == 0
            && self.duotone.is_none()
            && (self.color_change_from.is_none() || self.color_change_to.is_none())
            && self.color_replace.is_none()
            && self.hue_shift_deg == 0
            && self.lum_shift == 0
            && self.tint_amount == 0
            && self.blur_radius_px.abs() < 1e-6
            && self.artistic_effect == ArtisticImageEffect::None
    }

    /// Validates all tone/channel offsets (`-100..=100`), finite `gamma` (`0.10..=10.0`), and DrawingML effect bounds.
    pub fn validate(&self) -> Result<(), EngineError> {
        for (name, value) in [
            ("brightness", self.brightness),
            ("contrast", self.contrast),
            ("saturation", self.saturation),
            ("red_offset", self.red_offset),
            ("green_offset", self.green_offset),
            ("blue_offset", self.blue_offset),
            ("lum_shift", self.lum_shift),
            ("tint_amount", self.tint_amount),
        ] {
            validate_effect_offset(name, value)?;
        }
        if !self.gamma.is_finite() || !(Self::MIN_GAMMA..=Self::MAX_GAMMA).contains(&self.gamma) {
            return Err(EngineError::InvalidDimension(format!(
                "image effect `gamma` {} must be finite in {}..={}",
                self.gamma,
                Self::MIN_GAMMA,
                Self::MAX_GAMMA
            )));
        }
        if !(-360..=360).contains(&self.hue_shift_deg) {
            return Err(EngineError::InvalidDimension(format!(
                "image effect `hue_shift_deg` {} must be in -360..=360",
                self.hue_shift_deg
            )));
        }
        if !(0..=360).contains(&self.tint_hue_deg) {
            return Err(EngineError::InvalidDimension(format!(
                "image effect `tint_hue_deg` {} must be in 0..=360",
                self.tint_hue_deg
            )));
        }
        if !self.blur_radius_px.is_finite()
            || !(0.0..=Self::MAX_BLUR_RADIUS_PX).contains(&self.blur_radius_px)
        {
            return Err(EngineError::InvalidDimension(format!(
                "image effect `blur_radius_px` {} must be finite in 0.0..={}",
                self.blur_radius_px,
                Self::MAX_BLUR_RADIUS_PX
            )));
        }
        if self.color_change_from.is_some() != self.color_change_to.is_some() {
            return Err(EngineError::InvalidDimension(
                "image effect `color_change_from` and `color_change_to` must both be set or both None"
                    .to_owned(),
            ));
        }
        if !(-1000..=12_000).contains(&self.artistic_param)
            || !(-1000..=1000).contains(&self.artistic_param2)
        {
            return Err(EngineError::InvalidDimension(format!(
                "image effect artistic parameters ({}, {}) out of bounds",
                self.artistic_param, self.artistic_param2
            )));
        }
        Ok(())
    }
}

impl Default for ImageEffectsSpec {
    fn default() -> Self {
        Self {
            color_mode: ImageColorMode::Normal,
            brightness: 0,
            contrast: 0,
            saturation: 0,
            gamma: Self::DEFAULT_GAMMA,
            red_offset: 0,
            green_offset: 0,
            blue_offset: 0,
            bilevel_threshold: Self::DEFAULT_BILEVEL_THRESHOLD,
            duotone: None,
            color_change_from: None,
            color_change_to: None,
            color_replace: None,
            hue_shift_deg: 0,
            lum_shift: 0,
            tint_hue_deg: 0,
            tint_amount: 0,
            blur_radius_px: 0.0,
            artistic_effect: ArtisticImageEffect::None,
            artistic_param: 0,
            artistic_param2: 0,
        }
    }
}

/// Target resolution preset for image compression (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum ImageCompressionPreset {
    /// Print quality (`220` PPI, default).
    #[default]
    Print220 = 0,
    /// Web / screen quality (`150` PPI).
    Web150 = 1,
    /// Compact email quality (`96` PPI).
    Email96 = 2,
    /// Custom target resolution.
    Custom = 3,
}

impl ImageCompressionPreset {
    /// Returns the preset target resolution in pixels per inch, or `None` for [`Self::Custom`].
    #[must_use]
    pub const fn target_ppi(self) -> Option<u16> {
        match self {
            Self::Print220 => Some(220),
            Self::Web150 => Some(150),
            Self::Email96 => Some(96),
            Self::Custom => None,
        }
    }
}

/// Output image encoding format chosen during compression (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum ImageCompressionFormat {
    /// Preserve compatible format or choose JPEG/PNG automatically based on transparency (default).
    #[default]
    Auto = 0,
    /// Re-encode as JPEG.
    Jpeg = 1,
    /// Re-encode as PNG.
    Png = 2,
    /// Re-encode as JPEG XL.
    Jxl = 3,
}

/// Supported DrawingML preset shape gallery geometries (`ECMA-376 §20.1.10.56` `ST_ShapeType`, `1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum ShapePresetKind {
    /// Rectangle (`"rect"`, default).
    #[default]
    Rect = 0,
    /// Rounded rectangle (`"roundRect"`).
    RoundRect = 1,
    /// Ellipse (`"ellipse"`).
    Ellipse = 2,
    /// Isosceles triangle (`"triangle"`).
    Triangle = 3,
    /// Right triangle (`"rtTriangle"`).
    RtTriangle = 4,
    /// Diamond (`"diamond"`).
    Diamond = 5,
    /// Parallelogram (`"parallelogram"`).
    Parallelogram = 6,
    /// Trapezoid (`"trapezoid"`).
    Trapezoid = 7,
    /// Regular pentagon (`"pentagon"`).
    Pentagon = 8,
    /// Regular hexagon (`"hexagon"`).
    Hexagon = 9,
    /// Regular octagon (`"octagon"`).
    Octagon = 10,
    /// Cross / plus (`"plus"`).
    Plus = 11,
    /// Heart (`"heart"`).
    Heart = 12,
    /// Straight line (`"line"`).
    Line = 13,
    /// Right block arrow (`"rightArrow"`).
    RightArrow = 14,
    /// Left block arrow (`"leftArrow"`).
    LeftArrow = 15,
    /// Up block arrow (`"upArrow"`).
    UpArrow = 16,
    /// Down block arrow (`"downArrow"`).
    DownArrow = 17,
    /// Left-right block arrow (`"leftRightArrow"`).
    LeftRightArrow = 18,
    /// Up-down block arrow (`"upDownArrow"`).
    UpDownArrow = 19,
    /// Chevron (`"chevron"`).
    Chevron = 20,
    /// 5-pointed star (`"star5"`).
    Star5 = 21,
    /// Rectangular wedge callout (`"wedgeRectCallout"`).
    WedgeRectCallout = 22,
    /// Cloud callout (`"cloudCallout"`).
    CloudCallout = 23,
    /// Single-snipped-corner rectangle (`"snip1Rect"`).
    Snip1Rect = 24,
    /// Rounded-rectangle wedge callout (`"wedgeRoundRectCallout"`).
    WedgeRoundRectCallout = 25,
    /// Orthogonal elbow connector (`"bentConnector3"`).
    BentConnector3 = 26,
    /// Curved connector (`"curvedConnector3"`).
    CurvedConnector3 = 27,
    /// Two-same-side-snipped rectangle (`"snip2SameRect"`).
    Snip2SameRect = 28,
    /// Diagonal-snipped rectangle (`"snip2DiagRect"`).
    Snip2DiagRect = 29,
    /// Snip and round single-corner rectangle (`"snipRoundRect"`).
    SnipRoundRect = 30,
    /// Single-rounded-corner rectangle (`"round1Rect"`).
    Round1Rect = 31,
    /// Two-same-side-rounded rectangle (`"round2SameRect"`).
    Round2SameRect = 32,
    /// Diagonal-rounded rectangle (`"round2DiagRect"`).
    Round2DiagRect = 33,
    /// Regular heptagon (`"heptagon"`).
    Heptagon = 34,
    /// Regular decagon (`"decagon"`).
    Decagon = 35,
    /// Regular dodecagon (`"dodecagon"`).
    Dodecagon = 36,
    /// Pie wedge (`"pie"`).
    Pie = 37,
    /// Circular chord (`"chord"`).
    Chord = 38,
    /// Teardrop (`"teardrop"`).
    Teardrop = 39,
    /// Picture frame (`"frame"`).
    Frame = 40,
    /// Half frame (`"halfFrame"`).
    HalfFrame = 41,
    /// L-corner (`"corner"`).
    Corner = 42,
    /// Diagonal stripe (`"diagStripe"`).
    DiagStripe = 43,
    /// Plaque (`"plaque"`).
    Plaque = 44,
    /// Cylinder (`"can"`).
    Can = 45,
    /// 3D cube (`"cube"`).
    Cube = 46,
    /// Beveled rectangle (`"bevel"`).
    Bevel = 47,
    /// Donut (`"donut"`).
    Donut = 48,
    /// No-symbol / prohibition (`"noSmoking"`).
    NoSmoking = 49,
    /// Block arc (`"blockArc"`).
    BlockArc = 50,
    /// Folded corner (`"foldedCorner"`).
    FoldedCorner = 51,
    /// Smiley face (`"smileyFace"`).
    SmileyFace = 52,
    /// Lightning bolt (`"lightningBolt"`).
    LightningBolt = 53,
    /// Sun (`"sun"`).
    Sun = 54,
    /// Crescent moon (`"moon"`).
    Moon = 55,
    /// Cloud (`"cloud"`).
    Cloud = 56,
    /// Open arc (`"arc"`).
    Arc = 57,
    /// Left bracket (`"leftBracket"`).
    LeftBracket = 58,
    /// Right bracket (`"rightBracket"`).
    RightBracket = 59,
    /// Left brace (`"leftBrace"`).
    LeftBrace = 60,
    /// Right brace (`"rightBrace"`).
    RightBrace = 61,
    /// 4-way quad arrow (`"quadArrow"`).
    QuadArrow = 62,
    /// Left-right-up arrow (`"leftRightUpArrow"`).
    LeftRightUpArrow = 63,
    /// Bent right arrow (`"bentArrow"`).
    BentArrow = 64,
    /// U-turn arrow (`"uturnArrow"`).
    UturnArrow = 65,
    /// Left-up arrow (`"leftUpArrow"`).
    LeftUpArrow = 66,
    /// Bent up arrow (`"bentUpArrow"`).
    BentUpArrow = 67,
    /// Curved right arrow (`"curvedRightArrow"`).
    CurvedRightArrow = 68,
    /// Curved left arrow (`"curvedLeftArrow"`).
    CurvedLeftArrow = 69,
    /// Curved up arrow (`"curvedUpArrow"`).
    CurvedUpArrow = 70,
    /// Curved down arrow (`"curvedDownArrow"`).
    CurvedDownArrow = 71,
    /// Striped right arrow (`"stripedRightArrow"`).
    StripedRightArrow = 72,
    /// Notched right arrow (`"notchedRightArrow"`).
    NotchedRightArrow = 73,
    /// Pentagon home plate (`"homePlate"`).
    HomePlate = 74,
    /// Right arrow callout (`"rightArrowCallout"`).
    RightArrowCallout = 75,
    /// Left arrow callout (`"leftArrowCallout"`).
    LeftArrowCallout = 76,
    /// Up arrow callout (`"upArrowCallout"`).
    UpArrowCallout = 77,
    /// Down arrow callout (`"downArrowCallout"`).
    DownArrowCallout = 78,
    /// Circular arrow (`"circularArrow"`).
    CircularArrow = 79,
    /// Equation plus (`"mathPlus"`).
    MathPlus = 80,
    /// Equation minus (`"mathMinus"`).
    MathMinus = 81,
    /// Equation multiply (`"mathMultiply"`).
    MathMultiply = 82,
    /// Equation divide (`"mathDivide"`).
    MathDivide = 83,
    /// Equation equal (`"mathEqual"`).
    MathEqual = 84,
    /// Equation not equal (`"mathNotEqual"`).
    MathNotEqual = 85,
    /// Flowchart process (`"flowChartProcess"`).
    FlowChartProcess = 86,
    /// Flowchart alternate process (`"flowChartAlternateProcess"`).
    FlowChartAlternateProcess = 87,
    /// Flowchart decision (`"flowChartDecision"`).
    FlowChartDecision = 88,
    /// Flowchart data (`"flowChartInputOutput"`).
    FlowChartInputOutput = 89,
    /// Flowchart predefined process (`"flowChartPredefinedProcess"`).
    FlowChartPredefinedProcess = 90,
    /// Flowchart internal storage (`"flowChartInternalStorage"`).
    FlowChartInternalStorage = 91,
    /// Flowchart document (`"flowChartDocument"`).
    FlowChartDocument = 92,
    /// Flowchart multidocument (`"flowChartMultidocument"`).
    FlowChartMultidocument = 93,
    /// Flowchart terminator (`"flowChartTerminator"`).
    FlowChartTerminator = 94,
    /// Flowchart preparation (`"flowChartPreparation"`).
    FlowChartPreparation = 95,
    /// Flowchart manual input (`"flowChartManualInput"`).
    FlowChartManualInput = 96,
    /// Flowchart manual operation (`"flowChartManualOperation"`).
    FlowChartManualOperation = 97,
    /// Flowchart connector (`"flowChartConnector"`).
    FlowChartConnector = 98,
    /// Flowchart off-page connector (`"flowChartOffpageConnector"`).
    FlowChartOffpageConnector = 99,
    /// Flowchart delay (`"flowChartDelay"`).
    FlowChartDelay = 100,
    /// Flowchart merge (`"flowChartMerge"`).
    FlowChartMerge = 101,
    /// Flowchart extract (`"flowChartExtract"`).
    FlowChartExtract = 102,
    /// Flowchart magnetic disk (`"flowChartMagneticDisk"`).
    FlowChartMagneticDisk = 103,
    /// Flowchart display (`"flowChartDisplay"`).
    FlowChartDisplay = 104,
    /// Explosion 1 (`"irregularSeal1"`).
    IrregularSeal1 = 105,
    /// Explosion 2 (`"irregularSeal2"`).
    IrregularSeal2 = 106,
    /// 4-point star (`"star4"`).
    Star4 = 107,
    /// 6-point star (`"star6"`).
    Star6 = 108,
    /// 7-point star (`"star7"`).
    Star7 = 109,
    /// 8-point star (`"star8"`).
    Star8 = 110,
    /// 10-point star (`"star10"`).
    Star10 = 111,
    /// 12-point star (`"star12"`).
    Star12 = 112,
    /// 16-point star (`"star16"`).
    Star16 = 113,
    /// 24-point star (`"star24"`).
    Star24 = 114,
    /// 32-point star (`"star32"`).
    Star32 = 115,
    /// Ribbon down (`"ribbon"`).
    Ribbon = 116,
    /// Ribbon up (`"ribbon2"`).
    Ribbon2 = 117,
    /// Curved ribbon down (`"ellipseRibbon"`).
    EllipseRibbon = 118,
    /// Curved ribbon up (`"ellipseRibbon2"`).
    EllipseRibbon2 = 119,
    /// Vertical scroll (`"verticalScroll"`).
    VerticalScroll = 120,
    /// Horizontal scroll (`"horizontalScroll"`).
    HorizontalScroll = 121,
    /// Wave banner (`"wave"`).
    Wave = 122,
    /// Double wave banner (`"doubleWave"`).
    DoubleWave = 123,
    /// Oval callout (`"wedgeEllipseCallout"`).
    WedgeEllipseCallout = 124,
    /// Line callout 1 with border (`"borderCallout1"`).
    BorderCallout1 = 125,
    /// Line callout 2 with border (`"borderCallout2"`).
    BorderCallout2 = 126,
    /// Line callout 3 with border (`"borderCallout3"`).
    BorderCallout3 = 127,
    /// Line callout 1 with accent bar (`"accentCallout1"`).
    AccentCallout1 = 128,
    /// Line callout 2 with accent bar (`"accentCallout2"`).
    AccentCallout2 = 129,
    /// Line callout 3 with accent bar (`"accentCallout3"`).
    AccentCallout3 = 130,
    /// Line callout 1 without border (`"callout1"`).
    Callout1 = 131,
    /// Line callout 2 without border (`"callout2"`).
    Callout2 = 132,
    /// Line callout 3 without border (`"callout3"`).
    Callout3 = 133,
    /// Action button Back/Previous (`"actionButtonBackPrevious"`).
    ActionButtonBackPrevious = 134,
    /// Action button Forward/Next (`"actionButtonForwardNext"`).
    ActionButtonForwardNext = 135,
    /// Action button Beginning (`"actionButtonBeginning"`).
    ActionButtonBeginning = 136,
    /// Action button End (`"actionButtonEnd"`).
    ActionButtonEnd = 137,
    /// Action button Home (`"actionButtonHome"`).
    ActionButtonHome = 138,
    /// Action button Information (`"actionButtonInformation"`).
    ActionButtonInformation = 139,
    /// Action button Return (`"actionButtonReturn"`).
    ActionButtonReturn = 140,
    /// Action button Document (`"actionButtonDocument"`).
    ActionButtonDocument = 141,
    /// Action button Sound (`"actionButtonSound"`).
    ActionButtonSound = 142,
    /// Action button Movie (`"actionButtonMovie"`).
    ActionButtonMovie = 143,
    /// Action button Help (`"actionButtonHelp"`).
    ActionButtonHelp = 144,
    /// Action button Blank (`"actionButtonBlank"`).
    ActionButtonBlank = 145,
    /// Inverted diagonal line (`"lineInv"`).
    LineInv = 146,
    /// Non-isosceles trapezoid (`"nonIsoscelesTrapezoid"`).
    NonIsoscelesTrapezoid = 147,
    /// Pie wedge (`"pieWedge"`).
    PieWedge = 148,
    /// Left-right arrow callout (`"leftRightArrowCallout"`).
    LeftRightArrowCallout = 149,
    /// Up-down arrow callout (`"upDownArrowCallout"`).
    UpDownArrowCallout = 150,
    /// Quad arrow callout (`"quadArrowCallout"`).
    QuadArrowCallout = 151,
    /// Left circular arrow (`"leftCircularArrow"`).
    LeftCircularArrow = 152,
    /// Left-right circular arrow (`"leftRightCircularArrow"`).
    LeftRightCircularArrow = 153,
    /// Swoosh arrow (`"swooshArrow"`).
    SwooshArrow = 154,
    /// Double bracket pair (`"bracketPair"`).
    BracketPair = 155,
    /// Double brace pair (`"bracePair"`).
    BracePair = 156,
    /// Straight connector (`"straightConnector1"`).
    StraightConnector1 = 157,
    /// 2-segment bent elbow connector (`"bentConnector2"`).
    BentConnector2 = 158,
    /// 4-segment bent elbow connector (`"bentConnector4"`).
    BentConnector4 = 159,
    /// 5-segment bent elbow connector (`"bentConnector5"`).
    BentConnector5 = 160,
    /// 2-segment curved connector (`"curvedConnector2"`).
    CurvedConnector2 = 161,
    /// 4-segment curved connector (`"curvedConnector4"`).
    CurvedConnector4 = 162,
    /// 5-segment curved connector (`"curvedConnector5"`).
    CurvedConnector5 = 163,
    /// Line callout 1 with accent bar and border (`"accentBorderCallout1"`).
    AccentBorderCallout1 = 164,
    /// Line callout 2 with accent bar and border (`"accentBorderCallout2"`).
    AccentBorderCallout2 = 165,
    /// Line callout 3 with accent bar and border (`"accentBorderCallout3"`).
    AccentBorderCallout3 = 166,
    /// Left-right ribbon (`"leftRightRibbon"`).
    LeftRightRibbon = 167,
    /// Flowchart punched card (`"flowChartPunchedCard"`).
    FlowChartPunchedCard = 168,
    /// Flowchart punched tape (`"flowChartPunchedTape"`).
    FlowChartPunchedTape = 169,
    /// Flowchart summing junction (`"flowChartSummingJunction"`).
    FlowChartSummingJunction = 170,
    /// Flowchart OR (`"flowChartOr"`).
    FlowChartOr = 171,
    /// Flowchart collate (`"flowChartCollate"`).
    FlowChartCollate = 172,
    /// Flowchart sort (`"flowChartSort"`).
    FlowChartSort = 173,
    /// Flowchart offline storage (`"flowChartOfflineStorage"`).
    FlowChartOfflineStorage = 174,
    /// Flowchart online storage (`"flowChartOnlineStorage"`).
    FlowChartOnlineStorage = 175,
    /// Flowchart sequential-access magnetic tape (`"flowChartMagneticTape"`).
    FlowChartMagneticTape = 176,
    /// Flowchart direct-access magnetic drum (`"flowChartMagneticDrum"`).
    FlowChartMagneticDrum = 177,
    /// 6-tooth gear (`"gear6"`).
    Gear6 = 178,
    /// 9-tooth gear (`"gear9"`).
    Gear9 = 179,
    /// Funnel (`"funnel"`).
    Funnel = 180,
    /// Corner tabs (`"cornerTabs"`).
    CornerTabs = 181,
    /// Square tabs (`"squareTabs"`).
    SquareTabs = 182,
    /// Plaque tabs (`"plaqueTabs"`).
    PlaqueTabs = 183,
    /// Chart X (`"chartX"`).
    ChartX = 184,
    /// Chart star (`"chartStar"`).
    ChartStar = 185,
    /// Chart plus (`"chartPlus"`).
    ChartPlus = 186,
}

impl ShapePresetKind {
    /// All 187 supported DrawingML preset shape variants in deterministic order.
    pub const ALL: [Self; 187] = [
        Self::Rect,
        Self::RoundRect,
        Self::Ellipse,
        Self::Triangle,
        Self::RtTriangle,
        Self::Diamond,
        Self::Parallelogram,
        Self::Trapezoid,
        Self::Pentagon,
        Self::Hexagon,
        Self::Octagon,
        Self::Plus,
        Self::Heart,
        Self::Line,
        Self::RightArrow,
        Self::LeftArrow,
        Self::UpArrow,
        Self::DownArrow,
        Self::LeftRightArrow,
        Self::UpDownArrow,
        Self::Chevron,
        Self::Star5,
        Self::WedgeRectCallout,
        Self::CloudCallout,
        Self::Snip1Rect,
        Self::WedgeRoundRectCallout,
        Self::BentConnector3,
        Self::CurvedConnector3,
        Self::Snip2SameRect,
        Self::Snip2DiagRect,
        Self::SnipRoundRect,
        Self::Round1Rect,
        Self::Round2SameRect,
        Self::Round2DiagRect,
        Self::Heptagon,
        Self::Decagon,
        Self::Dodecagon,
        Self::Pie,
        Self::Chord,
        Self::Teardrop,
        Self::Frame,
        Self::HalfFrame,
        Self::Corner,
        Self::DiagStripe,
        Self::Plaque,
        Self::Can,
        Self::Cube,
        Self::Bevel,
        Self::Donut,
        Self::NoSmoking,
        Self::BlockArc,
        Self::FoldedCorner,
        Self::SmileyFace,
        Self::LightningBolt,
        Self::Sun,
        Self::Moon,
        Self::Cloud,
        Self::Arc,
        Self::LeftBracket,
        Self::RightBracket,
        Self::LeftBrace,
        Self::RightBrace,
        Self::QuadArrow,
        Self::LeftRightUpArrow,
        Self::BentArrow,
        Self::UturnArrow,
        Self::LeftUpArrow,
        Self::BentUpArrow,
        Self::CurvedRightArrow,
        Self::CurvedLeftArrow,
        Self::CurvedUpArrow,
        Self::CurvedDownArrow,
        Self::StripedRightArrow,
        Self::NotchedRightArrow,
        Self::HomePlate,
        Self::RightArrowCallout,
        Self::LeftArrowCallout,
        Self::UpArrowCallout,
        Self::DownArrowCallout,
        Self::CircularArrow,
        Self::MathPlus,
        Self::MathMinus,
        Self::MathMultiply,
        Self::MathDivide,
        Self::MathEqual,
        Self::MathNotEqual,
        Self::FlowChartProcess,
        Self::FlowChartAlternateProcess,
        Self::FlowChartDecision,
        Self::FlowChartInputOutput,
        Self::FlowChartPredefinedProcess,
        Self::FlowChartInternalStorage,
        Self::FlowChartDocument,
        Self::FlowChartMultidocument,
        Self::FlowChartTerminator,
        Self::FlowChartPreparation,
        Self::FlowChartManualInput,
        Self::FlowChartManualOperation,
        Self::FlowChartConnector,
        Self::FlowChartOffpageConnector,
        Self::FlowChartDelay,
        Self::FlowChartMerge,
        Self::FlowChartExtract,
        Self::FlowChartMagneticDisk,
        Self::FlowChartDisplay,
        Self::IrregularSeal1,
        Self::IrregularSeal2,
        Self::Star4,
        Self::Star6,
        Self::Star7,
        Self::Star8,
        Self::Star10,
        Self::Star12,
        Self::Star16,
        Self::Star24,
        Self::Star32,
        Self::Ribbon,
        Self::Ribbon2,
        Self::EllipseRibbon,
        Self::EllipseRibbon2,
        Self::VerticalScroll,
        Self::HorizontalScroll,
        Self::Wave,
        Self::DoubleWave,
        Self::WedgeEllipseCallout,
        Self::BorderCallout1,
        Self::BorderCallout2,
        Self::BorderCallout3,
        Self::AccentCallout1,
        Self::AccentCallout2,
        Self::AccentCallout3,
        Self::Callout1,
        Self::Callout2,
        Self::Callout3,
        Self::ActionButtonBackPrevious,
        Self::ActionButtonForwardNext,
        Self::ActionButtonBeginning,
        Self::ActionButtonEnd,
        Self::ActionButtonHome,
        Self::ActionButtonInformation,
        Self::ActionButtonReturn,
        Self::ActionButtonDocument,
        Self::ActionButtonSound,
        Self::ActionButtonMovie,
        Self::ActionButtonHelp,
        Self::ActionButtonBlank,
        Self::LineInv,
        Self::NonIsoscelesTrapezoid,
        Self::PieWedge,
        Self::LeftRightArrowCallout,
        Self::UpDownArrowCallout,
        Self::QuadArrowCallout,
        Self::LeftCircularArrow,
        Self::LeftRightCircularArrow,
        Self::SwooshArrow,
        Self::BracketPair,
        Self::BracePair,
        Self::StraightConnector1,
        Self::BentConnector2,
        Self::BentConnector4,
        Self::BentConnector5,
        Self::CurvedConnector2,
        Self::CurvedConnector4,
        Self::CurvedConnector5,
        Self::AccentBorderCallout1,
        Self::AccentBorderCallout2,
        Self::AccentBorderCallout3,
        Self::LeftRightRibbon,
        Self::FlowChartPunchedCard,
        Self::FlowChartPunchedTape,
        Self::FlowChartSummingJunction,
        Self::FlowChartOr,
        Self::FlowChartCollate,
        Self::FlowChartSort,
        Self::FlowChartOfflineStorage,
        Self::FlowChartOnlineStorage,
        Self::FlowChartMagneticTape,
        Self::FlowChartMagneticDrum,
        Self::Gear6,
        Self::Gear9,
        Self::Funnel,
        Self::CornerTabs,
        Self::SquareTabs,
        Self::PlaqueTabs,
        Self::ChartX,
        Self::ChartStar,
        Self::ChartPlus,
    ];

    /// Returns the exact DrawingML `a:prstGeom/@prst` token.
    #[must_use]
    pub const fn as_prst_str(self) -> &'static str {
        match self {
            Self::Rect => "rect",
            Self::RoundRect => "roundRect",
            Self::Ellipse => "ellipse",
            Self::Triangle => "triangle",
            Self::RtTriangle => "rtTriangle",
            Self::Diamond => "diamond",
            Self::Parallelogram => "parallelogram",
            Self::Trapezoid => "trapezoid",
            Self::Pentagon => "pentagon",
            Self::Hexagon => "hexagon",
            Self::Octagon => "octagon",
            Self::Plus => "plus",
            Self::Heart => "heart",
            Self::Line => "line",
            Self::RightArrow => "rightArrow",
            Self::LeftArrow => "leftArrow",
            Self::UpArrow => "upArrow",
            Self::DownArrow => "downArrow",
            Self::LeftRightArrow => "leftRightArrow",
            Self::UpDownArrow => "upDownArrow",
            Self::Chevron => "chevron",
            Self::Star5 => "star5",
            Self::WedgeRectCallout => "wedgeRectCallout",
            Self::CloudCallout => "cloudCallout",
            Self::Snip1Rect => "snip1Rect",
            Self::WedgeRoundRectCallout => "wedgeRoundRectCallout",
            Self::BentConnector3 => "bentConnector3",
            Self::CurvedConnector3 => "curvedConnector3",
            Self::Snip2SameRect => "snip2SameRect",
            Self::Snip2DiagRect => "snip2DiagRect",
            Self::SnipRoundRect => "snipRoundRect",
            Self::Round1Rect => "round1Rect",
            Self::Round2SameRect => "round2SameRect",
            Self::Round2DiagRect => "round2DiagRect",
            Self::Heptagon => "heptagon",
            Self::Decagon => "decagon",
            Self::Dodecagon => "dodecagon",
            Self::Pie => "pie",
            Self::Chord => "chord",
            Self::Teardrop => "teardrop",
            Self::Frame => "frame",
            Self::HalfFrame => "halfFrame",
            Self::Corner => "corner",
            Self::DiagStripe => "diagStripe",
            Self::Plaque => "plaque",
            Self::Can => "can",
            Self::Cube => "cube",
            Self::Bevel => "bevel",
            Self::Donut => "donut",
            Self::NoSmoking => "noSmoking",
            Self::BlockArc => "blockArc",
            Self::FoldedCorner => "foldedCorner",
            Self::SmileyFace => "smileyFace",
            Self::LightningBolt => "lightningBolt",
            Self::Sun => "sun",
            Self::Moon => "moon",
            Self::Cloud => "cloud",
            Self::Arc => "arc",
            Self::LeftBracket => "leftBracket",
            Self::RightBracket => "rightBracket",
            Self::LeftBrace => "leftBrace",
            Self::RightBrace => "rightBrace",
            Self::QuadArrow => "quadArrow",
            Self::LeftRightUpArrow => "leftRightUpArrow",
            Self::BentArrow => "bentArrow",
            Self::UturnArrow => "uturnArrow",
            Self::LeftUpArrow => "leftUpArrow",
            Self::BentUpArrow => "bentUpArrow",
            Self::CurvedRightArrow => "curvedRightArrow",
            Self::CurvedLeftArrow => "curvedLeftArrow",
            Self::CurvedUpArrow => "curvedUpArrow",
            Self::CurvedDownArrow => "curvedDownArrow",
            Self::StripedRightArrow => "stripedRightArrow",
            Self::NotchedRightArrow => "notchedRightArrow",
            Self::HomePlate => "homePlate",
            Self::RightArrowCallout => "rightArrowCallout",
            Self::LeftArrowCallout => "leftArrowCallout",
            Self::UpArrowCallout => "upArrowCallout",
            Self::DownArrowCallout => "downArrowCallout",
            Self::CircularArrow => "circularArrow",
            Self::MathPlus => "mathPlus",
            Self::MathMinus => "mathMinus",
            Self::MathMultiply => "mathMultiply",
            Self::MathDivide => "mathDivide",
            Self::MathEqual => "mathEqual",
            Self::MathNotEqual => "mathNotEqual",
            Self::FlowChartProcess => "flowChartProcess",
            Self::FlowChartAlternateProcess => "flowChartAlternateProcess",
            Self::FlowChartDecision => "flowChartDecision",
            Self::FlowChartInputOutput => "flowChartInputOutput",
            Self::FlowChartPredefinedProcess => "flowChartPredefinedProcess",
            Self::FlowChartInternalStorage => "flowChartInternalStorage",
            Self::FlowChartDocument => "flowChartDocument",
            Self::FlowChartMultidocument => "flowChartMultidocument",
            Self::FlowChartTerminator => "flowChartTerminator",
            Self::FlowChartPreparation => "flowChartPreparation",
            Self::FlowChartManualInput => "flowChartManualInput",
            Self::FlowChartManualOperation => "flowChartManualOperation",
            Self::FlowChartConnector => "flowChartConnector",
            Self::FlowChartOffpageConnector => "flowChartOffpageConnector",
            Self::FlowChartDelay => "flowChartDelay",
            Self::FlowChartMerge => "flowChartMerge",
            Self::FlowChartExtract => "flowChartExtract",
            Self::FlowChartMagneticDisk => "flowChartMagneticDisk",
            Self::FlowChartDisplay => "flowChartDisplay",
            Self::IrregularSeal1 => "irregularSeal1",
            Self::IrregularSeal2 => "irregularSeal2",
            Self::Star4 => "star4",
            Self::Star6 => "star6",
            Self::Star7 => "star7",
            Self::Star8 => "star8",
            Self::Star10 => "star10",
            Self::Star12 => "star12",
            Self::Star16 => "star16",
            Self::Star24 => "star24",
            Self::Star32 => "star32",
            Self::Ribbon => "ribbon",
            Self::Ribbon2 => "ribbon2",
            Self::EllipseRibbon => "ellipseRibbon",
            Self::EllipseRibbon2 => "ellipseRibbon2",
            Self::VerticalScroll => "verticalScroll",
            Self::HorizontalScroll => "horizontalScroll",
            Self::Wave => "wave",
            Self::DoubleWave => "doubleWave",
            Self::WedgeEllipseCallout => "wedgeEllipseCallout",
            Self::BorderCallout1 => "borderCallout1",
            Self::BorderCallout2 => "borderCallout2",
            Self::BorderCallout3 => "borderCallout3",
            Self::AccentCallout1 => "accentCallout1",
            Self::AccentCallout2 => "accentCallout2",
            Self::AccentCallout3 => "accentCallout3",
            Self::Callout1 => "callout1",
            Self::Callout2 => "callout2",
            Self::Callout3 => "callout3",
            Self::ActionButtonBackPrevious => "actionButtonBackPrevious",
            Self::ActionButtonForwardNext => "actionButtonForwardNext",
            Self::ActionButtonBeginning => "actionButtonBeginning",
            Self::ActionButtonEnd => "actionButtonEnd",
            Self::ActionButtonHome => "actionButtonHome",
            Self::ActionButtonInformation => "actionButtonInformation",
            Self::ActionButtonReturn => "actionButtonReturn",
            Self::ActionButtonDocument => "actionButtonDocument",
            Self::ActionButtonSound => "actionButtonSound",
            Self::ActionButtonMovie => "actionButtonMovie",
            Self::ActionButtonHelp => "actionButtonHelp",
            Self::ActionButtonBlank => "actionButtonBlank",
            Self::LineInv => "lineInv",
            Self::NonIsoscelesTrapezoid => "nonIsoscelesTrapezoid",
            Self::PieWedge => "pieWedge",
            Self::LeftRightArrowCallout => "leftRightArrowCallout",
            Self::UpDownArrowCallout => "upDownArrowCallout",
            Self::QuadArrowCallout => "quadArrowCallout",
            Self::LeftCircularArrow => "leftCircularArrow",
            Self::LeftRightCircularArrow => "leftRightCircularArrow",
            Self::SwooshArrow => "swooshArrow",
            Self::BracketPair => "bracketPair",
            Self::BracePair => "bracePair",
            Self::StraightConnector1 => "straightConnector1",
            Self::BentConnector2 => "bentConnector2",
            Self::BentConnector4 => "bentConnector4",
            Self::BentConnector5 => "bentConnector5",
            Self::CurvedConnector2 => "curvedConnector2",
            Self::CurvedConnector4 => "curvedConnector4",
            Self::CurvedConnector5 => "curvedConnector5",
            Self::AccentBorderCallout1 => "accentBorderCallout1",
            Self::AccentBorderCallout2 => "accentBorderCallout2",
            Self::AccentBorderCallout3 => "accentBorderCallout3",
            Self::LeftRightRibbon => "leftRightRibbon",
            Self::FlowChartPunchedCard => "flowChartPunchedCard",
            Self::FlowChartPunchedTape => "flowChartPunchedTape",
            Self::FlowChartSummingJunction => "flowChartSummingJunction",
            Self::FlowChartOr => "flowChartOr",
            Self::FlowChartCollate => "flowChartCollate",
            Self::FlowChartSort => "flowChartSort",
            Self::FlowChartOfflineStorage => "flowChartOfflineStorage",
            Self::FlowChartOnlineStorage => "flowChartOnlineStorage",
            Self::FlowChartMagneticTape => "flowChartMagneticTape",
            Self::FlowChartMagneticDrum => "flowChartMagneticDrum",
            Self::Gear6 => "gear6",
            Self::Gear9 => "gear9",
            Self::Funnel => "funnel",
            Self::CornerTabs => "cornerTabs",
            Self::SquareTabs => "squareTabs",
            Self::PlaqueTabs => "plaqueTabs",
            Self::ChartX => "chartX",
            Self::ChartStar => "chartStar",
            Self::ChartPlus => "chartPlus",
        }
    }

    /// Parses a DrawingML `a:prstGeom/@prst` token into a [`ShapePresetKind`].
    #[must_use]
    pub fn from_prst_str(val: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|k| k.as_prst_str() == val)
    }
}

/// DrawingML preset stroke dash pattern (`ECMA-376 §20.1.10.48` `ST_PresetLineDashVal`, `1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum ShapeStrokeDash {
    /// Solid continuous stroke (`"solid"`, default).
    #[default]
    Solid = 0,
    /// Dashed stroke (`"dash"`).
    Dash = 1,
    /// Dotted stroke (`"dot"`).
    Dot = 2,
    /// Alternating dash-dot stroke (`"dashDot"`).
    DashDot = 3,
}

impl ShapeStrokeDash {
    /// Returns the exact DrawingML `a:prstDash/@val` token.
    #[must_use]
    pub const fn as_prst_str(self) -> &'static str {
        match self {
            Self::Solid => "solid",
            Self::Dash => "dash",
            Self::Dot => "dot",
            Self::DashDot => "dashDot",
        }
    }

    /// Parses a DrawingML `a:prstDash/@val` token into a [`ShapeStrokeDash`].
    #[must_use]
    pub fn from_prst_str(val: &str) -> Option<Self> {
        match val {
            "solid" => Some(Self::Solid),
            "dash" | "sysDash" | "lgDash" => Some(Self::Dash),
            "dot" | "sysDot" => Some(Self::Dot),
            "dashDot" | "lgDashDot" | "sysDashDot" | "lgDashDotDot" | "sysDashDotDot" => {
                Some(Self::DashDot)
            }
            _ => None,
        }
    }
}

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
            "pictureaccentlist"
            | "picture_accent_list"
            | "accentprocess"
            | "accent_process" => Some(Self::PictureAccentList),
            "verticaltimeline"
            | "vertical_timeline"
            | "timeline"
            | "basictimeline"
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
}

impl FormValidationRule {
    /// Maximum UTF-8 byte length permitted for [`Self::Regex`] patterns.
    pub const MAX_REGEX_BYTES: usize = 256;

    /// Validates numeric bounds and regex pattern limits.
    pub fn validate(&self) -> Result<(), EngineError> {
        match self {
            Self::None | Self::Email | Self::Phone | Self::ZipCode => Ok(()),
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

/// End-of-page / end-of-column hyphenation placement policy (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum HyphenationAcrossPageRule {
    /// Allow hyphenated words to split across a page or column break (default).
    #[default]
    Allow = 0,
    /// Move the entire split word to the next page or column.
    MoveWord = 1,
    /// Move the entire final hyphenated line to the next page or column.
    MoveLine = 2,
}

impl HyphenationAcrossPageRule {
    /// Returns the canonical camelCase identifier string for this rule.
    #[must_use]
    pub const fn as_id_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::MoveWord => "moveWord",
            Self::MoveLine => "moveLine",
        }
    }

    /// Parses an across-page hyphenation rule identifier (case-insensitive).
    #[must_use]
    pub fn from_id_str(val: &str) -> Option<Self> {
        match val.trim().to_ascii_lowercase().as_str() {
            "allow" => Some(Self::Allow),
            "moveword" | "move_word" | "move-word" => Some(Self::MoveWord),
            "moveline" | "move_line" | "move-line" => Some(Self::MoveLine),
            _ => None,
        }
    }
}

/// Custom justified word-spacing percentage targets (`8` bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct WordSpacingControl {
    /// Whether custom word-spacing percentages override default justification (`false` by default).
    pub enabled: bool,
    /// Minimum allowed inter-word spacing percentage (`50..=100`, default `80`).
    pub min_pct: u16,
    /// Desired inter-word spacing percentage (`50..=200`, default `100`).
    pub desired_pct: u16,
    /// Maximum allowed inter-word spacing percentage (`100..=500`, default `133`).
    pub max_pct: u16,
}

impl WordSpacingControl {
    /// Minimum permitted lower-bound word-spacing percentage (`50%`).
    pub const MIN_PCT_LOWER: u16 = 50;
    /// Maximum permitted lower-bound word-spacing percentage (`100%`).
    pub const MIN_PCT_UPPER: u16 = 100;
    /// Maximum permitted desired word-spacing percentage (`200%`).
    pub const DESIRED_PCT_UPPER: u16 = 200;
    /// Minimum permitted upper-bound word-spacing percentage (`100%`).
    pub const MAX_PCT_LOWER: u16 = 100;
    /// Maximum permitted upper-bound word-spacing percentage (`500%`).
    pub const MAX_PCT_UPPER: u16 = 500;
    /// Default minimum word-spacing percentage (`80%`).
    pub const DEFAULT_MIN_PCT: u16 = 80;
    /// Default desired word-spacing percentage (`100%`).
    pub const DEFAULT_DESIRED_PCT: u16 = 100;
    /// Default maximum word-spacing percentage (`133%`).
    pub const DEFAULT_MAX_PCT: u16 = 133;

    /// Validates word-spacing percentage bounds and ordering (`min <= desired <= max`).
    pub fn validate(&self) -> Result<(), EngineError> {
        if !(Self::MIN_PCT_LOWER..=Self::MIN_PCT_UPPER).contains(&self.min_pct) {
            return Err(EngineError::InvalidDimension(format!(
                "word spacing min_pct {} must be in {}..={}",
                self.min_pct,
                Self::MIN_PCT_LOWER,
                Self::MIN_PCT_UPPER
            )));
        }
        if !(Self::MIN_PCT_LOWER..=Self::DESIRED_PCT_UPPER).contains(&self.desired_pct) {
            return Err(EngineError::InvalidDimension(format!(
                "word spacing desired_pct {} must be in {}..={}",
                self.desired_pct,
                Self::MIN_PCT_LOWER,
                Self::DESIRED_PCT_UPPER
            )));
        }
        if !(Self::MAX_PCT_LOWER..=Self::MAX_PCT_UPPER).contains(&self.max_pct) {
            return Err(EngineError::InvalidDimension(format!(
                "word spacing max_pct {} must be in {}..={}",
                self.max_pct,
                Self::MAX_PCT_LOWER,
                Self::MAX_PCT_UPPER
            )));
        }
        if self.min_pct > self.desired_pct || self.desired_pct > self.max_pct {
            return Err(EngineError::InvalidDimension(format!(
                "word spacing percentages must satisfy {} <= {} <= {}",
                self.min_pct, self.desired_pct, self.max_pct
            )));
        }
        Ok(())
    }
}

impl Default for WordSpacingControl {
    fn default() -> Self {
        Self {
            enabled: false,
            min_pct: Self::DEFAULT_MIN_PCT,
            desired_pct: Self::DEFAULT_DESIRED_PCT,
            max_pct: Self::DEFAULT_MAX_PCT,
        }
    }
}

/// Document-level automatic hyphenation and word-spacing configuration (`word/settings.xml`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct HyphenationSettings {
    /// Enables automatic Liang hyphenation across eligible paragraphs (`false` by default).
    pub auto_hyphenation: bool,
    /// Allows automatic hyphenation of ALL-CAPS words (`true` by default; `false` emits `w:doNotHyphenateCaps`).
    pub hyphenate_caps: bool,
    /// Hyphenation zone width in twips (`0..=14_400`, default `360` = `0.25 in`).
    pub hyphenation_zone_twips: u32,
    /// Maximum consecutive hyphenated lines (`0` = unlimited, `0..=50`, default `0`).
    pub consecutive_hyphen_limit: u16,
    /// Minimum word character length eligible for hyphenation (`2..=32`, default `5`).
    pub min_word_length: u8,
    /// Minimum characters required before a hyphen break (`1..=16`, default `2`).
    pub min_leading_chars: u8,
    /// Minimum characters required after a hyphen break (`1..=16`, default `2`).
    pub min_trailing_chars: u8,
    /// Policy when a hyphenated word lands at a page or column break.
    pub across_page_rule: HyphenationAcrossPageRule,
    /// Justified inter-word spacing target bounds.
    pub word_spacing: WordSpacingControl,
}

impl HyphenationSettings {
    /// Default hyphenation zone in twips (`0.25 in`).
    pub const DEFAULT_ZONE_TWIPS: u32 = 360;
    /// Maximum allowed hyphenation zone in twips (`10 in`).
    pub const MAX_ZONE_TWIPS: u32 = 14_400;
    /// Maximum allowed consecutive hyphen limit.
    pub const MAX_CONSECUTIVE_LIMIT: u16 = 50;
    /// Minimum eligible word length.
    pub const MIN_WORD_LENGTH: u8 = 2;
    /// Maximum eligible word length.
    pub const MAX_WORD_LENGTH: u8 = 32;
    /// Default minimum word length.
    pub const DEFAULT_MIN_WORD_LENGTH: u8 = 5;
    /// Minimum characters before/after hyphen.
    pub const MIN_EDGE_CHARS: u8 = 1;
    /// Maximum characters before/after hyphen.
    pub const MAX_EDGE_CHARS: u8 = 16;
    /// Default characters before/after hyphen.
    pub const DEFAULT_EDGE_CHARS: u8 = 2;

    /// Returns `true` when every field equals [`HyphenationSettings::default()`].
    #[must_use]
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Validates all numeric bounds, character-count constraints, and word-spacing invariants.
    pub fn validate(&self) -> Result<(), EngineError> {
        if self.hyphenation_zone_twips > Self::MAX_ZONE_TWIPS {
            return Err(EngineError::InvalidDimension(format!(
                "hyphenation zone {} twips exceeds maximum {}",
                self.hyphenation_zone_twips,
                Self::MAX_ZONE_TWIPS
            )));
        }
        if self.consecutive_hyphen_limit > Self::MAX_CONSECUTIVE_LIMIT {
            return Err(EngineError::InvalidDimension(format!(
                "consecutive hyphen limit {} exceeds maximum {}",
                self.consecutive_hyphen_limit,
                Self::MAX_CONSECUTIVE_LIMIT
            )));
        }
        if !(Self::MIN_WORD_LENGTH..=Self::MAX_WORD_LENGTH).contains(&self.min_word_length) {
            return Err(EngineError::InvalidDimension(format!(
                "min_word_length {} must be in {}..={}",
                self.min_word_length,
                Self::MIN_WORD_LENGTH,
                Self::MAX_WORD_LENGTH
            )));
        }
        if !(Self::MIN_EDGE_CHARS..=Self::MAX_EDGE_CHARS).contains(&self.min_leading_chars) {
            return Err(EngineError::InvalidDimension(format!(
                "min_leading_chars {} must be in {}..={}",
                self.min_leading_chars,
                Self::MIN_EDGE_CHARS,
                Self::MAX_EDGE_CHARS
            )));
        }
        if !(Self::MIN_EDGE_CHARS..=Self::MAX_EDGE_CHARS).contains(&self.min_trailing_chars) {
            return Err(EngineError::InvalidDimension(format!(
                "min_trailing_chars {} must be in {}..={}",
                self.min_trailing_chars,
                Self::MIN_EDGE_CHARS,
                Self::MAX_EDGE_CHARS
            )));
        }
        let min_combined = u16::from(self.min_leading_chars) + u16::from(self.min_trailing_chars);
        if min_combined > u16::from(self.min_word_length) {
            return Err(EngineError::InvalidDimension(format!(
                "min_leading_chars ({}) + min_trailing_chars ({}) exceeds min_word_length ({})",
                self.min_leading_chars, self.min_trailing_chars, self.min_word_length
            )));
        }
        self.word_spacing.validate()
    }
}

impl Default for HyphenationSettings {
    fn default() -> Self {
        Self {
            auto_hyphenation: false,
            hyphenate_caps: true,
            hyphenation_zone_twips: Self::DEFAULT_ZONE_TWIPS,
            consecutive_hyphen_limit: 0,
            min_word_length: Self::DEFAULT_MIN_WORD_LENGTH,
            min_leading_chars: Self::DEFAULT_EDGE_CHARS,
            min_trailing_chars: Self::DEFAULT_EDGE_CHARS,
            across_page_rule: HyphenationAcrossPageRule::Allow,
            word_spacing: WordSpacingControl::default(),
        }
    }
}

/// Compliance rule domain (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum ComplianceDomain {
    /// Writing clarity, style, and phrasing rules.
    Writing = 0,
    /// Orthography, spelling variants, and capitalization rules.
    Orthography = 1,
    /// Typographic punctuation, spacing, quotes, dashes, and script rules.
    #[default]
    Typography = 2,
}

impl ComplianceDomain {
    /// Every compliance domain in deterministic enum order.
    pub const ALL: [Self; 3] = [Self::Writing, Self::Orthography, Self::Typography];

    /// Returns the canonical camelCase identifier for this domain.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Writing => "writing",
            Self::Orthography => "orthography",
            Self::Typography => "typography",
        }
    }
}

/// Maximum number of per-rule disables retained in [`ComplianceConfig::disabled_rules`].
pub const MAX_DISABLED_COMPLIANCE_RULES: usize = 512;

/// Document compliance monitoring toggles and per-rule disable list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ComplianceConfig {
    /// Master switch enabling live compliance checking while editing.
    pub enabled: bool,
    /// Enable writing rules.
    pub check_writing: bool,
    /// Enable orthography rules.
    pub check_orthography: bool,
    /// Enable typography rules.
    pub check_typography: bool,
    /// Deterministically ordered set of disabled compliance rule IDs.
    pub disabled_rules: BTreeSet<String>,
}

impl ComplianceConfig {
    /// Returns `true` when both master monitoring and `domain` are active.
    #[must_use]
    pub const fn is_domain_enabled(&self, domain: ComplianceDomain) -> bool {
        if !self.enabled {
            return false;
        }
        match domain {
            ComplianceDomain::Writing => self.check_writing,
            ComplianceDomain::Orthography => self.check_orthography,
            ComplianceDomain::Typography => self.check_typography,
        }
    }
}

impl Default for ComplianceConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            check_writing: true,
            check_orthography: true,
            check_typography: true,
            disabled_rules: BTreeSet::new(),
        }
    }
}

/// Metadata summary for an installed compliance rule package.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompliancePackInfo {
    /// Normalized BCP-47 language tag (e.g. `"en-US"`).
    pub language: String,
    /// Whether the active pack is bundled or user-installed.
    pub source: DictionaryPackSource,
    /// Semantic version string for the rule package.
    pub version: String,
    /// Total number of rules in this package.
    pub rule_count: usize,
    /// Number of writing rules in this package.
    pub writing_count: usize,
    /// Number of orthography rules in this package.
    pub orthography_count: usize,
    /// Number of typography rules in this package.
    pub typography_count: usize,
    /// Public style guides, W3C specs, or standards cited by this package.
    pub sources: Vec<String>,
}

/// Summary descriptor for an individual compliance rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceRuleSummary {
    /// Stable rule identifier.
    pub id: String,
    /// Compliance domain (`writing`, `orthography`, or `typography`).
    pub domain: ComplianceDomain,
    /// Normalized BCP-47 language tag of the owning package.
    pub language: String,
    /// Concise human-readable rule title.
    pub title: String,
    /// Detailed rule explanation.
    pub description: String,
    /// Public style guide or standard reference.
    pub source_ref: String,
    /// Whether the rule is currently enabled under the active [`ComplianceConfig`].
    pub enabled: bool,
    /// Whether batch "Correct All Safe" may apply this rule automatically.
    pub auto_fix_safe: bool,
}

/// Proofing category toggles and per-rule disable list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProofRuleConfig {
    /// Enable spell checking.
    pub check_spelling: bool,
    /// Enable grammar rule checking.
    pub check_grammar: bool,
    /// Enable style suggestions.
    pub check_style: bool,
    /// Deterministically ordered set of disabled rule identifiers (e.g. `"style.passive_voice"`).
    pub disabled_rules: BTreeSet<String>,
}

impl Default for ProofRuleConfig {
    fn default() -> Self {
        Self {
            check_spelling: true,
            check_grammar: true,
            check_style: true,
            disabled_rules: BTreeSet::new(),
        }
    }
}

/// Opt-in configuration for optional local/remote LanguageTool grammar checking (`enabled: false` by default).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LanguageToolConfig {
    /// Whether LanguageTool integration is enabled (`false` by default).
    pub enabled: bool,
    /// HTTP `/v2/check` endpoint URL (loopback `http://127.0.0.1:8081/v2/check` by default).
    pub endpoint: String,
    /// Explicit opt-in allowing non-loopback HTTP hosts (`false` by default).
    pub allow_remote: bool,
    /// Request connect/read timeout in milliseconds (`100..=30_000`, default `3_000`).
    pub timeout_ms: u32,
}

impl LanguageToolConfig {
    /// Default local loopback LanguageTool endpoint.
    pub const DEFAULT_ENDPOINT: &'static str = "http://127.0.0.1:8081/v2/check";
    /// Maximum permitted endpoint URL byte length.
    pub const MAX_ENDPOINT_BYTES: usize = 512;
    /// Minimum permitted request timeout in milliseconds.
    pub const MIN_TIMEOUT_MS: u32 = 100;
    /// Maximum permitted request timeout in milliseconds.
    pub const MAX_TIMEOUT_MS: u32 = 30_000;
    /// Default request timeout in milliseconds.
    pub const DEFAULT_TIMEOUT_MS: u32 = 3_000;

    /// Validates timeout bounds, endpoint length, `http://` prefix, non-empty host, and absence of whitespace/control chars.
    pub fn validate(&self) -> Result<(), EngineError> {
        if !(Self::MIN_TIMEOUT_MS..=Self::MAX_TIMEOUT_MS).contains(&self.timeout_ms) {
            return Err(EngineError::InvalidDimension(format!(
                "LanguageTool timeout_ms {} must be in {}..={}",
                self.timeout_ms,
                Self::MIN_TIMEOUT_MS,
                Self::MAX_TIMEOUT_MS
            )));
        }
        if self.endpoint.len() > Self::MAX_ENDPOINT_BYTES {
            return Err(EngineError::ResourceLimitExceeded(format!(
                "LanguageTool endpoint ({} bytes) exceeds {} bytes",
                self.endpoint.len(),
                Self::MAX_ENDPOINT_BYTES
            )));
        }
        if self
            .endpoint
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(EngineError::SecurityViolation(
                "LanguageTool endpoint cannot contain whitespace or control characters".to_owned(),
            ));
        }
        let Some(rest) = self.endpoint.strip_prefix("http://") else {
            return Err(EngineError::SecurityViolation(
                "LanguageTool endpoint must use the http:// scheme".to_owned(),
            ));
        };
        if rest.is_empty() || rest.starts_with(['/', '\\', ':', '@', '?', '#']) {
            return Err(EngineError::SecurityViolation(
                "LanguageTool endpoint must include a host".to_owned(),
            ));
        }
        Ok(())
    }
}

impl Default for LanguageToolConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint: Self::DEFAULT_ENDPOINT.to_owned(),
            allow_remote: false,
            timeout_ms: Self::DEFAULT_TIMEOUT_MS,
        }
    }
}

/// Origin of an installed proofing dictionary pack (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum DictionaryPackSource {
    /// Embedded read-only bundled pack (default).
    #[default]
    Bundled = 0,
    /// User-installed pack or override from `<profile>/dictionaries/` or `proof.installDictionary`.
    User = 1,
}

/// Metadata summary for an installed language pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DictionaryPackInfo {
    /// Normalized BCP-47 language tag (e.g. `"en-US"`).
    pub language: String,
    /// Whether the active pack is bundled or user-installed.
    pub source: DictionaryPackSource,
    /// Approximate lexicon entry count.
    pub word_count: usize,
    /// Whether automatic Liang hyphenation patterns are available for this language.
    pub has_hyphenation: bool,
    /// Whether an offline MyThes thesaurus dataset is available for this language.
    pub has_thesaurus: bool,
}

/// One part-of-speech grouped sense entry in a thesaurus lookup result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThesaurusSense {
    /// Part-of-speech label (e.g. `"noun"`, `"verb"`, `"adj"`, `"adv"`).
    pub part_of_speech: String,
    /// Primary meaning / gloss label for this sense group.
    pub meaning: String,
    /// Ordered synonym suggestions (preserving query casing).
    pub synonyms: Vec<String>,
    /// Ordered antonym suggestions (preserving query casing).
    pub antonyms: Vec<String>,
}

/// Offline thesaurus lookup result for a headword and language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThesaurusEntry {
    /// Matched headword (or queried word).
    pub headword: String,
    /// Language tag used for the lookup.
    pub language: String,
    /// Grouped senses ordered deterministically.
    pub senses: Vec<ThesaurusSense>,
}

/// Conflict resolution policy applied during 3-way document combine/merge (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum MergeConflictPolicy {
    /// Preserve both conflicting edits as attributed tracked changes (default).
    #[default]
    KeepBothAsTracked = 0,
    /// Resolve conflicts by keeping our revision.
    PreferOurs = 1,
    /// Resolve conflicts by accepting their revision.
    PreferTheirs = 2,
}

impl MergeConflictPolicy {
    /// Returns the canonical camelCase identifier string for this merge conflict policy.
    #[must_use]
    pub const fn as_id_str(self) -> &'static str {
        match self {
            Self::KeepBothAsTracked => "keepBothAsTracked",
            Self::PreferOurs => "preferOurs",
            Self::PreferTheirs => "preferTheirs",
        }
    }

    /// Parses a merge conflict policy identifier (case-insensitive).
    #[must_use]
    pub fn from_id_str(val: &str) -> Option<Self> {
        match val.trim().to_ascii_lowercase().as_str() {
            "keepbothastracked"
            | "keep_both_as_tracked"
            | "keep-both-as-tracked"
            | "keepboth"
            | "keep_both"
            | "keep-both"
            | "both" => Some(Self::KeepBothAsTracked),
            "preferours" | "prefer_ours" | "prefer-ours" | "ours" => Some(Self::PreferOurs),
            "prefertheirs" | "prefer_theirs" | "prefer-theirs" | "theirs" => {
                Some(Self::PreferTheirs)
            }
            _ => None,
        }
    }
}

/// Visual fill style for redacted regions in rasterized PDF output (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub enum RedactionStyle {
    /// Solid black redaction bar (default).
    #[default]
    Black = 0,
    /// Solid white redaction bar.
    White = 1,
}

impl RedactionStyle {
    /// Returns the canonical identifier string for this redaction bar style.
    #[must_use]
    pub const fn as_id_str(self) -> &'static str {
        match self {
            Self::Black => "black",
            Self::White => "white",
        }
    }

    /// Parses a redaction style identifier (case-insensitive).
    #[must_use]
    pub fn from_id_str(val: &str) -> Option<Self> {
        match val.trim().to_ascii_lowercase().as_str() {
            "black" => Some(Self::Black),
            "white" => Some(Self::White),
            _ => None,
        }
    }
}

/// Target region or node marked for permanent rasterized PDF redaction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RedactionTarget {
    /// UTF-16 character span inside a paragraph.
    ParagraphRange {
        /// Owning OPC XML part path.
        part_id: PartId,
        /// Target paragraph [`NodeId`].
        paragraph_id: NodeId,
        /// Inclusive UTF-16 start offset.
        utf16_start: u32,
        /// Exclusive UTF-16 end offset.
        utf16_end: u32,
    },
    /// Entire block node (paragraph, table, or drawing container).
    BlockNode {
        /// Owning OPC XML part path.
        part_id: PartId,
        /// Target block [`NodeId`].
        node_id: NodeId,
    },
    /// Explicit page rectangle in points on a zero-based rendered page.
    PageRect {
        /// Zero-based page index.
        page_index: usize,
        /// Left coordinate in points.
        x_pt: f64,
        /// Top coordinate in points.
        y_pt: f64,
        /// Rectangle width in points.
        width_pt: f64,
        /// Rectangle height in points.
        height_pt: f64,
    },
}

/// Single redaction mark queued for sanitized flattened PDF export.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RedactionMark {
    /// Unique mark identifier within the session/document.
    pub id: u64,
    /// Target text span, block node, or explicit page rectangle.
    pub target: RedactionTarget,
    /// Bar fill style for this mark.
    pub style: RedactionStyle,
    /// Optional overlay code or reason tag (for UI display only; omitted when flattened).
    pub label: Option<String>,
}

/// Options controlling pixel-flattened redaction PDF export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct RedactionPdfOptions {
    /// Rasterization resolution in DPI (`72..=300`, default `150`).
    pub dpi: u16,
    /// Default bar style when a mark uses default styling.
    pub style: RedactionStyle,
    /// Strip PDF document info, XMP metadata, outlines, annotations, and structure tree (`true` by default).
    pub strip_all_metadata: bool,
}

impl RedactionPdfOptions {
    /// Minimum permitted rasterization DPI (`72`).
    pub const MIN_DPI: u16 = 72;
    /// Maximum permitted rasterization DPI (`300`).
    pub const MAX_DPI: u16 = 300;
    /// Default rasterization DPI (`150`).
    pub const DEFAULT_DPI: u16 = 150;

    /// Validates that `dpi` lies within `72..=300`.
    pub fn validate(&self) -> Result<(), EngineError> {
        if !(Self::MIN_DPI..=Self::MAX_DPI).contains(&self.dpi) {
            return Err(EngineError::InvalidDimension(format!(
                "redaction PDF dpi {} must be in {}..={}",
                self.dpi,
                Self::MIN_DPI,
                Self::MAX_DPI
            )));
        }
        Ok(())
    }
}

impl Default for RedactionPdfOptions {
    fn default() -> Self {
        Self {
            dpi: Self::DEFAULT_DPI,
            style: RedactionStyle::Black,
            strip_all_metadata: true,
        }
    }
}

/// Category toggles selecting which identifying metadata/history classes to strip from a package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PrivacyScrubOptions {
    /// Clear Dublin Core and OPC core properties in `docProps/core.xml`.
    pub strip_core_properties: bool,
    /// Clear `Company`, `Manager`, `TotalTime`, and sanitize `Application` in `docProps/app.xml`.
    pub strip_app_properties: bool,
    /// Remove `docProps/custom.xml`, its relationship, and `[Content_Types].xml` override.
    pub strip_custom_properties: bool,
    /// Remove `word/comments*.xml`, relationships, and inline comment markers across all stories.
    pub strip_comments: bool,
    /// Accept all tracked revisions cleanly and remove `<w:trackRevisions/>`.
    pub accept_and_strip_revisions: bool,
    /// Strip all `w:rsid*` attributes and `<w:rsids>` across every XML part.
    pub strip_rsids: bool,
    /// Remove `word/printerSettings/*`, `<w:printerSettings>`, and `<w:saveThroughXslt>`.
    pub strip_printer_and_author_settings: bool,
    /// Losslessly strip EXIF/XMP/IPTC/tEXt/eXIf/tIME metadata from embedded JPEG/PNG images.
    pub strip_image_metadata: bool,
}

impl PrivacyScrubOptions {
    /// Returns [`PrivacyScrubOptions`] with every privacy scrub category enabled.
    #[must_use]
    pub const fn all() -> Self {
        Self {
            strip_core_properties: true,
            strip_app_properties: true,
            strip_custom_properties: true,
            strip_comments: true,
            accept_and_strip_revisions: true,
            strip_rsids: true,
            strip_printer_and_author_settings: true,
            strip_image_metadata: true,
        }
    }
}

/// Read-only privacy audit summary for an opened OOXML package.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PrivacyAuditReport {
    /// Whether any core metadata property is populated in `docProps/core.xml`.
    pub has_core_metadata: bool,
    /// Core `dc:creator` value, if populated.
    pub author: Option<String>,
    /// Core `cp:lastModifiedBy` value, if populated.
    pub last_saved_by: Option<String>,
    /// Extended `Company` value from `docProps/app.xml`, if populated.
    pub company: Option<String>,
    /// Number of custom document properties in `docProps/custom.xml`.
    pub custom_property_count: usize,
    /// Number of comments found across `word/comments*.xml` or orphan inline markers.
    pub comment_count: usize,
    /// Number of tracked revision elements or active `<w:trackRevisions/>` state.
    pub revision_count: usize,
    /// Number of `w:rsid*` attributes or `<w:rsid*>` elements across all XML parts.
    pub rsid_count: usize,
    /// Whether embedded printer settings or `<w:saveThroughXslt>` exist.
    pub has_printer_settings: bool,
    /// Number of embedded JPEG/PNG images carrying EXIF/IPTC/tEXt/eXIf/tIME metadata.
    pub images_with_metadata: usize,
    /// Number of person identity / presence records in `word/people.xml` or modern comment metadata.
    #[serde(default)]
    pub people_count: usize,
}

impl PrivacyAuditReport {
    /// Returns `true` if any privacy-sensitive metadata or revision history was detected.
    #[must_use]
    pub fn has_findings(&self) -> bool {
        self.has_core_metadata
            || self.author.is_some()
            || self.last_saved_by.is_some()
            || self.company.is_some()
            || self.custom_property_count > 0
            || self.comment_count > 0
            || self.revision_count > 0
            || self.rsid_count > 0
            || self.has_printer_settings
            || self.images_with_metadata > 0
            || self.people_count > 0
    }
}

/// Exact item counts removed or resolved by a privacy scrub transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct PrivacyScrubReport {
    /// Number of core property fields cleared in `docProps/core.xml`.
    pub cleared_core_fields: usize,
    /// Number of application property fields cleared/sanitized in `docProps/app.xml`.
    pub cleared_app_fields: usize,
    /// Number of custom properties removed from `docProps/custom.xml`.
    pub removed_custom_properties: usize,
    /// Number of comments removed from `word/comments*.xml` and story markers.
    pub removed_comments: usize,
    /// Number of tracked revisions accepted/resolved and tracking flags cleared.
    pub resolved_revisions: usize,
    /// Number of `w:rsid*` attributes and `<w:rsid*>` elements stripped.
    pub stripped_rsids: usize,
    /// Number of printer settings parts/elements and `<w:saveThroughXslt>` tags removed.
    pub removed_printer_settings: usize,
    /// Number of embedded JPEG/PNG images whose metadata was losslessly stripped.
    pub scrubbed_images: usize,
    /// Number of `word/people.xml` identities and modern comment author/provider fields scrubbed.
    #[serde(default)]
    pub removed_people: usize,
}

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

#[cfg(test)]
mod tests {
    use super::{GridConfig, RulerTabAlignment, UiThemePreference, VisualAidFlags};

    #[test]
    fn editor_mode_size_and_roundtrip_parsing() {
        use super::EditorMode;

        assert_eq!(std::mem::size_of::<EditorMode>(), 1);
        assert_eq!(EditorMode::default(), EditorMode::Editing);
        assert_eq!(EditorMode::Editing.as_str(), "editing");
        assert_eq!(EditorMode::Reviewing.as_str(), "reviewing");
        assert_eq!(EditorMode::Viewing.as_str(), "viewing");

        for (raw, expected) in [
            ("editing", Some(EditorMode::Editing)),
            ("Editing", Some(EditorMode::Editing)),
            ("reviewing", Some(EditorMode::Reviewing)),
            ("Reviewing", Some(EditorMode::Reviewing)),
            ("viewing", Some(EditorMode::Viewing)),
            ("Viewing", Some(EditorMode::Viewing)),
            ("", None),
            ("edit", None),
            ("readOnly", None),
        ] {
            assert_eq!(EditorMode::parse_str(raw), expected, "raw={raw}");
        }
    }

    #[test]
    fn m14_contract_types_validate_and_sanitize_cleanly() {
        assert_eq!(UiThemePreference::default(), UiThemePreference::System);
        assert_eq!(RulerTabAlignment::default(), RulerTabAlignment::Left);
        assert_eq!(
            VisualAidFlags::default(),
            VisualAidFlags {
                dark_canvas: false,
                show_gridlines: false,
                snap_to_grid: false,
                show_baseline_grid: false,
                show_boundaries: false,
            }
        );

        let valid = GridConfig::new(12.0, 24.0).expect("valid grid config");
        assert_eq!(valid.grid_spacing_pt, 12.0);
        assert_eq!(valid.baseline_step_pt, 24.0);
        assert!(GridConfig::new(f32::NAN, 14.0).is_err());
        assert!(GridConfig::new(18.0, f32::INFINITY).is_err());
        assert!(GridConfig::new(3.5, 14.0).is_err());
        assert!(GridConfig::new(18.0, 145.0).is_err());

        let sanitized = GridConfig {
            grid_spacing_pt: f32::NAN,
            baseline_step_pt: 200.0,
        }
        .sanitized();
        assert_eq!(
            sanitized.grid_spacing_pt,
            GridConfig::DEFAULT_GRID_SPACING_PT
        );
        assert_eq!(sanitized.baseline_step_pt, GridConfig::MAX_SPACING_PT);
    }

    #[test]
    fn m15_ui_scale_and_core_properties_validate_and_sanitize() {
        use super::{DocumentCoreProperties, MAX_CORE_PROP_BYTES, PaneDockSide, UiScale};

        assert_eq!(std::mem::size_of::<PaneDockSide>(), 1);
        assert_eq!(PaneDockSide::Left as u8, 0);
        assert_eq!(PaneDockSide::Right as u8, 1);

        assert_eq!(UiScale::default().factor(), 1.00);
        assert_eq!(
            UiScale::PRESETS,
            [0.75, 0.90, 1.00, 1.15, 1.25, 1.50, 1.75, 2.00]
        );
        for &preset in &UiScale::PRESETS {
            let scale = UiScale::new(preset).expect("preset must be valid");
            assert_eq!(scale.factor(), preset);
        }
        for bad in [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            0.5,
            0.74,
            2.01,
            3.0,
        ] {
            assert!(UiScale::new(bad).is_err(), "scale {bad} must fail");
        }
        assert_eq!(UiScale::from_unchecked(f32::NAN).sanitized().factor(), 1.00);
        assert_eq!(UiScale::from_unchecked(0.4).sanitized().factor(), 0.75);
        assert_eq!(UiScale::from_unchecked(3.0).sanitized().factor(), 2.00);

        assert_eq!(MAX_CORE_PROP_BYTES, 4096);
        let valid_props = DocumentCoreProperties {
            title: Some("Quarterly Report".to_owned()),
            subject: Some("Financials".to_owned()),
            creator: Some("Ada Lovelace".to_owned()),
            keywords: Some("q4, finance".to_owned()),
            description: Some("Summary".to_owned()),
            category: Some("Reports".to_owned()),
            last_modified_by: Some("Grace Hopper".to_owned()),
            created: Some("2026-11-25T16:00:00Z".to_owned()),
            modified: Some("2026-11-25T16:05:00Z".to_owned()),
        };
        assert!(valid_props.validate().is_ok());

        let too_long = DocumentCoreProperties {
            title: Some("x".repeat(MAX_CORE_PROP_BYTES + 1)),
            ..Default::default()
        };
        assert!(too_long.validate().is_err());

        let invalid_xml = DocumentCoreProperties {
            creator: Some("Bad\u{0000}User".to_owned()),
            ..Default::default()
        };
        assert!(invalid_xml.validate().is_err());

        let dirty = DocumentCoreProperties {
            title: Some(format!("A\u{0001}B{}", "é".repeat(3000))),
            subject: Some("OK\u{000B}Line".to_owned()),
            ..Default::default()
        };
        let cleaned = dirty.sanitized();
        assert!(cleaned.validate().is_ok());
        assert!(cleaned.title.as_ref().unwrap().len() <= MAX_CORE_PROP_BYTES);
        assert!(!cleaned.title.as_ref().unwrap().contains('\u{0001}'));
        assert_eq!(cleaned.subject.as_deref(), Some("OKLine"));
    }

    #[test]
    fn custom_properties_validate_and_sanitize() {
        assert_eq!(std::mem::size_of::<super::CustomPropertyType>(), 1);
        let custom_ok = vec![
            super::DocumentCustomProperty {
                name: "Project".to_owned(),
                prop_type: super::CustomPropertyType::Text,
                value: "Rocx".to_owned(),
            },
            super::DocumentCustomProperty {
                name: "Revision".to_owned(),
                prop_type: super::CustomPropertyType::Number,
                value: "42".to_owned(),
            },
            super::DocumentCustomProperty {
                name: "PublishDate".to_owned(),
                prop_type: super::CustomPropertyType::Date,
                value: "2026-04-12T00:00:00Z".to_owned(),
            },
            super::DocumentCustomProperty {
                name: "Reviewed".to_owned(),
                prop_type: super::CustomPropertyType::Boolean,
                value: "true".to_owned(),
            },
        ];
        assert!(super::validate_custom_properties_list(&custom_ok).is_ok());

        let dup_names = vec![
            super::DocumentCustomProperty {
                name: "Tag".to_owned(),
                prop_type: super::CustomPropertyType::Text,
                value: "a".to_owned(),
            },
            super::DocumentCustomProperty {
                name: "tag".to_owned(),
                prop_type: super::CustomPropertyType::Text,
                value: "b".to_owned(),
            },
        ];
        assert!(super::validate_custom_properties_list(&dup_names).is_err());

        for bad in [
            super::DocumentCustomProperty {
                name: "   ".to_owned(),
                prop_type: super::CustomPropertyType::Text,
                value: "x".to_owned(),
            },
            super::DocumentCustomProperty {
                name: "Count".to_owned(),
                prop_type: super::CustomPropertyType::Number,
                value: "NaN".to_owned(),
            },
            super::DocumentCustomProperty {
                name: "Flag".to_owned(),
                prop_type: super::CustomPropertyType::Boolean,
                value: "yes".to_owned(),
            },
            super::DocumentCustomProperty {
                name: "Stamp".to_owned(),
                prop_type: super::CustomPropertyType::Date,
                value: "not-a-date".to_owned(),
            },
        ] {
            assert!(bad.validate().is_err());
        }
    }

    fn assert_m16_enum_sizes_and_defaults() {
        use super::{
            DropCapMode, FindMatchMode, FindScope, MAX_VARIATION_AXES, OpenTypeLigatures,
            OpenTypeNumForm, OpenTypeNumSpacing, ParagraphComposerMode,
        };

        assert_eq!(std::mem::size_of::<DropCapMode>(), 1);
        assert_eq!(std::mem::size_of::<ParagraphComposerMode>(), 1);
        assert_eq!(std::mem::size_of::<OpenTypeLigatures>(), 1);
        assert_eq!(std::mem::size_of::<OpenTypeNumForm>(), 1);
        assert_eq!(std::mem::size_of::<OpenTypeNumSpacing>(), 1);
        assert_eq!(std::mem::size_of::<FindMatchMode>(), 1);
        assert_eq!(std::mem::size_of::<FindScope>(), 1);
        assert_eq!(DropCapMode::default(), DropCapMode::None);
        assert_eq!(
            ParagraphComposerMode::default(),
            ParagraphComposerMode::Greedy
        );
        assert_eq!(FindMatchMode::default(), FindMatchMode::Literal);
        assert_eq!(FindScope::default(), FindScope::ActiveStory);
        assert_eq!(MAX_VARIATION_AXES, 8);
    }

    fn assert_drop_cap_contract() {
        use super::{DropCapMode, DropCapSpec};

        let default_drop = DropCapSpec::default();
        assert_eq!(default_drop.mode, DropCapMode::None);
        assert_eq!(default_drop.lines, DropCapSpec::DEFAULT_LINES);
        assert!(default_drop.validate().is_ok());

        for lines in [DropCapSpec::MIN_LINES, DropCapSpec::MAX_LINES] {
            for distance_twips in [0, DropCapSpec::MAX_DISTANCE_TWIPS] {
                for char_count in [DropCapSpec::MIN_CHARS, DropCapSpec::MAX_CHARS] {
                    let spec = DropCapSpec {
                        mode: DropCapMode::Dropped,
                        lines,
                        distance_twips,
                        char_count,
                        font_family: Some("Georgia".to_owned()),
                    };
                    assert!(spec.validate().is_ok());
                }
            }
        }

        for bad in [
            DropCapSpec {
                lines: 0,
                ..Default::default()
            },
            DropCapSpec {
                lines: 11,
                ..Default::default()
            },
            DropCapSpec {
                distance_twips: -1,
                ..Default::default()
            },
            DropCapSpec {
                distance_twips: 1441,
                ..Default::default()
            },
            DropCapSpec {
                char_count: 0,
                ..Default::default()
            },
            DropCapSpec {
                char_count: 11,
                ..Default::default()
            },
            DropCapSpec {
                font_family: Some("Bad\u{0000}Font".to_owned()),
                ..Default::default()
            },
            DropCapSpec {
                font_family: Some("   ".to_owned()),
                ..Default::default()
            },
        ] {
            assert!(bad.validate().is_err(), "expected invalid spec: {bad:?}");
        }
    }

    fn assert_opentype_contract() {
        use super::{
            OpenTypeFeatureSettings, OpenTypeLigatures, OpenTypeNumForm, OpenTypeNumSpacing,
        };

        let lig_tokens = [
            ("none", OpenTypeLigatures::None),
            ("standard", OpenTypeLigatures::Standard),
            ("contextual", OpenTypeLigatures::Contextual),
            ("historical", OpenTypeLigatures::Historical),
            ("discretional", OpenTypeLigatures::Discretional),
            ("standardContextual", OpenTypeLigatures::StandardContextual),
            ("standardHistorical", OpenTypeLigatures::StandardHistorical),
            (
                "contextualHistorical",
                OpenTypeLigatures::ContextualHistorical,
            ),
            (
                "standardDiscretional",
                OpenTypeLigatures::StandardDiscretional,
            ),
            (
                "contextualDiscretional",
                OpenTypeLigatures::ContextualDiscretional,
            ),
            (
                "historicalDiscretional",
                OpenTypeLigatures::HistoricalDiscretional,
            ),
            (
                "standardContextualHistorical",
                OpenTypeLigatures::StandardContextualHistorical,
            ),
            (
                "standardContextualDiscretional",
                OpenTypeLigatures::StandardContextualDiscretional,
            ),
            (
                "standardHistoricalDiscretional",
                OpenTypeLigatures::StandardHistoricalDiscretional,
            ),
            (
                "contextualHistoricalDiscretional",
                OpenTypeLigatures::ContextualHistoricalDiscretional,
            ),
            ("all", OpenTypeLigatures::All),
        ];
        assert_eq!(lig_tokens.len(), 16);
        for (token, variant) in lig_tokens {
            assert_eq!(OpenTypeLigatures::from_w14_str(token), Some(variant));
            assert_eq!(variant.as_w14_str(), token);
        }
        assert_eq!(OpenTypeLigatures::from_w14_str("unknown"), None);

        assert_eq!(OpenTypeFeatureSettings::STYLISTIC_SETS_MASK, (1 << 20) - 1);
        assert!(OpenTypeFeatureSettings::default().is_default());

        let high_bits_only = OpenTypeFeatureSettings {
            stylistic_sets: 0xFFF0_0000,
            ..Default::default()
        };
        assert_eq!(high_bits_only.masked_stylistic_sets(), 0);
        assert!(high_bits_only.is_default());

        let with_ss = OpenTypeFeatureSettings {
            stylistic_sets: (1 << 0) | (1 << 19) | (1 << 20) | (1 << 31),
            ..Default::default()
        };
        assert_eq!(with_ss.masked_stylistic_sets(), (1 << 0) | (1 << 19));
        assert!(!with_ss.is_default());
        assert_eq!(with_ss.sanitized().stylistic_sets, (1 << 0) | (1 << 19));

        for (tok, form) in [
            ("default", OpenTypeNumForm::Default),
            ("lining", OpenTypeNumForm::Lining),
            ("oldStyle", OpenTypeNumForm::OldStyle),
        ] {
            assert_eq!(OpenTypeNumForm::from_w14_str(tok), Some(form));
            assert_eq!(form.as_w14_str(), tok);
        }
        assert_eq!(OpenTypeNumForm::from_w14_str("other"), None);

        for (tok, spacing) in [
            ("default", OpenTypeNumSpacing::Default),
            ("proportional", OpenTypeNumSpacing::Proportional),
            ("tabular", OpenTypeNumSpacing::Tabular),
        ] {
            assert_eq!(OpenTypeNumSpacing::from_w14_str(tok), Some(spacing));
            assert_eq!(spacing.as_w14_str(), tok);
        }
        assert_eq!(OpenTypeNumSpacing::from_w14_str("other"), None);

        let calt = OpenTypeFeatureSettings {
            contextual_alternates: Some(true),
            ..Default::default()
        };
        assert!(!calt.is_default());
    }

    fn assert_variation_contract() {
        use super::FontVariationCoord;

        let wght = FontVariationCoord::from_tag_str("wght", 650.0).expect("valid axis");
        assert_eq!(wght.tag, *b"wght");
        assert_eq!(wght.tag_str(), "wght");
        assert_eq!(wght.value, 650.0);
        assert_eq!(
            FontVariationCoord::new(*b"opsz", 14.0).expect("direct bytes"),
            FontVariationCoord {
                tag: *b"opsz",
                value: 14.0
            }
        );
        assert!(FontVariationCoord::new([0x7F, b'a', b'b', b'c'], 1.0).is_err());

        for bad_tag in ["wg", "wghts", "éght", "wg\0t", "    "] {
            assert!(
                FontVariationCoord::from_tag_str(bad_tag, 400.0).is_err(),
                "expected invalid tag: {bad_tag:?}"
            );
        }
        for bad_val in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(
                FontVariationCoord::from_tag_str("wght", bad_val).is_err(),
                "expected invalid value: {bad_val}"
            );
        }
    }

    #[test]
    fn m16_typography_drop_cap_variation_and_search_contracts_validate() {
        assert_m16_enum_sizes_and_defaults();
        assert_drop_cap_contract();
        assert_opentype_contract();
        assert_variation_contract();
    }

    fn assert_m17_line_numbering_contract() {
        use super::{LineNumberRestart, LineNumberingSpec};

        assert_eq!(std::mem::size_of::<LineNumberRestart>(), 1);
        assert_eq!(LineNumberRestart::default(), LineNumberRestart::NewPage);

        for (variant, token) in [
            (LineNumberRestart::NewPage, "newPage"),
            (LineNumberRestart::NewSection, "newSection"),
            (LineNumberRestart::Continuous, "continuous"),
        ] {
            assert_eq!(variant.as_wml_str(), token);
            assert_eq!(LineNumberRestart::from_wml_str(token), Some(variant));
        }
        assert_eq!(LineNumberRestart::from_wml_str("unknown"), None);

        let default_ln = LineNumberingSpec::default();
        assert_eq!(default_ln.count_by, 1);
        assert_eq!(default_ln.start, 1);
        assert_eq!(default_ln.distance_twips, None);
        assert_eq!(default_ln.restart, LineNumberRestart::NewPage);
        assert!(default_ln.validate().is_ok());

        for count_by in [
            LineNumberingSpec::MIN_COUNT_BY,
            LineNumberingSpec::MAX_COUNT_BY,
        ] {
            for start in [LineNumberingSpec::MIN_START, LineNumberingSpec::MAX_START] {
                for distance_twips in [None, Some(0), Some(LineNumberingSpec::MAX_DISTANCE_TWIPS)] {
                    let spec = LineNumberingSpec {
                        count_by,
                        start,
                        distance_twips,
                        restart: LineNumberRestart::Continuous,
                    };
                    assert!(spec.validate().is_ok(), "expected valid spec: {spec:?}");
                }
            }
        }

        for bad in [
            LineNumberingSpec {
                count_by: 0,
                ..Default::default()
            },
            LineNumberingSpec {
                count_by: 101,
                ..Default::default()
            },
            LineNumberingSpec {
                start: 0,
                ..Default::default()
            },
            LineNumberingSpec {
                start: 32_768,
                ..Default::default()
            },
            LineNumberingSpec {
                distance_twips: Some(-1),
                ..Default::default()
            },
            LineNumberingSpec {
                distance_twips: Some(14_401),
                ..Default::default()
            },
        ] {
            assert!(bad.validate().is_err(), "expected invalid spec: {bad:?}");
        }
    }

    fn assert_m17_citation_and_table_contracts() {
        use super::{CitationStyle, TableSortDirection, TableSortType, TextTableSeparator};

        assert_eq!(std::mem::size_of::<CitationStyle>(), 1);
        assert_eq!(std::mem::size_of::<TableSortType>(), 1);
        assert_eq!(std::mem::size_of::<TableSortDirection>(), 1);

        assert_eq!(CitationStyle::default(), CitationStyle::Apa);
        assert_eq!(TableSortType::default(), TableSortType::Text);
        assert_eq!(TableSortDirection::default(), TableSortDirection::Ascending);
        assert_eq!(TextTableSeparator::default(), TextTableSeparator::Tab);

        for style in [
            CitationStyle::Apa,
            CitationStyle::Mla,
            CitationStyle::Chicago,
            CitationStyle::Ieee,
            CitationStyle::Harvard,
            CitationStyle::Iso690,
        ] {
            let id = style.as_id_str();
            assert_eq!(CitationStyle::from_id_str(id), Some(style));
            assert!(!style.display_name().trim().is_empty());
        }
        assert_eq!(CitationStyle::from_id_str("unknown"), None);

        for ok_sep in [
            TextTableSeparator::Tab,
            TextTableSeparator::Comma,
            TextTableSeparator::Paragraph,
            TextTableSeparator::Other(';'),
            TextTableSeparator::Other('|'),
        ] {
            assert!(ok_sep.validate().is_ok(), "expected valid sep: {ok_sep:?}");
        }
        for bad_sep in [
            TextTableSeparator::Other('\n'),
            TextTableSeparator::Other('\0'),
            TextTableSeparator::Other('\x1f'),
        ] {
            assert!(
                bad_sep.validate().is_err(),
                "expected invalid sep: {bad_sep:?}"
            );
        }
    }

    #[test]
    fn m17_publishing_table_and_citation_contracts_validate() {
        assert_m17_line_numbering_contract();
        assert_m17_citation_and_table_contracts();
    }

    fn assert_m18_color_mode_and_compression() {
        use super::{ImageColorMode, ImageCompressionFormat, ImageCompressionPreset};

        assert_eq!(std::mem::size_of::<ImageColorMode>(), 1);
        assert_eq!(std::mem::size_of::<ImageCompressionPreset>(), 1);
        assert_eq!(std::mem::size_of::<ImageCompressionFormat>(), 1);

        for (idx, mode, token) in [
            (0u8, ImageColorMode::Normal, "normal"),
            (1, ImageColorMode::Grayscale, "grayscale"),
            (2, ImageColorMode::BlackWhite, "blackWhite"),
            (3, ImageColorMode::Washout, "washout"),
            (4, ImageColorMode::Sepia, "sepia"),
            (5, ImageColorMode::Invert, "invert"),
        ] {
            assert_eq!(mode as u8, idx);
            assert_eq!(mode.as_id_str(), token);
            assert_eq!(ImageColorMode::from_id_str(token), Some(mode));
        }
        for (alias, expected) in [
            ("black_white", ImageColorMode::BlackWhite),
            ("black-white", ImageColorMode::BlackWhite),
            ("  BLACK_WHITE  ", ImageColorMode::BlackWhite),
            ("  GrayScale ", ImageColorMode::Grayscale),
            ("WASHOUT", ImageColorMode::Washout),
            ("Sepia", ImageColorMode::Sepia),
            (" invert\t", ImageColorMode::Invert),
            ("NORMAL", ImageColorMode::Normal),
        ] {
            assert_eq!(ImageColorMode::from_id_str(alias), Some(expected));
        }
        assert_eq!(ImageColorMode::from_id_str("unknown"), None);

        for (idx, preset, expected_ppi) in [
            (0u8, ImageCompressionPreset::Print220, Some(220)),
            (1, ImageCompressionPreset::Web150, Some(150)),
            (2, ImageCompressionPreset::Email96, Some(96)),
            (3, ImageCompressionPreset::Custom, None),
        ] {
            assert_eq!(preset as u8, idx);
            assert_eq!(preset.target_ppi(), expected_ppi);
        }
        assert_eq!(ImageCompressionFormat::Auto as u8, 0);
        assert_eq!(ImageCompressionFormat::Jpeg as u8, 1);
        assert_eq!(ImageCompressionFormat::Png as u8, 2);
        assert_eq!(ImageCompressionFormat::Jxl as u8, 3);
        assert_eq!(std::mem::size_of::<ImageCompressionFormat>(), 1);
    }

    fn assert_m18_image_effects() {
        use super::{ArtisticImageEffect, ImageColorMode, ImageEffectsSpec};

        let identity = ImageEffectsSpec::default();
        assert!(identity.is_identity());
        assert!(identity.validate().is_ok());

        let valid_bounds = ImageEffectsSpec {
            color_mode: ImageColorMode::Sepia,
            brightness: -100,
            contrast: 100,
            saturation: -100,
            gamma: 0.10,
            red_offset: 100,
            green_offset: -100,
            blue_offset: 50,
            bilevel_threshold: 200,
            ..Default::default()
        };
        assert!(!valid_bounds.is_identity());
        assert!(valid_bounds.validate().is_ok());

        let drawingml_fx = ImageEffectsSpec {
            duotone: Some([[10, 20, 30, 255], [240, 220, 200, 255]]),
            color_change_from: Some([255, 0, 0, 255]),
            color_change_to: Some([0, 0, 0, 0]),
            color_replace: Some([0, 128, 255, 255]),
            hue_shift_deg: 180,
            lum_shift: -25,
            tint_hue_deg: 210,
            tint_amount: 45,
            blur_radius_px: 8.5,
            artistic_effect: ArtisticImageEffect::PencilSketch,
            artistic_param: 50,
            artistic_param2: 0,
            ..Default::default()
        };
        assert!(!drawingml_fx.is_identity());
        assert!(drawingml_fx.validate().is_ok());
        assert_eq!(
            ArtisticImageEffect::from_a14_local_name("artisticPencilSketch"),
            Some(ArtisticImageEffect::PencilSketch)
        );
        assert_eq!(ArtisticImageEffect::from_a14_local_name("unknown"), None);

        let max_gamma = ImageEffectsSpec {
            gamma: 10.0,
            ..Default::default()
        };
        assert!(!max_gamma.is_identity());
        assert!(max_gamma.validate().is_ok());

        for bad in [
            ImageEffectsSpec {
                brightness: -101,
                ..Default::default()
            },
            ImageEffectsSpec {
                contrast: 101,
                ..Default::default()
            },
            ImageEffectsSpec {
                saturation: 101,
                ..Default::default()
            },
            ImageEffectsSpec {
                red_offset: -101,
                ..Default::default()
            },
            ImageEffectsSpec {
                green_offset: 101,
                ..Default::default()
            },
            ImageEffectsSpec {
                blue_offset: -101,
                ..Default::default()
            },
            ImageEffectsSpec {
                gamma: 0.05,
                ..Default::default()
            },
            ImageEffectsSpec {
                gamma: 10.5,
                ..Default::default()
            },
            ImageEffectsSpec {
                gamma: f32::NAN,
                ..Default::default()
            },
            ImageEffectsSpec {
                gamma: f32::INFINITY,
                ..Default::default()
            },
            ImageEffectsSpec {
                hue_shift_deg: 361,
                ..Default::default()
            },
            ImageEffectsSpec {
                lum_shift: 101,
                ..Default::default()
            },
            ImageEffectsSpec {
                tint_hue_deg: -1,
                ..Default::default()
            },
            ImageEffectsSpec {
                tint_amount: -101,
                ..Default::default()
            },
            ImageEffectsSpec {
                blur_radius_px: 65.0,
                ..Default::default()
            },
            ImageEffectsSpec {
                blur_radius_px: f32::NAN,
                ..Default::default()
            },
            ImageEffectsSpec {
                color_change_from: Some([1, 2, 3, 255]),
                ..Default::default()
            },
            ImageEffectsSpec {
                artistic_param: 20_000,
                ..Default::default()
            },
        ] {
            assert!(bad.validate().is_err(), "expected invalid spec: {bad:?}");
        }
    }

    fn assert_m18_shape_contracts() {
        use super::{ShapePresetKind, ShapeStrokeDash};

        assert_eq!(std::mem::size_of::<ShapePresetKind>(), 1);
        assert_eq!(std::mem::size_of::<ShapeStrokeDash>(), 1);

        let shape_tokens = [
            (ShapePresetKind::Rect, "rect"),
            (ShapePresetKind::RoundRect, "roundRect"),
            (ShapePresetKind::Ellipse, "ellipse"),
            (ShapePresetKind::Triangle, "triangle"),
            (ShapePresetKind::RtTriangle, "rtTriangle"),
            (ShapePresetKind::Diamond, "diamond"),
            (ShapePresetKind::Parallelogram, "parallelogram"),
            (ShapePresetKind::Trapezoid, "trapezoid"),
            (ShapePresetKind::Pentagon, "pentagon"),
            (ShapePresetKind::Hexagon, "hexagon"),
            (ShapePresetKind::Octagon, "octagon"),
            (ShapePresetKind::Plus, "plus"),
            (ShapePresetKind::Heart, "heart"),
            (ShapePresetKind::Line, "line"),
            (ShapePresetKind::RightArrow, "rightArrow"),
            (ShapePresetKind::LeftArrow, "leftArrow"),
            (ShapePresetKind::UpArrow, "upArrow"),
            (ShapePresetKind::DownArrow, "downArrow"),
            (ShapePresetKind::LeftRightArrow, "leftRightArrow"),
            (ShapePresetKind::UpDownArrow, "upDownArrow"),
            (ShapePresetKind::Chevron, "chevron"),
            (ShapePresetKind::Star5, "star5"),
            (ShapePresetKind::WedgeRectCallout, "wedgeRectCallout"),
            (ShapePresetKind::CloudCallout, "cloudCallout"),
            (ShapePresetKind::Snip1Rect, "snip1Rect"),
            (
                ShapePresetKind::WedgeRoundRectCallout,
                "wedgeRoundRectCallout",
            ),
        ];
        assert_eq!(shape_tokens.len(), 26);
        assert_eq!(ShapePresetKind::ALL.len(), 187);
        for (variant, token) in shape_tokens {
            assert_eq!(variant.as_prst_str(), token);
            assert_eq!(ShapePresetKind::from_prst_str(token), Some(variant));
        }
        for (idx, &variant) in ShapePresetKind::ALL.iter().enumerate() {
            assert_eq!(variant as usize, idx);
            let token = variant.as_prst_str();
            assert_eq!(ShapePresetKind::from_prst_str(token), Some(variant));
        }
        assert_eq!(ShapePresetKind::from_prst_str("unknown"), None);

        for (idx, dash, token) in [
            (0u8, ShapeStrokeDash::Solid, "solid"),
            (1, ShapeStrokeDash::Dash, "dash"),
            (2, ShapeStrokeDash::Dot, "dot"),
            (3, ShapeStrokeDash::DashDot, "dashDot"),
        ] {
            assert_eq!(dash as u8, idx);
            assert_eq!(dash.as_prst_str(), token);
            assert_eq!(ShapeStrokeDash::from_prst_str(token), Some(dash));
        }
        assert_eq!(ShapeStrokeDash::from_prst_str("unknown"), None);
    }

    fn assert_m18_smartart_contracts() {
        use super::{SmartArtColorPalette, SmartArtLayoutKind};

        assert_eq!(std::mem::size_of::<SmartArtLayoutKind>(), 1);
        assert_eq!(std::mem::size_of::<SmartArtColorPalette>(), 1);

        for (idx, layout, token) in [
            (0u8, SmartArtLayoutKind::BasicBlockList, "basicBlockList"),
            (1, SmartArtLayoutKind::BasicProcess, "basicProcess"),
            (2, SmartArtLayoutKind::BasicCycle, "basicCycle"),
            (3, SmartArtLayoutKind::Hierarchy, "hierarchy"),
            (4, SmartArtLayoutKind::BasicMatrix, "basicMatrix"),
            (5, SmartArtLayoutKind::BasicPyramid, "basicPyramid"),
            (6, SmartArtLayoutKind::RadialVenn, "radialVenn"),
            (7, SmartArtLayoutKind::OrgChart, "orgChart"),
            (8, SmartArtLayoutKind::ChevronProcess, "chevronProcess"),
            (9, SmartArtLayoutKind::PictureAccentList, "pictureAccentList"),
            (10, SmartArtLayoutKind::VerticalTimeline, "verticalTimeline"),
        ] {
            assert_eq!(layout as u8, idx);
            assert_eq!(layout.as_id_str(), token);
            assert_eq!(SmartArtLayoutKind::from_id_str(token), Some(layout));
        }
        for (alias, expected) in [
            (" basic_block_list ", SmartArtLayoutKind::BasicBlockList),
            ("BASIC_PROCESS", SmartArtLayoutKind::BasicProcess),
            ("basic_cycle", SmartArtLayoutKind::BasicCycle),
            (" HIERARCHY ", SmartArtLayoutKind::Hierarchy),
            ("basic_matrix", SmartArtLayoutKind::BasicMatrix),
            ("BASIC_PYRAMID", SmartArtLayoutKind::BasicPyramid),
            ("venn", SmartArtLayoutKind::RadialVenn),
            ("basicVenn", SmartArtLayoutKind::RadialVenn),
            ("radial", SmartArtLayoutKind::RadialVenn),
            ("orgchart", SmartArtLayoutKind::OrgChart),
            ("org_chart", SmartArtLayoutKind::OrgChart),
            ("chevron", SmartArtLayoutKind::ChevronProcess),
            ("chevronAccentProcess", SmartArtLayoutKind::ChevronProcess),
            ("picture_accent_list", SmartArtLayoutKind::PictureAccentList),
            ("accentProcess", SmartArtLayoutKind::PictureAccentList),
            ("timeline", SmartArtLayoutKind::VerticalTimeline),
            ("vertical_timeline", SmartArtLayoutKind::VerticalTimeline),
        ] {
            assert_eq!(SmartArtLayoutKind::from_id_str(alias), Some(expected));
        }
        assert_eq!(SmartArtLayoutKind::from_id_str("unknown"), None);

        for (idx, palette, token) in [
            (0u8, SmartArtColorPalette::Accent1, "accent1"),
            (1, SmartArtColorPalette::Colorful, "colorful"),
            (2, SmartArtColorPalette::Accent2, "accent2"),
            (3, SmartArtColorPalette::Accent3, "accent3"),
            (4, SmartArtColorPalette::Monochrome, "monochrome"),
            (5, SmartArtColorPalette::HighContrast, "highContrast"),
        ] {
            assert_eq!(palette as u8, idx);
            assert_eq!(palette.as_id_str(), token);
            assert_eq!(SmartArtColorPalette::from_id_str(token), Some(palette));
        }
        for (alias, expected) in [
            (" ACCENT1 ", SmartArtColorPalette::Accent1),
            ("Colorful", SmartArtColorPalette::Colorful),
            ("high_contrast", SmartArtColorPalette::HighContrast),
            ("  HIGH_CONTRAST ", SmartArtColorPalette::HighContrast),
        ] {
            assert_eq!(SmartArtColorPalette::from_id_str(alias), Some(expected));
        }
        assert_eq!(SmartArtColorPalette::from_id_str("unknown"), None);
    }

    fn assert_m18_barcode_and_form_contracts() {
        use super::{BarcodeSymbology, FormValidationRule, QrErrorCorrection};

        assert_eq!(std::mem::size_of::<BarcodeSymbology>(), 1);
        assert_eq!(std::mem::size_of::<QrErrorCorrection>(), 1);

        assert_eq!(BarcodeSymbology::QrCode as u8, 0);
        assert_eq!(BarcodeSymbology::Code128 as u8, 1);
        assert_eq!(BarcodeSymbology::Ean13 as u8, 2);
        assert_eq!(BarcodeSymbology::Code39 as u8, 3);

        assert_eq!(QrErrorCorrection::L as u8, 0);
        assert_eq!(QrErrorCorrection::M as u8, 1);
        assert_eq!(QrErrorCorrection::Q as u8, 2);
        assert_eq!(QrErrorCorrection::H as u8, 3);

        for ok_rule in [
            FormValidationRule::None,
            FormValidationRule::Email,
            FormValidationRule::Phone,
            FormValidationRule::ZipCode,
            FormValidationRule::NumberRange {
                min: Some(0.0),
                max: Some(100.0),
            },
            FormValidationRule::NumberRange {
                min: Some(5.0),
                max: Some(5.0),
            },
            FormValidationRule::NumberRange {
                min: None,
                max: Some(10.0),
            },
            FormValidationRule::Regex {
                pattern: "^[A-Z]{3}-[0-9]{4}$".to_owned(),
                message: Some("Format AAA-1234".to_owned()),
            },
            FormValidationRule::Regex {
                pattern: "a".repeat(256),
                message: None,
            },
        ] {
            assert!(
                ok_rule.validate().is_ok(),
                "expected valid rule: {ok_rule:?}"
            );
        }

        for bad_rule in [
            FormValidationRule::NumberRange {
                min: Some(10.0),
                max: Some(5.0),
            },
            FormValidationRule::NumberRange {
                min: Some(f64::NAN),
                max: Some(10.0),
            },
            FormValidationRule::NumberRange {
                min: Some(0.0),
                max: Some(f64::INFINITY),
            },
            FormValidationRule::NumberRange {
                min: Some(f64::NEG_INFINITY),
                max: None,
            },
            FormValidationRule::Regex {
                pattern: "a".repeat(257),
                message: None,
            },
            FormValidationRule::Regex {
                pattern: String::new(),
                message: None,
            },
            FormValidationRule::Regex {
                pattern: "abc\0def".to_owned(),
                message: None,
            },
            FormValidationRule::Regex {
                pattern: "^[a-z]+$".to_owned(),
                message: Some("bad\x0Bmsg".to_owned()),
            },
        ] {
            assert!(
                bad_rule.validate().is_err(),
                "expected invalid rule: {bad_rule:?}"
            );
        }
    }

    #[test]
    fn m18_graphics_shapes_smartart_barcode_and_form_contracts_validate() {
        assert_m18_color_mode_and_compression();
        assert_m18_image_effects();
        assert_m18_shape_contracts();
        assert_m18_smartart_contracts();
        assert_m18_barcode_and_form_contracts();
    }

    fn assert_m19_word_spacing_and_across_page() {
        use super::{HyphenationAcrossPageRule, WordSpacingControl};

        assert_eq!(std::mem::size_of::<HyphenationAcrossPageRule>(), 1);
        assert_eq!(HyphenationAcrossPageRule::Allow as u8, 0);
        assert_eq!(HyphenationAcrossPageRule::MoveWord as u8, 1);
        assert_eq!(HyphenationAcrossPageRule::MoveLine as u8, 2);

        for (rule, id) in [
            (HyphenationAcrossPageRule::Allow, "allow"),
            (HyphenationAcrossPageRule::MoveWord, "moveWord"),
            (HyphenationAcrossPageRule::MoveLine, "moveLine"),
        ] {
            assert_eq!(rule.as_id_str(), id);
            assert_eq!(HyphenationAcrossPageRule::from_id_str(id), Some(rule));
        }
        assert_eq!(
            HyphenationAcrossPageRule::from_id_str("move_word"),
            Some(HyphenationAcrossPageRule::MoveWord)
        );
        assert_eq!(
            HyphenationAcrossPageRule::from_id_str("MOVE_LINE"),
            Some(HyphenationAcrossPageRule::MoveLine)
        );
        assert_eq!(HyphenationAcrossPageRule::from_id_str("unknown"), None);

        let default_ws = WordSpacingControl::default();
        assert!(!default_ws.enabled);
        assert_eq!(default_ws.min_pct, 80);
        assert_eq!(default_ws.desired_pct, 100);
        assert_eq!(default_ws.max_pct, 133);
        assert!(default_ws.validate().is_ok());

        for bad_ws in [
            WordSpacingControl {
                enabled: true,
                min_pct: 49,
                desired_pct: 100,
                max_pct: 133,
            },
            WordSpacingControl {
                enabled: true,
                min_pct: 101,
                desired_pct: 110,
                max_pct: 133,
            },
            WordSpacingControl {
                enabled: true,
                min_pct: 90,
                desired_pct: 85,
                max_pct: 133,
            },
            WordSpacingControl {
                enabled: true,
                min_pct: 80,
                desired_pct: 140,
                max_pct: 133,
            },
            WordSpacingControl {
                enabled: true,
                min_pct: 80,
                desired_pct: 201,
                max_pct: 250,
            },
            WordSpacingControl {
                enabled: true,
                min_pct: 80,
                desired_pct: 90,
                max_pct: 99,
            },
            WordSpacingControl {
                enabled: true,
                min_pct: 80,
                desired_pct: 100,
                max_pct: 501,
            },
        ] {
            assert!(
                bad_ws.validate().is_err(),
                "expected invalid word spacing: {bad_ws:?}"
            );
        }
    }

    fn assert_m19_hyphenation_settings() {
        use super::{HyphenationAcrossPageRule, HyphenationSettings, WordSpacingControl};

        let default_hyph = HyphenationSettings::default();
        assert!(!default_hyph.auto_hyphenation);
        assert!(default_hyph.hyphenate_caps);
        assert_eq!(default_hyph.hyphenation_zone_twips, 360);
        assert_eq!(default_hyph.consecutive_hyphen_limit, 0);
        assert_eq!(default_hyph.min_word_length, 5);
        assert_eq!(default_hyph.min_leading_chars, 2);
        assert_eq!(default_hyph.min_trailing_chars, 2);
        assert_eq!(
            default_hyph.across_page_rule,
            HyphenationAcrossPageRule::Allow
        );
        assert!(default_hyph.is_default());
        assert!(default_hyph.validate().is_ok());

        let custom_hyph = HyphenationSettings {
            auto_hyphenation: true,
            ..default_hyph
        };
        assert!(!custom_hyph.is_default());
        assert!(custom_hyph.validate().is_ok());

        for bad_hyph in [
            HyphenationSettings {
                hyphenation_zone_twips: 14_401,
                ..default_hyph
            },
            HyphenationSettings {
                consecutive_hyphen_limit: 51,
                ..default_hyph
            },
            HyphenationSettings {
                min_word_length: 1,
                ..default_hyph
            },
            HyphenationSettings {
                min_word_length: 33,
                ..default_hyph
            },
            HyphenationSettings {
                min_leading_chars: 0,
                ..default_hyph
            },
            HyphenationSettings {
                min_trailing_chars: 0,
                ..default_hyph
            },
            HyphenationSettings {
                min_word_length: 5,
                min_leading_chars: 3,
                min_trailing_chars: 3,
                ..default_hyph
            },
            HyphenationSettings {
                word_spacing: WordSpacingControl {
                    enabled: true,
                    min_pct: 95,
                    desired_pct: 90,
                    max_pct: 120,
                },
                ..default_hyph
            },
        ] {
            assert!(
                bad_hyph.validate().is_err(),
                "expected invalid hyphenation settings: {bad_hyph:?}"
            );
        }
    }

    fn assert_m19_languagetool_and_rules() {
        use std::collections::BTreeSet;

        use super::{LanguageToolConfig, ProofRuleConfig};

        let rule_cfg = ProofRuleConfig::default();
        assert!(rule_cfg.check_spelling);
        assert!(rule_cfg.check_grammar);
        assert!(rule_cfg.check_style);
        assert_eq!(rule_cfg.disabled_rules, BTreeSet::new());

        let lt_default = LanguageToolConfig::default();
        assert!(!lt_default.enabled);
        assert_eq!(lt_default.endpoint, "http://127.0.0.1:8081/v2/check");
        assert!(!lt_default.allow_remote);
        assert_eq!(lt_default.timeout_ms, 3_000);
        assert!(lt_default.validate().is_ok());
        assert!(
            LanguageToolConfig {
                endpoint: "http://[::1]:8081/v2/check".to_owned(),
                ..lt_default.clone()
            }
            .validate()
            .is_ok()
        );

        for bad_lt in [
            LanguageToolConfig {
                endpoint: "https://127.0.0.1:8081/v2/check".to_owned(),
                ..lt_default.clone()
            },
            LanguageToolConfig {
                endpoint: "file:///etc/passwd".to_owned(),
                ..lt_default.clone()
            },
            LanguageToolConfig {
                endpoint: "http://".to_owned(),
                ..lt_default.clone()
            },
            LanguageToolConfig {
                endpoint: "http:///v2/check".to_owned(),
                ..lt_default.clone()
            },
            LanguageToolConfig {
                endpoint: "http://:8081/v2/check".to_owned(),
                ..lt_default.clone()
            },
            LanguageToolConfig {
                endpoint: "http://@127.0.0.1:8081/v2/check".to_owned(),
                ..lt_default.clone()
            },
            LanguageToolConfig {
                endpoint: "http://\\127.0.0.1:8081/v2/check".to_owned(),
                ..lt_default.clone()
            },
            LanguageToolConfig {
                endpoint: "http://?a=1".to_owned(),
                ..lt_default.clone()
            },
            LanguageToolConfig {
                endpoint: "http://#frag".to_owned(),
                ..lt_default.clone()
            },
            LanguageToolConfig {
                endpoint: "http://127.0.0.1:8081/v2/check\r\nX: 1".to_owned(),
                ..lt_default.clone()
            },
            LanguageToolConfig {
                endpoint: "http://127.0.0.1:8081/v2 check".to_owned(),
                ..lt_default.clone()
            },
            LanguageToolConfig {
                endpoint: format!("http://127.0.0.1/{}", "a".repeat(512)),
                ..lt_default.clone()
            },
            LanguageToolConfig {
                timeout_ms: 99,
                ..lt_default.clone()
            },
            LanguageToolConfig {
                timeout_ms: 30_001,
                ..lt_default
            },
        ] {
            assert!(
                bad_lt.validate().is_err(),
                "expected invalid LanguageToolConfig: {bad_lt:?}"
            );
        }
    }

    fn assert_m19_compliance_contracts() {
        use super::{
            ComplianceConfig, ComplianceDomain, CompliancePackInfo, ComplianceRuleSummary,
            DictionaryPackSource, MAX_DISABLED_COMPLIANCE_RULES,
        };
        assert_eq!(MAX_DISABLED_COMPLIANCE_RULES, 512);
        assert_eq!(ComplianceDomain::ALL.len(), 3);
        assert_eq!(ComplianceDomain::Writing.as_str(), "writing");
        assert_eq!(ComplianceDomain::Orthography.as_str(), "orthography");
        assert_eq!(ComplianceDomain::Typography.as_str(), "typography");

        let mut comp_cfg = ComplianceConfig::default();
        assert!(comp_cfg.enabled);
        assert!(comp_cfg.is_domain_enabled(ComplianceDomain::Writing));
        assert!(comp_cfg.is_domain_enabled(ComplianceDomain::Orthography));
        assert!(comp_cfg.is_domain_enabled(ComplianceDomain::Typography));
        comp_cfg.check_writing = false;
        assert!(!comp_cfg.is_domain_enabled(ComplianceDomain::Writing));
        comp_cfg.enabled = false;
        assert!(!comp_cfg.is_domain_enabled(ComplianceDomain::Typography));
        let comp_round: ComplianceConfig =
            serde_json::from_str(&serde_json::to_string(&comp_cfg).expect("serialize compliance"))
                .expect("deserialize compliance");
        assert_eq!(comp_round, comp_cfg);

        let pack_info = CompliancePackInfo {
            language: "en-US".to_owned(),
            source: DictionaryPackSource::Bundled,
            version: "1.0.0".to_owned(),
            rule_count: 10,
            writing_count: 3,
            orthography_count: 3,
            typography_count: 4,
            sources: vec!["CMOS".to_owned()],
        };
        let pack_round: CompliancePackInfo =
            serde_json::from_str(&serde_json::to_string(&pack_info).expect("serialize pack"))
                .expect("deserialize pack");
        assert_eq!(pack_round, pack_info);

        let rule_summary = ComplianceRuleSummary {
            id: "compliance.en-US.typography.smart_quotes".to_owned(),
            domain: ComplianceDomain::Typography,
            language: "en-US".to_owned(),
            title: "Typographic Quotes".to_owned(),
            description: "Use curly quotation marks.".to_owned(),
            source_ref: "CMOS 6.115".to_owned(),
            enabled: true,
            auto_fix_safe: true,
        };
        let rule_round: ComplianceRuleSummary =
            serde_json::from_str(&serde_json::to_string(&rule_summary).expect("serialize rule"))
                .expect("deserialize rule");
        assert_eq!(rule_round, rule_summary);
    }

    fn assert_m19_dictionary_and_thesaurus() {
        use super::{DictionaryPackInfo, DictionaryPackSource, ThesaurusEntry, ThesaurusSense};

        assert_eq!(std::mem::size_of::<DictionaryPackSource>(), 1);
        assert_eq!(DictionaryPackSource::Bundled as u8, 0);
        assert_eq!(DictionaryPackSource::User as u8, 1);

        let pack = DictionaryPackInfo {
            language: "en-US".to_owned(),
            source: DictionaryPackSource::Bundled,
            word_count: 1024,
            has_hyphenation: true,
            has_thesaurus: true,
        };
        assert_eq!(pack.source, DictionaryPackSource::Bundled);
        let thes = ThesaurusEntry {
            headword: "fast".to_owned(),
            language: "en-US".to_owned(),
            senses: vec![ThesaurusSense {
                part_of_speech: "adj".to_owned(),
                meaning: "moving rapidly".to_owned(),
                synonyms: vec!["quick".to_owned(), "rapid".to_owned()],
                antonyms: vec!["slow".to_owned()],
            }],
        };
        assert_eq!(thes.senses.len(), 1);
    }

    #[test]
    fn m19_proofing_hyphenation_and_languagetool_contracts_validate() {
        assert_m19_word_spacing_and_across_page();
        assert_m19_hyphenation_settings();
        assert_m19_languagetool_and_rules();
        assert_m19_compliance_contracts();
        assert_m19_dictionary_and_thesaurus();
    }

    fn assert_m20_policy_and_redaction_enums() {
        use super::{MergeConflictPolicy, RedactionStyle};

        assert!(std::mem::size_of::<MergeConflictPolicy>() <= 1);
        assert!(std::mem::size_of::<RedactionStyle>() <= 1);

        assert_eq!(
            MergeConflictPolicy::default(),
            MergeConflictPolicy::KeepBothAsTracked
        );
        for (policy, token) in [
            (MergeConflictPolicy::KeepBothAsTracked, "keepBothAsTracked"),
            (MergeConflictPolicy::PreferOurs, "preferOurs"),
            (MergeConflictPolicy::PreferTheirs, "preferTheirs"),
        ] {
            assert_eq!(policy.as_id_str(), token);
            assert_eq!(MergeConflictPolicy::from_id_str(token), Some(policy));
        }
        assert_eq!(
            MergeConflictPolicy::from_id_str("PREFER_OURS"),
            Some(MergeConflictPolicy::PreferOurs)
        );
        assert_eq!(MergeConflictPolicy::from_id_str("unknown"), None);

        assert_eq!(RedactionStyle::default(), RedactionStyle::Black);
        for (style, token) in [
            (RedactionStyle::Black, "black"),
            (RedactionStyle::White, "white"),
        ] {
            assert_eq!(style.as_id_str(), token);
            assert_eq!(RedactionStyle::from_id_str(token), Some(style));
        }
        assert_eq!(RedactionStyle::from_id_str("RED"), None);
    }

    fn assert_m20_print_enums() {
        use super::{DuplexMode, PrintColorMode, PrintCommentsMode};

        assert!(std::mem::size_of::<DuplexMode>() <= 1);
        assert!(std::mem::size_of::<PrintColorMode>() <= 1);
        assert!(std::mem::size_of::<PrintCommentsMode>() <= 1);

        for (duplex, token) in [
            (DuplexMode::Simplex, "simplex"),
            (DuplexMode::LongEdge, "longEdge"),
            (DuplexMode::ShortEdge, "shortEdge"),
        ] {
            assert_eq!(duplex.as_id_str(), token);
            assert_eq!(DuplexMode::from_id_str(token), Some(duplex));
        }
        assert_eq!(DuplexMode::from_id_str("unknown"), None);

        for (color, token) in [
            (PrintColorMode::Color, "color"),
            (PrintColorMode::Grayscale, "grayscale"),
            (PrintColorMode::BlackTextOnly, "blackTextOnly"),
        ] {
            assert_eq!(color.as_id_str(), token);
            assert_eq!(PrintColorMode::from_id_str(token), Some(color));
        }
        assert_eq!(PrintColorMode::from_id_str("unknown"), None);

        for (comments, token) in [
            (PrintCommentsMode::None, "none"),
            (PrintCommentsMode::InMargins, "inMargins"),
            (PrintCommentsMode::EndOfPage, "endOfPage"),
            (PrintCommentsMode::EndOfDocument, "endOfDocument"),
        ] {
            assert_eq!(comments.as_id_str(), token);
            assert_eq!(PrintCommentsMode::from_id_str(token), Some(comments));
        }
        assert_eq!(PrintCommentsMode::from_id_str("unknown"), None);
    }

    fn assert_m20_redaction_and_privacy_contracts() {
        use super::{
            NodeId, PartId, PrivacyAuditReport, PrivacyScrubOptions, PrivacyScrubReport,
            RedactionMark, RedactionPdfOptions, RedactionStyle, RedactionTarget,
        };

        let default_pdf = RedactionPdfOptions::default();
        assert_eq!(default_pdf.dpi, 150);
        assert_eq!(default_pdf.style, RedactionStyle::Black);
        assert!(default_pdf.strip_all_metadata);
        assert!(default_pdf.validate().is_ok());

        for ok_dpi in [72, 150, 300] {
            assert!(
                RedactionPdfOptions {
                    dpi: ok_dpi,
                    ..default_pdf
                }
                .validate()
                .is_ok()
            );
        }
        for bad_dpi in [0, 71, 301, 600] {
            assert!(
                RedactionPdfOptions {
                    dpi: bad_dpi,
                    ..default_pdf
                }
                .validate()
                .is_err()
            );
        }

        let mark = RedactionMark {
            id: 1,
            target: RedactionTarget::ParagraphRange {
                part_id: PartId::new("word/document.xml").expect("valid part"),
                paragraph_id: NodeId(2),
                utf16_start: 0,
                utf16_end: 5,
            },
            style: RedactionStyle::Black,
            label: Some("SSN".to_owned()),
        };
        assert_eq!(mark.id, 1);

        let rect_target = RedactionTarget::PageRect {
            page_index: 0,
            x_pt: 10.0,
            y_pt: 20.0,
            width_pt: 50.0,
            height_pt: 12.0,
        };
        assert!(matches!(rect_target, RedactionTarget::PageRect { .. }));

        let all_scrub = PrivacyScrubOptions::all();
        assert!(all_scrub.strip_core_properties);
        assert!(all_scrub.strip_app_properties);
        assert!(all_scrub.strip_custom_properties);
        assert!(all_scrub.strip_comments);
        assert!(all_scrub.accept_and_strip_revisions);
        assert!(all_scrub.strip_rsids);
        assert!(all_scrub.strip_printer_and_author_settings);
        assert!(all_scrub.strip_image_metadata);

        let empty_audit = PrivacyAuditReport::default();
        assert!(!empty_audit.has_findings());
        assert!(
            PrivacyAuditReport {
                author: Some("Alice".to_owned()),
                ..empty_audit.clone()
            }
            .has_findings()
        );
        assert!(
            PrivacyAuditReport {
                people_count: 1,
                ..empty_audit
            }
            .has_findings()
        );

        let scrub_report = PrivacyScrubReport::default();
        assert_eq!(scrub_report.cleared_core_fields, 0);
    }

    #[test]
    fn m20_contracts_validate_and_fit_type_size_budgets() {
        assert_m20_policy_and_redaction_enums();
        assert_m20_print_enums();
        assert_m20_redaction_and_privacy_contracts();
    }

    #[test]
    fn split_view_mode_predicates_wire_tokens_and_serde_roundtrip() {
        use super::SplitViewMode;

        assert_eq!(SplitViewMode::default(), SplitViewMode::None);
        assert_eq!(std::mem::size_of::<SplitViewMode>(), 1);
        assert!(!SplitViewMode::None.is_active());
        assert!(!SplitViewMode::None.is_top_bottom());
        assert!(!SplitViewMode::None.is_side_by_side());

        assert!(SplitViewMode::TopBottom.is_active());
        assert!(SplitViewMode::TopBottom.is_top_bottom());
        assert!(!SplitViewMode::TopBottom.is_side_by_side());

        assert!(SplitViewMode::SideBySide.is_active());
        assert!(!SplitViewMode::SideBySide.is_top_bottom());
        assert!(SplitViewMode::SideBySide.is_side_by_side());

        for (mode, camel, pascal) in [
            (SplitViewMode::None, "none", "None"),
            (SplitViewMode::TopBottom, "topBottom", "TopBottom"),
            (SplitViewMode::SideBySide, "sideBySide", "SideBySide"),
        ] {
            assert_eq!(mode.as_str(), camel);
            assert_eq!(SplitViewMode::parse_str(camel), Some(mode));
            assert_eq!(SplitViewMode::parse_str(pascal), Some(mode));
            let json = serde_json::to_string(&mode).expect("serialize SplitViewMode");
            let decoded: SplitViewMode =
                serde_json::from_str(&json).expect("deserialize SplitViewMode");
            assert_eq!(decoded, mode);
        }
        assert_eq!(SplitViewMode::parse_str("unknown"), None);
    }
}
