//! DrawingML anchors, text-wrap contours, preset shape synthesis, and offline image/SVG probing.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Arc;

use kurbo::{Affine, BezPath, Point, Rect};
use rocx_contracts::{
    Angle60k, ArtisticImageEffect, Emu, ImageEffectsSpec, NodeId, PartId, Percentage1000,
    ShapeStrokeDash,
};
use rocx_fonts::{
    BodyTextVertical, FontFallbackSpec, ShapingOptions, TextMeasurer, VerticalLayoutMode,
};
use rocx_store::{
    EmbeddedObjectKind, EmbeddedObjectSummary, MAX_MCE_DEPTH, MceContext, MceScope, OLE_OFFICE_NS,
    OoxmlElement, OoxmlNode, OoxmlPackage, ROCX_EXT_NS, TargetMode, XmlNamespace,
    ops::find_element_in_part, part_name_key, read_drawing_effects, read_embedded_object_summary,
};
use serde::{Deserialize, Serialize};
use unicode_script::Script;

use crate::cascade::{UnderlineStyle, VerticalAlign};
use crate::compat::{CompatibilityProfile, CompatibilityRule};
use crate::header_footer::{any_rel_attr, parse_css_length_pt, parse_css_props};
use crate::limits::{
    MAX_DRAWING_EXTENT_PT, MAX_IMAGE_ALLOC_BYTES, MAX_IMAGE_BYTES, MAX_IMAGE_DIMENSION_PX,
    MAX_RASTER_PIXELS, MAX_SHAPE_POINTS, MAX_SHAPE_TEXTBOX_DEPTH, MAX_SVG_BYTES, MAX_SVG_XML_NODES,
    MAX_THEME_SEARCH_NODES,
};
use crate::model::{
    AnchorPlacement, AttachmentCardKind, BlockBox, DrawingBox, DrawingStyleExtras,
    GlyphPositionSlot, GradientStop, InkStroke, InlineAttachmentCard, LineBox, ParagraphBox,
    PositionedRun, PositionedRunExtras, PositionedRunKind, ShapeFill,
};
use crate::shape_geom::{
    ShapePathFillMode, ShapeSubpath, apply_open_path_arrowheads, apply_shape_rect_transform,
    build_custom_geometry, build_preset_bez_path_with_guides, parse_line_end_arrow,
};
use crate::smartart::{
    DiagramShapeBox, DiagramShapeImage, SmartArtResolveCtx, resolve_smartart_diagram_shapes,
    shift_diagram_shapes,
};
use crate::text_effects::{
    LegacyTextEffects, ShapeEffectsSpec, TextEffectsSpec, TextFillEffect, TextOutlineCap,
    TextOutlineCompound, TextOutlineDash, TextOutlineFill, TextOutlineJoin, TextWarpSpec,
    parse_dml_ln_outline, parse_dml_sp_effects, parse_prst_tx_warp, parse_w14_text_outline,
    resolve_color_element_rgba, resolve_color_rgba_ex, shape_effects_from_fmt_style,
};
use crate::theme::{RgbColor, ThemeCatalog};
use crate::theme_fmt::{ThemeFmtFill, ThemeFmtLine, parse_pct_100k};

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
    PctFrac(f64),
}

/// Vertical position specification.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AnchorPosCoordV {
    OffsetPt(f64),
    Align(AnchorAlignV),
    PctFrac(f64),
}

/// Relative horizontal width sizing (`wp14:sizeRelH`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SizeRelSpecH {
    pub rel: DrawingAnchorRelH,
    pub pct_frac: f64,
}

/// Relative vertical height sizing (`wp14:sizeRelV`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SizeRelSpecV {
    pub rel: DrawingAnchorRelV,
    pub pct_frac: f64,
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
    pub size_rel_h: Option<SizeRelSpecH>,
    pub size_rel_v: Option<SizeRelSpecV>,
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

/// Parameters forwarded into [`TextboxLayoutFn`] when laying out `w:txbxContent`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TextboxLayoutParams {
    pub inner_w: f64,
    pub next_depth: usize,
    pub vert_mode: VerticalLayoutMode,
    pub font_scale: f32,
    pub ln_spc_reduction: f32,
}

/// Callback interface for laying out nested `w:txbxContent` stories without circular imports.
pub(crate) type TextboxLayoutFn<'a> =
    &'a mut dyn FnMut(&OoxmlElement, TextboxLayoutParams) -> Vec<BlockBox>;

/// Options passed when resolving inline or anchored drawings (`TextMeasurer`, textbox recursion).
#[derive(Default)]
pub(crate) struct DrawingResolveOptions<'a, 'b> {
    pub measurer: Option<&'a dyn TextMeasurer>,
    pub textbox_depth: usize,
    pub layout_tbx: Option<TextboxLayoutFn<'b>>,
    pub preprobed_media: Option<&'a MediaProbeMap>,
    pub strict_sandbox_media: bool,
    pub anchor_rel_bounds: Option<(Rect, Rect)>,
    pub anchor_extent_override: (Option<f64>, Option<f64>),
}

mod anchored_drawing;
#[cfg(test)]
use self::anchored_drawing::count_external_css_refs;
pub(crate) use self::anchored_drawing::{
    drawing_is_anchored, parse_anchored_drawing, resolve_inline_drawing,
};
pub use self::anchored_drawing::{
    fit_image_size_to_bounds_pt, is_jxl_signature, probe_image_natural_size_pt,
    probe_raster_dimensions, probe_raster_dpi, probe_svg_dimensions,
};

mod common_drawing;
#[cfg(test)]
use self::common_drawing::scale_drawing_geometry_for_resize;
use self::common_drawing::{
    attach_ink_strokes_to_extras, compute_sp_tree_root_transform, resolve_common_drawing,
};
pub(crate) use self::common_drawing::{
    available_segments_for_band, next_obstacle_clear_y, resolve_anchor_placement,
};

mod shapes;
pub(crate) use self::shapes::resolve_dsp_drawing_shapes;
use self::shapes::{parse_twips_f64_opt, resolve_composite_vector_shapes};

mod card;
pub(crate) use self::card::{build_card_positioned_run, resolve_inline_embedded_object_preview};
use self::card::{
    card_from_summary, extract_wsp_txbx_runs, fallback_ole_summary, find_embedded_rel_id,
    resolve_drawing_attachment_card,
};

mod shape_stroke_props;
pub(crate) use self::shape_stroke_props::{
    find_svg_blip_rel_id, resolve_fill_and_stroke_full, resolve_inline_embedded_object,
    resolve_rel_target, shift_attachment_card,
};
use self::shape_stroke_props::{
    lookup_preprobed, parse_blip_opacity, parse_effect_extent, parse_src_rect,
    preprobed_natural_pt, resolve_blip_and_media, resolve_extent_dimensions,
    resolve_group_fill_only, resolve_shape_appearance,
};

mod arrowheads_specs;
use self::arrowheads_specs::{
    apply_arrowheads_to_geom, build_shape_geometry_paths, finalize_standalone_geom_and_extras,
    parse_grad_fill, parse_patt_fill, parse_shape_spec, parse_sp_blip_fill,
    resolve_ink_strokes_for_container,
};
pub(crate) use self::arrowheads_specs::{
    apply_arrowheads_with_specs, build_style_extras_if_needed, first_color_of_shape_fill,
    merge_subpath_elements, parse_blip_effects, parse_inline_content_part_drawing,
    resolve_drawingml_color,
};

mod blocks;
use self::blocks::{
    parse_rel_h_token, parse_rel_v_token, resolve_dml_txbody_blocks_expanded,
    resolve_dml_txbody_blocks_with_defaults, resolve_linked_textbox_meta,
    resolve_textbox_blocks_expanded, resolve_textbox_blocks_for_wsp,
};
pub(crate) use self::blocks::{parse_textbox_body_layout_props, vertical_textbox_h_shift};

mod vml_anchors_fallback;
use self::vml_anchors_fallback::{
    anchor_rel_h_span, anchor_rel_v_span, attr_bool, attr_emu_pt, elem_text,
    find_chart_element_mce, parse_anchored_vml_pict, parse_position_h, parse_position_v,
    parse_size_rel_h, parse_size_rel_v, parse_wrap_mode, resolve_anchor_effective_size,
    resolve_coord_h, resolve_coord_v, resolve_inline_vml_pict,
};
pub(crate) use self::vml_anchors_fallback::{
    attr_opt_i64, attr_str, emu_i64_to_pt, find_child_local, find_descendant_named,
    parse_vml_anchors_with_fallback, parse_vml_textbox, parse_vml_wrap_kind, resolve_vml_imagedata,
    rotated_aabb,
};

const DEFAULT_DPI: f64 = 96.0;
const MIN_VALID_DPI: f64 = 10.0;
const MAX_VALID_DPI: f64 = 10_000.0;
const MAX_DPI_SCAN_CHUNKS: usize = 64;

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
    appearance: ShapeAppearance<'a>,
    textbox_blocks: Arc<[BlockBox]>,
    linked_txbx_id: Option<u32>,
    linked_txbx_seq: Option<u32>,
    has_overflow: bool,
    image_effects: Option<Box<ImageEffectsSpec>>,
    diagram_shapes: Arc<[DiagramShapeBox]>,
    attachment_card: Option<Arc<InlineAttachmentCard>>,
    text_warp: Option<Arc<TextWarpSpec>>,
    ink_strokes: Arc<[InkStroke]>,
}

struct ShapeSpec<'a> {
    preset: Option<String>,
    adjustments: Vec<(String, f64)>,
    cust_geom: Option<&'a OoxmlElement>,
}

#[derive(Clone, Copy)]
struct CompositeTransform {
    emu_to_pt: Affine,
    net_rot_deg: f64,
    net_flip_h: bool,
    net_flip_v: bool,
}

impl Default for CompositeTransform {
    fn default() -> Self {
        Self {
            emu_to_pt: Affine::scale(1.0 / EMU_PER_PT),
            net_rot_deg: 0.0,
            net_flip_h: false,
            net_flip_v: false,
        }
    }
}

impl CompositeTransform {
    fn axis_scales_pt(self) -> (f64, f64) {
        let [a, b, c, d, _, _] = self.emu_to_pt.as_coeffs();
        (a.hypot(b), c.hypot(d))
    }

    fn transform_pt_delta_scale(
        self,
        x_emu: f64,
        y_emu: f64,
        cx_emu: f64,
        cy_emu: f64,
        w_pt: f64,
        h_pt: f64,
    ) -> Affine {
        let sx = if w_pt > 1e-9 { cx_emu / w_pt } else { 1.0 };
        let sy = if h_pt > 1e-9 { cy_emu / h_pt } else { 1.0 };
        self.emu_to_pt * Affine::translate((x_emu, y_emu)) * Affine::scale_non_uniform(sx, sy)
    }

    fn map_rect_aabb(self, x: f64, y: f64, cx: f64, cy: f64) -> Rect {
        let corners = [
            self.emu_to_pt * Point::new(x, y),
            self.emu_to_pt * Point::new(x + cx, y),
            self.emu_to_pt * Point::new(x + cx, y + cy),
            self.emu_to_pt * Point::new(x, y + cy),
        ];
        let mut x0 = f64::INFINITY;
        let mut y0 = f64::INFINITY;
        let mut x1 = f64::NEG_INFINITY;
        let mut y1 = f64::NEG_INFINITY;
        for p in corners {
            x0 = x0.min(p.x);
            y0 = y0.min(p.y);
            x1 = x1.max(p.x);
            y1 = y1.max(p.y);
        }
        Rect::new(x0, y0, x1, y1)
    }
}

#[derive(Clone)]
struct GroupResolvedFill {
    fill_color: Option<RgbColor>,
    fill_alpha: f32,
    shape_fill: Option<Box<ShapeFill>>,
}

struct CompositeCtx<'a, 'b> {
    part_id: &'a PartId,
    theme: &'a ThemeCatalog,
    measurer: Option<&'a dyn TextMeasurer>,
    textbox_depth: usize,
    layout_tbx: Option<TextboxLayoutFn<'b>>,
}

pub(crate) struct DspDrawingResolveCtx<'a, 'b> {
    pub(crate) part_id: &'a PartId,
    pub(crate) canvas_w_pt: f64,
    pub(crate) canvas_h_pt: f64,
    pub(crate) theme: &'a ThemeCatalog,
    pub(crate) measurer: Option<&'a dyn TextMeasurer>,
    pub(crate) textbox_depth: usize,
    pub(crate) layout_tbx: Option<TextboxLayoutFn<'b>>,
}

#[derive(Default)]
struct DmlTextStyleDefaults {
    color: Option<RgbColor>,
    font_family: Option<String>,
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

pub(crate) struct CardTextRunSpec<'a> {
    pub part_id: &'a PartId,
    pub node_id: NodeId,
    pub text: &'a str,
    pub x_pt: f64,
    pub baseline_y_pt: f64,
    pub font_size_pt: f32,
    pub bold: bool,
    pub color: RgbColor,
}

pub(crate) struct ShapeAppearance<'a> {
    pub fill_color: Option<RgbColor>,
    pub fill_alpha: f32,
    pub shape_fill: Option<Box<ShapeFill>>,
    pub stroke_color: Option<RgbColor>,
    pub stroke_alpha: f32,
    pub stroke_fill: Option<ShapeFill>,
    pub stroke_width_pt: f64,
    pub stroke_dash: ShapeStrokeDash,
    pub stroke_prst_dash: Option<TextOutlineDash>,
    pub stroke_custom_dash: Option<(Vec<f32>, f32)>,
    pub stroke_cap: TextOutlineCap,
    pub stroke_join: TextOutlineJoin,
    pub stroke_compound: TextOutlineCompound,
    pub effects: Option<ShapeEffectsSpec>,
    pub ln_el: Option<&'a OoxmlElement>,
}

impl Default for ShapeAppearance<'_> {
    fn default() -> Self {
        Self {
            fill_color: None,
            fill_alpha: 1.0,
            shape_fill: None,
            stroke_color: None,
            stroke_alpha: 1.0,
            stroke_fill: None,
            stroke_width_pt: 0.0,
            stroke_dash: ShapeStrokeDash::Solid,
            stroke_prst_dash: None,
            stroke_custom_dash: None,
            stroke_cap: TextOutlineCap::Butt,
            stroke_join: TextOutlineJoin::default(),
            stroke_compound: TextOutlineCompound::Single,
            effects: None,
            ln_el: None,
        }
    }
}

pub(crate) struct CompositeTextboxOutput {
    pub blocks: Arc<[BlockBox]>,
    pub local_rect: Option<Rect>,
    pub transform: Option<[f64; 6]>,
}

impl Default for CompositeTextboxOutput {
    fn default() -> Self {
        Self {
            blocks: Arc::from([]),
            local_rect: None,
            transform: None,
        }
    }
}

#[cfg(test)]
fn build_preset_bez_path(
    preset: &str,
    rect: Rect,
    adjustments: &[(String, f64)],
) -> Option<BezPath> {
    build_preset_bez_path_with_guides(preset, rect, adjustments)
}

#[cfg(test)]
fn build_custom_bez_path(cust_geom: &OoxmlElement, rect: Rect) -> Option<BezPath> {
    let subpaths = build_custom_geometry(cust_geom, rect)?;
    let mut out = BezPath::new();
    for sub in subpaths {
        for el in sub.path.elements() {
            if out.elements().len() >= MAX_SHAPE_POINTS {
                break;
            }
            out.push(*el);
        }
    }
    (!out.elements().is_empty()).then_some(out)
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct TextboxBodyProps {
    pub l_ins: f64,
    pub t_ins: f64,
    pub r_ins: f64,
    pub b_ins: f64,
    pub valign: TextboxVAlign,
    pub vert: BodyTextVertical,
    pub num_cols: usize,
    pub col_space_pt: f64,
    pub sp_autofit: bool,
    pub font_scale: f32,
    pub ln_spc_reduction: f32,
}

impl Default for TextboxBodyProps {
    fn default() -> Self {
        Self {
            l_ins: DEFAULT_TBX_LR_INSET_PT,
            t_ins: DEFAULT_TBX_TB_INSET_PT,
            r_ins: DEFAULT_TBX_LR_INSET_PT,
            b_ins: DEFAULT_TBX_TB_INSET_PT,
            valign: TextboxVAlign::Top,
            vert: BodyTextVertical::Horz,
            num_cols: 1,
            col_space_pt: 0.0,
            sp_autofit: false,
            font_scale: 1.0,
            ln_spc_reduction: 0.0,
        }
    }
}

struct DmlRunStyle {
    size_pt: f32,
    bold: bool,
    italic: bool,
    font_family: Option<String>,
    color: RgbColor,
    effects: Option<Arc<TextEffectsSpec>>,
}

struct DmlParaRunCtx<'a> {
    part_id: &'a PartId,
    drawing_id: NodeId,
    theme: &'a ThemeCatalog,
    measurer: &'a dyn TextMeasurer,
    font_scale: f32,
    defaults: &'a DmlTextStyleDefaults,
}

struct DmlTxBodyArgs<'a> {
    tx_body: &'a OoxmlElement,
    part_id: &'a PartId,
    drawing_id: NodeId,
    shape_w: f64,
    shape_h: f64,
    theme: &'a ThemeCatalog,
    measurer: Option<&'a dyn TextMeasurer>,
    defaults: DmlTextStyleDefaults,
}

pub(crate) struct VmlResolvedShape {
    pub unrotated_w: f64,
    pub unrotated_h: f64,
    pub behind_doc: bool,
    pub layout_in_cell: bool,
    pub rel_h: DrawingAnchorRelH,
    pub coord_h: AnchorPosCoordH,
    pub rel_v: DrawingAnchorRelV,
    pub coord_v: AnchorPosCoordV,
    pub wrap_kind: DrawingWrapKind,
    pub drawing: DrawingBox,
}

#[cfg(test)]
mod tests;
