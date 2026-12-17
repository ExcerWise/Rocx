use super::{Deserialize, EngineError, Serialize};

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
