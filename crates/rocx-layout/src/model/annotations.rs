use super::{Arc, NodeId, ProofSpan, RgbColor, ShadingPatternSpec};

/// Semantic role of a [`BorderBox`].
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BorderEdgeKind {
    Top = 0,
    Left = 1,
    Bottom = 2,
    Right = 3,
    Between = 4,
    Bar = 5,
    ColumnSeparator = 6,
    NoteSeparator = 7,
    PageBorder = 8,
    InlineRun = 9,
    TableCell = 10,
    TableCellTl2Br = 11,
    TableCellTr2Bl = 12,
}

/// Laid-out border segment in page coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct BorderBox {
    /// Border edge role.
    pub edge: BorderEdgeKind,
    /// Visual stroke rectangle in page points.
    pub rect: kurbo::Rect,
    /// OOXML `ST_Border` style string (`"single"`, `"double"`, `"dotted"`, `"dashed"`, ...).
    pub style_val: Arc<str>,
    /// Authored stroke thickness in points.
    pub width_pt: f64,
    /// Resolved RGB stroke color.
    pub color: RgbColor,
    /// Drop shadow flag (`w:shadow`).
    pub shadow: bool,
}

/// Origin classification for a [`ShadingBox`].
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShadingKind {
    Paragraph = 0,
    Run = 1,
    Highlight = 2,
    TableCell = 3,
}

/// Background fill rectangle in page points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadingBox {
    /// Fill rectangle in page points.
    pub rect: kurbo::Rect,
    /// Resolved RGB fill color.
    pub color: RgbColor,
    /// Shading source role.
    pub kind: ShadingKind,
    /// Optional non-solid stripe/hatch pattern overlay.
    pub pattern: Option<ShadingPatternSpec>,
}

/// Proofing diagnostic mapped onto a single visual line X interval.
#[derive(Debug, Clone, PartialEq)]
pub struct PositionedProofSpan {
    /// Original proofing span with UTF-16 offsets, category, severity, and suggestions.
    pub span: ProofSpan,
    /// Zero-based line index within the owning paragraph.
    pub line_index: usize,
    /// Left X coordinate in page points.
    pub x_pt: f64,
    /// Visual width in points.
    pub width_pt: f64,
    /// Baseline Y coordinate in page points.
    pub baseline_y_pt: f64,
}

/// UTF-16 range and resolved BCP-47 language tag (`w:lang/@w:val`) for a segment on a [`LineBox`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PositionedLanguageSpan {
    /// Starting UTF-16 code-unit offset inside the paragraph's final projection.
    pub utf16_start: u32,
    /// Length in UTF-16 code units inside the paragraph's final projection.
    pub utf16_len: u32,
    /// Effective resolved BCP-47 language tag (`w:lang/@w:val`).
    pub lang: Arc<str>,
}

/// Resolved SDT metadata exposed alongside a paragraph for UI/accessibility/testing.
#[derive(Debug, Clone, PartialEq)]
pub struct SdtControlBox {
    /// Canonical `NodeId` of `<w:sdt>` or `<w:fldChar>` (for legacy form fields).
    pub node_id: NodeId,
    /// Control type (`"checkbox"`, `"date"`, `"dropDownList"`, `"comboBox"`, `"plainText"`, `"richText"`, `"picture"`, `"legacyCheckBox"`, ...).
    pub control_kind: Arc<str>,
    /// Optional `<w:alias/@w:val>`.
    pub alias: Option<Arc<str>>,
    /// Optional `<w:tag/@w:val>`.
    pub tag: Option<Arc<str>>,
    /// Resolved display value (e.g. checkbox glyph or dropdown display text).
    pub display_value: Arc<str>,
    /// Checked state when control is a checkbox (`w14:checkbox` or `w:checkBox`).
    pub checked: Option<bool>,
    /// UTF-16 character range `[start, end)` within the owning paragraph when inline (`None` for block SDTs).
    pub utf16_range: Option<(u32, u32)>,
    /// Resolved page-coordinate bounding rectangle in points.
    pub rect: kurbo::Rect,
    /// Lock policy (`<w:lock>`).
    pub lock: rocx_store::ContentControlLock,
    /// True when `<w:showingPlcHdr/>` placeholder prompt is currently shown.
    pub is_placeholder: bool,
    /// List choices `(display_text, value)` for `dropDownList` / `comboBox` controls.
    pub items: Arc<[(String, String)]>,
    /// Display format for `Date` controls (`<w:dateFormat>`).
    pub date_format: Option<String>,
    /// Optional explicit tab index (`<w:tabIndex>`).
    pub tab_index: Option<u32>,
    /// Live form validation error message, if validation currently fails.
    pub validation_error: Option<String>,
}
