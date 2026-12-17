use super::{Arc, PositionedRun, RgbColor, RubyAlign, ShadingBox, VerticalLayoutMode};

/// OMML equation layout box (Task 8).
#[derive(Debug, Clone, PartialEq)]
pub struct MathLayoutBox {
    /// Bounding rectangle in page points.
    pub rect: kurbo::Rect,
    /// Baseline Y coordinate in page points.
    pub baseline_y_pt: f64,
    /// Ascent above baseline in points.
    pub ascent_pt: f64,
    /// Descent below baseline in points.
    pub descent_pt: f64,
    /// Positioned math glyph runs.
    pub runs: Arc<[PositionedRun]>,
    /// Fraction bars / overbars / radical rules.
    pub rules: Arc<[kurbo::Rect]>,
    /// Vector delimiter / radical paths.
    pub paths: Arc<[kurbo::BezPath]>,
    /// Default rule/path color inherited from the surrounding paragraph style.
    pub default_color: RgbColor,
    /// Background highlight/shading rectangles emitted by `m:r/w:rPr`.
    pub shadings: Arc<[ShadingBox]>,
}

/// Laid-out East Asian phonetic guide (`w:ruby`) assembly.
#[derive(Debug, Clone, PartialEq)]
pub struct RubyLayoutBox {
    /// Bounding rectangle in page points enclosing both `rubyBase` and `rt`.
    pub rect: kurbo::Rect,
    /// Inline advance width along the line flow axis (`max(base_w, rt_w)`).
    pub inline_width_pt: f64,
    /// Ascent above the base baseline in points (includes `rt` overhang when horizontal).
    pub ascent_pt: f64,
    /// Descent below the base baseline in points.
    pub descent_pt: f64,
    /// Alignment mode (`w:rubyPr/w:rubyAlign`).
    pub align: RubyAlign,
    /// Raise offset from base baseline to `rt` baseline (`w:hpsRaise`) in points.
    pub raise_pt: f64,
    /// Positioned base runs (`w:rubyBase`).
    pub base_runs: Arc<[PositionedRun]>,
    /// Positioned phonetic guide runs (`w:rt`).
    pub rt_runs: Arc<[PositionedRun]>,
    /// Line vertical flow mode active for this ruby box.
    pub vertical_mode: VerticalLayoutMode,
    /// Plain UTF-8 base text for semantic export.
    pub base_text: Arc<str>,
    /// Plain UTF-8 annotation text for semantic export.
    pub rt_text: Arc<str>,
}
