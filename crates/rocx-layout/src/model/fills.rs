use super::{Arc, CropRectFraction, Deserialize, PartId, RgbColor, Serialize};

/// Pattern preset parsed from `<w:shd w:val="..."/>` for non-solid hatches and stripes.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ShadingPattern {
    HorzStripe = 1,
    VertStripe = 2,
    DiagStripe = 3,
    ReverseDiagStripe = 4,
    HorzCross = 5,
    DiagCross = 6,
    ThinHorzStripe = 7,
    ThinVertStripe = 8,
    ThinDiagStripe = 9,
    ThinReverseDiagStripe = 10,
    ThinHorzCross = 11,
    ThinDiagCross = 12,
}

/// Compact pattern overlay specification attached to a [`ShadingBox`].
///
/// Non-zero [`ShadingPattern`] discriminants let `Option<ShadingPatternSpec>` fit in 4 bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ShadingPatternSpec {
    /// Hatch / stripe pattern geometry.
    pub pattern: ShadingPattern,
    /// Foreground pattern stroke color (`w:shd/@w:color`).
    pub fg_color: RgbColor,
}

/// Normalized color stop for OOXML / VML gradients.
#[derive(Debug, Clone, PartialEq)]
pub struct GradientStop {
    /// Stop position in `0.0..=1.0`.
    pub pos: f64,
    /// Resolved sRGB color.
    pub color: RgbColor,
    /// Alpha opacity in `0.0..=1.0`.
    pub alpha: f32,
}

/// Non-solid or textured fill attached to a DrawingML shape (`a:gradFill`, `a:pattFill`, `a:blipFill`).
#[derive(Debug, Clone, PartialEq)]
pub enum ShapeFill {
    /// Linear gradient (`a:lin`).
    LinearGradient {
        /// Gradient direction in degrees (`a:lin/@ang / 60000`).
        angle_deg: f64,
        /// Ordered gradient stops.
        stops: Arc<[GradientStop]>,
    },
    /// Path / radial gradient (`a:path`).
    RadialGradient {
        /// Normalized horizontal center in `0.0..=1.0`.
        center_x: f64,
        /// Normalized vertical center in `0.0..=1.0`.
        center_y: f64,
        /// Ordered gradient stops.
        stops: Arc<[GradientStop]>,
    },
    /// Preset OOXML DrawingML pattern fill (`a:pattFill`).
    Pattern {
        /// Preset name (`ltHorz`, `horz`, `dkVert`, `pct25`, ...).
        preset: Arc<str>,
        /// Foreground pattern color (`a:fgClr`).
        fg_color: RgbColor,
        /// Foreground alpha in `0.0..=1.0`.
        fg_alpha: f32,
        /// Background pattern color (`a:bgClr`).
        bg_color: RgbColor,
        /// Background alpha in `0.0..=1.0`.
        bg_alpha: f32,
    },
    /// Bitmap shape fill (`a:blipFill`) with optional `<a:stretch><a:fillRect>` or `<a:tile>`.
    Blip {
        /// Owning OPC part.
        part_id: PartId,
        /// Image relationship ID (`a:blip/@r:embed`).
        rel_id: Arc<str>,
        /// Signed `<a:stretch><a:fillRect>` fractions `(left, top, right, bottom)`.
        stretch_fill_rect: Option<[f64; 4]>,
        /// Source `<a:srcRect>` crop fractions.
        crop: CropRectFraction,
        /// Opacity in `0.0..=1.0`.
        opacity: f32,
        /// True when `<a:tile>` is specified rather than `<a:stretch>`.
        tile: bool,
    },
    /// VML 1-bit pattern image fill (`<v:fill type="pattern" r:id="..." color="..." color2="..."/>`).
    VmlPatternImage {
        /// Owning OPC part.
        part_id: PartId,
        /// Image relationship ID (`r:id`, `r:embed`, or `o:relid`).
        rel_id: Arc<str>,
        /// Foreground tint color.
        fg_color: RgbColor,
        /// Foreground alpha in `0.0..=1.0`.
        fg_alpha: f32,
        /// Background tint color.
        bg_color: RgbColor,
        /// Background alpha in `0.0..=1.0`.
        bg_alpha: f32,
    },
}

/// Optional VML/image background fill attached to `<w:background>` / `<v:background>`.
#[derive(Debug, Clone, PartialEq)]
pub enum VmlBackgroundFill {
    /// Two-color 1-bit pattern image (`<v:fill type="pattern" r:id="..." color2="..."/>`).
    PatternImage {
        /// Owning OPC part (`word/document.xml`).
        part_id: PartId,
        /// Image relationship ID.
        rel_id: Arc<str>,
        /// Foreground pattern tint color (`fillcolor`).
        fg_color: RgbColor,
        /// Background pattern tint color (`color2`).
        bg_color: RgbColor,
    },
    /// Stretched page backdrop bitmap (`<v:fill type="frame" r:id="..."/>`).
    FrameImage {
        /// Owning OPC part.
        part_id: PartId,
        /// Image relationship ID.
        rel_id: Arc<str>,
    },
    /// Tiled page backdrop bitmap (`<v:fill type="tile" r:id="..."/>`).
    TileImage {
        /// Owning OPC part.
        part_id: PartId,
        /// Image relationship ID.
        rel_id: Arc<str>,
    },
    /// Linear VML background gradient (`<v:fill type="gradient"/>`).
    LinearGradient {
        /// VML gradient angle in degrees.
        angle_deg: f64,
        /// Gradient focus shift in `-1.0..=1.0` (parsed from `focus`).
        focus: f64,
        /// Gradient stops.
        stops: Arc<[GradientStop]>,
    },
    /// Radial VML background gradient (`<v:fill type="gradientRadial"/>`).
    RadialGradient {
        /// Normalized center X (`0.0..=1.0`).
        center_x: f64,
        /// Normalized center Y (`0.0..=1.0`).
        center_y: f64,
        /// Gradient stops.
        stops: Arc<[GradientStop]>,
    },
}

/// Document-level `<w:background>` / `<v:background>` backdrop specification.
#[derive(Debug, Clone, PartialEq)]
pub struct PageBackground {
    /// Solid base page color (`w:background/@w:color` or `v:background/@fillcolor`).
    pub base_color: RgbColor,
    /// Optional gradient, pattern, or picture fill layered over the sheet.
    pub fill: Option<VmlBackgroundFill>,
}
