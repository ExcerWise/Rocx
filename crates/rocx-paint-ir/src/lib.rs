#![forbid(unsafe_code)]

//! Layer 2 backend-neutral 2D display list IR (`PageDisplayList`) consumed by
//! both `rocx-render` (`vello_cpu`) and `rocx-print` (`krilla`).

use rocx_contracts::{EngineError, PartId, Points};
use serde::{Deserialize, Serialize};

use std::collections::BTreeMap;
use std::sync::Arc;

pub use images::{
    CompressedImageResult, ImageCompressionOptions, MAX_RASTER_PIXELS, apply_image_effects,
    compress_raster_image, decode_raster_image, hash_image_effects, translate_svg_intrinsic,
};
pub use kurbo;
use kurbo::Shape as _;
pub use peniko;
pub use rocx_layout::MAX_IMAGE_DIMENSION_PX;
use thiserror::Error;

mod art_borders;
mod effects;
mod fills;
pub mod images;
mod metafile;
mod metafile_plus;
pub mod painter;
pub mod semantics;
mod shape_paint;
mod wordart;

pub use painter::{
    AUTHOR_MARKUP_PALETTE, DARK_CANVAS_PAPER_RGBA, LANGUAGE_TAG_PALETTE, PaintOptions,
    STYLE_SPOTLIGHT_PALETTE, VisualAidPaintConfig, adapt_color_for_dark_canvas,
    adapt_paper_color_for_dark_canvas, author_markup_color, comment_highlight_fill,
    language_tag_color, language_tag_color_map, paint_diagram_shapes_preview,
    paint_document_layout, paint_document_layout_with_diagnostics,
    paint_document_layout_with_semantics, paint_math_box_preview, paint_single_page_layout,
    style_spotlight_color,
};
pub use semantics::{
    GlyphRunSemantics, PagePdfSemantics, PdfBlockRole, PdfLinkTarget, PdfSemanticNode,
};

/// Errors returned while decoding images, translating SVG, or building display lists.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PaintError {
    /// Failed to decode embedded raster image bytes or dimensions.
    #[error("invalid raster image: {0}")]
    InvalidRasterImage(String),
    /// Raster image format is unsupported by the offline paint pipeline.
    #[error("unsupported image format: {0}")]
    UnsupportedImageFormat(String),
    /// Raster or vector image exceeded configured dimension or memory limits.
    #[error("image resource limit exceeded: {0}")]
    ImageLimitExceeded(String),
    /// SVG document failed strict offline XML/SVG validation.
    #[error("invalid SVG image: {0}")]
    InvalidSvg(String),
    /// OPC package part referenced by a drawing could not be read.
    #[error("failed to read package part `{part}`: {reason}")]
    PackagePartRead {
        /// OPC part path or target.
        part: String,
        /// Underlying failure description.
        reason: String,
    },
    /// Rejected an external image relationship target to enforce offline security.
    #[error("rejected external relationship `{rel_id}` in `{part}` pointing to `{target}`")]
    ExternalRelationshipRejected {
        /// Source OPC part.
        part: String,
        /// Relationship ID (`r:embed` / `r:id`).
        rel_id: String,
        /// External target URI.
        target: String,
    },
    /// Font resolution or shaping failed during paint emission (e.g. watermarks).
    #[error("font shaping failed while painting: {0}")]
    FontShaping(String),
    /// Underlying engine validation failure.
    #[error(transparent)]
    Engine(#[from] rocx_contracts::EngineError),
}

/// Synthesis flag bit indicating algorithmic faux bold (`GlyphSynthesis::faux_bold`).
pub const SYNTHESIS_FAUX_BOLD: u8 = 1 << 0;

/// Synthesis flag bit indicating algorithmic faux italic oblique shear (`GlyphSynthesis::faux_italic`).
pub const SYNTHESIS_FAUX_ITALIC: u8 = 1 << 1;

/// Packs font glyph synthesis flags into the compact bitmask carried by `DisplayCommand::DrawGlyphRunStyled`.
#[must_use]
pub const fn pack_synthesis_flags(synthesis: rocx_fonts::GlyphSynthesis) -> u8 {
    let mut flags = 0_u8;
    if synthesis.faux_bold {
        flags |= SYNTHESIS_FAUX_BOLD;
    }
    if synthesis.faux_italic {
        flags |= SYNTHESIS_FAUX_ITALIC;
    }
    flags
}

/// Unpacks a compact `DisplayCommand::DrawGlyphRunStyled` bitmask back into [`rocx_fonts::GlyphSynthesis`].
#[must_use]
pub const fn unpack_synthesis_flags(flags: u8) -> rocx_fonts::GlyphSynthesis {
    rocx_fonts::GlyphSynthesis {
        faux_bold: (flags & SYNTHESIS_FAUX_BOLD) != 0,
        faux_italic: (flags & SYNTHESIS_FAUX_ITALIC) != 0,
    }
}

/// Straight (non-premultiplied) 8-bit sRGB + alpha color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct Rgba8 {
    /// Red channel (`0..=255`).
    pub r: u8,
    /// Green channel (`0..=255`).
    pub g: u8,
    /// Blue channel (`0..=255`).
    pub b: u8,
    /// Alpha channel (`0` = transparent, `255` = opaque).
    pub a: u8,
}

impl Rgba8 {
    /// Opaque pure black (`#000000FF`).
    pub const BLACK: Self = Self::rgb(0, 0, 0);
    /// Opaque pure white (`#FFFFFFFF`).
    pub const WHITE: Self = Self::rgb(255, 255, 255);
    /// Fully transparent black (`#00000000`).
    pub const TRANSPARENT: Self = Self::rgba(0, 0, 0, 0);

    /// Creates an opaque sRGB color (`a = 255`).
    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self {
            r,
            g,
            b,
            a: u8::MAX,
        }
    }

    /// Creates an sRGB color with explicit alpha.
    #[must_use]
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Converts this color into a `peniko::Color` in sRGB.
    #[must_use]
    pub const fn to_peniko(self) -> peniko::Color {
        peniko::Color::from_rgba8(self.r, self.g, self.b, self.a)
    }
}

impl From<Rgba8> for peniko::Color {
    fn from(value: Rgba8) -> Self {
        value.to_peniko()
    }
}

impl From<peniko::Color> for Rgba8 {
    fn from(value: peniko::Color) -> Self {
        let rgba = value.to_rgba8();
        Self::rgba(rgba.r, rgba.g, rgba.b, rgba.a)
    }
}

impl From<Rgba8> for peniko::color::Rgba8 {
    fn from(value: Rgba8) -> Self {
        Self {
            r: value.r,
            g: value.g,
            b: value.b,
            a: value.a,
        }
    }
}

impl From<peniko::color::Rgba8> for Rgba8 {
    fn from(value: peniko::color::Rgba8) -> Self {
        Self::rgba(value.r, value.g, value.b, value.a)
    }
}

/// Pre-shaped glyph positioned in page point coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PositionedGlyph {
    /// OpenType glyph index from the shaped font.
    pub glyph_id: u32,
    /// Horizontal origin in points relative to page origin.
    pub x: f32,
    /// Baseline vertical coordinate in points relative to page origin.
    pub y: f32,
}

/// Compact stroke pattern used by styled borders and SVG vector strokes.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum StrokeDash {
    /// Continuous solid stroke.
    #[default]
    Solid = 0,
    /// Short dotted pattern.
    Dotted = 1,
    /// Medium dashed pattern.
    Dashed = 2,
    /// Alternating dash-dot pattern.
    DashDot = 3,
    /// Parallel double line border.
    Double = 4,
}

/// Returns deterministic dash-on/dash-off lengths in points for non-double patterned strokes.
#[must_use]
pub fn stroke_dash_intervals(dash: StrokeDash, width_pt: f64) -> Option<Vec<f64>> {
    let w = width_pt.abs().max(0.5);
    match dash {
        StrokeDash::Solid | StrokeDash::Double => None,
        StrokeDash::Dotted => Some(vec![w, (w * 2.0).max(1.5)]),
        StrokeDash::Dashed => Some(vec![(w * 4.0).max(3.0), (w * 2.5).max(2.0)]),
        StrokeDash::DashDot => Some(vec![
            (w * 4.0).max(3.0),
            (w * 2.0).max(1.5),
            w.max(0.75),
            (w * 2.0).max(1.5),
        ]),
    }
}

const MAX_DOUBLE_SUBPATH_VERTICES: usize = 2_048;

/// Splits a path stroked with [`StrokeDash::Double`] into sub-stroke width and two parallel paths.
#[must_use]
pub fn double_border_subpaths(path: &kurbo::BezPath, width_pt: f64) -> (f64, [kurbo::BezPath; 2]) {
    let w = width_pt.abs().max(0.5);
    let sub_w = (w / 3.0).max(0.35);
    let offset = w / 3.0;
    let els = path.elements();

    if let [kurbo::PathEl::MoveTo(p0), kurbo::PathEl::LineTo(p1)] = els {
        let dx = p1.x - p0.x;
        let dy = p1.y - p0.y;
        let len = dx.hypot(dy);
        if len > 1e-6 {
            let nx = -dy / len;
            let ny = dx / len;
            let a = kurbo::Affine::translate((nx * offset, ny * offset)) * path.clone();
            let b = kurbo::Affine::translate((-nx * offset, -ny * offset)) * path.clone();
            return (sub_w, [a, b]);
        }
    }

    if let Some(rect) = is_axis_aligned_rect_path(els)
        && rect.width() > offset * 2.0
        && rect.height() > offset * 2.0
    {
        let outer = rect.inset(offset).to_path(0.1);
        let inner = rect.inset(-offset).to_path(0.1);
        return (sub_w, [outer, inner]);
    }

    let bbox = path.bounding_box();
    let subpaths = extract_flattened_subpaths(path, bbox);
    if !subpaths.is_empty() {
        let mut pos_out = kurbo::BezPath::new();
        let mut neg_out = kurbo::BezPath::new();
        for (pts, closed) in subpaths {
            append_offset_subpaths(&pts, closed, offset, &mut pos_out, &mut neg_out);
        }
        if !pos_out.elements().is_empty() && !neg_out.elements().is_empty() {
            return (sub_w, [pos_out, neg_out]);
        }
    }

    let a = kurbo::Affine::translate((0.0, -offset)) * path.clone();
    let b = kurbo::Affine::translate((0.0, offset)) * path.clone();
    (sub_w, [a, b])
}

fn is_axis_aligned_rect_path(els: &[kurbo::PathEl]) -> Option<kurbo::Rect> {
    let corners = match els {
        [
            kurbo::PathEl::MoveTo(p0),
            kurbo::PathEl::LineTo(p1),
            kurbo::PathEl::LineTo(p2),
            kurbo::PathEl::LineTo(p3),
            kurbo::PathEl::ClosePath,
        ] => [*p0, *p1, *p2, *p3],
        [
            kurbo::PathEl::MoveTo(p0),
            kurbo::PathEl::LineTo(p1),
            kurbo::PathEl::LineTo(p2),
            kurbo::PathEl::LineTo(p3),
            kurbo::PathEl::LineTo(p4),
            kurbo::PathEl::ClosePath,
        ] if p4.distance(*p0) <= 1e-5 => [*p0, *p1, *p2, *p3],
        _ => return None,
    };
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for i in 0..4 {
        let a = corners[i];
        let b = corners[(i + 1) % 4];
        let horiz = (a.y - b.y).abs() <= 1e-5 && (a.x - b.x).abs() > 1e-5;
        let vert = (a.x - b.x).abs() <= 1e-5 && (a.y - b.y).abs() > 1e-5;
        if !(horiz ^ vert) {
            return None;
        }
        min_x = min_x.min(a.x);
        min_y = min_y.min(a.y);
        max_x = max_x.max(a.x);
        max_y = max_y.max(a.y);
    }
    Some(kurbo::Rect::new(min_x, min_y, max_x, max_y))
}

fn extract_flattened_subpaths(
    path: &kurbo::BezPath,
    bbox: kurbo::Rect,
) -> Vec<(Vec<kurbo::Point>, bool)> {
    let extent = bbox.width().max(bbox.height()).max(1.0);
    let tol = (extent / 512.0).max(0.25);
    let mut subpaths: Vec<(Vec<kurbo::Point>, bool)> = Vec::new();
    let mut cur: Vec<kurbo::Point> = Vec::new();
    let mut total_verts = 0_usize;

    kurbo::flatten(path.elements().iter().copied(), tol, |el| match el {
        kurbo::PathEl::MoveTo(p) => {
            if cur.len() >= 2 {
                subpaths.push((std::mem::take(&mut cur), false));
            } else {
                cur.clear();
            }
            if total_verts < MAX_DOUBLE_SUBPATH_VERTICES {
                cur.push(p);
                total_verts += 1;
            }
        }
        kurbo::PathEl::LineTo(p) => {
            if total_verts < MAX_DOUBLE_SUBPATH_VERTICES
                && cur.last().is_none_or(|prev| prev.distance(p) > 1e-5)
            {
                cur.push(p);
                total_verts += 1;
            }
        }
        kurbo::PathEl::ClosePath => {
            if cur.len() >= 2 && cur.first().zip(cur.last()).is_some_and(|(a, b)| a.distance(*b) <= 1e-5) {
                cur.pop();
            }
            if cur.len() >= 2 {
                subpaths.push((std::mem::take(&mut cur), true));
            } else {
                cur.clear();
            }
        }
        kurbo::PathEl::QuadTo(..) | kurbo::PathEl::CurveTo(..) => {}
    });
    if cur.len() >= 2 {
        subpaths.push((cur, false));
    }
    subpaths
}

fn seg_right_normal(a: kurbo::Point, b: kurbo::Point) -> kurbo::Vec2 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len = dx.hypot(dy);
    if len > 1e-7 {
        kurbo::Vec2::new(-dy / len, dx / len)
    } else {
        kurbo::Vec2::ZERO
    }
}

fn miter_offset_vector(
    prev: kurbo::Point,
    curr: kurbo::Point,
    next: kurbo::Point,
    offset: f64,
) -> kurbo::Vec2 {
    let n_prev = seg_right_normal(prev, curr);
    let n_next = seg_right_normal(curr, next);
    let sum = n_prev + n_next;
    let sum_len = sum.hypot();
    if sum_len > 1e-4 {
        let bisect = sum / sum_len;
        let denom = bisect.dot(n_next).max(0.4);
        bisect * (offset / denom)
    } else if n_next.hypot() > 1e-6 {
        n_next * offset
    } else {
        n_prev * offset
    }
}

fn append_offset_subpaths(
    pts: &[kurbo::Point],
    closed: bool,
    offset: f64,
    pos_out: &mut kurbo::BezPath,
    neg_out: &mut kurbo::BezPath,
) {
    let n = pts.len();
    if n < 2 {
        return;
    }
    for i in 0..n {
        let v_off = if closed {
            miter_offset_vector(pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n], offset)
        } else if i == 0 {
            seg_right_normal(pts[0], pts[1]) * offset
        } else if i + 1 == n {
            seg_right_normal(pts[n - 2], pts[n - 1]) * offset
        } else {
            miter_offset_vector(pts[i - 1], pts[i], pts[i + 1], offset)
        };
        let p_pos = pts[i] + v_off;
        let p_neg = pts[i] - v_off;
        if i == 0 {
            pos_out.move_to(p_pos);
            neg_out.move_to(p_neg);
        } else {
            pos_out.line_to(p_pos);
            neg_out.line_to(p_neg);
        }
    }
    if closed {
        pos_out.close_path();
        neg_out.close_path();
    }
}

/// Shared straight-alpha `RGBA8` raster image payload referenced by [`DisplayCommand::DrawImage`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RasterImageData {
    /// Deterministic SHA-256 content digest truncated to 64 bits.
    pub id: u64,
    /// Decoded pixel width.
    pub width_px: u32,
    /// Decoded pixel height.
    pub height_px: u32,
    /// Tightly packed row-major straight-alpha `RGBA8` pixels (`width_px * height_px * 4`).
    pub rgba8: Arc<[u8]>,
}

/// Pre-decoded and sanitized embedded media payload produced by an isolated sandbox worker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PredecodedMediaEntry {
    /// Pre-decoded straight-alpha `RGBA8` raster image and optional DPI metadata.
    Raster {
        /// Verified pixel payload.
        raster: Arc<RasterImageData>,
        /// Optional `(dpi_x, dpi_y)` metadata.
        dpi: Option<(f64, f64)>,
    },
    /// Pre-validated and pre-translated SVG vector commands in `(0..width_px, 0..height_px)`.
    Svg {
        /// Intrinsic SVG width in pixels.
        width_px: f64,
        /// Intrinsic SVG height in pixels.
        height_px: f64,
        /// Balanced [`DisplayCommand`] stream emitted in the worker.
        commands: Arc<[DisplayCommand]>,
    },
}

/// Map of OPC part identifiers to pre-decoded media artifacts.
pub type PredecodedMediaCache = BTreeMap<PartId, PredecodedMediaEntry>;

/// Maximum gradient stops accepted in a [`PaintBrush`] (`LinearGradient` or `RadialGradient`).
pub const MAX_BRUSH_STOPS: usize = 256;

/// Maximum Gaussian blur radius in points accepted on [`DisplayCommand::PushLayer`].
pub const MAX_LAYER_BLUR_RADIUS_PT: f32 = 128.0;

/// Maximum intervals accepted in [`BrushStrokeStyle::custom_dash`].
pub const MAX_CUSTOM_DASH_ELEMENTS: usize = 64;

/// Maximum tile width or height in points accepted on [`PaintBrush::Pattern`].
pub const MAX_PATTERN_TILE_DIM_PT: f64 = 16_384.0;

/// Maximum absolute coordinate in points permitted by bounded paint validation.
pub const MAX_PAINT_COORD_PT: f64 = 1_000_000.0;

/// Maximum stroke width in points permitted by bounded paint validation.
pub const MAX_PAINT_STROKE_WIDTH_PT: f64 = 10_000.0;

/// Winding fill rule for vector clipping and path fill primitives.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum PaintFillRule {
    /// Non-zero winding rule.
    #[default]
    NonZero = 0,
    /// Even-odd parity rule.
    EvenOdd = 1,
}

/// Gradient spread mode outside the `[0.0, 1.0]` stop interval.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum BrushSpread {
    /// Clamp to first/last stop colors outside `[0.0, 1.0]`.
    #[default]
    Pad = 0,
    /// Repeat gradient cyclically.
    Repeat = 1,
    /// Mirror/reflect gradient cyclically.
    Reflect = 2,
}

/// Single color stop in a gradient [`PaintBrush`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PaintGradientStop {
    /// Normalized position along the gradient ramp (`0.0..=1.0`).
    pub offset: f32,
    /// Straight-alpha `sRGBA8` color at `offset`.
    pub color: Rgba8,
}

/// Stroke line cap style for brushed vector strokes and stroked glyph runs.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum StrokeCap {
    /// Flat cap flush with endpoint.
    #[default]
    Butt = 0,
    /// Semicircular cap extending by half the stroke width.
    Round = 1,
    /// Square cap extending by half the stroke width.
    Square = 2,
}

/// Stroke corner join style for brushed vector strokes and stroked glyph runs.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum StrokeJoin {
    /// Sharp mitered corner up to `miter_limit`.
    #[default]
    Miter = 0,
    /// Rounded corner.
    Round = 1,
    /// Flat beveled corner.
    Bevel = 2,
}

/// Compositing blend mode applied when popping a [`DisplayCommand::PushLayer`].
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum LayerBlendMode {
    /// Standard source-over compositing.
    #[default]
    Normal = 0,
    /// Multiplies source and backdrop colors.
    Multiply = 1,
    /// Screens inverse source and backdrop colors.
    Screen = 2,
    /// Multiplies or screens depending on backdrop luminance.
    Overlay = 3,
    /// Component-wise minimum of source and backdrop.
    Darken = 4,
    /// Component-wise maximum of source and backdrop.
    Lighten = 5,
    /// Brightens backdrop to reflect source.
    ColorDodge = 6,
    /// Darkens backdrop to reflect source.
    ColorBurn = 7,
    /// Multiplies or screens depending on source luminance.
    HardLight = 8,
    /// Softened contrast modulation based on source.
    SoftLight = 9,
    /// Absolute difference between source and backdrop.
    Difference = 10,
    /// Lower-contrast difference blend.
    Exclusion = 11,
    /// Hue of source with saturation and luminosity of backdrop.
    Hue = 12,
    /// Saturation of source with hue and luminosity of backdrop.
    Saturation = 13,
    /// Hue and saturation of source with luminosity of backdrop.
    Color = 14,
    /// Luminosity of source with hue and saturation of backdrop.
    Luminosity = 15,
}

/// Vector paint brush supporting solid colors, native gradients, and tiled raster patterns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PaintBrush {
    /// Uniform solid `sRGBA8` paint.
    Solid(Rgba8),
    /// Linear gradient ramp between `start` and `end` in brush coordinates.
    LinearGradient {
        /// Gradient start point in brush space.
        start: kurbo::Point,
        /// Gradient end point in brush space.
        end: kurbo::Point,
        /// Spread behavior outside `[0.0, 1.0]`.
        spread: BrushSpread,
        /// Sorted gradient stops (clamped to [`MAX_BRUSH_STOPS`]).
        stops: Vec<PaintGradientStop>,
        /// Transform mapping brush coordinates into current user space.
        transform: kurbo::Affine,
    },
    /// Two-circle radial/conical gradient in brush coordinates.
    RadialGradient {
        /// Inner/start circle center in brush space.
        center0: kurbo::Point,
        /// Inner/start circle radius (`>= 0.0`).
        radius0: f32,
        /// Outer/end circle center in brush space.
        center1: kurbo::Point,
        /// Outer/end circle radius (`>= 0.0`).
        radius1: f32,
        /// Spread behavior outside `[0.0, 1.0]`.
        spread: BrushSpread,
        /// Sorted gradient stops (clamped to [`MAX_BRUSH_STOPS`]).
        stops: Vec<PaintGradientStop>,
        /// Transform mapping brush coordinates into current user space.
        transform: kurbo::Affine,
    },
    /// Infinitely tiled straight-alpha `RGBA8` pattern brush.
    Pattern {
        /// Decoded tile pixel payload.
        image: Arc<RasterImageData>,
        /// Physical tile width in points (`> 0.0`).
        tile_width_pt: f64,
        /// Physical tile height in points (`> 0.0`).
        tile_height_pt: f64,
        /// Multiplicative tile opacity (`0.0..=1.0`).
        opacity: f32,
        /// Transform mapping tile space into current user space.
        transform: kurbo::Affine,
    },
}

/// Full stroke style descriptor for [`DisplayCommand::StrokePathBrush`] and [`DisplayCommand::StrokeGlyphRun`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrushStrokeStyle {
    /// Paint brush used to stroke the path or glyph outline.
    pub brush: PaintBrush,
    /// Stroke width in typographic points.
    pub width_pt: f32,
    /// Miter join limit ratio (default `4.0`).
    pub miter_limit: f32,
    /// Line endpoint cap style.
    pub cap: StrokeCap,
    /// Line corner join style.
    pub join: StrokeJoin,
    /// Preset dash/double-line pattern (used when `custom_dash` is `None`).
    pub dash: StrokeDash,
    /// Optional explicit `(dash_intervals_pt, dash_offset_pt)` overriding `dash`.
    pub custom_dash: Option<(Vec<f32>, f32)>,
}

impl Default for BrushStrokeStyle {
    fn default() -> Self {
        Self {
            brush: PaintBrush::Solid(Rgba8::BLACK),
            width_pt: 1.0,
            miter_limit: 4.0,
            cap: StrokeCap::Butt,
            join: StrokeJoin::Miter,
            dash: StrokeDash::Solid,
            custom_dash: None,
        }
    }
}

/// Arbitrary vector clipping path payload boxed inside [`DisplayCommand::PushClipPath`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClipPathCommand {
    /// Clipping contour in current user-space coordinates.
    pub path: kurbo::BezPath,
    /// Clipping winding rule.
    pub fill_rule: PaintFillRule,
}

/// Brush-filled path payload boxed inside [`DisplayCommand::FillPathBrush`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrushFillPath {
    /// Path geometry in current user-space coordinates.
    pub path: kurbo::BezPath,
    /// Winding fill rule.
    pub fill_rule: PaintFillRule,
    /// Fill brush.
    pub brush: PaintBrush,
}

/// Brush-stroked path payload boxed inside [`DisplayCommand::StrokePathBrush`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrushStrokePath {
    /// Path geometry in current user-space coordinates.
    pub path: kurbo::BezPath,
    /// Stroke brush and geometry parameters.
    pub style: BrushStrokeStyle,
}

/// Stroked/outlined glyph run payload boxed inside [`DisplayCommand::StrokeGlyphRun`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StrokedGlyphRun {
    /// Content-addressed font face identifier.
    pub font_key: u64,
    /// Font size in typographic points.
    pub size_pt: f32,
    /// Synthesis bitflags (`SYNTHESIS_FAUX_BOLD`, `SYNTHESIS_FAUX_ITALIC`).
    pub synthesis_flags: u8,
    /// OpenType variation axis coordinates encoded as `(u32::from_be_bytes(tag), value)`.
    pub variations: Vec<(u32, f32)>,
    /// Pre-shaped glyphs positioned in current user-space coordinates.
    pub glyphs: Vec<PositionedGlyph>,
    /// Stroke brush and geometry parameters.
    pub stroke: BrushStrokeStyle,
}

/// Variable-font glyph run payload boxed inside [`DisplayCommand::DrawGlyphRunVariable`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VariableGlyphRun {
    /// Content-addressed font face identifier.
    pub font_key: u64,
    /// Font size in typographic points.
    pub size_pt: f32,
    /// Glyph fill color.
    pub color: Rgba8,
    /// Synthesis bitflags (`SYNTHESIS_FAUX_BOLD`, `SYNTHESIS_FAUX_ITALIC`).
    pub synthesis_flags: u8,
    /// OpenType variation axis coordinates encoded as `(u32::from_be_bytes(tag), value)`.
    pub variations: Vec<(u32, f32)>,
    /// Pre-shaped glyphs positioned in current user-space coordinates.
    pub glyphs: Vec<PositionedGlyph>,
}

/// Backend-neutral 2D drawing primitive within a [`PageDisplayList`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum DisplayCommand {
    /// Fills an axis-aligned rectangle with a solid color.
    FillRect {
        /// Rectangle bounds in points.
        rect: kurbo::Rect,
        /// Fill color.
        color: Rgba8,
    },
    /// Strokes an axis-aligned rectangle outline.
    StrokeRect {
        /// Rectangle bounds in points.
        rect: kurbo::Rect,
        /// Stroke color.
        color: Rgba8,
        /// Stroke width in points.
        width_pt: f64,
    },
    /// Fills a vector Bézier path with a solid color.
    FillPath {
        /// Path geometry in points.
        path: kurbo::BezPath,
        /// Fill color.
        color: Rgba8,
    },
    /// Strokes a vector Bézier path outline.
    StrokePath {
        /// Path geometry in points.
        path: kurbo::BezPath,
        /// Stroke color.
        color: Rgba8,
        /// Stroke width in points.
        width_pt: f64,
    },
    /// Draws a run of pre-shaped glyphs sharing a font key, size, and color.
    DrawGlyphRun {
        /// Stable font face key referencing the font registry.
        font_key: u64,
        /// Font size in points.
        size_pt: f32,
        /// Text fill color.
        color: Rgba8,
        /// Pre-shaped glyphs positioned in page point coordinates.
        glyphs: Vec<PositionedGlyph>,
    },
    /// Pushes an axis-aligned rectangular clip region onto the graphics stack.
    PushClip(kurbo::Rect),
    /// Pops the most recently pushed clip region.
    PopClip,
    /// Draws a spellcheck wavy underline along a baseline span.
    SpellSquiggle {
        /// Left x-coordinate in points.
        start_x: f64,
        /// Right x-coordinate in points.
        end_x: f64,
        /// Baseline y-coordinate in points.
        baseline_y: f64,
        /// Squiggle stroke color.
        color: Rgba8,
    },
    /// Strokes a vector path with an explicit dash or double-line border pattern.
    StrokePathStyled {
        /// Path geometry in current user-space coordinates.
        path: kurbo::BezPath,
        /// Stroke color.
        color: Rgba8,
        /// Stroke width in points.
        width_pt: f32,
        /// Border dash or double-line style.
        dash: StrokeDash,
    },
    /// Draws positioned glyphs with explicit faux bold/italic synthesis flags (`SYNTHESIS_*`).
    DrawGlyphRunStyled {
        /// Content-addressed font face identifier.
        font_key: u64,
        /// Font size in typographic points.
        size_pt: f32,
        /// Glyph fill color.
        color: Rgba8,
        /// Synthesis bitflags (`SYNTHESIS_FAUX_BOLD`, `SYNTHESIS_FAUX_ITALIC`).
        synthesis_flags: u8,
        /// Pre-shaped glyphs positioned in current user-space coordinates.
        glyphs: Vec<PositionedGlyph>,
    },
    /// Pushes a relative 2D affine transform onto the active graphics state stack.
    PushTransform(kurbo::Affine),
    /// Pops the most recently pushed transform from the graphics state stack.
    PopTransform,
    /// Pushes a multiplicative group opacity (`0.0..=1.0`) onto the graphics state stack.
    PushOpacity(f32),
    /// Pops the most recently pushed opacity state from the graphics state stack.
    PopOpacity,
    /// Draws a decoded straight-alpha raster image scaled and positioned into `rect`.
    DrawImage {
        /// Target rectangle in current user-space coordinates.
        rect: kurbo::Rect,
        /// Shared decoded RGBA8 image payload.
        image: Arc<RasterImageData>,
        /// Additional opacity multiplier (`0.0..=1.0`).
        opacity: f32,
    },
    /// Draws positioned glyphs with explicit faux synthesis flags and variable-font axis coordinates.
    DrawGlyphRunVariable(Box<VariableGlyphRun>),
    /// Pushes an arbitrary non-rectangular vector clip path onto the clip stack (paired with [`DisplayCommand::PopClip`]).
    PushClipPath(Box<ClipPathCommand>),
    /// Fills a vector Bézier path using a native gradient, tiled pattern, or solid [`PaintBrush`].
    FillPathBrush(Box<BrushFillPath>),
    /// Strokes a vector Bézier path using a styled [`BrushStrokeStyle`] and native [`PaintBrush`].
    StrokePathBrush(Box<BrushStrokePath>),
    /// Pushes an isolated compositing layer with blend mode, opacity, and optional bounded Gaussian blur.
    PushLayer {
        /// Compositing blend mode against the backdrop.
        blend_mode: LayerBlendMode,
        /// Multiplicative layer opacity (`0.0..=1.0`).
        opacity: f32,
        /// Gaussian blur standard deviation in typographic points (`0.0` = no blur, clamped to [`MAX_LAYER_BLUR_RADIUS_PT`]).
        blur_radius_pt: f32,
    },
    /// Pops the most recently pushed compositing layer.
    PopLayer,
    /// Strokes positioned glyph outlines for `w:outline` / `w14:textOutline` and outlined text effects.
    StrokeGlyphRun(Box<StrokedGlyphRun>),
}

/// Ordered, backend-neutral 2D display list for a single laid-out page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PageDisplayList {
    /// Zero-based page index within the document.
    pub page_index: usize,
    /// Page width in typographic points (validated finite and positive).
    pub width_pt: f64,
    /// Page height in typographic points (validated finite and positive).
    pub height_pt: f64,
    /// Ordered list of drawing commands for this page.
    pub commands: Vec<DisplayCommand>,
    /// Optional paper tray ID forwarded from `w:sectPr/w:paperSrc` (`first` / `other`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paper_tray_id: Option<u32>,
}

impl PageDisplayList {
    /// Creates an empty display list after validating finite positive page dimensions.
    pub fn new(page_index: usize, width_pt: f64, height_pt: f64) -> Result<Self, EngineError> {
        let width = Points::new_finite(width_pt)?.value();
        let height = Points::new_finite(height_pt)?.value();
        if width <= 0.0 || height <= 0.0 {
            return Err(EngineError::InvalidDimension(format!(
                "page dimensions must be positive: width_pt={width_pt}, height_pt={height_pt}"
            )));
        }

        Ok(Self {
            page_index,
            width_pt: width,
            height_pt: height,
            commands: Vec::new(),
            paper_tray_id: None,
        })
    }

    /// Appends a [`DisplayCommand`] to this page's command stream.
    pub fn push(&mut self, cmd: DisplayCommand) {
        self.commands.push(cmd);
    }

    /// Computes a deterministic cross-platform 64-bit hash over page geometry and all commands.
    #[must_use]
    pub fn content_hash(&self) -> u64 {
        let mut hasher = DeterministicHasher::new();
        hasher.write_u64(self.page_index as u64);
        hasher.write_f64(self.width_pt);
        hasher.write_f64(self.height_pt);
        hasher.write_u64(self.commands.len() as u64);
        for cmd in &self.commands {
            hash_command(&mut hasher, cmd);
        }
        if let Some(tray) = self.paper_tray_id {
            hasher.write_u8(0x01);
            hasher.write_u32(tray);
        }
        hasher.finish()
    }

    /// Computes a deterministic 64-bit hash scoped to drawing commands intersecting `tile_rect_pt`.
    ///
    /// Edits whose bounding boxes lie outside `tile_rect_pt` produce the exact same hash,
    /// allowing unaffected tiles on the same page to stay resident in the tile cache.
    #[must_use]
    pub fn tile_content_hash(&self, tile_rect_pt: kurbo::Rect) -> u64 {
        let mut hasher = DeterministicHasher::new();
        hasher.write_u64(self.page_index as u64);
        hasher.write_f64(self.width_pt);
        hasher.write_f64(self.height_pt);
        let pad_tile = tile_rect_pt.inflate(1.0, 1.0);
        let mut transforms: Vec<kurbo::Affine> = Vec::new();
        let mut clips: Vec<ClipHashEntry> = Vec::new();
        let mut opacities: Vec<f32> = Vec::new();
        let mut layers: Vec<(LayerBlendMode, f32, f32)> = Vec::new();
        let mut matched_count = 0_u64;

        for cmd in &self.commands {
            if update_tile_hash_state(cmd, &mut transforms, &mut clips, &mut opacities, &mut layers)
            {
                continue;
            }
            if active_clip_excludes_tile(&clips, pad_tile) {
                continue;
            }
            let xf = transforms
                .last()
                .copied()
                .unwrap_or(kurbo::Affine::IDENTITY);
            let Some(local_bbox) = display_command_local_bbox(cmd) else {
                continue;
            };
            let blur_pad = active_layer_blur_pad_pt(&layers);
            let world_bbox = transform_rect_bbox(xf, local_bbox).inflate(blur_pad, blur_pad);
            if !rects_overlap(world_bbox, pad_tile) {
                continue;
            }
            matched_count += 1;
            hash_active_state(&mut hasher, &transforms, &clips, &opacities, &layers);
            hash_command(&mut hasher, cmd);
        }
        hasher.write_u64(matched_count);
        hasher.finish()
    }
}

#[derive(Clone, Copy)]
struct ClipHashEntry {
    enclosing_blur_pad: f64,
    unblurred_bbox: Option<kurbo::Rect>,
    effective_world_bbox: Option<kurbo::Rect>,
    kind: ClipHashKind,
}

#[derive(Clone, Copy)]
enum ClipHashKind {
    Rect(kurbo::Rect),
    Path { contour_hash: u64 },
}

fn rect_overlap_intersection(a: kurbo::Rect, b: kurbo::Rect) -> Option<kurbo::Rect> {
    let x0 = a.x0.max(b.x0);
    let y0 = a.y0.max(b.y0);
    let x1 = a.x1.min(b.x1);
    let y1 = a.y1.min(b.y1);
    (x0 <= x1 && y0 <= y1).then(|| kurbo::Rect::new(x0, y0, x1, y1))
}

fn active_layer_blur_pad_pt(layers: &[(LayerBlendMode, f32, f32)]) -> f64 {
    let mut sum = 0.0_f64;
    for &(_, _, blur_pt) in layers {
        if blur_pt.is_finite() && blur_pt > 0.0 {
            sum += f64::from(blur_pt.min(MAX_LAYER_BLUR_RADIUS_PT)) * 3.0;
        }
    }
    sum
}

fn compute_clip_path_contour_hash(xf: kurbo::Affine, clip: &ClipPathCommand) -> u64 {
    let mut h = DeterministicHasher::new();
    h.write_u8(clip.fill_rule as u8);
    h.write_affine(xf);
    h.write_bez_path(&clip.path);
    h.finish()
}

fn push_mapped_clip_entry(
    transforms: &[kurbo::Affine],
    layers: &[(LayerBlendMode, f32, f32)],
    clips: &mut Vec<ClipHashEntry>,
    local_rect: kurbo::Rect,
    kind: ClipHashKind,
) {
    let xf = transforms
        .last()
        .copied()
        .unwrap_or(kurbo::Affine::IDENTITY);
    let mapped = transform_rect_bbox(xf, local_rect.abs());
    let enclosing_blur_pad = active_layer_blur_pad_pt(layers);
    let unblurred_bbox = match clips.last() {
        Some(prev) if (prev.enclosing_blur_pad - enclosing_blur_pad).abs() <= 1e-9 => {
            prev.unblurred_bbox
                .and_then(|prev_rect| rect_overlap_intersection(prev_rect, mapped))
        }
        _ => Some(mapped),
    };
    let inflated = unblurred_bbox.map(|r| r.inflate(enclosing_blur_pad, enclosing_blur_pad));
    let effective_world_bbox = match clips.last() {
        Some(prev) => prev
            .effective_world_bbox
            .zip(inflated)
            .and_then(|(prev_eff, cur_eff)| rect_overlap_intersection(prev_eff, cur_eff)),
        None => inflated,
    };
    clips.push(ClipHashEntry {
        enclosing_blur_pad,
        unblurred_bbox,
        effective_world_bbox,
        kind,
    });
}

fn update_tile_hash_state(
    cmd: &DisplayCommand,
    transforms: &mut Vec<kurbo::Affine>,
    clips: &mut Vec<ClipHashEntry>,
    opacities: &mut Vec<f32>,
    layers: &mut Vec<(LayerBlendMode, f32, f32)>,
) -> bool {
    match cmd {
        DisplayCommand::PushTransform(a) => {
            let next = transforms
                .last()
                .copied()
                .unwrap_or(kurbo::Affine::IDENTITY)
                * *a;
            transforms.push(next);
            true
        }
        DisplayCommand::PopTransform => {
            let _ = transforms.pop();
            true
        }
        DisplayCommand::PushClip(r) => {
            let xf = transforms
                .last()
                .copied()
                .unwrap_or(kurbo::Affine::IDENTITY);
            let mapped = transform_rect_bbox(xf, r.abs());
            push_mapped_clip_entry(transforms, layers, clips, *r, ClipHashKind::Rect(mapped));
            true
        }
        DisplayCommand::PushClipPath(clip) => {
            let xf = transforms
                .last()
                .copied()
                .unwrap_or(kurbo::Affine::IDENTITY);
            let contour_hash = compute_clip_path_contour_hash(xf, clip);
            push_mapped_clip_entry(
                transforms,
                layers,
                clips,
                clip.path.bounding_box(),
                ClipHashKind::Path { contour_hash },
            );
            true
        }
        DisplayCommand::PopClip => {
            let _ = clips.pop();
            true
        }
        DisplayCommand::PushOpacity(alpha) => {
            opacities.push(*alpha);
            true
        }
        DisplayCommand::PopOpacity => {
            let _ = opacities.pop();
            true
        }
        DisplayCommand::PushLayer {
            blend_mode,
            opacity,
            blur_radius_pt,
        } => {
            layers.push((*blend_mode, *opacity, *blur_radius_pt));
            true
        }
        DisplayCommand::PopLayer => {
            let _ = layers.pop();
            true
        }
        _ => false,
    }
}

fn active_clip_excludes_tile(clips: &[ClipHashEntry], tile_rect: kurbo::Rect) -> bool {
    clips
        .last()
        .is_some_and(|entry| entry.effective_world_bbox.is_none_or(|b| !rects_overlap(b, tile_rect)))
}

fn rects_overlap(a: kurbo::Rect, b: kurbo::Rect) -> bool {
    a.x0 <= b.x1 && a.x1 >= b.x0 && a.y0 <= b.y1 && a.y1 >= b.y0
}

fn transform_rect_bbox(xf: kurbo::Affine, rect: kurbo::Rect) -> kurbo::Rect {
    if xf == kurbo::Affine::IDENTITY {
        return rect;
    }
    let pts = [
        xf * kurbo::Point::new(rect.x0, rect.y0),
        xf * kurbo::Point::new(rect.x1, rect.y0),
        xf * kurbo::Point::new(rect.x1, rect.y1),
        xf * kurbo::Point::new(rect.x0, rect.y1),
    ];
    let mut x0 = f64::INFINITY;
    let mut y0 = f64::INFINITY;
    let mut x1 = f64::NEG_INFINITY;
    let mut y1 = f64::NEG_INFINITY;
    for p in pts {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    kurbo::Rect::new(x0, y0, x1, y1)
}

fn glyph_run_bbox(glyphs: &[PositionedGlyph], size_pt: f32) -> Option<kurbo::Rect> {
    let first = glyphs.first()?;
    let pad = f64::from(size_pt.abs().max(1.0)) * 1.5;
    let mut min_x = f64::from(first.x);
    let mut max_x = min_x;
    let mut min_y = f64::from(first.y);
    let mut max_y = min_y;
    for g in glyphs.iter().skip(1) {
        let gx = f64::from(g.x);
        let gy = f64::from(g.y);
        min_x = min_x.min(gx);
        max_x = max_x.max(gx);
        min_y = min_y.min(gy);
        max_y = max_y.max(gy);
    }
    Some(kurbo::Rect::new(
        min_x - pad,
        min_y - pad,
        max_x + pad,
        max_y + pad,
    ))
}

fn display_command_local_bbox(cmd: &DisplayCommand) -> Option<kurbo::Rect> {
    match cmd {
        DisplayCommand::FillRect { rect, .. } | DisplayCommand::DrawImage { rect, .. } => {
            Some(*rect)
        }
        DisplayCommand::StrokeRect { rect, width_pt, .. } => {
            let p = width_pt.abs().max(0.5);
            Some(rect.inflate(p, p))
        }
        DisplayCommand::FillPath { path, .. } => Some(path.bounding_box()),
        DisplayCommand::FillPathBrush(cmd) => Some(cmd.path.bounding_box()),
        DisplayCommand::StrokePath { path, width_pt, .. } => {
            let p = width_pt.abs().max(0.5);
            Some(path.bounding_box().inflate(p, p))
        }
        DisplayCommand::StrokePathStyled { path, width_pt, .. } => {
            let p = f64::from(width_pt.abs()).max(0.5);
            Some(path.bounding_box().inflate(p, p))
        }
        DisplayCommand::StrokePathBrush(cmd) => {
            let p = f64::from(cmd.style.width_pt.abs()).max(0.5);
            Some(cmd.path.bounding_box().inflate(p, p))
        }
        DisplayCommand::DrawGlyphRun {
            size_pt, glyphs, ..
        }
        | DisplayCommand::DrawGlyphRunStyled {
            size_pt, glyphs, ..
        } => glyph_run_bbox(glyphs, *size_pt),
        DisplayCommand::DrawGlyphRunVariable(run) => glyph_run_bbox(&run.glyphs, run.size_pt),
        DisplayCommand::StrokeGlyphRun(run) => {
            let p = f64::from(run.stroke.width_pt.abs()).max(0.5);
            glyph_run_bbox(&run.glyphs, run.size_pt).map(|b| b.inflate(p, p))
        }
        DisplayCommand::SpellSquiggle {
            start_x,
            end_x,
            baseline_y,
            ..
        } => Some(kurbo::Rect::new(
            start_x.min(*end_x),
            *baseline_y - 4.0,
            start_x.max(*end_x),
            *baseline_y + 6.0,
        )),
        DisplayCommand::PushClip(_)
        | DisplayCommand::PushClipPath(_)
        | DisplayCommand::PopClip
        | DisplayCommand::PushTransform(_)
        | DisplayCommand::PopTransform
        | DisplayCommand::PushOpacity(_)
        | DisplayCommand::PopOpacity
        | DisplayCommand::PushLayer { .. }
        | DisplayCommand::PopLayer => None,
    }
}

fn hash_active_state(
    hasher: &mut DeterministicHasher,
    transforms: &[kurbo::Affine],
    clips: &[ClipHashEntry],
    opacities: &[f32],
    layers: &[(LayerBlendMode, f32, f32)],
) {
    if let Some(xf) = transforms.last() {
        hasher.write_u8(0xA1);
        for coeff in xf.as_coeffs() {
            hasher.write_f64(coeff);
        }
    }
    if !clips.is_empty() {
        hasher.write_u8(0xA2);
        hasher.write_u64(clips.len() as u64);
        for clip in clips {
            match clip.effective_world_bbox {
                Some(b) => {
                    hasher.write_u8(1);
                    hasher.write_rect(b);
                }
                None => hasher.write_u8(0),
            }
            match clip.kind {
                ClipHashKind::Rect(r) => {
                    hasher.write_u8(0);
                    hasher.write_rect(r);
                }
                ClipHashKind::Path { contour_hash } => {
                    hasher.write_u8(1);
                    hasher.write_u64(contour_hash);
                }
            }
        }
    }
    if !opacities.is_empty() {
        hasher.write_u8(0xA3);
        hasher.write_u64(opacities.len() as u64);
        for &alpha in opacities {
            hasher.write_f32(alpha);
        }
    }
    if !layers.is_empty() {
        hasher.write_u8(0xA4);
        hasher.write_u64(layers.len() as u64);
        for &(bm, alpha, blur) in layers {
            hasher.write_u8(bm as u8);
            hasher.write_f32(alpha);
            hasher.write_f32(blur);
        }
    }
}

struct DeterministicHasher(u64);

impl DeterministicHasher {
    const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0100_0000_01b3;
    const CANONICAL_F32_NAN_BITS: u32 = 0x7fc0_0000;
    const CANONICAL_F64_NAN_BITS: u64 = 0x7ff8_0000_0000_0000;

    const fn new() -> Self {
        Self(Self::FNV_OFFSET_BASIS)
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= u64::from(byte);
            self.0 = self.0.wrapping_mul(Self::FNV_PRIME);
        }
    }

    fn write_u8(&mut self, value: u8) {
        self.write_bytes(&[value]);
    }

    fn write_u32(&mut self, value: u32) {
        self.write_bytes(&value.to_le_bytes());
    }

    fn write_u64(&mut self, value: u64) {
        self.write_bytes(&value.to_le_bytes());
    }

    fn write_f32(&mut self, value: f32) {
        let bits = if value == 0.0 {
            0.0_f32.to_bits()
        } else if value.is_nan() {
            Self::CANONICAL_F32_NAN_BITS
        } else {
            value.to_bits()
        };
        self.write_u32(bits);
    }

    fn write_f64(&mut self, value: f64) {
        let bits = if value == 0.0 {
            0.0_f64.to_bits()
        } else if value.is_nan() {
            Self::CANONICAL_F64_NAN_BITS
        } else {
            value.to_bits()
        };
        self.write_u64(bits);
    }

    fn write_rgba8(&mut self, color: Rgba8) {
        self.write_bytes(&[color.r, color.g, color.b, color.a]);
    }

    fn write_rect(&mut self, rect: kurbo::Rect) {
        self.write_f64(rect.x0);
        self.write_f64(rect.y0);
        self.write_f64(rect.x1);
        self.write_f64(rect.y1);
    }

    fn write_point(&mut self, point: kurbo::Point) {
        self.write_f64(point.x);
        self.write_f64(point.y);
    }

    fn write_bez_path(&mut self, path: &kurbo::BezPath) {
        let elements = path.elements();
        self.write_u64(elements.len() as u64);
        for &el in elements {
            match el {
                kurbo::PathEl::MoveTo(p) => {
                    self.write_u8(0);
                    self.write_point(p);
                }
                kurbo::PathEl::LineTo(p) => {
                    self.write_u8(1);
                    self.write_point(p);
                }
                kurbo::PathEl::QuadTo(c, p) => {
                    self.write_u8(2);
                    self.write_point(c);
                    self.write_point(p);
                }
                kurbo::PathEl::CurveTo(c1, c2, p) => {
                    self.write_u8(3);
                    self.write_point(c1);
                    self.write_point(c2);
                    self.write_point(p);
                }
                kurbo::PathEl::ClosePath => {
                    self.write_u8(4);
                }
            }
        }
    }

    fn write_affine(&mut self, affine: kurbo::Affine) {
        for coeff in affine.as_coeffs() {
            self.write_f64(coeff);
        }
    }

    fn write_raster_image(&mut self, image: &RasterImageData) {
        self.write_u64(image.id);
        self.write_u32(image.width_px);
        self.write_u32(image.height_px);
        self.write_u64(image.rgba8.len() as u64);
        self.write_bytes(&image.rgba8);
    }

    fn write_gradient_stops(&mut self, stops: &[PaintGradientStop]) {
        self.write_u64(stops.len() as u64);
        for stop in stops {
            self.write_f32(stop.offset);
            self.write_rgba8(stop.color);
        }
    }

    fn write_paint_brush(&mut self, brush: &PaintBrush) {
        match brush {
            PaintBrush::Solid(color) => {
                self.write_u8(0);
                self.write_rgba8(*color);
            }
            PaintBrush::LinearGradient {
                start,
                end,
                spread,
                stops,
                transform,
            } => {
                self.write_u8(1);
                self.write_point(*start);
                self.write_point(*end);
                self.write_u8(*spread as u8);
                self.write_gradient_stops(stops);
                self.write_affine(*transform);
            }
            PaintBrush::RadialGradient {
                center0,
                radius0,
                center1,
                radius1,
                spread,
                stops,
                transform,
            } => {
                self.write_u8(2);
                self.write_point(*center0);
                self.write_f32(*radius0);
                self.write_point(*center1);
                self.write_f32(*radius1);
                self.write_u8(*spread as u8);
                self.write_gradient_stops(stops);
                self.write_affine(*transform);
            }
            PaintBrush::Pattern {
                image,
                tile_width_pt,
                tile_height_pt,
                opacity,
                transform,
            } => {
                self.write_u8(3);
                self.write_raster_image(image);
                self.write_f64(*tile_width_pt);
                self.write_f64(*tile_height_pt);
                self.write_f32(*opacity);
                self.write_affine(*transform);
            }
        }
    }

    fn write_brush_stroke_style(&mut self, style: &BrushStrokeStyle) {
        self.write_paint_brush(&style.brush);
        self.write_f32(style.width_pt);
        self.write_f32(style.miter_limit);
        self.write_u8(style.cap as u8);
        self.write_u8(style.join as u8);
        self.write_u8(style.dash as u8);
        match &style.custom_dash {
            Some((intervals, offset)) => {
                self.write_u8(1);
                self.write_u64(intervals.len() as u64);
                for &v in intervals {
                    self.write_f32(v);
                }
                self.write_f32(*offset);
            }
            None => self.write_u8(0),
        }
    }

    fn write_glyph_run(&mut self, glyphs: &[PositionedGlyph]) {
        self.write_u64(glyphs.len() as u64);
        for glyph in glyphs {
            self.write_u32(glyph.glyph_id);
            self.write_f32(glyph.x);
            self.write_f32(glyph.y);
        }
    }

    const fn finish(self) -> u64 {
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

fn hash_command(hasher: &mut DeterministicHasher, cmd: &DisplayCommand) {
    match cmd {
        DisplayCommand::FillRect { rect, color } => {
            hasher.write_u8(0);
            hasher.write_rect(*rect);
            hasher.write_rgba8(*color);
        }
        DisplayCommand::StrokeRect {
            rect,
            color,
            width_pt,
        } => {
            hasher.write_u8(1);
            hasher.write_rect(*rect);
            hasher.write_rgba8(*color);
            hasher.write_f64(*width_pt);
        }
        DisplayCommand::FillPath { path, color } => {
            hasher.write_u8(2);
            hasher.write_bez_path(path);
            hasher.write_rgba8(*color);
        }
        DisplayCommand::StrokePath {
            path,
            color,
            width_pt,
        } => {
            hasher.write_u8(3);
            hasher.write_bez_path(path);
            hasher.write_rgba8(*color);
            hasher.write_f64(*width_pt);
        }
        DisplayCommand::DrawGlyphRun {
            font_key,
            size_pt,
            color,
            glyphs,
        } => {
            hasher.write_u8(4);
            hasher.write_u64(*font_key);
            hasher.write_f32(*size_pt);
            hasher.write_rgba8(*color);
            hasher.write_glyph_run(glyphs);
        }
        DisplayCommand::PushClip(rect) => {
            hasher.write_u8(5);
            hasher.write_rect(*rect);
        }
        DisplayCommand::PopClip => {
            hasher.write_u8(6);
        }
        DisplayCommand::SpellSquiggle {
            start_x,
            end_x,
            baseline_y,
            color,
        } => {
            hasher.write_u8(7);
            hasher.write_f64(*start_x);
            hasher.write_f64(*end_x);
            hasher.write_f64(*baseline_y);
            hasher.write_rgba8(*color);
        }
        DisplayCommand::StrokePathStyled {
            path,
            color,
            width_pt,
            dash,
        } => {
            hasher.write_u8(8);
            hasher.write_bez_path(path);
            hasher.write_rgba8(*color);
            hasher.write_f32(*width_pt);
            hasher.write_u8(*dash as u8);
        }
        DisplayCommand::DrawGlyphRunStyled {
            font_key,
            size_pt,
            color,
            synthesis_flags,
            glyphs,
        } => {
            hasher.write_u8(9);
            hasher.write_u64(*font_key);
            hasher.write_f32(*size_pt);
            hasher.write_rgba8(*color);
            hasher.write_u8(*synthesis_flags);
            hasher.write_glyph_run(glyphs);
        }
        DisplayCommand::PushTransform(affine) => {
            hasher.write_u8(10);
            for coeff in affine.as_coeffs() {
                hasher.write_f64(coeff);
            }
        }
        DisplayCommand::PopTransform => {
            hasher.write_u8(11);
        }
        DisplayCommand::PushOpacity(opacity) => {
            hasher.write_u8(12);
            hasher.write_f32(*opacity);
        }
        DisplayCommand::PopOpacity => {
            hasher.write_u8(13);
        }
        DisplayCommand::DrawImage {
            rect,
            image,
            opacity,
        } => {
            hasher.write_u8(14);
            hasher.write_rect(*rect);
            hasher.write_raster_image(image);
            hasher.write_f32(*opacity);
        }
        DisplayCommand::DrawGlyphRunVariable(run) => {
            hasher.write_u8(15);
            hasher.write_u64(run.font_key);
            hasher.write_f32(run.size_pt);
            hasher.write_rgba8(run.color);
            hasher.write_u8(run.synthesis_flags);
            hasher.write_u64(run.variations.len() as u64);
            for &(tag, value) in &run.variations {
                hasher.write_u32(tag);
                hasher.write_f32(value);
            }
            hasher.write_glyph_run(&run.glyphs);
        }
        DisplayCommand::PushClipPath(clip) => {
            hasher.write_u8(16);
            hasher.write_bez_path(&clip.path);
            hasher.write_u8(clip.fill_rule as u8);
        }
        DisplayCommand::FillPathBrush(cmd) => {
            hasher.write_u8(17);
            hasher.write_bez_path(&cmd.path);
            hasher.write_u8(cmd.fill_rule as u8);
            hasher.write_paint_brush(&cmd.brush);
        }
        DisplayCommand::StrokePathBrush(cmd) => {
            hasher.write_u8(18);
            hasher.write_bez_path(&cmd.path);
            hasher.write_brush_stroke_style(&cmd.style);
        }
        DisplayCommand::PushLayer {
            blend_mode,
            opacity,
            blur_radius_pt,
        } => {
            hasher.write_u8(19);
            hasher.write_u8(*blend_mode as u8);
            hasher.write_f32(*opacity);
            hasher.write_f32(*blur_radius_pt);
        }
        DisplayCommand::PopLayer => {
            hasher.write_u8(20);
        }
        DisplayCommand::StrokeGlyphRun(run) => {
            hasher.write_u8(21);
            hasher.write_u64(run.font_key);
            hasher.write_f32(run.size_pt);
            hasher.write_u8(run.synthesis_flags);
            hasher.write_u64(run.variations.len() as u64);
            for &(tag, value) in &run.variations {
                hasher.write_u32(tag);
                hasher.write_f32(value);
            }
            hasher.write_glyph_run(&run.glyphs);
            hasher.write_brush_stroke_style(&run.stroke);
        }
    }
}

#[cfg(test)]
mod tests;
