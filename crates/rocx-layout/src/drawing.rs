//! DrawingML anchors, text-wrap contours, preset shape synthesis, and offline image/SVG probing.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Arc;

use kurbo::{Affine, BezPath, Ellipse, Point, Rect, RoundedRect, Shape};
use rocx_contracts::{
    Angle60k, Emu, ImageEffectsSpec, NodeId, PartId, Percentage1000, ShapeStrokeDash,
};
use rocx_fonts::{
    BodyTextVertical, FontFallbackSpec, ShapingOptions, TextMeasurer, VerticalLayoutMode,
};
use rocx_store::{
    EmbeddedObjectKind, EmbeddedObjectSummary, OLE_OFFICE_NS, OoxmlElement, OoxmlNode,
    OoxmlPackage, ROCX_EXT_NS, TargetMode, XmlNamespace, ops::find_element_in_part, part_name_key,
    read_drawing_effects, read_embedded_object_summary,
};
use serde::{Deserialize, Serialize};
use unicode_script::Script;

use crate::cascade::{UnderlineStyle, VerticalAlign};
use crate::compat::{CompatibilityProfile, CompatibilityRule};
use crate::limits::{
    MAX_DRAWING_EXTENT_PT, MAX_IMAGE_ALLOC_BYTES, MAX_IMAGE_BYTES, MAX_IMAGE_DIMENSION_PX,
    MAX_SHAPE_POINTS, MAX_SHAPE_TEXTBOX_DEPTH, MAX_SVG_BYTES, MAX_SVG_XML_NODES,
    MAX_THEME_SEARCH_NODES,
};
use crate::model::{
    AnchorPlacement, AttachmentCardKind, BlockBox, DrawingBox, GlyphPositionSlot, GradientStop,
    InlineAttachmentCard, LineBox, ParagraphBox, PositionedRun, PositionedRunExtras,
    PositionedRunKind, ShapeFill,
};
use crate::header_footer::{any_rel_attr, parse_css_length_pt, parse_css_props};
use crate::section::parse_vml_color;
use crate::smartart::{
    DiagramShapeBox, DiagramShapeImage, resolve_smartart_diagram_shapes, shift_diagram_shapes,
};
use crate::text_effects::{
    LegacyTextEffects, TextEffectsSpec, TextFillEffect, TextWarpSpec, parse_prst_tx_warp,
    parse_w14_text_outline, resolve_w14_color_rgba,
};
use crate::theme::{RgbColor, ThemeCatalog, apply_theme_tint_shade, hsl_to_rgb, rgb_to_hsl};

const SVG_WRAP_DIVISOR: f64 = 21_600.0;
const ASVG_NS: &str = "http://schemas.microsoft.com/office/drawing/2016/SVG/main";
const DEFAULT_TBX_LR_INSET_PT: f64 = 7.2;
const DEFAULT_TBX_TB_INSET_PT: f64 = 3.6;
const PX_TO_PT: f64 = 72.0 / 96.0;
const EMU_PER_PT: f64 = 12_700.0;
const MAX_COMPOSITE_SHAPES: usize = 512;
const MAX_COMPOSITE_DEPTH: usize = 8;

/// Result of offline SVG dimension probing via `usvg`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProbedSvg {
    /// Natural width in points (`px * 72 / 96`).
    pub width_pt: f64,
    /// Natural height in points (`px * 72 / 96`).
    pub height_pt: f64,
    /// Number of blocked external/unsafe URI references detected.
    pub rejected_external_refs: usize,
    /// Number of `<image>` nodes emitted into the parsed `usvg::Tree`.
    pub rendered_image_nodes: usize,
}

/// Pre-probed embedded media dimensions produced inside an isolated sandbox worker.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ProbedMediaInfo {
    /// Pre-validated raster pixel dimensions and optional DPI.
    Raster {
        width_px: u32,
        height_px: u32,
        dpi: Option<(f64, f64)>,
    },
    /// Pre-validated SVG natural point dimensions.
    Svg {
        width_pt: f64,
        height_pt: f64,
        external_refs_stripped: usize,
    },
}

/// Map of OPC part identifiers to pre-probed media metadata.
pub type MediaProbeMap = BTreeMap<PartId, ProbedMediaInfo>;

/// WordprocessingDrawing wrap mode (`wp:wrap*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DrawingWrapKind {
    /// No text wrapping (`wp:wrapNone`).
    #[default]
    None,
    /// Rectangular exclusion box (`wp:wrapSquare`).
    Square,
    /// Outer convex polygon exclusion (`wp:wrapTight`).
    Tight,
    /// Multi-span scanline polygon exclusion (`wp:wrapThrough`).
    Through,
    /// Full-column band exclusion above and below (`wp:wrapTopAndBottom`).
    TopAndBottom,
}

/// Horizontal text-flow side policy (`wrapText` attribute).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DrawingWrapText {
    #[default]
    BothSides,
    Left,
    Right,
    Largest,
}

/// Wrap clearance distances in points (`distT`, `distR`, `distB`, `distL`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DrawingWrapPaddingPt {
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
    pub left: f64,
}

/// Cropping percentages resolved from `<a:srcRect>` (`0.0..=1.0` fractions).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CropRectFraction {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

/// Horizontal anchor reference origin (`wp:positionH/@relativeFrom`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DrawingAnchorRelH {
    Character,
    #[default]
    Column,
    Margin,
    Page,
    LeftMargin,
    RightMargin,
    InsideMargin,
    OutsideMargin,
}

/// Vertical anchor reference origin (`wp:positionV/@relativeFrom`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DrawingAnchorRelV {
    #[default]
    Paragraph,
    Line,
    Margin,
    Page,
    TopMargin,
    BottomMargin,
    InsideMargin,
    OutsideMargin,
}

/// Horizontal anchor alignment (`wp:positionH/wp:align`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorAlignH {
    Left,
    Center,
    Right,
    Inside,
    Outside,
}

/// Vertical anchor alignment (`wp:positionV/wp:align`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorAlignV {
    Top,
    Center,
    Bottom,
    Inside,
    Outside,
}

/// Horizontal position specification.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AnchorPosCoordH {
    OffsetPt(f64),
    Align(AnchorAlignH),
}

/// Vertical position specification.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AnchorPosCoordV {
    OffsetPt(f64),
    Align(AnchorAlignV),
}

/// Textbox vertical alignment (`wps:bodyPr/@anchor`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum TextboxVAlign {
    #[default]
    Top,
    Center,
    Bottom,
}

/// Parsed inline DrawingML object before placement on a line.
#[derive(Debug, Clone)]
pub(crate) struct ResolvedInlineDrawing {
    pub occupied_w_pt: f64,
    pub occupied_h_pt: f64,
    pub box_offset_x_pt: f64,
    pub box_offset_y_pt: f64,
    pub drawing: DrawingBox,
}

/// Parsed floating DrawingML anchor before page placement.
#[derive(Debug, Clone)]
pub(crate) struct ParsedAnchoredDrawing {
    pub node_id: NodeId,
    pub rel_h: DrawingAnchorRelH,
    pub coord_h: AnchorPosCoordH,
    pub rel_v: DrawingAnchorRelV,
    pub coord_v: AnchorPosCoordV,
    pub behind_doc: bool,
    pub allow_overlap: bool,
    pub layout_in_cell: bool,
    pub wrap_kind: DrawingWrapKind,
    pub wrap_text: DrawingWrapText,
    pub wrap_dist: DrawingWrapPaddingPt,
    pub norm_polygon: Vec<Point>,
    pub unrotated_w_pt: f64,
    pub unrotated_h_pt: f64,
    pub rot_w_pt: f64,
    pub rot_h_pt: f64,
    pub effect_extent: DrawingWrapPaddingPt,
    pub drawing: DrawingBox,
}

/// Active horizontal wrap obstacle on a page.
#[derive(Debug, Clone)]
pub(crate) struct WrapObstacle {
    pub outer_rect: Rect,
    pub wrap_kind: DrawingWrapKind,
    pub wrap_text: DrawingWrapText,
    pub dist: DrawingWrapPaddingPt,
    pub polygon_pt: Arc<[Point]>,
}

/// Page/column context passed when resolving floating anchors onto a page.
#[derive(Debug, Clone, Copy)]
pub(crate) struct AnchorResolveCtx {
    pub page_rect: Rect,
    pub margin_rect: Rect,
    pub col_rect: Rect,
    pub anchor_para_y_pt: f64,
    pub anchor_line_y_pt: f64,
    pub anchor_char_x_pt: f64,
    pub page_index: usize,
    pub mirror_margins: bool,
    pub in_header_footer: bool,
}

/// Callback interface for laying out nested `w:txbxContent` stories without circular imports.
pub(crate) type TextboxLayoutFn<'a> =
    &'a mut dyn FnMut(&OoxmlElement, f64, usize, VerticalLayoutMode) -> Vec<BlockBox>;

/// Options passed when resolving inline or anchored drawings (`TextMeasurer`, textbox recursion).
#[derive(Default)]
pub(crate) struct DrawingResolveOptions<'a, 'b> {
    pub measurer: Option<&'a dyn TextMeasurer>,
    pub textbox_depth: usize,
    pub layout_tbx: Option<TextboxLayoutFn<'b>>,
    pub preprobed_media: Option<&'a MediaProbeMap>,
    pub strict_sandbox_media: bool,
}

/// Returns `true` when `bytes` begins with a JPEG XL codestream or container signature.
#[must_use]
pub fn is_jxl_signature(bytes: &[u8]) -> bool {
    matches!(
        jxl::api::check_signature(bytes),
        jxl::api::JxlSignature::Codestream | jxl::api::JxlSignature::Container
    )
}

fn probe_jxl_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if !is_jxl_signature(bytes) {
        return None;
    }
    let max_px = u64::from(MAX_IMAGE_DIMENSION_PX);
    let sample_limit =
        usize::try_from(max_px.saturating_mul(max_px).saturating_mul(4)).unwrap_or(usize::MAX);
    let mut options = jxl::api::JxlDecoderOptions::default();
    options.adjust_orientation = true;
    options.skip_preview = true;
    options.max_profile_level = jxl::api::ProfileLevel::Main5;
    options.sample_limit = Some(sample_limit);
    let mut decoder = jxl::api::JxlDecoder::new(options);
    let mut input = bytes;
    if !matches!(
        decoder.process(&mut input, None, None),
        Ok(jxl::api::Event::BasicInfo)
    ) {
        return None;
    }
    let info = decoder.basic_info()?;
    let w = u32::try_from(info.size.0).ok()?;
    let h = u32::try_from(info.size.1).ok()?;
    let total_px = u64::from(w).checked_mul(u64::from(h))?;
    if w == 0
        || h == 0
        || w > MAX_IMAGE_DIMENSION_PX
        || h > MAX_IMAGE_DIMENSION_PX
        || total_px > max_px.saturating_mul(max_px)
    {
        return None;
    }
    Some((w, h))
}

/// Probes raster image dimensions from header bytes without network/disk access.
#[must_use]
pub fn probe_raster_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
        return None;
    }
    if is_jxl_signature(bytes) {
        return probe_jxl_dimensions(bytes);
    }
    if let Some((w_pt, h_pt)) = probe_metafile_natural_size_pt(bytes) {
        let raw_w = (w_pt * (DEFAULT_DPI / 72.0)).max(1.0);
        let raw_h = (h_pt * (DEFAULT_DPI / 72.0)).max(1.0);
        let cap = 1024.0_f64;
        let max_side = raw_w.max(raw_h);
        let scale = if max_side > cap { cap / max_side } else { 1.0 };
        return Some((
            (raw_w * scale).round().clamp(1.0, cap) as u32,
            (raw_h * scale).round().clamp(1.0, cap) as u32,
        ));
    }
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let fmt = reader.format()?;
    if !matches!(
        fmt,
        image::ImageFormat::Png
            | image::ImageFormat::Jpeg
            | image::ImageFormat::Gif
            | image::ImageFormat::Bmp
            | image::ImageFormat::WebP
    ) {
        return None;
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION_PX);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION_PX);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC_BYTES);
    reader.limits(limits);
    let (w, h) = reader.into_dimensions().ok()?;
    let max_px = u64::from(MAX_IMAGE_DIMENSION_PX);
    let total_px = u64::from(w).checked_mul(u64::from(h))?;
    if w == 0 || h == 0 || w > MAX_IMAGE_DIMENSION_PX || h > MAX_IMAGE_DIMENSION_PX {
        return None;
    }
    if total_px > max_px.saturating_mul(max_px) {
        return None;
    }
    Some((w, h))
}

const DEFAULT_DPI: f64 = 96.0;
const MIN_VALID_DPI: f64 = 10.0;
const MAX_VALID_DPI: f64 = 10_000.0;
const MAX_DPI_SCAN_CHUNKS: usize = 64;

fn is_valid_dpi_pair(dx: f64, dy: f64) -> bool {
    dx.is_finite()
        && dy.is_finite()
        && (MIN_VALID_DPI..=MAX_VALID_DPI).contains(&dx)
        && (MIN_VALID_DPI..=MAX_VALID_DPI).contains(&dy)
}

fn read_be_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_be_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let slice = bytes.get(offset..offset + 2)?;
    Some(u16::from_be_bytes([slice[0], slice[1]]))
}

fn read_le_i32(bytes: &[u8], offset: usize) -> Option<i32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_le_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn probe_png_dpi(bytes: &[u8]) -> Option<(f64, f64)> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.get(..8) != Some(PNG_SIG.as_slice()) {
        return None;
    }
    let mut pos = 8usize;
    for _ in 0..MAX_DPI_SCAN_CHUNKS {
        let len = usize::try_from(read_be_u32(bytes, pos)?).ok()?;
        let chunk_type = bytes.get(pos + 4..pos + 8)?;
        let data_start = pos.checked_add(8)?;
        let data_end = data_start.checked_add(len)?;
        if data_end + 4 > bytes.len() {
            break;
        }
        if chunk_type == b"pHYs" && len == 9 {
            let px = f64::from(read_be_u32(bytes, data_start)?);
            let py = f64::from(read_be_u32(bytes, data_start + 4)?);
            let unit = bytes[data_start + 8];
            if unit == 1 {
                let dx = px * 0.0254;
                let dy = py * 0.0254;
                if is_valid_dpi_pair(dx, dy) {
                    return Some((dx, dy));
                }
            } else if unit == 0 && px > 0.0 && py > 0.0 {
                let dy = DEFAULT_DPI * (py / px);
                if is_valid_dpi_pair(DEFAULT_DPI, dy) {
                    return Some((DEFAULT_DPI, dy));
                }
            }
            return None;
        }
        if chunk_type == b"IDAT" || chunk_type == b"IEND" {
            break;
        }
        pos = data_end + 4;
    }
    None
}

fn probe_jpeg_dpi(bytes: &[u8]) -> Option<(f64, f64)> {
    if bytes.get(..2) != Some(&[0xFF, 0xD8]) {
        return None;
    }
    let mut pos = 2usize;
    for _ in 0..MAX_DPI_SCAN_CHUNKS {
        while bytes.get(pos) == Some(&0xFF) {
            pos += 1;
        }
        let marker = *bytes.get(pos)?;
        pos += 1;
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        let seg_len = usize::from(read_be_u16(bytes, pos)?);
        if seg_len < 2 || pos + seg_len > bytes.len() {
            break;
        }
        let payload = bytes.get(pos + 2..pos + seg_len)?;
        if marker == 0xE0 && payload.get(..5) == Some(b"JFIF\0".as_slice()) && payload.len() >= 12 {
            let units = payload[7];
            let xd = f64::from(read_be_u16(payload, 8)?);
            let yd = f64::from(read_be_u16(payload, 10)?);
            let (dx, dy) = match units {
                1 => (xd, yd),
                2 => (xd * 2.54, yd * 2.54),
                0 if xd > 0.0 && yd > 0.0 => (DEFAULT_DPI, DEFAULT_DPI * (yd / xd)),
                _ => return None,
            };
            if is_valid_dpi_pair(dx, dy) {
                return Some((dx, dy));
            }
            return None;
        }
        pos += seg_len;
    }
    None
}

fn probe_bmp_dpi(bytes: &[u8]) -> Option<(f64, f64)> {
    if bytes.get(..2) != Some(b"BM".as_slice()) || bytes.len() < 54 {
        return None;
    }
    let dib_size = read_le_u32(bytes, 14)?;
    if dib_size < 40 {
        return None;
    }
    let x_ppm = read_le_i32(bytes, 38)?;
    let y_ppm = read_le_i32(bytes, 42)?;
    if x_ppm <= 0 || y_ppm <= 0 {
        return None;
    }
    let dx = f64::from(x_ppm) * 0.0254;
    let dy = f64::from(y_ppm) * 0.0254;
    is_valid_dpi_pair(dx, dy).then_some((dx, dy))
}

/// Probes embedded horizontal and vertical DPI from PNG `pHYs`, JPEG `JFIF`, or BMP headers.
///
/// Defaults to `(96.0, 96.0)` when DPI metadata is absent or invalid.
#[must_use]
pub fn probe_raster_dpi(bytes: &[u8]) -> (f64, f64) {
    if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
        return (DEFAULT_DPI, DEFAULT_DPI);
    }
    probe_png_dpi(bytes)
        .or_else(|| probe_jpeg_dpi(bytes))
        .or_else(|| probe_bmp_dpi(bytes))
        .unwrap_or((DEFAULT_DPI, DEFAULT_DPI))
}

/// Probes natural physical `(width_pt, height_pt)` from raster pixels+DPI, SVG, or WMF/EMF headers.
#[must_use]
pub fn probe_image_natural_size_pt(bytes: &[u8], content_type: Option<&str>) -> Option<(f64, f64)> {
    let is_svg = content_type.is_some_and(|ct| ct.trim().eq_ignore_ascii_case("image/svg+xml"));
    if is_svg {
        let probed = probe_svg_dimensions(bytes)?;
        return Some((probed.width_pt, probed.height_pt));
    }
    if content_type.is_none()
        && let Some(probed) = probe_svg_dimensions(bytes)
    {
        return Some((probed.width_pt, probed.height_pt));
    }
    if let Some((w_pt, h_pt)) = probe_metafile_natural_size_pt(bytes) {
        return Some((w_pt, h_pt));
    }
    let (w_px, h_px) = probe_raster_dimensions(bytes)?;
    let (dpi_x, dpi_y) = probe_raster_dpi(bytes);
    let w_pt = (f64::from(w_px) * 72.0 / dpi_x).clamp(0.1, MAX_DRAWING_EXTENT_PT);
    let h_pt = (f64::from(h_px) * 72.0 / dpi_y).clamp(0.1, MAX_DRAWING_EXTENT_PT);
    Some((w_pt, h_pt))
}

fn probe_metafile_natural_size_pt(bytes: &[u8]) -> Option<(f64, f64)> {
    if bytes.len() >= 22 && read_le_u32(bytes, 0) == Some(0x9AC6_CDD7) {
        let left = f64::from(i16::from_le_bytes([bytes[6], bytes[7]]));
        let top = f64::from(i16::from_le_bytes([bytes[8], bytes[9]]));
        let right = f64::from(i16::from_le_bytes([bytes[10], bytes[11]]));
        let bottom = f64::from(i16::from_le_bytes([bytes[12], bytes[13]]));
        let inch = f64::from(u16::from_le_bytes([bytes[14], bytes[15]]).max(1));
        let lw = (right - left).abs();
        let lh = (bottom - top).abs();
        if lw > 0.0 && lh > 0.0 {
            return Some((
                (lw * 72.0 / inch).clamp(0.1, MAX_DRAWING_EXTENT_PT),
                (lh * 72.0 / inch).clamp(0.1, MAX_DRAWING_EXTENT_PT),
            ));
        }
        return Some((240.0, 180.0));
    }
    if bytes.len() >= 44
        && read_le_u32(bytes, 0) == Some(1)
        && read_le_u32(bytes, 4).is_some_and(|sz| sz >= 88)
        && read_le_u32(bytes, 40) == Some(0x464D_4520)
    {
        let fl = f64::from(read_le_i32(bytes, 24)?);
        let ft = f64::from(read_le_i32(bytes, 28)?);
        let fr = f64::from(read_le_i32(bytes, 32)?);
        let fb = f64::from(read_le_i32(bytes, 36)?);
        let fw = (fr - fl).abs();
        let fh = (fb - ft).abs();
        if fw > 0.0 && fh > 0.0 {
            return Some((
                (fw * 72.0 / 2540.0).clamp(0.1, MAX_DRAWING_EXTENT_PT),
                (fh * 72.0 / 2540.0).clamp(0.1, MAX_DRAWING_EXTENT_PT),
            ));
        }
        let bl = f64::from(read_le_i32(bytes, 8)?);
        let bt = f64::from(read_le_i32(bytes, 12)?);
        let br = f64::from(read_le_i32(bytes, 16)?);
        let bb = f64::from(read_le_i32(bytes, 20)?);
        let bw = (br - bl).abs();
        let bh = (bb - bt).abs();
        if bw > 0.0 && bh > 0.0 {
            return Some((
                (bw * 0.75).clamp(0.1, MAX_DRAWING_EXTENT_PT),
                (bh * 0.75).clamp(0.1, MAX_DRAWING_EXTENT_PT),
            ));
        }
        return Some((240.0, 180.0));
    }
    None
}

/// Fits `(natural_w_pt, natural_h_pt)` proportionally into `(max_w_pt, max_h_pt)`.
///
/// When `upscale_to_width` is `false`, smaller images keep their natural size (scale `<= 1.0`).
#[must_use]
pub fn fit_image_size_to_bounds_pt(
    natural_w_pt: f64,
    natural_h_pt: f64,
    max_w_pt: f64,
    max_h_pt: f64,
    upscale_to_width: bool,
) -> (f64, f64) {
    if !natural_w_pt.is_finite()
        || !natural_h_pt.is_finite()
        || natural_w_pt <= 0.0
        || natural_h_pt <= 0.0
        || !max_w_pt.is_finite()
        || !max_h_pt.is_finite()
        || max_w_pt <= 0.0
        || max_h_pt <= 0.0
    {
        return (72.0, 72.0);
    }
    let scale_w = max_w_pt / natural_w_pt;
    let scale_h = max_h_pt / natural_h_pt;
    let scale = if upscale_to_width {
        scale_w.min(scale_h)
    } else {
        scale_w.min(scale_h).min(1.0)
    };
    let w = (natural_w_pt * scale).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let h = (natural_h_pt * scale).clamp(1.0, MAX_DRAWING_EXTENT_PT);
    (w, h)
}

/// Probes SVG dimensions offline via `usvg` with DTD disabled and external URIs refused.
#[must_use]
pub fn probe_svg_dimensions(bytes: &[u8]) -> Option<ProbedSvg> {
    if bytes.is_empty() || bytes.len() > MAX_SVG_BYTES {
        return None;
    }
    let svg_str = std::str::from_utf8(bytes).ok()?;
    let roxml_opts = usvg::roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_SVG_XML_NODES,
        ..usvg::roxmltree::ParsingOptions::default()
    };
    let doc = usvg::roxmltree::Document::parse_with_options(svg_str, roxml_opts).ok()?;
    let rejected_external_refs = count_external_svg_refs(&doc);
    let opts = usvg::Options {
        resources_dir: None,
        dpi: 96.0,
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_mime, _data, _opts| None),
            resolve_string: Box::new(|_href, _opts| None),
        },
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_xmltree(&doc, &opts).ok()?;
    let rendered_image_nodes = count_usvg_image_nodes(tree.root(), 0);
    let size = tree.size();
    let width_pt = f64::from(size.width()) * PX_TO_PT;
    let height_pt = f64::from(size.height()) * PX_TO_PT;
    if !width_pt.is_finite()
        || !height_pt.is_finite()
        || width_pt <= 0.0
        || height_pt <= 0.0
        || width_pt > MAX_DRAWING_EXTENT_PT
        || height_pt > MAX_DRAWING_EXTENT_PT
    {
        return None;
    }
    Some(ProbedSvg {
        width_pt,
        height_pt,
        rejected_external_refs,
        rendered_image_nodes,
    })
}

const SVG_FUNCIRI_ATTRS: &[&str] = &[
    "fill",
    "stroke",
    "clip-path",
    "mask",
    "filter",
    "marker-start",
    "marker-mid",
    "marker-end",
];

fn count_external_svg_refs(doc: &usvg::roxmltree::Document<'_>) -> usize {
    let mut rejected = 0_usize;
    for node in doc.descendants() {
        if !node.is_element() {
            continue;
        }
        let tag = node.tag_name().name();
        if tag == "style" {
            rejected += count_style_element_external_refs(node);
        }
        let uri_holder = matches!(tag, "image" | "feImage" | "use" | "script" | "a");
        for attr in node.attributes() {
            let name = attr.name();
            let val = attr.value().trim();
            if uri_holder && (name == "href" || name.ends_with(":href")) {
                if is_unsafe_svg_uri(val) {
                    rejected += 1;
                }
            } else if name == "style" || SVG_FUNCIRI_ATTRS.contains(&name) {
                rejected += count_external_css_refs(val);
            }
        }
    }
    rejected
}

fn count_style_element_external_refs(node: usvg::roxmltree::Node<'_, '_>) -> usize {
    let mut text_nodes = node
        .children()
        .filter(|c| c.is_text())
        .filter_map(|c| c.text());
    let Some(first) = text_nodes.next() else {
        return 0;
    };
    let mut combined = String::new();
    for part in text_nodes {
        if combined.is_empty() {
            combined.push_str(first);
        }
        combined.push_str(part);
    }
    if combined.is_empty() {
        count_external_css_refs(first)
    } else {
        count_external_css_refs(&combined)
    }
}

fn is_unsafe_svg_uri(val: &str) -> bool {
    if val.is_empty() || val.starts_with('#') {
        return false;
    }
    let lower = val.to_ascii_lowercase();
    !(lower.starts_with("data:image/png")
        || lower.starts_with("data:image/jpeg")
        || lower.starts_with("data:image/gif")
        || lower.starts_with("data:image/webp")
        || lower.starts_with("data:image/jxl"))
}

fn count_external_css_refs(css: &str) -> usize {
    let bytes = css.as_bytes();
    let mut rejected = 0_usize;
    let mut i = 0_usize;

    while i < bytes.len() {
        let next = skip_css_ws_and_comments(bytes, i);
        if next > i {
            i = next;
            continue;
        }
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let (_, after) = scan_css_quoted(css, i);
            i = after;
            continue;
        }
        if starts_with_css_import(bytes, i) {
            let (hit, after) = scan_css_import(css, i + 7);
            rejected += usize::from(hit);
            i = after;
            continue;
        }
        if is_url_call_at(bytes, i) {
            let (arg, after) = parse_css_url_arg(css, i + 4);
            if is_unsafe_svg_uri(arg) {
                rejected += 1;
            }
            i = after;
            continue;
        }
        i += utf8_step(css, i, b);
    }
    rejected
}

fn utf8_step(s: &str, i: usize, b: u8) -> usize {
    if b < 0x80 {
        1
    } else {
        s[i..].chars().next().map_or(1, char::len_utf8)
    }
}

const fn is_css_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn skip_css_ws_and_comments(bytes: &[u8], mut i: usize) -> usize {
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if bytes.get(i..i + 2) == Some(b"/*") {
            i += 2;
            while i < bytes.len() {
                if bytes.get(i..i + 2) == Some(b"*/") {
                    i += 2;
                    break;
                }
                i += 1;
            }
            continue;
        }
        break;
    }
    i
}

fn starts_with_css_import(bytes: &[u8], i: usize) -> bool {
    bytes
        .get(i..i + 7)
        .is_some_and(|s| s.eq_ignore_ascii_case(b"@import"))
        && bytes.get(i + 7).is_none_or(|&b| !is_css_ident_byte(b))
}

fn is_url_call_at(bytes: &[u8], i: usize) -> bool {
    if i > 0 && is_css_ident_byte(bytes[i - 1]) {
        return false;
    }
    bytes
        .get(i..i + 4)
        .is_some_and(|s| s.eq_ignore_ascii_case(b"url("))
}

fn scan_css_quoted(css: &str, quote_pos: usize) -> (&str, usize) {
    let bytes = css.as_bytes();
    let quote = bytes[quote_pos];
    let start = quote_pos + 1;
    let mut i = start;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' {
            if i + 1 >= bytes.len() {
                break;
            }
            i += 1 + utf8_step(css, i + 1, bytes[i + 1]);
            continue;
        }
        if b == quote {
            return (&css[start..i], i + 1);
        }
        i += utf8_step(css, i, b);
    }
    (&css[start..], bytes.len())
}

fn scan_css_import(css: &str, after_kw: usize) -> (bool, usize) {
    let bytes = css.as_bytes();
    let pos = skip_css_ws_and_comments(bytes, after_kw);
    if pos >= bytes.len() {
        return (false, pos);
    }
    if bytes[pos] == b'"' || bytes[pos] == b'\'' {
        let (target, after) = scan_css_quoted(css, pos);
        return (is_unsafe_svg_uri(target.trim()), after);
    }
    if is_url_call_at(bytes, pos) {
        return (false, pos);
    }
    (bytes[pos] != b';', pos)
}

fn parse_css_url_arg(css: &str, open_paren_next: usize) -> (&str, usize) {
    let bytes = css.as_bytes();
    let mut i = skip_css_ws_and_comments(bytes, open_paren_next);
    if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
        let (inner, after_quote) = scan_css_quoted(css, i);
        let mut tail = skip_css_ws_and_comments(bytes, after_quote);
        if tail < bytes.len() && bytes[tail] == b')' {
            tail += 1;
        }
        return (inner.trim(), tail);
    }
    let start = i;
    while i < bytes.len() && bytes[i] != b')' {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
            i += 1 + utf8_step(css, i + 1, bytes[i + 1]);
        } else {
            i += utf8_step(css, i, bytes[i]);
        }
    }
    let raw = css[start..i].trim();
    if i < bytes.len() && bytes[i] == b')' {
        i += 1;
    }
    (raw, i)
}

fn count_usvg_image_nodes(group: &usvg::Group, depth: usize) -> usize {
    if depth >= 128 {
        return 0;
    }
    let mut total = 0_usize;
    for child in group.children() {
        match child {
            usvg::Node::Image(_) => total += 1,
            usvg::Node::Group(inner) => {
                total += count_usvg_image_nodes(inner, depth + 1);
            }
            _ => {}
        }
    }
    total
}

/// Checks if a `<w:drawing>` element contains an anchored float (`wp:anchor`).
pub(crate) fn drawing_is_anchored(drawing: &OoxmlElement) -> bool {
    drawing.children.iter().any(|child| {
        matches!(
            child,
            OoxmlNode::Element(el) if el.local_name.as_ref() == "anchor"
        )
    })
}

/// Resolves an inline `<w:drawing>` (`wp:inline`) or shape fallback into a [`ResolvedInlineDrawing`].
pub(crate) fn resolve_inline_drawing(
    drawing_el: &OoxmlElement,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
    theme: &ThemeCatalog,
    opts: DrawingResolveOptions<'_, '_>,
) -> Option<ResolvedInlineDrawing> {
    if drawing_el.is_wml("pict") {
        return resolve_inline_vml_pict(drawing_el, part_id, pkg, opts);
    }
    let container = find_child_local(drawing_el, "inline").unwrap_or(drawing_el);
    let resolved = resolve_common_drawing(drawing_el.id, container, part_id, pkg, theme, opts)?;

    let unrotated_w = resolved.unrotated_w;
    let unrotated_h = resolved.unrotated_h;
    let (rot_w, rot_h) = rotated_aabb(unrotated_w, unrotated_h, resolved.rotation_deg);
    let occupied_w = (rot_w + resolved.eff_left + resolved.eff_right).min(MAX_DRAWING_EXTENT_PT);
    let occupied_h = (rot_h + resolved.eff_top + resolved.eff_bottom).min(MAX_DRAWING_EXTENT_PT);
    let offset_x = resolved.eff_left + 0.5 * (rot_w - unrotated_w);
    let offset_y = resolved.eff_top + 0.5 * (rot_h - unrotated_h);

    let local_rect = Rect::new(0.0, 0.0, unrotated_w, unrotated_h);
    let vector_path = resolved.shape_spec.as_ref().and_then(|spec| {
        build_shape_bez_path(
            spec,
            local_rect,
            resolved.rotation_deg,
            resolved.flip_h,
            resolved.flip_v,
        )
    });

    let drawing_box = DrawingBox {
        node_id: drawing_el.id,
        part_id: part_id.clone(),
        embed_rel_id: resolved.embed_rel_id,
        rect: local_rect,
        rotation_deg: resolved.rotation_deg,
        flip_h: resolved.flip_h,
        flip_v: resolved.flip_v,
        opacity: resolved.opacity,
        crop: resolved.crop,
        vector_path,
        fill_color: resolved.fill_color,
        stroke_color: resolved.stroke_color,
        stroke_width_pt: resolved.stroke_width_pt,
        textbox_blocks: resolved.textbox_blocks,
        image_effects: resolved.image_effects,
        stroke_dash: resolved.stroke_dash,
        linked_txbx_id: resolved.linked_txbx_id,
        linked_txbx_seq: resolved.linked_txbx_seq,
        has_overflow: resolved.has_overflow,
        diagram_shapes: resolved.diagram_shapes,
        attachment_card: resolved.attachment_card,
        shape_fill: resolved.shape_fill,
        text_warp: resolved.text_warp,
    };

    Some(ResolvedInlineDrawing {
        occupied_w_pt: occupied_w,
        occupied_h_pt: occupied_h,
        box_offset_x_pt: offset_x,
        box_offset_y_pt: offset_y,
        drawing: drawing_box,
    })
}

/// Parses an anchored `<w:drawing>` (`wp:anchor`) before column/page positioning.
pub(crate) fn parse_anchored_drawing(
    drawing_el: &OoxmlElement,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
    theme: &ThemeCatalog,
    opts: DrawingResolveOptions<'_, '_>,
) -> Option<ParsedAnchoredDrawing> {
    if drawing_el.is_wml("pict") {
        return parse_anchored_vml_pict(drawing_el, part_id, pkg, opts);
    }
    let anchor_el = find_child_local(drawing_el, "anchor")?;
    let resolved = resolve_common_drawing(drawing_el.id, anchor_el, part_id, pkg, theme, opts)?;

    let behind_doc = attr_bool(anchor_el, "behindDoc");
    let allow_overlap = attr_bool(anchor_el, "allowOverlap");
    let layout_in_cell = attr_bool(anchor_el, "layoutInCell");
    let wrap_dist = DrawingWrapPaddingPt {
        top: attr_emu_pt(anchor_el, "distT"),
        right: attr_emu_pt(anchor_el, "distR"),
        bottom: attr_emu_pt(anchor_el, "distB"),
        left: attr_emu_pt(anchor_el, "distL"),
    };
    let (rel_h, coord_h) = parse_position_h(anchor_el);
    let (rel_v, coord_v) = parse_position_v(anchor_el);
    let (wrap_kind, wrap_text, norm_polygon) = parse_wrap_mode(anchor_el);

    let (rot_w, rot_h) = rotated_aabb(
        resolved.unrotated_w,
        resolved.unrotated_h,
        resolved.rotation_deg,
    );
    let rot_w_pt = rot_w.min(MAX_DRAWING_EXTENT_PT);
    let rot_h_pt = rot_h.min(MAX_DRAWING_EXTENT_PT);
    let effect_extent = DrawingWrapPaddingPt {
        top: resolved.eff_top,
        right: resolved.eff_right,
        bottom: resolved.eff_bottom,
        left: resolved.eff_left,
    };

    let local_rect = Rect::new(0.0, 0.0, resolved.unrotated_w, resolved.unrotated_h);
    let vector_path = resolved.shape_spec.as_ref().and_then(|spec| {
        build_shape_bez_path(
            spec,
            local_rect,
            resolved.rotation_deg,
            resolved.flip_h,
            resolved.flip_v,
        )
    });

    let drawing = DrawingBox {
        node_id: drawing_el.id,
        part_id: part_id.clone(),
        embed_rel_id: resolved.embed_rel_id,
        rect: local_rect,
        rotation_deg: resolved.rotation_deg,
        flip_h: resolved.flip_h,
        flip_v: resolved.flip_v,
        opacity: resolved.opacity,
        crop: resolved.crop,
        vector_path,
        fill_color: resolved.fill_color,
        stroke_color: resolved.stroke_color,
        stroke_width_pt: resolved.stroke_width_pt,
        textbox_blocks: resolved.textbox_blocks,
        image_effects: resolved.image_effects,
        stroke_dash: resolved.stroke_dash,
        linked_txbx_id: resolved.linked_txbx_id,
        linked_txbx_seq: resolved.linked_txbx_seq,
        has_overflow: resolved.has_overflow,
        diagram_shapes: resolved.diagram_shapes,
        attachment_card: resolved.attachment_card,
        shape_fill: resolved.shape_fill,
        text_warp: resolved.text_warp,
    };

    Some(ParsedAnchoredDrawing {
        node_id: drawing_el.id,
        rel_h,
        coord_h,
        rel_v,
        coord_v,
        behind_doc,
        allow_overlap,
        layout_in_cell,
        wrap_kind,
        wrap_text,
        wrap_dist,
        norm_polygon,
        unrotated_w_pt: resolved.unrotated_w,
        unrotated_h_pt: resolved.unrotated_h,
        rot_w_pt,
        rot_h_pt,
        effect_extent,
        drawing,
    })
}

/// Resolves a [`ParsedAnchoredDrawing`] against concrete page/margin/column/line rects.
pub(crate) fn resolve_anchor_placement(
    parsed: &ParsedAnchoredDrawing,
    ctx: AnchorResolveCtx,
    compat: &CompatibilityProfile,
) -> (AnchorPlacement, Option<WrapObstacle>) {
    let x0 = resolve_coord_h(parsed, &ctx);
    let mut y0 = resolve_coord_v(parsed, &ctx);

    let clamp_to_body_margins = !ctx.in_header_footer
        && matches!(
            parsed.rel_v,
            DrawingAnchorRelV::Paragraph | DrawingAnchorRelV::Line
        );
    if parsed.wrap_kind != DrawingWrapKind::None && clamp_to_body_margins {
        if compat.applies(CompatibilityRule::WrappedAnchorsStayBelowTopMargin) {
            y0 = y0.max(ctx.margin_rect.y0);
        }
        if compat.applies(CompatibilityRule::WrappedAnchorsEndAtBottomMargin) {
            let max_y0 = (ctx.margin_rect.y1 - parsed.rot_h_pt - parsed.effect_extent.bottom)
                .max(ctx.margin_rect.y0);
            y0 = y0.min(max_y0);
        }
    }

    let rot_rect = Rect::new(x0, y0, x0 + parsed.rot_w_pt, y0 + parsed.rot_h_pt);
    let aabb_rect = Rect::new(
        rot_rect.x0 - parsed.effect_extent.left,
        rot_rect.y0 - parsed.effect_extent.top,
        rot_rect.x1 + parsed.effect_extent.right,
        rot_rect.y1 + parsed.effect_extent.bottom,
    );
    let center = rot_rect.center();
    let box_rect = Rect::new(
        center.x - 0.5 * parsed.unrotated_w_pt,
        center.y - 0.5 * parsed.unrotated_h_pt,
        center.x + 0.5 * parsed.unrotated_w_pt,
        center.y + 0.5 * parsed.unrotated_h_pt,
    );

    let mut drawing = parsed.drawing.clone();
    let dx = box_rect.x0 - drawing.rect.x0;
    let dy = box_rect.y0 - drawing.rect.y0;
    drawing.rect = box_rect;
    if let Some(vp) = &mut drawing.vector_path {
        vp.apply_affine(Affine::translate((dx, dy)));
    }
    if !drawing.textbox_blocks.is_empty() {
        let mut tbx: Vec<BlockBox> = drawing.textbox_blocks.iter().cloned().collect();
        crate::section::shift_blocks_xy(&mut tbx, dx, dy);
        drawing.textbox_blocks = Arc::from(tbx);
    }
    if !drawing.diagram_shapes.is_empty() {
        let mut shapes: Vec<DiagramShapeBox> = drawing.diagram_shapes.to_vec();
        shift_diagram_shapes(&mut shapes, dx, dy);
        drawing.diagram_shapes = Arc::from(shapes);
    }

    let polygon_pt: Vec<Point> = parsed
        .norm_polygon
        .iter()
        .map(|p| {
            Point::new(
                aabb_rect.x0 + p.x * aabb_rect.width(),
                aabb_rect.y0 + p.y * aabb_rect.height(),
            )
        })
        .collect();
    let poly_arc: Arc<[Point]> = Arc::from(polygon_pt);

    let obstacle = if parsed.wrap_kind != DrawingWrapKind::None {
        Some(WrapObstacle {
            outer_rect: Rect::new(
                aabb_rect.x0 - parsed.wrap_dist.left,
                aabb_rect.y0 - parsed.wrap_dist.top,
                aabb_rect.x1 + parsed.wrap_dist.right,
                aabb_rect.y1 + parsed.wrap_dist.bottom,
            ),
            wrap_kind: parsed.wrap_kind,
            wrap_text: parsed.wrap_text,
            dist: parsed.wrap_dist,
            polygon_pt: Arc::clone(&poly_arc),
        })
    } else {
        None
    };

    let placement = AnchorPlacement {
        node_id: parsed.node_id,
        rect: aabb_rect,
        behind_doc: parsed.behind_doc,
        allow_overlap: parsed.allow_overlap,
        wrap_polygon_pt: poly_arc,
        drawing: Some(Arc::new(drawing)),
    };
    (placement, obstacle)
}

/// Computes available horizontal `[seg_x0, seg_x1]` line intervals in `col_x0..col_x1` at `[y0, y1]`.
pub(crate) fn available_segments_for_band(
    col_x0: f64,
    col_x1: f64,
    y0: f64,
    y1: f64,
    obstacles: &[WrapObstacle],
    compat: &CompatibilityProfile,
) -> Vec<(f64, f64)> {
    let mut blocked: Vec<(f64, f64)> = Vec::new();
    for obs in obstacles {
        if obs.wrap_kind == DrawingWrapKind::None {
            continue;
        }
        if y1 <= obs.outer_rect.y0 + 1e-4 || y0 >= obs.outer_rect.y1 - 1e-4 {
            continue;
        }
        collect_blocked_for_obstacle(col_x0, col_x1, y0, y1, obs, compat, &mut blocked);
    }
    if blocked.is_empty() {
        return vec![(col_x0, col_x1)];
    }
    blocked.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));

    let mut available = vec![(col_x0, col_x1)];
    for (bx0, bx1) in merge_intervals(blocked) {
        let mut next = Vec::with_capacity(available.len() + 1);
        for (sx0, sx1) in available {
            if bx1 <= sx0 + 1e-4 || bx0 >= sx1 - 1e-4 {
                next.push((sx0, sx1));
            } else {
                if bx0 > sx0 + 1.0 {
                    next.push((sx0, bx0));
                }
                if bx1 < sx1 - 1.0 {
                    next.push((bx1, sx1));
                }
            }
        }
        available = next;
    }
    available
}

/// Returns the nearest bottom Y strictly below `y0` among active overlapping obstacles.
pub(crate) fn next_obstacle_clear_y(y0: f64, y1: f64, obstacles: &[WrapObstacle]) -> Option<f64> {
    let mut min_next: Option<f64> = None;
    for obs in obstacles {
        if obs.wrap_kind == DrawingWrapKind::None {
            continue;
        }
        if y1 > obs.outer_rect.y0 + 1e-4 && y0 < obs.outer_rect.y1 - 1e-4 {
            let clear = obs.outer_rect.y1;
            if clear > y0 + 0.1 {
                min_next = Some(min_next.map_or(clear, |prev| prev.min(clear)));
            }
        }
    }
    min_next
}

fn collect_blocked_for_obstacle(
    col_x0: f64,
    col_x1: f64,
    y0: f64,
    y1: f64,
    obs: &WrapObstacle,
    compat: &CompatibilityProfile,
    out: &mut Vec<(f64, f64)>,
) {
    let raw_spans: Vec<(f64, f64)> = match obs.wrap_kind {
        DrawingWrapKind::None => return,
        DrawingWrapKind::TopAndBottom => {
            out.push((col_x0, col_x1));
            return;
        }
        DrawingWrapKind::Square => vec![(obs.outer_rect.x0, obs.outer_rect.x1)],
        DrawingWrapKind::Tight => {
            if obs.polygon_pt.len() >= 3 {
                let mut spans = polygon_band_intervals(&obs.polygon_pt, y0, y1);
                if spans.is_empty() {
                    vec![(obs.outer_rect.x0, obs.outer_rect.x1)]
                } else {
                    let min_x = spans.iter().map(|s| s.0).fold(f64::INFINITY, f64::min);
                    let max_x = spans.iter().map(|s| s.1).fold(f64::NEG_INFINITY, f64::max);
                    spans.clear();
                    spans.push((min_x - obs.dist.left, max_x + obs.dist.right));
                    spans
                }
            } else {
                vec![(obs.outer_rect.x0, obs.outer_rect.x1)]
            }
        }
        DrawingWrapKind::Through => {
            if obs.polygon_pt.len() >= 3 {
                let spans = polygon_band_intervals(&obs.polygon_pt, y0, y1);
                if spans.is_empty() {
                    vec![(obs.outer_rect.x0, obs.outer_rect.x1)]
                } else {
                    merge_intervals(
                        spans
                            .into_iter()
                            .map(|(a, b)| (a - obs.dist.left, b + obs.dist.right))
                            .collect(),
                    )
                }
            } else {
                vec![(obs.outer_rect.x0, obs.outer_rect.x1)]
            }
        }
    };

    if raw_spans.is_empty() {
        return;
    }
    let min_l = raw_spans.iter().map(|s| s.0).fold(f64::INFINITY, f64::min);
    let max_r = raw_spans
        .iter()
        .map(|s| s.1)
        .fold(f64::NEG_INFINITY, f64::max);

    match obs.wrap_text {
        DrawingWrapText::BothSides => out.extend(raw_spans),
        DrawingWrapText::Left => out.push((min_l, col_x1)),
        DrawingWrapText::Right => out.push((col_x0, max_r)),
        DrawingWrapText::Largest => {
            let left_w = (min_l - col_x0).max(0.0);
            let right_w = (col_x1 - max_r).max(0.0);
            let pick_left = if (left_w - right_w).abs() < 0.01 {
                compat.applies(CompatibilityRule::LargestWrapTieLeft)
            } else {
                left_w > right_w
            };
            if pick_left {
                out.push((min_l, col_x1));
            } else {
                out.push((col_x0, max_r));
            }
        }
    }
}

fn polygon_band_intervals(poly: &[Point], y0: f64, y1: f64) -> Vec<(f64, f64)> {
    let band_h = (y1 - y0).max(0.5);
    let eps = (band_h * 0.05).min(0.25);
    let ys = [y0 + eps, y0 + 0.5 * band_h, y1 - eps];
    let mut intervals = Vec::new();
    for y in ys {
        let mut xs = Vec::new();
        for idx in 0..poly.len() {
            let p0 = poly[idx];
            let p1 = poly[(idx + 1) % poly.len()];
            let crosses = (p0.y <= y && p1.y > y) || (p1.y <= y && p0.y > y);
            if crosses && (p1.y - p0.y).abs() > 1e-9 {
                let x = p0.x + (y - p0.y) * (p1.x - p0.x) / (p1.y - p0.y);
                xs.push(x);
            }
        }
        xs.sort_by(f64::total_cmp);
        for pair in xs.as_chunks::<2>().0 {
            if pair[1] > pair[0] + 1e-4 {
                intervals.push((pair[0], pair[1]));
            }
        }
    }
    merge_intervals(intervals)
}

fn merge_intervals(mut intervals: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    if intervals.is_empty() {
        return intervals;
    }
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut merged = Vec::with_capacity(intervals.len());
    let mut cur = intervals[0];
    for &(a, b) in &intervals[1..] {
        if a <= cur.1 + 1e-4 {
            cur.1 = cur.1.max(b);
        } else {
            merged.push(cur);
            cur = (a, b);
        }
    }
    merged.push(cur);
    merged
}

struct CommonDrawingSpec<'a> {
    unrotated_w: f64,
    unrotated_h: f64,
    eff_left: f64,
    eff_top: f64,
    eff_right: f64,
    eff_bottom: f64,
    rotation_deg: f64,
    flip_h: bool,
    flip_v: bool,
    opacity: f32,
    crop: CropRectFraction,
    embed_rel_id: Option<Arc<str>>,
    shape_spec: Option<ShapeSpec<'a>>,
    fill_color: Option<RgbColor>,
    shape_fill: Option<Box<ShapeFill>>,
    stroke_color: Option<RgbColor>,
    stroke_width_pt: f64,
    stroke_dash: ShapeStrokeDash,
    textbox_blocks: Arc<[BlockBox]>,
    linked_txbx_id: Option<u32>,
    linked_txbx_seq: Option<u32>,
    has_overflow: bool,
    image_effects: Option<ImageEffectsSpec>,
    diagram_shapes: Arc<[DiagramShapeBox]>,
    attachment_card: Option<Arc<InlineAttachmentCard>>,
    text_warp: Option<Arc<TextWarpSpec>>,
}

struct ShapeSpec<'a> {
    preset: Option<String>,
    adjustments: Vec<(String, f64)>,
    cust_geom: Option<&'a OoxmlElement>,
}

fn resolve_common_drawing<'a>(
    drawing_id: NodeId,
    container: &'a OoxmlElement,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
    theme: &ThemeCatalog,
    opts: DrawingResolveOptions<'_, '_>,
) -> Option<CommonDrawingSpec<'a>> {
    let mut cx_emu = attr_opt_i64(find_child_local(container, "extent"), "cx");
    let mut cy_emu = attr_opt_i64(find_child_local(container, "extent"), "cy");

    let (eff_left, eff_top, eff_right, eff_bottom) =
        parse_effect_extent(find_child_local(container, "effectExtent"));

    let wpc_el = find_descendant_named(container, "wpc");
    let wgp_el = if wpc_el.is_none() {
        find_descendant_named(container, "wgp")
    } else {
        None
    };
    let is_composite = wpc_el.is_some() || wgp_el.is_some();

    let sp_pr = if is_composite {
        None
    } else {
        find_descendant_named(container, "spPr")
    };
    let xfrm = sp_pr.and_then(|sp| find_child_local(sp, "xfrm"));
    if cx_emu.is_none() || cy_emu.is_none() {
        let ext = xfrm.and_then(|x| find_child_local(x, "ext")).or_else(|| {
            wgp_el
                .and_then(|g| find_child_local(g, "grpSpPr"))
                .and_then(|gp| find_child_local(gp, "xfrm"))
                .and_then(|x| find_child_local(x, "ext"))
        });
        if cx_emu.is_none() {
            cx_emu = attr_opt_i64(ext, "cx");
        }
        if cy_emu.is_none() {
            cy_emu = attr_opt_i64(ext, "cy");
        }
    }

    let rotation_deg = xfrm
        .and_then(|x| attr_opt_i64(Some(x), "rot"))
        .map_or(0.0, |v| {
            let deg = Angle60k(v as i32).to_degrees();
            if deg.is_finite() { deg } else { 0.0 }
        });
    let flip_h = xfrm.is_some_and(|x| attr_bool(x, "flipH"));
    let flip_v = xfrm.is_some_and(|x| attr_bool(x, "flipV"));

    let blip_fill = if is_composite {
        None
    } else {
        find_descendant_named(container, "blipFill")
    };
    let blip = blip_fill.and_then(|bf| find_child_local(bf, "blip"));
    let src_rect = blip_fill.and_then(|bf| find_child_local(bf, "srcRect"));
    let crop = parse_src_rect(src_rect);
    let opacity = parse_blip_opacity(blip);
    let image_effects = blip.and_then(|b| {
        let parsed = read_drawing_effects(b);
        (!parsed.is_identity()).then_some(parsed)
    });

    let (embed_rel_id, natural_media_pt) = resolve_blip_and_media(
        blip,
        part_id,
        pkg,
        opts.preprobed_media,
        opts.strict_sandbox_media,
    );
    let (unrotated_w, unrotated_h) =
        resolve_extent_dimensions(cx_emu, cy_emu, natural_media_pt, crop);

    let style_el = if is_composite {
        None
    } else {
        find_descendant_named(container, "wsp").and_then(|wsp| find_child_local(wsp, "style"))
    };
    let (fill_color, shape_fill, stroke_color, stroke_width_pt, stroke_dash) = sp_pr.map_or(
        (None, None, None, 0.0, ShapeStrokeDash::Solid),
        |sp| resolve_fill_and_stroke_styled(sp, style_el, part_id, theme),
    );

    let shape_spec = sp_pr.and_then(parse_shape_spec);
    let (linked_txbx_id, linked_txbx_seq) = resolve_linked_textbox_meta(container, part_id, pkg);

    let body_pr_for_warp = if is_composite {
        None
    } else {
        find_descendant_named(container, "wsp")
            .and_then(|wsp| find_child_local(wsp, "bodyPr"))
            .or_else(|| find_descendant_named(container, "bodyPr"))
    };
    let text_warp = body_pr_for_warp.and_then(parse_prst_tx_warp).map(Arc::new);

    let (textbox_blocks, has_overflow) = if is_composite {
        (Arc::from([]), false)
    } else {
        let (blocks, overflow) = resolve_textbox_blocks(
            container,
            unrotated_w,
            unrotated_h,
            opts.textbox_depth,
            opts.layout_tbx,
        );
        if blocks.is_empty() {
            resolve_dml_txbody_blocks(
                container,
                part_id,
                drawing_id,
                unrotated_w,
                unrotated_h,
                theme,
                opts.measurer,
            )
        } else {
            (blocks, overflow)
        }
    };
    let diagram_shapes = if is_composite {
        resolve_composite_vector_shapes(
            wpc_el,
            wgp_el,
            CompositeCtx {
                part_id,
                theme,
                measurer: opts.measurer,
            },
            unrotated_w,
            unrotated_h,
        )
    } else if let (Some(pkg_ref), Some(chart_el)) =
        (pkg, find_descendant_named(container, "chart"))
    {
        crate::chart::resolve_chart_diagram_shapes(
            pkg_ref,
            part_id,
            drawing_id,
            chart_el,
            Rect::new(0.0, 0.0, unrotated_w, unrotated_h),
            theme,
            opts.measurer,
        )
    } else {
        resolve_smartart_diagram_shapes(
            pkg,
            part_id,
            drawing_id,
            Rect::new(0.0, 0.0, unrotated_w, unrotated_h),
            theme,
            opts.measurer,
        )
    };
    let attachment_card = resolve_drawing_attachment_card(
        pkg,
        part_id,
        drawing_id,
        Rect::new(0.0, 0.0, unrotated_w, unrotated_h),
        opts.measurer,
    );

    Some(CommonDrawingSpec {
        unrotated_w,
        unrotated_h,
        eff_left,
        eff_top,
        eff_right,
        eff_bottom,
        rotation_deg,
        flip_h,
        flip_v,
        opacity,
        crop,
        embed_rel_id,
        shape_spec,
        fill_color,
        shape_fill,
        stroke_color,
        stroke_width_pt,
        stroke_dash,
        textbox_blocks,
        linked_txbx_id,
        linked_txbx_seq,
        has_overflow,
        image_effects,
        diagram_shapes,
        attachment_card,
        text_warp,
    })
}

#[derive(Clone, Copy)]
struct CompositeTransform {
    off_x: f64,
    off_y: f64,
    scale_x: f64,
    scale_y: f64,
}

impl Default for CompositeTransform {
    fn default() -> Self {
        Self {
            off_x: 0.0,
            off_y: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
        }
    }
}

#[derive(Clone, Copy)]
struct CompositeCtx<'a> {
    part_id: &'a PartId,
    theme: &'a ThemeCatalog,
    measurer: Option<&'a dyn TextMeasurer>,
}

fn resolve_composite_vector_shapes(
    wpc_el: Option<&OoxmlElement>,
    wgp_el: Option<&OoxmlElement>,
    ctx: CompositeCtx<'_>,
    canvas_w_pt: f64,
    canvas_h_pt: f64,
) -> Arc<[DiagramShapeBox]> {
    let mut out = Vec::new();
    let root_tx = CompositeTransform::default();

    if let Some(wpc) = wpc_el {
        let bg_fill = find_child_local(wpc, "bg").and_then(|bg| {
            if find_child_local(bg, "noFill").is_some() {
                None
            } else {
                find_child_local(bg, "solidFill").and_then(|sf| resolve_drawingml_color(sf, ctx.theme))
            }
        });
        let (_, _, whole_stroke, whole_stroke_w, whole_dash) = find_child_local(wpc, "whole").map_or(
            (None, None, None, 0.0, ShapeStrokeDash::Solid),
            |whole| resolve_fill_and_stroke_full(whole, ctx.part_id, ctx.theme),
        );
        if bg_fill.is_some() || (whole_stroke.is_some() && whole_stroke_w > 0.0) {
            out.push(DiagramShapeBox {
                rect: Rect::new(0.0, 0.0, canvas_w_pt.max(0.0), canvas_h_pt.max(0.0)),
                vector_path: None,
                fill_color: bg_fill,
                stroke_color: whole_stroke,
                stroke_width_pt: whole_stroke_w,
                stroke_dash: whole_dash,
                runs: Vec::new(),
                image: None,
                shape_fill: None,
                text_warp: None,
            });
        }
        collect_composite_child_shapes(wpc, root_tx, 0, ctx, &mut out);
    } else if let Some(wgp) = wgp_el {
        collect_wgp_shapes(wgp, root_tx, true, 0, ctx, &mut out);
    }

    Arc::from(out)
}

fn collect_composite_child_shapes(
    parent: &OoxmlElement,
    tx: CompositeTransform,
    depth: usize,
    ctx: CompositeCtx<'_>,
    out: &mut Vec<DiagramShapeBox>,
) {
    if depth >= MAX_COMPOSITE_DEPTH || out.len() >= MAX_COMPOSITE_SHAPES {
        return;
    }
    for child in &parent.children {
        if out.len() >= MAX_COMPOSITE_SHAPES {
            break;
        }
        let OoxmlNode::Element(ce) = child else {
            continue;
        };
        match ce.local_name.as_ref() {
            "wsp" => {
                resolve_composite_wsp_into(ce, tx, ctx, out);
            }
            "pic" => {
                if let Some(pic_shape) = resolve_composite_pic(ce, ctx.part_id, tx, ctx.theme) {
                    out.push(pic_shape);
                }
            }
            "wgp" => {
                collect_wgp_shapes(ce, tx, false, depth + 1, ctx, out);
            }
            _ => {}
        }
    }
}

fn collect_wgp_shapes(
    wgp: &OoxmlElement,
    parent: CompositeTransform,
    is_root_group: bool,
    depth: usize,
    ctx: CompositeCtx<'_>,
    out: &mut Vec<DiagramShapeBox>,
) {
    if depth >= MAX_COMPOSITE_DEPTH || out.len() >= MAX_COMPOSITE_SHAPES {
        return;
    }
    let xfrm = find_child_local(wgp, "grpSpPr").and_then(|gp| find_child_local(gp, "xfrm"));
    let off = xfrm.and_then(|x| find_child_local(x, "off"));
    let ext = xfrm.and_then(|x| find_child_local(x, "ext"));
    let ch_off = xfrm.and_then(|x| find_child_local(x, "chOff"));
    let ch_ext = xfrm.and_then(|x| find_child_local(x, "chExt"));

    let x = attr_opt_i64(off, "x").unwrap_or(0) as f64;
    let y = attr_opt_i64(off, "y").unwrap_or(0) as f64;
    let cx = attr_opt_i64(ext, "cx").unwrap_or(0);
    let cy = attr_opt_i64(ext, "cy").unwrap_or(0);
    let chx = attr_opt_i64(ch_off, "x").unwrap_or(0) as f64;
    let chy = attr_opt_i64(ch_off, "y").unwrap_or(0) as f64;
    let chcx = attr_opt_i64(ch_ext, "cx").unwrap_or(0);
    let chcy = attr_opt_i64(ch_ext, "cy").unwrap_or(0);

    let gx = if is_root_group {
        parent.off_x
    } else {
        parent.off_x + x * parent.scale_x
    };
    let gy = if is_root_group {
        parent.off_y
    } else {
        parent.off_y + y * parent.scale_y
    };
    let gsx = if cx > 0 && chcx > 0 {
        (cx as f64 / chcx as f64) * parent.scale_x
    } else {
        parent.scale_x
    };
    let gsy = if cy > 0 && chcy > 0 {
        (cy as f64 / chcy as f64) * parent.scale_y
    } else {
        parent.scale_y
    };
    let child_tx = CompositeTransform {
        off_x: gx - chx * gsx,
        off_y: gy - chy * gsy,
        scale_x: gsx,
        scale_y: gsy,
    };

    collect_composite_child_shapes(wgp, child_tx, depth, ctx, out);
}

fn resolve_composite_pic(
    pic: &OoxmlElement,
    part_id: &PartId,
    tx: CompositeTransform,
    theme: &ThemeCatalog,
) -> Option<DiagramShapeBox> {
    let sp_pr = find_child_local(pic, "spPr")?;
    let xfrm = find_child_local(sp_pr, "xfrm")?;
    let off = find_child_local(xfrm, "off")?;
    let ext = find_child_local(xfrm, "ext")?;

    let x = attr_opt_i64(Some(off), "x")? as f64;
    let y = attr_opt_i64(Some(off), "y")? as f64;
    let cx = attr_opt_i64(Some(ext), "cx")?.max(0) as f64;
    let cy = attr_opt_i64(Some(ext), "cy")?.max(0) as f64;

    let x_pt = (tx.off_x + x * tx.scale_x) / EMU_PER_PT;
    let y_pt = (tx.off_y + y * tx.scale_y) / EMU_PER_PT;
    let w_pt = (cx * tx.scale_x) / EMU_PER_PT;
    let h_pt = (cy * tx.scale_y) / EMU_PER_PT;
    if !x_pt.is_finite() || !y_pt.is_finite() || w_pt <= 0.0 || h_pt <= 0.0 {
        return None;
    }

    let blip_fill = find_child_local(pic, "blipFill")?;
    let blip = find_child_local(blip_fill, "blip")?;
    let embed_rel_id = find_svg_blip_rel_id(blip)
        .map(Arc::<str>::from)
        .or_else(|| attr_str(blip, "embed").map(Arc::<str>::from))?;
    let crop = parse_src_rect(find_child_local(blip_fill, "srcRect"));
    let opacity = parse_blip_opacity(Some(blip));
    let image_effects = {
        let parsed = read_drawing_effects(blip);
        (!parsed.is_identity()).then_some(parsed)
    };

    let rotation_deg = attr_opt_i64(Some(xfrm), "rot").map_or(0.0, |v| {
        let deg = Angle60k(v as i32).to_degrees();
        if deg.is_finite() { deg } else { 0.0 }
    });
    let flip_h = attr_bool(xfrm, "flipH");
    let flip_v = attr_bool(xfrm, "flipV");
    let (fill_color, shape_fill, stroke_color, stroke_width_pt, stroke_dash) =
        resolve_fill_and_stroke_styled(sp_pr, find_child_local(pic, "style"), part_id, theme);

    Some(DiagramShapeBox {
        rect: Rect::new(x_pt, y_pt, x_pt + w_pt, y_pt + h_pt),
        vector_path: None,
        fill_color,
        stroke_color,
        stroke_width_pt,
        stroke_dash,
        runs: Vec::new(),
        image: Some(Box::new(DiagramShapeImage {
            embed_rel_id,
            crop,
            opacity,
            rotation_deg,
            flip_h,
            flip_v,
            image_effects,
        })),
        shape_fill,
        text_warp: None,
    })
}

#[derive(Clone, Copy)]
struct LineEndArrowSpec<'a> {
    kind: &'a str,
    width_mult: f64,
    len_mult: f64,
}

fn parse_line_end_arrow<'a>(ln: &'a OoxmlElement, local: &str) -> Option<LineEndArrowSpec<'a>> {
    let el = find_child_local(ln, local)?;
    let kind = attr_str(el, "type")?;
    if kind.eq_ignore_ascii_case("none") {
        return None;
    }
    let mult = |attr: &str| match attr_str(el, attr) {
        Some("sm") => 2.5,
        Some("lg") => 5.0,
        _ => 3.5,
    };
    Some(LineEndArrowSpec {
        kind,
        width_mult: mult("w"),
        len_mult: mult("len"),
    })
}

fn build_line_end_arrow_shape(
    tip: Point,
    dir_x: f64,
    dir_y: f64,
    spec: LineEndArrowSpec<'_>,
    stroke_color: RgbColor,
    stroke_width_pt: f64,
) -> (f64, DiagramShapeBox) {
    let base_sz = stroke_width_pt.max(1.2);
    let head_len = (base_sz * spec.len_mult).clamp(4.0, 18.0);
    let head_half_w = 0.5 * (base_sz * spec.width_mult).clamp(3.6, 18.0);
    let px = -dir_y * head_half_w;
    let py = dir_x * head_half_w;
    let base = Point::new(tip.x - dir_x * head_len, tip.y - dir_y * head_len);

    if spec.kind.eq_ignore_ascii_case("open") {
        let mut path = BezPath::new();
        path.move_to(Point::new(base.x + px, base.y + py));
        path.line_to(tip);
        path.line_to(Point::new(base.x - px, base.y - py));
        return (
            0.0,
            DiagramShapeBox {
                rect: path.bounding_box(),
                vector_path: Some(path),
                fill_color: None,
                stroke_color: Some(stroke_color),
                stroke_width_pt,
                stroke_dash: ShapeStrokeDash::Solid,
                runs: Vec::new(),
                image: None,
                shape_fill: None,
                text_warp: None,
            },
        );
    }

    if spec.kind.eq_ignore_ascii_case("oval") {
        let r = 0.5 * head_len.min(head_half_w * 2.0);
        let path = Ellipse::new(tip, (r, r), 0.0).to_path(0.25);
        return (
            0.0,
            DiagramShapeBox {
                rect: path.bounding_box(),
                vector_path: Some(path),
                fill_color: Some(stroke_color),
                stroke_color: None,
                stroke_width_pt: 0.0,
                stroke_dash: ShapeStrokeDash::Solid,
                runs: Vec::new(),
                image: None,
                shape_fill: None,
                text_warp: None,
            },
        );
    }

    let mut path = BezPath::new();
    if spec.kind.eq_ignore_ascii_case("diamond") {
        let mid = Point::new(tip.x - dir_x * head_len * 0.5, tip.y - dir_y * head_len * 0.5);
        path.move_to(tip);
        path.line_to(Point::new(mid.x + px, mid.y + py));
        path.line_to(base);
        path.line_to(Point::new(mid.x - px, mid.y - py));
        path.close_path();
        return (
            0.0,
            DiagramShapeBox {
                rect: path.bounding_box(),
                vector_path: Some(path),
                fill_color: Some(stroke_color),
                stroke_color: None,
                stroke_width_pt: 0.0,
                stroke_dash: ShapeStrokeDash::Solid,
                runs: Vec::new(),
                image: None,
                shape_fill: None,
                text_warp: None,
            },
        );
    }

    // "triangle", "stealth", "arrow", or any other filled arrowhead.
    path.move_to(tip);
    path.line_to(Point::new(base.x + px, base.y + py));
    if spec.kind.eq_ignore_ascii_case("stealth") {
        let notch = Point::new(tip.x - dir_x * head_len * 0.72, tip.y - dir_y * head_len * 0.72);
        path.line_to(notch);
    }
    path.line_to(Point::new(base.x - px, base.y - py));
    path.close_path();
    (
        head_len * 0.65,
        DiagramShapeBox {
            rect: path.bounding_box(),
            vector_path: Some(path),
            fill_color: Some(stroke_color),
            stroke_color: None,
            stroke_width_pt: 0.0,
            stroke_dash: ShapeStrokeDash::Solid,
            runs: Vec::new(),
            image: None,
            shape_fill: None,
            text_warp: None,
        },
    )
}

fn resolve_composite_wsp_into(
    wsp: &OoxmlElement,
    tx: CompositeTransform,
    ctx: CompositeCtx<'_>,
    out: &mut Vec<DiagramShapeBox>,
) {
    let Some(sp_pr) = find_child_local(wsp, "spPr") else {
        return;
    };
    let Some(xfrm) = find_child_local(sp_pr, "xfrm") else {
        return;
    };
    let Some(off) = find_child_local(xfrm, "off") else {
        return;
    };
    let Some(ext) = find_child_local(xfrm, "ext") else {
        return;
    };

    let (Some(x), Some(y), Some(cx), Some(cy)) = (
        attr_opt_i64(Some(off), "x").map(|v| v as f64),
        attr_opt_i64(Some(off), "y").map(|v| v as f64),
        attr_opt_i64(Some(ext), "cx").map(|v| v.max(0) as f64),
        attr_opt_i64(Some(ext), "cy").map(|v| v.max(0) as f64),
    ) else {
        return;
    };

    let x_pt = (tx.off_x + x * tx.scale_x) / EMU_PER_PT;
    let y_pt = (tx.off_y + y * tx.scale_y) / EMU_PER_PT;
    let w_pt = (cx * tx.scale_x) / EMU_PER_PT;
    let h_pt = (cy * tx.scale_y) / EMU_PER_PT;
    if !x_pt.is_finite() || !y_pt.is_finite() || w_pt <= 0.0 || h_pt <= 0.0 {
        return;
    }

    let child_rect = Rect::new(x_pt, y_pt, x_pt + w_pt, y_pt + h_pt);
    let rot_deg = attr_opt_i64(Some(xfrm), "rot").map_or(0.0, |v| {
        let deg = Angle60k(v as i32).to_degrees();
        if deg.is_finite() { deg } else { 0.0 }
    });
    let flip_h = attr_bool(xfrm, "flipH");
    let flip_v = attr_bool(xfrm, "flipV");

    let (fill_color, shape_fill, stroke_color, stroke_width_pt, stroke_dash) =
        resolve_fill_and_stroke_styled(sp_pr, find_child_local(wsp, "style"), ctx.part_id, ctx.theme);
    let txbx_content = find_child_local(wsp, "txbx")
        .and_then(|t| find_child_local(t, "txbxContent"));
    if fill_color.is_none()
        && shape_fill.is_none()
        && (stroke_color.is_none() || stroke_width_pt <= 0.0)
        && txbx_content.is_none()
    {
        return;
    }

    let shape_spec = parse_shape_spec(sp_pr);
    let is_line_connector = shape_spec
        .as_ref()
        .and_then(|s| s.preset.as_deref())
        .is_some_and(|p| matches!(p, "line" | "straightConnector1"));
    let mut vector_path = shape_spec
        .as_ref()
        .and_then(|spec| build_shape_bez_path(spec, child_rect, rot_deg, flip_h, flip_v));

    let mut arrow_heads = Vec::new();
    if is_line_connector
        && let (Some(sc), Some(ln), Some(vp)) = (
            stroke_color,
            find_child_local(sp_pr, "ln"),
            vector_path.as_ref(),
        )
        && stroke_width_pt > 0.0
    {
        let els = vp.elements();
        if let (Some(kurbo::PathEl::MoveTo(mut p0)), Some(kurbo::PathEl::LineTo(mut p1))) =
            (els.first().copied(), els.get(1).copied())
        {
            let dx = p1.x - p0.x;
            let dy = p1.y - p0.y;
            let len = (dx * dx + dy * dy).sqrt();
            if len.is_finite() && len > 1e-3 {
                let ux = dx / len;
                let uy = dy / len;
                if let Some(head_spec) = parse_line_end_arrow(ln, "headEnd") {
                    let (trim, arrow_box) = build_line_end_arrow_shape(
                        p0,
                        -ux,
                        -uy,
                        head_spec,
                        sc,
                        stroke_width_pt,
                    );
                    if trim > 0.0 && trim < len * 0.45 {
                        p0 = Point::new(p0.x + ux * trim, p0.y + uy * trim);
                    }
                    arrow_heads.push(arrow_box);
                }
                if let Some(tail_spec) = parse_line_end_arrow(ln, "tailEnd") {
                    let (trim, arrow_box) = build_line_end_arrow_shape(
                        p1,
                        ux,
                        uy,
                        tail_spec,
                        sc,
                        stroke_width_pt,
                    );
                    if trim > 0.0 && trim < len * 0.45 {
                        p1 = Point::new(p1.x - ux * trim, p1.y - uy * trim);
                    }
                    arrow_heads.push(arrow_box);
                }
                let mut trimmed = BezPath::new();
                trimmed.move_to(p0);
                trimmed.line_to(p1);
                vector_path = Some(trimmed);
            }
        }
    }

    let runs = match (txbx_content, ctx.measurer) {
        (Some(content), Some(measurer)) => {
            extract_wsp_txbx_runs(wsp, content, child_rect, ctx.part_id, measurer)
        }
        _ => Vec::new(),
    };

    let text_warp = find_child_local(wsp, "bodyPr")
        .and_then(parse_prst_tx_warp)
        .map(Arc::new);

    out.push(DiagramShapeBox {
        rect: child_rect,
        vector_path,
        fill_color,
        stroke_color,
        stroke_width_pt,
        stroke_dash,
        runs,
        image: None,
        shape_fill,
        text_warp,
    });
    for head in arrow_heads {
        if out.len() >= MAX_COMPOSITE_SHAPES {
            break;
        }
        out.push(head);
    }
}

struct WspParaStyle {
    text: String,
    font_size_pt: f32,
    bold: bool,
    color: RgbColor,
    align: char,
    indent_left_pt: f64,
    indent_right_pt: f64,
    first_line_pt: f64,
}

fn parse_twips_f64_opt(el: &OoxmlElement, attr: &str) -> Option<f64> {
    attr_str(el, attr)
        .and_then(crate::cascade::parse_twips_measure)
        .map(|tw| f64::from(tw) / 20.0)
}

fn extract_wsp_txbx_runs(
    wsp: &OoxmlElement,
    content: &OoxmlElement,
    box_rect: Rect,
    part_id: &PartId,
    measurer: &dyn TextMeasurer,
) -> Vec<PositionedRun> {
    let body_pr = find_child_local(wsp, "bodyPr");
    let ins_l = attr_opt_i64(body_pr, "lIns").map_or(7.2, |v| (v.max(0) as f64) / EMU_PER_PT);
    let ins_r = attr_opt_i64(body_pr, "rIns").map_or(7.2, |v| (v.max(0) as f64) / EMU_PER_PT);
    let ins_t = attr_opt_i64(body_pr, "tIns").map_or(3.6, |v| (v.max(0) as f64) / EMU_PER_PT);
    let ins_b = attr_opt_i64(body_pr, "bIns").map_or(3.6, |v| (v.max(0) as f64) / EMU_PER_PT);
    let v_anchor = attr_str(body_pr.unwrap_or(wsp), "anchor").unwrap_or("t");
    let wrap_w = (box_rect.width() - ins_l - ins_r).max(12.0);
    let avail_h = (box_rect.height() - ins_t - ins_b).max(8.0);

    let mut paras = Vec::new();
    collect_wsp_paragraphs(content, 0, &mut paras);
    let mut laid_lines = Vec::new();
    for para in paras.into_iter().take(64) {
        let p = extract_wsp_para_text_and_style(para);
        if p.text.is_empty() {
            continue;
        }
        let line0_left = (p.indent_left_pt + p.first_line_pt).max(0.0);
        let cont_left = p.indent_left_pt.max(0.0);
        let right_ind = p.indent_right_pt.max(0.0);
        let line_wrap_w = (wrap_w - cont_left.max(line0_left) - right_ind).max(12.0);
        let lines = wrap_wsp_text_lines(
            measurer,
            &p.text,
            f64::from(p.font_size_pt),
            p.bold,
            line_wrap_w,
        );
        for (line_idx, line_str) in lines.into_iter().enumerate() {
            if let Some(shaped) = crate::smartart::shape_text_line(
                measurer,
                &line_str,
                f64::from(p.font_size_pt),
                p.bold,
            ) {
                let eff_left = if line_idx == 0 { line0_left } else { cont_left };
                laid_lines.push((
                    line_str,
                    shaped,
                    p.font_size_pt,
                    p.bold,
                    p.color,
                    p.align,
                    eff_left,
                    right_ind,
                ));
            }
        }
    }
    if laid_lines.is_empty() {
        return Vec::new();
    }

    let total_h: f64 = laid_lines
        .iter()
        .map(|(_, _, sz, _, _, _, _, _)| f64::from(*sz) * 1.2)
        .sum();
    let mut y = match v_anchor {
        "ctr" => box_rect.y0 + ins_t + ((avail_h - total_h) * 0.5).max(0.0),
        "b" => box_rect.y1 - ins_b - total_h.min(avail_h),
        _ => box_rect.y0 + ins_t,
    };
    let mut out = Vec::with_capacity(laid_lines.len());
    for (line_str, shaped, sz, bold, color, align, eff_left, right_ind) in laid_lines {
        let line_h = f64::from(sz) * 1.2;
        if y + f64::from(sz) * 0.5 > box_rect.y1 + 2.0 {
            break;
        }
        let baseline_y = y + f64::from(sz) * 0.85;
        let line_x0 = box_rect.x0 + ins_l + eff_left;
        let line_avail = (wrap_w - eff_left - right_ind).max(12.0);
        let x0 = match align {
            'c' => line_x0 + ((line_avail - shaped.width_pt) * 0.5).max(0.0),
            'r' => (box_rect.x1 - ins_r - right_ind - shaped.width_pt).max(line_x0),
            _ => line_x0,
        };
        out.push(build_card_positioned_run(
            &CardTextRunSpec {
                part_id,
                node_id: wsp.id,
                text: &line_str,
                x_pt: x0,
                baseline_y_pt: baseline_y,
                font_size_pt: sz,
                bold,
                color,
            },
            &shaped,
        ));
        y += line_h;
    }
    out
}

fn collect_wsp_paragraphs<'a>(parent: &'a OoxmlElement, depth: usize, out: &mut Vec<&'a OoxmlElement>) {
    if depth > 16 || out.len() >= 128 {
        return;
    }
    for child in &parent.children {
        let Some(el) = child.as_element() else {
            continue;
        };
        if el.is_wml("p") {
            out.push(el);
        } else if el.is_wml("sdt") || el.is_wml("sdtContent") {
            collect_wsp_paragraphs(el, depth + 1, out);
        }
    }
}

fn extract_wsp_para_text_and_style(para: &OoxmlElement) -> WspParaStyle {
    let p_pr = find_child_local(para, "pPr");
    let align = p_pr
        .and_then(|p| find_child_local(p, "jc"))
        .and_then(|jc| attr_str(jc, "val"))
        .map_or('l', |v| match v {
            "center" => 'c',
            "right" | "end" => 'r',
            _ => 'l',
        });
    let ind_el = p_pr.and_then(|p| find_child_local(p, "ind"));
    let indent_left_pt = ind_el
        .and_then(|ind| parse_twips_f64_opt(ind, "left").or_else(|| parse_twips_f64_opt(ind, "start")))
        .unwrap_or(0.0);
    let indent_right_pt = ind_el
        .and_then(|ind| parse_twips_f64_opt(ind, "right").or_else(|| parse_twips_f64_opt(ind, "end")))
        .unwrap_or(0.0);
    let first_line_pt = ind_el
        .and_then(|ind| {
            parse_twips_f64_opt(ind, "firstLine")
                .or_else(|| parse_twips_f64_opt(ind, "hanging").map(|v| -v))
        })
        .unwrap_or(0.0);
    let mut size_pt = p_pr
        .and_then(|p| find_child_local(p, "rPr"))
        .and_then(|r| find_child_local(r, "sz"))
        .and_then(|s| attr_opt_i64(Some(s), "val"))
        .filter(|&v| v > 0)
        .map_or(11.0_f32, |v| (v as f32) * 0.5);
    let mut bold = false;
    let mut color = RgbColor::new(0, 0, 0);
    let mut text = String::new();
    let mut styled = false;

    for child in &para.children {
        let Some(el) = child.as_element() else {
            continue;
        };
        let run_el = if el.is_wml("r") {
            Some(el.as_ref())
        } else {
            None
        };
        if let Some(r) = run_el {
            if !styled {
                styled = true;
                if let Some(rpr) = find_child_local(r, "rPr") {
                    if let Some(v) = find_child_local(rpr, "sz")
                        .and_then(|s| attr_opt_i64(Some(s), "val"))
                        .filter(|&v| v > 0)
                    {
                        size_pt = (v as f32) * 0.5;
                    }
                    bold = find_child_local(rpr, "b")
                        .is_some_and(|b| attr_str(b, "val") != Some("0") && attr_str(b, "val") != Some("false"));
                    if let Some(hex) = find_child_local(rpr, "color").and_then(|c| attr_str(c, "val"))
                        && let Some(rgb) = RgbColor::from_hex(hex)
                    {
                        color = rgb;
                    }
                }
            }
            for rc in &r.children {
                if let Some(re) = rc.as_element() {
                    if re.is_wml("t") {
                        for n in &re.children {
                            if let OoxmlNode::Text(t) = n {
                                text.push_str(&t.value);
                            }
                        }
                    } else if re.is_wml("tab") || re.is_wml("br") {
                        text.push(' ');
                    }
                }
            }
        }
    }
    WspParaStyle {
        text: text.trim().to_owned(),
        font_size_pt: size_pt.clamp(6.0, 72.0),
        bold,
        color,
        align,
        indent_left_pt,
        indent_right_pt,
        first_line_pt,
    }
}

fn wrap_wsp_text_lines(
    measurer: &dyn TextMeasurer,
    text: &str,
    size_pt: f64,
    bold: bool,
    max_width_pt: f64,
) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let cand = if cur.is_empty() {
            word.to_owned()
        } else {
            format!("{cur} {word}")
        };
        let fits = crate::smartart::shape_text_line(measurer, &cand, size_pt, bold)
            .is_some_and(|s| s.width_pt <= max_width_pt);
        if fits || cur.is_empty() {
            cur = cand;
        } else {
            lines.push(cur);
            cur = word.to_owned();
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

struct CardTextRunSpec<'a> {
    part_id: &'a PartId,
    node_id: NodeId,
    text: &'a str,
    x_pt: f64,
    baseline_y_pt: f64,
    font_size_pt: f32,
    bold: bool,
    color: RgbColor,
}

fn shape_card_text_line(
    measurer: &dyn TextMeasurer,
    text: &str,
    font_size_pt: f64,
    bold: bool,
) -> Option<rocx_fonts::ShapedRun> {
    let spec = FontFallbackSpec {
        ascii: Some("Calibri"),
        h_ansi: Some("Calibri"),
        east_asia: None,
        cs: Some("Calibri"),
        hint: None,
    };
    let opts = ShapingOptions {
        font_size_pt,
        char_scale_pct: 100.0,
        tracking_pt: 0.0,
        optional_ligatures: false,
        kerning_min_pt: None,
        bold,
        italic: false,
        small_caps: false,
        ..ShapingOptions::default()
    };
    measurer
        .shape_text(text, &spec, false, Script::Common, &opts)
        .ok()
}

fn build_card_positioned_run(
    spec: &CardTextRunSpec<'_>,
    shaped: &rocx_fonts::ShapedRun,
) -> PositionedRun {
    let mut pen_x = 0.0_f64;
    let mut glyphs = Vec::with_capacity(shaped.glyphs.len());
    for g in &shaped.glyphs {
        glyphs.push(GlyphPositionSlot {
            glyph_id: g.glyph_id,
            cluster_utf16: 0,
            x_pt: (spec.x_pt + pen_x + g.x_offset_pt) as f32,
            y_pt: (spec.baseline_y_pt + g.y_offset_pt) as f32,
            advance_pt: g.x_advance_pt as f32,
            utf16_len: 0,
        });
        pen_x += g.x_advance_pt;
    }
    let width_pt = if glyphs.is_empty() {
        shaped.width_pt
    } else {
        pen_x
    };
    let ascent_pt = shaped.ascent_pt.max(0.7 * f64::from(spec.font_size_pt));
    let descent_pt = shaped.descent_pt.max(0.18 * f64::from(spec.font_size_pt));
    PositionedRun {
        part_id: spec.part_id.clone(),
        paragraph_id: spec.node_id,
        utf16_start: 0,
        utf16_len: 0,
        is_rtl: false,
        x_pt: spec.x_pt,
        baseline_y_pt: spec.baseline_y_pt,
        width_pt,
        ascent_pt,
        descent_pt,
        font_key: shaped.font_key,
        font_size_pt: spec.font_size_pt,
        synthesis: shaped.synthesis,
        color: spec.color,
        underline: UnderlineStyle::None,
        underline_color: None,
        strike: false,
        double_strike: false,
        baseline_shift_pt: 0.0,
        vertical_align: VerticalAlign::Baseline,
        kind: PositionedRunKind::Text,
        revision_decoration: None,
        hyperlink_target: None,
        glyphs: Arc::from(glyphs),
        extras: PositionedRunExtras::pack(
            None,
            (!spec.text.is_empty()).then(|| Arc::new(spec.text.to_owned())),
            None,
        ),
        vertical_orientation: rocx_fonts::VerticalRunOrientation::Horizontal,
        emphasis_mark: rocx_contracts::EmphasisMark::None,
        legacy_effects: LegacyTextEffects::default(),
    }
}

fn shape_fitting_card_run(
    measurer: &dyn TextMeasurer,
    spec: CardTextRunSpec<'_>,
    max_width_pt: f64,
) -> Option<PositionedRun> {
    if spec.text.is_empty() || max_width_pt <= 4.0 {
        return None;
    }
    if let Some(full) =
        shape_card_text_line(measurer, spec.text, f64::from(spec.font_size_pt), spec.bold)
        && full.width_pt <= max_width_pt
    {
        return Some(build_card_positioned_run(&spec, &full));
    }
    let chars: Vec<char> = spec.text.chars().collect();
    let mut hi = chars.len();
    let mut lo = 1usize;
    let mut best: Option<rocx_fonts::ShapedRun> = None;
    while lo <= hi {
        let mid = lo + (hi - lo) / 2;
        let cand: String = chars[..mid].iter().collect();
        let candidate = format!("{cand}...");
        if let Some(shaped) = shape_card_text_line(
            measurer,
            &candidate,
            f64::from(spec.font_size_pt),
            spec.bold,
        ) && shaped.width_pt <= max_width_pt
        {
            best = Some(shaped);
            lo = mid + 1;
        } else {
            if mid == 0 {
                break;
            }
            hi = mid - 1;
        }
    }
    best.map(|s| build_card_positioned_run(&spec, &s))
}

fn shape_card_runs_from_summary(
    summary: &EmbeddedObjectSummary,
    rect: Rect,
    measurer: Option<&dyn TextMeasurer>,
) -> Arc<[PositionedRun]> {
    let Some(m) = measurer else {
        return Arc::from([]);
    };
    let mut runs = Vec::with_capacity(3);
    let badge_color = RgbColor::new(0xFF, 0xFF, 0xFF);
    if summary.kind == EmbeddedObjectKind::OleObject {
        let badge_x = rect.x0 + 50.0;
        let row2_y = rect.y0 + 35.0;
        let mut badge_end_x = badge_x;
        if let Some(r) = shape_fitting_card_run(
            m,
            CardTextRunSpec {
                part_id: &summary.part_id,
                node_id: summary.node_id,
                text: &summary.kind_badge,
                x_pt: badge_x,
                baseline_y_pt: row2_y,
                font_size_pt: 7.5,
                bold: true,
                color: badge_color,
            },
            48.0,
        ) {
            badge_end_x = r.x_pt + r.width_pt;
            runs.push(r);
        }
        let label_x = rect.x0 + 46.0;
        if let Some(r) = shape_fitting_card_run(
            m,
            CardTextRunSpec {
                part_id: &summary.part_id,
                node_id: summary.node_id,
                text: &summary.label,
                x_pt: label_x,
                baseline_y_pt: rect.y0 + 19.0,
                font_size_pt: 9.5,
                bold: true,
                color: RgbColor::new(0x0F, 0x17, 0x2A),
            },
            (rect.x1 - label_x - 10.0).max(24.0),
        ) {
            runs.push(r);
        }
        let sub_x = badge_end_x + 12.0;
        if let Some(r) = shape_fitting_card_run(
            m,
            CardTextRunSpec {
                part_id: &summary.part_id,
                node_id: summary.node_id,
                text: &summary.size_label,
                x_pt: sub_x,
                baseline_y_pt: row2_y,
                font_size_pt: 7.8,
                bold: false,
                color: RgbColor::new(0x47, 0x55, 0x69),
            },
            (rect.x1 - sub_x - 10.0).max(16.0),
        ) {
            runs.push(r);
        }
        return Arc::from(runs);
    }

    let strip_h = 26.0_f64.min(rect.height() * 0.48).max(20.0);
    let base_y = rect.y1 - strip_h * 0.32;
    let badge_x = rect.x0 + 14.0;
    let mut badge_end_x = badge_x;
    if let Some(r) = shape_fitting_card_run(
        m,
        CardTextRunSpec {
            part_id: &summary.part_id,
            node_id: summary.node_id,
            text: &summary.kind_badge,
            x_pt: badge_x,
            baseline_y_pt: base_y,
            font_size_pt: 7.5,
            bold: true,
            color: badge_color,
        },
        46.0,
    ) {
        badge_end_x = r.x_pt + r.width_pt;
        runs.push(r);
    }
    let reserve_sub = if rect.width() >= 155.0 { 58.0 } else { 10.0 };
    let label_x = badge_end_x + 12.0;
    if let Some(r) = shape_fitting_card_run(
        m,
        CardTextRunSpec {
            part_id: &summary.part_id,
            node_id: summary.node_id,
            text: &summary.label,
            x_pt: label_x,
            baseline_y_pt: base_y,
            font_size_pt: 8.5,
            bold: true,
            color: RgbColor::new(0xF8, 0xFA, 0xFC),
        },
        (rect.x1 - label_x - reserve_sub).max(20.0),
    ) {
        runs.push(r);
    }
    if rect.width() >= 155.0
        && let Some(sub_shaped) = shape_card_text_line(m, &summary.size_label, 7.5, false)
    {
        let sub_x = (rect.x1 - 10.0 - sub_shaped.width_pt).max(label_x + 24.0);
        if sub_x + sub_shaped.width_pt <= rect.x1 - 6.0 {
            runs.push(build_card_positioned_run(
                &CardTextRunSpec {
                    part_id: &summary.part_id,
                    node_id: summary.node_id,
                    text: &summary.size_label,
                    x_pt: sub_x,
                    baseline_y_pt: base_y,
                    font_size_pt: 7.5,
                    bold: false,
                    color: RgbColor::new(0xCB, 0xD5, 0xE1),
                },
                &sub_shaped,
            ));
        }
    }
    Arc::from(runs)
}

fn map_card_kind(kind: EmbeddedObjectKind) -> AttachmentCardKind {
    match kind {
        EmbeddedObjectKind::OleObject => AttachmentCardKind::OleObject,
        EmbeddedObjectKind::Audio => AttachmentCardKind::Audio,
        EmbeddedObjectKind::Video => AttachmentCardKind::Video,
        EmbeddedObjectKind::OnlineMedia => AttachmentCardKind::OnlineMedia,
    }
}

fn find_embedded_rel_id(elem: &OoxmlElement) -> Option<Arc<str>> {
    let mut stack = vec![elem];
    while let Some(el) = stack.pop() {
        if ((el.namespace.as_str() == OLE_OFFICE_NS && el.local_name.as_ref() == "OLEObject")
            || (el.namespace == XmlNamespace::DrawingMl && el.local_name.as_ref() == "hlinkClick"))
            && let Some(rid) = el.attr(&XmlNamespace::Rels, "id")
        {
            return Some(Arc::from(rid));
        }
        if el.namespace == XmlNamespace::DrawingMl
            && matches!(el.local_name.as_ref(), "videoFile" | "audioFile")
            && let Some(rid) = el.attr(&XmlNamespace::Rels, "link")
        {
            return Some(Arc::from(rid));
        }
        for child in el.children.iter().rev() {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
    None
}

fn card_from_summary(
    summary: EmbeddedObjectSummary,
    rel_id: Option<Arc<str>>,
    rect: Rect,
    measurer: Option<&dyn TextMeasurer>,
) -> Arc<InlineAttachmentCard> {
    let runs = shape_card_runs_from_summary(&summary, rect, measurer);
    Arc::new(InlineAttachmentCard {
        node_id: summary.node_id,
        part_id: summary.part_id,
        kind: map_card_kind(summary.kind),
        label: Arc::from(summary.label),
        kind_badge: Arc::from(summary.kind_badge),
        size_label: Arc::from(summary.size_label),
        rel_id,
        rect,
        runs,
    })
}

fn resolve_drawing_attachment_card(
    pkg: Option<&OoxmlPackage>,
    part_id: &PartId,
    drawing_id: NodeId,
    rect: Rect,
    measurer: Option<&dyn TextMeasurer>,
) -> Option<Arc<InlineAttachmentCard>> {
    let package = pkg?;
    let part = package.part(part_id)?;
    let elem = find_element_in_part(part, drawing_id)?;
    let summary = read_embedded_object_summary(package, part_id, elem, None)?;
    let rel_id = find_embedded_rel_id(elem);
    Some(card_from_summary(summary, rel_id, rect, measurer))
}

fn fallback_ole_summary(obj_el: &OoxmlElement, part_id: &PartId) -> EmbeddedObjectSummary {
    let rocx_att = obj_el.children.iter().find_map(|c| {
        c.as_element().filter(|e| {
            e.local_name.as_ref() == "attachment" && e.namespace.as_str() == ROCX_EXT_NS
        })
    });
    let ole_el = obj_el.children.iter().find_map(|c| {
        c.as_element().filter(|e| {
            e.local_name.as_ref() == "OLEObject" && e.namespace.as_str() == OLE_OFFICE_NS
        })
    });
    let filename = rocx_att
        .and_then(|e| e.attr(&XmlNamespace::None, "filename"))
        .map(str::to_owned);
    let prog_id = ole_el
        .and_then(|e| e.attr(&XmlNamespace::None, "ProgID"))
        .map(str::to_owned);
    let kind_badge = rocx_att
        .and_then(|e| e.attr(&XmlNamespace::None, "kindBadge"))
        .map_or_else(|| "OLE".to_owned(), str::to_owned);
    let size_bytes = rocx_att
        .and_then(|e| e.attr(&XmlNamespace::None, "sizeBytes"))
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    let label = filename
        .clone()
        .or_else(|| prog_id.clone())
        .unwrap_or_else(|| "Embedded Object".to_owned());
    EmbeddedObjectSummary {
        node_id: obj_el.id,
        part_id: part_id.clone(),
        paragraph_id: None,
        kind: EmbeddedObjectKind::OleObject,
        label,
        filename,
        kind_badge,
        size_label: rocx_store::format_byte_size_label(size_bytes),
        size_bytes,
        prog_id,
        online_url: None,
        target_part: None,
        display_as_icon: true,
    }
}

/// Resolves an inline `<w:object>` preview image (`<v:shape><v:imagedata r:id="..."/></v:shape>`)
/// into a [`ResolvedInlineDrawing`] when a valid target image part exists in `pkg`.
pub(crate) fn resolve_inline_embedded_object_preview(
    obj_el: &OoxmlElement,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
    preprobed_media: Option<&MediaProbeMap>,
    strict_sandbox_media: bool,
) -> Option<ResolvedInlineDrawing> {
    let package = pkg?;
    let shape = find_vml_preview_shape(obj_el)?;
    let img_data = find_descendant_named(shape, "imagedata")?;
    let rel_id = any_rel_attr(img_data)?;
    let target = resolve_rel_target(package, part_id, rel_id)?;

    let probed_pt = if let Some(probed_map) = preprobed_media
        && let Some(info) = lookup_preprobed(probed_map, target)
    {
        Some(preprobed_natural_pt(info))
    } else if !strict_sandbox_media {
        package
            .raw_part(target)
            .and_then(|bytes| probe_image_natural_size_pt(bytes, None))
    } else {
        None
    };

    if probed_pt.is_none() && package.raw_part(target).is_none() {
        return None;
    }

    let css = shape
        .attributes
        .iter()
        .find(|a| a.local_name.as_ref() == "style")
        .map(|a| a.value.as_ref())
        .unwrap_or("");
    let props = parse_css_props(css);
    let css_w = props.get("width").and_then(|v| parse_css_length_pt(v));
    let css_h = props.get("height").and_then(|v| parse_css_length_pt(v));
    let orig_w = attr_opt_i64(Some(obj_el), "dxaOrig")
        .filter(|&v| v > 0)
        .map(|v| v as f64 / 20.0);
    let orig_h = attr_opt_i64(Some(obj_el), "dyaOrig")
        .filter(|&v| v > 0)
        .map(|v| v as f64 / 20.0);

    let (nat_w, nat_h) = probed_pt.unwrap_or((120.0, 48.0));
    let w_pt = css_w
        .or(orig_w)
        .unwrap_or(nat_w)
        .clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let h_pt = css_h
        .or(orig_h)
        .unwrap_or(nat_h)
        .clamp(1.0, MAX_DRAWING_EXTENT_PT);

    let rect = Rect::new(0.0, 0.0, w_pt, h_pt);
    Some(ResolvedInlineDrawing {
        occupied_w_pt: w_pt,
        occupied_h_pt: h_pt,
        box_offset_x_pt: 0.0,
        box_offset_y_pt: 0.0,
        drawing: DrawingBox {
            node_id: obj_el.id,
            part_id: part_id.clone(),
            embed_rel_id: Some(Arc::from(rel_id)),
            rect,
            rotation_deg: 0.0,
            flip_h: false,
            flip_v: false,
            opacity: 1.0,
            crop: CropRectFraction::default(),
            vector_path: None,
            fill_color: None,
            stroke_color: None,
            stroke_width_pt: 0.0,
            textbox_blocks: Arc::from([]),
            image_effects: None,
            stroke_dash: ShapeStrokeDash::Solid,
            linked_txbx_id: None,
            linked_txbx_seq: None,
            has_overflow: false,
            diagram_shapes: Arc::from([]),
            attachment_card: None,
            shape_fill: None,
            text_warp: None,
        },
    })
}

fn find_vml_preview_shape(obj_el: &OoxmlElement) -> Option<&OoxmlElement> {
    let mut stack = vec![obj_el];
    let mut visited = 0usize;
    while let Some(el) = stack.pop() {
        visited += 1;
        if visited > MAX_THEME_SEARCH_NODES {
            break;
        }
        let name = el.local_name.as_ref();
        if matches!(name, "shape" | "rect" | "oval" | "roundrect")
            && find_descendant_named(el, "imagedata").is_some()
        {
            return Some(el);
        }
        for child in el.children.iter().rev() {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
    None
}

/// Resolves an inline `<w:object>` element into an inert [`InlineAttachmentCard`].
pub(crate) fn resolve_inline_embedded_object(
    obj_el: &OoxmlElement,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
    measurer: &dyn TextMeasurer,
) -> Arc<InlineAttachmentCard> {
    let w_pt = attr_opt_i64(Some(obj_el), "dxaOrig")
        .filter(|&v| v > 0)
        .map_or(180.0, |v| (v as f64 / 20.0).clamp(110.0, 360.0));
    let h_pt = attr_opt_i64(Some(obj_el), "dyaOrig")
        .filter(|&v| v > 0)
        .map_or(48.0, |v| (v as f64 / 20.0).clamp(36.0, 120.0));
    let summary = pkg
        .and_then(|p| read_embedded_object_summary(p, part_id, obj_el, None))
        .unwrap_or_else(|| fallback_ole_summary(obj_el, part_id));
    let rel_id = find_embedded_rel_id(obj_el);
    card_from_summary(
        summary,
        rel_id,
        Rect::new(0.0, 0.0, w_pt, h_pt),
        Some(measurer),
    )
}

/// Translates an [`InlineAttachmentCard`] and its shaped runs by `(dx, dy)` in page points.
pub(crate) fn shift_attachment_card(card: &mut InlineAttachmentCard, dx: f64, dy: f64) {
    if dx == 0.0 && dy == 0.0 {
        return;
    }
    card.rect = Rect::new(
        card.rect.x0 + dx,
        card.rect.y0 + dy,
        card.rect.x1 + dx,
        card.rect.y1 + dy,
    );
    for run in Arc::make_mut(&mut card.runs) {
        run.x_pt += dx;
        run.baseline_y_pt += dy;
        for glyph in Arc::make_mut(&mut run.glyphs) {
            glyph.x_pt += dx as f32;
            glyph.y_pt += dy as f32;
        }
    }
}

fn parse_blip_opacity(blip: Option<&OoxmlElement>) -> f32 {
    let Some(blip_el) = blip else {
        return 1.0;
    };
    let alpha_el = blip_el.children.iter().find_map(|c| {
        let OoxmlNode::Element(el) = c else {
            return None;
        };
        if el.namespace == XmlNamespace::DrawingMl && el.local_name.as_ref() == "alphaModFix" {
            Some(el.as_ref())
        } else {
            None
        }
    });
    let Some(amt) = attr_opt_i64(alpha_el, "amt") else {
        return 1.0;
    };
    (amt as f64 / 100_000.0).clamp(0.0, 1.0) as f32
}

fn lookup_preprobed<'a>(map: &'a MediaProbeMap, target: &PartId) -> Option<&'a ProbedMediaInfo> {
    if let Some(info) = map.get(target) {
        return Some(info);
    }
    let key = part_name_key(target.as_str());
    map.iter()
        .find(|(k, _)| part_name_key(k.as_str()) == key)
        .map(|(_, v)| v)
}

fn preprobed_natural_pt(info: &ProbedMediaInfo) -> (f64, f64) {
    match info {
        ProbedMediaInfo::Raster {
            width_px,
            height_px,
            ..
        } => (
            f64::from(*width_px) * PX_TO_PT,
            f64::from(*height_px) * PX_TO_PT,
        ),
        ProbedMediaInfo::Svg {
            width_pt,
            height_pt,
            ..
        } => (*width_pt, *height_pt),
    }
}

fn resolve_blip_and_media(
    blip: Option<&OoxmlElement>,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
    preprobed_media: Option<&MediaProbeMap>,
    strict_sandbox_media: bool,
) -> (Option<Arc<str>>, Option<(f64, f64)>) {
    let Some(blip_el) = blip else {
        return (None, None);
    };
    let raster_rid = attr_str(blip_el, "embed").map(Arc::<str>::from);
    let svg_rid = find_svg_blip_rel_id(blip_el);

    let Some(package) = pkg else {
        return (svg_rid.map(Arc::<str>::from).or(raster_rid), None);
    };

    if let Some(ref srid) = svg_rid
        && let Some(target) = resolve_rel_target(package, part_id, srid)
    {
        if let Some(probed_map) = preprobed_media
            && let Some(info) = lookup_preprobed(probed_map, target)
        {
            return (
                Some(Arc::from(srid.as_str())),
                Some(preprobed_natural_pt(info)),
            );
        }
        if !strict_sandbox_media
            && let Some(bytes) = package.raw_part(target)
            && let Some(probed) = probe_svg_dimensions(bytes)
        {
            return (
                Some(Arc::from(srid.as_str())),
                Some((probed.width_pt, probed.height_pt)),
            );
        }
    }

    if let Some(ref rrid) = raster_rid
        && let Some(target) = resolve_rel_target(package, part_id, rrid)
    {
        if let Some(probed_map) = preprobed_media
            && let Some(info) = lookup_preprobed(probed_map, target)
        {
            return (raster_rid, Some(preprobed_natural_pt(info)));
        }
        if !strict_sandbox_media && let Some(bytes) = package.raw_part(target) {
            if let Some(probed) = probe_svg_dimensions(bytes) {
                return (raster_rid, Some((probed.width_pt, probed.height_pt)));
            }
            if let Some((pw, ph)) = probe_raster_dimensions(bytes) {
                return (
                    raster_rid,
                    Some((f64::from(pw) * PX_TO_PT, f64::from(ph) * PX_TO_PT)),
                );
            }
        }
    }

    (raster_rid, None)
}

pub(crate) fn resolve_rel_target<'a>(
    pkg: &'a OoxmlPackage,
    part_id: &PartId,
    rel_id: &str,
) -> Option<&'a PartId> {
    let rel = pkg.relationships().find_by_id(Some(part_id), rel_id)?;
    if rel.target_mode != TargetMode::Internal {
        return None;
    }
    rel.resolved_target.as_ref()
}

pub(crate) fn find_svg_blip_rel_id(blip: &OoxmlElement) -> Option<String> {
    let mut stack = vec![blip];
    let mut visited = 0_usize;
    while let Some(el) = stack.pop() {
        visited += 1;
        if visited > MAX_THEME_SEARCH_NODES {
            break;
        }
        let is_svg_blip = el.local_name.as_ref() == "svgBlip" && el.namespace.as_str() == ASVG_NS;
        if is_svg_blip && let Some(rid) = attr_str(el, "embed") {
            return Some(rid.to_owned());
        }
        for child in &el.children {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
    None
}

fn resolve_extent_dimensions(
    cx_emu: Option<i64>,
    cy_emu: Option<i64>,
    natural_media_pt: Option<(f64, f64)>,
    crop: CropRectFraction,
) -> (f64, f64) {
    let w_opt = cx_emu.filter(|&v| v > 0).map(emu_i64_to_pt);
    let h_opt = cy_emu.filter(|&v| v > 0).map(emu_i64_to_pt);

    let cropped_media = natural_media_pt.map(|(nw, nh)| {
        let cw = (1.0 - crop.left - crop.right).clamp(0.01, 1.0);
        let ch = (1.0 - crop.top - crop.bottom).clamp(0.01, 1.0);
        ((nw * cw).max(0.1), (nh * ch).max(0.1))
    });

    match (w_opt, h_opt) {
        (Some(w), Some(h)) => (
            w.clamp(0.0, MAX_DRAWING_EXTENT_PT),
            h.clamp(0.0, MAX_DRAWING_EXTENT_PT),
        ),
        (Some(w), None) => {
            let h = cropped_media.map_or(0.0, |(mw, mh)| w * (mh / mw));
            (
                w.clamp(0.0, MAX_DRAWING_EXTENT_PT),
                h.clamp(0.0, MAX_DRAWING_EXTENT_PT),
            )
        }
        (None, Some(h)) => {
            let w = cropped_media.map_or(0.0, |(mw, mh)| h * (mw / mh));
            (
                w.clamp(0.0, MAX_DRAWING_EXTENT_PT),
                h.clamp(0.0, MAX_DRAWING_EXTENT_PT),
            )
        }
        (None, None) => cropped_media.map_or((0.0, 0.0), |(mw, mh)| {
            (
                mw.clamp(0.0, MAX_DRAWING_EXTENT_PT),
                mh.clamp(0.0, MAX_DRAWING_EXTENT_PT),
            )
        }),
    }
}

fn parse_src_rect(el: Option<&OoxmlElement>) -> CropRectFraction {
    let Some(el) = el else {
        return CropRectFraction::default();
    };
    let read_pct = |name: &str| {
        attr_opt_i64(Some(el), name).map_or(0.0, |v| {
            Percentage1000(v as i32).to_fraction().clamp(0.0, 0.99)
        })
    };
    CropRectFraction {
        left: read_pct("l"),
        top: read_pct("t"),
        right: read_pct("r"),
        bottom: read_pct("b"),
    }
}

fn parse_effect_extent(el: Option<&OoxmlElement>) -> (f64, f64, f64, f64) {
    let Some(el) = el else {
        return (0.0, 0.0, 0.0, 0.0);
    };
    (
        attr_emu_pt(el, "l"),
        attr_emu_pt(el, "t"),
        attr_emu_pt(el, "r"),
        attr_emu_pt(el, "b"),
    )
}

#[allow(dead_code)]
fn resolve_fill_and_stroke(
    sp_pr: &OoxmlElement,
    theme: &ThemeCatalog,
) -> (Option<RgbColor>, Option<RgbColor>, f64, ShapeStrokeDash) {
    let dummy_part = PartId::new("word/document.xml").expect("valid part id");
    let (fill, _, stroke, w, dash) = resolve_fill_and_stroke_full(sp_pr, &dummy_part, theme);
    (fill, stroke, w, dash)
}

pub(crate) fn resolve_fill_and_stroke_full(
    sp_pr: &OoxmlElement,
    part_id: &PartId,
    theme: &ThemeCatalog,
) -> (
    Option<RgbColor>,
    Option<Box<ShapeFill>>,
    Option<RgbColor>,
    f64,
    ShapeStrokeDash,
) {
    resolve_fill_and_stroke_styled(sp_pr, None, part_id, theme)
}

fn resolve_fill_and_stroke_styled(
    sp_pr: &OoxmlElement,
    style_el: Option<&OoxmlElement>,
    part_id: &PartId,
    theme: &ThemeCatalog,
) -> (
    Option<RgbColor>,
    Option<Box<ShapeFill>>,
    Option<RgbColor>,
    f64,
    ShapeStrokeDash,
) {
    let has_explicit_fill = find_child_local(sp_pr, "noFill").is_some()
        || find_child_local(sp_pr, "solidFill").is_some()
        || find_child_local(sp_pr, "gradFill").is_some()
        || find_child_local(sp_pr, "pattFill").is_some()
        || find_child_local(sp_pr, "blipFill").is_some();

    let (mut fill_color, shape_fill) = if find_child_local(sp_pr, "noFill").is_some() {
        (None, None)
    } else if let Some(sf) = find_child_local(sp_pr, "solidFill") {
        (resolve_drawingml_color(sf, theme), None)
    } else if let Some(gf) = find_child_local(sp_pr, "gradFill") {
        (None, parse_grad_fill(gf, theme).map(Box::new))
    } else if let Some(pf) = find_child_local(sp_pr, "pattFill") {
        (None, parse_patt_fill(pf, theme).map(Box::new))
    } else if let Some(bf) = find_child_local(sp_pr, "blipFill") {
        (None, parse_sp_blip_fill(bf, part_id).map(Box::new))
    } else {
        (None, None)
    };

    if !has_explicit_fill
        && let Some(st) = style_el
        && let Some(fill_ref) = find_child_local(st, "fillRef")
        && attr_opt_i64(Some(fill_ref), "idx").unwrap_or(0) > 0
    {
        fill_color = resolve_drawingml_color(fill_ref, theme);
    }

    let (stroke_color, stroke_width_pt, stroke_dash) =
        if let Some(ln) = find_child_local(sp_pr, "ln") {
            let dash = find_child_local(ln, "prstDash")
                .and_then(|d| attr_str(d, "val"))
                .and_then(ShapeStrokeDash::from_prst_str)
                .unwrap_or(ShapeStrokeDash::Solid);
            if find_child_local(ln, "noFill").is_some() {
                (None, 0.0, dash)
            } else {
                let color = find_child_local(ln, "solidFill")
                    .and_then(|sf| resolve_drawingml_color(sf, theme));
                let w_pt = attr_opt_i64(Some(ln), "w").map_or_else(
                    || if color.is_some() { 0.75 } else { 0.0 },
                    |w| emu_i64_to_pt(w).clamp(0.0, 144.0),
                );
                (color, w_pt, dash)
            }
        } else if let Some(st) = style_el
            && let Some(ln_ref) = find_child_local(st, "lnRef")
            && let Some(idx) = attr_opt_i64(Some(ln_ref), "idx").filter(|&i| i > 0)
            && let Some(color) = resolve_drawingml_color(ln_ref, theme)
        {
            let w_pt = match idx {
                1 => 0.75,
                2 => 1.0,
                _ => 1.5,
            };
            (Some(color), w_pt, ShapeStrokeDash::Solid)
        } else {
            (None, 0.0, ShapeStrokeDash::Solid)
        };

    (
        fill_color,
        shape_fill,
        stroke_color,
        stroke_width_pt,
        stroke_dash,
    )
}

fn parse_grad_fill(gf: &OoxmlElement, theme: &ThemeCatalog) -> Option<ShapeFill> {
    let gs_lst = find_child_local(gf, "gsLst")?;
    let mut stops = Vec::new();
    for ch in &gs_lst.children {
        let OoxmlNode::Element(gs) = ch else {
            continue;
        };
        if gs.local_name.as_ref() != "gs" {
            continue;
        }
        let pos = attr_opt_i64(Some(gs), "pos")
            .map_or(0.0, |v| (v as f64 / 100_000.0).clamp(0.0, 1.0));
        if let Some((color, alpha)) = resolve_drawingml_color_rgba(gs, theme) {
            stops.push(GradientStop { pos, color, alpha });
        }
    }
    if stops.is_empty() {
        return None;
    }
    stops.sort_by(|a, b| a.pos.total_cmp(&b.pos));
    if let Some(path_el) = find_child_local(gf, "path") {
        let (cx, cy) = find_child_local(path_el, "fillToRect").map_or((0.5, 0.5), |r| {
            let l = attr_opt_i64(Some(r), "l").unwrap_or(50_000) as f64 / 100_000.0;
            let t = attr_opt_i64(Some(r), "t").unwrap_or(50_000) as f64 / 100_000.0;
            let rr = attr_opt_i64(Some(r), "r").unwrap_or(50_000) as f64 / 100_000.0;
            let b = attr_opt_i64(Some(r), "b").unwrap_or(50_000) as f64 / 100_000.0;
            (
                (0.5 * (l + (1.0 - rr))).clamp(0.0, 1.0),
                (0.5 * (t + (1.0 - b))).clamp(0.0, 1.0),
            )
        });
        return Some(ShapeFill::RadialGradient {
            center_x: cx,
            center_y: cy,
            stops: Arc::from(stops),
        });
    }
    let angle_deg = find_child_local(gf, "lin")
        .and_then(|lin| attr_opt_i64(Some(lin), "ang"))
        .map_or(0.0, |v| Angle60k(v as i32).to_degrees());
    Some(ShapeFill::LinearGradient {
        angle_deg,
        stops: Arc::from(stops),
    })
}

fn parse_patt_fill(pf: &OoxmlElement, theme: &ThemeCatalog) -> Option<ShapeFill> {
    let preset = attr_str(pf, "prst").unwrap_or("pct50");
    let (fg_color, fg_alpha) = find_child_local(pf, "fgClr")
        .and_then(|c| resolve_drawingml_color_rgba(c, theme))
        .unwrap_or((RgbColor::new(0, 0, 0), 1.0));
    let (bg_color, bg_alpha) = find_child_local(pf, "bgClr")
        .and_then(|c| resolve_drawingml_color_rgba(c, theme))
        .unwrap_or((RgbColor::new(255, 255, 255), 1.0));
    Some(ShapeFill::Pattern {
        preset: Arc::from(preset),
        fg_color,
        fg_alpha,
        bg_color,
        bg_alpha,
    })
}

fn parse_sp_blip_fill(bf: &OoxmlElement, part_id: &PartId) -> Option<ShapeFill> {
    let blip = find_child_local(bf, "blip")?;
    let rel_id = find_svg_blip_rel_id(blip)
        .map(Arc::<str>::from)
        .or_else(|| attr_str(blip, "embed").map(Arc::<str>::from))?;
    let crop = parse_src_rect(find_child_local(bf, "srcRect"));
    let opacity = parse_blip_opacity(Some(blip));
    let tile = find_child_local(bf, "tile").is_some();
    let stretch_fill_rect = find_child_local(bf, "stretch")
        .and_then(|st| find_child_local(st, "fillRect"))
        .and_then(|fr| {
            let l = attr_opt_i64(Some(fr), "l").unwrap_or(0) as f64 / 100_000.0;
            let t = attr_opt_i64(Some(fr), "t").unwrap_or(0) as f64 / 100_000.0;
            let r = attr_opt_i64(Some(fr), "r").unwrap_or(0) as f64 / 100_000.0;
            let b = attr_opt_i64(Some(fr), "b").unwrap_or(0) as f64 / 100_000.0;
            (l != 0.0 || t != 0.0 || r != 0.0 || b != 0.0).then_some([
                l.clamp(-1.0, 0.99),
                t.clamp(-1.0, 0.99),
                r.clamp(-1.0, 0.99),
                b.clamp(-1.0, 0.99),
            ])
        });
    Some(ShapeFill::Blip {
        part_id: part_id.clone(),
        rel_id,
        stretch_fill_rect,
        crop,
        opacity,
        tile,
    })
}

pub(crate) fn resolve_drawingml_color(container: &OoxmlElement, theme: &ThemeCatalog) -> Option<RgbColor> {
    resolve_drawingml_color_rgba(container, theme).map(|(rgb, _)| rgb)
}

fn resolve_drawingml_color_rgba(
    container: &OoxmlElement,
    theme: &ThemeCatalog,
) -> Option<(RgbColor, f32)> {
    if let Some(srgb) = find_child_local(container, "srgbClr")
        && let Some(hex) = attr_str(srgb, "val")
        && let Some(base) = RgbColor::from_hex(hex)
    {
        return Some(apply_drawingml_color_mods_rgba(base, srgb));
    }
    if let Some(scheme) = find_child_local(container, "schemeClr")
        && let Some(slot) = attr_str(scheme, "val")
        && let Some(base) = theme.resolve_color(slot)
    {
        return Some(apply_drawingml_color_mods_rgba(base, scheme));
    }
    if let Some(prst) = find_child_local(container, "prstClr")
        && let Some(name) = attr_str(prst, "val")
        && let Some(base) = parse_prst_color(name)
    {
        return Some(apply_drawingml_color_mods_rgba(base, prst));
    }
    if let Some(scrgb) = find_child_local(container, "scrgbClr") {
        let ch = |attr_name: &str| -> u8 {
            let v = attr_opt_i64(Some(scrgb), attr_name).unwrap_or(0);
            ((v as f64 / 100_000.0).clamp(0.0, 1.0) * 255.0).round() as u8
        };
        let base = RgbColor::new(ch("r"), ch("g"), ch("b"));
        return Some(apply_drawingml_color_mods_rgba(base, scrgb));
    }
    None
}

fn parse_prst_color(name: &str) -> Option<RgbColor> {
    match name.to_ascii_lowercase().as_str() {
        "dkgray" | "darkgrey" | "darkgray" => Some(RgbColor::new(0xA9, 0xA9, 0xA9)),
        "ltgray" | "lightgrey" | "lightgray" => Some(RgbColor::new(0xD3, 0xD3, 0xD3)),
        other => parse_vml_color(other),
    }
}

fn apply_drawingml_color_mods_rgba(mut color: RgbColor, clr_el: &OoxmlElement) -> (RgbColor, f32) {
    if let Some(tint_el) = find_child_local(clr_el, "tint")
        && let Some(v) = attr_opt_i64(Some(tint_el), "val")
    {
        let frac = Percentage1000(v as i32).to_fraction().clamp(0.0, 1.0);
        let pct = ((1.0 - frac) * 255.0).round() as u8;
        let hex = format!("{pct:02X}");
        color = apply_theme_tint_shade(color, Some(&hex), None);
    }
    if let Some(shade_el) = find_child_local(clr_el, "shade")
        && let Some(v) = attr_opt_i64(Some(shade_el), "val")
    {
        let frac = Percentage1000(v as i32).to_fraction().clamp(0.0, 1.0);
        let pct = (frac * 255.0).round() as u8;
        let hex = format!("{pct:02X}");
        color = apply_theme_tint_shade(color, None, Some(&hex));
    }
    let lum_mod = find_child_local(clr_el, "lumMod")
        .and_then(|e| attr_opt_i64(Some(e), "val"))
        .map(|v| (v as f64 / 100_000.0).clamp(0.0, 10.0));
    let lum_off = find_child_local(clr_el, "lumOff")
        .and_then(|e| attr_opt_i64(Some(e), "val"))
        .map(|v| (v as f64 / 100_000.0).clamp(-1.0, 1.0));
    if lum_mod.is_some() || lum_off.is_some() {
        let (h, s, mut l) = rgb_to_hsl(color);
        if let Some(m) = lum_mod {
            l *= m;
        }
        if let Some(o) = lum_off {
            l += o;
        }
        color = hsl_to_rgb(h, s, l.clamp(0.0, 1.0));
    }
    let sat_mod = find_child_local(clr_el, "satMod")
        .and_then(|e| attr_opt_i64(Some(e), "val"))
        .map(|v| (v as f64 / 100_000.0).clamp(0.0, 10.0));
    if let Some(sm) = sat_mod {
        let (h, s, l) = rgb_to_hsl(color);
        color = hsl_to_rgb(h, (s * sm).clamp(0.0, 1.0), l);
    }
    let alpha = find_child_local(clr_el, "alpha")
        .and_then(|e| attr_opt_i64(Some(e), "val"))
        .map_or(1.0_f32, |v| (v as f32 / 100_000.0).clamp(0.0, 1.0));
    (color, alpha)
}

fn parse_shape_spec(sp_pr: &OoxmlElement) -> Option<ShapeSpec<'_>> {
    if let Some(prst_geom) = find_child_local(sp_pr, "prstGeom") {
        let preset = attr_str(prst_geom, "prst").map(str::to_owned);
        let adjustments = parse_av_lst(find_child_local(prst_geom, "avLst"));
        return Some(ShapeSpec {
            preset,
            adjustments,
            cust_geom: None,
        });
    }
    if let Some(cust_geom) = find_child_local(sp_pr, "custGeom") {
        let adjustments = parse_av_lst(find_child_local(cust_geom, "avLst"));
        return Some(ShapeSpec {
            preset: None,
            adjustments,
            cust_geom: Some(cust_geom),
        });
    }
    None
}

fn parse_av_lst(av_lst: Option<&OoxmlElement>) -> Vec<(String, f64)> {
    let Some(el) = av_lst else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for child in &el.children {
        if let OoxmlNode::Element(gd) = child
            && gd.local_name.as_ref() == "gd"
            && let (Some(name), Some(fmla)) = (attr_str(gd, "name"), attr_str(gd, "fmla"))
            && let Some(raw) = fmla.strip_prefix("val ")
            && let Ok(val) = fast_float2::parse::<f64, _>(raw.trim())
            && val.is_finite()
        {
            out.push((name.to_owned(), val / 100_000.0));
        }
    }
    out
}

fn build_shape_bez_path(
    spec: &ShapeSpec<'_>,
    rect: Rect,
    rot_deg: f64,
    flip_h: bool,
    flip_v: bool,
) -> Option<BezPath> {
    let mut path = if let Some(prst) = &spec.preset {
        build_preset_bez_path(prst, rect, &spec.adjustments)?
    } else {
        let cust = spec.cust_geom?;
        build_custom_bez_path(cust, rect)?
    };

    if path.elements().len() > MAX_SHAPE_POINTS {
        let truncated: Vec<_> = path
            .elements()
            .iter()
            .take(MAX_SHAPE_POINTS)
            .copied()
            .collect();
        path = BezPath::from_vec(truncated);
    }

    if rot_deg.abs() > 1e-6 || flip_h || flip_v {
        let c = rect.center();
        let sx = if flip_h { -1.0 } else { 1.0 };
        let sy = if flip_v { -1.0 } else { 1.0 };
        let xform = Affine::translate((c.x, c.y))
            * Affine::rotate(rot_deg.to_radians())
            * Affine::scale_non_uniform(sx, sy)
            * Affine::translate((-c.x, -c.y));
        path.apply_affine(xform);
    }
    Some(path)
}

fn adj_value(adjustments: &[(String, f64)], key: &str, default: f64) -> f64 {
    adjustments
        .iter()
        .find(|(k, _)| k == key)
        .map_or(default, |(_, v)| *v)
}

fn closed_polygon_path(pts: &[(f64, f64)]) -> BezPath {
    let mut p = BezPath::new();
    if let Some((&first, rest)) = pts.split_first() {
        p.move_to(first);
        for &pt in rest {
            p.line_to(pt);
        }
        p.close_path();
    }
    p
}

fn build_star5_path(rect: Rect, adj: f64) -> BezPath {
    let (x0, y0) = (rect.x0, rect.y0);
    let (w, h) = (rect.width().max(0.0), rect.height().max(0.0));
    let (cx, cy) = (x0 + 0.5 * w, y0 + 0.5 * h);
    let (rx, ry) = (0.5 * w, 0.5 * h);
    let ratio = adj.clamp(0.05, 0.95);
    let mut pts = Vec::with_capacity(10);
    for i in 0..10 {
        let angle = -std::f64::consts::FRAC_PI_2 + (i as f64) * (std::f64::consts::PI / 5.0);
        let scale = if i % 2 == 0 { 1.0 } else { ratio };
        pts.push((cx + rx * scale * angle.cos(), cy + ry * scale * angle.sin()));
    }
    closed_polygon_path(&pts)
}

fn build_heart_path(rect: Rect) -> BezPath {
    let (x0, y0, x1, y1) = (rect.x0, rect.y0, rect.x1, rect.y1);
    let (w, h) = (rect.width().max(0.0), rect.height().max(0.0));
    let mx = x0 + 0.5 * w;
    let mut p = BezPath::new();
    p.move_to((mx, y1));
    p.curve_to(
        (x0 + 0.08 * w, y0 + 0.72 * h),
        (x0, y0 + 0.52 * h),
        (x0, y0 + 0.32 * h),
    );
    p.curve_to(
        (x0, y0 + 0.08 * h),
        (x0 + 0.25 * w, y0),
        (mx, y0 + 0.22 * h),
    );
    p.curve_to(
        (x0 + 0.75 * w, y0),
        (x1, y0 + 0.08 * h),
        (x1, y0 + 0.32 * h),
    );
    p.curve_to(
        (x1, y0 + 0.52 * h),
        (x0 + 0.92 * w, y0 + 0.72 * h),
        (mx, y1),
    );
    p.close_path();
    p
}

fn build_callout_path(rect: Rect, rounded: bool, adjustments: &[(String, f64)]) -> BezPath {
    let (x0, y0, x1, y1) = (rect.x0, rect.y0, rect.x1, rect.y1);
    let (w, h) = (rect.width().max(0.0), rect.height().max(0.0));
    let adj1 = adj_value(adjustments, "adj1", -0.208_33).clamp(-1.0, 1.0);
    let adj2 = adj_value(adjustments, "adj2", 0.625).clamp(-1.0, 1.5);
    let tip = (x0 + (0.5 + adj1) * w, y0 + (0.5 + adj2) * h);
    let tail_l = x0 + 0.22 * w;
    let tail_r = x0 + 0.42 * w;
    if !rounded {
        return closed_polygon_path(&[
            (x0, y0),
            (x1, y0),
            (x1, y1),
            (tail_r, y1),
            tip,
            (tail_l, y1),
            (x0, y1),
        ]);
    }
    let r = (0.12 * w.min(h)).min(0.2 * w).min(0.2 * h);
    let mut p = BezPath::new();
    p.move_to((x0 + r, y0));
    p.line_to((x1 - r, y0));
    p.quad_to((x1, y0), (x1, y0 + r));
    p.line_to((x1, y1 - r));
    p.quad_to((x1, y1), (x1 - r, y1));
    p.line_to((tail_r.min(x1 - r), y1));
    p.line_to(tip);
    p.line_to((tail_l.max(x0 + r), y1));
    p.line_to((x0 + r, y1));
    p.quad_to((x0, y1), (x0, y1 - r));
    p.line_to((x0, y0 + r));
    p.quad_to((x0, y0), (x0 + r, y0));
    p.close_path();
    p
}

fn build_cloud_callout_path(rect: Rect) -> BezPath {
    let (x0, y0) = (rect.x0, rect.y0);
    let (w, h) = (rect.width().max(0.0), rect.height().max(0.0));
    let mut p = BezPath::new();
    p.move_to((x0 + 0.25 * w, y0 + 0.78 * h));
    p.curve_to(
        (x0 + 0.04 * w, y0 + 0.78 * h),
        (x0, y0 + 0.48 * h),
        (x0 + 0.16 * w, y0 + 0.36 * h),
    );
    p.curve_to(
        (x0 + 0.14 * w, y0 + 0.12 * h),
        (x0 + 0.42 * w, y0 + 0.02 * h),
        (x0 + 0.55 * w, y0 + 0.16 * h),
    );
    p.curve_to(
        (x0 + 0.70 * w, y0 + 0.02 * h),
        (x0 + 0.94 * w, y0 + 0.14 * h),
        (x0 + 0.88 * w, y0 + 0.38 * h),
    );
    p.curve_to(
        (x0 + 1.00 * w, y0 + 0.50 * h),
        (x0 + 0.96 * w, y0 + 0.78 * h),
        (x0 + 0.74 * w, y0 + 0.78 * h),
    );
    p.curve_to(
        (x0 + 0.62 * w, y0 + 0.88 * h),
        (x0 + 0.38 * w, y0 + 0.88 * h),
        (x0 + 0.25 * w, y0 + 0.78 * h),
    );
    p.close_path();
    // Trailing callout bubble toward bottom-left.
    let bubble = Ellipse::from_rect(Rect::new(
        x0 + 0.14 * w,
        y0 + 0.86 * h,
        x0 + 0.24 * w,
        y0 + 0.96 * h,
    ));
    p.extend(bubble.path_elements(0.25));
    p
}

fn build_arrow_shape_path(
    preset: &str,
    rect: Rect,
    adjustments: &[(String, f64)],
) -> Option<BezPath> {
    let (x0, y0, x1, y1) = (rect.x0, rect.y0, rect.x1, rect.y1);
    let (w, h) = (rect.width().max(0.0), rect.height().max(0.0));
    let adj1 = adj_value(adjustments, "adj1", 0.5).clamp(0.0, 1.0);
    let adj2 = adj_value(adjustments, "adj2", 0.5).clamp(0.0, 1.0);
    let head = adj2 * w.min(h);
    let dy = 0.5 * (1.0 - adj1) * h;
    let dx = 0.5 * (1.0 - adj1) * w;
    Some(match preset {
        "rightArrow" => {
            let sx = x1 - head.min(w);
            closed_polygon_path(&[
                (x0, y0 + dy),
                (sx, y0 + dy),
                (sx, y0),
                (x1, y0 + 0.5 * h),
                (sx, y1),
                (sx, y1 - dy),
                (x0, y1 - dy),
            ])
        }
        "leftArrow" => {
            let sx = x0 + head.min(w);
            closed_polygon_path(&[
                (x0, y0 + 0.5 * h),
                (sx, y0),
                (sx, y0 + dy),
                (x1, y0 + dy),
                (x1, y1 - dy),
                (sx, y1 - dy),
                (sx, y1),
            ])
        }
        "upArrow" => {
            let sy = y0 + head.min(h);
            closed_polygon_path(&[
                (x0 + 0.5 * w, y0),
                (x1, sy),
                (x1 - dx, sy),
                (x1 - dx, y1),
                (x0 + dx, y1),
                (x0 + dx, sy),
                (x0, sy),
            ])
        }
        "downArrow" => {
            let sy = y1 - head.min(h);
            closed_polygon_path(&[
                (x0 + dx, y0),
                (x1 - dx, y0),
                (x1 - dx, sy),
                (x1, sy),
                (x0 + 0.5 * w, y1),
                (x0, sy),
                (x0 + dx, sy),
            ])
        }
        "leftRightArrow" => {
            let hw = head.min(0.5 * w);
            let (sl, sr, ym) = (x0 + hw, x1 - hw, y0 + 0.5 * h);
            closed_polygon_path(&[
                (x0, ym),
                (sl, y0),
                (sl, y0 + dy),
                (sr, y0 + dy),
                (sr, y0),
                (x1, ym),
                (sr, y1),
                (sr, y1 - dy),
                (sl, y1 - dy),
                (sl, y1),
            ])
        }
        "upDownArrow" => {
            let hh = head.min(0.5 * h);
            let (st, sb, xm) = (y0 + hh, y1 - hh, x0 + 0.5 * w);
            closed_polygon_path(&[
                (xm, y0),
                (x1, st),
                (x1 - dx, st),
                (x1 - dx, sb),
                (x1, sb),
                (xm, y1),
                (x0, sb),
                (x0 + dx, sb),
                (x0 + dx, st),
                (x0, st),
            ])
        }
        _ => return None,
    })
}

fn build_polygon_shape_path(
    preset: &str,
    rect: Rect,
    adjustments: &[(String, f64)],
) -> Option<BezPath> {
    let (x0, y0, x1, y1) = (rect.x0, rect.y0, rect.x1, rect.y1);
    let (w, h) = (rect.width().max(0.0), rect.height().max(0.0));
    let m = w.min(h);
    Some(match preset {
        "triangle" => {
            let adj = adj_value(adjustments, "adj", 0.5).clamp(0.0, 1.0);
            closed_polygon_path(&[(x0 + w * adj, y0), (x1, y1), (x0, y1)])
        }
        "rtTriangle" => closed_polygon_path(&[(x0, y0), (x1, y1), (x0, y1)]),
        "diamond" => closed_polygon_path(&[
            (x0 + 0.5 * w, y0),
            (x1, y0 + 0.5 * h),
            (x0 + 0.5 * w, y1),
            (x0, y0 + 0.5 * h),
        ]),
        "parallelogram" => {
            let dx = (adj_value(adjustments, "adj", 0.25).clamp(0.0, 1.0) * m).min(w);
            closed_polygon_path(&[(x0 + dx, y0), (x1, y0), (x1 - dx, y1), (x0, y1)])
        }
        "trapezoid" => {
            let dx = (adj_value(adjustments, "adj", 0.25).clamp(0.0, 0.5) * m).min(0.5 * w);
            closed_polygon_path(&[(x0 + dx, y0), (x1 - dx, y0), (x1, y1), (x0, y1)])
        }
        "pentagon" => closed_polygon_path(&[
            (x0 + 0.5 * w, y0),
            (x1, y0 + 0.38 * h),
            (x0 + 0.81 * w, y1),
            (x0 + 0.19 * w, y1),
            (x0, y0 + 0.38 * h),
        ]),
        "hexagon" => {
            let dx = (adj_value(adjustments, "adj", 0.25).clamp(0.0, 0.5) * m).min(0.5 * w);
            closed_polygon_path(&[
                (x0 + dx, y0),
                (x1 - dx, y0),
                (x1, y0 + 0.5 * h),
                (x1 - dx, y1),
                (x0 + dx, y1),
                (x0, y0 + 0.5 * h),
            ])
        }
        "octagon" => {
            let d = adj_value(adjustments, "adj", 0.292_89).clamp(0.0, 0.5) * m;
            closed_polygon_path(&[
                (x0 + d, y0),
                (x1 - d, y0),
                (x1, y0 + d),
                (x1, y1 - d),
                (x1 - d, y1),
                (x0 + d, y1),
                (x0, y1 - d),
                (x0, y0 + d),
            ])
        }
        "plus" => {
            let d = adj_value(adjustments, "adj", 0.25).clamp(0.0, 0.5) * m;
            closed_polygon_path(&[
                (x0 + d, y0),
                (x1 - d, y0),
                (x1 - d, y0 + d),
                (x1, y0 + d),
                (x1, y1 - d),
                (x1 - d, y1 - d),
                (x1 - d, y1),
                (x0 + d, y1),
                (x0 + d, y1 - d),
                (x0, y1 - d),
                (x0, y0 + d),
                (x0 + d, y0 + d),
            ])
        }
        "chevron" => {
            let dx = (adj_value(adjustments, "adj", 0.5).clamp(0.0, 1.0) * m).min(w);
            closed_polygon_path(&[
                (x0, y0),
                (x1 - dx, y0),
                (x1, y0 + 0.5 * h),
                (x1 - dx, y1),
                (x0, y1),
                (x0 + dx, y0 + 0.5 * h),
            ])
        }
        "star5" => build_star5_path(rect, adj_value(adjustments, "adj", 0.381_966)),
        "snip1Rect" => {
            let d = (adj_value(adjustments, "adj", 1.0 / 6.0).clamp(0.0, 0.5) * m)
                .min(w)
                .min(h);
            closed_polygon_path(&[(x0, y0), (x1 - d, y0), (x1, y0 + d), (x1, y1), (x0, y1)])
        }
        _ => return None,
    })
}

fn build_preset_bez_path(
    preset: &str,
    rect: Rect,
    adjustments: &[(String, f64)],
) -> Option<BezPath> {
    if let Some(p) = build_arrow_shape_path(preset, rect, adjustments)
        .or_else(|| build_polygon_shape_path(preset, rect, adjustments))
    {
        return Some(p);
    }
    let (x0, y0, x1, y1) = (rect.x0, rect.y0, rect.x1, rect.y1);
    let m = rect.width().max(0.0).min(rect.height().max(0.0));
    let mut p = BezPath::new();
    match preset {
        "roundRect" => {
            let adj = adj_value(adjustments, "adj", 16_667.0 / 100_000.0).clamp(0.0, 0.5);
            p = RoundedRect::from_rect(rect, adj * m).to_path(0.25);
        }
        "ellipse" => p = Ellipse::from_rect(rect).to_path(0.25),
        "heart" => p = build_heart_path(rect),
        "wedgeRectCallout" => p = build_callout_path(rect, false, adjustments),
        "wedgeRoundRectCallout" => p = build_callout_path(rect, true, adjustments),
        "cloudCallout" => p = build_cloud_callout_path(rect),
        "line" | "straightConnector1" => {
            p.move_to((x0, y0));
            p.line_to((x1, y1));
        }
        "rect" => p = closed_polygon_path(&[(x0, y0), (x1, y0), (x1, y1), (x0, y1)]),
        _ => {
            if let Some(mut tpl) = rocx_contracts::shape_template_catalog().bez_path_for_prst(
                preset,
                rect.width().max(1.0),
                rect.height().max(1.0),
            ) {
                if x0 != 0.0 || y0 != 0.0 {
                    tpl.apply_affine(kurbo::Affine::translate((x0, y0)));
                }
                p = tpl;
            } else {
                p = closed_polygon_path(&[(x0, y0), (x1, y0), (x1, y1), (x0, y1)]);
            }
        }
    }
    Some(p)
}

fn build_custom_bez_path(cust_geom: &OoxmlElement, rect: Rect) -> Option<BezPath> {
    let path_lst = find_child_local(cust_geom, "pathLst")?;
    let mut out = BezPath::new();
    for child in &path_lst.children {
        let OoxmlNode::Element(path_el) = child else {
            continue;
        };
        if path_el.local_name.as_ref() != "path" {
            continue;
        }
        let pw = attr_opt_i64(Some(path_el), "w")
            .filter(|&v| v > 0)
            .map_or(rect.width().max(1.0), |v| v as f64);
        let ph = attr_opt_i64(Some(path_el), "h")
            .filter(|&v| v > 0)
            .map_or(rect.height().max(1.0), |v| v as f64);
        let sx = rect.width() / pw;
        let sy = rect.height() / ph;
        for cmd_node in &path_el.children {
            if out.elements().len() >= MAX_SHAPE_POINTS {
                break;
            }
            let OoxmlNode::Element(cmd) = cmd_node else {
                continue;
            };
            append_custom_path_cmd(cmd, rect.x0, rect.y0, sx, sy, &mut out);
        }
    }
    (!out.elements().is_empty()).then_some(out)
}

fn append_custom_path_cmd(
    cmd: &OoxmlElement,
    ox: f64,
    oy: f64,
    sx: f64,
    sy: f64,
    out: &mut BezPath,
) {
    let pts: Vec<Point> = cmd
        .children
        .iter()
        .filter_map(|n| match n {
            OoxmlNode::Element(pt) if pt.local_name.as_ref() == "pt" => {
                let x = attr_opt_i64(Some(pt), "x")? as f64;
                let y = attr_opt_i64(Some(pt), "y")? as f64;
                Some(Point::new(ox + x * sx, oy + y * sy))
            }
            _ => None,
        })
        .collect();
    match cmd.local_name.as_ref() {
        "moveTo" if !pts.is_empty() => out.move_to(pts[0]),
        "lnTo" if !pts.is_empty() => out.line_to(pts[0]),
        "quadBezTo" if pts.len() >= 2 => out.quad_to(pts[0], pts[1]),
        "cubicBezTo" if pts.len() >= 3 => out.curve_to(pts[0], pts[1], pts[2]),
        "close" => out.close_path(),
        _ => {}
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct TextboxBodyProps {
    pub l_ins: f64,
    pub t_ins: f64,
    pub r_ins: f64,
    pub b_ins: f64,
    pub valign: TextboxVAlign,
    pub vert: BodyTextVertical,
}

pub(crate) fn parse_textbox_body_layout_props(wsp: &OoxmlElement) -> TextboxBodyProps {
    let body_pr = find_child_local(wsp, "bodyPr");
    let l_ins = body_pr
        .and_then(|bp| attr_opt_i64(Some(bp), "lIns"))
        .map_or(DEFAULT_TBX_LR_INSET_PT, emu_i64_to_pt)
        .max(0.0);
    let t_ins = body_pr
        .and_then(|bp| attr_opt_i64(Some(bp), "tIns"))
        .map_or(DEFAULT_TBX_TB_INSET_PT, emu_i64_to_pt)
        .max(0.0);
    let r_ins = body_pr
        .and_then(|bp| attr_opt_i64(Some(bp), "rIns"))
        .map_or(DEFAULT_TBX_LR_INSET_PT, emu_i64_to_pt)
        .max(0.0);
    let b_ins = body_pr
        .and_then(|bp| attr_opt_i64(Some(bp), "bIns"))
        .map_or(DEFAULT_TBX_TB_INSET_PT, emu_i64_to_pt)
        .max(0.0);
    let valign = body_pr
        .and_then(|bp| attr_str(bp, "anchor"))
        .map_or(TextboxVAlign::Top, |s| match s {
            "ctr" => TextboxVAlign::Center,
            "b" => TextboxVAlign::Bottom,
            _ => TextboxVAlign::Top,
        });
    let vert = body_pr
        .and_then(|bp| attr_str(bp, "vert"))
        .and_then(BodyTextVertical::parse_dml)
        .unwrap_or(BodyTextVertical::Horz);
    TextboxBodyProps {
        l_ins,
        t_ins,
        r_ins,
        b_ins,
        valign,
        vert,
    }
}

fn has_linked_txbx_followers(pkg: Option<&OoxmlPackage>, part_id: &PartId, chain_id: u32) -> bool {
    let Some(part) = pkg.and_then(|p| p.part(part_id)) else {
        return false;
    };
    let mut stack = vec![&part.root];
    while let Some(el) = stack.pop() {
        if el.local_name.as_ref() == "linkedTxbx"
            && attr_str(el, "id").and_then(|s| s.trim().parse::<u32>().ok()) == Some(chain_id)
        {
            return true;
        }
        for ch in &el.children {
            if let OoxmlNode::Element(cel) = ch {
                stack.push(cel);
            }
        }
    }
    false
}

fn resolve_linked_textbox_meta(
    container: &OoxmlElement,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
) -> (Option<u32>, Option<u32>) {
    let Some(wsp) = find_descendant_named(container, "wsp") else {
        return (None, None);
    };
    if let Some(linked) = find_child_local(wsp, "linkedTxbx")
        && let Some(chain_id) = attr_str(linked, "id").and_then(|s| s.trim().parse::<u32>().ok())
    {
        let seq = attr_str(linked, "seq")
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(1);
        return (Some(chain_id), Some(seq));
    }
    if let Some(txbx) = find_child_local(wsp, "txbx")
        && let Some(chain_id) = attr_str(txbx, "id").and_then(|s| s.trim().parse::<u32>().ok())
        && has_linked_txbx_followers(pkg, part_id, chain_id)
    {
        return (Some(chain_id), Some(0));
    }
    (None, None)
}

pub(crate) fn vertical_textbox_h_shift(
    inner_w: f64,
    content_w: f64,
    vert_mode: rocx_fonts::VerticalLayoutMode,
    valign: TextboxVAlign,
) -> f64 {
    if vert_mode.stacks_right_to_left() {
        match valign {
            TextboxVAlign::Top => (inner_w - content_w).max(0.0),
            TextboxVAlign::Center => ((inner_w - content_w) * 0.5).max(0.0),
            TextboxVAlign::Bottom => 0.0,
        }
    } else {
        match valign {
            TextboxVAlign::Top => 0.0,
            TextboxVAlign::Center => ((inner_w - content_w) * 0.5).max(0.0),
            TextboxVAlign::Bottom => (inner_w - content_w).max(0.0),
        }
    }
}

fn resolve_textbox_blocks(
    container: &OoxmlElement,
    shape_w: f64,
    shape_h: f64,
    textbox_depth: usize,
    layout_tbx: Option<TextboxLayoutFn<'_>>,
) -> (Arc<[BlockBox]>, bool) {
    if textbox_depth >= MAX_SHAPE_TEXTBOX_DEPTH {
        return (Arc::from([]), false);
    }
    let Some(layout_fn) = layout_tbx else {
        return (Arc::from([]), false);
    };
    let Some(wsp) = find_descendant_named(container, "wsp") else {
        return (Arc::from([]), false);
    };
    let Some(txbx_content) =
        find_child_local(wsp, "txbx").and_then(|tx| find_child_local(tx, "txbxContent"))
    else {
        return (Arc::from([]), false);
    };

    let props = parse_textbox_body_layout_props(wsp);
    let inner_w = (shape_w - props.l_ins - props.r_ins).max(1.0);
    let inner_h = (shape_h - props.t_ins - props.b_ins).max(0.0);
    let vert_mode = props.vert.to_layout_mode();
    let inline_budget = if vert_mode.is_vertical_flow() {
        inner_h.max(1.0)
    } else {
        inner_w
    };
    let mut blocks = layout_fn(txbx_content, inline_budget, textbox_depth + 1, vert_mode);
    if blocks.is_empty() {
        return (Arc::from([]), false);
    }

    if vert_mode.is_vertical_flow() {
        let min_x = blocks
            .iter()
            .map(|b| b.rect().x0)
            .fold(f64::INFINITY, f64::min);
        let max_x = blocks
            .iter()
            .map(|b| b.rect().x1)
            .fold(f64::NEG_INFINITY, f64::max);
        let content_w = if min_x.is_finite() && max_x.is_finite() {
            (max_x - min_x).max(0.0)
        } else {
            0.0
        };
        let has_overflow = content_w > inner_w + 0.01;
        let h_shift = vertical_textbox_h_shift(inner_w, content_w, vert_mode, props.valign);
        let norm_dx = if min_x.is_finite() { -min_x } else { 0.0 };
        crate::section::shift_blocks_xy(&mut blocks, props.l_ins + norm_dx + h_shift, props.t_ins);
        return (Arc::from(blocks), has_overflow);
    }

    let content_h: f64 = blocks.iter().map(|b| b.rect().height()).sum();
    let has_overflow = content_h > inner_h + 0.01;
    let v_shift = match props.valign {
        TextboxVAlign::Top => 0.0,
        TextboxVAlign::Center => ((inner_h - content_h) * 0.5).max(0.0),
        TextboxVAlign::Bottom => (inner_h - content_h).max(0.0),
    };
    crate::section::shift_blocks_xy(&mut blocks, props.l_ins, props.t_ins + v_shift);
    (Arc::from(blocks), has_overflow)
}

struct DmlRunStyle {
    size_pt: f32,
    bold: bool,
    italic: bool,
    font_family: Option<String>,
    color: RgbColor,
    effects: Option<Arc<TextEffectsSpec>>,
}

fn parse_dml_rpr_effects(rpr: Option<&OoxmlElement>, theme: &ThemeCatalog) -> DmlRunStyle {
    let Some(el) = rpr else {
        return DmlRunStyle {
            size_pt: 18.0,
            bold: false,
            italic: false,
            font_family: None,
            color: RgbColor::new(0, 0, 0),
            effects: None,
        };
    };
    let size_pt = attr_opt_i64(Some(el), "sz")
        .filter(|&v| v > 0)
        .map_or(18.0_f32, |v| ((v as f32) / 100.0).clamp(4.0, 200.0));
    let bold = attr_bool(el, "b");
    let italic = attr_bool(el, "i");
    let font_family = find_child_local(el, "latin")
        .and_then(|l| attr_str(l, "typeface"))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|tf| {
            theme
                .resolve_font(tf)
                .map_or_else(|| tf.to_owned(), str::to_owned)
        });
    let mut color = RgbColor::new(0, 0, 0);
    let mut effects = TextEffectsSpec::default();
    let mut has_fx = false;
    if find_child_local(el, "noFill").is_some() {
        effects.text_fill = Some(TextFillEffect::NoFill);
        has_fx = true;
    } else if let Some(sf) = find_child_local(el, "solidFill")
        && let Some((c, alpha)) = resolve_w14_color_rgba(sf, theme)
    {
        color = c;
        if alpha < 0.999 {
            effects.text_fill = Some(TextFillEffect::Solid { color: c, alpha });
            has_fx = true;
        }
    } else if let Some(gf) = find_child_local(el, "gradFill")
        && let Some(fill) = parse_grad_fill(gf, theme)
    {
        match fill {
            ShapeFill::LinearGradient { angle_deg, stops } => {
                if let Some(first) = stops.first() {
                    color = first.color;
                }
                effects.text_fill = Some(TextFillEffect::LinearGradient { angle_deg, stops });
                has_fx = true;
            }
            ShapeFill::RadialGradient {
                center_x,
                center_y,
                stops,
            } => {
                if let Some(first) = stops.first() {
                    color = first.color;
                }
                effects.text_fill = Some(TextFillEffect::RadialGradient {
                    center_x,
                    center_y,
                    stops,
                });
                has_fx = true;
            }
            _ => {}
        }
    }
    if let Some(ln) = find_child_local(el, "ln")
        && find_child_local(ln, "noFill").is_none()
        && (find_child_local(ln, "solidFill").is_some()
            || find_child_local(ln, "gradFill").is_some())
    {
        effects.text_outline = Some(parse_w14_text_outline(ln, theme));
        has_fx = true;
    }
    DmlRunStyle {
        size_pt,
        bold,
        italic,
        font_family,
        color,
        effects: has_fx.then(|| Arc::new(effects)),
    }
}

fn collect_dml_para_runs(
    para: &OoxmlElement,
    part_id: &PartId,
    drawing_id: NodeId,
    theme: &ThemeCatalog,
    measurer: &dyn TextMeasurer,
) -> (Vec<PositionedRun>, f64, f64, f64) {
    let mut runs = Vec::new();
    let mut cur_x = 0.0_f64;
    let mut max_asc = 0.0_f64;
    let mut max_desc = 0.0_f64;
    for ch in &para.children {
        let Some(r_el) = ch.as_element() else {
            continue;
        };
        if r_el.local_name.as_ref() != "r" {
            continue;
        }
        let text = find_child_local(r_el, "t").map(elem_text).unwrap_or_default();
        if text.is_empty() {
            continue;
        }
        let style = parse_dml_rpr_effects(find_child_local(r_el, "rPr"), theme);
        let family = style.font_family.as_deref().unwrap_or("Calibri");
        let spec = FontFallbackSpec {
            ascii: Some(family),
            h_ansi: Some(family),
            east_asia: None,
            cs: Some(family),
            hint: None,
        };
        let opts = ShapingOptions {
            font_size_pt: f64::from(style.size_pt),
            char_scale_pct: 100.0,
            tracking_pt: 0.0,
            optional_ligatures: false,
            kerning_min_pt: None,
            bold: style.bold,
            italic: style.italic,
            small_caps: false,
            ..ShapingOptions::default()
        };
        let Ok(shaped) = measurer.shape_text(&text, &spec, false, Script::Common, &opts) else {
            continue;
        };
        let mut pen_x = cur_x;
        let mut glyphs = Vec::with_capacity(shaped.glyphs.len());
        for g in &shaped.glyphs {
            glyphs.push(GlyphPositionSlot {
                glyph_id: g.glyph_id,
                cluster_utf16: 0,
                x_pt: (pen_x + g.x_offset_pt) as f32,
                y_pt: g.y_offset_pt as f32,
                advance_pt: g.x_advance_pt as f32,
                utf16_len: 0,
            });
            pen_x += g.x_advance_pt;
        }
        let w = if glyphs.is_empty() {
            shaped.width_pt
        } else {
            pen_x - cur_x
        };
        let asc = shaped.ascent_pt.max(0.7 * f64::from(style.size_pt));
        let desc = shaped.descent_pt.max(0.18 * f64::from(style.size_pt));
        max_asc = max_asc.max(asc);
        max_desc = max_desc.max(desc);
        runs.push(PositionedRun {
            part_id: part_id.clone(),
            paragraph_id: drawing_id,
            utf16_start: 0,
            utf16_len: 0,
            is_rtl: false,
            x_pt: cur_x,
            baseline_y_pt: 0.0,
            width_pt: w,
            ascent_pt: asc,
            descent_pt: desc,
            font_key: shaped.font_key,
            font_size_pt: style.size_pt,
            synthesis: shaped.synthesis,
            color: style.color,
            underline: UnderlineStyle::None,
            underline_color: None,
            strike: false,
            double_strike: false,
            baseline_shift_pt: 0.0,
            vertical_align: VerticalAlign::Baseline,
            kind: PositionedRunKind::Text,
            revision_decoration: None,
            hyperlink_target: None,
            glyphs: Arc::from(glyphs),
            extras: PositionedRunExtras::pack(None, Some(Arc::new(text)), style.effects),
            vertical_orientation: rocx_fonts::VerticalRunOrientation::Horizontal,
            emphasis_mark: rocx_contracts::EmphasisMark::None,
            legacy_effects: LegacyTextEffects::default(),
        });
        cur_x += w;
    }
    (runs, cur_x, max_asc, max_desc)
}

fn resolve_dml_txbody_blocks(
    container: &OoxmlElement,
    part_id: &PartId,
    drawing_id: NodeId,
    shape_w: f64,
    shape_h: f64,
    theme: &ThemeCatalog,
    measurer: Option<&dyn TextMeasurer>,
) -> (Arc<[BlockBox]>, bool) {
    let Some(measurer) = measurer else {
        return (Arc::from([]), false);
    };
    let Some(tx_body) = find_descendant_named(container, "txBody") else {
        return (Arc::from([]), false);
    };
    let body_pr = find_child_local(tx_body, "bodyPr");
    let l_ins = body_pr
        .and_then(|bp| attr_opt_i64(Some(bp), "lIns"))
        .map_or(DEFAULT_TBX_LR_INSET_PT, emu_i64_to_pt)
        .max(0.0);
    let t_ins = body_pr
        .and_then(|bp| attr_opt_i64(Some(bp), "tIns"))
        .map_or(DEFAULT_TBX_TB_INSET_PT, emu_i64_to_pt)
        .max(0.0);
    let r_ins = body_pr
        .and_then(|bp| attr_opt_i64(Some(bp), "rIns"))
        .map_or(DEFAULT_TBX_LR_INSET_PT, emu_i64_to_pt)
        .max(0.0);
    let b_ins = body_pr
        .and_then(|bp| attr_opt_i64(Some(bp), "bIns"))
        .map_or(DEFAULT_TBX_TB_INSET_PT, emu_i64_to_pt)
        .max(0.0);
    let inner_w = (shape_w - l_ins - r_ins).max(1.0);
    let inner_h = (shape_h - t_ins - b_ins).max(0.0);

    let mut lines = Vec::new();
    let mut cur_y = 0.0_f64;
    for ch in &tx_body.children {
        let Some(p_el) = ch.as_element() else {
            continue;
        };
        if p_el.local_name.as_ref() != "p" {
            continue;
        }
        let (mut runs, line_w, asc, desc) =
            collect_dml_para_runs(p_el, part_id, drawing_id, theme, measurer);
        if runs.is_empty() {
            continue;
        }
        let align = find_child_local(p_el, "pPr")
            .and_then(|pp| attr_str(pp, "algn"))
            .unwrap_or("l");
        let dx = match align {
            "ctr" => ((inner_w - line_w) * 0.5).max(0.0),
            "r" => (inner_w - line_w).max(0.0),
            _ => 0.0,
        };
        let baseline_y = cur_y + asc;
        for run in &mut runs {
            run.x_pt += dx;
            run.baseline_y_pt = baseline_y;
            let mut gs: Vec<GlyphPositionSlot> = run.glyphs.to_vec();
            for g in &mut gs {
                g.x_pt += dx as f32;
                g.y_pt += baseline_y as f32;
            }
            run.glyphs = Arc::from(gs);
        }
        let line_h = (asc + desc).max(1.0);
        let line_rect = Rect::new(0.0, cur_y, inner_w, cur_y + line_h);
        let idx = lines.len();
        lines.push(LineBox {
            line_index: idx,
            rect: line_rect,
            baseline_y_pt: baseline_y,
            ascent_pt: asc,
            descent_pt: desc,
            is_rtl: false,
            is_last_line_of_paragraph: true,
            ended_by_manual_break: false,
            ended_by_page_break: false,
            ended_with_hyphen: false,
            utf16_start: 0,
            utf16_end: 0,
            runs: Arc::from(runs),
            spacers: Arc::from([]),
            list_bullet_image: None,
            tab_leaders: Arc::from([]),
            shadings: Arc::from([]),
            inline_borders: Arc::from([]),
            formatting_marks: Arc::from([]),
            proof_squiggles: Arc::from([]),
            language_spans: Arc::from([]),
            has_change_bar: false,
            change_bar_author_color: None,
            vertical_mode: VerticalLayoutMode::Horizontal,
        });
        cur_y += line_h;
    }
    if lines.is_empty() {
        return (Arc::from([]), false);
    }
    let valign = body_pr
        .and_then(|bp| attr_str(bp, "anchor"))
        .map_or(TextboxVAlign::Top, |s| match s {
            "ctr" => TextboxVAlign::Center,
            "b" => TextboxVAlign::Bottom,
            _ => TextboxVAlign::Top,
        });
    let v_shift = match valign {
        TextboxVAlign::Top => 0.0,
        TextboxVAlign::Center => ((inner_h - cur_y) * 0.5).max(0.0),
        TextboxVAlign::Bottom => (inner_h - cur_y).max(0.0),
    };
    let para_rect = Rect::new(0.0, 0.0, inner_w, cur_y);
    let mut blocks = vec![BlockBox::Paragraph(Arc::new(ParagraphBox {
        part_id: part_id.clone(),
        paragraph_id: drawing_id,
        style_id: None,
        rect: para_rect,
        content_rect: para_rect,
        utf16_len: 0,
        is_rtl: false,
        empty_line_height_pt: 12.0,
        empty_baseline_y_pt: 10.0,
        empty_caret_x_pt: 0.0,
        lines: Arc::from(lines),
        borders: Arc::from([]),
        shadings: Arc::from([]),
        proof_spans: Arc::from([]),
        proof_squiggles: Arc::from([]),
        space_before_collapsed_pt: 0.0,
        space_after_collapsed_pt: 0.0,
        contextual_spacing_applied: false,
        keep_next: false,
        keep_lines: false,
        page_break_before: false,
        vertical_mode: VerticalLayoutMode::Horizontal,
        sdt_controls: Arc::from([]),
    }))];
    crate::section::shift_blocks_xy(&mut blocks, l_ins, t_ins + v_shift);
    (Arc::from(blocks), cur_y > inner_h + 0.01)
}

fn parse_position_h(anchor_el: &OoxmlElement) -> (DrawingAnchorRelH, AnchorPosCoordH) {
    let Some(pos_h) = find_child_local(anchor_el, "positionH") else {
        return (DrawingAnchorRelH::Column, AnchorPosCoordH::OffsetPt(0.0));
    };
    let rel = match attr_str(pos_h, "relativeFrom").unwrap_or("column") {
        "character" => DrawingAnchorRelH::Character,
        "margin" => DrawingAnchorRelH::Margin,
        "page" => DrawingAnchorRelH::Page,
        "leftMargin" => DrawingAnchorRelH::LeftMargin,
        "rightMargin" => DrawingAnchorRelH::RightMargin,
        "insideMargin" => DrawingAnchorRelH::InsideMargin,
        "outsideMargin" => DrawingAnchorRelH::OutsideMargin,
        _ => DrawingAnchorRelH::Column,
    };
    if let Some(align_el) = find_child_local(pos_h, "align") {
        let align = match elem_text(align_el).as_str() {
            "center" => AnchorAlignH::Center,
            "right" => AnchorAlignH::Right,
            "inside" => AnchorAlignH::Inside,
            "outside" => AnchorAlignH::Outside,
            _ => AnchorAlignH::Left,
        };
        return (rel, AnchorPosCoordH::Align(align));
    }
    let offset = find_child_local(pos_h, "posOffset")
        .and_then(|el| elem_text(el).trim().parse::<i64>().ok())
        .map_or(0.0, emu_i64_to_pt);
    (rel, AnchorPosCoordH::OffsetPt(offset))
}

fn parse_position_v(anchor_el: &OoxmlElement) -> (DrawingAnchorRelV, AnchorPosCoordV) {
    let Some(pos_v) = find_child_local(anchor_el, "positionV") else {
        return (DrawingAnchorRelV::Paragraph, AnchorPosCoordV::OffsetPt(0.0));
    };
    let rel = match attr_str(pos_v, "relativeFrom").unwrap_or("paragraph") {
        "line" => DrawingAnchorRelV::Line,
        "margin" => DrawingAnchorRelV::Margin,
        "page" => DrawingAnchorRelV::Page,
        "topMargin" => DrawingAnchorRelV::TopMargin,
        "bottomMargin" => DrawingAnchorRelV::BottomMargin,
        "insideMargin" => DrawingAnchorRelV::InsideMargin,
        "outsideMargin" => DrawingAnchorRelV::OutsideMargin,
        _ => DrawingAnchorRelV::Paragraph,
    };
    if let Some(align_el) = find_child_local(pos_v, "align") {
        let align = match elem_text(align_el).as_str() {
            "center" => AnchorAlignV::Center,
            "bottom" => AnchorAlignV::Bottom,
            "inside" => AnchorAlignV::Inside,
            "outside" => AnchorAlignV::Outside,
            _ => AnchorAlignV::Top,
        };
        return (rel, AnchorPosCoordV::Align(align));
    }
    let offset = find_child_local(pos_v, "posOffset")
        .and_then(|el| elem_text(el).trim().parse::<i64>().ok())
        .map_or(0.0, emu_i64_to_pt);
    (rel, AnchorPosCoordV::OffsetPt(offset))
}

fn parse_wrap_mode(anchor_el: &OoxmlElement) -> (DrawingWrapKind, DrawingWrapText, Vec<Point>) {
    if find_child_local(anchor_el, "wrapTopAndBottom").is_some() {
        return (
            DrawingWrapKind::TopAndBottom,
            DrawingWrapText::BothSides,
            Vec::new(),
        );
    }
    if let Some(el) = find_child_local(anchor_el, "wrapSquare") {
        return (DrawingWrapKind::Square, parse_wrap_text(el), Vec::new());
    }
    if let Some(el) = find_child_local(anchor_el, "wrapTight") {
        let poly = parse_wrap_polygon(el);
        return (DrawingWrapKind::Tight, parse_wrap_text(el), poly);
    }
    if let Some(el) = find_child_local(anchor_el, "wrapThrough") {
        let poly = parse_wrap_polygon(el);
        return (DrawingWrapKind::Through, parse_wrap_text(el), poly);
    }
    (
        DrawingWrapKind::None,
        DrawingWrapText::BothSides,
        Vec::new(),
    )
}

fn parse_wrap_text(wrap_el: &OoxmlElement) -> DrawingWrapText {
    match attr_str(wrap_el, "wrapText").unwrap_or("bothSides") {
        "left" => DrawingWrapText::Left,
        "right" => DrawingWrapText::Right,
        "largest" => DrawingWrapText::Largest,
        _ => DrawingWrapText::BothSides,
    }
}

fn parse_wrap_polygon(wrap_el: &OoxmlElement) -> Vec<Point> {
    let Some(poly_el) = find_child_local(wrap_el, "wrapPolygon") else {
        return Vec::new();
    };
    let mut pts = Vec::new();
    for child in &poly_el.children {
        if pts.len() >= MAX_SHAPE_POINTS {
            break;
        }
        let OoxmlNode::Element(pt) = child else {
            continue;
        };
        if matches!(pt.local_name.as_ref(), "start" | "lineTo")
            && let (Some(x), Some(y)) = (attr_opt_i64(Some(pt), "x"), attr_opt_i64(Some(pt), "y"))
        {
            let nx = (x as f64 / SVG_WRAP_DIVISOR).clamp(-1.0, 2.0);
            let ny = (y as f64 / SVG_WRAP_DIVISOR).clamp(-1.0, 2.0);
            pts.push(Point::new(nx, ny));
        }
    }
    pts
}

fn resolve_coord_h(parsed: &ParsedAnchoredDrawing, ctx: &AnchorResolveCtx) -> f64 {
    let is_even_1based = !ctx.page_index.is_multiple_of(2);
    let odd_or_unmirrored = !ctx.mirror_margins || !is_even_1based;
    let (rx0, rx1) = match parsed.rel_h {
        DrawingAnchorRelH::Page => (ctx.page_rect.x0, ctx.page_rect.x1),
        DrawingAnchorRelH::Margin => (ctx.margin_rect.x0, ctx.margin_rect.x1),
        DrawingAnchorRelH::Column => (ctx.col_rect.x0, ctx.col_rect.x1),
        DrawingAnchorRelH::Character => (ctx.anchor_char_x_pt, ctx.col_rect.x1),
        DrawingAnchorRelH::LeftMargin => (ctx.page_rect.x0, ctx.margin_rect.x0),
        DrawingAnchorRelH::RightMargin => (ctx.margin_rect.x1, ctx.page_rect.x1),
        DrawingAnchorRelH::InsideMargin => {
            if odd_or_unmirrored {
                (ctx.page_rect.x0, ctx.margin_rect.x0)
            } else {
                (ctx.margin_rect.x1, ctx.page_rect.x1)
            }
        }
        DrawingAnchorRelH::OutsideMargin => {
            if odd_or_unmirrored {
                (ctx.margin_rect.x1, ctx.page_rect.x1)
            } else {
                (ctx.page_rect.x0, ctx.margin_rect.x0)
            }
        }
    };
    match parsed.coord_h {
        AnchorPosCoordH::OffsetPt(off) => rx0 + off,
        AnchorPosCoordH::Align(align) => {
            let eff = match align {
                AnchorAlignH::Inside => {
                    if odd_or_unmirrored {
                        AnchorAlignH::Left
                    } else {
                        AnchorAlignH::Right
                    }
                }
                AnchorAlignH::Outside => {
                    if odd_or_unmirrored {
                        AnchorAlignH::Right
                    } else {
                        AnchorAlignH::Left
                    }
                }
                other => other,
            };
            match eff {
                AnchorAlignH::Left => rx0,
                AnchorAlignH::Center => rx0 + 0.5 * ((rx1 - rx0) - parsed.rot_w_pt),
                AnchorAlignH::Right => rx1 - parsed.rot_w_pt,
                AnchorAlignH::Inside | AnchorAlignH::Outside => rx0,
            }
        }
    }
}

fn resolve_coord_v(parsed: &ParsedAnchoredDrawing, ctx: &AnchorResolveCtx) -> f64 {
    let (ry0, ry1) = match parsed.rel_v {
        DrawingAnchorRelV::Page => (ctx.page_rect.y0, ctx.page_rect.y1),
        DrawingAnchorRelV::Margin | DrawingAnchorRelV::InsideMargin => {
            (ctx.margin_rect.y0, ctx.margin_rect.y1)
        }
        DrawingAnchorRelV::Paragraph => (ctx.anchor_para_y_pt, ctx.margin_rect.y1),
        DrawingAnchorRelV::Line => (ctx.anchor_line_y_pt, ctx.margin_rect.y1),
        DrawingAnchorRelV::TopMargin => (ctx.page_rect.y0, ctx.margin_rect.y0),
        DrawingAnchorRelV::BottomMargin | DrawingAnchorRelV::OutsideMargin => {
            (ctx.margin_rect.y1, ctx.page_rect.y1)
        }
    };
    match parsed.coord_v {
        AnchorPosCoordV::OffsetPt(off) => ry0 + off,
        AnchorPosCoordV::Align(align) => match align {
            AnchorAlignV::Top | AnchorAlignV::Inside => ry0,
            AnchorAlignV::Center => ry0 + 0.5 * ((ry1 - ry0) - parsed.rot_h_pt),
            AnchorAlignV::Bottom | AnchorAlignV::Outside => ry1 - parsed.rot_h_pt,
        },
    }
}

fn rotated_aabb(w: f64, h: f64, deg: f64) -> (f64, f64) {
    if deg.abs() < 1e-6 {
        return (w, h);
    }
    let rad = deg.to_radians();
    let (s, c) = (rad.sin().abs(), rad.cos().abs());
    (w * c + h * s, w * s + h * c)
}

pub(crate) fn emu_i64_to_pt(emu: i64) -> f64 {
    Emu(emu).to_points().value()
}

fn attr_emu_pt(el: &OoxmlElement, local: &str) -> f64 {
    attr_opt_i64(Some(el), local)
        .map_or(0.0, |v| emu_i64_to_pt(v).clamp(0.0, MAX_DRAWING_EXTENT_PT))
}

pub(crate) fn attr_str<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

pub(crate) fn attr_opt_i64(el: Option<&OoxmlElement>, local: &str) -> Option<i64> {
    attr_str(el?, local)?.trim().parse::<i64>().ok()
}

fn attr_bool(el: &OoxmlElement, local: &str) -> bool {
    matches!(attr_str(el, local), Some("1" | "true" | "on"))
}

fn elem_text(el: &OoxmlElement) -> String {
    let mut s = String::new();
    for child in &el.children {
        if let OoxmlNode::Text(t) = child {
            s.push_str(&t.value);
        }
    }
    s
}

pub(crate) fn find_child_local<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    el.children.iter().find_map(|c| match c {
        OoxmlNode::Element(ce) if ce.local_name.as_ref() == local => Some(ce.as_ref()),
        _ => None,
    })
}

pub(crate) fn find_descendant_named<'a>(root: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    let mut queue = std::collections::VecDeque::from([root]);
    let mut visited = 0_usize;
    while let Some(el) = queue.pop_front() {
        visited += 1;
        if visited > MAX_THEME_SEARCH_NODES {
            break;
        }
        if el.local_name.as_ref() == local {
            return Some(el);
        }
        for child in &el.children {
            if let OoxmlNode::Element(ce) = child {
                queue.push_back(ce);
            }
        }
    }
    None
}

struct VmlResolvedShape {
    unrotated_w: f64,
    unrotated_h: f64,
    behind_doc: bool,
    rel_h: DrawingAnchorRelH,
    coord_h: AnchorPosCoordH,
    rel_v: DrawingAnchorRelV,
    coord_v: AnchorPosCoordV,
    wrap_kind: DrawingWrapKind,
    drawing: DrawingBox,
}

fn find_primary_vml_shape(pict: &OoxmlElement) -> Option<&OoxmlElement> {
    pict.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|el| {
            matches!(
                el.local_name.as_ref(),
                "shape" | "rect" | "roundrect" | "oval"
            )
        })
        .map(AsRef::as_ref)
}

fn is_vml_watermark_shape(shape: &OoxmlElement, props: &BTreeMap<String, String>) -> bool {
    if attr_str(shape, "id").is_some_and(|id| {
        let low = id.to_ascii_lowercase();
        low.contains("watermark") || low.contains("powerpluswatermark")
    }) {
        return true;
    }
    if find_child_local(shape, "textpath").is_some() {
        return true;
    }
    let is_abs_back = props
        .get("position")
        .is_some_and(|p| p.eq_ignore_ascii_case("absolute"))
        && props
            .get("z-index")
            .and_then(|z| z.trim().parse::<i64>().ok())
            .is_some_and(|z| z < 0);
    is_abs_back
        && find_descendant_named(shape, "imagedata").is_some()
        && find_descendant_named(shape, "textbox").is_none()
}

fn parse_vml_color_attr(raw: &str) -> Option<RgbColor> {
    let base = raw.split('[').next().unwrap_or(raw).trim();
    if base.is_empty() || base.eq_ignore_ascii_case("none") || base.eq_ignore_ascii_case("auto") {
        return None;
    }
    parse_vml_color(base)
}

fn parse_vml_fill_and_stroke(shape: &OoxmlElement) -> (Option<RgbColor>, Option<RgbColor>, f64) {
    let fill_off = matches!(attr_str(shape, "filled"), Some("f" | "false" | "0"))
        || find_child_local(shape, "fill")
            .is_some_and(|f| matches!(attr_str(f, "on"), Some("f" | "false" | "0")));
    let fill_color = if fill_off {
        None
    } else {
        attr_str(shape, "fillcolor").and_then(parse_vml_color_attr)
    };

    let stroke_off = matches!(attr_str(shape, "stroked"), Some("f" | "false" | "0"))
        || find_child_local(shape, "stroke")
            .is_some_and(|s| matches!(attr_str(s, "on"), Some("f" | "false" | "0")));
    let stroke_color = if stroke_off {
        None
    } else {
        attr_str(shape, "strokecolor").and_then(parse_vml_color_attr)
    };
    let stroke_weight = if stroke_color.is_some() {
        attr_str(shape, "strokeweight")
            .and_then(parse_css_length_pt)
            .unwrap_or(0.75)
            .clamp(0.1, 24.0)
    } else {
        0.0
    };
    (fill_color, stroke_color, stroke_weight)
}

fn parse_vml_textbox_insets(tbx: &OoxmlElement) -> (f64, f64, f64, f64) {
    let mut vals = [
        DEFAULT_TBX_LR_INSET_PT,
        DEFAULT_TBX_TB_INSET_PT,
        DEFAULT_TBX_LR_INSET_PT,
        DEFAULT_TBX_TB_INSET_PT,
    ];
    let Some(raw) = attr_str(tbx, "inset") else {
        return (vals[0], vals[1], vals[2], vals[3]);
    };
    for (idx, part) in raw.split(',').take(4).enumerate() {
        if let Some(pt) = parse_css_length_pt(part) {
            vals[idx] = pt.max(0.0);
        }
    }
    (vals[0], vals[1], vals[2], vals[3])
}

fn parse_vml_textbox(
    shape: &OoxmlElement,
    width_pt: f64,
    height_pt: f64,
    valign: TextboxVAlign,
    opts: DrawingResolveOptions<'_, '_>,
) -> (Arc<[BlockBox]>, bool) {
    if opts.textbox_depth >= MAX_SHAPE_TEXTBOX_DEPTH {
        return (Arc::from([]), false);
    }
    let Some(layout_fn) = opts.layout_tbx else {
        return (Arc::from([]), false);
    };
    let Some(tbx) = find_descendant_named(shape, "textbox") else {
        return (Arc::from([]), false);
    };
    let Some(txbx_content) = find_descendant_named(tbx, "txbxContent") else {
        return (Arc::from([]), false);
    };
    let (l_ins, t_ins, r_ins, b_ins) = parse_vml_textbox_insets(tbx);
    let inner_w = (width_pt - l_ins - r_ins).max(12.0);
    let inner_h = (height_pt - t_ins - b_ins).max(0.0);
    let mut blocks = layout_fn(
        txbx_content,
        inner_w,
        opts.textbox_depth + 1,
        VerticalLayoutMode::Horizontal,
    );
    if blocks.is_empty() {
        return (Arc::from([]), false);
    }
    let content_h: f64 = blocks.iter().map(|b| b.rect().height()).sum();
    let has_overflow = content_h > inner_h + 0.01;
    let v_shift = match valign {
        TextboxVAlign::Top => 0.0,
        TextboxVAlign::Center => ((inner_h - content_h) * 0.5).max(0.0),
        TextboxVAlign::Bottom => (inner_h - content_h).max(0.0),
    };
    crate::section::shift_blocks_xy(&mut blocks, l_ins, t_ins + v_shift);
    (Arc::from(blocks), has_overflow)
}

fn parse_vml_anchors(
    props: &BTreeMap<String, String>,
) -> (
    DrawingAnchorRelH,
    AnchorPosCoordH,
    DrawingAnchorRelV,
    AnchorPosCoordV,
) {
    let rel_h = match props
        .get("mso-position-horizontal-relative")
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("page") => DrawingAnchorRelH::Page,
        Some("margin") => DrawingAnchorRelH::Margin,
        Some("left-margin-area") => DrawingAnchorRelH::LeftMargin,
        Some("right-margin-area") => DrawingAnchorRelH::RightMargin,
        Some("inner-margin-area") => DrawingAnchorRelH::InsideMargin,
        Some("outer-margin-area") => DrawingAnchorRelH::OutsideMargin,
        _ => DrawingAnchorRelH::Column,
    };
    let margin_l = props
        .get("margin-left")
        .or_else(|| props.get("left"))
        .and_then(|v| parse_css_length_pt(v))
        .unwrap_or(0.0);
    let coord_h = match props
        .get("mso-position-horizontal")
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("left") => AnchorPosCoordH::Align(AnchorAlignH::Left),
        Some("center") => AnchorPosCoordH::Align(AnchorAlignH::Center),
        Some("right") => AnchorPosCoordH::Align(AnchorAlignH::Right),
        Some("inside") => AnchorPosCoordH::Align(AnchorAlignH::Inside),
        Some("outside") => AnchorPosCoordH::Align(AnchorAlignH::Outside),
        _ => AnchorPosCoordH::OffsetPt(margin_l),
    };
    let rel_v = match props
        .get("mso-position-vertical-relative")
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("page") => DrawingAnchorRelV::Page,
        Some("margin") => DrawingAnchorRelV::Margin,
        Some("line") => DrawingAnchorRelV::Line,
        Some("top-margin-area") => DrawingAnchorRelV::TopMargin,
        Some("bottom-margin-area") => DrawingAnchorRelV::BottomMargin,
        Some("inner-margin-area") => DrawingAnchorRelV::InsideMargin,
        Some("outer-margin-area") => DrawingAnchorRelV::OutsideMargin,
        _ => DrawingAnchorRelV::Paragraph,
    };
    let margin_t = props
        .get("margin-top")
        .or_else(|| props.get("top"))
        .and_then(|v| parse_css_length_pt(v))
        .unwrap_or(0.0);
    let coord_v = match props
        .get("mso-position-vertical")
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("top") => AnchorPosCoordV::Align(AnchorAlignV::Top),
        Some("center") => AnchorPosCoordV::Align(AnchorAlignV::Center),
        Some("bottom") => AnchorPosCoordV::Align(AnchorAlignV::Bottom),
        Some("inside") => AnchorPosCoordV::Align(AnchorAlignV::Inside),
        Some("outside") => AnchorPosCoordV::Align(AnchorAlignV::Outside),
        _ => AnchorPosCoordV::OffsetPt(margin_t),
    };
    (rel_h, coord_h, rel_v, coord_v)
}

fn resolve_vml_imagedata(
    shape: &OoxmlElement,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
    opts: &DrawingResolveOptions<'_, '_>,
) -> (Option<Arc<str>>, Option<(f64, f64)>) {
    let Some(package) = pkg else {
        return (None, None);
    };
    let Some(img) = find_descendant_named(shape, "imagedata") else {
        return (None, None);
    };
    let Some(rel_id) = any_rel_attr(img) else {
        return (None, None);
    };
    let Some(target) = resolve_rel_target(package, part_id, rel_id) else {
        return (None, None);
    };
    let probed = if let Some(map) = opts.preprobed_media
        && let Some(info) = lookup_preprobed(map, target)
    {
        Some(preprobed_natural_pt(info))
    } else if !opts.strict_sandbox_media {
        package
            .raw_part(target)
            .and_then(|bytes| probe_image_natural_size_pt(bytes, None))
    } else {
        None
    };
    (Some(Arc::from(rel_id)), probed)
}

fn parse_vml_wrap_kind(shape: &OoxmlElement) -> DrawingWrapKind {
    let Some(wrap_el) = find_child_local(shape, "wrap") else {
        return DrawingWrapKind::None;
    };
    match attr_str(wrap_el, "type")
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("square") => DrawingWrapKind::Square,
        Some("tight") => DrawingWrapKind::Tight,
        Some("through") => DrawingWrapKind::Through,
        Some("topandbottom") => DrawingWrapKind::TopAndBottom,
        _ => DrawingWrapKind::None,
    }
}

fn resolve_vml_pict_shape(
    pict: &OoxmlElement,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
    opts: DrawingResolveOptions<'_, '_>,
) -> Option<VmlResolvedShape> {
    let shape = find_primary_vml_shape(pict)?;
    let css = attr_str(shape, "style").unwrap_or("");
    let props = parse_css_props(css);
    if is_vml_watermark_shape(shape, &props) {
        return None;
    }

    let (embed_rel_id, probed_pt) = resolve_vml_imagedata(shape, part_id, pkg, &opts);
    let (def_w, def_h) = probed_pt.unwrap_or((144.0, 72.0));
    let width_pt = props
        .get("width")
        .and_then(|v| parse_css_length_pt(v))
        .unwrap_or(def_w)
        .clamp(1.0, MAX_DRAWING_EXTENT_PT);
    let height_pt = props
        .get("height")
        .and_then(|v| parse_css_length_pt(v))
        .unwrap_or(def_h)
        .clamp(1.0, MAX_DRAWING_EXTENT_PT);

    let valign = match props
        .get("v-text-anchor")
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("middle") => TextboxVAlign::Center,
        Some("bottom") => TextboxVAlign::Bottom,
        _ => TextboxVAlign::Top,
    };
    let (textbox_blocks, has_overflow) = parse_vml_textbox(shape, width_pt, height_pt, valign, opts);
    let (fill_color, stroke_color, stroke_width_pt) = parse_vml_fill_and_stroke(shape);
    if textbox_blocks.is_empty()
        && embed_rel_id.is_none()
        && fill_color.is_none()
        && stroke_color.is_none()
    {
        return None;
    }

    let local_rect = Rect::new(0.0, 0.0, width_pt, height_pt);
    let vector_path = if fill_color.is_some() || stroke_color.is_some() {
        let preset = match shape.local_name.as_ref() {
            "oval" => "ellipse",
            "roundrect" => "roundRect",
            _ => "rect",
        };
        build_preset_bez_path(preset, local_rect, &[])
    } else {
        None
    };

    let behind_doc = props
        .get("z-index")
        .and_then(|z| z.trim().parse::<i64>().ok())
        .is_some_and(|z| z < 0);
    let (rel_h, coord_h, rel_v, coord_v) = parse_vml_anchors(&props);
    let wrap_kind = parse_vml_wrap_kind(shape);

    Some(VmlResolvedShape {
        unrotated_w: width_pt,
        unrotated_h: height_pt,
        behind_doc,
        rel_h,
        coord_h,
        rel_v,
        coord_v,
        wrap_kind,
        drawing: DrawingBox {
            node_id: pict.id,
            part_id: part_id.clone(),
            embed_rel_id,
            rect: local_rect,
            rotation_deg: 0.0,
            flip_h: false,
            flip_v: false,
            opacity: 1.0,
            crop: CropRectFraction::default(),
            vector_path,
            fill_color,
            stroke_color,
            stroke_width_pt,
            textbox_blocks,
            image_effects: None,
            stroke_dash: ShapeStrokeDash::Solid,
            linked_txbx_id: None,
            linked_txbx_seq: None,
            has_overflow,
            diagram_shapes: Arc::from([]),
            attachment_card: None,
            shape_fill: None,
            text_warp: None,
        },
    })
}

fn parse_anchored_vml_pict(
    pict: &OoxmlElement,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
    opts: DrawingResolveOptions<'_, '_>,
) -> Option<ParsedAnchoredDrawing> {
    let vml = resolve_vml_pict_shape(pict, part_id, pkg, opts)?;
    Some(ParsedAnchoredDrawing {
        node_id: pict.id,
        rel_h: vml.rel_h,
        coord_h: vml.coord_h,
        rel_v: vml.rel_v,
        coord_v: vml.coord_v,
        behind_doc: vml.behind_doc,
        allow_overlap: true,
        layout_in_cell: false,
        wrap_kind: vml.wrap_kind,
        wrap_text: DrawingWrapText::BothSides,
        wrap_dist: DrawingWrapPaddingPt::default(),
        norm_polygon: Vec::new(),
        unrotated_w_pt: vml.unrotated_w,
        unrotated_h_pt: vml.unrotated_h,
        rot_w_pt: vml.unrotated_w,
        rot_h_pt: vml.unrotated_h,
        effect_extent: DrawingWrapPaddingPt::default(),
        drawing: vml.drawing,
    })
}

fn resolve_inline_vml_pict(
    pict: &OoxmlElement,
    part_id: &PartId,
    pkg: Option<&OoxmlPackage>,
    opts: DrawingResolveOptions<'_, '_>,
) -> Option<ResolvedInlineDrawing> {
    let vml = resolve_vml_pict_shape(pict, part_id, pkg, opts)?;
    Some(ResolvedInlineDrawing {
        occupied_w_pt: vml.unrotated_w,
        occupied_h_pt: vml.unrotated_h,
        box_offset_x_pt: 0.0,
        box_offset_y_pt: 0.0,
        drawing: vml.drawing,
    })
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::sync::Arc;

    use image::{ImageBuffer, ImageFormat, Rgba};
    use kurbo::{Point, Rect};
    use rocx_contracts::{NodeId, PartId};
    use rocx_store::{
        NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlText, PrefixTag,
        REL_TYPE_IMAGE, TargetMode, XmlNamespace, add_relationship, ensure_raw_part,
    };

    use super::{
        AnchorAlignH, AnchorAlignV, AnchorPosCoordH, AnchorPosCoordV, AnchorResolveCtx,
        CropRectFraction, DrawingAnchorRelH, DrawingAnchorRelV, DrawingWrapKind,
        DrawingWrapPaddingPt, DrawingWrapText, ParsedAnchoredDrawing, WrapObstacle,
        available_segments_for_band, build_custom_bez_path, build_preset_bez_path,
        count_external_css_refs, drawing_is_anchored, fit_image_size_to_bounds_pt,
        next_obstacle_clear_y, parse_anchored_drawing, probe_image_natural_size_pt,
        probe_raster_dimensions, probe_raster_dpi, probe_svg_dimensions, resolve_anchor_placement,
        resolve_inline_drawing,
    };
    use crate::compat::CompatibilityProfile;
    use crate::limits::{MAX_SHAPE_TEXTBOX_DEPTH, MAX_SVG_BYTES};
    use crate::model::DrawingBox;
    use crate::theme::{RgbColor, ThemeCatalog};

    fn make_png_bytes(w: u32, h: u32) -> Vec<u8> {
        let img = ImageBuffer::<Rgba<u8>, Vec<u8>>::new(w, h);
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, ImageFormat::Png)
            .expect("encode png");
        out.into_inner()
    }

    fn attr(ns: XmlNamespace, name: &str, val: &str) -> OoxmlAttribute {
        OoxmlAttribute {
            namespace: ns,
            local_name: Arc::from(name),
            prefix: None,
            value: Box::from(val),
        }
    }

    fn el(
        ns: XmlNamespace,
        prefix: PrefixTag,
        name: &str,
        attrs: Vec<OoxmlAttribute>,
        children: Vec<OoxmlNode>,
    ) -> OoxmlElement {
        OoxmlElement {
            id: NodeId(1),
            kind: NodeKind::Generic,
            prefix_tag: prefix,
            namespace: ns,
            local_name: Arc::from(name),
            meta: None,
            attributes: attrs.into_boxed_slice(),
            children: children.into_boxed_slice(),
        }
    }

    fn el_n(
        ns: XmlNamespace,
        prefix: PrefixTag,
        name: &str,
        attrs: Vec<OoxmlAttribute>,
        children: Vec<OoxmlNode>,
    ) -> OoxmlNode {
        OoxmlNode::Element(Arc::new(el(ns, prefix, name, attrs, children)))
    }

    fn txt_n(id: u64, value: &str) -> OoxmlNode {
        OoxmlNode::Text(Arc::new(OoxmlText {
            id: NodeId(id),
            value: Box::from(value),
        }))
    }

    fn pkg_with_sample_png() -> (OoxmlPackage, PartId, String) {
        let mut pkg = OoxmlPackage::new_blank();
        let main_part = pkg.main_part_id().clone();
        let media_part = PartId::new("word/media/image1.png").expect("media part id");
        ensure_raw_part(&mut pkg, media_part, "image/png", make_png_bytes(32, 24))
            .expect("ensure raw image part");
        let rel_id = add_relationship(
            &mut pkg,
            Some(&main_part),
            REL_TYPE_IMAGE,
            "media/image1.png",
            TargetMode::Internal,
        )
        .expect("add image rel");
        (pkg, main_part, rel_id)
    }

    fn sample_pic_node(rel_id: &str, styled: bool) -> OoxmlNode {
        let blip = el_n(
            XmlNamespace::DrawingMl,
            PrefixTag::A,
            "blip",
            vec![attr(XmlNamespace::Rels, "embed", rel_id)],
            Vec::new(),
        );
        let mut sp_children = vec![el_n(
            XmlNamespace::DrawingMl,
            PrefixTag::A,
            "xfrm",
            if styled {
                vec![
                    attr(XmlNamespace::None, "flipH", "1"),
                    attr(XmlNamespace::None, "flipV", "true"),
                ]
            } else {
                vec![attr(XmlNamespace::None, "rot", "5400000")]
            },
            Vec::new(),
        )];
        if styled {
            sp_children.push(el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "prstGeom",
                vec![attr(XmlNamespace::None, "prst", "roundRect")],
                Vec::new(),
            ));
            sp_children.push(el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "solidFill",
                Vec::new(),
                vec![el_n(
                    XmlNamespace::DrawingMl,
                    PrefixTag::A,
                    "srgbClr",
                    vec![attr(XmlNamespace::None, "val", "112233")],
                    Vec::new(),
                )],
            ));
            sp_children.push(el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "ln",
                vec![attr(XmlNamespace::None, "w", "19050")],
                vec![el_n(
                    XmlNamespace::DrawingMl,
                    PrefixTag::A,
                    "solidFill",
                    Vec::new(),
                    vec![el_n(
                        XmlNamespace::DrawingMl,
                        PrefixTag::A,
                        "schemeClr",
                        vec![attr(XmlNamespace::None, "val", "accent1")],
                        vec![el_n(
                            XmlNamespace::DrawingMl,
                            PrefixTag::A,
                            "tint",
                            vec![attr(XmlNamespace::None, "val", "50000")],
                            Vec::new(),
                        )],
                    )],
                )],
            ));
        }

        el_n(
            XmlNamespace::Pic,
            PrefixTag::Pic,
            "pic",
            Vec::new(),
            vec![
                el_n(
                    XmlNamespace::Pic,
                    PrefixTag::Pic,
                    "blipFill",
                    Vec::new(),
                    vec![
                        blip,
                        el_n(
                            XmlNamespace::DrawingMl,
                            PrefixTag::A,
                            "srcRect",
                            vec![
                                attr(XmlNamespace::None, "l", "25000"),
                                attr(XmlNamespace::None, "t", "50000"),
                            ],
                            Vec::new(),
                        ),
                    ],
                ),
                el_n(
                    XmlNamespace::Pic,
                    PrefixTag::Pic,
                    "spPr",
                    Vec::new(),
                    sp_children,
                ),
            ],
        )
    }

    fn build_inline_drawing(
        extent: Option<(&str, &str)>,
        rel_id: &str,
        styled: bool,
    ) -> OoxmlElement {
        let mut inline_children = Vec::new();
        if let Some((cx, cy)) = extent {
            inline_children.push(el_n(
                XmlNamespace::Wp,
                PrefixTag::Wp,
                "extent",
                vec![
                    attr(XmlNamespace::None, "cx", cx),
                    attr(XmlNamespace::None, "cy", cy),
                ],
                Vec::new(),
            ));
        }
        inline_children.push(el_n(
            XmlNamespace::DrawingMl,
            PrefixTag::A,
            "graphic",
            Vec::new(),
            vec![el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "graphicData",
                Vec::new(),
                vec![sample_pic_node(rel_id, styled)],
            )],
        ));
        el(
            XmlNamespace::Wml,
            PrefixTag::W,
            "drawing",
            Vec::new(),
            vec![el_n(
                XmlNamespace::Wp,
                PrefixTag::Wp,
                "inline",
                Vec::new(),
                inline_children,
            )],
        )
    }

    fn build_anchor_drawing(wrap_node: OoxmlNode, rel_id: &str) -> OoxmlElement {
        el(
            XmlNamespace::Wml,
            PrefixTag::W,
            "drawing",
            Vec::new(),
            vec![el_n(
                XmlNamespace::Wp,
                PrefixTag::Wp,
                "anchor",
                vec![
                    attr(XmlNamespace::None, "behindDoc", "1"),
                    attr(XmlNamespace::None, "allowOverlap", "0"),
                ],
                vec![
                    el_n(
                        XmlNamespace::Wp,
                        PrefixTag::Wp,
                        "positionH",
                        vec![attr(XmlNamespace::None, "relativeFrom", "page")],
                        vec![el_n(
                            XmlNamespace::Wp,
                            PrefixTag::Wp,
                            "align",
                            Vec::new(),
                            vec![txt_n(2, "center")],
                        )],
                    ),
                    el_n(
                        XmlNamespace::Wp,
                        PrefixTag::Wp,
                        "positionV",
                        vec![attr(XmlNamespace::None, "relativeFrom", "margin")],
                        vec![el_n(
                            XmlNamespace::Wp,
                            PrefixTag::Wp,
                            "posOffset",
                            Vec::new(),
                            vec![txt_n(3, "127000")],
                        )],
                    ),
                    el_n(
                        XmlNamespace::Wp,
                        PrefixTag::Wp,
                        "extent",
                        vec![
                            attr(XmlNamespace::None, "cx", "914400"),
                            attr(XmlNamespace::None, "cy", "457200"),
                        ],
                        Vec::new(),
                    ),
                    wrap_node,
                    el_n(
                        XmlNamespace::DrawingMl,
                        PrefixTag::A,
                        "graphic",
                        Vec::new(),
                        vec![el_n(
                            XmlNamespace::DrawingMl,
                            PrefixTag::A,
                            "graphicData",
                            Vec::new(),
                            vec![sample_pic_node(rel_id, false)],
                        )],
                    ),
                ],
            )],
        )
    }

    #[test]
    fn probe_raster_and_svg_handle_valid_malformed_oversize_and_external_refs() {
        assert_eq!(probe_raster_dimensions(b""), None);
        assert_eq!(probe_raster_dimensions(b"not an image"), None);
        let png = make_png_bytes(16, 10);
        assert_eq!(probe_raster_dimensions(&png), Some((16, 10)));

        assert_eq!(probe_svg_dimensions(b""), None);
        assert_eq!(probe_svg_dimensions(b"<not-svg"), None);
        let huge = vec![b' '; MAX_SVG_BYTES + 1];
        assert_eq!(probe_svg_dimensions(&huge), None);
        let zero_svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="0" height="10"/>"#;
        assert_eq!(probe_svg_dimensions(zero_svg), None);

        let clean_svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="48"><rect width="96" height="48" fill="red"/></svg>"#;
        let probed = probe_svg_dimensions(clean_svg).expect("clean svg");
        assert!((probed.width_pt - 72.0).abs() < 1e-3);
        assert!((probed.height_pt - 36.0).abs() < 1e-3);
        assert_eq!(probed.rejected_external_refs, 0);

        let hostile_svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><style>@import url("https://evil.example/a.css"); .x { background: url(http://evil.example/b.png); }</style><image href="https://evil.example/c.png" width="10" height="10"/></svg>"#;
        let hostile_probed = probe_svg_dimensions(hostile_svg).expect("sanitized svg");
        assert!(hostile_probed.rejected_external_refs >= 2);
        assert_eq!(
            count_external_css_refs(r#"/* skip */ @import "https://a"; background: url(#local)"#),
            1
        );
    }

    #[test]
    fn preset_and_custom_shape_geometry_build_expected_paths() {
        let r = Rect::new(10.0, 20.0, 110.0, 80.0);
        for preset in [
            "rect",
            "roundRect",
            "ellipse",
            "triangle",
            "rightArrow",
            "leftArrow",
            "upArrow",
            "downArrow",
            "line",
            "straightConnector1",
            "customFallback",
        ] {
            let path = build_preset_bez_path(preset, r, &[]).expect("shape path");
            assert!(!path.elements().is_empty(), "empty path for {preset}");
        }

        let cust = el(
            XmlNamespace::DrawingMl,
            PrefixTag::A,
            "custGeom",
            Vec::new(),
            vec![el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "pathLst",
                Vec::new(),
                vec![el_n(
                    XmlNamespace::DrawingMl,
                    PrefixTag::A,
                    "path",
                    vec![
                        attr(XmlNamespace::None, "w", "100"),
                        attr(XmlNamespace::None, "h", "50"),
                    ],
                    vec![
                        el_n(
                            XmlNamespace::DrawingMl,
                            PrefixTag::A,
                            "moveTo",
                            Vec::new(),
                            vec![el_n(
                                XmlNamespace::DrawingMl,
                                PrefixTag::A,
                                "pt",
                                vec![
                                    attr(XmlNamespace::None, "x", "0"),
                                    attr(XmlNamespace::None, "y", "0"),
                                ],
                                Vec::new(),
                            )],
                        ),
                        el_n(
                            XmlNamespace::DrawingMl,
                            PrefixTag::A,
                            "lnTo",
                            Vec::new(),
                            vec![el_n(
                                XmlNamespace::DrawingMl,
                                PrefixTag::A,
                                "pt",
                                vec![
                                    attr(XmlNamespace::None, "x", "100"),
                                    attr(XmlNamespace::None, "y", "50"),
                                ],
                                Vec::new(),
                            )],
                        ),
                        el_n(
                            XmlNamespace::DrawingMl,
                            PrefixTag::A,
                            "close",
                            Vec::new(),
                            Vec::new(),
                        ),
                    ],
                )],
            )],
        );
        let cust_path = build_custom_bez_path(&cust, r).expect("custom path");
        assert_eq!(cust_path.elements().len(), 3);
        let empty_cust = el(
            XmlNamespace::DrawingMl,
            PrefixTag::A,
            "custGeom",
            Vec::new(),
            Vec::new(),
        );
        assert!(build_custom_bez_path(&empty_cust, r).is_none());
    }

    #[test]
    fn available_segments_and_clear_y_cover_all_wrap_modes() {
        let compat = CompatibilityProfile::default();
        let poly = Arc::from(vec![
            Point::new(150.0, 100.0),
            Point::new(250.0, 100.0),
            Point::new(250.0, 200.0),
            Point::new(150.0, 200.0),
        ]);
        let mk_obs = |wrap_kind, wrap_text| WrapObstacle {
            outer_rect: Rect::new(145.0, 95.0, 255.0, 205.0),
            wrap_kind,
            wrap_text,
            dist: DrawingWrapPaddingPt {
                top: 5.0,
                right: 5.0,
                bottom: 5.0,
                left: 5.0,
            },
            polygon_pt: Arc::clone(&poly),
        };

        let none = mk_obs(DrawingWrapKind::None, DrawingWrapText::BothSides);
        assert_eq!(
            available_segments_for_band(0.0, 500.0, 110.0, 120.0, &[none], &compat),
            vec![(0.0, 500.0)]
        );
        let sq = mk_obs(DrawingWrapKind::Square, DrawingWrapText::BothSides);
        assert_eq!(
            available_segments_for_band(
                0.0,
                500.0,
                110.0,
                120.0,
                std::slice::from_ref(&sq),
                &compat
            ),
            vec![(0.0, 145.0), (255.0, 500.0)]
        );
        assert_eq!(
            available_segments_for_band(0.0, 500.0, 10.0, 20.0, &[sq], &compat),
            vec![(0.0, 500.0)]
        );
        let tb = mk_obs(DrawingWrapKind::TopAndBottom, DrawingWrapText::BothSides);
        assert!(available_segments_for_band(0.0, 500.0, 110.0, 120.0, &[tb], &compat).is_empty());

        let tight = mk_obs(DrawingWrapKind::Tight, DrawingWrapText::Left);
        assert_eq!(
            available_segments_for_band(0.0, 500.0, 110.0, 120.0, &[tight], &compat),
            vec![(0.0, 145.0)]
        );
        let through_right = mk_obs(DrawingWrapKind::Through, DrawingWrapText::Right);
        assert_eq!(
            available_segments_for_band(0.0, 500.0, 110.0, 120.0, &[through_right], &compat),
            vec![(255.0, 500.0)]
        );
        let largest = mk_obs(DrawingWrapKind::Square, DrawingWrapText::Largest);
        assert_eq!(
            available_segments_for_band(0.0, 500.0, 110.0, 120.0, &[largest], &compat),
            vec![(255.0, 500.0)]
        );
        assert_eq!(
            next_obstacle_clear_y(
                110.0,
                120.0,
                &[mk_obs(DrawingWrapKind::Square, DrawingWrapText::BothSides)]
            ),
            Some(205.0)
        );
    }

    fn sample_theme() -> ThemeCatalog {
        let theme_root = el(
            XmlNamespace::DrawingMl,
            PrefixTag::A,
            "theme",
            Vec::new(),
            vec![el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "themeElements",
                Vec::new(),
                vec![el_n(
                    XmlNamespace::DrawingMl,
                    PrefixTag::A,
                    "clrScheme",
                    Vec::new(),
                    vec![el_n(
                        XmlNamespace::DrawingMl,
                        PrefixTag::A,
                        "accent1",
                        Vec::new(),
                        vec![el_n(
                            XmlNamespace::DrawingMl,
                            PrefixTag::A,
                            "srgbClr",
                            vec![attr(XmlNamespace::None, "val", "4472C4")],
                            Vec::new(),
                        )],
                    )],
                )],
            )],
        );
        ThemeCatalog::from_roots(Some(&theme_root), None)
    }

    #[test]
    fn inline_drawing_resolves_crop_rotation_colors_and_missing_relationship() {
        let (pkg, main_part, rel_id) = pkg_with_sample_png();
        let theme = sample_theme();

        let inline_rot = build_inline_drawing(Some(("914400", "457200")), &rel_id, false);
        assert!(!drawing_is_anchored(&inline_rot));
        let resolved = resolve_inline_drawing(
            &inline_rot,
            &main_part,
            Some(&pkg),
            &theme,
            super::DrawingResolveOptions::default(),
        )
        .expect("resolved rotated inline");
        assert!((resolved.occupied_w_pt - 36.0).abs() < 0.2);
        assert!((resolved.occupied_h_pt - 72.0).abs() < 0.2);
        assert!((resolved.drawing.rotation_deg - 90.0).abs() < 1e-4);

        let inline_natural = build_inline_drawing(None, &rel_id, true);
        let nat = resolve_inline_drawing(
            &inline_natural,
            &main_part,
            Some(&pkg),
            &theme,
            super::DrawingResolveOptions {
                measurer: None,
                textbox_depth: MAX_SHAPE_TEXTBOX_DEPTH,
                layout_tbx: None,
                ..Default::default()
            },
        )
        .expect("resolved natural cropped inline");
        assert!((nat.occupied_w_pt - 18.0).abs() < 0.2);
        assert!((nat.occupied_h_pt - 9.0).abs() < 0.2);
        assert!(nat.drawing.flip_h);
        assert!(nat.drawing.flip_v);
        assert_eq!(
            nat.drawing.fill_color,
            Some(RgbColor::new(0x11, 0x22, 0x33))
        );
        assert!(nat.drawing.stroke_color.is_some());
        assert!((nat.drawing.stroke_width_pt - 1.5).abs() < 1e-4);
        assert!(nat.drawing.vector_path.is_some());

        let missing_rel = build_inline_drawing(None, "rIdMissing", false);
        let resolved_missing = resolve_inline_drawing(
            &missing_rel,
            &main_part,
            Some(&pkg),
            &theme,
            super::DrawingResolveOptions::default(),
        )
        .expect("missing rel still yields box");
        assert_eq!(
            resolved_missing.drawing.embed_rel_id.as_deref(),
            Some("rIdMissing")
        );
        assert_eq!(resolved_missing.occupied_w_pt, 0.0);
    }

    #[test]
    fn anchored_drawing_placement_handles_alignments_margins_and_wraps() {
        let (pkg, main_part, rel_id) = pkg_with_sample_png();
        let theme = ThemeCatalog::default();
        let wrap_sq = el_n(
            XmlNamespace::Wp,
            PrefixTag::Wp,
            "wrapSquare",
            vec![attr(XmlNamespace::None, "wrapText", "bothSides")],
            Vec::new(),
        );
        let anchor_drawing = build_anchor_drawing(wrap_sq, &rel_id);
        assert!(drawing_is_anchored(&anchor_drawing));
        let parsed = parse_anchored_drawing(
            &anchor_drawing,
            &main_part,
            Some(&pkg),
            &theme,
            super::DrawingResolveOptions::default(),
        )
        .expect("parsed anchor");
        assert_eq!(parsed.rel_h, DrawingAnchorRelH::Page);
        assert_eq!(parsed.rel_v, DrawingAnchorRelV::Margin);
        assert_eq!(parsed.coord_h, AnchorPosCoordH::Align(AnchorAlignH::Center));
        assert!(parsed.behind_doc);
        assert!(!parsed.allow_overlap);

        let ctx = AnchorResolveCtx {
            page_rect: Rect::new(0.0, 0.0, 612.0, 792.0),
            margin_rect: Rect::new(72.0, 72.0, 540.0, 720.0),
            col_rect: Rect::new(72.0, 72.0, 540.0, 720.0),
            anchor_para_y_pt: 100.0,
            anchor_line_y_pt: 112.0,
            anchor_char_x_pt: 80.0,
            page_index: 0,
            mirror_margins: true,
            in_header_footer: false,
        };
        let (placement, obstacle) =
            resolve_anchor_placement(&parsed, ctx, &CompatibilityProfile::default());
        assert!(placement.behind_doc);
        assert!(obstacle.is_some());
        assert!((placement.rect.x0 - 288.0).abs() < 0.2);

        let tight_poly = el_n(
            XmlNamespace::Wp,
            PrefixTag::Wp,
            "wrapTight",
            vec![attr(XmlNamespace::None, "wrapText", "largest")],
            vec![el_n(
                XmlNamespace::Wp,
                PrefixTag::Wp,
                "wrapPolygon",
                Vec::new(),
                vec![
                    el_n(
                        XmlNamespace::Wp,
                        PrefixTag::Wp,
                        "start",
                        vec![
                            attr(XmlNamespace::None, "x", "0"),
                            attr(XmlNamespace::None, "y", "0"),
                        ],
                        Vec::new(),
                    ),
                    el_n(
                        XmlNamespace::Wp,
                        PrefixTag::Wp,
                        "lineTo",
                        vec![
                            attr(XmlNamespace::None, "x", "21600"),
                            attr(XmlNamespace::None, "y", "21600"),
                        ],
                        Vec::new(),
                    ),
                ],
            )],
        );
        let parsed_tight = parse_anchored_drawing(
            &build_anchor_drawing(tight_poly, &rel_id),
            &main_part,
            Some(&pkg),
            &theme,
            super::DrawingResolveOptions::default(),
        )
        .expect("parsed tight anchor");
        assert_eq!(parsed_tight.wrap_kind, DrawingWrapKind::Tight);
        assert_eq!(parsed_tight.wrap_text, DrawingWrapText::Largest);
        assert_eq!(parsed_tight.norm_polygon.len(), 2);

        let mut alt = ParsedAnchoredDrawing {
            node_id: NodeId(9),
            rel_h: DrawingAnchorRelH::InsideMargin,
            coord_h: AnchorPosCoordH::Align(AnchorAlignH::Inside),
            rel_v: DrawingAnchorRelV::Line,
            coord_v: AnchorPosCoordV::Align(AnchorAlignV::Bottom),
            behind_doc: false,
            allow_overlap: true,
            layout_in_cell: false,
            wrap_kind: DrawingWrapKind::None,
            wrap_text: DrawingWrapText::BothSides,
            wrap_dist: DrawingWrapPaddingPt::default(),
            norm_polygon: Vec::new(),
            unrotated_w_pt: 20.0,
            unrotated_h_pt: 20.0,
            rot_w_pt: 20.0,
            rot_h_pt: 20.0,
            effect_extent: DrawingWrapPaddingPt::default(),
            drawing: DrawingBox {
                node_id: NodeId(9),
                part_id: main_part,
                embed_rel_id: None,
                rect: Rect::new(0.0, 0.0, 20.0, 20.0),
                rotation_deg: 0.0,
                flip_h: false,
                flip_v: false,
                opacity: 1.0,
                crop: CropRectFraction::default(),
                vector_path: None,
                fill_color: None,
                stroke_color: Some(RgbColor::new(0, 0, 0)),
                stroke_width_pt: 1.0,
                textbox_blocks: Arc::from([]),
                image_effects: None,
                stroke_dash: rocx_contracts::ShapeStrokeDash::Solid,
                linked_txbx_id: None,
                linked_txbx_seq: None,
                has_overflow: false,
                diagram_shapes: Arc::from([]),
                attachment_card: None,
                shape_fill: None,
                text_warp: None,
            },
        };
        let (alt_even, alt_obs) = resolve_anchor_placement(
            &alt,
            AnchorResolveCtx {
                page_index: 1,
                ..ctx
            },
            &CompatibilityProfile::default(),
        );
        assert!(alt_obs.is_none());
        assert!((alt_even.rect.x0 - 592.0).abs() < 1e-6);
        assert!((alt_even.rect.y0 - 700.0).abs() < 1e-6);

        alt.rel_h = DrawingAnchorRelH::OutsideMargin;
        alt.coord_h = AnchorPosCoordH::Align(AnchorAlignH::Outside);
        let (alt_odd, _) = resolve_anchor_placement(&alt, ctx, &CompatibilityProfile::default());
        assert!((alt_odd.rect.x0 - 592.0).abs() < 1e-6);
    }

    fn make_png_with_phys(w: u32, h: u32, x_ppm: u32, y_ppm: u32, unit: u8) -> Vec<u8> {
        let mut base = make_png_bytes(w, h);
        // Insert pHYs chunk right before IDAT.
        let idat_pos = base
            .windows(4)
            .position(|win| win == b"IDAT")
            .expect("IDAT chunk")
            - 4;
        let mut phys_data = Vec::with_capacity(9);
        phys_data.extend_from_slice(&x_ppm.to_be_bytes());
        phys_data.extend_from_slice(&y_ppm.to_be_bytes());
        phys_data.push(unit);
        let mut chunk = Vec::with_capacity(21);
        chunk.extend_from_slice(&(9u32).to_be_bytes());
        chunk.extend_from_slice(b"pHYs");
        chunk.extend_from_slice(&phys_data);
        chunk.extend_from_slice(&0u32.to_be_bytes());
        let mut out = Vec::with_capacity(base.len() + chunk.len());
        out.extend_from_slice(&base[..idat_pos]);
        out.extend_from_slice(&chunk);
        out.extend_from_slice(base.split_off(idat_pos).as_slice());
        out
    }

    fn make_jfif_bytes(units: u8, xd: u16, yd: u16) -> Vec<u8> {
        let mut out = vec![0xFF, 0xD8, 0xFF, 0xE0];
        out.extend_from_slice(&(16u16).to_be_bytes());
        out.extend_from_slice(b"JFIF\0");
        out.extend_from_slice(&[1, 1, units]);
        out.extend_from_slice(&xd.to_be_bytes());
        out.extend_from_slice(&yd.to_be_bytes());
        out.extend_from_slice(&[0, 0, 0xFF, 0xD9]);
        out
    }

    fn make_bmp_with_ppm(x_ppm: i32, y_ppm: i32) -> Vec<u8> {
        let mut out = vec![0u8; 54];
        out[0..2].copy_from_slice(b"BM");
        out[14..18].copy_from_slice(&(40u32).to_le_bytes());
        out[38..42].copy_from_slice(&x_ppm.to_le_bytes());
        out[42..46].copy_from_slice(&y_ppm.to_le_bytes());
        out
    }

    #[test]
    fn dpi_natural_size_and_fit_to_bounds_preserve_aspect_ratios() {
        // Default 96 DPI PNG without pHYs -> 32x24 px = 24x18 pt.
        let png_96 = make_png_bytes(32, 24);
        assert_eq!(probe_raster_dpi(&png_96), (96.0, 96.0));
        let (nw, nh) = probe_image_natural_size_pt(&png_96, Some("image/png")).unwrap();
        assert!((nw - 24.0).abs() < 1e-6);
        assert!((nh - 18.0).abs() < 1e-6);

        // 300 DPI PNG via pHYs (11811 px/m).
        let png_300 = make_png_with_phys(600, 300, 11_811, 11_811, 1);
        let (dx, dy) = probe_raster_dpi(&png_300);
        assert!((dx - 300.0).abs() < 0.1);
        assert!((dy - 300.0).abs() < 0.1);
        let (w300, h300) = probe_image_natural_size_pt(&png_300, Some("image/png")).unwrap();
        assert!((w300 - 144.0).abs() < 0.2);
        assert!((h300 - 72.0).abs() < 0.2);

        // JPEG JFIF DPI (150 dpi) and dpcm (118 px/cm ~ 300 dpi).
        let jfif_dpi = make_jfif_bytes(1, 150, 150);
        assert_eq!(probe_raster_dpi(&jfif_dpi), (150.0, 150.0));
        let jfif_dpcm = make_jfif_bytes(2, 100, 100);
        assert!((probe_raster_dpi(&jfif_dpcm).0 - 254.0).abs() < 1e-6);

        // BMP pels/meter.
        let bmp_192 = make_bmp_with_ppm(7_559, 7_559);
        assert!((probe_raster_dpi(&bmp_192).0 - 192.0).abs() < 0.1);

        // SVG natural dimensions (200x100 px -> 150x75 pt).
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect width="200" height="100"/></svg>"#;
        let (sw, sh) = probe_image_natural_size_pt(svg, Some("image/svg+xml")).unwrap();
        assert!((sw - 150.0).abs() < 1e-6);
        assert!((sh - 75.0).abs() < 1e-6);

        // Fit without upscaling keeps small image at natural size.
        let (fw_small, fh_small) = fit_image_size_to_bounds_pt(100.0, 50.0, 468.0, 648.0, false);
        assert!((fw_small - 100.0).abs() < 1e-6);
        assert!((fh_small - 50.0).abs() < 1e-6);

        // Fit with upscale_to_width scales small image up to margin width preserving 2:1 ratio.
        let (fw_up, fh_up) = fit_image_size_to_bounds_pt(100.0, 50.0, 468.0, 648.0, true);
        assert!((fw_up - 468.0).abs() < 1e-6);
        assert!((fh_up - 234.0).abs() < 1e-6);

        // Oversized wide image clamps to max_w_pt preserving ratio.
        let (fw_wide, fh_wide) = fit_image_size_to_bounds_pt(1600.0, 800.0, 468.0, 648.0, false);
        assert!((fw_wide - 468.0).abs() < 1e-6);
        assert!((fh_wide - 234.0).abs() < 1e-6);

        // Oversized tall image clamps to max_h_pt preserving ratio.
        let (fw_tall, fh_tall) = fit_image_size_to_bounds_pt(400.0, 1200.0, 468.0, 648.0, false);
        assert!((fh_tall - 648.0).abs() < 1e-6);
        assert!((fw_tall - 216.0).abs() < 1e-6);
    }

    #[test]
    fn drawing_box_carries_blip_opacity_and_src_rect_crop() {
        let (pkg, main_part, rel_id) = pkg_with_sample_png();
        let theme = ThemeCatalog::default();
        let blip = el_n(
            XmlNamespace::DrawingMl,
            PrefixTag::A,
            "blip",
            vec![attr(XmlNamespace::Rels, "embed", &rel_id)],
            vec![el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "alphaModFix",
                vec![attr(XmlNamespace::None, "amt", "60000")],
                Vec::new(),
            )],
        );
        let pic = el_n(
            XmlNamespace::Pic,
            PrefixTag::Pic,
            "pic",
            Vec::new(),
            vec![
                el_n(
                    XmlNamespace::Pic,
                    PrefixTag::Pic,
                    "blipFill",
                    Vec::new(),
                    vec![
                        blip,
                        el_n(
                            XmlNamespace::DrawingMl,
                            PrefixTag::A,
                            "srcRect",
                            vec![
                                attr(XmlNamespace::None, "l", "10000"),
                                attr(XmlNamespace::None, "r", "20000"),
                            ],
                            Vec::new(),
                        ),
                    ],
                ),
                el_n(
                    XmlNamespace::Pic,
                    PrefixTag::Pic,
                    "spPr",
                    Vec::new(),
                    Vec::new(),
                ),
            ],
        );
        let drawing = el(
            XmlNamespace::Wml,
            PrefixTag::W,
            "drawing",
            Vec::new(),
            vec![el_n(
                XmlNamespace::Wp,
                PrefixTag::Wp,
                "inline",
                Vec::new(),
                vec![
                    el_n(
                        XmlNamespace::Wp,
                        PrefixTag::Wp,
                        "extent",
                        vec![
                            attr(XmlNamespace::None, "cx", "914400"),
                            attr(XmlNamespace::None, "cy", "457200"),
                        ],
                        Vec::new(),
                    ),
                    el_n(
                        XmlNamespace::DrawingMl,
                        PrefixTag::A,
                        "graphic",
                        Vec::new(),
                        vec![el_n(
                            XmlNamespace::DrawingMl,
                            PrefixTag::A,
                            "graphicData",
                            Vec::new(),
                            vec![pic],
                        )],
                    ),
                ],
            )],
        );
        let resolved = resolve_inline_drawing(
            &drawing,
            &main_part,
            Some(&pkg),
            &theme,
            super::DrawingResolveOptions::default(),
        )
        .unwrap();
        assert!((resolved.drawing.opacity - 0.6).abs() < 1e-4);
        assert!((resolved.drawing.crop.left - 0.1).abs() < 1e-4);
        assert!((resolved.drawing.crop.right - 0.2).abs() < 1e-4);
        assert_eq!(resolved.drawing.crop.top, 0.0);
        assert_eq!(resolved.drawing.crop.bottom, 0.0);
    }

    #[test]
    fn all_preset_shapes_and_compat_tokens_produce_distinct_paths() {
        use rocx_contracts::ShapePresetKind;
        use std::collections::BTreeSet;

        let rect = Rect::new(0.0, 0.0, 120.0, 80.0);
        let mut seen = BTreeSet::new();
        for kind in ShapePresetKind::ALL {
            let path = build_preset_bez_path(kind.as_prst_str(), rect, &[])
                .expect("preset path must exist");
            assert!(!path.elements().is_empty(), "empty path for {:?}", kind);
            assert!(
                seen.insert(path.to_svg()),
                "duplicate geometry for {:?}",
                kind
            );
        }
        assert_eq!(seen.len(), ShapePresetKind::ALL.len());
        for compat in ["straightConnector1", "snip1Rect", "wedgeRoundRectCallout"] {
            let path =
                build_preset_bez_path(compat, rect, &[]).expect("compat preset path must exist");
            assert!(!path.elements().is_empty(), "empty path for {compat}");
        }
        let snip = build_preset_bez_path("snip1Rect", rect, &[])
            .unwrap()
            .to_svg();
        let wround = build_preset_bez_path("wedgeRoundRectCallout", rect, &[])
            .unwrap()
            .to_svg();
        let wrect = build_preset_bez_path("wedgeRectCallout", rect, &[])
            .unwrap()
            .to_svg();
        assert!(seen.contains(&snip));
        assert!(seen.contains(&wround));
        assert_ne!(
            wround, wrect,
            "wedgeRoundRectCallout must be distinct from wedgeRectCallout"
        );
    }

    #[test]
    fn preprobed_media_and_strict_sandbox_mode_avoid_raw_decoding() {
        use super::{MediaProbeMap, ProbedMediaInfo};

        let media_part = PartId::new("word/media/image1.png").unwrap();
        let main_part = PartId::new("word/document.xml").unwrap();
        let mut pkg = OoxmlPackage::new_blank();
        rocx_store::ensure_raw_part(
            &mut pkg,
            media_part.clone(),
            "image/png",
            b"not-a-valid-png-must-not-be-probed".to_vec(),
        )
        .unwrap();
        let rid = rocx_store::add_relationship(
            &mut pkg,
            Some(&main_part),
            rocx_store::REL_TYPE_IMAGE,
            "media/image1.png",
            rocx_store::TargetMode::Internal,
        )
        .unwrap();

        let blip = el_n(
            XmlNamespace::DrawingMl,
            PrefixTag::A,
            "blip",
            vec![attr(XmlNamespace::Rels, "embed", &rid)],
            Vec::new(),
        );
        let mut probe_map = MediaProbeMap::new();
        probe_map.insert(
            media_part,
            ProbedMediaInfo::Raster {
                width_px: 120,
                height_px: 60,
                dpi: None,
            },
        );
        let blip_el = blip.as_element().expect("blip element").as_ref();
        let (resolved_rid, dims_pt) = super::resolve_blip_and_media(
            Some(blip_el),
            &main_part,
            Some(&pkg),
            Some(&probe_map),
            true,
        );
        assert_eq!(resolved_rid.as_deref(), Some(rid.as_str()));
        let (w_pt, h_pt) = dims_pt.expect("dimensions from preprobed map");
        assert!((w_pt - 90.0).abs() < 1e-6);
        assert!((h_pt - 45.0).abs() < 1e-6);

        let empty = MediaProbeMap::new();
        let (_, missing_dims) = super::resolve_blip_and_media(
            Some(blip_el),
            &main_part,
            Some(&pkg),
            Some(&empty),
            true,
        );
        assert_eq!(missing_dims, None);
    }

    #[test]
    fn modern_compat_header_footer_and_explicit_margin_anchors_are_not_clamped_into_body() {
        let settings_pkg = crate::tests::build_test_pkg(
            r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p/></w:body></w:document>"#,
            r#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#,
            r#"<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
                <w:compat>
                    <w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/>
                </w:compat>
            </w:settings>"#,
            None,
            None,
        );
        let compat = CompatibilityProfile::from_package(&settings_pkg);

        let make_parsed = |rel_v: DrawingAnchorRelV, coord_v: AnchorPosCoordV, wrap_kind: DrawingWrapKind| {
            ParsedAnchoredDrawing {
                node_id: NodeId(42),
                rel_h: DrawingAnchorRelH::Margin,
                coord_h: AnchorPosCoordH::OffsetPt(10.0),
                rel_v,
                coord_v,
                behind_doc: false,
                allow_overlap: true,
                layout_in_cell: true,
                wrap_kind,
                wrap_text: DrawingWrapText::BothSides,
                wrap_dist: DrawingWrapPaddingPt::default(),
                norm_polygon: Vec::new(),
                unrotated_w_pt: 80.0,
                unrotated_h_pt: 60.0,
                rot_w_pt: 80.0,
                rot_h_pt: 60.0,
                effect_extent: DrawingWrapPaddingPt::default(),
                drawing: DrawingBox {
                    node_id: NodeId(42),
                    part_id: PartId::new("word/header1.xml").unwrap(),
                    embed_rel_id: None,
                    rect: Rect::new(0.0, 0.0, 80.0, 60.0),
                    rotation_deg: 0.0,
                    flip_h: false,
                    flip_v: false,
                    opacity: 1.0,
                    crop: CropRectFraction::default(),
                    vector_path: None,
                    fill_color: None,
                    stroke_color: None,
                    stroke_width_pt: 0.0,
                    textbox_blocks: Arc::from([]),
                    image_effects: None,
                    stroke_dash: rocx_contracts::ShapeStrokeDash::Solid,
                    linked_txbx_id: None,
                    linked_txbx_seq: None,
                    has_overflow: false,
                    diagram_shapes: Arc::from([]),
                    attachment_card: None,
                    shape_fill: None,
                    text_warp: None,
                },
            }
        };

        let base_ctx = AnchorResolveCtx {
            page_rect: Rect::new(0.0, 0.0, 595.3, 841.9),
            margin_rect: Rect::new(56.7, 85.05, 538.6, 778.1),
            col_rect: Rect::new(56.7, 85.05, 538.6, 778.1),
            anchor_para_y_pt: 100.0,
            anchor_line_y_pt: 100.0,
            anchor_char_x_pt: 56.7,
            page_index: 0,
            mirror_margins: false,
            in_header_footer: true,
        };

        // Header anchor aligned to bottom of topMargin stays inside top margin (y = 25.05..85.05).
        let hdr_anchor = make_parsed(
            DrawingAnchorRelV::TopMargin,
            AnchorPosCoordV::Align(AnchorAlignV::Bottom),
            DrawingWrapKind::Through,
        );
        let (hdr_place, _) = resolve_anchor_placement(&hdr_anchor, base_ctx, &compat);
        assert!(
            (hdr_place.rect.y0 - 25.05).abs() < 1e-4,
            "expected header anchor y0=25.05, got {}",
            hdr_place.rect.y0
        );
        assert!((hdr_place.rect.y1 - 85.05).abs() < 1e-4);

        // Footer anchor aligned to bottom of bottomMargin stays inside bottom margin.
        let ftr_anchor = make_parsed(
            DrawingAnchorRelV::BottomMargin,
            AnchorPosCoordV::Align(AnchorAlignV::Bottom),
            DrawingWrapKind::Square,
        );
        let (ftr_place, _) = resolve_anchor_placement(&ftr_anchor, base_ctx, &compat);
        assert!(
            (ftr_place.rect.y1 - 841.9).abs() < 1e-4,
            "expected footer anchor y1=841.9, got {}",
            ftr_place.rect.y1
        );

        // Body anchor with explicit TopMargin / BottomMargin / Page is not clamped into body margins.
        let body_top_ctx = AnchorResolveCtx {
            in_header_footer: false,
            ..base_ctx
        };
        let (body_top_place, _) = resolve_anchor_placement(&hdr_anchor, body_top_ctx, &compat);
        assert!((body_top_place.rect.y0 - 25.05).abs() < 1e-4);

        let body_page_anchor = make_parsed(
            DrawingAnchorRelV::Page,
            AnchorPosCoordV::OffsetPt(10.0),
            DrawingWrapKind::Square,
        );
        let (body_page_place, _) =
            resolve_anchor_placement(&body_page_anchor, body_top_ctx, &compat);
        assert!((body_page_place.rect.y0 - 10.0).abs() < 1e-4);

        // Margin-relative anchor with negative offset sits above margin_rect.y0 without clamping.
        let body_margin_anchor = make_parsed(
            DrawingAnchorRelV::Margin,
            AnchorPosCoordV::OffsetPt(-38.0),
            DrawingWrapKind::Square,
        );
        let (body_margin_place, _) =
            resolve_anchor_placement(&body_margin_anchor, body_top_ctx, &compat);
        assert!(
            (body_margin_place.rect.y0 - 47.05).abs() < 1e-4,
            "margin-relative anchor y0 should be margin(85.05) - 38.0 = 47.05, got {}",
            body_margin_place.rect.y0
        );

        // Body paragraph-relative wrapped anchor with negative offset STILL clamps to top margin.
        let body_para_anchor = make_parsed(
            DrawingAnchorRelV::Paragraph,
            AnchorPosCoordV::OffsetPt(-40.0),
            DrawingWrapKind::Square,
        );
        let (body_para_place, _) =
            resolve_anchor_placement(&body_para_anchor, body_top_ctx, &compat);
        assert!(
            (body_para_place.rect.y0 - 85.05).abs() < 1e-4,
            "paragraph-relative wrapped anchor must still clamp to margin_rect.y0"
        );
    }

    #[test]
    fn vml_pict_textbox_resolves_anchor_and_skips_watermarks() {
        let pict_textbox = el(
            XmlNamespace::Wml,
            PrefixTag::W,
            "pict",
            Vec::new(),
            vec![el_n(
                XmlNamespace::Vml,
                PrefixTag::V,
                "shape",
                vec![
                    attr(XmlNamespace::None, "id", "ShapeBox1"),
                    attr(
                        XmlNamespace::None,
                        "style",
                        "position:absolute;margin-left:12pt;margin-top:-10pt;width:180pt;height:90pt;v-text-anchor:middle",
                    ),
                    attr(XmlNamespace::None, "fillcolor", "white [3201]"),
                    attr(XmlNamespace::None, "strokecolor", "#8eaadb [1944]"),
                    attr(XmlNamespace::None, "strokeweight", "1pt"),
                ],
                vec![el_n(
                    XmlNamespace::Vml,
                    PrefixTag::V,
                    "textbox",
                    vec![attr(XmlNamespace::None, "inset", "6pt,4pt,6pt,4pt")],
                    vec![el_n(
                        XmlNamespace::Wml,
                        PrefixTag::W,
                        "txbxContent",
                        Vec::new(),
                        vec![el_n(
                            XmlNamespace::Wml,
                            PrefixTag::W,
                            "p",
                            Vec::new(),
                            vec![el_n(
                                XmlNamespace::Wml,
                                PrefixTag::W,
                                "r",
                                Vec::new(),
                                vec![el_n(
                                    XmlNamespace::Wml,
                                    PrefixTag::W,
                                    "t",
                                    Vec::new(),
                                    vec![txt_n(2, "VML Hello")],
                                )],
                            )],
                        )],
                    )],
                )],
            )],
        );

        let part_id = PartId::new("word/document.xml").expect("part");
        let theme = ThemeCatalog::default();
        let mut called_tbx = false;
        let mut layout_cb =
            |_el: &OoxmlElement,
             inner_w: f64,
             depth: usize,
             _mode: rocx_fonts::VerticalLayoutMode| {
            called_tbx = true;
            assert!((inner_w - 168.0).abs() < 1e-4);
            assert_eq!(depth, 1);
            vec![crate::BlockBox::Paragraph(Arc::new(crate::ParagraphBox {
                part_id: part_id.clone(),
                paragraph_id: NodeId(10),
                style_id: None,
                rect: Rect::new(0.0, 0.0, inner_w, 20.0),
                content_rect: Rect::new(0.0, 0.0, inner_w, 20.0),
                utf16_len: 9,
                is_rtl: false,
                empty_line_height_pt: 12.0,
                empty_baseline_y_pt: 9.0,
                empty_caret_x_pt: 0.0,
                lines: Arc::from([]),
                borders: Arc::from([]),
                shadings: Arc::from([]),
                proof_spans: Arc::from([]),
                proof_squiggles: Arc::from([]),
                space_before_collapsed_pt: 0.0,
                space_after_collapsed_pt: 0.0,
                contextual_spacing_applied: false,
                keep_next: false,
                keep_lines: false,
                page_break_before: false,
                vertical_mode: rocx_fonts::VerticalLayoutMode::Horizontal,
                sdt_controls: Arc::from([]),
            }))]
        };
        let parsed = parse_anchored_drawing(
            &pict_textbox,
            &part_id,
            None,
            &theme,
            super::DrawingResolveOptions {
                measurer: None,
                textbox_depth: 0,
                layout_tbx: Some(&mut layout_cb),
                preprobed_media: None,
                strict_sandbox_media: false,
            },
        )
        .expect("anchored VML pict parses");
        assert!(called_tbx);
        assert_eq!(parsed.drawing.textbox_blocks.len(), 1);
        assert_eq!(parsed.drawing.fill_color, Some(RgbColor::new(255, 255, 255)));
        assert_eq!(
            parsed.drawing.stroke_color,
            Some(RgbColor::new(0x8E, 0xAA, 0xDB))
        );
        assert!((parsed.drawing.stroke_width_pt - 1.0).abs() < 1e-4);
        assert_eq!(parsed.wrap_kind, DrawingWrapKind::None);
        // Middle vertical align on 90 - 4 - 4 = 82pt box with 20pt block => v_shift = 31, total y0 = 35.
        assert!((parsed.drawing.textbox_blocks[0].rect().y0 - 35.0).abs() < 1e-4);

        let watermark = el(
            XmlNamespace::Wml,
            PrefixTag::W,
            "pict",
            Vec::new(),
            vec![el_n(
                XmlNamespace::Vml,
                PrefixTag::V,
                "shape",
                vec![
                    attr(XmlNamespace::None, "id", "PowerPlusWaterMarkObject1"),
                    attr(
                        XmlNamespace::None,
                        "style",
                        "position:absolute;width:200pt;height:80pt",
                    ),
                ],
                vec![el_n(
                    XmlNamespace::Vml,
                    PrefixTag::V,
                    "textpath",
                    vec![attr(XmlNamespace::None, "string", "CONFIDENTIAL")],
                    Vec::new(),
                )],
            )],
        );
        assert!(
            parse_anchored_drawing(
                &watermark,
                &part_id,
                None,
                &theme,
                super::DrawingResolveOptions::default(),
            )
            .is_none()
        );
    }

    #[test]
    fn group_shape_textbox_applies_para_left_indent_and_preserves_bold() {
        let ind = el_n(
            XmlNamespace::Wml,
            PrefixTag::W,
            "ind",
            vec![attr(XmlNamespace::Wml, "left", "1656")],
            Vec::new(),
        );
        let p_pr = el_n(XmlNamespace::Wml, PrefixTag::W, "pPr", Vec::new(), vec![ind]);
        let bold_el = el_n(XmlNamespace::Wml, PrefixTag::W, "b", Vec::new(), Vec::new());
        let r_pr = el_n(
            XmlNamespace::Wml,
            PrefixTag::W,
            "rPr",
            Vec::new(),
            vec![bold_el],
        );
        let t_el = el_n(
            XmlNamespace::Wml,
            PrefixTag::W,
            "t",
            Vec::new(),
            vec![txt_n(100, "Indented")],
        );
        let r_el = el_n(
            XmlNamespace::Wml,
            PrefixTag::W,
            "r",
            Vec::new(),
            vec![r_pr, t_el],
        );
        let p_el = el_n(
            XmlNamespace::Wml,
            PrefixTag::W,
            "p",
            Vec::new(),
            vec![p_pr, r_el],
        );
        let txbx_content = el(
            XmlNamespace::Wml,
            PrefixTag::W,
            "txbxContent",
            Vec::new(),
            vec![p_el],
        );
        let wsp = el(XmlNamespace::None, PrefixTag::Wps, "wsp", Vec::new(), Vec::new());
        let measurer = crate::tests::bundled_measurer();
        let part_id = PartId::new("word/document.xml").expect("part");
        let runs = super::extract_wsp_txbx_runs(
            &wsp,
            &txbx_content,
            Rect::new(0.0, 0.0, 480.0, 200.0),
            &part_id,
            &measurer,
        );
        assert_eq!(runs.len(), 1);
        // Default lIns=7.2pt + indentLeft=(1656/20=82.8pt) => 90.0pt.
        assert!(
            (runs[0].x_pt - 90.0).abs() < 0.5,
            "expected indented run x_pt=90.0pt, got {}",
            runs[0].x_pt
        );
        let plain_r = el_n(
            XmlNamespace::Wml,
            PrefixTag::W,
            "r",
            Vec::new(),
            vec![el_n(
                XmlNamespace::Wml,
                PrefixTag::W,
                "t",
                Vec::new(),
                vec![txt_n(101, "Plain")],
            )],
        );
        let plain_content = el(
            XmlNamespace::Wml,
            PrefixTag::W,
            "txbxContent",
            Vec::new(),
            vec![el_n(
                XmlNamespace::Wml,
                PrefixTag::W,
                "p",
                Vec::new(),
                vec![plain_r],
            )],
        );
        let plain_runs = super::extract_wsp_txbx_runs(
            &wsp,
            &plain_content,
            Rect::new(0.0, 0.0, 480.0, 200.0),
            &part_id,
            &measurer,
        );
        assert!(
            runs[0].font_key != plain_runs[0].font_key || runs[0].synthesis.faux_bold,
            "expected bold textbox run to differ from regular font_key or set faux_bold"
        );
    }

    fn build_effect_extent_anchor(
        coord_spec: (&str, &str),
        coord_vals: (&str, &str),
        extent_emu: (&str, &str),
        eff_emu: (&str, &str, &str, &str),
        dist_r: Option<&str>,
        wrap_node: OoxmlNode,
        rel_id: &str,
    ) -> OoxmlElement {
        let (rel_from, coord_kind) = coord_spec;
        let (h_val, v_val) = coord_vals;
        let pos_h = el_n(
            XmlNamespace::Wp,
            PrefixTag::Wp,
            "positionH",
            vec![attr(XmlNamespace::None, "relativeFrom", rel_from)],
            vec![el_n(
                XmlNamespace::Wp,
                PrefixTag::Wp,
                coord_kind,
                Vec::new(),
                vec![txt_n(11, h_val)],
            )],
        );
        let pos_v = el_n(
            XmlNamespace::Wp,
            PrefixTag::Wp,
            "positionV",
            vec![attr(XmlNamespace::None, "relativeFrom", rel_from)],
            vec![el_n(
                XmlNamespace::Wp,
                PrefixTag::Wp,
                coord_kind,
                Vec::new(),
                vec![txt_n(12, v_val)],
            )],
        );
        let extent = el_n(
            XmlNamespace::Wp,
            PrefixTag::Wp,
            "extent",
            vec![
                attr(XmlNamespace::None, "cx", extent_emu.0),
                attr(XmlNamespace::None, "cy", extent_emu.1),
            ],
            Vec::new(),
        );
        let eff_ext = el_n(
            XmlNamespace::Wp,
            PrefixTag::Wp,
            "effectExtent",
            vec![
                attr(XmlNamespace::None, "l", eff_emu.0),
                attr(XmlNamespace::None, "t", eff_emu.1),
                attr(XmlNamespace::None, "r", eff_emu.2),
                attr(XmlNamespace::None, "b", eff_emu.3),
            ],
            Vec::new(),
        );
        let pic = el_n(
            XmlNamespace::Pic,
            PrefixTag::Pic,
            "pic",
            Vec::new(),
            vec![el_n(
                XmlNamespace::Pic,
                PrefixTag::Pic,
                "blipFill",
                Vec::new(),
                vec![el_n(
                    XmlNamespace::DrawingMl,
                    PrefixTag::A,
                    "blip",
                    vec![attr(XmlNamespace::Rels, "embed", rel_id)],
                    Vec::new(),
                )],
            )],
        );
        let graphic = el_n(
            XmlNamespace::DrawingMl,
            PrefixTag::A,
            "graphic",
            Vec::new(),
            vec![el_n(
                XmlNamespace::DrawingMl,
                PrefixTag::A,
                "graphicData",
                Vec::new(),
                vec![pic],
            )],
        );
        let anchor_attrs = dist_r
            .map(|val| vec![attr(XmlNamespace::None, "distR", val)])
            .unwrap_or_default();
        let anchor = el_n(
            XmlNamespace::Wp,
            PrefixTag::Wp,
            "anchor",
            anchor_attrs,
            vec![pos_h, pos_v, extent, eff_ext, wrap_node, graphic],
        );
        el(
            XmlNamespace::Wml,
            PrefixTag::W,
            "drawing",
            Vec::new(),
            vec![anchor],
        )
    }

    #[test]
    fn anchored_effect_extent_expands_outward_from_pos_offset() {
        let (pkg, main_part, rel_id) = pkg_with_sample_png();
        let theme = ThemeCatalog::default();
        let wrap_sq = el_n(
            XmlNamespace::Wp,
            PrefixTag::Wp,
            "wrapSquare",
            vec![attr(XmlNamespace::None, "wrapText", "bothSides")],
            Vec::new(),
        );
        let drawing = build_effect_extent_anchor(
            ("page", "posOffset"),
            ("-13970", "0"),
            ("1595755", "914400"),
            ("38100", "38100", "118745", "113030"),
            Some("114300"),
            wrap_sq,
            &rel_id,
        );
        let parsed = parse_anchored_drawing(
            &drawing,
            &main_part,
            Some(&pkg),
            &theme,
            super::DrawingResolveOptions::default(),
        )
        .expect("parsed anchor");

        let ctx = AnchorResolveCtx {
            page_rect: Rect::new(0.0, 0.0, 612.0, 792.0),
            margin_rect: Rect::new(36.0, 36.0, 576.0, 756.0),
            col_rect: Rect::new(36.0, 36.0, 576.0, 756.0),
            anchor_para_y_pt: 36.0,
            anchor_line_y_pt: 36.0,
            anchor_char_x_pt: 36.0,
            page_index: 0,
            mirror_margins: false,
            in_header_footer: false,
        };
        let (placement, obstacle) =
            resolve_anchor_placement(&parsed, ctx, &CompatibilityProfile::default());
        let dbox = placement.drawing.expect("drawing box");
        let obs = obstacle.expect("wrap obstacle");

        assert!(
            (dbox.rect.x0 - (-1.10)).abs() < 0.02,
            "shape box x0 should be -1.10pt, got {}",
            dbox.rect.x0
        );
        assert!(
            (dbox.rect.x1 - 124.55).abs() < 0.02,
            "shape box x1 should be 124.55pt, got {}",
            dbox.rect.x1
        );
        assert!(
            (placement.rect.x0 - (-4.10)).abs() < 0.02,
            "aabb x0 should expand outward to -4.10pt, got {}",
            placement.rect.x0
        );
        assert!(
            (placement.rect.y0 - (-3.00)).abs() < 0.02,
            "aabb y0 should expand outward to -3.00pt, got {}",
            placement.rect.y0
        );
        assert!(
            (placement.rect.x1 - 133.90).abs() < 0.02,
            "aabb x1 should be 133.90pt, got {}",
            placement.rect.x1
        );
        assert!(
            (obs.outer_rect.x1 - 142.90).abs() < 0.02,
            "wrap outer x1 should be 142.90pt (< 144pt = 36+108pt), got {}",
            obs.outer_rect.x1
        );
    }

    #[test]
    fn anchored_effect_extent_aligned_right_bottom_aligns_shape_box_to_margin() {
        let (pkg, main_part, rel_id) = pkg_with_sample_png();
        let theme = ThemeCatalog::default();
        let wrap_none = el_n(
            XmlNamespace::Wp,
            PrefixTag::Wp,
            "wrapNone",
            Vec::new(),
            Vec::new(),
        );
        let drawing = build_effect_extent_anchor(
            ("margin", "align"),
            ("right", "bottom"),
            ("1270000", "914400"),
            ("38100", "25400", "76200", "50800"),
            None,
            wrap_none,
            &rel_id,
        );
        let parsed = parse_anchored_drawing(
            &drawing,
            &main_part,
            Some(&pkg),
            &theme,
            super::DrawingResolveOptions::default(),
        )
        .expect("parsed aligned anchor");

        let ctx = AnchorResolveCtx {
            page_rect: Rect::new(0.0, 0.0, 612.0, 792.0),
            margin_rect: Rect::new(72.0, 72.0, 540.0, 720.0),
            col_rect: Rect::new(72.0, 72.0, 540.0, 720.0),
            anchor_para_y_pt: 72.0,
            anchor_line_y_pt: 72.0,
            anchor_char_x_pt: 72.0,
            page_index: 0,
            mirror_margins: false,
            in_header_footer: false,
        };
        let (placement, obstacle) =
            resolve_anchor_placement(&parsed, ctx, &CompatibilityProfile::default());
        assert!(obstacle.is_none());
        let dbox = placement.drawing.expect("drawing box");

        assert!(
            (dbox.rect.x1 - 540.0).abs() < 0.02,
            "right-aligned shape x1 should align to margin 540pt, got {}",
            dbox.rect.x1
        );
        assert!(
            (dbox.rect.y1 - 720.0).abs() < 0.02,
            "bottom-aligned shape y1 should align to margin 720pt, got {}",
            dbox.rect.y1
        );
        assert!(
            (placement.rect.x1 - 546.0).abs() < 0.02,
            "aabb x1 should expand outward by 6pt to 546pt, got {}",
            placement.rect.x1
        );
        assert!(
            (placement.rect.y1 - 724.0).abs() < 0.02,
            "aabb y1 should expand outward by 4pt to 724pt, got {}",
            placement.rect.y1
        );
    }
}
