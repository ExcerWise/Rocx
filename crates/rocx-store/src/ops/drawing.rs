//! DrawingML / WordprocessingML drawing and picture operations (`w:drawing`, media, `.rels`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{
    ImageColorMode, ImageEffectsSpec, NodeId, PartId, ResourceLimits, ShapePresetKind,
    ShapeStrokeDash, sanitize_hyperlink_url,
};
use serde::{Deserialize, Serialize};

use crate::barcode::{
    BarcodeSpec, build_barcode_ext_node, is_barcode_ext, read_barcode_spec, render_barcode_svg,
};
use crate::errors::{StoreError, StoreRejection};
use crate::namespaces::{
    ADEC_NS, DGM_NS, PIC_NS, PrefixTag, ROCX_EXT_NS, ROCX_IMAGE_ADJUST_EXT_URI, WPS_NS,
    XmlNamespace,
};
use crate::opc::{
    REL_TYPE_AUDIO, REL_TYPE_DIAGRAM_COLORS, REL_TYPE_DIAGRAM_DATA, REL_TYPE_DIAGRAM_DRAWING,
    REL_TYPE_DIAGRAM_LAYOUT, REL_TYPE_DIAGRAM_QUICK_STYLE, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE,
    REL_TYPE_MEDIA, REL_TYPE_OLE_OBJECT, REL_TYPE_PACKAGE, REL_TYPE_VIDEO, TargetMode,
};
use crate::opc_names::rels_part_for;
use crate::ops::lifecycle::{is_part_targeted_by_any_rel, part_exists_case_insensitive};
use crate::ops::links::{RelsAttrBuilder, maybe_gc_hyperlink_rel, part_references_rel_id};
use crate::ops::text::{
    InlineInsertOptions, insert_inline_nodes_at_offset, is_run_like, require_paragraph_editable,
};
use crate::ops::{
    AppliedOpSummary, ImpactClass, TreeDocOp, WmlBuilder, ancestor_sdt_lock,
    clone_subtree_fresh_ids, collect_subtree_ids, commit_part_to_package,
    ensure_ns_bindings_if_absent, find_element_in_part, find_element_indexed,
    has_revision_ancestor, is_ppr, is_rpr, replace_element_in_part, subtree_has_revision_markup,
    validate_non_empty_xml,
};
use crate::package::OoxmlPackage;
use crate::package_edit::{
    add_relationship, ensure_part, ensure_raw_part, remove_part, remove_relationship,
};
use crate::revision_view::project_final_paragraph_text;
use crate::smartart::{
    SmartArtSpec, build_diagram_colors_part, build_diagram_data_part_with_drawing,
    build_diagram_drawing_part, build_diagram_layout_part, build_diagram_quick_style_part,
    data_model_ext_rel_id, find_dgm_rel_ids, validate_smartart_spec,
};
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart,
    OoxmlText, PartIndex,
};
use crate::xml::NamespaceBinding;
use crate::xml_util::{is_valid_xml_text, parse_i64_bytes};

/// OOXML `<a:ext uri="...">` identifier for MS-ODRAWXML decorative drawings.
pub const DECORATIVE_EXT_URI: &str = "{C183D7F6-B498-43B3-948B-1728B52AA6E4}";

const ST_POSITION_OFFSET_MIN: i64 = -2_147_483_648;
const ST_POSITION_OFFSET_MAX: i64 = 2_147_483_647;
const ST_COORDINATE_MIN: i64 = -27_273_042_329_600;
const ST_COORDINATE_MAX: i64 = 27_273_042_316_900;
const ST_POSITIVE_COORDINATE_MAX: i64 = 27_273_042_316_900;
const DRAWING_WRAP_POLYGON_MAX_POINTS: usize = 512;
const CROP_SCALE_MAX: i32 = 100_000;
const OPACITY_SCALE_MAX: i32 = 100_000;

/// Horizontal anchor reference base (`ST_RelFromH`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HorizontalRelativeFrom {
    /// Relative to page margins (`"margin"`).
    Margin,
    /// Relative to page edge (`"page"`).
    Page,
    /// Relative to current column (`"column"`).
    Column,
    /// Relative to anchor character (`"character"`).
    Character,
    /// Relative to left margin (`"leftMargin"`).
    LeftMargin,
    /// Relative to right margin (`"rightMargin"`).
    RightMargin,
    /// Relative to inside margin (`"insideMargin"`).
    InsideMargin,
    /// Relative to outside margin (`"outsideMargin"`).
    OutsideMargin,
}

impl HorizontalRelativeFrom {
    /// Returns the OOXML `relativeFrom` attribute string.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::Margin => "margin",
            Self::Page => "page",
            Self::Column => "column",
            Self::Character => "character",
            Self::LeftMargin => "leftMargin",
            Self::RightMargin => "rightMargin",
            Self::InsideMargin => "insideMargin",
            Self::OutsideMargin => "outsideMargin",
        }
    }
}

/// Vertical anchor reference base (`ST_RelFromV`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VerticalRelativeFrom {
    /// Relative to top/bottom margins (`"margin"`).
    Margin,
    /// Relative to page edge (`"page"`).
    Page,
    /// Relative to anchor paragraph (`"paragraph"`).
    Paragraph,
    /// Relative to anchor line (`"line"`).
    Line,
    /// Relative to top margin (`"topMargin"`).
    TopMargin,
    /// Relative to bottom margin (`"bottomMargin"`).
    BottomMargin,
    /// Relative to inside margin (`"insideMargin"`).
    InsideMargin,
    /// Relative to outside margin (`"outsideMargin"`).
    OutsideMargin,
}

impl VerticalRelativeFrom {
    /// Returns the OOXML `relativeFrom` attribute string.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::Margin => "margin",
            Self::Page => "page",
            Self::Paragraph => "paragraph",
            Self::Line => "line",
            Self::TopMargin => "topMargin",
            Self::BottomMargin => "bottomMargin",
            Self::InsideMargin => "insideMargin",
            Self::OutsideMargin => "outsideMargin",
        }
    }
}

/// Horizontal relative alignment keyword (`ST_AlignH`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HorizontalAlign {
    /// Left alignment (`"left"`).
    Left,
    /// Right alignment (`"right"`).
    Right,
    /// Centered alignment (`"center"`).
    Center,
    /// Inside margin alignment (`"inside"`).
    Inside,
    /// Outside margin alignment (`"outside"`).
    Outside,
}

impl HorizontalAlign {
    /// Returns the OOXML `<wp:align>` text value.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
            Self::Center => "center",
            Self::Inside => "inside",
            Self::Outside => "outside",
        }
    }
}

/// Vertical relative alignment keyword (`ST_AlignV`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VerticalAlign {
    /// Top alignment (`"top"`).
    Top,
    /// Bottom alignment (`"bottom"`).
    Bottom,
    /// Centered alignment (`"center"`).
    Center,
    /// Inside margin alignment (`"inside"`).
    Inside,
    /// Outside margin alignment (`"outside"`).
    Outside,
}

impl VerticalAlign {
    /// Returns the OOXML `<wp:align>` text value.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::Center => "center",
            Self::Inside => "inside",
            Self::Outside => "outside",
        }
    }
}

/// Horizontal placement within `wp:positionH`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HorizontalPlacement {
    /// Named horizontal alignment (`<wp:align>`).
    Align(HorizontalAlign),
    /// Signed offset in EMU (`<wp:posOffset>`), bounded by `ST_PositionOffset`.
    OffsetEmu(i64),
}

/// Vertical placement within `wp:positionV`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VerticalPlacement {
    /// Named vertical alignment (`<wp:align>`).
    Align(VerticalAlign),
    /// Signed offset in EMU (`<wp:posOffset>`), bounded by `ST_PositionOffset`.
    OffsetEmu(i64),
}

/// Anchored drawing positioning specification (`wp:positionH` + `wp:positionV`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DrawingPositionSpec {
    /// Horizontal reference frame.
    pub relative_from_h: HorizontalRelativeFrom,
    /// Horizontal placement (alignment or EMU offset).
    pub horizontal: HorizontalPlacement,
    /// Vertical reference frame.
    pub relative_from_v: VerticalRelativeFrom,
    /// Vertical placement (alignment or EMU offset).
    pub vertical: VerticalPlacement,
}

/// Allowed sides for text wrapping (`ST_WrapText`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DrawingWrapText {
    /// Wrap text on both sides (`"bothSides"`).
    BothSides,
    /// Wrap text on left side only (`"left"`).
    Left,
    /// Wrap text on right side only (`"right"`).
    Right,
    /// Wrap text on largest side (`"largest"`).
    Largest,
}

impl DrawingWrapText {
    /// Returns the OOXML `wrapText` attribute value.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::BothSides => "bothSides",
            Self::Left => "left",
            Self::Right => "right",
            Self::Largest => "largest",
        }
    }
}

/// Drawing layout mode / text wrapping specification.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DrawingWrap {
    /// Inline drawing (`<wp:inline>`).
    Inline,
    /// Floating drawing with no text wrapping (`<wp:wrapNone/>`).
    None,
    /// Square text wrapping (`<wp:wrapSquare>`).
    Square {
        /// Wrap sides (`wrapText` attribute).
        wrap_text: DrawingWrapText,
    },
    /// Tight text wrapping (`<wp:wrapTight>` with optional 3..=512-point polygon).
    Tight {
        /// Wrap sides (`wrapText` attribute).
        wrap_text: DrawingWrapText,
        /// Optional `(x, y)` wrap polygon vertices (`ST_Coordinate`), defaults to 0..21600 square.
        polygon: Option<Vec<(i64, i64)>>,
    },
    /// Through text wrapping (`<wp:wrapThrough>` with optional 3..=512-point polygon).
    Through {
        /// Wrap sides (`wrapText` attribute).
        wrap_text: DrawingWrapText,
        /// Optional `(x, y)` wrap polygon vertices (`ST_Coordinate`), defaults to 0..21600 square.
        polygon: Option<Vec<(i64, i64)>>,
    },
    /// Top-and-bottom text wrapping (`<wp:wrapTopAndBottom>`).
    TopAndBottom,
}

/// Normalized picture crop edges (`<a:srcRect>`, `0..=100_000` per edge, sum `< 100_000`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DrawingCrop {
    /// Left crop edge in 1/1000ths of a percent (`l`).
    pub left: i32,
    /// Top crop edge in 1/1000ths of a percent (`t`).
    pub top: i32,
    /// Right crop edge in 1/1000ths of a percent (`r`).
    pub right: i32,
    /// Bottom crop edge in 1/1000ths of a percent (`b`).
    pub bottom: i32,
}

/// Floating anchor configuration used when inserting an anchored drawing (`wp:anchor`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DrawingAnchorSpec {
    /// Horizontal and vertical positioning relative frames and offsets/alignments.
    pub position: DrawingPositionSpec,
    /// Anchor text wrapping mode (`DrawingWrap::Inline` is rejected).
    pub wrap: DrawingWrap,
    /// Whether the drawing sits behind document text (`behindDoc`).
    pub behind_doc: bool,
    /// Whether overlapping anchored drawings are allowed (`allowOverlap`).
    pub allow_overlap: bool,
}

/// One raster drawing replacement payload inside [`TreeDocOp::CompressDrawingImages`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CompressedImageTarget {
    /// Owning modeled part (`None` defaults to the active transaction's target part).
    pub part_id: Option<PartId>,
    /// Target `<w:drawing>` [`NodeId`].
    pub drawing_id: NodeId,
    /// Output allowlisted MIME type (`"image/jpeg"`, `"image/png"`, etc.).
    pub content_type: String,
    /// Re-encoded compressed raster image bytes.
    pub bytes: Vec<u8>,
    /// When `true`, clears `<a:srcRect>` because crop bounds were baked into `bytes`.
    pub reset_crop: bool,
}

/// Maximum number of linked text boxes permitted in a single `wps:txbx`/`wps:linkedTxbx` chain.
pub const MAX_LINKED_TEXTBOX_CHAIN: usize = 32;

const DEFAULT_SHAPE_WIDTH_EMU: i64 = 1_828_800;
const DEFAULT_SHAPE_HEIGHT_EMU: i64 = 914_400;
const DEFAULT_TBX_LR_INSET_EMU: i64 = 91_440;
const DEFAULT_TBX_TB_INSET_EMU: i64 = 45_720;

/// Vertical text anchor inside `<wps:bodyPr/@anchor>`.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ShapeVerticalAnchor {
    /// Top-aligned text (`"t"`, default).
    #[default]
    Top = 0,
    /// Vertically centered text (`"ctr"`).
    Center = 1,
    /// Bottom-aligned text (`"b"`).
    Bottom = 2,
}

impl ShapeVerticalAnchor {
    /// Returns the OOXML `wps:bodyPr/@anchor` token.
    #[must_use]
    pub const fn as_wml_str(self) -> &'static str {
        match self {
            Self::Top => "t",
            Self::Center => "ctr",
            Self::Bottom => "b",
        }
    }

    /// Parses an OOXML `wps:bodyPr/@anchor` or user-facing token into [`ShapeVerticalAnchor`].
    #[must_use]
    pub fn from_str_token(val: &str) -> Option<Self> {
        match val.trim().to_ascii_lowercase().as_str() {
            "t" | "top" => Some(Self::Top),
            "ctr" | "center" | "middle" => Some(Self::Center),
            "b" | "bottom" => Some(Self::Bottom),
            _ => None,
        }
    }
}

/// Text padding insets in EMUs for `<wps:bodyPr>` (`lIns`, `tIns`, `rIns`, `bIns`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ShapeTextInsets {
    /// Left text inset in EMUs (`lIns`).
    pub left_emu: i64,
    /// Top text inset in EMUs (`tIns`).
    pub top_emu: i64,
    /// Right text inset in EMUs (`rIns`).
    pub right_emu: i64,
    /// Bottom text inset in EMUs (`bIns`).
    pub bottom_emu: i64,
}

impl Default for ShapeTextInsets {
    fn default() -> Self {
        Self {
            left_emu: DEFAULT_TBX_LR_INSET_EMU,
            top_emu: DEFAULT_TBX_TB_INSET_EMU,
            right_emu: DEFAULT_TBX_LR_INSET_EMU,
            bottom_emu: DEFAULT_TBX_TB_INSET_EMU,
        }
    }
}

/// Specification for inserting a DrawingML vector shape or text box via [`TreeDocOp::InsertShape`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ShapeInsertSpec {
    /// Preset geometry variant (`<a:prstGeom prst="..."/>`).
    pub preset: ShapePresetKind,
    /// Width in EMUs (`1..=27_273_042_316_900`).
    pub width_emu: i64,
    /// Height in EMUs (`1..=27_273_042_316_900`).
    pub height_emu: i64,
    /// Drawing non-visual name (`wp:docPr/@name`).
    pub name: String,
    /// Optional alternative description (`wp:docPr/@descr`).
    pub alt_text: Option<String>,
    /// Optional solid fill 6-hex RGB color (`None` emits `<a:noFill/>`).
    pub fill_hex: Option<String>,
    /// Optional solid stroke 6-hex RGB color (`None` emits `<a:ln><a:noFill/></a:ln>`).
    pub stroke_hex: Option<String>,
    /// Stroke width in EMUs (`0..=27_273_042_316_900`).
    pub stroke_width_emu: i64,
    /// Stroke preset dash style (`<a:prstDash>`).
    pub stroke_dash: ShapeStrokeDash,
    /// When `true` (or when `body_text` is `Some`), emits `<wps:txbx><w:txbxContent>`.
    pub is_textbox: bool,
    /// Optional initial body text (newlines split into `<w:p>` paragraphs).
    pub body_text: Option<String>,
    /// Vertical anchor alignment inside `<wps:bodyPr>`.
    pub vertical_anchor: ShapeVerticalAnchor,
    /// Optional explicit text insets (`None` uses Word default `91440/45720` EMU insets).
    pub text_insets: Option<ShapeTextInsets>,
    /// Optional line start arrow head (`<a:headEnd type="..."/>`).
    pub head_end: Option<String>,
    /// Optional line end arrow head (`<a:tailEnd type="..."/>`).
    pub tail_end: Option<String>,
}

impl Default for ShapeInsertSpec {
    fn default() -> Self {
        Self {
            preset: ShapePresetKind::Rect,
            width_emu: DEFAULT_SHAPE_WIDTH_EMU,
            height_emu: DEFAULT_SHAPE_HEIGHT_EMU,
            name: "Shape".to_owned(),
            alt_text: None,
            fill_hex: Some("4472C4".to_owned()),
            stroke_hex: Some("2F528F".to_owned()),
            stroke_width_emu: 12_700,
            stroke_dash: ShapeStrokeDash::Solid,
            is_textbox: false,
            body_text: None,
            vertical_anchor: ShapeVerticalAnchor::Top,
            text_insets: None,
            head_end: None,
            tail_end: None,
        }
    }
}

/// Partial update payload for [`TreeDocOp::UpdateShapeStyle`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct ShapeUpdateSpec {
    /// Replacement preset geometry (`None` keeps existing).
    pub preset: Option<ShapePresetKind>,
    /// `None` keeps existing; `Some(None)` sets `<a:noFill/>`; `Some(Some(hex))` sets solid fill.
    pub fill_hex: Option<Option<String>>,
    /// `None` keeps existing; `Some(None)` sets `<a:ln><a:noFill/></a:ln>`; `Some(Some(hex))` sets stroke color.
    pub stroke_hex: Option<Option<String>>,
    /// Replacement stroke width in EMUs (`None` keeps existing).
    pub stroke_width_emu: Option<i64>,
    /// Replacement stroke preset dash pattern (`None` keeps existing).
    pub stroke_dash: Option<ShapeStrokeDash>,
    /// Replacement vertical anchor alignment (`None` keeps existing).
    pub vertical_anchor: Option<ShapeVerticalAnchor>,
    /// Replacement text insets (`None` keeps existing).
    pub text_insets: Option<ShapeTextInsets>,
    /// Replacement body text across `<w:txbxContent>` (`None` keeps existing).
    pub body_text: Option<String>,
}

/// Read-only inspection summary of a `<wps:wsp>` shape or text box returned by [`read_shape_summary`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ShapeSummary {
    /// Target `<w:drawing>` [`NodeId`].
    pub drawing_id: NodeId,
    /// Drawing `wp:docPr/@id` if present.
    pub doc_pr_id: Option<u32>,
    /// Drawing `wp:docPr/@name`.
    pub name: String,
    /// Optional `wp:docPr/@descr`.
    pub alt_text: Option<String>,
    /// Parsed [`ShapePresetKind`] if recognized.
    pub preset: Option<ShapePresetKind>,
    /// Raw `a:prstGeom/@prst` token if present.
    pub raw_preset: Option<String>,
    /// Drawing width in EMUs.
    pub width_emu: i64,
    /// Drawing height in EMUs.
    pub height_emu: i64,
    /// Solid fill 6-hex RGB string (`None` when `noFill` or absent).
    pub fill_hex: Option<String>,
    /// Solid stroke 6-hex RGB string (`None` when `noFill` or absent).
    pub stroke_hex: Option<String>,
    /// Stroke width in EMUs if authored on `<a:ln/@w>`.
    pub stroke_width_emu: Option<i64>,
    /// Parsed stroke dash pattern.
    pub stroke_dash: ShapeStrokeDash,
    /// Vertical anchor alignment inside `<wps:bodyPr>`.
    pub vertical_anchor: ShapeVerticalAnchor,
    /// Text insets resolved from `<wps:bodyPr>`.
    pub text_insets: ShapeTextInsets,
    /// `true` when `<wps:txbx>` or `<wps:linkedTxbx>` is present.
    pub is_textbox: bool,
    /// Projected body text inside `<w:txbxContent>` joined by `\n`.
    pub body_text: String,
    /// Linked chain identifier (`wps:txbx/@id` when followers exist, or `wps:linkedTxbx/@id`).
    pub linked_txbx_id: Option<u32>,
    /// Sequence index inside the linked chain (`Some(0)` for chain head, `Some(seq)` for follower).
    pub linked_txbx_seq: Option<u32>,
    /// `true` for `<wp:anchor>`, `false` for `<wp:inline>`.
    pub is_anchored: bool,
}

mod graphic_subtree;
pub(crate) use self::graphic_subtree::{
    a_elem, allocate_media_part_id, allocate_unique_doc_pr_id, build_anchor_container,
    build_doc_pr, build_graphic_subtree, map_store_err, push_unique_part, relative_media_target,
    remove_unprefixed_attr, unprefixed_attr, upsert_unprefixed_attr, validate_emu_dimensions,
    validate_image_payload, validate_position_spec, validate_wrap_spec, wp_elem,
};
use self::graphic_subtree::{
    build_position_h, build_position_v, build_wrap_element, default_position_spec,
    resolve_allowlisted_image_mime,
};

mod drawing_operations;
use self::drawing_operations::{
    apply_delete_drawing, apply_insert_drawing, apply_replace_drawing_resource,
    apply_resize_drawing, collect_blip_rel_ids, is_dml_named, is_sp_pr_elem,
    rewrite_blips_with_embed, update_picture_xfrm_ext,
};
pub(crate) use self::drawing_operations::{
    collect_drawing_rel_ids, ensure_drawing_ns_bindings, gc_removed_drawing_rel,
    require_editable_drawing,
};

mod rebuild_anchor_preserving;
pub use self::rebuild_anchor_preserving::read_drawing_decorative;
use self::rebuild_anchor_preserving::{
    apply_crop_drawing, apply_position_drawing, apply_pr_metadata_attrs, apply_set_drawing_wrap,
    update_blip_fill_crop, update_cnv_pr_metadata, update_doc_pr_hyperlink,
    update_ext_lst_decorative,
};

mod drawing_metadata;
pub use self::drawing_metadata::read_drawing_effects;
use self::drawing_metadata::{
    apply_set_drawing_behind_doc, apply_set_drawing_effects, apply_set_drawing_metadata,
    apply_set_drawing_opacity, apply_transform_drawing,
};

mod shape;
use self::shape::{
    apply_compress_drawing_images, apply_insert_shape, build_shape_fill_node,
    build_txbx_content_elem, build_txbx_content_paragraphs, ensure_shape_ns_bindings,
    normalize_rgb_hex, validate_insets, validate_stroke_width_emu, wps_elem,
};

mod link_text_boxes;
use self::link_text_boxes::{
    apply_link_text_boxes, apply_update_shape_style, collect_txbx_graph, find_direct_child,
    find_first_wsp, parse_u32_attr, rewrite_wsp_in_drawing,
};

mod drawing_op;
pub use self::drawing_op::read_shape_summary;
use self::drawing_op::{allocate_smartart_part_ids, allocate_unique_diagram_drawing_part_id};
pub(crate) use self::drawing_op::{apply_drawing_op, linked_txbx_affected_drawing_ids};

mod apply_update_smartart_ops;
use self::apply_update_smartart_ops::{
    apply_insert_barcode, apply_insert_smartart, apply_update_barcode, apply_update_smartart,
};

pub(crate) struct PicturePartsArgs<'a> {
    pub(crate) doc_pr_id: u32,
    pub(crate) name: &'a str,
    pub(crate) alt_text: Option<&'a str>,
    pub(crate) width_emu: i64,
    pub(crate) height_emu: i64,
    pub(crate) rel_id: &'a str,
    pub(crate) rels_builder: &'a RelsAttrBuilder,
}

struct DrawingInsertArgs<'a> {
    paragraph_id: NodeId,
    offset: usize,
    width_emu: i64,
    height_emu: i64,
    content_type: &'a str,
    bytes: &'a [u8],
    name: &'a str,
    alt_text: Option<&'a str>,
    anchor: Option<&'a DrawingAnchorSpec>,
}

struct ExtractedDrawingParts {
    extent: Arc<OoxmlElement>,
    effect_extent: Option<Arc<OoxmlElement>>,
    doc_pr: Arc<OoxmlElement>,
    frame_pr: Option<Arc<OoxmlElement>>,
    graphic: Arc<OoxmlElement>,
}

struct DrawingMetadataArgs<'a> {
    drawing_id: NodeId,
    name: Option<&'a str>,
    alt_text: Option<&'a Option<String>>,
    title: Option<&'a Option<String>>,
    hyperlink: Option<&'a Option<String>>,
    decorative: Option<bool>,
}

struct HyperlinkUpdateCtx<'a> {
    pkg: &'a mut OoxmlPackage,
    target_part: &'a PartId,
    rels_builder: &'a RelsAttrBuilder,
    alloc: &'a mut NodeIdAllocator,
    touched_parts: &'a mut Vec<PartId>,
    old_rid_to_gc: &'a mut Option<String>,
    impact: &'a mut ImpactClass,
}

struct DrawingTransformArgs {
    drawing_id: NodeId,
    rotation_60k: Option<i32>,
    flip_h: Option<bool>,
    flip_v: Option<bool>,
}

struct ValidatedCompressTarget<'a> {
    part_id: PartId,
    drawing_id: NodeId,
    canonical_mime: &'static str,
    ext: &'static str,
    bytes: &'a [u8],
    reset_crop: bool,
    old_rid: String,
    old_media_id: PartId,
}

struct ShapeInsertArgs<'a> {
    paragraph_id: NodeId,
    offset: usize,
    spec: &'a ShapeInsertSpec,
    anchor: Option<&'a DrawingAnchorSpec>,
}

struct ShapeStylePatch<'a> {
    preset: Option<ShapePresetKind>,
    fill_hex: Option<&'a Option<String>>,
    stroke_hex: Option<&'a Option<String>>,
    stroke_width_emu: Option<i64>,
    stroke_dash: Option<ShapeStrokeDash>,
}

struct ValidatedShapeColors {
    fill_hex: Option<Option<String>>,
    stroke_hex: Option<Option<String>>,
}

#[derive(Default)]
struct TxbxChainGraph {
    heads: BTreeMap<u32, NodeId>,
    followers: BTreeMap<u32, Vec<(u32, NodeId)>>,
    used_ids: BTreeSet<u32>,
}

struct SmartArtInsertArgs<'a> {
    paragraph_id: NodeId,
    offset: usize,
    spec: &'a SmartArtSpec,
    anchor: Option<&'a DrawingAnchorSpec>,
}

struct SmartArtPartIds {
    index: u32,
    data: PartId,
    layout: PartId,
    colors: PartId,
    quick_style: PartId,
    drawing: PartId,
}

struct BarcodeInsertArgs<'a> {
    paragraph_id: NodeId,
    offset: usize,
    spec: &'a BarcodeSpec,
    anchor: Option<&'a DrawingAnchorSpec>,
}

#[cfg(test)]
mod tests;
