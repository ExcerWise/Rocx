use super::{
    Arc, BlockBox, CropRectFraction, DiagramShapeBox, ImageEffectsSpec, InlineAttachmentCard,
    NodeId, PartId, RgbColor, ShapeEffectsSpec, ShapeFill, ShapeStrokeDash, ShapeSubpath,
    TextOutlineCap, TextOutlineCompound, TextOutlineDash, TextOutlineJoin, TextWarpSpec,
};

/// Static vector stroke parsed from embedded OOXML InkML (`<inkml:trace>`).
#[derive(Debug, Clone, PartialEq)]
pub struct InkStroke {
    /// Ordered stroke sample coordinates in local drawing-box points.
    pub points_pt: Vec<(f64, f64)>,
    /// Stroke width in typographic points (`> 0.0`).
    pub width_pt: f64,
    /// Stroke sRGB color.
    pub color: RgbColor,
    /// Stroke opacity in `0.0..=1.0`.
    pub alpha: f32,
}

/// DrawingML shape or image layout box (Task 8).
#[derive(Debug, Clone, PartialEq)]
pub struct DrawingBox {
    /// Drawing element `NodeId`.
    pub node_id: NodeId,
    /// Owning OPC part.
    pub part_id: PartId,
    /// Optional embedded relationship ID (`a:blip/@r:embed`).
    pub embed_rel_id: Option<Arc<str>>,
    /// Bounding box in page points.
    pub rect: kurbo::Rect,
    /// Rotation angle in degrees.
    pub rotation_deg: f64,
    /// Horizontal flip flag.
    pub flip_h: bool,
    /// Vertical flip flag.
    pub flip_v: bool,
    /// Opacity multiplier in `0.0..=1.0` (`1.0` = opaque).
    pub opacity: f32,
    /// Normalized `<a:srcRect>` crop fractions (`0.0..=1.0`).
    pub crop: CropRectFraction,
    /// Optional vector shape geometry path in page points.
    pub vector_path: Option<kurbo::BezPath>,
    /// Optional solid fill color.
    pub fill_color: Option<RgbColor>,
    /// Optional stroke color.
    pub stroke_color: Option<RgbColor>,
    /// Optional stroke width in points.
    pub stroke_width_pt: f64,
    /// Nested textbox content blocks (`wps:txbx/w:txbxContent`).
    pub textbox_blocks: Arc<[BlockBox]>,
    /// Non-destructive pixel/color effects (`<a:blip>`), `None` when identity.
    pub image_effects: Option<Box<ImageEffectsSpec>>,
    /// Stroke dash pattern (`<a:prstDash>`), `Solid` by default.
    pub stroke_dash: ShapeStrokeDash,
    /// Shared DrawingML linked-textbox chain identifier (`wps:txbx/@id` or `wps:linkedTxbx/@id`).
    pub linked_txbx_id: Option<u32>,
    /// Zero-based sequence index in a linked-textbox chain (`Some(0)` on head, `Some(seq)` on followers).
    pub linked_txbx_seq: Option<u32>,
    /// `true` when text content exceeds the capacity of this text box (or the final linked chain box).
    pub has_overflow: bool,
    /// Synthesized vector shapes & text runs for SmartArt (`dgm:`) diagrams.
    pub diagram_shapes: Arc<[DiagramShapeBox]>,
    /// Optional media poster card overlay metadata (`<a:videoFile>`, `<a:audioFile>`, `<rocx:media>`).
    pub attachment_card: Option<Arc<InlineAttachmentCard>>,
    /// Optional gradient, pattern, or bitmap shape fill (`a:gradFill`, `a:pattFill`, `a:blipFill`).
    pub shape_fill: Option<Box<ShapeFill>>,
    /// Optional DrawingML WordArt text warp (`a:bodyPr/a:prstTxWarp`).
    pub text_warp: Option<Arc<TextWarpSpec>>,
    /// Optional extended DrawingML styling, subpaths, arrowheads, strokes, and effects.
    pub style_extras: Option<Arc<DrawingStyleExtras>>,
}

/// Extended DrawingML styling, multi-subpath geometry, arrowheads, rich strokes, and
/// shape/3D effects shared by [`DrawingBox`] and [`DiagramShapeBox`].
#[derive(Debug, Clone, PartialEq)]
pub struct DrawingStyleExtras {
    pub fill_alpha: f32,
    pub stroke_alpha: f32,
    pub stroke_fill: Option<ShapeFill>,
    pub stroke_cap: TextOutlineCap,
    pub stroke_join: TextOutlineJoin,
    pub stroke_compound: TextOutlineCompound,
    pub stroke_prst_dash: Option<TextOutlineDash>,
    pub stroke_custom_dash: Option<(Vec<f32>, f32)>,
    pub subpaths: Vec<ShapeSubpath>,
    pub arrowheads: Vec<DiagramShapeBox>,
    pub effects: Option<ShapeEffectsSpec>,
    pub composite_textbox_blocks: Arc<[BlockBox]>,
    pub composite_textbox_rect: Option<kurbo::Rect>,
    pub composite_textbox_transform: Option<[f64; 6]>,
    /// Optional InkML vector ink strokes (`<inkml:ink>` / `w14:contentPart`).
    pub ink_strokes: Arc<[InkStroke]>,
}

impl Default for DrawingStyleExtras {
    fn default() -> Self {
        Self {
            fill_alpha: 1.0,
            stroke_alpha: 1.0,
            stroke_fill: None,
            stroke_cap: TextOutlineCap::Butt,
            stroke_join: TextOutlineJoin::default(),
            stroke_compound: TextOutlineCompound::Single,
            stroke_prst_dash: None,
            stroke_custom_dash: None,
            subpaths: Vec::new(),
            arrowheads: Vec::new(),
            effects: None,
            composite_textbox_blocks: Arc::from([]),
            composite_textbox_rect: None,
            composite_textbox_transform: None,
            ink_strokes: Arc::from([]),
        }
    }
}
