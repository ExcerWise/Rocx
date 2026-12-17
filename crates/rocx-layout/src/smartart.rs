//! Deterministic SmartArt (`dgm:` / `dsp:`) vector synthesis and `drawing*.xml` resolution for all 11 layouts and 6 theme palettes.

use std::sync::Arc;

use kurbo::{Affine, BezPath, Ellipse, Point, Rect, RoundedRect, Shape};
use rocx_contracts::{
    ImageEffectsSpec, NodeId, PartId, ShapeStrokeDash, SmartArtColorPalette, SmartArtLayoutKind,
};
use rocx_fonts::{FontFallbackSpec, ShapingOptions, TextMeasurer};
use rocx_store::{
    OoxmlElement, OoxmlNode, OoxmlPackage, SmartArtNode, SmartArtNodeRole, SmartArtSpec,
    find_diagram_data_part, find_diagram_drawing_part, read_smartart_spec,
    smartart::parse_diagram_data_element,
};
use unicode_script::Script;

use crate::cascade::{UnderlineStyle, VerticalAlign};
use crate::drawing::{DspDrawingResolveCtx, TextboxLayoutFn, resolve_dsp_drawing_shapes};
use crate::model::{
    DrawingStyleExtras, GlyphPositionSlot, PositionedRun, PositionedRunExtras, PositionedRunKind,
    ShapeFill, shift_drawing_style_extras,
};
use crate::text_effects::{LegacyTextEffects, TextWarpSpec};
use crate::theme::{RgbColor, ThemeCatalog, apply_theme_tint_shade};

/// Embedded image metadata for a `<pic:pic>` child inside a composite `<wpg:wgp>` / `<wpc:wpc>` / `<dsp:spTree>` drawing.
#[derive(Debug, Clone, PartialEq)]
pub struct DiagramShapeImage {
    /// Relationship identifier (`r:embed`) referencing the image media part.
    pub embed_rel_id: Arc<str>,
    /// Optional OPC part owning `embed_rel_id` (for `word/diagrams/drawing*.xml` node images).
    pub source_part_id: Option<PartId>,
    /// Source crop fractions (`a:srcRect`).
    pub crop: crate::drawing::CropRectFraction,
    /// Opacity in `0.0..=1.0`.
    pub opacity: f32,
    /// Clockwise rotation in degrees.
    pub rotation_deg: f64,
    /// Horizontal flip (`a:xfrm/@flipH`).
    pub flip_h: bool,
    /// Vertical flip (`a:xfrm/@flipV`).
    pub flip_v: bool,
    /// Optional DrawingML image effects.
    pub image_effects: Option<ImageEffectsSpec>,
    /// Optional unrotated image bounds when `DiagramShapeBox::rect` holds a rotated vector AABB.
    pub unrotated_image_rect: Option<Rect>,
}

/// One synthesized vector node or connector shape inside a SmartArt [`crate::model::DrawingBox`].
#[derive(Debug, Clone, PartialEq)]
pub struct DiagramShapeBox {
    /// Bounding rectangle in page points.
    pub rect: Rect,
    /// Optional vector geometry path in page points (`None` paints `rect`).
    pub vector_path: Option<BezPath>,
    /// Optional solid fill color.
    pub fill_color: Option<RgbColor>,
    /// Optional solid stroke color.
    pub stroke_color: Option<RgbColor>,
    /// Stroke width in points.
    pub stroke_width_pt: f64,
    /// Stroke dash pattern (`Solid` by default).
    pub stroke_dash: ShapeStrokeDash,
    /// Fitted text runs positioned inside this shape.
    pub runs: Vec<PositionedRun>,
    /// Optional embedded picture payload for composite `<pic:pic>` children.
    pub image: Option<Box<DiagramShapeImage>>,
    /// Optional non-solid gradient, pattern, or bitmap fill.
    pub shape_fill: Option<Box<ShapeFill>>,
    /// Optional DrawingML WordArt text warp (`a:bodyPr/a:prstTxWarp`).
    pub text_warp: Option<Arc<TextWarpSpec>>,
    /// Optional extended DrawingML styling, subpaths, arrowheads, strokes, effects, and textbox blocks.
    pub style_extras: Option<Arc<DrawingStyleExtras>>,
}

mod palette_colors;
use self::palette_colors::{
    assign_hier_rects, build_hier_tree, collect_hier_shapes, contrasting_text_color,
    fit_label_runs, format_node_with_children, push_connector_path, resolve_palette_colors,
    rounded_card_box, synthesize_block_list, synthesize_cycle, synthesize_process,
};
pub(crate) use self::palette_colors::{shape_text_line, shift_diagram_shapes};

mod synthesize;
pub(crate) use self::synthesize::resolve_smartart_diagram_shapes;
pub use self::synthesize::synthesize_smartart_shapes;

#[derive(Clone, Copy)]
struct PaletteColors {
    fills: [RgbColor; 6],
    strokes: [RgbColor; 6],
    connector: RgbColor,
    stroke_width_pt: f64,
}

struct SynthCtx<'a> {
    part_id: &'a PartId,
    drawing_id: NodeId,
    measurer: Option<&'a dyn TextMeasurer>,
    colors: PaletteColors,
}

impl SynthCtx<'_> {
    fn style_for(&self, index: usize) -> (RgbColor, RgbColor, RgbColor) {
        let fill = self.colors.fills[index % 6];
        let stroke = self.colors.strokes[index % 6];
        let text = contrasting_text_color(fill);
        (fill, stroke, text)
    }
}

struct HierLayoutNode<'a> {
    node: &'a SmartArtNode,
    depth: usize,
    weight: f64,
    rect: Rect,
    assistants: Vec<HierLayoutNode<'a>>,
    subordinates: Vec<HierLayoutNode<'a>>,
}

pub(crate) struct SmartArtResolveCtx<'a, 'b> {
    pub(crate) pkg: Option<&'a OoxmlPackage>,
    pub(crate) part_id: &'a PartId,
    pub(crate) drawing_id: NodeId,
    pub(crate) local_rect: Rect,
    pub(crate) theme: &'a ThemeCatalog,
    pub(crate) measurer: Option<&'a dyn TextMeasurer>,
    pub(crate) textbox_depth: usize,
    pub(crate) layout_tbx: Option<TextboxLayoutFn<'b>>,
}
