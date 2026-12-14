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

pub(crate) fn map_store_err(err: StoreError) -> StoreRejection {
    match err {
        StoreError::PackageInvariant { code, .. } => StoreRejection::PackageInvariant(code),
        StoreError::TreeInvariant { code, .. } => StoreRejection::TreeInvariant(code),
        other => StoreRejection::InvalidOperation(other.to_string()),
    }
}

pub(crate) fn push_unique_part(touched: &mut Vec<PartId>, part_id: PartId) {
    if !touched.contains(&part_id) {
        touched.push(part_id);
    }
}

pub(crate) fn unprefixed_attr(local: &str, val: impl Into<Box<str>>) -> OoxmlAttribute {
    OoxmlAttribute::new(XmlNamespace::None, local, None, val)
}

pub(crate) fn upsert_unprefixed_attr(
    attrs: &[OoxmlAttribute],
    local: &str,
    val: String,
) -> Vec<OoxmlAttribute> {
    let mut out = Vec::with_capacity(attrs.len() + 1);
    let mut replaced = false;
    for a in attrs {
        if a.namespace == XmlNamespace::None && a.local_name.as_ref() == local {
            out.push(unprefixed_attr(local, val.clone()));
            replaced = true;
        } else {
            out.push(a.clone());
        }
    }
    if !replaced {
        out.push(unprefixed_attr(local, val));
    }
    out
}

pub(crate) fn remove_unprefixed_attr(attrs: &[OoxmlAttribute], local: &str) -> Vec<OoxmlAttribute> {
    attrs
        .iter()
        .filter(|a| !(a.namespace == XmlNamespace::None && a.local_name.as_ref() == local))
        .cloned()
        .collect()
}

pub(crate) fn wp_elem(
    alloc: &mut NodeIdAllocator,
    kind: NodeKind,
    local: &str,
    attrs: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind,
        prefix_tag: PrefixTag::Wp,
        namespace: XmlNamespace::Wp,
        local_name: Arc::from(local),
        meta: None,
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(crate) fn a_elem(
    alloc: &mut NodeIdAllocator,
    kind: NodeKind,
    local: &str,
    attrs: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind,
        prefix_tag: PrefixTag::A,
        namespace: XmlNamespace::DrawingMl,
        local_name: Arc::from(local),
        meta: None,
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

fn pic_elem(
    alloc: &mut NodeIdAllocator,
    kind: NodeKind,
    local: &str,
    attrs: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind,
        prefix_tag: PrefixTag::Pic,
        namespace: XmlNamespace::Pic,
        local_name: Arc::from(local),
        meta: None,
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(crate) fn validate_emu_dimensions(
    width_emu: i64,
    height_emu: i64,
) -> Result<(), StoreRejection> {
    if !(1..=ST_POSITIVE_COORDINATE_MAX).contains(&width_emu)
        || !(1..=ST_POSITIVE_COORDINATE_MAX).contains(&height_emu)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "drawing width/height ({width_emu}, {height_emu}) must be in 1..={ST_POSITIVE_COORDINATE_MAX}"
        )));
    }
    Ok(())
}

fn resolve_allowlisted_image_mime(
    raw_ct: &str,
) -> Result<(&'static str, &'static str), StoreRejection> {
    let normalized = raw_ct.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "image/png" => Ok(("image/png", "png")),
        "image/jpeg" | "image/jpg" => Ok(("image/jpeg", "jpeg")),
        "image/gif" => Ok(("image/gif", "gif")),
        "image/bmp" => Ok(("image/bmp", "bmp")),
        "image/tiff" => Ok(("image/tiff", "tiff")),
        "image/webp" => Ok(("image/webp", "webp")),
        "image/jxl" => Ok(("image/jxl", "jxl")),
        "image/svg+xml" => Ok(("image/svg+xml", "svg")),
        _ => Err(StoreRejection::InvalidArgs(format!(
            "unsupported or disallowed image MIME type `{raw_ct}`"
        ))),
    }
}

pub(crate) fn validate_image_payload(
    pkg: &OoxmlPackage,
    content_type: &str,
    bytes: &[u8],
) -> Result<(&'static str, &'static str), StoreRejection> {
    let (canonical_mime, ext) = resolve_allowlisted_image_mime(content_type)?;
    if bytes.is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "image payload cannot be empty".to_owned(),
        ));
    }
    if bytes.len() > ResourceLimits::DEFAULT.max_part_bytes {
        return Err(StoreRejection::InvalidArgs(format!(
            "image payload ({} bytes) exceeds max_part_bytes",
            bytes.len()
        )));
    }
    let current_raw: usize = pkg.raw_parts().values().map(Vec::len).sum();
    if current_raw.saturating_add(bytes.len()) > ResourceLimits::DEFAULT.max_memory_bytes {
        return Err(StoreRejection::InvalidArgs(
            "adding image exceeds max_memory_bytes limit".to_owned(),
        ));
    }
    Ok((canonical_mime, ext))
}

fn existing_image_number(part_id: &PartId) -> Option<u32> {
    let lower = part_id.as_str().to_ascii_lowercase();
    let rest = lower.strip_prefix("word/media/image")?;
    let digits = rest.split('.').next()?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok()
}

pub(crate) fn allocate_media_part_id(
    pkg: &OoxmlPackage,
    ext: &str,
) -> Result<PartId, StoreRejection> {
    let max_num = pkg
        .raw_parts()
        .keys()
        .chain(pkg.parts().keys())
        .filter_map(existing_image_number)
        .max()
        .unwrap_or(0);
    for idx in max_num.saturating_add(1)..100_000 {
        let candidate = format!("word/media/image{idx}.{ext}");
        if !part_exists_case_insensitive(pkg, &candidate) {
            return PartId::new(candidate)
                .map_err(|e| StoreRejection::InvalidOperation(e.to_string()));
        }
    }
    for idx in 1u32..100_000 {
        let candidate = format!("word/media/image{idx}.{ext}");
        if !part_exists_case_insensitive(pkg, &candidate) {
            return PartId::new(candidate)
                .map_err(|e| StoreRejection::InvalidOperation(e.to_string()));
        }
    }
    Err(StoreRejection::InvalidOperation(
        "exhausted media part identifiers".to_owned(),
    ))
}

pub(crate) fn relative_media_target(source_part: &PartId, media_part: &PartId) -> String {
    let src_segments: Vec<&str> = source_part.as_str().split('/').collect();
    let dst_segments: Vec<&str> = media_part.as_str().split('/').collect();
    let src_dir = &src_segments[..src_segments.len().saturating_sub(1)];
    let common = src_dir
        .iter()
        .zip(dst_segments.iter())
        .take_while(|(a, b)| a.eq_ignore_ascii_case(b))
        .count();
    let mut parts = Vec::new();
    parts.extend(std::iter::repeat_n("..", src_dir.len() - common));
    parts.extend(dst_segments[common..].iter().copied());
    parts.join("/")
}

pub(crate) fn allocate_unique_doc_pr_id(part: &OoxmlPart) -> u32 {
    let mut used = std::collections::HashSet::new();
    let mut max_id = 0u32;

    fn scan(elem: &OoxmlElement, used: &mut std::collections::HashSet<u32>, max_id: &mut u32) {
        if elem.kind == NodeKind::DrawingDocPr
            && let Some(raw) = elem.attr(&XmlNamespace::None, "id")
            && let Some(parsed) = parse_i64_bytes(raw.as_bytes())
            && let Ok(uid) = u32::try_from(parsed)
        {
            used.insert(uid);
            if uid > *max_id {
                *max_id = uid;
            }
        }
        for c in &elem.children {
            if let Some(ce) = c.as_element() {
                scan(ce, used, max_id);
            }
        }
    }

    scan(&part.root, &mut used, &mut max_id);
    let mut cand = max_id.saturating_add(1).max(1);
    while used.contains(&cand) {
        cand = cand.saturating_add(1);
    }
    cand
}

fn default_position_spec() -> DrawingPositionSpec {
    DrawingPositionSpec {
        relative_from_h: HorizontalRelativeFrom::Column,
        horizontal: HorizontalPlacement::OffsetEmu(0),
        relative_from_v: VerticalRelativeFrom::Paragraph,
        vertical: VerticalPlacement::OffsetEmu(0),
    }
}

pub(crate) fn validate_position_spec(spec: DrawingPositionSpec) -> Result<(), StoreRejection> {
    if let HorizontalPlacement::OffsetEmu(x) = spec.horizontal
        && !(ST_POSITION_OFFSET_MIN..=ST_POSITION_OFFSET_MAX).contains(&x)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "horizontal posOffset {x} outside {ST_POSITION_OFFSET_MIN}..={ST_POSITION_OFFSET_MAX}"
        )));
    }
    if let VerticalPlacement::OffsetEmu(y) = spec.vertical
        && !(ST_POSITION_OFFSET_MIN..=ST_POSITION_OFFSET_MAX).contains(&y)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "vertical posOffset {y} outside {ST_POSITION_OFFSET_MIN}..={ST_POSITION_OFFSET_MAX}"
        )));
    }
    Ok(())
}

pub(crate) fn validate_wrap_spec(
    wrap: &DrawingWrap,
    allow_inline: bool,
) -> Result<(), StoreRejection> {
    match wrap {
        DrawingWrap::Inline => {
            if !allow_inline {
                return Err(StoreRejection::InvalidArgs(
                    "DrawingWrap::Inline is not valid on DrawingAnchorSpec".to_owned(),
                ));
            }
            Ok(())
        }
        DrawingWrap::None | DrawingWrap::Square { .. } | DrawingWrap::TopAndBottom => Ok(()),
        DrawingWrap::Tight {
            polygon: Some(pts), ..
        }
        | DrawingWrap::Through {
            polygon: Some(pts), ..
        } => {
            if !(3..=DRAWING_WRAP_POLYGON_MAX_POINTS).contains(&pts.len()) {
                return Err(StoreRejection::InvalidArgs(format!(
                    "wrapPolygon point count {} must be in 3..={DRAWING_WRAP_POLYGON_MAX_POINTS}",
                    pts.len()
                )));
            }
            for &(x, y) in pts {
                if !(ST_COORDINATE_MIN..=ST_COORDINATE_MAX).contains(&x)
                    || !(ST_COORDINATE_MIN..=ST_COORDINATE_MAX).contains(&y)
                {
                    return Err(StoreRejection::InvalidArgs(format!(
                        "wrapPolygon coordinate ({x}, {y}) out of ST_Coordinate bounds"
                    )));
                }
            }
            Ok(())
        }
        DrawingWrap::Tight { polygon: None, .. } | DrawingWrap::Through { polygon: None, .. } => {
            Ok(())
        }
    }
}

fn wp_text_leaf_elem(
    alloc: &mut NodeIdAllocator,
    kind: NodeKind,
    local: &str,
    value: Box<str>,
) -> Arc<OoxmlElement> {
    let txt = Arc::new(OoxmlText {
        id: alloc.alloc(),
        value,
    });
    wp_elem(alloc, kind, local, Vec::new(), vec![OoxmlNode::Text(txt)])
}

fn build_position_h(spec: DrawingPositionSpec, alloc: &mut NodeIdAllocator) -> Arc<OoxmlElement> {
    let child = match spec.horizontal {
        HorizontalPlacement::Align(a) => wp_text_leaf_elem(
            alloc,
            NodeKind::DrawingPositionAlign,
            "align",
            a.as_wml_str().into(),
        ),
        HorizontalPlacement::OffsetEmu(off) => wp_text_leaf_elem(
            alloc,
            NodeKind::DrawingPositionOffset,
            "posOffset",
            off.to_string().into(),
        ),
    };
    wp_elem(
        alloc,
        NodeKind::DrawingPositionH,
        "positionH",
        vec![unprefixed_attr(
            "relativeFrom",
            spec.relative_from_h.as_wml_str(),
        )],
        vec![OoxmlNode::Element(child)],
    )
}

fn build_position_v(spec: DrawingPositionSpec, alloc: &mut NodeIdAllocator) -> Arc<OoxmlElement> {
    let child = match spec.vertical {
        VerticalPlacement::Align(a) => wp_text_leaf_elem(
            alloc,
            NodeKind::DrawingPositionAlign,
            "align",
            a.as_wml_str().into(),
        ),
        VerticalPlacement::OffsetEmu(off) => wp_text_leaf_elem(
            alloc,
            NodeKind::DrawingPositionOffset,
            "posOffset",
            off.to_string().into(),
        ),
    };
    wp_elem(
        alloc,
        NodeKind::DrawingPositionV,
        "positionV",
        vec![unprefixed_attr(
            "relativeFrom",
            spec.relative_from_v.as_wml_str(),
        )],
        vec![OoxmlNode::Element(child)],
    )
}

fn build_wrap_polygon(
    polygon: Option<&[(i64, i64)]>,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    const DEFAULT_POLY: [(i64, i64); 5] =
        [(0, 0), (0, 21_600), (21_600, 21_600), (21_600, 0), (0, 0)];
    let pts = polygon.unwrap_or(&DEFAULT_POLY);
    let mut children = Vec::with_capacity(pts.len());
    for (idx, &(x, y)) in pts.iter().enumerate() {
        let (kind, local) = if idx == 0 {
            (NodeKind::DrawingWrapPolygonStart, "start")
        } else {
            (NodeKind::DrawingWrapPolygonLineTo, "lineTo")
        };
        children.push(OoxmlNode::Element(wp_elem(
            alloc,
            kind,
            local,
            vec![
                unprefixed_attr("x", x.to_string()),
                unprefixed_attr("y", y.to_string()),
            ],
            Vec::new(),
        )));
    }
    wp_elem(
        alloc,
        NodeKind::DrawingWrapPolygon,
        "wrapPolygon",
        vec![unprefixed_attr("edited", "0")],
        children,
    )
}

fn build_wrap_element(
    wrap: &DrawingWrap,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    match wrap {
        DrawingWrap::Inline => None,
        DrawingWrap::None => Some(wp_elem(
            alloc,
            NodeKind::DrawingWrapNone,
            "wrapNone",
            Vec::new(),
            Vec::new(),
        )),
        DrawingWrap::Square { wrap_text } => Some(wp_elem(
            alloc,
            NodeKind::DrawingWrapSquare,
            "wrapSquare",
            vec![unprefixed_attr("wrapText", wrap_text.as_wml_str())],
            Vec::new(),
        )),
        DrawingWrap::Tight { wrap_text, polygon } => {
            let poly = build_wrap_polygon(polygon.as_deref(), alloc);
            Some(wp_elem(
                alloc,
                NodeKind::DrawingWrapTight,
                "wrapTight",
                vec![unprefixed_attr("wrapText", wrap_text.as_wml_str())],
                vec![OoxmlNode::Element(poly)],
            ))
        }
        DrawingWrap::Through { wrap_text, polygon } => {
            let poly = build_wrap_polygon(polygon.as_deref(), alloc);
            Some(wp_elem(
                alloc,
                NodeKind::DrawingWrapThrough,
                "wrapThrough",
                vec![unprefixed_attr("wrapText", wrap_text.as_wml_str())],
                vec![OoxmlNode::Element(poly)],
            ))
        }
        DrawingWrap::TopAndBottom => Some(wp_elem(
            alloc,
            NodeKind::DrawingWrapTopBottom,
            "wrapTopAndBottom",
            Vec::new(),
            Vec::new(),
        )),
    }
}

pub(crate) struct PicturePartsArgs<'a> {
    pub(crate) doc_pr_id: u32,
    pub(crate) name: &'a str,
    pub(crate) alt_text: Option<&'a str>,
    pub(crate) width_emu: i64,
    pub(crate) height_emu: i64,
    pub(crate) rel_id: &'a str,
    pub(crate) rels_builder: &'a RelsAttrBuilder,
}

pub(crate) fn build_graphic_subtree(
    args: &PicturePartsArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut cnv_attrs = vec![
        unprefixed_attr("id", args.doc_pr_id.to_string()),
        unprefixed_attr("name", args.name),
    ];
    if let Some(alt) = args.alt_text {
        cnv_attrs.push(unprefixed_attr("descr", alt));
    }
    let cnv_pr = pic_elem(alloc, NodeKind::Generic, "cNvPr", cnv_attrs, Vec::new());
    let cnv_pic_pr = pic_elem(alloc, NodeKind::Generic, "cNvPicPr", Vec::new(), Vec::new());
    let nv_pic_pr = pic_elem(
        alloc,
        NodeKind::PictureNvPicPr,
        "nvPicPr",
        Vec::new(),
        vec![OoxmlNode::Element(cnv_pr), OoxmlNode::Element(cnv_pic_pr)],
    );

    let blip = a_elem(
        alloc,
        NodeKind::PictureBlip,
        "blip",
        vec![args.rels_builder.attr("embed", args.rel_id)],
        Vec::new(),
    );
    let fill_rect = a_elem(alloc, NodeKind::Generic, "fillRect", Vec::new(), Vec::new());
    let stretch = a_elem(
        alloc,
        NodeKind::PictureStretch,
        "stretch",
        Vec::new(),
        vec![OoxmlNode::Element(fill_rect)],
    );
    let blip_fill = pic_elem(
        alloc,
        NodeKind::PictureBlipFill,
        "blipFill",
        Vec::new(),
        vec![OoxmlNode::Element(blip), OoxmlNode::Element(stretch)],
    );

    let off = a_elem(
        alloc,
        NodeKind::PictureTransformOffset,
        "off",
        vec![unprefixed_attr("x", "0"), unprefixed_attr("y", "0")],
        Vec::new(),
    );
    let ext = a_elem(
        alloc,
        NodeKind::PictureTransformExtent,
        "ext",
        vec![
            unprefixed_attr("cx", args.width_emu.to_string()),
            unprefixed_attr("cy", args.height_emu.to_string()),
        ],
        Vec::new(),
    );
    let xfrm = a_elem(
        alloc,
        NodeKind::PictureTransform,
        "xfrm",
        Vec::new(),
        vec![OoxmlNode::Element(off), OoxmlNode::Element(ext)],
    );
    let av_lst = a_elem(alloc, NodeKind::Generic, "avLst", Vec::new(), Vec::new());
    let prst_geom = a_elem(
        alloc,
        NodeKind::PicturePresetGeometry,
        "prstGeom",
        vec![unprefixed_attr("prst", "rect")],
        vec![OoxmlNode::Element(av_lst)],
    );
    let sp_pr = pic_elem(
        alloc,
        NodeKind::PictureShapeProperties,
        "spPr",
        Vec::new(),
        vec![OoxmlNode::Element(xfrm), OoxmlNode::Element(prst_geom)],
    );

    let pic = pic_elem(
        alloc,
        NodeKind::Picture,
        "pic",
        Vec::new(),
        vec![
            OoxmlNode::Element(nv_pic_pr),
            OoxmlNode::Element(blip_fill),
            OoxmlNode::Element(sp_pr),
        ],
    );
    let graphic_data = a_elem(
        alloc,
        NodeKind::DrawingGraphicData,
        "graphicData",
        vec![unprefixed_attr("uri", PIC_NS)],
        vec![OoxmlNode::Element(pic)],
    );
    a_elem(
        alloc,
        NodeKind::DrawingGraphic,
        "graphic",
        Vec::new(),
        vec![OoxmlNode::Element(graphic_data)],
    )
}

pub(crate) fn build_doc_pr(
    doc_pr_id: u32,
    name: &str,
    alt_text: Option<&str>,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut attrs = vec![
        unprefixed_attr("id", doc_pr_id.to_string()),
        unprefixed_attr("name", name),
    ];
    if let Some(alt) = alt_text {
        attrs.push(unprefixed_attr("descr", alt));
    }
    wp_elem(alloc, NodeKind::DrawingDocPr, "docPr", attrs, Vec::new())
}

pub(crate) fn build_anchor_container(
    spec: &DrawingAnchorSpec,
    extent: Arc<OoxmlElement>,
    effect_extent: Option<Arc<OoxmlElement>>,
    doc_pr: Arc<OoxmlElement>,
    frame_pr: Option<Arc<OoxmlElement>>,
    graphic: Arc<OoxmlElement>,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let simple_pos = wp_elem(
        alloc,
        NodeKind::DrawingSimplePos,
        "simplePos",
        vec![unprefixed_attr("x", "0"), unprefixed_attr("y", "0")],
        Vec::new(),
    );
    let pos_h = build_position_h(spec.position, alloc);
    let pos_v = build_position_v(spec.position, alloc);
    let wrap_elem = build_wrap_element(&spec.wrap, alloc).unwrap_or_else(|| {
        wp_elem(
            alloc,
            NodeKind::DrawingWrapNone,
            "wrapNone",
            Vec::new(),
            Vec::new(),
        )
    });

    let mut children = vec![
        OoxmlNode::Element(simple_pos),
        OoxmlNode::Element(pos_h),
        OoxmlNode::Element(pos_v),
        OoxmlNode::Element(extent),
    ];
    if let Some(ee) = effect_extent {
        children.push(OoxmlNode::Element(ee));
    }
    children.push(OoxmlNode::Element(wrap_elem));
    children.push(OoxmlNode::Element(doc_pr));
    if let Some(fp) = frame_pr {
        children.push(OoxmlNode::Element(fp));
    }
    children.push(OoxmlNode::Element(graphic));

    let attrs = vec![
        unprefixed_attr("distT", "0"),
        unprefixed_attr("distB", "0"),
        unprefixed_attr("distL", "0"),
        unprefixed_attr("distR", "0"),
        unprefixed_attr("simplePos", "0"),
        unprefixed_attr("relativeHeight", "251658240"),
        unprefixed_attr("behindDoc", if spec.behind_doc { "1" } else { "0" }),
        unprefixed_attr("locked", "0"),
        unprefixed_attr("layoutInCell", "1"),
        unprefixed_attr("allowOverlap", if spec.allow_overlap { "1" } else { "0" }),
    ];
    wp_elem(alloc, NodeKind::AnchoredDrawing, "anchor", attrs, children)
}

pub(crate) fn ensure_drawing_ns_bindings(
    part: &OoxmlPart,
    drawing: Arc<OoxmlElement>,
    rels_builder: &RelsAttrBuilder,
) -> Arc<OoxmlElement> {
    let with_dml = ensure_ns_bindings_if_absent(
        part,
        drawing,
        &[
            ("wp", XmlNamespace::Wp),
            ("a", XmlNamespace::DrawingMl),
            ("pic", XmlNamespace::Pic),
        ],
    );
    rels_builder.with_rels_binding_if_needed(with_dml)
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

fn apply_insert_drawing(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &DrawingInsertArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_emu_dimensions(args.width_emu, args.height_emu)?;
    validate_non_empty_xml("drawing name", args.name)?;
    if let Some(alt) = args.alt_text
        && !is_valid_xml_text(alt)
    {
        return Err(StoreRejection::InvalidArgs(
            "drawing alt_text contains invalid XML 1.0 characters".to_owned(),
        ));
    }
    if let Some(anc) = args.anchor {
        validate_position_spec(anc.position)?;
        validate_wrap_spec(&anc.wrap, false)?;
    }

    let (canonical_mime, ext) = validate_image_payload(pkg, args.content_type, args.bytes)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(
        &part,
        index,
        args.paragraph_id,
        args.offset,
        args.offset,
        true,
    )?
    .clone();

    let media_id = allocate_media_part_id(pkg, ext)?;
    let rel_target = relative_media_target(target_part, &media_id);
    ensure_raw_part(pkg, media_id.clone(), canonical_mime, args.bytes.to_vec())
        .map_err(map_store_err)?;
    let rel_id = add_relationship(
        pkg,
        Some(target_part),
        REL_TYPE_IMAGE,
        &rel_target,
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;

    let builder = WmlBuilder::for_part(&part);
    let rels_builder = RelsAttrBuilder::for_part(&part);
    let doc_pr_id = allocate_unique_doc_pr_id(&part);

    let extent = wp_elem(
        alloc,
        NodeKind::DrawingExtent,
        "extent",
        vec![
            unprefixed_attr("cx", args.width_emu.to_string()),
            unprefixed_attr("cy", args.height_emu.to_string()),
        ],
        Vec::new(),
    );
    let doc_pr = build_doc_pr(doc_pr_id, args.name, args.alt_text, alloc);
    let graphic = build_graphic_subtree(
        &PicturePartsArgs {
            doc_pr_id,
            name: args.name,
            alt_text: args.alt_text,
            width_emu: args.width_emu,
            height_emu: args.height_emu,
            rel_id: &rel_id,
            rels_builder: &rels_builder,
        },
        alloc,
    );

    let container = match args.anchor {
        Some(spec) => build_anchor_container(spec, extent, None, doc_pr, None, graphic, alloc),
        None => wp_elem(
            alloc,
            NodeKind::InlineDrawing,
            "inline",
            vec![
                unprefixed_attr("distT", "0"),
                unprefixed_attr("distB", "0"),
                unprefixed_attr("distL", "0"),
                unprefixed_attr("distR", "0"),
            ],
            vec![
                OoxmlNode::Element(extent),
                OoxmlNode::Element(doc_pr),
                OoxmlNode::Element(graphic),
            ],
        ),
    };

    let drawing_id = alloc.alloc();
    let drawing = ensure_drawing_ns_bindings(
        &part,
        builder.elem(
            drawing_id,
            NodeKind::Drawing,
            "drawing",
            Vec::new(),
            vec![OoxmlNode::Element(container)],
        ),
        &rels_builder,
    );
    let run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(drawing)],
    );

    let updated_para = insert_inline_nodes_at_offset(
        &para,
        args.offset,
        vec![OoxmlNode::Element(run)],
        InlineInsertOptions {
            allow_inside_hyperlink: true,
            allow_inside_sdt: true,
        },
        &builder,
        alloc,
    )?;
    let updated_part = replace_element_in_part(&part, index, args.paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone(), media_id];
    if let Ok(rels_part) = rels_part_for(Some(target_part)) {
        push_unique_part(&mut touched_parts, rels_part);
    }

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![args.paragraph_id],
        created_nodes: vec![drawing_id],
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(crate) fn require_editable_drawing(
    part: &OoxmlPart,
    index: &PartIndex,
    drawing_id: NodeId,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let elem = find_element_indexed(part, index, drawing_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if elem.kind != NodeKind::Drawing {
        return Err(StoreRejection::InvalidOperation(
            "target node must be a <w:drawing>".to_owned(),
        ));
    }
    if has_revision_ancestor(part, index, drawing_id) || subtree_has_revision_markup(&elem) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(part, index, drawing_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }
    Ok(elem)
}

fn is_gc_owned_drawing_rel_type(rel_type: &str) -> bool {
    matches!(
        rel_type,
        REL_TYPE_IMAGE
            | REL_TYPE_AUDIO
            | REL_TYPE_VIDEO
            | REL_TYPE_MEDIA
            | REL_TYPE_OLE_OBJECT
            | REL_TYPE_PACKAGE
            | REL_TYPE_DIAGRAM_DATA
            | REL_TYPE_DIAGRAM_LAYOUT
            | REL_TYPE_DIAGRAM_COLORS
            | REL_TYPE_DIAGRAM_QUICK_STYLE
            | REL_TYPE_DIAGRAM_DRAWING
    )
}

pub(crate) fn gc_removed_drawing_rel(
    pkg: &mut OoxmlPackage,
    updated_part: &OoxmlPart,
    target_part: &PartId,
    old_rid: &str,
    touched_parts: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    if part_references_rel_id(&updated_part.root, old_rid) {
        return Ok(());
    }
    let Some(rel) = pkg
        .relationships()
        .find_by_id(Some(target_part), old_rid)
        .cloned()
    else {
        return Ok(());
    };
    if remove_relationship(pkg, Some(target_part), old_rid)
        .map_err(map_store_err)?
        .is_some()
        && let Ok(rels_part) = rels_part_for(Some(target_part))
    {
        push_unique_part(touched_parts, rels_part);
    }
    if rel.target_mode == TargetMode::Internal
        && is_gc_owned_drawing_rel_type(&rel.rel_type)
        && let Some(target_id) = rel.resolved_target
        && !is_part_targeted_by_any_rel(pkg, &target_id)
    {
        let mut child_diagram_targets = Vec::new();
        if rel.rel_type == REL_TYPE_DIAGRAM_DATA {
            for child_rel in pkg.relationships().for_owner(Some(&target_id)) {
                if child_rel.target_mode == TargetMode::Internal
                    && let Some(child_target) = &child_rel.resolved_target
                    && child_target.as_str().starts_with("word/diagrams/")
                {
                    child_diagram_targets.push(child_target.clone());
                }
            }
        }
        if remove_part(pkg, &target_id).map_err(map_store_err)? {
            push_unique_part(touched_parts, target_id);
        }
        for child_target in child_diagram_targets {
            if !is_part_targeted_by_any_rel(pkg, &child_target)
                && remove_part(pkg, &child_target).map_err(map_store_err)?
            {
                push_unique_part(touched_parts, child_target);
            }
        }
    }
    Ok(())
}

pub(crate) fn collect_drawing_rel_ids(elem: &OoxmlElement, out: &mut Vec<String>) {
    for attr in &elem.attributes {
        if attr.namespace == XmlNamespace::Rels && !out.iter().any(|r| r == attr.value.as_ref()) {
            out.push(attr.value.as_ref().to_owned());
        }
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_drawing_rel_ids(ce, out);
        }
    }
}

fn collect_blip_rel_ids(elem: &OoxmlElement, out: &mut Vec<String>) {
    if elem.kind == NodeKind::PictureBlip {
        for attr_name in ["embed", "link"] {
            if let Some(rid) = elem.attr(&XmlNamespace::Rels, attr_name)
                && !out.iter().any(|r| r == rid)
            {
                out.push(rid.to_owned());
            }
        }
    }
    for c in &elem.children {
        if let Some(ce) = c.as_element() {
            collect_blip_rel_ids(ce, out);
        }
    }
}

fn rewrite_blips_with_embed(
    elem: &Arc<OoxmlElement>,
    new_rid: &str,
    rels_builder: &RelsAttrBuilder,
) -> Arc<OoxmlElement> {
    if elem.kind == NodeKind::PictureBlip {
        let mut attrs: Vec<OoxmlAttribute> = elem
            .attributes
            .iter()
            .filter(|a| {
                !(a.namespace == XmlNamespace::Rels
                    && matches!(a.local_name.as_ref(), "embed" | "link"))
            })
            .cloned()
            .collect();
        attrs.push(rels_builder.attr("embed", new_rid));
        return rels_builder.with_rels_binding_if_needed(Arc::new(OoxmlElement {
            id: elem.id,
            kind: elem.kind,
            prefix_tag: elem.prefix_tag,
            namespace: elem.namespace.clone(),
            local_name: Arc::clone(&elem.local_name),
            meta: elem.meta.clone(),
            attributes: attrs.into_boxed_slice(),
            children: elem.children.clone(),
        }));
    }
    let mut changed = false;
    let next_children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| {
            if let Some(ce) = c.as_element() {
                let updated = rewrite_blips_with_embed(ce, new_rid, rels_builder);
                if !Arc::ptr_eq(&updated, ce) {
                    changed = true;
                }
                OoxmlNode::Element(updated)
            } else {
                c.clone()
            }
        })
        .collect();
    if changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    }
}

fn apply_replace_drawing_resource(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    drawing_id: NodeId,
    content_type: &str,
    bytes: &[u8],
) -> Result<AppliedOpSummary, StoreRejection> {
    let (canonical_mime, ext) = validate_image_payload(pkg, content_type, bytes)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_drawing(&part, index, drawing_id)?;

    let mut old_rids = Vec::new();
    collect_blip_rel_ids(&drawing, &mut old_rids);
    if old_rids.is_empty() {
        return Err(StoreRejection::InvalidOperation(
            "drawing does not contain a picture blip relationship".to_owned(),
        ));
    }

    let media_id = allocate_media_part_id(pkg, ext)?;
    let rel_target = relative_media_target(target_part, &media_id);
    ensure_raw_part(pkg, media_id.clone(), canonical_mime, bytes.to_vec())
        .map_err(map_store_err)?;
    let new_rid = add_relationship(
        pkg,
        Some(target_part),
        REL_TYPE_IMAGE,
        &rel_target,
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;

    let rels_builder = RelsAttrBuilder::for_part(&part);
    let updated_drawing = ensure_drawing_ns_bindings(
        &part,
        rewrite_blips_with_embed(&drawing, &new_rid, &rels_builder),
        &rels_builder,
    );
    let updated_part = replace_element_in_part(&part, index, drawing_id, updated_drawing)?;

    let mut touched_parts = vec![target_part.clone(), media_id];
    if let Ok(rels_part) = rels_part_for(Some(target_part)) {
        push_unique_part(&mut touched_parts, rels_part);
    }
    for old_rid in &old_rids {
        gc_removed_drawing_rel(pkg, &updated_part, target_part, old_rid, &mut touched_parts)?;
    }

    commit_part_to_package(pkg, index, updated_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![drawing_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn apply_delete_drawing(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    drawing_id: NodeId,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_drawing(&part, index, drawing_id)?;

    let mut rids = Vec::new();
    collect_drawing_rel_ids(&drawing, &mut rids);

    let loc = index
        .location(drawing_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let run_id = loc.parent.ok_or(StoreRejection::NodeNotFound)?;
    let run = find_element_indexed(&part, index, run_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    let mut next_run_children = run.children.to_vec();
    next_run_children.remove(loc.child_index);

    let run_now_empty = is_run_like(&run)
        && !next_run_children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| !is_rpr(e));

    let mut deleted = Vec::new();
    let (updated_part, dirty_node) = if run_now_empty
        && let Some(run_loc) = index.location(run_id)
        && let Some(parent_id) = run_loc.parent
    {
        collect_subtree_ids(&run, &mut deleted);
        let parent = find_element_indexed(&part, index, parent_id)
            .ok_or(StoreRejection::NodeNotFound)?
            .clone();
        let mut p_ch = parent.children.to_vec();
        p_ch.remove(run_loc.child_index);
        (
            replace_element_in_part(&part, index, parent_id, parent.with_children(p_ch))?,
            parent_id,
        )
    } else {
        collect_subtree_ids(&drawing, &mut deleted);
        (
            replace_element_in_part(&part, index, run_id, run.with_children(next_run_children))?,
            run_id,
        )
    };

    let mut touched_parts = vec![target_part.clone()];
    for rid in &rids {
        gc_removed_drawing_rel(pkg, &updated_part, target_part, rid, &mut touched_parts)?;
    }

    commit_part_to_package(pkg, index, updated_part);
    let impact = if touched_parts.len() > 1 {
        ImpactClass::Global
    } else {
        ImpactClass::TextLocal
    };
    Ok(AppliedOpSummary {
        impact,
        dirty_nodes: vec![dirty_node],
        created_nodes: Vec::new(),
        deleted_nodes: deleted,
        touched_parts,
    })
}

fn is_sp_pr_elem(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::PictureShapeProperties
        || (elem.namespace == XmlNamespace::Wps && elem.local_name.as_ref() == "spPr")
}

fn is_dml_named(elem: &OoxmlElement, local: &str) -> bool {
    elem.namespace == XmlNamespace::DrawingMl && elem.local_name.as_ref() == local
}

fn update_picture_xfrm_ext(
    elem: &Arc<OoxmlElement>,
    width_emu: i64,
    height_emu: i64,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    if is_sp_pr_elem(elem) {
        let mut children = elem.children.to_vec();
        let xfrm_idx = children.iter().position(|c| {
            c.as_element()
                .is_some_and(|e| e.kind == NodeKind::PictureTransform || is_dml_named(e, "xfrm"))
        });
        let ext_kind = if elem.kind == NodeKind::PictureShapeProperties {
            NodeKind::PictureTransformExtent
        } else {
            NodeKind::Generic
        };
        let off_kind = if elem.kind == NodeKind::PictureShapeProperties {
            NodeKind::PictureTransformOffset
        } else {
            NodeKind::Generic
        };
        let xfrm_kind = if elem.kind == NodeKind::PictureShapeProperties {
            NodeKind::PictureTransform
        } else {
            NodeKind::Generic
        };
        if let Some(idx) = xfrm_idx
            && let Some(xfrm) = children[idx].as_element()
        {
            let mut x_ch = xfrm.children.to_vec();
            if let Some(ext_pos) = x_ch.iter().position(|c| {
                c.as_element().is_some_and(|e| {
                    e.kind == NodeKind::PictureTransformExtent || is_dml_named(e, "ext")
                })
            }) && let Some(ext) = x_ch[ext_pos].as_element()
            {
                let mut attrs =
                    upsert_unprefixed_attr(&ext.attributes, "cx", width_emu.to_string());
                attrs = upsert_unprefixed_attr(&attrs, "cy", height_emu.to_string());
                x_ch[ext_pos] = OoxmlNode::Element(ext.with_attributes(attrs));
            } else {
                x_ch.push(OoxmlNode::Element(a_elem(
                    alloc,
                    ext_kind,
                    "ext",
                    vec![
                        unprefixed_attr("cx", width_emu.to_string()),
                        unprefixed_attr("cy", height_emu.to_string()),
                    ],
                    Vec::new(),
                )));
            }
            children[idx] = OoxmlNode::Element(xfrm.with_children(x_ch));
        } else {
            let off = a_elem(
                alloc,
                off_kind,
                "off",
                vec![unprefixed_attr("x", "0"), unprefixed_attr("y", "0")],
                Vec::new(),
            );
            let ext = a_elem(
                alloc,
                ext_kind,
                "ext",
                vec![
                    unprefixed_attr("cx", width_emu.to_string()),
                    unprefixed_attr("cy", height_emu.to_string()),
                ],
                Vec::new(),
            );
            children.insert(
                0,
                OoxmlNode::Element(a_elem(
                    alloc,
                    xfrm_kind,
                    "xfrm",
                    Vec::new(),
                    vec![OoxmlNode::Element(off), OoxmlNode::Element(ext)],
                )),
            );
        }
        return elem.with_children(children);
    }

    let mut changed = false;
    let next: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| {
            if let Some(ce) = c.as_element() {
                let updated = update_picture_xfrm_ext(ce, width_emu, height_emu, alloc);
                if !Arc::ptr_eq(&updated, ce) {
                    changed = true;
                }
                OoxmlNode::Element(updated)
            } else {
                c.clone()
            }
        })
        .collect();
    if changed {
        elem.with_children(next)
    } else {
        Arc::clone(elem)
    }
}

fn apply_resize_drawing(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    drawing_id: NodeId,
    width_emu: i64,
    height_emu: i64,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_emu_dimensions(width_emu, height_emu)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_drawing(&part, index, drawing_id)?;

    let mut next_top = Vec::with_capacity(drawing.children.len());
    for child in &drawing.children {
        let Some(anchor) = child.as_element() else {
            next_top.push(child.clone());
            continue;
        };
        if matches!(
            anchor.kind,
            NodeKind::InlineDrawing | NodeKind::AnchoredDrawing
        ) {
            let next_inner: Vec<OoxmlNode> = anchor
                .children
                .iter()
                .map(|c| {
                    let Some(ce) = c.as_element() else {
                        return c.clone();
                    };
                    if ce.kind == NodeKind::DrawingExtent {
                        let mut attrs =
                            upsert_unprefixed_attr(&ce.attributes, "cx", width_emu.to_string());
                        attrs = upsert_unprefixed_attr(&attrs, "cy", height_emu.to_string());
                        OoxmlNode::Element(ce.with_attributes(attrs))
                    } else if ce.kind == NodeKind::DrawingGraphic {
                        OoxmlNode::Element(update_picture_xfrm_ext(
                            ce, width_emu, height_emu, alloc,
                        ))
                    } else {
                        c.clone()
                    }
                })
                .collect();
            next_top.push(OoxmlNode::Element(anchor.with_children(next_inner)));
        } else {
            next_top.push(child.clone());
        }
    }

    let updated_part =
        replace_element_in_part(&part, index, drawing_id, drawing.with_children(next_top))?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![drawing_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn validate_crop(crop: DrawingCrop) -> Result<(), StoreRejection> {
    for (label, val) in [
        ("left", crop.left),
        ("top", crop.top),
        ("right", crop.right),
        ("bottom", crop.bottom),
    ] {
        if !(0..=CROP_SCALE_MAX).contains(&val) {
            return Err(StoreRejection::InvalidArgs(format!(
                "crop.{label} {val} must be in 0..={CROP_SCALE_MAX}"
            )));
        }
    }
    if crop.left + crop.right >= CROP_SCALE_MAX || crop.top + crop.bottom >= CROP_SCALE_MAX {
        return Err(StoreRejection::InvalidArgs(
            "opposing crop edges must sum to < 100_000".to_owned(),
        ));
    }
    Ok(())
}

fn update_blip_fill_crop(
    elem: &Arc<OoxmlElement>,
    crop: DrawingCrop,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    if elem.kind == NodeKind::PictureBlipFill {
        let mut kept: Vec<OoxmlNode> = elem
            .children
            .iter()
            .filter(|c| {
                c.as_element()
                    .is_none_or(|e| e.kind != NodeKind::PictureSrcRect)
            })
            .cloned()
            .collect();
        if crop.left != 0 || crop.top != 0 || crop.right != 0 || crop.bottom != 0 {
            let src_rect = a_elem(
                alloc,
                NodeKind::PictureSrcRect,
                "srcRect",
                vec![
                    unprefixed_attr("l", crop.left.to_string()),
                    unprefixed_attr("t", crop.top.to_string()),
                    unprefixed_attr("r", crop.right.to_string()),
                    unprefixed_attr("b", crop.bottom.to_string()),
                ],
                Vec::new(),
            );
            let insert_at = kept
                .iter()
                .position(|c| {
                    c.as_element()
                        .is_some_and(|e| e.kind == NodeKind::PictureBlip)
                })
                .map_or(0, |i| i + 1);
            kept.insert(insert_at, OoxmlNode::Element(src_rect));
        }
        return elem.with_children(kept);
    }
    let mut changed = false;
    let next: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| {
            if let Some(ce) = c.as_element() {
                let updated = update_blip_fill_crop(ce, crop, alloc);
                if !Arc::ptr_eq(&updated, ce) {
                    changed = true;
                }
                OoxmlNode::Element(updated)
            } else {
                c.clone()
            }
        })
        .collect();
    if changed {
        elem.with_children(next)
    } else {
        Arc::clone(elem)
    }
}

fn apply_crop_drawing(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    drawing_id: NodeId,
    crop: DrawingCrop,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_crop(crop)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_drawing(&part, index, drawing_id)?;
    let updated_drawing = update_blip_fill_crop(&drawing, crop, alloc);
    let updated_part = replace_element_in_part(&part, index, drawing_id, updated_drawing)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![drawing_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

struct ExtractedDrawingParts {
    extent: Arc<OoxmlElement>,
    effect_extent: Option<Arc<OoxmlElement>>,
    doc_pr: Arc<OoxmlElement>,
    frame_pr: Option<Arc<OoxmlElement>>,
    graphic: Arc<OoxmlElement>,
}

fn extract_drawing_parts(
    part: &OoxmlPart,
    anchor: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
) -> ExtractedDrawingParts {
    let extent = anchor
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::DrawingExtent)
        .cloned()
        .unwrap_or_else(|| {
            wp_elem(
                alloc,
                NodeKind::DrawingExtent,
                "extent",
                vec![
                    unprefixed_attr("cx", "914400"),
                    unprefixed_attr("cy", "914400"),
                ],
                Vec::new(),
            )
        });
    let effect_extent = anchor
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::DrawingEffectExtent)
        .cloned();
    let doc_pr = anchor
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::DrawingDocPr)
        .cloned()
        .unwrap_or_else(|| build_doc_pr(allocate_unique_doc_pr_id(part), "Picture", None, alloc));
    let frame_pr = anchor
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::DrawingGraphicFramePr)
        .cloned();
    let graphic = anchor
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::DrawingGraphic)
        .cloned()
        .unwrap_or_else(|| {
            a_elem(
                alloc,
                NodeKind::DrawingGraphic,
                "graphic",
                Vec::new(),
                Vec::new(),
            )
        });
    ExtractedDrawingParts {
        extent,
        effect_extent,
        doc_pr,
        frame_pr,
        graphic,
    }
}

fn rebuild_anchor_preserving(
    part: &OoxmlPart,
    anchor: &OoxmlElement,
    new_position: Option<DrawingPositionSpec>,
    new_wrap: Option<&DrawingWrap>,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let ExtractedDrawingParts {
        extent,
        effect_extent,
        doc_pr,
        frame_pr,
        graphic,
    } = extract_drawing_parts(part, anchor, alloc);
    let simple_pos = anchor
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::DrawingSimplePos)
        .cloned()
        .unwrap_or_else(|| {
            wp_elem(
                alloc,
                NodeKind::DrawingSimplePos,
                "simplePos",
                vec![unprefixed_attr("x", "0"), unprefixed_attr("y", "0")],
                Vec::new(),
            )
        });
    let pos_h = match new_position {
        Some(spec) => build_position_h(spec, alloc),
        None => match anchor
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::DrawingPositionH)
            .cloned()
        {
            Some(existing) => existing,
            None => build_position_h(default_position_spec(), alloc),
        },
    };
    let pos_v = match new_position {
        Some(spec) => build_position_v(spec, alloc),
        None => match anchor
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::DrawingPositionV)
            .cloned()
        {
            Some(existing) => existing,
            None => build_position_v(default_position_spec(), alloc),
        },
    };
    let wrap_elem = new_wrap
        .and_then(|w| build_wrap_element(w, alloc))
        .or_else(|| {
            anchor
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| {
                    matches!(
                        e.kind,
                        NodeKind::DrawingWrapNone
                            | NodeKind::DrawingWrapSquare
                            | NodeKind::DrawingWrapTight
                            | NodeKind::DrawingWrapThrough
                            | NodeKind::DrawingWrapTopBottom
                    )
                })
                .cloned()
        })
        .unwrap_or_else(|| {
            wp_elem(
                alloc,
                NodeKind::DrawingWrapSquare,
                "wrapSquare",
                vec![unprefixed_attr("wrapText", "bothSides")],
                Vec::new(),
            )
        });

    let mut ch = vec![
        OoxmlNode::Element(simple_pos),
        OoxmlNode::Element(pos_h),
        OoxmlNode::Element(pos_v),
        OoxmlNode::Element(extent),
    ];
    if let Some(ee) = effect_extent {
        ch.push(OoxmlNode::Element(ee));
    }
    ch.push(OoxmlNode::Element(wrap_elem));
    ch.push(OoxmlNode::Element(doc_pr));
    if let Some(fp) = frame_pr {
        ch.push(OoxmlNode::Element(fp));
    }
    ch.push(OoxmlNode::Element(graphic));

    let attrs = if anchor.kind == NodeKind::AnchoredDrawing {
        anchor.attributes.to_vec()
    } else {
        vec![
            unprefixed_attr("distT", "0"),
            unprefixed_attr("distB", "0"),
            unprefixed_attr("distL", "0"),
            unprefixed_attr("distR", "0"),
            unprefixed_attr("simplePos", "0"),
            unprefixed_attr("relativeHeight", "251658240"),
            unprefixed_attr("behindDoc", "0"),
            unprefixed_attr("locked", "0"),
            unprefixed_attr("layoutInCell", "1"),
            unprefixed_attr("allowOverlap", "1"),
        ]
    };
    wp_elem(alloc, NodeKind::AnchoredDrawing, "anchor", attrs, ch)
}

fn apply_position_drawing(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    drawing_id: NodeId,
    position: DrawingPositionSpec,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_position_spec(position)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_drawing(&part, index, drawing_id)?;

    let next_top: Vec<OoxmlNode> = drawing
        .children
        .iter()
        .map(|c| {
            let Some(anchor) = c.as_element() else {
                return c.clone();
            };
            if matches!(
                anchor.kind,
                NodeKind::InlineDrawing | NodeKind::AnchoredDrawing
            ) {
                OoxmlNode::Element(rebuild_anchor_preserving(
                    &part,
                    anchor,
                    Some(position),
                    None,
                    alloc,
                ))
            } else {
                c.clone()
            }
        })
        .collect();
    let updated_part =
        replace_element_in_part(&part, index, drawing_id, drawing.with_children(next_top))?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![drawing_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn apply_set_drawing_wrap(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    drawing_id: NodeId,
    wrap: &DrawingWrap,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_wrap_spec(wrap, true)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_drawing(&part, index, drawing_id)?;

    let next_top: Vec<OoxmlNode> = drawing
        .children
        .iter()
        .map(|c| {
            let Some(anchor) = c.as_element() else {
                return c.clone();
            };
            if !matches!(
                anchor.kind,
                NodeKind::InlineDrawing | NodeKind::AnchoredDrawing
            ) {
                return c.clone();
            }
            if *wrap == DrawingWrap::Inline {
                if anchor.kind == NodeKind::InlineDrawing {
                    return c.clone();
                }
                let ExtractedDrawingParts {
                    extent,
                    effect_extent,
                    doc_pr,
                    frame_pr,
                    graphic,
                } = extract_drawing_parts(&part, anchor, alloc);
                let mut ch = vec![OoxmlNode::Element(extent)];
                if let Some(ee) = effect_extent {
                    ch.push(OoxmlNode::Element(ee));
                }
                ch.push(OoxmlNode::Element(doc_pr));
                if let Some(fp) = frame_pr {
                    ch.push(OoxmlNode::Element(fp));
                }
                ch.push(OoxmlNode::Element(graphic));
                OoxmlNode::Element(wp_elem(
                    alloc,
                    NodeKind::InlineDrawing,
                    "inline",
                    vec![
                        unprefixed_attr("distT", "0"),
                        unprefixed_attr("distB", "0"),
                        unprefixed_attr("distL", "0"),
                        unprefixed_attr("distR", "0"),
                    ],
                    ch,
                ))
            } else {
                OoxmlNode::Element(rebuild_anchor_preserving(
                    &part,
                    anchor,
                    None,
                    Some(wrap),
                    alloc,
                ))
            }
        })
        .collect();

    let updated_part =
        replace_element_in_part(&part, index, drawing_id, drawing.with_children(next_top))?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![drawing_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

/// Returns `true` when `drawing` carries `<adec:decorative val="1"/>` (or `"true"`) under
/// extension `{C183D7F6-B498-43B3-948B-1728B52AA6E4}`.
#[must_use]
pub fn read_drawing_decorative(drawing: &OoxmlElement) -> bool {
    let mut stack = vec![drawing];
    while let Some(elem) = stack.pop() {
        if elem.namespace == XmlNamespace::DrawingMl
            && elem.local_name.as_ref() == "ext"
            && elem.attr(&XmlNamespace::None, "uri") == Some(DECORATIVE_EXT_URI)
            && ext_has_decorative_true(elem)
        {
            return true;
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    false
}

fn ext_has_decorative_true(ext_elem: &OoxmlElement) -> bool {
    ext_elem.children.iter().any(|child| {
        child.as_element().is_some_and(|e| {
            e.local_name.as_ref() == "decorative"
                && e.namespace.as_str() == ADEC_NS
                && matches!(
                    e.attr(&XmlNamespace::None, "val").map(str::trim),
                    Some("1") | Some("true") | Some("TRUE")
                )
        })
    })
}

fn build_decorative_ext(alloc: &mut NodeIdAllocator) -> OoxmlNode {
    let dec = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::Custom,
        namespace: XmlNamespace::from_uri(ADEC_NS),
        local_name: Arc::from("decorative"),
        meta: ElementMeta::from_parts(
            Some(Arc::from("adec")),
            Arc::from([NamespaceBinding {
                prefix: "adec".to_owned(),
                namespace: XmlNamespace::from_uri(ADEC_NS),
            }]),
        ),
        attributes: Box::new([unprefixed_attr("val", "1")]),
        children: Box::new([]),
    });
    OoxmlNode::Element(a_elem(
        alloc,
        NodeKind::Generic,
        "ext",
        vec![unprefixed_attr("uri", DECORATIVE_EXT_URI)],
        vec![OoxmlNode::Element(dec)],
    ))
}

fn is_decorative_ext(node: &OoxmlNode) -> bool {
    node.as_element().is_some_and(|e| {
        e.namespace == XmlNamespace::DrawingMl
            && e.local_name.as_ref() == "ext"
            && e.attr(&XmlNamespace::None, "uri") == Some(DECORATIVE_EXT_URI)
    })
}

fn update_ext_lst_decorative(
    mut children: Vec<OoxmlNode>,
    decorative: bool,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let ext_lst_idx = children.iter().position(|c| {
        c.as_element().is_some_and(|e| {
            e.namespace == XmlNamespace::DrawingMl && e.local_name.as_ref() == "extLst"
        })
    });
    if let Some(idx) = ext_lst_idx
        && let Some(ext_lst) = children[idx].as_element()
    {
        let mut ext_children: Vec<OoxmlNode> = ext_lst
            .children
            .iter()
            .filter(|c| !is_decorative_ext(c))
            .cloned()
            .collect();
        if decorative {
            ext_children.push(build_decorative_ext(alloc));
        }
        if ext_children.iter().any(|c| c.as_element().is_some()) {
            children[idx] = OoxmlNode::Element(ext_lst.with_children(ext_children));
        } else {
            children.remove(idx);
        }
        return children;
    }
    if decorative {
        let dec_ext = build_decorative_ext(alloc);
        let ext_lst = a_elem(
            alloc,
            NodeKind::Generic,
            "extLst",
            Vec::new(),
            vec![dec_ext],
        );
        children.push(OoxmlNode::Element(ext_lst));
    }
    children
}

fn apply_pr_metadata_attrs(
    prev_attrs: &[OoxmlAttribute],
    name: Option<&str>,
    alt_text: Option<&Option<String>>,
    title: Option<&Option<String>>,
) -> Vec<OoxmlAttribute> {
    let mut attrs = prev_attrs.to_vec();
    if let Some(n) = name {
        attrs = upsert_unprefixed_attr(&attrs, "name", n.to_owned());
    }
    if let Some(opt_alt) = alt_text {
        attrs = match opt_alt {
            Some(v) => upsert_unprefixed_attr(&attrs, "descr", v.clone()),
            None => remove_unprefixed_attr(&attrs, "descr"),
        };
    }
    if let Some(opt_t) = title {
        attrs = match opt_t {
            Some(v) => upsert_unprefixed_attr(&attrs, "title", v.clone()),
            None => remove_unprefixed_attr(&attrs, "title"),
        };
    }
    attrs
}

fn update_cnv_pr_metadata(
    elem: &Arc<OoxmlElement>,
    args: &DrawingMetadataArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    if elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Pic
        && elem.local_name.as_ref() == "cNvPr"
    {
        let attrs = apply_pr_metadata_attrs(&elem.attributes, args.name, args.alt_text, args.title);
        let children = match args.decorative {
            Some(flag) => update_ext_lst_decorative(elem.children.to_vec(), flag, alloc),
            None => elem.children.to_vec(),
        };
        return elem.with_attributes(attrs).with_children(children);
    }
    let mut changed = false;
    let next: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| {
            if let Some(ce) = c.as_element() {
                let updated = update_cnv_pr_metadata(ce, args, alloc);
                if !Arc::ptr_eq(&updated, ce) {
                    changed = true;
                }
                OoxmlNode::Element(updated)
            } else {
                c.clone()
            }
        })
        .collect();
    if changed {
        elem.with_children(next)
    } else {
        Arc::clone(elem)
    }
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

fn update_doc_pr_hyperlink(
    mut dp_children: Vec<OoxmlNode>,
    url_action: &Option<String>,
    ctx: &mut HyperlinkUpdateCtx<'_>,
) -> Result<Vec<OoxmlNode>, StoreRejection> {
    let old_rid = dp_children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.namespace == XmlNamespace::DrawingMl && c.local_name.as_ref() == "hlinkClick")
        .and_then(|c| c.attr(&XmlNamespace::Rels, "id").map(str::to_owned));
    dp_children.retain(|c| {
        c.as_element().is_none_or(|e| {
            !(e.namespace == XmlNamespace::DrawingMl && e.local_name.as_ref() == "hlinkClick")
        })
    });
    match url_action {
        None => *ctx.old_rid_to_gc = old_rid,
        Some(target_url) => {
            let reuse = old_rid.as_deref().is_some_and(|rid| {
                ctx.pkg
                    .relationships()
                    .find_by_id(Some(ctx.target_part), rid)
                    .is_some_and(|r| {
                        r.rel_type == REL_TYPE_HYPERLINK
                            && r.target_mode == TargetMode::External
                            && r.raw_target == *target_url
                    })
            });
            let rid = if reuse {
                old_rid.unwrap_or_default()
            } else {
                *ctx.old_rid_to_gc = old_rid;
                let added = add_relationship(
                    ctx.pkg,
                    Some(ctx.target_part),
                    REL_TYPE_HYPERLINK,
                    target_url,
                    TargetMode::External,
                )
                .map_err(map_store_err)?;
                if let Ok(rels_part) = rels_part_for(Some(ctx.target_part)) {
                    push_unique_part(ctx.touched_parts, rels_part);
                }
                *ctx.impact = ImpactClass::Global;
                added
            };
            let hlink = ctx.rels_builder.with_rels_binding_if_needed(a_elem(
                ctx.alloc,
                NodeKind::Generic,
                "hlinkClick",
                vec![ctx.rels_builder.attr("id", &rid)],
                Vec::new(),
            ));
            dp_children.insert(0, OoxmlNode::Element(hlink));
        }
    }
    Ok(dp_children)
}

fn apply_set_drawing_metadata(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &DrawingMetadataArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let drawing_id = args.drawing_id;
    if let Some(n) = args.name {
        validate_non_empty_xml("drawing name", n)?;
    }
    if let Some(Some(alt)) = args.alt_text
        && !is_valid_xml_text(alt)
    {
        return Err(StoreRejection::InvalidArgs(
            "drawing alt_text contains invalid XML 1.0 characters".to_owned(),
        ));
    }
    if let Some(Some(t)) = args.title
        && !is_valid_xml_text(t)
    {
        return Err(StoreRejection::InvalidArgs(
            "drawing title contains invalid XML 1.0 characters".to_owned(),
        ));
    }
    let clean_url = match args.hyperlink {
        Some(Some(raw)) => Some(Some(sanitize_hyperlink_url(raw).ok_or_else(|| {
            StoreRejection::InvalidArgs(format!("disallowed drawing hyperlink URL `{raw}`"))
        })?)),
        Some(None) => Some(None),
        None => None,
    };

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_drawing(&part, index, drawing_id)?;
    let rels_builder = RelsAttrBuilder::for_part(&part);

    let mut touched_parts = vec![target_part.clone()];
    let mut old_rid_to_gc: Option<String> = None;
    let mut impact = ImpactClass::ParagraphLocal;

    let mut next_top = Vec::with_capacity(drawing.children.len());
    for top in &drawing.children {
        let Some(anchor) = top.as_element() else {
            next_top.push(top.clone());
            continue;
        };
        if !matches!(
            anchor.kind,
            NodeKind::InlineDrawing | NodeKind::AnchoredDrawing
        ) {
            next_top.push(top.clone());
            continue;
        }
        let mut next_anchor_ch = Vec::with_capacity(anchor.children.len() + 1);
        let mut seen_doc_pr = false;
        for ch in &anchor.children {
            let Some(ce) = ch.as_element() else {
                next_anchor_ch.push(ch.clone());
                continue;
            };
            if ce.kind == NodeKind::DrawingDocPr {
                seen_doc_pr = true;
                let attrs =
                    apply_pr_metadata_attrs(&ce.attributes, args.name, args.alt_text, args.title);
                let mut dp_children = ce.children.to_vec();
                if let Some(ref url_action) = clean_url {
                    let mut hctx = HyperlinkUpdateCtx {
                        pkg,
                        target_part,
                        rels_builder: &rels_builder,
                        alloc,
                        touched_parts: &mut touched_parts,
                        old_rid_to_gc: &mut old_rid_to_gc,
                        impact: &mut impact,
                    };
                    dp_children = update_doc_pr_hyperlink(dp_children, url_action, &mut hctx)?;
                }
                if let Some(flag) = args.decorative {
                    dp_children = update_ext_lst_decorative(dp_children, flag, alloc);
                }
                let updated_dp = Arc::new(OoxmlElement {
                    id: ce.id,
                    kind: ce.kind,
                    prefix_tag: ce.prefix_tag,
                    namespace: ce.namespace.clone(),
                    local_name: Arc::clone(&ce.local_name),
                    meta: ce.meta.clone(),
                    attributes: attrs.into_boxed_slice(),
                    children: dp_children.into_boxed_slice(),
                });
                next_anchor_ch.push(OoxmlNode::Element(updated_dp));
            } else if ce.kind == NodeKind::DrawingGraphic {
                next_anchor_ch.push(OoxmlNode::Element(update_cnv_pr_metadata(ce, args, alloc)));
            } else {
                next_anchor_ch.push(ch.clone());
            }
        }
        if !seen_doc_pr {
            let mut attrs = vec![
                unprefixed_attr("id", allocate_unique_doc_pr_id(&part).to_string()),
                unprefixed_attr("name", args.name.unwrap_or("Picture")),
            ];
            if let Some(Some(v)) = args.alt_text {
                attrs.push(unprefixed_attr("descr", v.as_str()));
            }
            if let Some(Some(v)) = args.title {
                attrs.push(unprefixed_attr("title", v.as_str()));
            }
            let dp_children = if args.decorative == Some(true) {
                update_ext_lst_decorative(Vec::new(), true, alloc)
            } else {
                Vec::new()
            };
            let dp = wp_elem(alloc, NodeKind::DrawingDocPr, "docPr", attrs, dp_children);
            let insert_at = next_anchor_ch
                .iter()
                .position(|c| {
                    c.as_element()
                        .is_some_and(|e| e.kind == NodeKind::DrawingGraphic)
                })
                .unwrap_or(next_anchor_ch.len());
            next_anchor_ch.insert(insert_at, OoxmlNode::Element(dp));
        }
        next_top.push(OoxmlNode::Element(anchor.with_children(next_anchor_ch)));
    }

    let updated_drawing =
        ensure_drawing_ns_bindings(&part, drawing.with_children(next_top), &rels_builder);
    let updated_part = replace_element_in_part(&part, index, drawing_id, updated_drawing)?;
    if let Some(ref old_rid) = old_rid_to_gc {
        maybe_gc_hyperlink_rel(pkg, &updated_part, target_part, old_rid, &mut touched_parts)?;
        if touched_parts.len() > 1 {
            impact = ImpactClass::Global;
        }
    }
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact,
        dirty_nodes: vec![drawing_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn update_picture_xfrm_transform(
    elem: &Arc<OoxmlElement>,
    rotation_60k: Option<i32>,
    flip_h: Option<bool>,
    flip_v: Option<bool>,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    if is_sp_pr_elem(elem) {
        let mut children = elem.children.to_vec();
        let xfrm_idx = children.iter().position(|c| {
            c.as_element()
                .is_some_and(|e| e.kind == NodeKind::PictureTransform || is_dml_named(e, "xfrm"))
        });
        let xfrm_kind = if elem.kind == NodeKind::PictureShapeProperties {
            NodeKind::PictureTransform
        } else {
            NodeKind::Generic
        };
        let apply_attrs = |prev_attrs: &[OoxmlAttribute]| {
            let mut attrs = prev_attrs.to_vec();
            if let Some(rot) = rotation_60k {
                attrs = upsert_unprefixed_attr(&attrs, "rot", rot.to_string());
            }
            if let Some(fh) = flip_h {
                attrs =
                    upsert_unprefixed_attr(&attrs, "flipH", if fh { "1" } else { "0" }.to_owned());
            }
            if let Some(fv) = flip_v {
                attrs =
                    upsert_unprefixed_attr(&attrs, "flipV", if fv { "1" } else { "0" }.to_owned());
            }
            attrs
        };
        if let Some(idx) = xfrm_idx
            && let Some(xfrm) = children[idx].as_element()
        {
            let attrs = apply_attrs(&xfrm.attributes);
            children[idx] = OoxmlNode::Element(xfrm.with_attributes(attrs));
        } else {
            let attrs = apply_attrs(&[]);
            children.insert(
                0,
                OoxmlNode::Element(a_elem(alloc, xfrm_kind, "xfrm", attrs, Vec::new())),
            );
        }
        return elem.with_children(children);
    }
    let mut changed = false;
    let next: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| {
            if let Some(ce) = c.as_element() {
                let updated =
                    update_picture_xfrm_transform(ce, rotation_60k, flip_h, flip_v, alloc);
                if !Arc::ptr_eq(&updated, ce) {
                    changed = true;
                }
                OoxmlNode::Element(updated)
            } else {
                c.clone()
            }
        })
        .collect();
    if changed {
        elem.with_children(next)
    } else {
        Arc::clone(elem)
    }
}

struct DrawingTransformArgs {
    drawing_id: NodeId,
    rotation_60k: Option<i32>,
    flip_h: Option<bool>,
    flip_v: Option<bool>,
}

fn apply_transform_drawing(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: DrawingTransformArgs,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_drawing(&part, index, args.drawing_id)?;
    let updated_drawing =
        update_picture_xfrm_transform(&drawing, args.rotation_60k, args.flip_h, args.flip_v, alloc);
    let updated_part = replace_element_in_part(&part, index, args.drawing_id, updated_drawing)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![args.drawing_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn update_blip_opacity(
    elem: &Arc<OoxmlElement>,
    opacity_pct_1000: i32,
    alloc: &mut NodeIdAllocator,
) -> (Arc<OoxmlElement>, bool) {
    if elem.kind == NodeKind::PictureBlip {
        let mut children: Vec<OoxmlNode> = elem
            .children
            .iter()
            .filter(|c| {
                c.as_element().is_none_or(|e| {
                    !(e.namespace == XmlNamespace::DrawingMl
                        && e.local_name.as_ref() == "alphaModFix")
                })
            })
            .cloned()
            .collect();
        if opacity_pct_1000 < OPACITY_SCALE_MAX {
            let alpha_el = a_elem(
                alloc,
                NodeKind::Generic,
                "alphaModFix",
                vec![unprefixed_attr("amt", opacity_pct_1000.to_string())],
                Vec::new(),
            );
            let insert_at = children
                .iter()
                .position(|c| {
                    c.as_element().is_some_and(|e| {
                        e.namespace == XmlNamespace::DrawingMl && e.local_name.as_ref() == "extLst"
                    })
                })
                .unwrap_or(children.len());
            children.insert(insert_at, OoxmlNode::Element(alpha_el));
        }
        return (elem.with_children(children), true);
    }

    let mut found_blip = false;
    let mut changed = false;
    let next: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| {
            if let Some(ce) = c.as_element() {
                let (updated, child_found) = update_blip_opacity(ce, opacity_pct_1000, alloc);
                if child_found {
                    found_blip = true;
                }
                if !Arc::ptr_eq(&updated, ce) {
                    changed = true;
                }
                OoxmlNode::Element(updated)
            } else {
                c.clone()
            }
        })
        .collect();
    if changed {
        (elem.with_children(next), found_blip)
    } else {
        (Arc::clone(elem), found_blip)
    }
}

fn apply_set_drawing_opacity(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    drawing_id: NodeId,
    opacity_pct_1000: i32,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if !(0..=OPACITY_SCALE_MAX).contains(&opacity_pct_1000) {
        return Err(StoreRejection::InvalidArgs(format!(
            "opacity_pct_1000 {opacity_pct_1000} must be in 0..={OPACITY_SCALE_MAX}"
        )));
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_drawing(&part, index, drawing_id)?;
    let (updated_drawing, found_blip) = update_blip_opacity(&drawing, opacity_pct_1000, alloc);
    if !found_blip {
        return Err(StoreRejection::InvalidOperation(
            "drawing does not contain a picture blip".to_owned(),
        ));
    }
    let updated_part = replace_element_in_part(&part, index, drawing_id, updated_drawing)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![drawing_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn apply_set_drawing_behind_doc(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    drawing_id: NodeId,
    behind_doc: bool,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_drawing(&part, index, drawing_id)?;

    let mut found_anchor = false;
    let next_top: Vec<OoxmlNode> = drawing
        .children
        .iter()
        .map(|c| {
            let Some(anchor) = c.as_element() else {
                return c.clone();
            };
            if anchor.kind == NodeKind::AnchoredDrawing {
                found_anchor = true;
                let attrs = upsert_unprefixed_attr(
                    &anchor.attributes,
                    "behindDoc",
                    if behind_doc { "1" } else { "0" }.to_owned(),
                );
                OoxmlNode::Element(anchor.with_attributes(attrs))
            } else {
                c.clone()
            }
        })
        .collect();
    if !found_anchor {
        return Err(StoreRejection::InvalidOperation(
            "cannot set behindDoc on inline drawing".to_owned(),
        ));
    }

    let updated_part =
        replace_element_in_part(&part, index, drawing_id, drawing.with_children(next_top))?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![drawing_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn find_first_blip(root: &OoxmlElement) -> Option<&OoxmlElement> {
    let mut stack = vec![root];
    while let Some(elem) = stack.pop() {
        if elem.kind == NodeKind::PictureBlip
            || (elem.namespace == XmlNamespace::DrawingMl && elem.local_name.as_ref() == "blip")
        {
            return Some(elem);
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    None
}

fn parse_drawingml_pct_1000(raw: &str) -> Option<i32> {
    let trimmed = raw.trim();
    if let Some(pct_str) = trimmed.strip_suffix('%') {
        let val = pct_str.trim().parse::<f64>().ok()?;
        if !val.is_finite() {
            return None;
        }
        return Some((val * 1000.0).round().clamp(-100_000.0, 100_000.0) as i32);
    }
    parse_i64_bytes(trimmed.as_bytes()).map(|v| v.clamp(-100_000, 100_000) as i32)
}

fn read_rocx_image_adjust_ext(
    ext_lst: &OoxmlElement,
    out: &mut ImageEffectsSpec,
    has_custom_lum: &mut bool,
) {
    for ext_node in &ext_lst.children {
        let Some(ext) = ext_node.as_element() else {
            continue;
        };
        if ext.namespace != XmlNamespace::DrawingMl
            || ext.local_name.as_ref() != "ext"
            || ext.attr(&XmlNamespace::None, "uri") != Some(ROCX_IMAGE_ADJUST_EXT_URI)
        {
            continue;
        }
        for adj_node in &ext.children {
            let Some(adj) = adj_node.as_element() else {
                continue;
            };
            if adj.local_name.as_ref() != "imageAdjust" {
                continue;
            }
            if let Some(mode_raw) = adj.attr(&XmlNamespace::None, "colorMode")
                && let Some(mode) = ImageColorMode::from_id_str(mode_raw)
            {
                out.color_mode = mode;
            }
            if matches!(
                adj.attr(&XmlNamespace::None, "customLum").map(str::trim),
                Some("1" | "true")
            ) {
                *has_custom_lum = true;
            }
            if let Some(g_raw) = adj.attr(&XmlNamespace::None, "gamma")
                && let Ok(g) = g_raw.trim().parse::<f32>()
                && g.is_finite()
                && (ImageEffectsSpec::MIN_GAMMA..=ImageEffectsSpec::MAX_GAMMA).contains(&g)
            {
                out.gamma = g;
            }
            for (attr_name, slot) in [
                ("red", &mut out.red_offset),
                ("green", &mut out.green_offset),
                ("blue", &mut out.blue_offset),
            ] {
                if let Some(raw) = adj.attr(&XmlNamespace::None, attr_name)
                    && let Some(v) = parse_i64_bytes(raw.trim().as_bytes())
                {
                    *slot = v.clamp(
                        i64::from(ImageEffectsSpec::MIN_OFFSET),
                        i64::from(ImageEffectsSpec::MAX_OFFSET),
                    ) as i16;
                }
            }
        }
    }
}

/// Reads DrawingML pixel/color effects from `<a:blip>` inside `drawing` (defaulting to identity).
#[must_use]
pub fn read_drawing_effects(drawing: &OoxmlElement) -> ImageEffectsSpec {
    let mut out = ImageEffectsSpec::default();
    let Some(blip) = find_first_blip(drawing) else {
        return out;
    };
    let mut has_custom_lum = false;
    for child in &blip.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::DrawingMl {
            continue;
        }
        match ce.local_name.as_ref() {
            "grayscl" => out.color_mode = ImageColorMode::Grayscale,
            "biLevel" => {
                out.color_mode = ImageColorMode::BlackWhite;
                if let Some(raw) = ce.attr(&XmlNamespace::None, "thresh")
                    && let Some(t) = parse_drawingml_pct_1000(raw)
                {
                    out.bilevel_threshold = ((f64::from(t.clamp(0, 100_000)) * 255.0) / 100_000.0)
                        .round()
                        .clamp(0.0, 255.0) as u8;
                }
            }
            "hsl" => {
                if let Some(raw) = ce.attr(&XmlNamespace::None, "sat")
                    && let Some(s) = parse_drawingml_pct_1000(raw)
                {
                    out.saturation = (f64::from(s) / 1000.0).round().clamp(
                        f64::from(ImageEffectsSpec::MIN_OFFSET),
                        f64::from(ImageEffectsSpec::MAX_OFFSET),
                    ) as i16;
                }
            }
            "lum" => {
                if let Some(raw) = ce
                    .attr(&XmlNamespace::None, "bright")
                    .or_else(|| ce.attr(&XmlNamespace::Wml, "bright"))
                    && let Some(b) = parse_drawingml_pct_1000(raw)
                {
                    out.brightness = (f64::from(b) / 1000.0).round().clamp(
                        f64::from(ImageEffectsSpec::MIN_OFFSET),
                        f64::from(ImageEffectsSpec::MAX_OFFSET),
                    ) as i16;
                }
                if let Some(raw) = ce
                    .attr(&XmlNamespace::None, "contrast")
                    .or_else(|| ce.attr(&XmlNamespace::Wml, "contrast"))
                    && let Some(c) = parse_drawingml_pct_1000(raw)
                {
                    out.contrast = (f64::from(c) / 1000.0).round().clamp(
                        f64::from(ImageEffectsSpec::MIN_OFFSET),
                        f64::from(ImageEffectsSpec::MAX_OFFSET),
                    ) as i16;
                }
            }
            "extLst" => read_rocx_image_adjust_ext(ce, &mut out, &mut has_custom_lum),
            _ => {}
        }
    }
    if out.color_mode == ImageColorMode::Normal
        && out.brightness == 70
        && out.contrast == -70
        && !has_custom_lum
    {
        out.color_mode = ImageColorMode::Washout;
    }
    if out.color_mode == ImageColorMode::Washout && !has_custom_lum {
        out.brightness = 0;
        out.contrast = 0;
    }
    out
}

fn is_image_adjust_ext(node: &OoxmlNode) -> bool {
    node.as_element().is_some_and(|e| {
        e.namespace == XmlNamespace::DrawingMl
            && e.local_name.as_ref() == "ext"
            && e.attr(&XmlNamespace::None, "uri") == Some(ROCX_IMAGE_ADJUST_EXT_URI)
    })
}

fn build_image_adjust_ext(
    effects: &ImageEffectsSpec,
    alloc: &mut NodeIdAllocator,
) -> Option<OoxmlNode> {
    let mut attrs = Vec::new();
    if matches!(
        effects.color_mode,
        ImageColorMode::Washout | ImageColorMode::Sepia | ImageColorMode::Invert
    ) {
        attrs.push(unprefixed_attr("colorMode", effects.color_mode.as_id_str()));
    }
    if (effects.color_mode == ImageColorMode::Washout
        && (effects.brightness != 0 || effects.contrast != 0))
        || (effects.color_mode == ImageColorMode::Normal
            && effects.brightness == 70
            && effects.contrast == -70)
    {
        attrs.push(unprefixed_attr("customLum", "1"));
    }
    if (effects.gamma - ImageEffectsSpec::DEFAULT_GAMMA).abs() >= 1e-6 {
        attrs.push(unprefixed_attr("gamma", effects.gamma.to_string()));
    }
    if effects.red_offset != 0 {
        attrs.push(unprefixed_attr("red", effects.red_offset.to_string()));
    }
    if effects.green_offset != 0 {
        attrs.push(unprefixed_attr("green", effects.green_offset.to_string()));
    }
    if effects.blue_offset != 0 {
        attrs.push(unprefixed_attr("blue", effects.blue_offset.to_string()));
    }
    if attrs.is_empty() {
        return None;
    }
    let adj = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::Custom,
        namespace: XmlNamespace::from_uri(ROCX_EXT_NS),
        local_name: Arc::from("imageAdjust"),
        meta: ElementMeta::from_parts(
            Some(Arc::from("rocx")),
            Arc::from([NamespaceBinding {
                prefix: "rocx".to_owned(),
                namespace: XmlNamespace::from_uri(ROCX_EXT_NS),
            }]),
        ),
        attributes: attrs.into_boxed_slice(),
        children: Box::new([]),
    });
    Some(OoxmlNode::Element(a_elem(
        alloc,
        NodeKind::Generic,
        "ext",
        vec![unprefixed_attr("uri", ROCX_IMAGE_ADJUST_EXT_URI)],
        vec![OoxmlNode::Element(adj)],
    )))
}

fn update_blip_ext_lst_effects(
    mut children: Vec<OoxmlNode>,
    effects: &ImageEffectsSpec,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let ext_node = if effects.is_identity() {
        None
    } else {
        build_image_adjust_ext(effects, alloc)
    };
    let ext_lst_idx = children.iter().position(|c| {
        c.as_element().is_some_and(|e| {
            e.namespace == XmlNamespace::DrawingMl && e.local_name.as_ref() == "extLst"
        })
    });
    if let Some(idx) = ext_lst_idx
        && let Some(ext_lst) = children[idx].as_element()
    {
        let mut ext_children: Vec<OoxmlNode> = ext_lst
            .children
            .iter()
            .filter(|c| !is_image_adjust_ext(c))
            .cloned()
            .collect();
        if let Some(node) = ext_node {
            ext_children.push(node);
        }
        if ext_children.iter().any(|c| c.as_element().is_some()) {
            children[idx] = OoxmlNode::Element(ext_lst.with_children(ext_children));
        } else {
            children.remove(idx);
        }
        return children;
    }
    if let Some(node) = ext_node {
        children.push(OoxmlNode::Element(a_elem(
            alloc,
            NodeKind::Generic,
            "extLst",
            Vec::new(),
            vec![node],
        )));
    }
    children
}

fn build_blip_effect_children(
    effects: &ImageEffectsSpec,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    if effects.is_identity() {
        return Vec::new();
    }
    let mut out = Vec::new();
    match effects.color_mode {
        ImageColorMode::BlackWhite => {
            let thresh =
                ((u32::from(effects.bilevel_threshold) * 100_000 + 127) / 255).min(100_000);
            out.push(OoxmlNode::Element(a_elem(
                alloc,
                NodeKind::Generic,
                "biLevel",
                vec![unprefixed_attr("thresh", thresh.to_string())],
                Vec::new(),
            )));
        }
        ImageColorMode::Grayscale => {
            out.push(OoxmlNode::Element(a_elem(
                alloc,
                NodeKind::Generic,
                "grayscl",
                Vec::new(),
                Vec::new(),
            )));
        }
        _ => {}
    }
    if effects.saturation != 0 {
        let sat = i32::from(effects.saturation) * 1_000;
        out.push(OoxmlNode::Element(a_elem(
            alloc,
            NodeKind::Generic,
            "hsl",
            vec![unprefixed_attr("sat", sat.to_string())],
            Vec::new(),
        )));
    }
    if effects.brightness != 0
        || effects.contrast != 0
        || effects.color_mode == ImageColorMode::Washout
    {
        let (bright_val, contrast_val) = if effects.color_mode == ImageColorMode::Washout
            && effects.brightness == 0
            && effects.contrast == 0
        {
            (70_000, -70_000)
        } else {
            (
                i32::from(effects.brightness) * 1_000,
                i32::from(effects.contrast) * 1_000,
            )
        };
        let mut lum_attrs = Vec::new();
        if bright_val != 0 {
            lum_attrs.push(unprefixed_attr("bright", bright_val.to_string()));
        }
        if contrast_val != 0 {
            lum_attrs.push(unprefixed_attr("contrast", contrast_val.to_string()));
        }
        out.push(OoxmlNode::Element(a_elem(
            alloc,
            NodeKind::Generic,
            "lum",
            lum_attrs,
            Vec::new(),
        )));
    }
    out
}

fn update_blip_effects(
    elem: &Arc<OoxmlElement>,
    effects: &ImageEffectsSpec,
    alloc: &mut NodeIdAllocator,
) -> (Arc<OoxmlElement>, bool) {
    if elem.kind == NodeKind::PictureBlip {
        let kept: Vec<OoxmlNode> = elem
            .children
            .iter()
            .filter(|c| {
                c.as_element().is_none_or(|e| {
                    !(e.namespace == XmlNamespace::DrawingMl
                        && matches!(e.local_name.as_ref(), "biLevel" | "grayscl" | "hsl" | "lum"))
                })
            })
            .cloned()
            .collect();
        let mut children = update_blip_ext_lst_effects(kept, effects, alloc);
        let new_effects = build_blip_effect_children(effects, alloc);
        if !new_effects.is_empty() {
            let insert_at = children
                .iter()
                .position(|c| {
                    c.as_element().is_some_and(|e| {
                        e.namespace == XmlNamespace::DrawingMl && e.local_name.as_ref() == "extLst"
                    })
                })
                .unwrap_or(children.len());
            children.splice(insert_at..insert_at, new_effects);
        }
        return (elem.with_children(children), true);
    }

    let mut found_blip = false;
    let mut changed = false;
    let next: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| {
            if let Some(ce) = c.as_element() {
                let (updated, child_found) = update_blip_effects(ce, effects, alloc);
                if child_found {
                    found_blip = true;
                }
                if !Arc::ptr_eq(&updated, ce) {
                    changed = true;
                }
                OoxmlNode::Element(updated)
            } else {
                c.clone()
            }
        })
        .collect();
    if changed {
        (elem.with_children(next), found_blip)
    } else {
        (Arc::clone(elem), found_blip)
    }
}

fn apply_set_drawing_effects(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    drawing_id: NodeId,
    effects: ImageEffectsSpec,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    effects
        .validate()
        .map_err(|e| StoreRejection::InvalidArgs(e.to_string()))?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_drawing(&part, index, drawing_id)?;
    let (updated_drawing, found_blip) = update_blip_effects(&drawing, &effects, alloc);
    if !found_blip {
        return Err(StoreRejection::InvalidOperation(
            "drawing does not contain a picture blip".to_owned(),
        ));
    }
    let updated_part = replace_element_in_part(&part, index, drawing_id, updated_drawing)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![drawing_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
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

fn collect_media_usage_counts(pkg: &OoxmlPackage) -> BTreeMap<PartId, usize> {
    let mut counts: BTreeMap<PartId, usize> = BTreeMap::new();
    for (part_id, part) in pkg.parts() {
        let mut stack = vec![part.root.as_ref()];
        while let Some(elem) = stack.pop() {
            if elem.kind == NodeKind::PictureBlip {
                for attr_name in ["embed", "link"] {
                    if let Some(rid) = elem.attr(&XmlNamespace::Rels, attr_name)
                        && let Some(rel) = pkg.relationships().find_by_id(Some(part_id), rid)
                        && rel.target_mode == TargetMode::Internal
                        && let Some(media_id) = &rel.resolved_target
                    {
                        *counts.entry(media_id.clone()).or_insert(0) += 1;
                    }
                }
            }
            for child in elem.children.iter().rev() {
                if let Some(ce) = child.as_element() {
                    stack.push(ce);
                }
            }
        }
    }
    counts
}

fn validate_compress_targets<'a>(
    pkg: &OoxmlPackage,
    target_index: &PartIndex,
    target_part: &PartId,
    targets: &'a [CompressedImageTarget],
) -> Result<Vec<ValidatedCompressTarget<'a>>, StoreRejection> {
    let mut seen_drawings = BTreeSet::new();
    let mut part_indexes: BTreeMap<PartId, PartIndex> = BTreeMap::new();
    let mut out = Vec::with_capacity(targets.len());
    let mut added_bytes = 0_usize;

    for target in targets {
        let (canonical_mime, ext) = resolve_allowlisted_image_mime(&target.content_type)?;
        if canonical_mime == "image/svg+xml" {
            return Err(StoreRejection::InvalidArgs(
                "CompressDrawingImages requires raster image MIME types".to_owned(),
            ));
        }
        if target.bytes.is_empty() || target.bytes.len() > ResourceLimits::DEFAULT.max_part_bytes {
            return Err(StoreRejection::InvalidArgs(
                "compressed image payload is empty or exceeds max_part_bytes".to_owned(),
            ));
        }
        added_bytes = added_bytes.saturating_add(target.bytes.len());

        let eff_part_id = target.part_id.as_ref().unwrap_or(target_part).clone();
        if !seen_drawings.insert((eff_part_id.clone(), target.drawing_id)) {
            return Err(StoreRejection::InvalidArgs(format!(
                "duplicate target drawing {} in CompressDrawingImages",
                target.drawing_id.0
            )));
        }
        let part = pkg.part(&eff_part_id).ok_or(StoreRejection::NodeNotFound)?;
        let idx_ref = if eff_part_id == *target_part {
            target_index
        } else {
            part_indexes
                .entry(eff_part_id.clone())
                .or_insert_with(|| PartIndex::build(part))
        };
        let drawing = require_editable_drawing(part, idx_ref, target.drawing_id)?;
        if crate::ops::media_ole::read_embedded_object_summary(pkg, &eff_part_id, &drawing, None)
            .is_some()
        {
            return Err(StoreRejection::InvalidOperation(
                "cannot compress embedded media or OLE card".to_owned(),
            ));
        }
        let mut old_rids = Vec::new();
        collect_blip_rel_ids(&drawing, &mut old_rids);
        let old_rid = old_rids.into_iter().next().ok_or_else(|| {
            StoreRejection::InvalidOperation(
                "drawing does not contain a picture blip relationship".to_owned(),
            )
        })?;
        let rel = pkg
            .relationships()
            .find_by_id(Some(&eff_part_id), &old_rid)
            .ok_or(StoreRejection::NodeNotFound)?;
        if rel.target_mode != TargetMode::Internal {
            return Err(StoreRejection::InvalidOperation(
                "cannot compress external image relationship".to_owned(),
            ));
        }
        let old_media_id = rel
            .resolved_target
            .clone()
            .ok_or(StoreRejection::NodeNotFound)?;
        out.push(ValidatedCompressTarget {
            part_id: eff_part_id,
            drawing_id: target.drawing_id,
            canonical_mime,
            ext,
            bytes: &target.bytes,
            reset_crop: target.reset_crop,
            old_rid,
            old_media_id,
        });
    }

    let existing_raw: usize = pkg.raw_parts().values().map(Vec::len).sum();
    if existing_raw.saturating_add(added_bytes) > ResourceLimits::DEFAULT.max_memory_bytes {
        return Err(StoreRejection::InvalidArgs(
            "compressed images exceed max_memory_bytes limit".to_owned(),
        ));
    }
    Ok(out)
}

fn compute_in_place_eligible_media(
    pkg: &OoxmlPackage,
    validated: &[ValidatedCompressTarget<'_>],
    usage_counts: &BTreeMap<PartId, usize>,
) -> BTreeSet<PartId> {
    let mut grouped: BTreeMap<&PartId, Vec<&ValidatedCompressTarget<'_>>> = BTreeMap::new();
    for item in validated {
        grouped.entry(&item.old_media_id).or_default().push(item);
    }
    let mut eligible = BTreeSet::new();
    for (media_id, group) in grouped {
        let total_refs = usage_counts.get(media_id).copied().unwrap_or(0);
        if total_refs == 0 || group.len() != total_refs {
            continue;
        }
        let first = group[0];
        let existing_mime = pkg.content_types().resolve(media_id.as_str());
        if existing_mime == Some(first.canonical_mime)
            && group
                .iter()
                .all(|t| t.canonical_mime == first.canonical_mime && t.bytes == first.bytes)
        {
            eligible.insert(media_id.clone());
        }
    }
    eligible
}

fn apply_part_compress_edits(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    part_id: &PartId,
    edits: &[(NodeId, Option<String>, bool)],
    alloc: &mut NodeIdAllocator,
) -> Result<(Vec<NodeId>, bool), StoreRejection> {
    let mut working_part = pkg
        .part(part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut working_alloc =
        (part_id != target_part).then(|| NodeIdAllocator::from_part(&working_part));
    let rels_builder = RelsAttrBuilder::for_part(&working_part);
    let mut working_index = if part_id == target_part {
        index.clone()
    } else {
        PartIndex::build(&working_part)
    };
    let mut xml_changed = false;
    let mut part_dirty = Vec::new();

    for (drawing_id, new_rid_opt, reset_crop) in edits {
        let drawing = find_element_indexed(&working_part, &working_index, *drawing_id)
            .ok_or(StoreRejection::NodeNotFound)?
            .clone();
        let mut updated = drawing.clone();
        let active_alloc = working_alloc.as_mut().unwrap_or(alloc);
        if let Some(new_rid) = new_rid_opt {
            updated = ensure_drawing_ns_bindings(
                &working_part,
                rewrite_blips_with_embed(&updated, new_rid, &rels_builder),
                &rels_builder,
            );
        }
        if *reset_crop {
            updated = update_blip_fill_crop(
                &updated,
                DrawingCrop {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                },
                active_alloc,
            );
        }
        if !Arc::ptr_eq(&updated, &drawing) {
            working_part =
                replace_element_in_part(&working_part, &working_index, *drawing_id, updated)?;
            working_index = PartIndex::build(&working_part);
            xml_changed = true;
        }
        if part_id == target_part {
            part_dirty.push(*drawing_id);
        }
    }

    if xml_changed {
        if part_id == target_part {
            commit_part_to_package(pkg, index, working_part);
        } else {
            Arc::make_mut(&mut pkg.parts).insert(part_id.clone(), working_part);
        }
    }
    Ok((part_dirty, xml_changed))
}

fn apply_compress_drawing_images(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    targets: &[CompressedImageTarget],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if targets.is_empty() {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::TextLocal,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }

    let validated = validate_compress_targets(pkg, index, target_part, targets)?;
    let usage_counts = collect_media_usage_counts(pkg);
    let in_place_eligible = compute_in_place_eligible_media(pkg, &validated, &usage_counts);

    let mut touched_parts = Vec::new();
    let mut dirty_nodes = Vec::new();
    let mut written_in_place = BTreeSet::new();
    let mut new_media_cache: BTreeMap<(PartId, &'static str, Vec<u8>), String> = BTreeMap::new();
    let mut replaced_rels: Vec<(PartId, String)> = Vec::new();
    let mut by_part: BTreeMap<PartId, Vec<(NodeId, Option<String>, bool)>> = BTreeMap::new();

    for item in &validated {
        let new_rid_opt = if in_place_eligible.contains(&item.old_media_id) {
            if written_in_place.insert(item.old_media_id.clone()) {
                ensure_raw_part(
                    pkg,
                    item.old_media_id.clone(),
                    item.canonical_mime,
                    item.bytes.to_vec(),
                )
                .map_err(map_store_err)?;
                push_unique_part(&mut touched_parts, item.old_media_id.clone());
            }
            None
        } else {
            let cache_key = (
                item.part_id.clone(),
                item.canonical_mime,
                item.bytes.to_vec(),
            );
            let new_rid = if let Some(cached_rid) = new_media_cache.get(&cache_key) {
                cached_rid.clone()
            } else {
                let media_id = allocate_media_part_id(pkg, item.ext)?;
                let rel_target = relative_media_target(&item.part_id, &media_id);
                ensure_raw_part(
                    pkg,
                    media_id.clone(),
                    item.canonical_mime,
                    item.bytes.to_vec(),
                )
                .map_err(map_store_err)?;
                let rid = add_relationship(
                    pkg,
                    Some(&item.part_id),
                    REL_TYPE_IMAGE,
                    &rel_target,
                    TargetMode::Internal,
                )
                .map_err(map_store_err)?;
                push_unique_part(&mut touched_parts, media_id);
                if let Ok(rels_part) = rels_part_for(Some(&item.part_id)) {
                    push_unique_part(&mut touched_parts, rels_part);
                }
                new_media_cache.insert(cache_key, rid.clone());
                rid
            };
            replaced_rels.push((item.part_id.clone(), item.old_rid.clone()));
            Some(new_rid)
        };
        by_part.entry(item.part_id.clone()).or_default().push((
            item.drawing_id,
            new_rid_opt,
            item.reset_crop,
        ));
    }

    for (part_id, edits) in &by_part {
        let (part_dirty, xml_changed) =
            apply_part_compress_edits(pkg, index, target_part, part_id, edits, alloc)?;
        dirty_nodes.extend(part_dirty);
        if xml_changed {
            push_unique_part(&mut touched_parts, part_id.clone());
        }
    }

    for (part_id, old_rid) in replaced_rels {
        if let Some(updated_part) = pkg.part(&part_id).cloned() {
            gc_removed_drawing_rel(pkg, &updated_part, &part_id, &old_rid, &mut touched_parts)?;
        }
    }

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn wps_elem(
    alloc: &mut NodeIdAllocator,
    local: &str,
    attrs: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::Wps,
        namespace: XmlNamespace::Wps,
        local_name: Arc::from(local),
        meta: None,
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

fn ensure_shape_ns_bindings(part: &OoxmlPart, drawing: Arc<OoxmlElement>) -> Arc<OoxmlElement> {
    ensure_ns_bindings_if_absent(
        part,
        drawing,
        &[
            ("wp", XmlNamespace::Wp),
            ("a", XmlNamespace::DrawingMl),
            ("wps", XmlNamespace::Wps),
        ],
    )
}

fn normalize_rgb_hex(raw: &str) -> Result<String, StoreRejection> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(StoreRejection::InvalidArgs(format!(
            "invalid 6-digit RGB hex color `{raw}`"
        )));
    }
    Ok(hex.to_ascii_uppercase())
}

fn validate_insets(insets: ShapeTextInsets) -> Result<(), StoreRejection> {
    for (name, val) in [
        ("left_emu", insets.left_emu),
        ("top_emu", insets.top_emu),
        ("right_emu", insets.right_emu),
        ("bottom_emu", insets.bottom_emu),
    ] {
        if !(0..=ST_POSITIVE_COORDINATE_MAX).contains(&val) {
            return Err(StoreRejection::InvalidArgs(format!(
                "text inset {name} ({val}) must be in 0..={ST_POSITIVE_COORDINATE_MAX}"
            )));
        }
    }
    Ok(())
}

fn validate_stroke_width_emu(w: i64) -> Result<(), StoreRejection> {
    if !(0..=ST_POSITIVE_COORDINATE_MAX).contains(&w) {
        return Err(StoreRejection::InvalidArgs(format!(
            "stroke_width_emu ({w}) must be in 0..={ST_POSITIVE_COORDINATE_MAX}"
        )));
    }
    Ok(())
}

fn build_shape_fill_node(fill_hex: Option<&str>, alloc: &mut NodeIdAllocator) -> OoxmlNode {
    match fill_hex {
        Some(hex) => {
            let srgb = a_elem(
                alloc,
                NodeKind::Generic,
                "srgbClr",
                vec![unprefixed_attr("val", hex)],
                Vec::new(),
            );
            OoxmlNode::Element(a_elem(
                alloc,
                NodeKind::Generic,
                "solidFill",
                Vec::new(),
                vec![OoxmlNode::Element(srgb)],
            ))
        }
        None => OoxmlNode::Element(a_elem(
            alloc,
            NodeKind::Generic,
            "noFill",
            Vec::new(),
            Vec::new(),
        )),
    }
}

fn validate_line_end_type(kind: Option<&str>) -> Result<(), StoreRejection> {
    let Some(val) = kind else {
        return Ok(());
    };
    if matches!(
        val,
        "none" | "triangle" | "stealth" | "diamond" | "oval" | "arrow"
    ) {
        Ok(())
    } else {
        Err(StoreRejection::InvalidArgs(format!(
            "unsupported line end arrow type `{val}`"
        )))
    }
}

fn build_shape_ln_node(
    stroke_hex: Option<&str>,
    stroke_width_emu: i64,
    stroke_dash: ShapeStrokeDash,
    head_end: Option<&str>,
    tail_end: Option<&str>,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let Some(hex) = stroke_hex else {
        let no_fill = a_elem(alloc, NodeKind::Generic, "noFill", Vec::new(), Vec::new());
        return OoxmlNode::Element(a_elem(
            alloc,
            NodeKind::Generic,
            "ln",
            Vec::new(),
            vec![OoxmlNode::Element(no_fill)],
        ));
    };
    let srgb = a_elem(
        alloc,
        NodeKind::Generic,
        "srgbClr",
        vec![unprefixed_attr("val", hex)],
        Vec::new(),
    );
    let solid = a_elem(
        alloc,
        NodeKind::Generic,
        "solidFill",
        Vec::new(),
        vec![OoxmlNode::Element(srgb)],
    );
    let dash = a_elem(
        alloc,
        NodeKind::Generic,
        "prstDash",
        vec![unprefixed_attr("val", stroke_dash.as_prst_str())],
        Vec::new(),
    );
    let mut children = vec![OoxmlNode::Element(solid), OoxmlNode::Element(dash)];
    if let Some(head) = head_end {
        children.push(OoxmlNode::Element(a_elem(
            alloc,
            NodeKind::Generic,
            "headEnd",
            vec![unprefixed_attr("type", head)],
            Vec::new(),
        )));
    }
    if let Some(tail) = tail_end {
        children.push(OoxmlNode::Element(a_elem(
            alloc,
            NodeKind::Generic,
            "tailEnd",
            vec![unprefixed_attr("type", tail)],
            Vec::new(),
        )));
    }
    let mut attrs = Vec::new();
    if stroke_width_emu > 0 {
        attrs.push(unprefixed_attr("w", stroke_width_emu.to_string()));
    }
    OoxmlNode::Element(a_elem(alloc, NodeKind::Generic, "ln", attrs, children))
}

fn build_txbx_content_paragraphs(
    text: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let lines: Vec<&str> = if text.is_empty() {
        vec![""]
    } else {
        text.split('\n').collect()
    };
    lines
        .into_iter()
        .map(|line| {
            let line_clean = line.strip_suffix('\r').unwrap_or(line);
            if line_clean.is_empty() {
                return OoxmlNode::Element(builder.elem(
                    alloc.alloc(),
                    NodeKind::Paragraph,
                    "p",
                    Vec::new(),
                    Vec::new(),
                ));
            }
            let text_leaf = Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: line_clean.into(),
            });
            let t_attrs = if line_clean.starts_with(' ') || line_clean.ends_with(' ') {
                vec![OoxmlAttribute::new(
                    XmlNamespace::Xml,
                    "space",
                    Some(Arc::from("xml")),
                    "preserve",
                )]
            } else {
                Vec::new()
            };
            let t_el = builder.elem(
                alloc.alloc(),
                NodeKind::Text,
                "t",
                t_attrs,
                vec![OoxmlNode::Text(text_leaf)],
            );
            let run = builder.elem(
                alloc.alloc(),
                NodeKind::Run,
                "r",
                Vec::new(),
                vec![OoxmlNode::Element(t_el)],
            );
            OoxmlNode::Element(builder.elem(
                alloc.alloc(),
                NodeKind::Paragraph,
                "p",
                Vec::new(),
                vec![OoxmlNode::Element(run)],
            ))
        })
        .collect()
}

fn build_txbx_content_elem(
    text: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let paras = build_txbx_content_paragraphs(text, builder, alloc);
    builder.generic_wml(alloc.alloc(), "txbxContent", Vec::new(), paras)
}

fn build_body_pr_attrs(
    vertical_anchor: ShapeVerticalAnchor,
    insets: ShapeTextInsets,
) -> Vec<OoxmlAttribute> {
    vec![
        unprefixed_attr("lIns", insets.left_emu.to_string()),
        unprefixed_attr("tIns", insets.top_emu.to_string()),
        unprefixed_attr("rIns", insets.right_emu.to_string()),
        unprefixed_attr("bIns", insets.bottom_emu.to_string()),
        unprefixed_attr("anchor", vertical_anchor.as_wml_str()),
    ]
}

fn build_shape_graphic_subtree(
    spec: &ShapeInsertSpec,
    fill_hex: Option<&str>,
    stroke_hex: Option<&str>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let has_txbx = spec.is_textbox || spec.body_text.is_some();
    let cnv_attrs = if has_txbx {
        vec![unprefixed_attr("txBox", "1")]
    } else {
        Vec::new()
    };
    let cnv_sp_pr = wps_elem(alloc, "cNvSpPr", cnv_attrs, Vec::new());

    let off = a_elem(
        alloc,
        NodeKind::Generic,
        "off",
        vec![unprefixed_attr("x", "0"), unprefixed_attr("y", "0")],
        Vec::new(),
    );
    let ext = a_elem(
        alloc,
        NodeKind::Generic,
        "ext",
        vec![
            unprefixed_attr("cx", spec.width_emu.to_string()),
            unprefixed_attr("cy", spec.height_emu.to_string()),
        ],
        Vec::new(),
    );
    let xfrm = a_elem(
        alloc,
        NodeKind::Generic,
        "xfrm",
        Vec::new(),
        vec![OoxmlNode::Element(off), OoxmlNode::Element(ext)],
    );
    let av_lst = a_elem(alloc, NodeKind::Generic, "avLst", Vec::new(), Vec::new());
    let prst_geom = a_elem(
        alloc,
        NodeKind::Generic,
        "prstGeom",
        vec![unprefixed_attr("prst", spec.preset.as_prst_str())],
        vec![OoxmlNode::Element(av_lst)],
    );
    let fill_node = build_shape_fill_node(fill_hex, alloc);
    let ln_node = build_shape_ln_node(
        stroke_hex,
        spec.stroke_width_emu,
        spec.stroke_dash,
        spec.head_end.as_deref(),
        spec.tail_end.as_deref(),
        alloc,
    );
    let sp_pr = wps_elem(
        alloc,
        "spPr",
        Vec::new(),
        vec![
            OoxmlNode::Element(xfrm),
            OoxmlNode::Element(prst_geom),
            fill_node,
            ln_node,
        ],
    );

    let mut wsp_children = vec![OoxmlNode::Element(cnv_sp_pr), OoxmlNode::Element(sp_pr)];
    if has_txbx {
        let content =
            build_txbx_content_elem(spec.body_text.as_deref().unwrap_or(""), builder, alloc);
        let txbx = wps_elem(alloc, "txbx", Vec::new(), vec![OoxmlNode::Element(content)]);
        wsp_children.push(OoxmlNode::Element(txbx));
    }
    let insets = spec.text_insets.unwrap_or_default();
    let body_pr = wps_elem(
        alloc,
        "bodyPr",
        build_body_pr_attrs(spec.vertical_anchor, insets),
        Vec::new(),
    );
    wsp_children.push(OoxmlNode::Element(body_pr));

    let wsp = wps_elem(alloc, "wsp", Vec::new(), wsp_children);
    let graphic_data = a_elem(
        alloc,
        NodeKind::Generic,
        "graphicData",
        vec![unprefixed_attr("uri", WPS_NS)],
        vec![OoxmlNode::Element(wsp)],
    );
    a_elem(
        alloc,
        NodeKind::DrawingGraphic,
        "graphic",
        Vec::new(),
        vec![OoxmlNode::Element(graphic_data)],
    )
}

struct ShapeInsertArgs<'a> {
    paragraph_id: NodeId,
    offset: usize,
    spec: &'a ShapeInsertSpec,
    anchor: Option<&'a DrawingAnchorSpec>,
}

fn apply_insert_shape(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &ShapeInsertArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let ShapeInsertArgs {
        paragraph_id,
        offset,
        spec,
        anchor,
    } = *args;
    validate_emu_dimensions(spec.width_emu, spec.height_emu)?;
    validate_non_empty_xml("shape name", &spec.name)?;
    if let Some(alt) = spec.alt_text.as_deref()
        && !is_valid_xml_text(alt)
    {
        return Err(StoreRejection::InvalidArgs(
            "shape alt_text contains invalid XML 1.0 characters".to_owned(),
        ));
    }
    if let Some(txt) = spec.body_text.as_deref()
        && !is_valid_xml_text(txt)
    {
        return Err(StoreRejection::InvalidArgs(
            "shape body_text contains invalid XML 1.0 characters".to_owned(),
        ));
    }
    validate_stroke_width_emu(spec.stroke_width_emu)?;
    validate_line_end_type(spec.head_end.as_deref())?;
    validate_line_end_type(spec.tail_end.as_deref())?;
    if let Some(insets) = spec.text_insets {
        validate_insets(insets)?;
    }
    let fill_hex = spec
        .fill_hex
        .as_deref()
        .map(normalize_rgb_hex)
        .transpose()?;
    let stroke_hex = spec
        .stroke_hex
        .as_deref()
        .map(normalize_rgb_hex)
        .transpose()?;
    if let Some(anc) = anchor {
        validate_position_spec(anc.position)?;
        validate_wrap_spec(&anc.wrap, false)?;
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para =
        require_paragraph_editable(&part, index, paragraph_id, offset, offset, true)?.clone();
    let builder = WmlBuilder::for_part(&part);
    let doc_pr_id = allocate_unique_doc_pr_id(&part);
    let extent = wp_elem(
        alloc,
        NodeKind::DrawingExtent,
        "extent",
        vec![
            unprefixed_attr("cx", spec.width_emu.to_string()),
            unprefixed_attr("cy", spec.height_emu.to_string()),
        ],
        Vec::new(),
    );
    let doc_pr = build_doc_pr(doc_pr_id, &spec.name, spec.alt_text.as_deref(), alloc);
    let graphic = build_shape_graphic_subtree(
        spec,
        fill_hex.as_deref(),
        stroke_hex.as_deref(),
        &builder,
        alloc,
    );
    let container = match anchor {
        Some(anc) => build_anchor_container(anc, extent, None, doc_pr, None, graphic, alloc),
        None => wp_elem(
            alloc,
            NodeKind::InlineDrawing,
            "inline",
            vec![
                unprefixed_attr("distT", "0"),
                unprefixed_attr("distB", "0"),
                unprefixed_attr("distL", "0"),
                unprefixed_attr("distR", "0"),
            ],
            vec![
                OoxmlNode::Element(extent),
                OoxmlNode::Element(doc_pr),
                OoxmlNode::Element(graphic),
            ],
        ),
    };
    let drawing_id = alloc.alloc();
    let drawing = ensure_shape_ns_bindings(
        &part,
        builder.elem(
            drawing_id,
            NodeKind::Drawing,
            "drawing",
            Vec::new(),
            vec![OoxmlNode::Element(container)],
        ),
    );
    let run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(drawing)],
    );
    let updated_para = insert_inline_nodes_at_offset(
        &para,
        offset,
        vec![OoxmlNode::Element(run)],
        InlineInsertOptions {
            allow_inside_hyperlink: true,
            allow_inside_sdt: true,
        },
        &builder,
        alloc,
    )?;
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![paragraph_id],
        created_nodes: vec![drawing_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn find_first_wsp(elem: &OoxmlElement) -> Option<&OoxmlElement> {
    let mut stack = vec![elem];
    while let Some(cur) = stack.pop() {
        if cur.namespace == XmlNamespace::Wps && cur.local_name.as_ref() == "wsp" {
            return Some(cur);
        }
        for child in cur.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    None
}

fn find_direct_child<'a>(
    elem: &'a OoxmlElement,
    ns: &XmlNamespace,
    local: &str,
) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.namespace == *ns && e.local_name.as_ref() == local)
        .map(Arc::as_ref)
}

fn rewrite_wsp_in_drawing(
    elem: &Arc<OoxmlElement>,
    f: &mut dyn FnMut(&Arc<OoxmlElement>) -> Arc<OoxmlElement>,
) -> (Arc<OoxmlElement>, bool) {
    if elem.namespace == XmlNamespace::Wps && elem.local_name.as_ref() == "wsp" {
        return (f(elem), true);
    }
    let mut found = false;
    let mut changed = false;
    let next: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| {
            if let Some(ce) = c.as_element() {
                let (updated, child_found) = rewrite_wsp_in_drawing(ce, f);
                if child_found {
                    found = true;
                }
                if !Arc::ptr_eq(&updated, ce) {
                    changed = true;
                }
                OoxmlNode::Element(updated)
            } else {
                c.clone()
            }
        })
        .collect();
    if changed {
        (elem.with_children(next), found)
    } else {
        (Arc::clone(elem), found)
    }
}

struct ShapeStylePatch<'a> {
    preset: Option<ShapePresetKind>,
    fill_hex: Option<&'a Option<String>>,
    stroke_hex: Option<&'a Option<String>>,
    stroke_width_emu: Option<i64>,
    stroke_dash: Option<ShapeStrokeDash>,
}

fn update_sp_pr_style(
    sp_pr: &Arc<OoxmlElement>,
    patch: &ShapeStylePatch<'_>,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut children = sp_pr.children.to_vec();
    if let Some(prst) = patch.preset {
        update_sp_pr_preset(&mut children, prst, alloc);
    }
    if let Some(fill_opt) = patch.fill_hex {
        update_sp_pr_fill(&mut children, fill_opt.as_deref(), alloc);
    }
    if patch.stroke_hex.is_some() || patch.stroke_width_emu.is_some() || patch.stroke_dash.is_some()
    {
        update_sp_pr_ln(
            &mut children,
            patch.stroke_hex,
            patch.stroke_width_emu,
            patch.stroke_dash,
            alloc,
        );
    }
    sp_pr.with_children(children)
}

fn update_sp_pr_preset(
    children: &mut Vec<OoxmlNode>,
    preset: ShapePresetKind,
    alloc: &mut NodeIdAllocator,
) {
    let pos = children
        .iter()
        .position(|c| c.as_element().is_some_and(|e| is_dml_named(e, "prstGeom")));
    if let Some(idx) = pos
        && let Some(pg) = children[idx].as_element()
    {
        let attrs = upsert_unprefixed_attr(&pg.attributes, "prst", preset.as_prst_str().to_owned());
        children[idx] = OoxmlNode::Element(pg.with_attributes(attrs));
    } else {
        let av_lst = a_elem(alloc, NodeKind::Generic, "avLst", Vec::new(), Vec::new());
        let pg = a_elem(
            alloc,
            NodeKind::Generic,
            "prstGeom",
            vec![unprefixed_attr("prst", preset.as_prst_str())],
            vec![OoxmlNode::Element(av_lst)],
        );
        let insert_at = children
            .iter()
            .position(|c| c.as_element().is_some_and(|e| is_dml_named(e, "xfrm")))
            .map_or(0, |i| i + 1);
        children.insert(insert_at, OoxmlNode::Element(pg));
    }
}

fn update_sp_pr_fill(
    children: &mut Vec<OoxmlNode>,
    fill_hex: Option<&str>,
    alloc: &mut NodeIdAllocator,
) {
    children.retain(|c| {
        c.as_element()
            .is_none_or(|e| !(is_dml_named(e, "solidFill") || is_dml_named(e, "noFill")))
    });
    let insert_at = children
        .iter()
        .position(|c| c.as_element().is_some_and(|e| is_dml_named(e, "ln")))
        .unwrap_or(children.len());
    children.insert(insert_at, build_shape_fill_node(fill_hex, alloc));
}

fn update_sp_pr_ln(
    children: &mut Vec<OoxmlNode>,
    stroke_hex: Option<&Option<String>>,
    stroke_width_emu: Option<i64>,
    stroke_dash: Option<ShapeStrokeDash>,
    alloc: &mut NodeIdAllocator,
) {
    let ln_pos = children
        .iter()
        .position(|c| c.as_element().is_some_and(|e| is_dml_named(e, "ln")));
    if let Some(None) = stroke_hex {
        let no_fill = a_elem(alloc, NodeKind::Generic, "noFill", Vec::new(), Vec::new());
        let ln = a_elem(
            alloc,
            NodeKind::Generic,
            "ln",
            Vec::new(),
            vec![OoxmlNode::Element(no_fill)],
        );
        if let Some(idx) = ln_pos {
            children[idx] = OoxmlNode::Element(ln);
        } else {
            children.push(OoxmlNode::Element(ln));
        }
        return;
    }

    let existing_ln = ln_pos.and_then(|i| children[i].as_element().cloned());
    let mut ln_attrs = existing_ln
        .as_ref()
        .map_or_else(Vec::new, |e| e.attributes.to_vec());
    if let Some(w) = stroke_width_emu {
        if w > 0 {
            ln_attrs = upsert_unprefixed_attr(&ln_attrs, "w", w.to_string());
        } else {
            ln_attrs = remove_unprefixed_attr(&ln_attrs, "w");
        }
    }
    let mut ln_ch = existing_ln
        .as_ref()
        .map_or_else(Vec::new, |e| e.children.to_vec());
    if let Some(Some(hex)) = stroke_hex {
        ln_ch.retain(|c| {
            c.as_element()
                .is_none_or(|e| !(is_dml_named(e, "solidFill") || is_dml_named(e, "noFill")))
        });
        ln_ch.insert(0, build_shape_fill_node(Some(hex), alloc));
    }
    if let Some(dash) = stroke_dash {
        ln_ch.retain(|c| c.as_element().is_none_or(|e| !is_dml_named(e, "prstDash")));
        let dash_el = a_elem(
            alloc,
            NodeKind::Generic,
            "prstDash",
            vec![unprefixed_attr("val", dash.as_prst_str())],
            Vec::new(),
        );
        let pos = ln_ch
            .iter()
            .position(|c| c.as_element().is_some_and(|e| is_dml_named(e, "solidFill")))
            .map_or(0, |i| i + 1);
        ln_ch.insert(pos, OoxmlNode::Element(dash_el));
    }
    let updated_ln = match existing_ln {
        Some(prev) => prev.with_attributes(ln_attrs).with_children(ln_ch),
        None => a_elem(alloc, NodeKind::Generic, "ln", ln_attrs, ln_ch),
    };
    if let Some(idx) = ln_pos {
        children[idx] = OoxmlNode::Element(updated_ln);
    } else {
        children.push(OoxmlNode::Element(updated_ln));
    }
}

fn update_wsp_body_pr(
    children: &mut Vec<OoxmlNode>,
    vertical_anchor: Option<ShapeVerticalAnchor>,
    text_insets: Option<ShapeTextInsets>,
    alloc: &mut NodeIdAllocator,
) {
    let pos = children.iter().position(|c| {
        c.as_element()
            .is_some_and(|e| e.namespace == XmlNamespace::Wps && e.local_name.as_ref() == "bodyPr")
    });
    let mut attrs = pos
        .and_then(|i| children[i].as_element())
        .map_or_else(Vec::new, |e| e.attributes.to_vec());
    if let Some(anchor) = vertical_anchor {
        attrs = upsert_unprefixed_attr(&attrs, "anchor", anchor.as_wml_str().to_owned());
    }
    if let Some(ins) = text_insets {
        attrs = upsert_unprefixed_attr(&attrs, "lIns", ins.left_emu.to_string());
        attrs = upsert_unprefixed_attr(&attrs, "tIns", ins.top_emu.to_string());
        attrs = upsert_unprefixed_attr(&attrs, "rIns", ins.right_emu.to_string());
        attrs = upsert_unprefixed_attr(&attrs, "bIns", ins.bottom_emu.to_string());
    }
    if let Some(idx) = pos
        && let Some(bp) = children[idx].as_element()
    {
        children[idx] = OoxmlNode::Element(bp.with_attributes(attrs));
    } else {
        children.push(OoxmlNode::Element(wps_elem(
            alloc,
            "bodyPr",
            attrs,
            Vec::new(),
        )));
    }
}

fn replace_wsp_txbx_text(
    children: &mut Vec<OoxmlNode>,
    text: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    let paras = build_txbx_content_paragraphs(text, builder, alloc);
    let txbx_pos = children.iter().position(|c| {
        c.as_element()
            .is_some_and(|e| e.namespace == XmlNamespace::Wps && e.local_name.as_ref() == "txbx")
    });
    if let Some(idx) = txbx_pos
        && let Some(txbx) = children[idx].as_element()
    {
        let mut t_ch = txbx.children.to_vec();
        if let Some(c_idx) = t_ch
            .iter()
            .position(|c| c.as_element().is_some_and(|e| e.is_wml("txbxContent")))
            && let Some(content) = t_ch[c_idx].as_element()
        {
            t_ch[c_idx] = OoxmlNode::Element(content.with_children(paras));
        } else {
            t_ch.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "txbxContent",
                Vec::new(),
                paras,
            )));
        }
        children[idx] = OoxmlNode::Element(txbx.with_children(t_ch));
    } else {
        let content = builder.generic_wml(alloc.alloc(), "txbxContent", Vec::new(), paras);
        let txbx = wps_elem(alloc, "txbx", Vec::new(), vec![OoxmlNode::Element(content)]);
        let insert_at = children
            .iter()
            .position(|c| {
                c.as_element().is_some_and(|e| {
                    e.namespace == XmlNamespace::Wps && e.local_name.as_ref() == "bodyPr"
                })
            })
            .unwrap_or(children.len());
        children.insert(insert_at, OoxmlNode::Element(txbx));
    }
    set_cnv_sp_pr_txbox(children, true, alloc);
}

fn set_cnv_sp_pr_txbox(children: &mut Vec<OoxmlNode>, is_txbx: bool, alloc: &mut NodeIdAllocator) {
    let pos = children.iter().position(|c| {
        c.as_element()
            .is_some_and(|e| e.namespace == XmlNamespace::Wps && e.local_name.as_ref() == "cNvSpPr")
    });
    if let Some(idx) = pos
        && let Some(el) = children[idx].as_element()
    {
        let attrs = if is_txbx {
            upsert_unprefixed_attr(&el.attributes, "txBox", "1".to_owned())
        } else {
            remove_unprefixed_attr(&el.attributes, "txBox")
        };
        children[idx] = OoxmlNode::Element(el.with_attributes(attrs));
    } else if is_txbx {
        children.insert(
            0,
            OoxmlNode::Element(wps_elem(
                alloc,
                "cNvSpPr",
                vec![unprefixed_attr("txBox", "1")],
                Vec::new(),
            )),
        );
    }
}

struct ValidatedShapeColors {
    fill_hex: Option<Option<String>>,
    stroke_hex: Option<Option<String>>,
}

fn validate_shape_update(update: &ShapeUpdateSpec) -> Result<ValidatedShapeColors, StoreRejection> {
    if let Some(w) = update.stroke_width_emu {
        validate_stroke_width_emu(w)?;
    }
    if let Some(insets) = update.text_insets {
        validate_insets(insets)?;
    }
    if let Some(txt) = update.body_text.as_deref()
        && !is_valid_xml_text(txt)
    {
        return Err(StoreRejection::InvalidArgs(
            "shape body_text contains invalid XML 1.0 characters".to_owned(),
        ));
    }
    let fill_hex = match &update.fill_hex {
        None => None,
        Some(None) => Some(None),
        Some(Some(raw)) => Some(Some(normalize_rgb_hex(raw)?)),
    };
    let stroke_hex = match &update.stroke_hex {
        None => None,
        Some(None) => Some(None),
        Some(Some(raw)) => Some(Some(normalize_rgb_hex(raw)?)),
    };
    Ok(ValidatedShapeColors {
        fill_hex,
        stroke_hex,
    })
}

fn apply_update_shape_style(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    drawing_id: NodeId,
    update: &ShapeUpdateSpec,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let ValidatedShapeColors {
        fill_hex,
        stroke_hex,
    } = validate_shape_update(update)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_drawing(&part, index, drawing_id)?;
    let Some(wsp) = find_first_wsp(&drawing) else {
        return Err(StoreRejection::InvalidOperation(
            "drawing does not contain a <wps:wsp> shape".to_owned(),
        ));
    };
    let linked_head_id = find_direct_child(wsp, &XmlNamespace::Wps, "linkedTxbx")
        .and_then(|el| parse_u32_attr(el, "id"))
        .and_then(|chain_id| collect_txbx_graph(&part).heads.get(&chain_id).copied());

    let builder = WmlBuilder::for_part(&part);
    let mut dirty_nodes = vec![drawing_id];
    let local_body_text = if linked_head_id.is_some() {
        None
    } else {
        update.body_text.as_deref()
    };

    let (updated_drawing, _) = rewrite_wsp_in_drawing(&drawing, &mut |wsp_el| {
        let mut ch = wsp_el.children.to_vec();
        if (update.preset.is_some()
            || fill_hex.is_some()
            || stroke_hex.is_some()
            || update.stroke_width_emu.is_some()
            || update.stroke_dash.is_some())
            && let Some(sp_idx) = ch.iter().position(|c| {
                c.as_element().is_some_and(|e| {
                    e.namespace == XmlNamespace::Wps && e.local_name.as_ref() == "spPr"
                })
            })
            && let Some(sp_pr) = ch[sp_idx].as_element()
        {
            ch[sp_idx] = OoxmlNode::Element(update_sp_pr_style(
                sp_pr,
                &ShapeStylePatch {
                    preset: update.preset,
                    fill_hex: fill_hex.as_ref(),
                    stroke_hex: stroke_hex.as_ref(),
                    stroke_width_emu: update.stroke_width_emu,
                    stroke_dash: update.stroke_dash,
                },
                alloc,
            ));
        }
        if let Some(text) = local_body_text {
            replace_wsp_txbx_text(&mut ch, text, &builder, alloc);
        }
        if update.vertical_anchor.is_some() || update.text_insets.is_some() {
            update_wsp_body_pr(&mut ch, update.vertical_anchor, update.text_insets, alloc);
        }
        wsp_el.with_children(ch)
    });

    let mut working_part = replace_element_in_part(
        &part,
        index,
        drawing_id,
        ensure_shape_ns_bindings(&part, updated_drawing),
    )?;
    if let (Some(head_id), Some(text)) = (linked_head_id, update.body_text.as_deref()) {
        let tmp_idx = PartIndex::build(&working_part);
        let head_drawing = require_editable_drawing(&working_part, &tmp_idx, head_id)?;
        let (updated_head, _) = rewrite_wsp_in_drawing(&head_drawing, &mut |wsp_el| {
            let mut ch = wsp_el.children.to_vec();
            replace_wsp_txbx_text(&mut ch, text, &builder, alloc);
            wsp_el.with_children(ch)
        });
        working_part = replace_element_in_part(&working_part, &tmp_idx, head_id, updated_head)?;
        dirty_nodes.push(head_id);
    }

    commit_part_to_package(pkg, index, working_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn parse_u32_attr(elem: &OoxmlElement, name: &str) -> Option<u32> {
    let raw = elem.attr(&XmlNamespace::None, name)?.trim();
    parse_i64_bytes(raw.as_bytes()).and_then(|v| u32::try_from(v).ok())
}

#[derive(Default)]
struct TxbxChainGraph {
    heads: BTreeMap<u32, NodeId>,
    followers: BTreeMap<u32, Vec<(u32, NodeId)>>,
    used_ids: BTreeSet<u32>,
}

fn collect_txbx_graph(part: &OoxmlPart) -> TxbxChainGraph {
    let mut graph = TxbxChainGraph::default();
    let mut stack = vec![part.root.as_ref()];
    while let Some(elem) = stack.pop() {
        if elem.kind == NodeKind::Drawing
            && let Some(wsp) = find_first_wsp(elem)
        {
            if let Some(txbx) = find_direct_child(wsp, &XmlNamespace::Wps, "txbx")
                && let Some(id) = parse_u32_attr(txbx, "id")
            {
                graph.heads.entry(id).or_insert(elem.id);
                graph.used_ids.insert(id);
            }
            if let Some(linked) = find_direct_child(wsp, &XmlNamespace::Wps, "linkedTxbx")
                && let Some(id) = parse_u32_attr(linked, "id")
            {
                let seq = parse_u32_attr(linked, "seq").unwrap_or(1);
                graph.followers.entry(id).or_default().push((seq, elem.id));
                graph.used_ids.insert(id);
            }
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    for list in graph.followers.values_mut() {
        list.sort_by_key(|&(seq, nid)| (seq, nid.0));
    }
    graph
}

fn allocate_unique_txbx_id(used: &BTreeSet<u32>) -> u32 {
    let mut cand = 1u32;
    while used.contains(&cand) {
        cand = cand.saturating_add(1);
    }
    cand
}

fn is_empty_placeholder_paragraph(node: &OoxmlNode) -> bool {
    let Some(p) = node.as_element().filter(|e| e.is_wml("p")) else {
        return false;
    };
    !p.children.iter().any(|c| match c {
        OoxmlNode::Text(t) => !t.value.is_empty(),
        OoxmlNode::Element(ce) => !is_ppr(ce),
    })
}

fn extract_txbx_paragraphs(wsp: &OoxmlElement) -> Vec<OoxmlNode> {
    let Some(txbx) = find_direct_child(wsp, &XmlNamespace::Wps, "txbx") else {
        return Vec::new();
    };
    let Some(content) = find_direct_child(txbx, &XmlNamespace::Wml, "txbxContent") else {
        return Vec::new();
    };
    content
        .children
        .iter()
        .filter(|c| c.as_element().is_some_and(|e| e.is_wml("p")))
        .cloned()
        .collect()
}

fn merge_txbx_paragraphs_onto_head(
    wsp_children: &mut Vec<OoxmlNode>,
    chain_id: u32,
    extra_paras: &[OoxmlNode],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    let cloned_extra: Vec<OoxmlNode> =
        if extra_paras.len() == 1 && is_empty_placeholder_paragraph(&extra_paras[0]) {
            Vec::new()
        } else {
            extra_paras
                .iter()
                .filter_map(OoxmlNode::as_element)
                .map(|e| OoxmlNode::Element(clone_subtree_fresh_ids(e, alloc)))
                .collect()
        };

    let txbx_pos = wsp_children.iter().position(|c| {
        c.as_element()
            .is_some_and(|e| e.namespace == XmlNamespace::Wps && e.local_name.as_ref() == "txbx")
    });
    if let Some(idx) = txbx_pos
        && let Some(txbx) = wsp_children[idx].as_element()
    {
        let attrs = upsert_unprefixed_attr(&txbx.attributes, "id", chain_id.to_string());
        let mut t_ch = txbx.children.to_vec();
        if let Some(c_idx) = t_ch
            .iter()
            .position(|c| c.as_element().is_some_and(|e| e.is_wml("txbxContent")))
            && let Some(content) = t_ch[c_idx].as_element()
        {
            let mut next_paras = content.children.to_vec();
            if !cloned_extra.is_empty() {
                if next_paras.len() == 1 && is_empty_placeholder_paragraph(&next_paras[0]) {
                    next_paras = cloned_extra;
                } else {
                    next_paras.extend(cloned_extra);
                }
            }
            if next_paras.is_empty() {
                next_paras = build_txbx_content_paragraphs("", builder, alloc);
            }
            t_ch[c_idx] = OoxmlNode::Element(content.with_children(next_paras));
        } else {
            let paras = if cloned_extra.is_empty() {
                build_txbx_content_paragraphs("", builder, alloc)
            } else {
                cloned_extra
            };
            t_ch.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "txbxContent",
                Vec::new(),
                paras,
            )));
        }
        wsp_children[idx] = OoxmlNode::Element(txbx.with_attributes(attrs).with_children(t_ch));
    } else {
        let paras = if cloned_extra.is_empty() {
            build_txbx_content_paragraphs("", builder, alloc)
        } else {
            cloned_extra
        };
        let content = builder.generic_wml(alloc.alloc(), "txbxContent", Vec::new(), paras);
        let txbx = wps_elem(
            alloc,
            "txbx",
            vec![unprefixed_attr("id", chain_id.to_string())],
            vec![OoxmlNode::Element(content)],
        );
        let insert_at = wsp_children
            .iter()
            .position(|c| {
                c.as_element().is_some_and(|e| {
                    e.namespace == XmlNamespace::Wps && e.local_name.as_ref() == "bodyPr"
                })
            })
            .unwrap_or(wsp_children.len());
        wsp_children.insert(insert_at, OoxmlNode::Element(txbx));
    }
    set_cnv_sp_pr_txbox(wsp_children, true, alloc);
}

fn replace_txbx_with_linked(
    wsp_children: &mut Vec<OoxmlNode>,
    chain_id: u32,
    seq: u32,
    alloc: &mut NodeIdAllocator,
) {
    wsp_children.retain(|c| {
        c.as_element().is_none_or(|e| {
            !(e.namespace == XmlNamespace::Wps
                && matches!(e.local_name.as_ref(), "txbx" | "linkedTxbx"))
        })
    });
    let linked = wps_elem(
        alloc,
        "linkedTxbx",
        vec![
            unprefixed_attr("id", chain_id.to_string()),
            unprefixed_attr("seq", seq.to_string()),
        ],
        Vec::new(),
    );
    let insert_at = wsp_children
        .iter()
        .position(|c| {
            c.as_element().is_some_and(|e| {
                e.namespace == XmlNamespace::Wps && e.local_name.as_ref() == "bodyPr"
            })
        })
        .unwrap_or(wsp_children.len());
    wsp_children.insert(insert_at, OoxmlNode::Element(linked));
    set_cnv_sp_pr_txbox(wsp_children, true, alloc);
}

fn apply_link_text_boxes(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    source_drawing_id: NodeId,
    target_drawing_id: NodeId,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if source_drawing_id == target_drawing_id {
        return Err(StoreRejection::InvalidArgs(
            "cannot link a text box to itself".to_owned(),
        ));
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let source = require_editable_drawing(&part, index, source_drawing_id)?;
    let target = require_editable_drawing(&part, index, target_drawing_id)?;
    let src_wsp = find_first_wsp(&source).ok_or_else(|| {
        StoreRejection::InvalidOperation("source drawing is not a <wps:wsp> shape".to_owned())
    })?;
    let tgt_wsp = find_first_wsp(&target).ok_or_else(|| {
        StoreRejection::InvalidOperation("target drawing is not a <wps:wsp> shape".to_owned())
    })?;

    if find_direct_child(tgt_wsp, &XmlNamespace::Wps, "linkedTxbx").is_some() {
        return Err(StoreRejection::InvalidOperation(
            "target text box is already linked into a chain".to_owned(),
        ));
    }
    let graph = collect_txbx_graph(&part);
    if let Some(tgt_id) = find_direct_child(tgt_wsp, &XmlNamespace::Wps, "txbx")
        .and_then(|tx| parse_u32_attr(tx, "id"))
        && graph.followers.get(&tgt_id).is_some_and(|f| !f.is_empty())
    {
        return Err(StoreRejection::InvalidOperation(
            "target text box is already head of an existing linked chain".to_owned(),
        ));
    }

    let (head_id, chain_id) =
        if let Some(src_link) = find_direct_child(src_wsp, &XmlNamespace::Wps, "linkedTxbx") {
            let cid = parse_u32_attr(src_link, "id").ok_or_else(|| {
                StoreRejection::InvalidOperation("source linkedTxbx missing numeric id".to_owned())
            })?;
            let hid = graph.heads.get(&cid).copied().ok_or_else(|| {
                StoreRejection::InvalidOperation("source linked chain head not found".to_owned())
            })?;
            (hid, cid)
        } else {
            let cid = find_direct_child(src_wsp, &XmlNamespace::Wps, "txbx")
                .and_then(|tx| parse_u32_attr(tx, "id"))
                .unwrap_or_else(|| allocate_unique_txbx_id(&graph.used_ids));
            (source_drawing_id, cid)
        };

    if target_drawing_id == head_id {
        return Err(StoreRejection::InvalidOperation(
            "linking target back to chain head would create a cycle".to_owned(),
        ));
    }
    let existing_followers = graph.followers.get(&chain_id).map_or(0, Vec::len);
    if 1 + existing_followers >= MAX_LINKED_TEXTBOX_CHAIN {
        return Err(StoreRejection::InvalidOperation(format!(
            "linked text box chain cannot exceed {MAX_LINKED_TEXTBOX_CHAIN} boxes"
        )));
    }
    let next_seq = graph
        .followers
        .get(&chain_id)
        .and_then(|f| f.iter().map(|(s, _)| *s).max())
        .unwrap_or(0)
        .saturating_add(1);

    let builder = WmlBuilder::for_part(&part);
    let tgt_paras = extract_txbx_paragraphs(tgt_wsp);
    let (updated_target, _) = rewrite_wsp_in_drawing(&target, &mut |wsp_el| {
        let mut ch = wsp_el.children.to_vec();
        replace_txbx_with_linked(&mut ch, chain_id, next_seq, alloc);
        wsp_el.with_children(ch)
    });
    let mut working_part = replace_element_in_part(
        &part,
        index,
        target_drawing_id,
        ensure_shape_ns_bindings(&part, updated_target),
    )?;
    let tmp_idx = PartIndex::build(&working_part);
    let head_drawing = require_editable_drawing(&working_part, &tmp_idx, head_id)?;
    let (updated_head, _) = rewrite_wsp_in_drawing(&head_drawing, &mut |wsp_el| {
        let mut ch = wsp_el.children.to_vec();
        merge_txbx_paragraphs_onto_head(&mut ch, chain_id, &tgt_paras, &builder, alloc);
        wsp_el.with_children(ch)
    });
    working_part = replace_element_in_part(
        &working_part,
        &tmp_idx,
        head_id,
        ensure_shape_ns_bindings(&working_part, updated_head),
    )?;
    commit_part_to_package(pkg, index, working_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![head_id, target_drawing_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn replace_linked_with_standalone_txbx(
    wsp_children: &mut Vec<OoxmlNode>,
    chain_id: Option<u32>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    wsp_children.retain(|c| {
        c.as_element().is_none_or(|e| {
            !(e.namespace == XmlNamespace::Wps
                && matches!(e.local_name.as_ref(), "txbx" | "linkedTxbx"))
        })
    });
    let attrs = chain_id
        .map(|id| vec![unprefixed_attr("id", id.to_string())])
        .unwrap_or_default();
    let content = build_txbx_content_elem("", builder, alloc);
    let txbx = wps_elem(alloc, "txbx", attrs, vec![OoxmlNode::Element(content)]);
    let insert_at = wsp_children
        .iter()
        .position(|c| {
            c.as_element().is_some_and(|e| {
                e.namespace == XmlNamespace::Wps && e.local_name.as_ref() == "bodyPr"
            })
        })
        .unwrap_or(wsp_children.len());
    wsp_children.insert(insert_at, OoxmlNode::Element(txbx));
}

fn renumber_follower_seq(
    part: OoxmlPart,
    follower_id: NodeId,
    new_seq: u32,
) -> Result<OoxmlPart, StoreRejection> {
    let idx = PartIndex::build(&part);
    let elem = find_element_indexed(&part, &idx, follower_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let (updated, _) = rewrite_wsp_in_drawing(&elem, &mut |wsp_el| {
        let next_ch = wsp_el
            .children
            .iter()
            .map(|c| {
                if let Some(el) = c.as_element()
                    && el.namespace == XmlNamespace::Wps
                    && el.local_name.as_ref() == "linkedTxbx"
                {
                    let attrs = upsert_unprefixed_attr(&el.attributes, "seq", new_seq.to_string());
                    OoxmlNode::Element(el.with_attributes(attrs))
                } else {
                    c.clone()
                }
            })
            .collect();
        wsp_el.with_children(next_ch)
    });
    replace_element_in_part(&part, &idx, follower_id, updated)
}

fn strip_txbx_id_on_drawing(part: OoxmlPart, head_id: NodeId) -> Result<OoxmlPart, StoreRejection> {
    let idx = PartIndex::build(&part);
    let elem = find_element_indexed(&part, &idx, head_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let (updated, _) = rewrite_wsp_in_drawing(&elem, &mut |wsp_el| {
        let next_ch = wsp_el
            .children
            .iter()
            .map(|c| {
                if let Some(el) = c.as_element()
                    && el.namespace == XmlNamespace::Wps
                    && el.local_name.as_ref() == "txbx"
                {
                    let attrs = remove_unprefixed_attr(&el.attributes, "id");
                    OoxmlNode::Element(el.with_attributes(attrs))
                } else {
                    c.clone()
                }
            })
            .collect();
        wsp_el.with_children(next_ch)
    });
    replace_element_in_part(&part, &idx, head_id, updated)
}

fn collect_unlink_sibling_ids(
    wsp: &OoxmlElement,
    drawing_id: NodeId,
    graph: &TxbxChainGraph,
) -> Result<Vec<NodeId>, StoreRejection> {
    if let Some(linked) = find_direct_child(wsp, &XmlNamespace::Wps, "linkedTxbx") {
        let chain_id = parse_u32_attr(linked, "id").ok_or_else(|| {
            StoreRejection::InvalidOperation("linkedTxbx missing numeric id".to_owned())
        })?;
        let remaining: Vec<NodeId> = graph
            .followers
            .get(&chain_id)
            .into_iter()
            .flatten()
            .map(|&(_, id)| id)
            .filter(|&id| id != drawing_id)
            .collect();
        if remaining.is_empty() {
            return Ok(graph.heads.get(&chain_id).copied().into_iter().collect());
        }
        return Ok(remaining);
    }
    let Some(txbx) = find_direct_child(wsp, &XmlNamespace::Wps, "txbx") else {
        return Err(StoreRejection::InvalidOperation(
            "drawing is not a text box".to_owned(),
        ));
    };
    let Some(chain_id) = parse_u32_attr(txbx, "id") else {
        return Ok(Vec::new());
    };
    Ok(graph
        .followers
        .get(&chain_id)
        .map(|f| f.iter().map(|&(_, id)| id).collect())
        .unwrap_or_default())
}

pub(crate) fn linked_txbx_affected_drawing_ids(
    part: &OoxmlPart,
    index: &PartIndex,
    op: &TreeDocOp,
) -> Option<Vec<NodeId>> {
    let mut out = BTreeSet::new();
    match op {
        TreeDocOp::UpdateShapeStyle { drawing_id, update } => {
            out.insert(*drawing_id);
            if update.body_text.is_some()
                && let Some(drawing) = find_element_indexed(part, index, *drawing_id)
                && let Some(wsp) = find_first_wsp(drawing)
                && let Some(linked) = find_direct_child(wsp, &XmlNamespace::Wps, "linkedTxbx")
                && let Some(cid) = parse_u32_attr(linked, "id")
                && let Some(&head_id) = collect_txbx_graph(part).heads.get(&cid)
            {
                out.insert(head_id);
            }
        }
        TreeDocOp::LinkTextBoxes {
            source_drawing_id,
            target_drawing_id,
        } => {
            out.insert(*source_drawing_id);
            out.insert(*target_drawing_id);
            if let Some(src) = find_element_indexed(part, index, *source_drawing_id)
                && let Some(wsp) = find_first_wsp(src)
                && let Some(linked) = find_direct_child(wsp, &XmlNamespace::Wps, "linkedTxbx")
                && let Some(cid) = parse_u32_attr(linked, "id")
                && let Some(&head_id) = collect_txbx_graph(part).heads.get(&cid)
            {
                out.insert(head_id);
            }
        }
        TreeDocOp::UnlinkTextBox { drawing_id } => {
            out.insert(*drawing_id);
            if let Some(drawing) = find_element_indexed(part, index, *drawing_id)
                && let Some(wsp) = find_first_wsp(drawing)
            {
                let graph = collect_txbx_graph(part);
                if let Ok(sibs) = collect_unlink_sibling_ids(wsp, *drawing_id, &graph) {
                    out.extend(sibs);
                }
            }
        }
        _ => return None,
    }
    Some(out.into_iter().collect())
}

fn apply_unlink_text_box(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    drawing_id: NodeId,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_drawing(&part, index, drawing_id)?;
    let wsp = find_first_wsp(&drawing).ok_or_else(|| {
        StoreRejection::InvalidOperation("drawing is not a <wps:wsp> shape".to_owned())
    })?;
    let builder = WmlBuilder::for_part(&part);
    let graph = collect_txbx_graph(&part);
    let siblings = collect_unlink_sibling_ids(wsp, drawing_id, &graph)?;
    for &sib_id in &siblings {
        require_editable_drawing(&part, index, sib_id)?;
    }
    let mut dirty_nodes = vec![drawing_id];

    if let Some(linked) = find_direct_child(wsp, &XmlNamespace::Wps, "linkedTxbx") {
        let chain_id = parse_u32_attr(linked, "id").ok_or_else(|| {
            StoreRejection::InvalidOperation("linkedTxbx missing numeric id".to_owned())
        })?;
        let (updated, _) = rewrite_wsp_in_drawing(&drawing, &mut |wsp_el| {
            let mut ch = wsp_el.children.to_vec();
            replace_linked_with_standalone_txbx(&mut ch, None, &builder, alloc);
            wsp_el.with_children(ch)
        });
        let mut working = replace_element_in_part(&part, index, drawing_id, updated)?;
        let remaining: Vec<NodeId> = graph
            .followers
            .get(&chain_id)
            .into_iter()
            .flatten()
            .map(|&(_, id)| id)
            .filter(|&id| id != drawing_id)
            .collect();
        if remaining.is_empty() {
            if let Some(&head_id) = graph.heads.get(&chain_id) {
                working = strip_txbx_id_on_drawing(working, head_id)?;
                dirty_nodes.push(head_id);
            }
        } else {
            for (idx, &fid) in remaining.iter().enumerate() {
                working = renumber_follower_seq(working, fid, (idx + 1) as u32)?;
                dirty_nodes.push(fid);
            }
        }
        commit_part_to_package(pkg, index, working);
        return Ok(AppliedOpSummary {
            impact: ImpactClass::Global,
            dirty_nodes,
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: vec![target_part.clone()],
        });
    }

    let Some(txbx) = find_direct_child(wsp, &XmlNamespace::Wps, "txbx") else {
        return Err(StoreRejection::InvalidOperation(
            "drawing is not a text box".to_owned(),
        ));
    };
    let Some(chain_id) = parse_u32_attr(txbx, "id") else {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::TextLocal,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    };
    let mut working = strip_txbx_id_on_drawing(part, drawing_id)?;
    let followers = graph.followers.get(&chain_id).cloned().unwrap_or_default();
    if followers.len() == 1 {
        let fid = followers[0].1;
        let tmp_idx = PartIndex::build(&working);
        let f_elem = find_element_indexed(&working, &tmp_idx, fid)
            .ok_or(StoreRejection::NodeNotFound)?
            .clone();
        let (updated_f, _) = rewrite_wsp_in_drawing(&f_elem, &mut |wsp_el| {
            let mut ch = wsp_el.children.to_vec();
            replace_linked_with_standalone_txbx(&mut ch, None, &builder, alloc);
            wsp_el.with_children(ch)
        });
        working = replace_element_in_part(&working, &tmp_idx, fid, updated_f)?;
        dirty_nodes.push(fid);
    } else if followers.len() >= 2 {
        let new_head = followers[0].1;
        let tmp_idx = PartIndex::build(&working);
        let h_elem = find_element_indexed(&working, &tmp_idx, new_head)
            .ok_or(StoreRejection::NodeNotFound)?
            .clone();
        let (updated_h, _) = rewrite_wsp_in_drawing(&h_elem, &mut |wsp_el| {
            let mut ch = wsp_el.children.to_vec();
            replace_linked_with_standalone_txbx(&mut ch, Some(chain_id), &builder, alloc);
            wsp_el.with_children(ch)
        });
        working = replace_element_in_part(&working, &tmp_idx, new_head, updated_h)?;
        dirty_nodes.push(new_head);
        for (idx, &(_, fid)) in followers.iter().skip(1).enumerate() {
            working = renumber_follower_seq(working, fid, (idx + 1) as u32)?;
            dirty_nodes.push(fid);
        }
    }
    commit_part_to_package(pkg, index, working);
    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn read_dml_fill_hex(container: &OoxmlElement) -> Option<String> {
    if find_direct_child(container, &XmlNamespace::DrawingMl, "noFill").is_some() {
        return None;
    }
    let sf = find_direct_child(container, &XmlNamespace::DrawingMl, "solidFill")?;
    let srgb = find_direct_child(sf, &XmlNamespace::DrawingMl, "srgbClr")?;
    srgb.attr(&XmlNamespace::None, "val")
        .map(str::to_ascii_uppercase)
}

fn parse_stroke_dash_token(val: &str) -> ShapeStrokeDash {
    match val {
        "dash" | "lgDash" | "sysDash" => ShapeStrokeDash::Dash,
        "dot" | "sysDot" => ShapeStrokeDash::Dot,
        "dashDot" | "lgDashDot" | "lgDashDotDot" | "sysDashDot" | "sysDashDotDot" => {
            ShapeStrokeDash::DashDot
        }
        _ => ShapeStrokeDash::from_prst_str(val).unwrap_or(ShapeStrokeDash::Solid),
    }
}

fn extract_wsp_txbx_body_text(wsp: &OoxmlElement) -> String {
    find_direct_child(wsp, &XmlNamespace::Wps, "txbx")
        .and_then(|t| find_direct_child(t, &XmlNamespace::Wml, "txbxContent"))
        .map(|tc| {
            tc.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.is_wml("p"))
                .map(|p| project_final_paragraph_text(p))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default()
}

/// Reads structured metadata for a `<wps:wsp>` shape or text box inside `drawing_id`.
#[must_use]
pub fn read_shape_summary(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    drawing_id: NodeId,
) -> Option<ShapeSummary> {
    let part = pkg.part(part_id)?;
    let drawing = find_element_in_part(part, drawing_id)?;
    if drawing.kind != NodeKind::Drawing {
        return None;
    }
    let wsp = find_first_wsp(drawing)?;
    let container = drawing
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| matches!(e.kind, NodeKind::InlineDrawing | NodeKind::AnchoredDrawing));
    let is_anchored = container.is_some_and(|c| c.kind == NodeKind::AnchoredDrawing);
    let doc_pr = container.and_then(|c| {
        c.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::DrawingDocPr)
    });
    let doc_pr_id = doc_pr.and_then(|d| parse_u32_attr(d, "id"));
    let name = doc_pr
        .and_then(|d| d.attr(&XmlNamespace::None, "name"))
        .unwrap_or("Shape")
        .to_owned();
    let alt_text = doc_pr
        .and_then(|d| d.attr(&XmlNamespace::None, "descr"))
        .map(str::to_owned);

    let sp_pr = find_direct_child(wsp, &XmlNamespace::Wps, "spPr");
    let extent = container.and_then(|c| {
        c.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::DrawingExtent)
            .map(Arc::as_ref)
    });
    let xfrm_ext = sp_pr
        .and_then(|sp| find_direct_child(sp, &XmlNamespace::DrawingMl, "xfrm"))
        .and_then(|x| find_direct_child(x, &XmlNamespace::DrawingMl, "ext"));
    let width_emu = extent
        .or(xfrm_ext)
        .and_then(|e| e.attr(&XmlNamespace::None, "cx"))
        .and_then(|s| parse_i64_bytes(s.as_bytes()))
        .unwrap_or(0);
    let height_emu = extent
        .or(xfrm_ext)
        .and_then(|e| e.attr(&XmlNamespace::None, "cy"))
        .and_then(|s| parse_i64_bytes(s.as_bytes()))
        .unwrap_or(0);

    let raw_preset = sp_pr
        .and_then(|sp| find_direct_child(sp, &XmlNamespace::DrawingMl, "prstGeom"))
        .and_then(|pg| pg.attr(&XmlNamespace::None, "prst"))
        .map(str::to_owned);
    let preset = raw_preset
        .as_deref()
        .and_then(ShapePresetKind::from_prst_str);
    let fill_hex = sp_pr.and_then(read_dml_fill_hex);

    let ln = sp_pr.and_then(|sp| find_direct_child(sp, &XmlNamespace::DrawingMl, "ln"));
    let (stroke_hex, stroke_width_emu, stroke_dash) = if let Some(ln_el) = ln {
        if find_direct_child(ln_el, &XmlNamespace::DrawingMl, "noFill").is_some() {
            (None, Some(0), ShapeStrokeDash::Solid)
        } else {
            let color = read_dml_fill_hex(ln_el);
            let width = ln_el
                .attr(&XmlNamespace::None, "w")
                .and_then(|s| parse_i64_bytes(s.as_bytes()));
            let dash = find_direct_child(ln_el, &XmlNamespace::DrawingMl, "prstDash")
                .and_then(|pd| pd.attr(&XmlNamespace::None, "val"))
                .map_or(ShapeStrokeDash::Solid, parse_stroke_dash_token);
            (color, width, dash)
        }
    } else {
        (None, None, ShapeStrokeDash::Solid)
    };

    let body_pr = find_direct_child(wsp, &XmlNamespace::Wps, "bodyPr");
    let vertical_anchor = body_pr
        .and_then(|bp| bp.attr(&XmlNamespace::None, "anchor"))
        .and_then(ShapeVerticalAnchor::from_str_token)
        .unwrap_or(ShapeVerticalAnchor::Top);
    let def_ins = ShapeTextInsets::default();
    let read_ins = |k: &str, fallback: i64| {
        body_pr
            .and_then(|bp| bp.attr(&XmlNamespace::None, k))
            .and_then(|s| parse_i64_bytes(s.as_bytes()))
            .unwrap_or(fallback)
    };
    let text_insets = ShapeTextInsets {
        left_emu: read_ins("lIns", def_ins.left_emu),
        top_emu: read_ins("tIns", def_ins.top_emu),
        right_emu: read_ins("rIns", def_ins.right_emu),
        bottom_emu: read_ins("bIns", def_ins.bottom_emu),
    };

    let txbx = find_direct_child(wsp, &XmlNamespace::Wps, "txbx");
    let linked = find_direct_child(wsp, &XmlNamespace::Wps, "linkedTxbx");
    let is_textbox = txbx.is_some() || linked.is_some();
    let (linked_txbx_id, linked_txbx_seq, resolved_head_id) = if let Some(lnk) = linked {
        let id = parse_u32_attr(lnk, "id");
        let head_id = id.and_then(|cid| collect_txbx_graph(part).heads.get(&cid).copied());
        (id, Some(parse_u32_attr(lnk, "seq").unwrap_or(1)), head_id)
    } else if let Some(tx) = txbx
        && let Some(id) = parse_u32_attr(tx, "id")
    {
        let graph = collect_txbx_graph(part);
        if graph.followers.get(&id).is_some_and(|f| !f.is_empty()) {
            (Some(id), Some(0), None)
        } else {
            (None, None, None)
        }
    } else {
        (None, None, None)
    };
    let body_text = if txbx.is_some() {
        extract_wsp_txbx_body_text(wsp)
    } else if let Some(head_id) = resolved_head_id
        && let Some(head_drawing) = find_element_in_part(part, head_id)
        && let Some(head_wsp) = find_first_wsp(head_drawing)
    {
        extract_wsp_txbx_body_text(head_wsp)
    } else {
        String::new()
    };

    Some(ShapeSummary {
        drawing_id,
        doc_pr_id,
        name,
        alt_text,
        preset,
        raw_preset,
        width_emu,
        height_emu,
        fill_hex,
        stroke_hex,
        stroke_width_emu,
        stroke_dash,
        vertical_anchor,
        text_insets,
        is_textbox,
        body_text,
        linked_txbx_id,
        linked_txbx_seq,
        is_anchored,
    })
}

pub(crate) fn apply_drawing_op(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op: &TreeDocOp,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    match op {
        TreeDocOp::InsertDrawing {
            paragraph_id,
            offset,
            width_emu,
            height_emu,
            content_type,
            bytes,
            name,
            alt_text,
            anchor,
        } => apply_insert_drawing(
            pkg,
            index,
            target_part,
            &DrawingInsertArgs {
                paragraph_id: *paragraph_id,
                offset: *offset,
                width_emu: *width_emu,
                height_emu: *height_emu,
                content_type,
                bytes,
                name,
                alt_text: alt_text.as_deref(),
                anchor: anchor.as_ref(),
            },
            alloc,
        ),
        TreeDocOp::ReplaceDrawingResource {
            drawing_id,
            content_type,
            bytes,
        } => apply_replace_drawing_resource(
            pkg,
            index,
            target_part,
            *drawing_id,
            content_type,
            bytes,
        ),
        TreeDocOp::DeleteDrawing { drawing_id } => {
            apply_delete_drawing(pkg, index, target_part, *drawing_id)
        }
        TreeDocOp::ResizeDrawing {
            drawing_id,
            width_emu,
            height_emu,
        } => apply_resize_drawing(
            pkg,
            index,
            target_part,
            *drawing_id,
            *width_emu,
            *height_emu,
            alloc,
        ),
        TreeDocOp::CropDrawing { drawing_id, crop } => {
            apply_crop_drawing(pkg, index, target_part, *drawing_id, *crop, alloc)
        }
        TreeDocOp::PositionDrawing {
            drawing_id,
            position,
        } => apply_position_drawing(pkg, index, target_part, *drawing_id, *position, alloc),
        TreeDocOp::SetDrawingWrap { drawing_id, wrap } => {
            apply_set_drawing_wrap(pkg, index, target_part, *drawing_id, wrap, alloc)
        }
        TreeDocOp::SetDrawingMetadata {
            drawing_id,
            name,
            alt_text,
            title,
            hyperlink,
            decorative,
        } => apply_set_drawing_metadata(
            pkg,
            index,
            target_part,
            &DrawingMetadataArgs {
                drawing_id: *drawing_id,
                name: name.as_deref(),
                alt_text: alt_text.as_ref(),
                title: title.as_ref(),
                hyperlink: hyperlink.as_ref(),
                decorative: *decorative,
            },
            alloc,
        ),
        TreeDocOp::TransformDrawing {
            drawing_id,
            rotation_60k,
            flip_h,
            flip_v,
        } => apply_transform_drawing(
            pkg,
            index,
            target_part,
            DrawingTransformArgs {
                drawing_id: *drawing_id,
                rotation_60k: *rotation_60k,
                flip_h: *flip_h,
                flip_v: *flip_v,
            },
            alloc,
        ),
        TreeDocOp::SetDrawingOpacity {
            drawing_id,
            opacity_pct_1000,
        } => apply_set_drawing_opacity(
            pkg,
            index,
            target_part,
            *drawing_id,
            *opacity_pct_1000,
            alloc,
        ),
        TreeDocOp::SetDrawingBehindDoc {
            drawing_id,
            behind_doc,
        } => apply_set_drawing_behind_doc(pkg, index, target_part, *drawing_id, *behind_doc),
        TreeDocOp::SetDrawingEffects {
            drawing_id,
            effects,
        } => apply_set_drawing_effects(pkg, index, target_part, *drawing_id, *effects, alloc),
        TreeDocOp::CompressDrawingImages { targets } => {
            apply_compress_drawing_images(pkg, index, target_part, targets, alloc)
        }
        TreeDocOp::InsertShape {
            paragraph_id,
            offset,
            spec,
            anchor,
        } => apply_insert_shape(
            pkg,
            index,
            target_part,
            &ShapeInsertArgs {
                paragraph_id: *paragraph_id,
                offset: *offset,
                spec,
                anchor: anchor.as_ref(),
            },
            alloc,
        ),
        TreeDocOp::UpdateShapeStyle { drawing_id, update } => {
            apply_update_shape_style(pkg, index, target_part, *drawing_id, update, alloc)
        }
        TreeDocOp::LinkTextBoxes {
            source_drawing_id,
            target_drawing_id,
        } => apply_link_text_boxes(
            pkg,
            index,
            target_part,
            *source_drawing_id,
            *target_drawing_id,
            alloc,
        ),
        TreeDocOp::UnlinkTextBox { drawing_id } => {
            apply_unlink_text_box(pkg, index, target_part, *drawing_id, alloc)
        }
        TreeDocOp::InsertSmartArt {
            paragraph_id,
            offset,
            spec,
            anchor,
        } => apply_insert_smartart(
            pkg,
            index,
            target_part,
            SmartArtInsertArgs {
                paragraph_id: *paragraph_id,
                offset: *offset,
                spec,
                anchor: anchor.as_ref(),
            },
            alloc,
        ),
        TreeDocOp::UpdateSmartArt { drawing_id, spec } => {
            apply_update_smartart(pkg, index, target_part, *drawing_id, spec)
        }
        TreeDocOp::InsertBarcode {
            paragraph_id,
            offset,
            spec,
            anchor,
        } => apply_insert_barcode(
            pkg,
            index,
            target_part,
            BarcodeInsertArgs {
                paragraph_id: *paragraph_id,
                offset: *offset,
                spec,
                anchor: anchor.as_ref(),
            },
            alloc,
        ),
        TreeDocOp::UpdateBarcode { drawing_id, spec } => {
            apply_update_barcode(pkg, index, target_part, *drawing_id, spec, alloc)
        }
        _ => Err(StoreRejection::InvalidOperation(
            "unexpected non-drawing op in apply_drawing_op".to_owned(),
        )),
    }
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

fn allocate_smartart_part_ids(pkg: &OoxmlPackage) -> Result<SmartArtPartIds, StoreRejection> {
    for idx in 1u32..100_000 {
        let data = format!("word/diagrams/data{idx}.xml");
        let layout = format!("word/diagrams/layout{idx}.xml");
        let colors = format!("word/diagrams/colors{idx}.xml");
        let qs = format!("word/diagrams/quickStyle{idx}.xml");
        let drawing = format!("word/diagrams/drawing{idx}.xml");
        if !part_exists_case_insensitive(pkg, &data)
            && !part_exists_case_insensitive(pkg, &layout)
            && !part_exists_case_insensitive(pkg, &colors)
            && !part_exists_case_insensitive(pkg, &qs)
            && !part_exists_case_insensitive(pkg, &drawing)
        {
            return Ok(SmartArtPartIds {
                index: idx,
                data: PartId::new(data)
                    .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?,
                layout: PartId::new(layout)
                    .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?,
                colors: PartId::new(colors)
                    .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?,
                quick_style: PartId::new(qs)
                    .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?,
                drawing: PartId::new(drawing)
                    .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?,
            });
        }
    }
    Err(StoreRejection::InvalidOperation(
        "exhausted SmartArt diagram part slots".to_owned(),
    ))
}

fn allocate_unique_diagram_drawing_part_id(
    pkg: &OoxmlPackage,
    preferred_idx: Option<u32>,
) -> Result<PartId, StoreRejection> {
    if let Some(idx) = preferred_idx {
        let cand = format!("word/diagrams/drawing{idx}.xml");
        if !part_exists_case_insensitive(pkg, &cand) {
            return PartId::new(cand)
                .map_err(|e| StoreRejection::InvalidOperation(e.to_string()));
        }
    }
    for idx in 1u32..100_000 {
        let cand = format!("word/diagrams/drawing{idx}.xml");
        if !part_exists_case_insensitive(pkg, &cand) {
            return PartId::new(cand)
                .map_err(|e| StoreRejection::InvalidOperation(e.to_string()));
        }
    }
    Err(StoreRejection::InvalidOperation(
        "exhausted SmartArt diagram drawing part slots".to_owned(),
    ))
}

fn ensure_smartart_ns_bindings(part: &OoxmlPart, drawing: Arc<OoxmlElement>) -> Arc<OoxmlElement> {
    ensure_ns_bindings_if_absent(
        part,
        drawing,
        &[
            ("wp", XmlNamespace::Wp),
            ("a", XmlNamespace::DrawingMl),
            ("r", XmlNamespace::Rels),
            ("dgm", XmlNamespace::from_uri(DGM_NS)),
        ],
    )
}

fn write_and_link_smartart_parts(
    pkg: &mut OoxmlPackage,
    target_part: &PartId,
    part_ids: &SmartArtPartIds,
    spec: &SmartArtSpec,
) -> Result<[String; 4], StoreRejection> {
    ensure_part(
        pkg,
        build_diagram_drawing_part(part_ids.drawing.clone(), spec),
    )
    .map_err(map_store_err)?;
    ensure_part(
        pkg,
        build_diagram_data_part_with_drawing(part_ids.data.clone(), spec, None),
    )
    .map_err(map_store_err)?;
    let drawing_rid = add_relationship(
        pkg,
        Some(&part_ids.data),
        REL_TYPE_DIAGRAM_DRAWING,
        &relative_media_target(&part_ids.data, &part_ids.drawing),
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;
    ensure_part(
        pkg,
        build_diagram_data_part_with_drawing(part_ids.data.clone(), spec, Some(&drawing_rid)),
    )
    .map_err(map_store_err)?;
    ensure_part(
        pkg,
        build_diagram_layout_part(part_ids.layout.clone(), spec.layout),
    )
    .map_err(map_store_err)?;
    ensure_part(
        pkg,
        build_diagram_colors_part(part_ids.colors.clone(), spec.palette),
    )
    .map_err(map_store_err)?;
    ensure_part(
        pkg,
        build_diagram_quick_style_part(part_ids.quick_style.clone()),
    )
    .map_err(map_store_err)?;

    let dm_rid = add_relationship(
        pkg,
        Some(target_part),
        REL_TYPE_DIAGRAM_DATA,
        &relative_media_target(target_part, &part_ids.data),
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;
    let lo_rid = add_relationship(
        pkg,
        Some(target_part),
        REL_TYPE_DIAGRAM_LAYOUT,
        &relative_media_target(target_part, &part_ids.layout),
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;
    let cs_rid = add_relationship(
        pkg,
        Some(target_part),
        REL_TYPE_DIAGRAM_COLORS,
        &relative_media_target(target_part, &part_ids.colors),
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;
    let qs_rid = add_relationship(
        pkg,
        Some(target_part),
        REL_TYPE_DIAGRAM_QUICK_STYLE,
        &relative_media_target(target_part, &part_ids.quick_style),
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;

    Ok([dm_rid, lo_rid, qs_rid, cs_rid])
}

fn build_smartart_drawing_element(
    part: &OoxmlPart,
    rids: &[String; 4],
    diagram_idx: u32,
    spec: &SmartArtSpec,
    anchor: Option<&DrawingAnchorSpec>,
    alloc: &mut NodeIdAllocator,
) -> (NodeId, Arc<OoxmlElement>) {
    let rels_builder = RelsAttrBuilder::for_part(part);
    let rel_ids = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::Custom,
        namespace: XmlNamespace::from_uri(DGM_NS),
        local_name: Arc::from("relIds"),
        meta: ElementMeta::from_parts(Some(Arc::from("dgm")), Arc::from([])),
        attributes: vec![
            rels_builder.attr("dm", &rids[0]),
            rels_builder.attr("lo", &rids[1]),
            rels_builder.attr("qs", &rids[2]),
            rels_builder.attr("cs", &rids[3]),
        ]
        .into_boxed_slice(),
        children: Box::new([]),
    });
    let graphic_data = a_elem(
        alloc,
        NodeKind::Generic,
        "graphicData",
        vec![unprefixed_attr("uri", DGM_NS)],
        vec![OoxmlNode::Element(rel_ids)],
    );
    let graphic = a_elem(
        alloc,
        NodeKind::DrawingGraphic,
        "graphic",
        Vec::new(),
        vec![OoxmlNode::Element(graphic_data)],
    );

    let builder = WmlBuilder::for_part(part);
    let doc_pr_id = allocate_unique_doc_pr_id(part);
    let doc_pr = build_doc_pr(doc_pr_id, &format!("SmartArt {diagram_idx}"), None, alloc);
    let c_nv_gf = wp_elem(
        alloc,
        NodeKind::DrawingGraphicFramePr,
        "cNvGraphicFramePr",
        Vec::new(),
        Vec::new(),
    );
    let extent = wp_elem(
        alloc,
        NodeKind::DrawingExtent,
        "extent",
        vec![
            unprefixed_attr("cx", spec.width_emu.to_string()),
            unprefixed_attr("cy", spec.height_emu.to_string()),
        ],
        Vec::new(),
    );

    let container = match anchor {
        Some(anc) => {
            build_anchor_container(anc, extent, None, doc_pr, Some(c_nv_gf), graphic, alloc)
        }
        None => wp_elem(
            alloc,
            NodeKind::InlineDrawing,
            "inline",
            vec![
                unprefixed_attr("distT", "0"),
                unprefixed_attr("distB", "0"),
                unprefixed_attr("distL", "0"),
                unprefixed_attr("distR", "0"),
            ],
            vec![
                OoxmlNode::Element(extent),
                OoxmlNode::Element(doc_pr),
                OoxmlNode::Element(c_nv_gf),
                OoxmlNode::Element(graphic),
            ],
        ),
    };
    let drawing_id = alloc.alloc();
    let drawing = rels_builder.with_rels_binding_if_needed(ensure_smartart_ns_bindings(
        part,
        builder.elem(
            drawing_id,
            NodeKind::Drawing,
            "drawing",
            Vec::new(),
            vec![OoxmlNode::Element(container)],
        ),
    ));
    (drawing_id, drawing)
}

fn apply_insert_smartart(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: SmartArtInsertArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_smartart_spec(args.spec)?;
    if let Some(anc) = args.anchor {
        validate_position_spec(anc.position)?;
        validate_wrap_spec(&anc.wrap, false)?;
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(
        &part,
        index,
        args.paragraph_id,
        args.offset,
        args.offset,
        true,
    )?
    .clone();

    let part_ids = allocate_smartart_part_ids(pkg)?;
    let rids = write_and_link_smartart_parts(pkg, target_part, &part_ids, args.spec)?;
    let (drawing_id, drawing) =
        build_smartart_drawing_element(&part, &rids, part_ids.index, args.spec, args.anchor, alloc);
    let builder = WmlBuilder::for_part(&part);
    let run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(drawing)],
    );
    let updated_para = insert_inline_nodes_at_offset(
        &para,
        args.offset,
        vec![OoxmlNode::Element(run)],
        InlineInsertOptions {
            allow_inside_hyperlink: true,
            allow_inside_sdt: true,
        },
        &builder,
        alloc,
    )?;
    let updated_part = replace_element_in_part(&part, index, args.paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![
        target_part.clone(),
        part_ids.data.clone(),
        part_ids.layout,
        part_ids.colors,
        part_ids.quick_style,
        part_ids.drawing,
    ];
    if let Ok(data_rels) = rels_part_for(Some(&part_ids.data)) {
        push_unique_part(&mut touched_parts, data_rels);
    }
    if let Ok(rels_part) = rels_part_for(Some(target_part)) {
        push_unique_part(&mut touched_parts, rels_part);
    }

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![args.paragraph_id],
        created_nodes: vec![drawing_id],
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn rewrite_drawing_extent(
    drawing: &OoxmlElement,
    width_emu: i64,
    height_emu: i64,
) -> Arc<OoxmlElement> {
    let next_top: Vec<OoxmlNode> = drawing
        .children
        .iter()
        .map(|child| {
            let Some(container) = child.as_element() else {
                return child.clone();
            };
            if !matches!(
                container.kind,
                NodeKind::InlineDrawing | NodeKind::AnchoredDrawing
            ) {
                return child.clone();
            }
            let inner: Vec<OoxmlNode> = container
                .children
                .iter()
                .map(|c| {
                    let Some(ce) = c.as_element() else {
                        return c.clone();
                    };
                    if ce.kind == NodeKind::DrawingExtent {
                        let mut attrs =
                            upsert_unprefixed_attr(&ce.attributes, "cx", width_emu.to_string());
                        attrs = upsert_unprefixed_attr(&attrs, "cy", height_emu.to_string());
                        OoxmlNode::Element(ce.with_attributes(attrs))
                    } else {
                        c.clone()
                    }
                })
                .collect();
            OoxmlNode::Element(container.with_children(inner))
        })
        .collect();
    drawing.with_children(next_top)
}

fn resolve_diagram_target_part(
    pkg: &OoxmlPackage,
    owner_part: &PartId,
    rel_ids: &OoxmlElement,
    attr_local: &str,
) -> Option<PartId> {
    let rid = rel_ids.attr(&XmlNamespace::Rels, attr_local)?;
    let rel = pkg.relationships().find_by_id(Some(owner_part), rid)?;
    if rel.target_mode != TargetMode::Internal {
        return None;
    }
    rel.resolved_target.clone()
}

fn apply_update_smartart(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    drawing_id: NodeId,
    spec: &SmartArtSpec,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_smartart_spec(spec)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_drawing(&part, index, drawing_id)?;
    let rel_ids = find_dgm_rel_ids(&drawing).ok_or_else(|| {
        StoreRejection::InvalidOperation("drawing is not a SmartArt diagram".to_owned())
    })?;

    let data_id =
        resolve_diagram_target_part(pkg, target_part, rel_ids, "dm").ok_or_else(|| {
            StoreRejection::InvalidOperation("SmartArt drawing missing diagramData part".to_owned())
        })?;
    let layout_id = resolve_diagram_target_part(pkg, target_part, rel_ids, "lo");
    let colors_id = resolve_diagram_target_part(pkg, target_part, rel_ids, "cs");

    let existing_drawing = pkg.part(&data_id).and_then(|dp| {
        if let Some(rid) = data_model_ext_rel_id(dp).filter(|r| !r.trim().is_empty())
            && let Some(rel) = pkg.relationships().find_by_id(Some(&data_id), rid)
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = rel.resolved_target.clone()
        {
            return Some((rid.to_owned(), target));
        }
        pkg.relationships()
            .for_owner(Some(&data_id))
            .iter()
            .find(|rel| {
                rel.rel_type == REL_TYPE_DIAGRAM_DRAWING && rel.target_mode == TargetMode::Internal
            })
            .and_then(|rel| {
                rel.resolved_target
                    .clone()
                    .map(|target| (rel.id.clone(), target))
            })
    });

    let mut touched_parts = vec![target_part.clone(), data_id.clone()];
    let (drawing_rid, drawing_part_id) = match existing_drawing {
        Some((rid, pid)) => (rid, pid),
        None => {
            let preferred_idx = data_id
                .as_str()
                .rsplit('/')
                .next()
                .and_then(|f| f.strip_prefix("data"))
                .and_then(|f| f.strip_suffix(".xml"))
                .and_then(|n| n.parse::<u32>().ok());
            let new_pid = allocate_unique_diagram_drawing_part_id(pkg, preferred_idx)?;
            let new_rid = add_relationship(
                pkg,
                Some(&data_id),
                REL_TYPE_DIAGRAM_DRAWING,
                &relative_media_target(&data_id, &new_pid),
                TargetMode::Internal,
            )
            .map_err(map_store_err)?;
            if let Ok(data_rels) = rels_part_for(Some(&data_id)) {
                push_unique_part(&mut touched_parts, data_rels);
            }
            (new_rid, new_pid)
        }
    };

    ensure_part(
        pkg,
        build_diagram_drawing_part(drawing_part_id.clone(), spec),
    )
    .map_err(map_store_err)?;
    push_unique_part(&mut touched_parts, drawing_part_id);

    ensure_part(
        pkg,
        build_diagram_data_part_with_drawing(data_id, spec, Some(&drawing_rid)),
    )
    .map_err(map_store_err)?;
    if let Some(lid) = layout_id {
        ensure_part(pkg, build_diagram_layout_part(lid.clone(), spec.layout))
            .map_err(map_store_err)?;
        push_unique_part(&mut touched_parts, lid);
    }
    if let Some(cid) = colors_id {
        ensure_part(pkg, build_diagram_colors_part(cid.clone(), spec.palette))
            .map_err(map_store_err)?;
        push_unique_part(&mut touched_parts, cid);
    }

    let updated_drawing = rewrite_drawing_extent(&drawing, spec.width_emu, spec.height_emu);
    let updated_part = replace_element_in_part(&part, index, drawing_id, updated_drawing)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![drawing_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

struct BarcodeInsertArgs<'a> {
    paragraph_id: NodeId,
    offset: usize,
    spec: &'a BarcodeSpec,
    anchor: Option<&'a DrawingAnchorSpec>,
}

fn update_blip_ext_lst_barcode(
    mut children: Vec<OoxmlNode>,
    spec: &BarcodeSpec,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, StoreRejection> {
    let ext_node = build_barcode_ext_node(spec, alloc)?;
    let ext_lst_idx = children.iter().position(|c| {
        c.as_element().is_some_and(|e| {
            e.namespace == XmlNamespace::DrawingMl && e.local_name.as_ref() == "extLst"
        })
    });
    if let Some(idx) = ext_lst_idx
        && let Some(ext_lst) = children[idx].as_element()
    {
        let mut ext_children: Vec<OoxmlNode> = ext_lst
            .children
            .iter()
            .filter(|c| !is_barcode_ext(c))
            .cloned()
            .collect();
        ext_children.push(ext_node);
        children[idx] = OoxmlNode::Element(ext_lst.with_children(ext_children));
        return Ok(children);
    }
    children.push(OoxmlNode::Element(a_elem(
        alloc,
        NodeKind::Generic,
        "extLst",
        Vec::new(),
        vec![ext_node],
    )));
    Ok(children)
}

fn rewrite_blip_barcode_metadata(
    elem: &Arc<OoxmlElement>,
    spec: &BarcodeSpec,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    if elem.kind == NodeKind::PictureBlip {
        let next_children = update_blip_ext_lst_barcode(elem.children.to_vec(), spec, alloc)?;
        return Ok(elem.with_children(next_children));
    }
    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            let updated = rewrite_blip_barcode_metadata(ce, spec, alloc)?;
            if !Arc::ptr_eq(&updated, ce) {
                changed = true;
            }
            next_children.push(OoxmlNode::Element(updated));
        } else {
            next_children.push(child.clone());
        }
    }
    if changed {
        Ok(elem.with_children(next_children))
    } else {
        Ok(Arc::clone(elem))
    }
}

fn build_barcode_drawing_element(
    part: &OoxmlPart,
    rel_id: &str,
    spec: &BarcodeSpec,
    anchor: Option<&DrawingAnchorSpec>,
    alloc: &mut NodeIdAllocator,
) -> Result<(NodeId, Arc<OoxmlElement>), StoreRejection> {
    let builder = WmlBuilder::for_part(part);
    let rels_builder = RelsAttrBuilder::for_part(part);
    let doc_pr_id = allocate_unique_doc_pr_id(part);
    let name = format!("Barcode {doc_pr_id}");
    let extent = wp_elem(
        alloc,
        NodeKind::DrawingExtent,
        "extent",
        vec![
            unprefixed_attr("cx", spec.width_emu.to_string()),
            unprefixed_attr("cy", spec.height_emu.to_string()),
        ],
        Vec::new(),
    );
    let doc_pr = build_doc_pr(doc_pr_id, &name, None, alloc);
    let graphic = build_graphic_subtree(
        &PicturePartsArgs {
            doc_pr_id,
            name: &name,
            alt_text: None,
            width_emu: spec.width_emu,
            height_emu: spec.height_emu,
            rel_id,
            rels_builder: &rels_builder,
        },
        alloc,
    );
    let graphic_with_meta = rewrite_blip_barcode_metadata(&graphic, spec, alloc)?;

    let container = match anchor {
        Some(anc) => {
            build_anchor_container(anc, extent, None, doc_pr, None, graphic_with_meta, alloc)
        }
        None => wp_elem(
            alloc,
            NodeKind::InlineDrawing,
            "inline",
            vec![
                unprefixed_attr("distT", "0"),
                unprefixed_attr("distB", "0"),
                unprefixed_attr("distL", "0"),
                unprefixed_attr("distR", "0"),
            ],
            vec![
                OoxmlNode::Element(extent),
                OoxmlNode::Element(doc_pr),
                OoxmlNode::Element(graphic_with_meta),
            ],
        ),
    };
    let drawing_id = alloc.alloc();
    let drawing = ensure_drawing_ns_bindings(
        part,
        builder.elem(
            drawing_id,
            NodeKind::Drawing,
            "drawing",
            Vec::new(),
            vec![OoxmlNode::Element(container)],
        ),
        &rels_builder,
    );
    Ok((drawing_id, drawing))
}

fn apply_insert_barcode(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: BarcodeInsertArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if let Some(anc) = args.anchor {
        validate_position_spec(anc.position)?;
        validate_wrap_spec(&anc.wrap, false)?;
    }
    let svg = render_barcode_svg(args.spec)?;
    let svg_bytes = svg.into_bytes();
    let (canonical_mime, ext) = validate_image_payload(pkg, "image/svg+xml", &svg_bytes)?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(
        &part,
        index,
        args.paragraph_id,
        args.offset,
        args.offset,
        true,
    )?
    .clone();

    let media_id = allocate_media_part_id(pkg, ext)?;
    let rel_target = relative_media_target(target_part, &media_id);
    ensure_raw_part(pkg, media_id.clone(), canonical_mime, svg_bytes).map_err(map_store_err)?;
    let rel_id = add_relationship(
        pkg,
        Some(target_part),
        REL_TYPE_IMAGE,
        &rel_target,
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;

    let (drawing_id, drawing) =
        build_barcode_drawing_element(&part, &rel_id, args.spec, args.anchor, alloc)?;
    let builder = WmlBuilder::for_part(&part);
    let run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(drawing)],
    );
    let updated_para = insert_inline_nodes_at_offset(
        &para,
        args.offset,
        vec![OoxmlNode::Element(run)],
        InlineInsertOptions {
            allow_inside_hyperlink: true,
            allow_inside_sdt: true,
        },
        &builder,
        alloc,
    )?;
    let updated_part = replace_element_in_part(&part, index, args.paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone(), media_id];
    if let Ok(rels_part) = rels_part_for(Some(target_part)) {
        push_unique_part(&mut touched_parts, rels_part);
    }
    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![args.paragraph_id],
        created_nodes: vec![drawing_id],
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

fn apply_update_barcode(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    drawing_id: NodeId,
    spec: &BarcodeSpec,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let svg = render_barcode_svg(spec)?;
    let svg_bytes = svg.into_bytes();
    let (canonical_mime, ext) = validate_image_payload(pkg, "image/svg+xml", &svg_bytes)?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let drawing = require_editable_drawing(&part, index, drawing_id)?;
    if read_barcode_spec(&drawing).is_none() {
        return Err(StoreRejection::InvalidOperation(
            "drawing does not contain barcode metadata".to_owned(),
        ));
    }
    let mut old_rids = Vec::new();
    collect_blip_rel_ids(&drawing, &mut old_rids);
    if old_rids.is_empty() {
        return Err(StoreRejection::InvalidOperation(
            "barcode drawing missing picture blip relationship".to_owned(),
        ));
    }

    let media_id = allocate_media_part_id(pkg, ext)?;
    let rel_target = relative_media_target(target_part, &media_id);
    ensure_raw_part(pkg, media_id.clone(), canonical_mime, svg_bytes).map_err(map_store_err)?;
    let new_rid = add_relationship(
        pkg,
        Some(target_part),
        REL_TYPE_IMAGE,
        &rel_target,
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;

    let rels_builder = RelsAttrBuilder::for_part(&part);
    let with_embed = ensure_drawing_ns_bindings(
        &part,
        rewrite_blips_with_embed(&drawing, &new_rid, &rels_builder),
        &rels_builder,
    );
    let with_meta = rewrite_blip_barcode_metadata(&with_embed, spec, alloc)?;
    let with_extent = rewrite_drawing_extent(&with_meta, spec.width_emu, spec.height_emu);
    let with_xfrm = update_picture_xfrm_ext(&with_extent, spec.width_emu, spec.height_emu, alloc);
    let updated_part = replace_element_in_part(&part, index, drawing_id, with_xfrm)?;

    let mut touched_parts = vec![target_part.clone(), media_id];
    if let Ok(rels_part) = rels_part_for(Some(target_part)) {
        push_unique_part(&mut touched_parts, rels_part);
    }
    for old_rid in &old_rids {
        gc_removed_drawing_rel(pkg, &updated_part, target_part, old_rid, &mut touched_parts)?;
    }

    commit_part_to_package(pkg, index, updated_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: vec![drawing_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{PartId, ResourceLimits};

    use crate::errors::StoreRejection;
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
        CONTENT_TYPE_STYLES, REL_TYPE_HEADER, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
    };
    use crate::ops::drawing::{
        DrawingAnchorSpec, DrawingCrop, DrawingPositionSpec, DrawingWrap, DrawingWrapText,
        HorizontalAlign, HorizontalPlacement, HorizontalRelativeFrom, VerticalPlacement,
        VerticalRelativeFrom,
    };
    use crate::ops::{TreeDocOp, find_element_in_part};
    use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
    use crate::package::OoxmlPackage;
    use crate::store::{StoryScope, TransactionOptions, TreeDocumentStore, TreePackageStore};
    use crate::tree::{NodeKind, OoxmlElement, OoxmlNode};

    const PNG_BYTES: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01";
    const JPEG_BYTES: &[u8] =
        b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00";
    const SVG_BYTES: &[u8] =
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10" fill="red"/></svg>"#;

    fn pkg_from_doc_xml(doc_xml: &str) -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .expect("zip fixture");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("open fixture")
            .0
    }

    fn assert_d9_parity(pkg: &OoxmlPackage) {
        let saved = pkg.to_bytes().expect("serialize");
        let (reopened, _) =
            OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
        for (part_id, part) in pkg.parts() {
            let reopened_part = reopened.part(part_id).expect("part survives reopen");
            assert_eq!(
                canonical_ooxml_fingerprint(part),
                canonical_ooxml_fingerprint(reopened_part)
            );
        }
        for (raw_id, raw_bytes) in pkg.raw_parts() {
            assert_eq!(
                reopened.raw_part(raw_id),
                Some(raw_bytes.as_slice()),
                "raw part `{}` mismatch across save/reopen",
                raw_id.as_str()
            );
        }
        let d1 = semantic_digest(pkg);
        let d2 = semantic_digest(&reopened);
        assert!(diff_semantic_digests(&d1, &d2).is_empty());
    }

    fn find_descendant_kind(elem: &OoxmlElement, kind: NodeKind) -> Option<&OoxmlElement> {
        if elem.kind == kind {
            return Some(elem);
        }
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find_map(|c| find_descendant_kind(c, kind))
    }

    fn verify_drawing_rejections(
        store: &mut TreeDocumentStore,
        drawing_id: rocx_contracts::NodeId,
        para_id: rocx_contracts::NodeId,
    ) {
        assert!(matches!(
            store.transact([TreeDocOp::SetDrawingMetadata {
                drawing_id,
                name: None,
                alt_text: None,
                title: None,
                hyperlink: Some(Some("javascript:alert(1)".to_owned())),
                decorative: None,
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
        assert!(matches!(
            store.transact([TreeDocOp::CropDrawing {
                drawing_id,
                crop: DrawingCrop {
                    left: 60_000,
                    top: 0,
                    right: 40_000,
                    bottom: 0,
                },
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
        assert!(matches!(
            store.transact([TreeDocOp::SetDrawingWrap {
                drawing_id,
                wrap: DrawingWrap::Tight {
                    wrap_text: DrawingWrapText::BothSides,
                    polygon: Some(vec![(0, 0), (100, 100)]),
                },
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
        assert!(matches!(
            store.transact([TreeDocOp::InsertDrawing {
                paragraph_id: para_id,
                offset: 0,
                width_emu: 0,
                height_emu: 914_400,
                content_type: "image/png".to_owned(),
                bytes: PNG_BYTES.to_vec(),
                name: "ZeroW".to_owned(),
                alt_text: None,
                anchor: None,
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
        assert!(matches!(
            store.transact([TreeDocOp::InsertDrawing {
                paragraph_id: para_id,
                offset: 0,
                width_emu: 100,
                height_emu: 100,
                content_type: "application/x-msdownload".to_owned(),
                bytes: vec![1, 2, 3],
                name: "BadMime".to_owned(),
                alt_text: None,
                anchor: None,
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
    }

    #[test]
    fn drawing_ops_manage_media_extent_crop_wrap_transform_and_sanitize_hlinks() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Image host</w:t></w:r></w:p>
                <w:p><w:r><w:t>Svg host</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
        let p0 = store.index().paragraphs()[0];
        let p1 = store.index().paragraphs()[1];

        let ins_c = store
            .transact([TreeDocOp::InsertDrawing {
                paragraph_id: p0,
                offset: 5,
                width_emu: 914_400,
                height_emu: 914_400,
                content_type: "image/png".to_owned(),
                bytes: PNG_BYTES.to_vec(),
                name: "Pic 1".to_owned(),
                alt_text: Some("Logo".to_owned()),
                anchor: None,
            }])
            .expect("insert PNG drawing");
        let drawing_id = ins_c.created_nodes[0];

        let media1 = PartId::new("word/media/image1.png").unwrap();
        assert_eq!(store.package().raw_part(&media1), Some(PNG_BYTES));
        assert_eq!(
            store
                .package()
                .content_types()
                .resolve("word/media/image1.png"),
            Some("image/png")
        );
        let main_id = store.package().main_part_id().clone();
        assert_eq!(
            store
                .package()
                .relationships()
                .for_owner(Some(&main_id))
                .iter()
                .filter(|r| r.rel_type == REL_TYPE_IMAGE)
                .count(),
            1
        );
        let d_elem = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
        assert!(find_descendant_kind(d_elem, NodeKind::InlineDrawing).is_some());
        assert!(find_descendant_kind(d_elem, NodeKind::Picture).is_some());

        store
            .transact([
                TreeDocOp::ResizeDrawing {
                    drawing_id,
                    width_emu: 1_828_800,
                    height_emu: 914_400,
                },
                TreeDocOp::CropDrawing {
                    drawing_id,
                    crop: DrawingCrop {
                        left: 10_000,
                        top: 5_000,
                        right: 10_000,
                        bottom: 5_000,
                    },
                },
                TreeDocOp::PositionDrawing {
                    drawing_id,
                    position: DrawingPositionSpec {
                        relative_from_h: HorizontalRelativeFrom::Margin,
                        horizontal: HorizontalPlacement::Align(HorizontalAlign::Center),
                        relative_from_v: VerticalRelativeFrom::Paragraph,
                        vertical: VerticalPlacement::OffsetEmu(360_000),
                    },
                },
                TreeDocOp::SetDrawingWrap {
                    drawing_id,
                    wrap: DrawingWrap::Tight {
                        wrap_text: DrawingWrapText::BothSides,
                        polygon: Some(vec![(0, 0), (21_600, 0), (21_600, 21_600), (0, 21_600)]),
                    },
                },
                TreeDocOp::TransformDrawing {
                    drawing_id,
                    rotation_60k: Some(5_400_000),
                    flip_h: Some(true),
                    flip_v: Some(false),
                },
            ])
            .expect("apply geometric drawing ops");
        let after_geom = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
        assert!(find_descendant_kind(after_geom, NodeKind::AnchoredDrawing).is_some());
        assert!(find_descendant_kind(after_geom, NodeKind::DrawingWrapTight).is_some());
        assert!(find_descendant_kind(after_geom, NodeKind::PictureSrcRect).is_some());

        verify_drawing_rejections(&mut store, drawing_id, p1);

        store
            .transact([TreeDocOp::SetDrawingMetadata {
                drawing_id,
                name: Some("Hero".to_owned()),
                alt_text: Some(Some("Updated alt".to_owned())),
                title: Some(Some("Hero Title".to_owned())),
                hyperlink: Some(Some("https://example.com/hero".to_owned())),
                decorative: None,
            }])
            .expect("SetDrawingMetadata with safe https link");
        assert!(
            store
                .package()
                .relationships()
                .for_owner(Some(&main_id))
                .iter()
                .any(|r| r.rel_type == REL_TYPE_HYPERLINK
                    && r.raw_target == "https://example.com/hero")
        );
        assert_d9_parity(store.package());

        store
            .transact([TreeDocOp::ReplaceDrawingResource {
                drawing_id,
                content_type: "image/jpeg".to_owned(),
                bytes: JPEG_BYTES.to_vec(),
            }])
            .expect("ReplaceDrawingResource");
        let media2 = PartId::new("word/media/image2.jpeg").unwrap();
        assert!(store.package().raw_part(&media1).is_none());
        assert_eq!(store.package().raw_part(&media2), Some(JPEG_BYTES));

        let svg_c = store
            .transact([TreeDocOp::InsertDrawing {
                paragraph_id: p1,
                offset: 0,
                width_emu: 500_000,
                height_emu: 500_000,
                content_type: "image/svg+xml".to_owned(),
                bytes: SVG_BYTES.to_vec(),
                name: "VectorLogo".to_owned(),
                alt_text: None,
                anchor: Some(DrawingAnchorSpec {
                    position: DrawingPositionSpec {
                        relative_from_h: HorizontalRelativeFrom::Column,
                        horizontal: HorizontalPlacement::OffsetEmu(0),
                        relative_from_v: VerticalRelativeFrom::Paragraph,
                        vertical: VerticalPlacement::OffsetEmu(0),
                    },
                    wrap: DrawingWrap::Square {
                        wrap_text: DrawingWrapText::BothSides,
                    },
                    behind_doc: false,
                    allow_overlap: true,
                }),
            }])
            .expect("insert SVG drawing");
        let svg_drawing_id = svg_c.created_nodes[0];
        let svg_part = PartId::new("word/media/image3.svg").unwrap();
        assert_eq!(store.package().raw_part(&svg_part), Some(SVG_BYTES));
        assert!(store.package().part(&svg_part).is_none());
        assert_d9_parity(store.package());

        store
            .transact([TreeDocOp::DeleteDrawing { drawing_id }])
            .expect("DeleteDrawing");
        assert!(find_element_in_part(store.package().main_part(), drawing_id).is_none());
        assert!(find_element_in_part(store.package().main_part(), svg_drawing_id).is_some());
        assert!(store.package().raw_part(&media2).is_none());
        assert!(
            !store
                .package()
                .relationships()
                .for_owner(Some(&main_id))
                .iter()
                .any(|r| r.rel_type == REL_TYPE_HYPERLINK)
        );
        assert_d9_parity(store.package());
    }

    #[test]
    fn drawing_media_rels_sync_across_package_store_undo_redo_and_headers() {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/></Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{OPC_RELS_NS}"><w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rId3"/></w:sectPr></w:body></w:document>"#
        );
        let hdr =
            format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr</w:t></w:r></w:p></w:hdr>"#);
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/header1.xml".to_owned(), hdr.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .expect("zip fixture");
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let mut pstore = TreePackageStore::new(pkg);

        let hdr_part_id = PartId::new("word/header1.xml").unwrap();
        let hdr_p0 = pstore.package().part(&hdr_part_id).unwrap().root.children[0]
            .as_element()
            .unwrap()
            .id;

        let hdr_scope = StoryScope::HeaderFooter {
            rel_id: "rId3".to_owned(),
        };
        let c1 = pstore
            .transact_story(
                hdr_scope.clone(),
                [TreeDocOp::InsertDrawing {
                    paragraph_id: hdr_p0,
                    offset: 0,
                    width_emu: 500_000,
                    height_emu: 500_000,
                    content_type: "image/png".to_owned(),
                    bytes: PNG_BYTES.to_vec(),
                    name: "HdrLogo".to_owned(),
                    alt_text: None,
                    anchor: None,
                }],
                TransactionOptions::default(),
            )
            .expect("insert drawing in header");
        let d_id = c1.created_nodes[0];
        let media1 = PartId::new("word/media/image1.png").unwrap();
        assert_eq!(pstore.package().raw_part(&media1), Some(PNG_BYTES));
        assert_eq!(
            pstore
                .package()
                .relationships()
                .for_owner(Some(&hdr_part_id))
                .len(),
            1
        );

        pstore
            .transact_story(
                hdr_scope.clone(),
                [TreeDocOp::SetDrawingMetadata {
                    drawing_id: d_id,
                    name: None,
                    alt_text: None,
                    title: None,
                    hyperlink: Some(Some("https://hdr.example".to_owned())),
                    decorative: None,
                }],
                TransactionOptions::default(),
            )
            .expect("add drawing hyperlink");
        assert_eq!(
            pstore
                .package()
                .relationships()
                .for_owner(Some(&hdr_part_id))
                .len(),
            2
        );

        pstore
            .transact_story(
                hdr_scope,
                [TreeDocOp::DeleteDrawing { drawing_id: d_id }],
                TransactionOptions::default(),
            )
            .expect("delete drawing in header");
        assert!(pstore.package().raw_part(&media1).is_none());
        assert!(
            pstore
                .package()
                .relationships()
                .for_owner(Some(&hdr_part_id))
                .is_empty()
        );

        // Undo Delete -> restores media + 2 rels.
        assert!(pstore.undo().is_some());
        assert_eq!(pstore.package().raw_part(&media1), Some(PNG_BYTES));
        assert_eq!(
            pstore
                .package()
                .relationships()
                .for_owner(Some(&hdr_part_id))
                .len(),
            2
        );

        // Undo Metadata -> restores 1 rel.
        assert!(pstore.undo().is_some());
        assert_eq!(
            pstore
                .package()
                .relationships()
                .for_owner(Some(&hdr_part_id))
                .len(),
            1
        );

        // Undo Insert -> removes media & header drawing.
        assert!(pstore.undo().is_some());
        assert!(pstore.package().raw_part(&media1).is_none());
        assert!(
            pstore
                .package()
                .relationships()
                .for_owner(Some(&hdr_part_id))
                .is_empty()
        );

        // Redo all three back to clean deletion state.
        assert!(pstore.redo().is_some());
        assert_eq!(pstore.package().raw_part(&media1), Some(PNG_BYTES));
        assert!(pstore.redo().is_some());
        assert_eq!(
            pstore
                .package()
                .relationships()
                .for_owner(Some(&hdr_part_id))
                .len(),
            2
        );
        assert!(pstore.redo().is_some());
        assert!(pstore.package().raw_part(&media1).is_none());
        assert_d9_parity(pstore.package());
    }

    #[test]
    fn drawing_opacity_and_behind_doc_ops_round_trip_and_validate() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Opacity host</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
        let p0 = store.index().paragraphs()[0];

        let ins = store
            .transact([TreeDocOp::InsertDrawing {
                paragraph_id: p0,
                offset: 0,
                width_emu: 914_400,
                height_emu: 914_400,
                content_type: "image/png".to_owned(),
                bytes: PNG_BYTES.to_vec(),
                name: "Pic 1".to_owned(),
                alt_text: None,
                anchor: None,
            }])
            .expect("insert drawing");
        let drawing_id = ins.created_nodes[0];

        // Out-of-range opacity values must be rejected.
        assert!(matches!(
            store.transact([TreeDocOp::SetDrawingOpacity {
                drawing_id,
                opacity_pct_1000: -1,
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
        assert!(matches!(
            store.transact([TreeDocOp::SetDrawingOpacity {
                drawing_id,
                opacity_pct_1000: 100_001,
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));

        // BehindDoc on inline drawing must be rejected cleanly.
        assert!(matches!(
            store.transact([TreeDocOp::SetDrawingBehindDoc {
                drawing_id,
                behind_doc: true,
            }]),
            Err(StoreRejection::InvalidOperation(_))
        ));

        // Set 45% opacity -> creates <a:alphaModFix amt="45000"/>.
        store
            .transact([TreeDocOp::SetDrawingOpacity {
                drawing_id,
                opacity_pct_1000: 45_000,
            }])
            .expect("set opacity 45%");
        let d_elem = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
        let blip = find_descendant_kind(d_elem, NodeKind::PictureBlip).unwrap();
        let alpha = blip
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.local_name.as_ref() == "alphaModFix")
            .expect("alphaModFix child present");
        assert_eq!(
            alpha.attr(&crate::namespaces::XmlNamespace::None, "amt"),
            Some("45000")
        );
        assert_d9_parity(store.package());

        // Reset to 100% -> omits <a:alphaModFix>.
        store
            .transact([TreeDocOp::SetDrawingOpacity {
                drawing_id,
                opacity_pct_1000: 100_000,
            }])
            .expect("reset opacity 100%");
        let d_reset = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
        let blip_reset = find_descendant_kind(d_reset, NodeKind::PictureBlip).unwrap();
        assert!(
            blip_reset
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .all(|e| e.local_name.as_ref() != "alphaModFix")
        );

        // Promote to floating wrapNone and toggle behindDoc with undo/redo.
        store
            .transact([TreeDocOp::SetDrawingWrap {
                drawing_id,
                wrap: DrawingWrap::None,
            }])
            .expect("wrap none");
        store
            .transact([TreeDocOp::SetDrawingBehindDoc {
                drawing_id,
                behind_doc: true,
            }])
            .expect("set behindDoc=1");
        let d_behind = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
        let anchor_behind = find_descendant_kind(d_behind, NodeKind::AnchoredDrawing).unwrap();
        assert_eq!(
            anchor_behind.attr(&crate::namespaces::XmlNamespace::None, "behindDoc"),
            Some("1")
        );
        assert_d9_parity(store.package());

        assert!(store.undo().is_some());
        let d_front = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
        let anchor_front = find_descendant_kind(d_front, NodeKind::AnchoredDrawing).unwrap();
        assert_eq!(
            anchor_front.attr(&crate::namespaces::XmlNamespace::None, "behindDoc"),
            Some("0")
        );
        assert!(store.redo().is_some());
        let d_redo = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
        let anchor_redo = find_descendant_kind(d_redo, NodeKind::AnchoredDrawing).unwrap();
        assert_eq!(
            anchor_redo.attr(&crate::namespaces::XmlNamespace::None, "behindDoc"),
            Some("1")
        );
    }

    #[test]
    fn drawing_effects_and_compression_persist_undo_and_validate() {
        use rocx_contracts::{ImageColorMode, ImageEffectsSpec};

        use crate::namespaces::{ROCX_IMAGE_ADJUST_EXT_URI, XmlNamespace};
        use crate::ops::drawing::{CompressedImageTarget, read_drawing_effects};
        use crate::package_edit::validate_package_invariants;

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Img</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc_xml));
        let pid = store.index().paragraphs()[0];
        let insert_ch = store
            .transact([TreeDocOp::InsertDrawing {
                paragraph_id: pid,
                offset: 3,
                width_emu: 914_400,
                height_emu: 914_400,
                content_type: "image/png".to_owned(),
                bytes: PNG_BYTES.to_vec(),
                name: "Pic1".to_owned(),
                alt_text: None,
                anchor: None,
            }])
            .expect("insert drawing");
        let drawing_id = *insert_ch.created_nodes.last().unwrap();

        // Apply full effects covering <a:lum>, <a:biLevel>, <a:hsl>, and <a:extLst> gamma/RGB.
        let fx = ImageEffectsSpec {
            color_mode: ImageColorMode::BlackWhite,
            brightness: 25,
            contrast: -15,
            saturation: 40,
            gamma: 1.8,
            red_offset: 12,
            green_offset: -8,
            blue_offset: 5,
            bilevel_threshold: 160,
            ..ImageEffectsSpec::default()
        };
        store
            .transact([TreeDocOp::SetDrawingEffects {
                drawing_id,
                effects: fx,
            }])
            .expect("set drawing effects");
        let d_elem = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
        let blip = find_descendant_kind(d_elem, NodeKind::PictureBlip).unwrap();
        assert!(
            blip.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.local_name.as_ref() == "lum")
        );
        assert!(
            blip.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.local_name.as_ref() == "biLevel")
        );
        assert!(
            blip.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.local_name.as_ref() == "hsl")
        );
        assert!(
            blip.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| {
                    e.local_name.as_ref() == "extLst"
                        && e.children
                            .iter()
                            .filter_map(OoxmlNode::as_element)
                            .any(|ext| {
                                ext.local_name.as_ref() == "ext"
                                    && ext.attr(&XmlNamespace::None, "uri")
                                        == Some(ROCX_IMAGE_ADJUST_EXT_URI)
                            })
                })
        );
        assert_eq!(read_drawing_effects(d_elem), fx);
        assert_d9_parity(store.package());
        validate_package_invariants(store.package()).expect("valid package with effects");

        // Grayscale writes <a:grayscl/> and omits <a:biLevel>.
        let gray = ImageEffectsSpec {
            color_mode: ImageColorMode::Grayscale,
            bilevel_threshold: 210,
            ..ImageEffectsSpec::default()
        };
        store
            .transact([TreeDocOp::SetDrawingEffects {
                drawing_id,
                effects: gray,
            }])
            .expect("set grayscale");
        let d_gray = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
        let blip_gray = find_descendant_kind(d_gray, NodeKind::PictureBlip).unwrap();
        assert!(
            blip_gray
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.local_name.as_ref() == "grayscl")
        );
        assert!(
            blip_gray
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .all(|e| e.local_name.as_ref() != "biLevel")
        );
        assert_eq!(
            read_drawing_effects(d_gray).color_mode,
            ImageColorMode::Grayscale
        );

        // Identity clears all filter elements cleanly.
        store
            .transact([TreeDocOp::SetDrawingEffects {
                drawing_id,
                effects: ImageEffectsSpec::default(),
            }])
            .expect("reset effects");
        let d_id = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
        let blip_id = find_descendant_kind(d_id, NodeKind::PictureBlip).unwrap();
        assert!(blip_id.children.is_empty());
        assert!(read_drawing_effects(d_id).is_identity());

        // Crop then CompressDrawingImages converting PNG -> JPEG and clearing baked <a:srcRect>.
        store
            .transact([TreeDocOp::CropDrawing {
                drawing_id,
                crop: DrawingCrop {
                    left: 10_000,
                    top: 10_000,
                    right: 10_000,
                    bottom: 10_000,
                },
            }])
            .expect("crop");
        let png_part = PartId::new("word/media/image1.png").unwrap();
        assert!(store.package().raw_part(&png_part).is_some());

        store
            .transact([TreeDocOp::CompressDrawingImages {
                targets: vec![CompressedImageTarget {
                    part_id: None,
                    drawing_id,
                    content_type: "image/jpeg".to_owned(),
                    bytes: JPEG_BYTES.to_vec(),
                    reset_crop: true,
                }],
            }])
            .expect("compress PNG -> JPEG");
        validate_package_invariants(store.package()).expect("valid package after compress");
        assert!(store.package().raw_part(&png_part).is_none());
        let d_comp = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
        assert!(find_descendant_kind(d_comp, NodeKind::PictureSrcRect).is_none());
        assert_d9_parity(store.package());

        // Atomic undo restores original PNG and <a:srcRect>; redo reapplies JPEG.
        assert!(store.undo().is_some());
        validate_package_invariants(store.package()).expect("valid package after undo");
        assert_eq!(store.package().raw_part(&png_part), Some(PNG_BYTES));
        let d_undone = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
        assert!(find_descendant_kind(d_undone, NodeKind::PictureSrcRect).is_some());

        assert!(store.redo().is_some());
        validate_package_invariants(store.package()).expect("valid package after redo");
        assert!(store.package().raw_part(&png_part).is_none());
    }

    #[test]
    fn word_authored_washout_lum_parses_as_washout_and_compress_rejects_media_card() {
        use rocx_contracts::{ImageColorMode, ImageEffectsSpec};

        use crate::namespaces::{DRAWINGML_NS, PIC_NS, WML_NS, WP_NS, XmlNamespace};
        use crate::ops::drawing::{CompressedImageTarget, read_drawing_effects};
        use crate::ops::{EmbeddedMediaSpec, TreeDocOp};

        let r_ns = XmlNamespace::Rels.as_str();
        let word_washout_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}" xmlns:r="{r_ns}"><w:body><w:p><w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="1" name="Wash"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Wash"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId1"><a:lum bright="70000" contrast="-70000"/></a:blip><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p><w:sectPr/></w:body></w:document>"#
        );
        let word_store = TreeDocumentStore::new(pkg_from_doc_xml(&word_washout_xml));
        let drawing_id = word_store.index().drawings()[0];
        let d_elem = find_element_in_part(word_store.package().main_part(), drawing_id).unwrap();
        assert_eq!(
            read_drawing_effects(d_elem),
            ImageEffectsSpec {
                color_mode: ImageColorMode::Washout,
                brightness: 0,
                contrast: 0,
                ..ImageEffectsSpec::default()
            }
        );

        // Grayscale + 70/-70 must stay Grayscale rather than collapsing into Washout.
        let gray_lum_xml = word_washout_xml.replace(
            r#"<a:lum bright="70000" contrast="-70000"/>"#,
            r#"<a:grayscl/><a:lum bright="70000" contrast="-70000"/>"#,
        );
        let gray_store = TreeDocumentStore::new(pkg_from_doc_xml(&gray_lum_xml));
        let gd_elem = find_element_in_part(
            gray_store.package().main_part(),
            gray_store.index().drawings()[0],
        )
        .unwrap();
        assert_eq!(
            read_drawing_effects(gd_elem),
            ImageEffectsSpec {
                color_mode: ImageColorMode::Grayscale,
                brightness: 70,
                contrast: -70,
                ..ImageEffectsSpec::default()
            }
        );

        // Rocx-authored Normal with explicit 70/-70 keeps Normal on round-trip.
        let mut norm_store = TreeDocumentStore::new(pkg_from_doc_xml(&format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Img</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
        )));
        let pid = norm_store.index().paragraphs()[0];
        let ins = norm_store
            .transact([TreeDocOp::InsertDrawing {
                paragraph_id: pid,
                offset: 0,
                width_emu: 914_400,
                height_emu: 914_400,
                content_type: "image/png".to_owned(),
                bytes: PNG_BYTES.to_vec(),
                name: "Norm".to_owned(),
                alt_text: None,
                anchor: None,
            }])
            .expect("insert drawing");
        let norm_did = *ins.created_nodes.last().unwrap();
        let norm_fx = ImageEffectsSpec {
            color_mode: ImageColorMode::Normal,
            brightness: 70,
            contrast: -70,
            ..ImageEffectsSpec::default()
        };
        norm_store
            .transact([TreeDocOp::SetDrawingEffects {
                drawing_id: norm_did,
                effects: norm_fx,
            }])
            .expect("set Normal 70/-70");
        let norm_elem = find_element_in_part(norm_store.package().main_part(), norm_did).unwrap();
        assert_eq!(read_drawing_effects(norm_elem), norm_fx);

        // CompressDrawingImages must reject embedded media cards directly.
        let mut media_store = TreeDocumentStore::new(pkg_from_doc_xml(&format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>M</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
        )));
        let m_pid = media_store.index().paragraphs()[0];
        let m_ins = media_store
            .transact([TreeDocOp::InsertEmbeddedMedia {
                paragraph_id: m_pid,
                offset: 0,
                spec: EmbeddedMediaSpec::LocalMedia {
                    filename: "clip.mp4".to_owned(),
                    bytes: b"\x00\x00\x00\x18ftypmp42".to_vec(),
                    label: Some("Clip".to_owned()),
                    width_emu: None,
                    height_emu: None,
                    poster_image: Some(crate::ops::MediaPosterImage {
                        content_type: "image/png".to_owned(),
                        bytes: PNG_BYTES.to_vec(),
                    }),
                    anchor: None,
                },
            }])
            .expect("insert local media");
        let media_did = m_ins.created_nodes[0];
        assert!(matches!(
            media_store.transact([TreeDocOp::CompressDrawingImages {
                targets: vec![CompressedImageTarget {
                    part_id: None,
                    drawing_id: media_did,
                    content_type: "image/jpeg".to_owned(),
                    bytes: JPEG_BYTES.to_vec(),
                    reset_crop: false,
                }],
            }]),
            Err(StoreRejection::InvalidOperation(_))
        ));
    }

    #[test]
    fn compress_drawing_images_handles_in_place_shared_and_cross_part_media() {
        use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS, XmlNamespace};
        use crate::opc::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS,
            CONTENT_TYPE_STYLES, REL_TYPE_HEADER, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT,
            REL_TYPE_STYLES, write_zip_deterministic,
        };
        use crate::ops::drawing::CompressedImageTarget;
        use crate::package_edit::validate_package_invariants;

        fn collect_drawings(root: &OoxmlElement) -> Vec<rocx_contracts::NodeId> {
            let mut out = Vec::new();
            let mut stack = vec![root];
            while let Some(el) = stack.pop() {
                if el.kind == NodeKind::Drawing {
                    out.push(el.id);
                }
                for child in el.children.iter().rev() {
                    if let Some(ch_el) = child.as_element() {
                        stack.push(ch_el);
                    }
                }
            }
            out
        }

        // Distinct valid-prefix PNG payload for compressed replacement.
        let mut alt_png = PNG_BYTES.to_vec();
        alt_png.extend_from_slice(b"ALT_BYTES");

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdHdr1" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdImg1" Type="{REL_TYPE_IMAGE}" Target="media/image1.png"/></Relationships>"#
        );
        let hdr_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdHImg" Type="{REL_TYPE_IMAGE}" Target="media/hdr.png"/></Relationships>"#
        );
        let drawing_xml = |id: u32, rid: &str| {
            format!(
                r#"<w:drawing xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="{id}" name="Pic{id}"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{id}" name="Pic{id}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rid}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>"#
            )
        };
        let r_ns = XmlNamespace::Rels.as_str();
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{r_ns}"><w:body><w:p><w:r>{}</w:r><w:r>{}</w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rIdHdr1"/></w:sectPr></w:body></w:document>"#,
            drawing_xml(1, "rIdImg1"),
            drawing_xml(2, "rIdImg1"),
        );
        let hdr_xml = format!(
            r#"<w:hdr xmlns:w="{WML_NS}" xmlns:r="{r_ns}"><w:p><w:r>{}</w:r></w:p></w:hdr>"#,
            drawing_xml(3, "rIdHImg"),
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            (
                "word/_rels/header1.xml.rels".to_owned(),
                hdr_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/header1.xml".to_owned(), hdr_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/media/image1.png".to_owned(), PNG_BYTES),
            ("word/media/hdr.png".to_owned(), PNG_BYTES),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        let mut store = TreeDocumentStore::new(pkg);

        let body_drawings = collect_drawings(&store.package().main_part().root);
        assert_eq!(body_drawings.len(), 2);
        let d1 = body_drawings[0];
        let d2 = body_drawings[1];

        let hdr_part_id = PartId::new("word/header1.xml").unwrap();
        let hdr_part = store.package().part(&hdr_part_id).unwrap();
        let d_hdr = collect_drawings(&hdr_part.root)[0];

        let shared_media = PartId::new("word/media/image1.png").unwrap();
        let hdr_media = PartId::new("word/media/hdr.png").unwrap();

        // 1. Partial shared-media update (only d1) MUST NOT overwrite shared_media in place.
        store
            .transact([TreeDocOp::CompressDrawingImages {
                targets: vec![CompressedImageTarget {
                    part_id: None,
                    drawing_id: d1,
                    content_type: "image/png".to_owned(),
                    bytes: alt_png.clone(),
                    reset_crop: false,
                }],
            }])
            .expect("partial shared-media compress allocates separate media");
        assert_eq!(store.package().raw_part(&shared_media), Some(PNG_BYTES));
        let d1_blip = find_descendant_kind(
            find_element_in_part(store.package().main_part(), d1).unwrap(),
            NodeKind::PictureBlip,
        )
        .unwrap();
        let d2_blip = find_descendant_kind(
            find_element_in_part(store.package().main_part(), d2).unwrap(),
            NodeKind::PictureBlip,
        )
        .unwrap();
        assert_ne!(
            d1_blip.attr(&crate::namespaces::XmlNamespace::Rels, "embed"),
            d2_blip.attr(&crate::namespaces::XmlNamespace::Rels, "embed")
        );
        validate_package_invariants(store.package()).expect("valid after partial shared compress");
        assert!(store.undo().is_some());
        assert_eq!(store.package().raw_part(&shared_media), Some(PNG_BYTES));

        // 2. Collective same-MIME update (both d1 & d2 + header1.xml) updates shared_media and hdr_media in place!
        let part_count_before = store.package().raw_parts().len();
        store
            .transact([TreeDocOp::CompressDrawingImages {
                targets: vec![
                    CompressedImageTarget {
                        part_id: None,
                        drawing_id: d1,
                        content_type: "image/png".to_owned(),
                        bytes: alt_png.clone(),
                        reset_crop: false,
                    },
                    CompressedImageTarget {
                        part_id: None,
                        drawing_id: d2,
                        content_type: "image/png".to_owned(),
                        bytes: alt_png.clone(),
                        reset_crop: false,
                    },
                    CompressedImageTarget {
                        part_id: Some(hdr_part_id.clone()),
                        drawing_id: d_hdr,
                        content_type: "image/jpeg".to_owned(),
                        bytes: JPEG_BYTES.to_vec(),
                        reset_crop: false,
                    },
                ],
            }])
            .expect("in-place shared + cross-part header compress");
        assert_eq!(
            store.package().raw_part(&shared_media),
            Some(alt_png.as_slice())
        );
        assert_eq!(store.package().raw_parts().len(), part_count_before);
        // Header converted PNG -> JPEG, so old hdr.png GC'd and header1.xml rewritten.
        assert!(store.package().raw_part(&hdr_media).is_none());
        validate_package_invariants(store.package())
            .expect("valid after in-place + header compress");
        assert_d9_parity(store.package());

        assert!(store.undo().is_some());
        assert_eq!(store.package().raw_part(&shared_media), Some(PNG_BYTES));
        assert_eq!(store.package().raw_part(&hdr_media), Some(PNG_BYTES));
        validate_package_invariants(store.package()).expect("valid after undo");
    }

    #[test]
    fn insert_and_compress_drawing_accept_image_jxl() {
        use crate::ops::drawing::CompressedImageTarget;
        use crate::package_edit::validate_package_invariants;

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Img</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc_xml));
        let para_id = store.index().paragraphs()[0];
        let jxl_bytes = vec![0xFF, 0x0A, 0x10, 0x20, 0x30];

        let summary = store
            .transact([TreeDocOp::InsertDrawing {
                paragraph_id: para_id,
                offset: 0,
                width_emu: 914_400,
                height_emu: 914_400,
                content_type: "image/jxl".to_owned(),
                bytes: jxl_bytes.clone(),
                name: "JxlPic".to_owned(),
                alt_text: None,
                anchor: None,
            }])
            .expect("insert jxl drawing");
        let drawing_id = *summary.created_nodes.last().unwrap();
        let jxl_part = store
            .package()
            .raw_parts()
            .keys()
            .find(|id| id.as_str().ends_with(".jxl"))
            .cloned()
            .expect("jxl media part created");
        assert_eq!(
            store.package().content_types().resolve(jxl_part.as_str()),
            Some("image/jxl")
        );
        assert_eq!(
            store.package().raw_part(&jxl_part),
            Some(jxl_bytes.as_slice())
        );

        let mut png_store = TreeDocumentStore::new(pkg_from_doc_xml(&doc_xml));
        let png_para_id = png_store.index().paragraphs()[0];
        let png_sum = png_store
            .transact([TreeDocOp::InsertDrawing {
                paragraph_id: png_para_id,
                offset: 0,
                width_emu: 914_400,
                height_emu: 914_400,
                content_type: "image/png".to_owned(),
                bytes: PNG_BYTES.to_vec(),
                name: "PngPic".to_owned(),
                alt_text: None,
                anchor: None,
            }])
            .expect("insert png");
        let png_drawing = *png_sum.created_nodes.last().unwrap();
        let compressed_jxl = vec![
            0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A, 0x01,
        ];
        png_store
            .transact([TreeDocOp::CompressDrawingImages {
                targets: vec![CompressedImageTarget {
                    part_id: None,
                    drawing_id: png_drawing,
                    content_type: "image/jxl".to_owned(),
                    bytes: compressed_jxl.clone(),
                    reset_crop: false,
                }],
            }])
            .expect("compress png to jxl");
        let out_jxl = png_store
            .package()
            .raw_parts()
            .keys()
            .find(|id| id.as_str().ends_with(".jxl"))
            .cloned()
            .expect("compressed jxl media part");
        assert_eq!(
            png_store
                .package()
                .content_types()
                .resolve(out_jxl.as_str()),
            Some("image/jxl")
        );
        assert_eq!(
            png_store.package().raw_part(&out_jxl),
            Some(compressed_jxl.as_slice())
        );
        assert_ne!(drawing_id, rocx_contracts::NodeId(0));
        validate_package_invariants(png_store.package()).expect("valid jxl package");
    }

    fn test_insert_textbox(
        store: &mut TreeDocumentStore,
        p0: rocx_contracts::NodeId,
        name: &str,
        text: &str,
    ) -> rocx_contracts::NodeId {
        use super::{ShapeInsertSpec, ShapeVerticalAnchor};
        use rocx_contracts::{ShapePresetKind, ShapeStrokeDash};

        let ch = store
            .transact([TreeDocOp::InsertShape {
                paragraph_id: p0,
                offset: 0,
                spec: ShapeInsertSpec {
                    preset: ShapePresetKind::Rect,
                    width_emu: 1_828_800,
                    height_emu: 457_200,
                    name: name.to_owned(),
                    alt_text: None,
                    fill_hex: Some("FFFFFF".to_owned()),
                    stroke_hex: Some("000000".to_owned()),
                    stroke_width_emu: 9_525,
                    stroke_dash: ShapeStrokeDash::Solid,
                    is_textbox: true,
                    body_text: Some(text.to_owned()),
                    vertical_anchor: ShapeVerticalAnchor::Top,
                    text_insets: None,
                    head_end: None,
                    tail_end: None,
                },
                anchor: None,
            }])
            .expect("insert textbox");
        *ch.created_nodes
            .iter()
            .find(|&&id| {
                find_element_in_part(store.package().main_part(), id)
                    .is_some_and(|e| e.kind == NodeKind::Drawing)
            })
            .expect("tbx id")
    }

    fn test_verify_shape_insert_and_update(
        store: &mut TreeDocumentStore,
        main_part: &PartId,
        p0: rocx_contracts::NodeId,
    ) {
        use super::{
            ShapeInsertSpec, ShapeTextInsets, ShapeUpdateSpec, ShapeVerticalAnchor,
            read_shape_summary,
        };
        use crate::package_edit::validate_package_invariants;
        use rocx_contracts::{ShapePresetKind, ShapeStrokeDash};

        let ins_shape = store
            .transact([TreeDocOp::InsertShape {
                paragraph_id: p0,
                offset: 0,
                spec: ShapeInsertSpec {
                    preset: ShapePresetKind::Star5,
                    width_emu: 1_828_800,
                    height_emu: 914_400,
                    name: "Star1".to_owned(),
                    alt_text: Some("A star".to_owned()),
                    fill_hex: Some("336699".to_owned()),
                    stroke_hex: Some("112233".to_owned()),
                    stroke_width_emu: 12_700,
                    stroke_dash: ShapeStrokeDash::Solid,
                    is_textbox: false,
                    body_text: None,
                    vertical_anchor: ShapeVerticalAnchor::Top,
                    text_insets: None,
                    head_end: None,
                    tail_end: None,
                },
                anchor: None,
            }])
            .expect("insert shape");
        let shape_id = *ins_shape
            .created_nodes
            .iter()
            .find(|&&id| {
                find_element_in_part(store.package().main_part(), id)
                    .is_some_and(|e| e.kind == NodeKind::Drawing)
            })
            .expect("created shape drawing id");
        let sum0 = read_shape_summary(store.package(), main_part, shape_id).expect("summary");
        assert_eq!(sum0.preset, Some(ShapePresetKind::Star5));
        assert_eq!(sum0.fill_hex.as_deref(), Some("336699"));
        assert!(!sum0.is_textbox);
        validate_package_invariants(store.package()).expect("valid after insert shape");

        store
            .transact([TreeDocOp::UpdateShapeStyle {
                drawing_id: shape_id,
                update: ShapeUpdateSpec {
                    preset: Some(ShapePresetKind::Heart),
                    fill_hex: Some(Some("FF5500".to_owned())),
                    stroke_hex: Some(Some("224466".to_owned())),
                    stroke_width_emu: Some(25_400),
                    stroke_dash: Some(ShapeStrokeDash::DashDot),
                    vertical_anchor: Some(ShapeVerticalAnchor::Center),
                    text_insets: Some(ShapeTextInsets {
                        left_emu: 36_000,
                        top_emu: 18_000,
                        right_emu: 36_000,
                        bottom_emu: 18_000,
                    }),
                    body_text: Some("Hello Heart".to_owned()),
                },
            }])
            .expect("update shape style");
        let sum1 = read_shape_summary(store.package(), main_part, shape_id).expect("summary 1");
        assert_eq!(sum1.preset, Some(ShapePresetKind::Heart));
        assert_eq!(sum1.fill_hex.as_deref(), Some("FF5500"));
        assert_eq!(sum1.stroke_hex.as_deref(), Some("224466"));
        assert_eq!(sum1.stroke_width_emu, Some(25_400));
        assert_eq!(sum1.stroke_dash, ShapeStrokeDash::DashDot);
        assert_eq!(sum1.vertical_anchor, ShapeVerticalAnchor::Center);
        assert_eq!(sum1.text_insets.left_emu, 36_000);
        assert!(sum1.is_textbox);
        assert_eq!(sum1.body_text, "Hello Heart");
        validate_package_invariants(store.package()).expect("valid after update shape style");

        for preset in [
            ShapePresetKind::Snip1Rect,
            ShapePresetKind::WedgeRoundRectCallout,
        ] {
            let res = store
                .transact([TreeDocOp::InsertShape {
                    paragraph_id: p0,
                    offset: 0,
                    spec: ShapeInsertSpec {
                        preset,
                        width_emu: 914_400,
                        height_emu: 457_200,
                        name: format!("Shape-{}", preset.as_prst_str()),
                        alt_text: None,
                        fill_hex: None,
                        stroke_hex: None,
                        stroke_width_emu: 12_700,
                        stroke_dash: ShapeStrokeDash::Solid,
                        is_textbox: false,
                        body_text: None,
                        vertical_anchor: ShapeVerticalAnchor::Top,
                        text_insets: None,
                        head_end: None,
                        tail_end: None,
                    },
                    anchor: None,
                }])
                .expect("insert snip/callout preset");
            let id = *res
                .created_nodes
                .iter()
                .find(|&&id| {
                    find_element_in_part(store.package().main_part(), id)
                        .is_some_and(|e| e.kind == NodeKind::Drawing)
                })
                .expect("created drawing id");
            let summary = read_shape_summary(store.package(), main_part, id).expect("summary");
            assert_eq!(summary.preset, Some(preset));
        }

        // Line shape with both arrow heads emits <a:headEnd> and <a:tailEnd>.
        let arr = store
            .transact([TreeDocOp::InsertShape {
                paragraph_id: p0,
                offset: 0,
                spec: ShapeInsertSpec {
                    preset: ShapePresetKind::Line,
                    width_emu: 914_400,
                    height_emu: 914_400,
                    fill_hex: None,
                    head_end: Some("triangle".to_owned()),
                    tail_end: Some("stealth".to_owned()),
                    ..ShapeInsertSpec::default()
                },
                anchor: None,
            }])
            .expect("insert arrow line");
        assert!(!arr.created_nodes.is_empty());
        let doc_xml = String::from_utf8(
            crate::serialize_ooxml_part(store.package().part(main_part).expect("main part"))
                .expect("serialize doc xml"),
        )
        .expect("utf8 xml");
        assert!(doc_xml.contains(r#"<a:headEnd type="triangle"/>"#));
        assert!(doc_xml.contains(r#"<a:tailEnd type="stealth"/>"#));
        assert!(
            store
                .transact([TreeDocOp::InsertShape {
                    paragraph_id: p0,
                    offset: 0,
                    spec: ShapeInsertSpec {
                        preset: ShapePresetKind::Line,
                        head_end: Some("bogus".to_owned()),
                        ..ShapeInsertSpec::default()
                    },
                    anchor: None,
                }])
                .is_err()
        );
        validate_package_invariants(store.package()).expect("valid after snip/callout presets");
    }

    fn test_assert_cycle_and_bound_rejections(
        store: &mut TreeDocumentStore,
        p0: rocx_contracts::NodeId,
        box1: rocx_contracts::NodeId,
        box2: rocx_contracts::NodeId,
        box3: rocx_contracts::NodeId,
    ) {
        for (src, dst) in [(box1, box1), (box2, box1), (box3, box2), (box3, box1)] {
            assert!(
                store
                    .transact([TreeDocOp::LinkTextBoxes {
                        source_drawing_id: src,
                        target_drawing_id: dst,
                    }])
                    .is_err()
            );
        }

        let mut chain_boxes = vec![box1, box2];
        for idx in 3..=32 {
            let b = test_insert_textbox(store, p0, &format!("Box{idx}"), "");
            let prev = *chain_boxes.last().unwrap();
            store
                .transact([TreeDocOp::LinkTextBoxes {
                    source_drawing_id: prev,
                    target_drawing_id: b,
                }])
                .unwrap_or_else(|e| panic!("link box {idx} failed: {e:?}"));
            chain_boxes.push(b);
        }
        let box33 = test_insert_textbox(store, p0, "Box33", "");
        assert!(
            store
                .transact([TreeDocOp::LinkTextBoxes {
                    source_drawing_id: box1,
                    target_drawing_id: box33,
                }])
                .is_err(),
            "chain > 32 boxes must be rejected"
        );
    }

    #[test]
    fn shape_insert_style_and_linked_textbox_chain_round_trip_and_reject_cycles() {
        use super::read_shape_summary;
        use crate::package_edit::validate_package_invariants;

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Anchor</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = pkg_from_doc_xml(&doc);
        let main_part = pkg.main_part_id().clone();
        let mut store = TreeDocumentStore::new(pkg);
        let p0 = store.index().paragraphs()[0];

        test_verify_shape_insert_and_update(&mut store, &main_part, p0);

        let box1 = test_insert_textbox(&mut store, p0, "Box1", "Para 1");
        let box2 = test_insert_textbox(&mut store, p0, "Box2", "Para 2");
        let box3 = test_insert_textbox(&mut store, p0, "Box3", "Para 3");

        store
            .transact([TreeDocOp::LinkTextBoxes {
                source_drawing_id: box1,
                target_drawing_id: box2,
            }])
            .expect("link box1 -> box2");
        let s1 = read_shape_summary(store.package(), &main_part, box1).unwrap();
        let s2 = read_shape_summary(store.package(), &main_part, box2).unwrap();
        assert!(s1.linked_txbx_id.is_some());
        assert_eq!(s1.linked_txbx_seq, Some(0));
        assert_eq!(s1.body_text, "Para 1\nPara 2");
        assert_eq!(s2.linked_txbx_id, s1.linked_txbx_id);
        assert_eq!(s2.linked_txbx_seq, Some(1));
        validate_package_invariants(store.package()).expect("valid after link");

        test_assert_cycle_and_bound_rejections(&mut store, p0, box1, box2, box3);

        let snap_linked = store.snapshot();
        store
            .transact([TreeDocOp::UnlinkTextBox { drawing_id: box2 }])
            .expect("unlink box2");
        let s2_unlinked = read_shape_summary(store.package(), &main_part, box2).unwrap();
        assert_eq!(s2_unlinked.linked_txbx_id, None);
        assert_eq!(s2_unlinked.linked_txbx_seq, None);
        validate_package_invariants(store.package()).expect("valid after unlink");

        assert!(store.undo().is_some());
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            canonical_ooxml_fingerprint(snap_linked.main_part())
        );
        assert!(store.redo().is_some());
        assert_d9_parity(store.package());
    }

    fn verify_3box_middle_and_head_unlink_and_routing() {
        use super::{ShapeUpdateSpec, read_shape_summary};
        use crate::package_edit::validate_package_invariants;

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Host</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = pkg_from_doc_xml(&doc);
        let main_part = pkg.main_part_id().clone();
        let mut store = TreeDocumentStore::new(pkg);
        let p0 = store.index().paragraphs()[0];

        let b_a = test_insert_textbox(&mut store, p0, "A", "Alpha");
        let b_b = test_insert_textbox(&mut store, p0, "B", "Bravo");
        let b_c = test_insert_textbox(&mut store, p0, "C", "Charlie");
        let b_d = test_insert_textbox(&mut store, p0, "D", "Delta");

        for (s, t) in [(b_a, b_b), (b_b, b_c), (b_c, b_d)] {
            store
                .transact([TreeDocOp::LinkTextBoxes {
                    source_drawing_id: s,
                    target_drawing_id: t,
                }])
                .expect("link 4-box chain");
        }
        let cid = read_shape_summary(store.package(), &main_part, b_a)
            .unwrap()
            .linked_txbx_id
            .expect("chain id");

        // Follower UpdateShapeStyle: clear fill_hex=Some(None) + stroke_hex=Some(None) & route body_text to head.
        store
            .transact([TreeDocOp::UpdateShapeStyle {
                drawing_id: b_b,
                update: ShapeUpdateSpec {
                    fill_hex: Some(None),
                    stroke_hex: Some(None),
                    body_text: Some("Routed Via Follower".to_owned()),
                    ..ShapeUpdateSpec::default()
                },
            }])
            .expect("follower style + body_text update");
        let sum_a0 = read_shape_summary(store.package(), &main_part, b_a).unwrap();
        let sum_b0 = read_shape_summary(store.package(), &main_part, b_b).unwrap();
        assert_eq!(sum_a0.body_text, "Routed Via Follower");
        assert_eq!(sum_b0.fill_hex, None);
        assert_eq!(sum_b0.stroke_hex, None);

        // Unlink middle follower B from (A -> B -> C -> D): C becomes seq=1, D becomes seq=2.
        store
            .transact([TreeDocOp::UnlinkTextBox { drawing_id: b_b }])
            .expect("unlink middle follower B");
        assert_eq!(
            read_shape_summary(store.package(), &main_part, b_b)
                .unwrap()
                .linked_txbx_id,
            None
        );
        assert_eq!(
            read_shape_summary(store.package(), &main_part, b_c)
                .unwrap()
                .linked_txbx_seq,
            Some(1)
        );
        assert_eq!(
            read_shape_summary(store.package(), &main_part, b_d)
                .unwrap()
                .linked_txbx_seq,
            Some(2)
        );
        validate_package_invariants(store.package()).expect("valid after middle unlink");

        // Unlink head A with 2 followers (C, D): A keeps text as standalone, C becomes new head seq=0, D becomes seq=1.
        store
            .transact([TreeDocOp::UnlinkTextBox { drawing_id: b_a }])
            .expect("unlink head A from 3-box chain");
        let sum_a1 = read_shape_summary(store.package(), &main_part, b_a).unwrap();
        let sum_c1 = read_shape_summary(store.package(), &main_part, b_c).unwrap();
        let sum_d1 = read_shape_summary(store.package(), &main_part, b_d).unwrap();
        assert_eq!(sum_a1.linked_txbx_id, None);
        assert_eq!(sum_a1.body_text, "Routed Via Follower");
        assert_eq!(sum_c1.linked_txbx_id, Some(cid));
        assert_eq!(sum_c1.linked_txbx_seq, Some(0));
        assert_eq!(sum_d1.linked_txbx_id, Some(cid));
        assert_eq!(sum_d1.linked_txbx_seq, Some(1));
        validate_package_invariants(store.package()).expect("valid after head promote");

        // Unlink head C with 1 remaining follower D: both C and D become unlinked standalone boxes.
        store
            .transact([TreeDocOp::UnlinkTextBox { drawing_id: b_c }])
            .expect("unlink head C from 2-box chain");
        assert_eq!(
            read_shape_summary(store.package(), &main_part, b_c)
                .unwrap()
                .linked_txbx_id,
            None
        );
        assert_eq!(
            read_shape_summary(store.package(), &main_part, b_d)
                .unwrap()
                .linked_txbx_id,
            None
        );
        assert_d9_parity(store.package());
    }

    fn verify_locked_sibling_unlink_rejection() {
        use super::read_shape_summary;
        use crate::namespaces::{DRAWINGML_NS as A_NS, WP_NS, WPS_NS};

        let make_sdt_drawing = |id: u32, txbx_xml: &str| {
            format!(
                r#"<w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:drawing><wp:inline>
                    <wp:extent cx="1828800" cy="457200"/><wp:docPr id="{id}" name="Locked{id}"/>
                    <a:graphic><a:graphicData uri="{WPS_NS}"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>{txbx_xml}<wps:bodyPr/></wps:wsp></a:graphicData></a:graphic>
                </wp:inline></w:drawing></w:r></w:p></w:sdtContent></w:sdt>"#
            )
        };
        let make_open_drawing = |id: u32, txbx_xml: &str| {
            format!(
                r#"<w:p><w:r><w:drawing><wp:inline>
                    <wp:extent cx="1828800" cy="457200"/><wp:docPr id="{id}" name="Open{id}"/>
                    <a:graphic><a:graphicData uri="{WPS_NS}"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>{txbx_xml}<wps:bodyPr/></wps:wsp></a:graphicData></a:graphic>
                </wp:inline></w:drawing></w:r></w:p>"#
            )
        };

        // Chain 10: locked head + unlocked follower. Unlinking unlocked follower must reject!
        // Chain 20: unlocked head + locked follower + unlocked follower. Unlinking head or open follower must reject!
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:wps="{WPS_NS}"><w:body>
                {}
                {}
                {}
                {}
                {}
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#,
            make_sdt_drawing(
                1,
                r#"<wps:txbx id="10"><w:txbxContent><w:p><w:r><w:t>LockedHead</w:t></w:r></w:p></w:txbxContent></wps:txbx>"#
            ),
            make_open_drawing(2, r#"<wps:linkedTxbx id="10" seq="1"/>"#),
            make_open_drawing(
                3,
                r#"<wps:txbx id="20"><w:txbxContent><w:p><w:r><w:t>OpenHead</w:t></w:r></w:p></w:txbxContent></wps:txbx>"#
            ),
            make_sdt_drawing(4, r#"<wps:linkedTxbx id="20" seq="1"/>"#),
            make_open_drawing(5, r#"<wps:linkedTxbx id="20" seq="2"/>"#),
        );
        let pkg = pkg_from_doc_xml(&doc);
        let main_part = pkg.main_part_id().clone();
        let mut store = TreeDocumentStore::new(pkg);

        let drawings: Vec<rocx_contracts::NodeId> = {
            let mut ids = Vec::new();
            fn collect_ids(e: &OoxmlElement, out: &mut Vec<rocx_contracts::NodeId>) {
                if e.kind == NodeKind::Drawing {
                    out.push(e.id);
                }
                for ch in &e.children {
                    if let OoxmlNode::Element(ce) = ch {
                        collect_ids(ce, out);
                    }
                }
            }
            collect_ids(&store.package().main_part().root, &mut ids);
            ids
        };
        assert_eq!(drawings.len(), 5);
        let (c10_open_f, c20_open_h, c20_open_f2) = (drawings[1], drawings[2], drawings[4]);

        for target in [c10_open_f, c20_open_h, c20_open_f2] {
            let err = store.transact([TreeDocOp::UnlinkTextBox { drawing_id: target }]);
            assert_eq!(
                err,
                Err(StoreRejection::ContentControlLocked),
                "unlinking drawing {target:?} must reject when affected sibling is contentLocked"
            );
        }
        assert_eq!(
            read_shape_summary(store.package(), &main_part, drawings[0])
                .unwrap()
                .linked_txbx_id,
            Some(10)
        );
    }

    #[test]
    fn shape_unlink_head_middle_follower_sdt_lock_and_style_routing() {
        verify_3box_middle_and_head_unlink_and_routing();
        verify_locked_sibling_unlink_rejection();
    }

    #[test]
    fn read_shape_summary_on_linked_follower_resolves_chain_head_body_text() {
        use super::read_shape_summary;

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Host</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = pkg_from_doc_xml(&doc);
        let main_part = pkg.main_part_id().clone();
        let mut store = TreeDocumentStore::new(pkg);
        let p0 = store.index().paragraphs()[0];

        let head = test_insert_textbox(&mut store, p0, "Head", "Alpha Head Line");
        let follower = test_insert_textbox(&mut store, p0, "Follower", "Beta Follower Line");
        store
            .transact([TreeDocOp::LinkTextBoxes {
                source_drawing_id: head,
                target_drawing_id: follower,
            }])
            .expect("link head -> follower");

        let sum_f = read_shape_summary(store.package(), &main_part, follower).expect("follower");
        assert_eq!(sum_f.linked_txbx_seq, Some(1));
        assert_eq!(sum_f.body_text, "Alpha Head Line\nBeta Follower Line");
    }

    fn verify_smartart_parts_present(pkg: &OoxmlPackage, main_id: &PartId) {
        use crate::opc::{
            CONTENT_TYPE_DIAGRAM_COLORS, CONTENT_TYPE_DIAGRAM_DATA, CONTENT_TYPE_DIAGRAM_DRAWING,
            CONTENT_TYPE_DIAGRAM_LAYOUT, CONTENT_TYPE_DIAGRAM_QUICK_STYLE, REL_TYPE_DIAGRAM_COLORS,
            REL_TYPE_DIAGRAM_DATA, REL_TYPE_DIAGRAM_DRAWING, REL_TYPE_DIAGRAM_LAYOUT,
            REL_TYPE_DIAGRAM_QUICK_STYLE,
        };

        for (path, expected_ct) in [
            ("word/diagrams/data1.xml", CONTENT_TYPE_DIAGRAM_DATA),
            ("word/diagrams/layout1.xml", CONTENT_TYPE_DIAGRAM_LAYOUT),
            ("word/diagrams/colors1.xml", CONTENT_TYPE_DIAGRAM_COLORS),
            (
                "word/diagrams/quickStyle1.xml",
                CONTENT_TYPE_DIAGRAM_QUICK_STYLE,
            ),
            ("word/diagrams/drawing1.xml", CONTENT_TYPE_DIAGRAM_DRAWING),
        ] {
            let pid = PartId::new(path).unwrap();
            assert!(pkg.part(&pid).is_some(), "missing {path}");
            assert_eq!(pkg.content_types().resolve(pid.as_str()), Some(expected_ct));
        }
        let data1_id = PartId::new("word/diagrams/data1.xml").unwrap();
        assert_eq!(
            pkg.relationships()
                .for_owner(Some(&data1_id))
                .iter()
                .filter(|r| r.rel_type == REL_TYPE_DIAGRAM_DRAWING)
                .count(),
            1
        );
        for rel_ty in [
            REL_TYPE_DIAGRAM_DATA,
            REL_TYPE_DIAGRAM_LAYOUT,
            REL_TYPE_DIAGRAM_COLORS,
            REL_TYPE_DIAGRAM_QUICK_STYLE,
        ] {
            let count = pkg
                .relationships()
                .for_owner(Some(main_id))
                .iter()
                .filter(|r| r.rel_type == rel_ty)
                .count();
            assert_eq!(count, 1);
        }
    }

    fn verify_smartart_cycle_rejection() {
        use crate::namespaces::{DGM_NS, DRAWINGML_NS};

        let cyclic_data = format!(
            r#"<dgm:dataModel xmlns:dgm="{DGM_NS}" xmlns:a="{DRAWINGML_NS}">
                <dgm:ptLst>
                    <dgm:pt modelId="doc" type="doc"/>
                    <dgm:pt modelId="a" type="node"><dgm:t><a:p><a:r><a:t>Node A</a:t></a:r></a:p></dgm:t></dgm:pt>
                    <dgm:pt modelId="b" type="node"><dgm:t><a:p><a:r><a:t>Node B</a:t></a:r></a:p></dgm:t></dgm:pt>
                </dgm:ptLst>
                <dgm:cxnLst>
                    <dgm:cxn modelId="c0" type="parOf" srcId="doc" destId="a" srcOrd="0" destOrd="0"/>
                    <dgm:cxn modelId="c1" type="parOf" srcId="a" destId="b" srcOrd="0" destOrd="0"/>
                    <dgm:cxn modelId="c2" type="parOf" srcId="b" destId="a" srcOrd="0" destOrd="0"/>
                    <dgm:cxn modelId="c3" type="parOf" srcId="b" destId="b" srcOrd="1" destOrd="0"/>
                </dgm:cxnLst>
            </dgm:dataModel>"#
        );
        let parsed_cyclic = crate::smartart::parse_diagram_data_xml_str(&cyclic_data);
        assert_eq!(parsed_cyclic.len(), 1);
        assert_eq!(parsed_cyclic[0].id, "a");
        assert_eq!(parsed_cyclic[0].children.len(), 1);
        assert_eq!(parsed_cyclic[0].children[0].id, "b");
        assert!(parsed_cyclic[0].children[0].children.is_empty());
    }

    #[test]
    fn smartart_ooxml_parts_round_trip_gc_and_reject_cycles() {
        use rocx_contracts::{SmartArtColorPalette, SmartArtLayoutKind};

        use crate::smartart::{
            MAX_SMARTART_DEPTH, MAX_SMARTART_LABEL_CHARS, MAX_SMARTART_NODES, SmartArtNode,
            SmartArtNodeRole, SmartArtSpec, find_diagram_drawing_part, read_smartart_spec,
        };

        assert_eq!(MAX_SMARTART_NODES, 64);
        assert_eq!(MAX_SMARTART_DEPTH, 6);
        assert_eq!(MAX_SMARTART_LABEL_CHARS, 256);

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>SmartArt host</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
        let p0 = store.index().paragraphs()[0];
        let main_id = store.package().main_part_id().clone();

        let spec = SmartArtSpec {
            layout: SmartArtLayoutKind::Hierarchy,
            palette: SmartArtColorPalette::Colorful,
            width_emu: 4_572_000,
            height_emu: 2_743_200,
            nodes: vec![SmartArtNode {
                id: "n1".to_owned(),
                label: "CEO".to_owned(),
                role: SmartArtNodeRole::Subordinate,
                children: vec![
                    SmartArtNode {
                        id: "n2".to_owned(),
                        label: "Engineering".to_owned(),
                        role: SmartArtNodeRole::Subordinate,
                        children: Vec::new(),
                    },
                    SmartArtNode {
                        id: "n3".to_owned(),
                        label: "Design".to_owned(),
                        role: SmartArtNodeRole::Subordinate,
                        children: Vec::new(),
                    },
                ],
            }],
        };

        let chg = store
            .transact([TreeDocOp::InsertSmartArt {
                paragraph_id: p0,
                offset: 0,
                spec: spec.clone(),
                anchor: None,
            }])
            .expect("InsertSmartArt");
        let drawing_id = chg.created_nodes[0];

        verify_smartart_parts_present(store.package(), &main_id);
        let initial_drawing_xml = crate::serialize_ooxml_part(
            find_diagram_drawing_part(store.package(), &main_id, drawing_id)
                .expect("generated drawing1.xml"),
        )
        .expect("serialize drawing1.xml");
        let initial_drawing_str = String::from_utf8(initial_drawing_xml).expect("utf8");
        assert!(initial_drawing_str.contains("CEO"));
        assert!(initial_drawing_str.contains("Engineering"));
        store
            .package()
            .validate_invariants()
            .expect("package invariants");
        assert_d9_parity(store.package());
        assert_eq!(
            read_smartart_spec(store.package(), &main_id, drawing_id),
            Some(spec)
        );

        let updated_spec = SmartArtSpec {
            layout: SmartArtLayoutKind::BasicCycle,
            palette: SmartArtColorPalette::HighContrast,
            width_emu: 3_657_600,
            height_emu: 3_657_600,
            nodes: vec![
                SmartArtNode {
                    id: "c1".to_owned(),
                    label: "Plan".to_owned(),
                    role: SmartArtNodeRole::Subordinate,
                    children: Vec::new(),
                },
                SmartArtNode {
                    id: "c2".to_owned(),
                    label: "Build".to_owned(),
                    role: SmartArtNodeRole::Subordinate,
                    children: Vec::new(),
                },
                SmartArtNode {
                    id: "c3".to_owned(),
                    label: "Verify".to_owned(),
                    role: SmartArtNodeRole::Subordinate,
                    children: Vec::new(),
                },
            ],
        };
        store
            .transact([TreeDocOp::UpdateSmartArt {
                drawing_id,
                spec: updated_spec.clone(),
            }])
            .expect("UpdateSmartArt");
        assert_eq!(
            read_smartart_spec(store.package(), &main_id, drawing_id),
            Some(updated_spec.clone())
        );
        let updated_drawing_xml = crate::serialize_ooxml_part(
            find_diagram_drawing_part(store.package(), &main_id, drawing_id)
                .expect("updated drawing1.xml"),
        )
        .expect("serialize updated drawing1.xml");
        let updated_drawing_str = String::from_utf8(updated_drawing_xml).expect("utf8");
        assert!(updated_drawing_str.contains("Plan"));
        assert!(!updated_drawing_str.contains("CEO"));
        assert_d9_parity(store.package());

        let data_id = PartId::new("word/diagrams/data1.xml").unwrap();
        store
            .transact([TreeDocOp::DeleteDrawing { drawing_id }])
            .expect("DeleteDrawing");
        for path in [
            "word/diagrams/data1.xml",
            "word/diagrams/layout1.xml",
            "word/diagrams/colors1.xml",
            "word/diagrams/quickStyle1.xml",
            "word/diagrams/drawing1.xml",
        ] {
            assert!(store.package().part(&PartId::new(path).unwrap()).is_none());
        }
        store
            .package()
            .validate_invariants()
            .expect("post-gc invariants");

        store.undo().expect("undo DeleteDrawing");
        assert!(store.package().part(&data_id).is_some());
        assert_eq!(
            read_smartart_spec(store.package(), &main_id, drawing_id),
            Some(updated_spec)
        );
        store.redo().expect("redo DeleteDrawing");
        assert!(store.package().part(&data_id).is_none());

        verify_smartart_cycle_rejection();
    }

    #[test]
    fn smartart_org_chart_assistants_update_and_undo_redo_restore_drawing_xml() {
        use rocx_contracts::{SmartArtColorPalette, SmartArtLayoutKind};

        use crate::smartart::{
            SmartArtNode, SmartArtNodeRole, SmartArtSpec, find_diagram_drawing_part,
            read_smartart_spec,
        };

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>OrgChart host</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(pkg_from_doc_xml(&doc));
        let p0 = store.index().paragraphs()[0];
        let main_id = store.package().main_part_id().clone();

        let org_spec = SmartArtSpec {
            layout: SmartArtLayoutKind::OrgChart,
            palette: SmartArtColorPalette::Accent2,
            width_emu: 4_572_000,
            height_emu: 2_743_200,
            nodes: vec![SmartArtNode {
                id: "ceo".to_owned(),
                label: "CEO".to_owned(),
                role: SmartArtNodeRole::Subordinate,
                children: vec![
                    SmartArtNode {
                        id: "ea".to_owned(),
                        label: "Chief of Staff".to_owned(),
                        role: SmartArtNodeRole::Assistant,
                        children: Vec::new(),
                    },
                    SmartArtNode {
                        id: "vp".to_owned(),
                        label: "VP Product".to_owned(),
                        role: SmartArtNodeRole::Subordinate,
                        children: Vec::new(),
                    },
                ],
            }],
        };

        let chg = store
            .transact([TreeDocOp::InsertSmartArt {
                paragraph_id: p0,
                offset: 0,
                spec: org_spec.clone(),
                anchor: None,
            }])
            .expect("insert orgChart");
        let did = chg.created_nodes[0];
        assert_eq!(
            read_smartart_spec(store.package(), &main_id, did),
            Some(org_spec.clone())
        );

        let initial_drawing = String::from_utf8(
            crate::serialize_ooxml_part(
                find_diagram_drawing_part(store.package(), &main_id, did).expect("drawing1"),
            )
            .expect("serialize"),
        )
        .expect("utf8");
        assert!(initial_drawing.contains("Chief of Staff"));
        assert!(initial_drawing.contains("VP Product"));

        let timeline_spec = SmartArtSpec {
            layout: SmartArtLayoutKind::VerticalTimeline,
            palette: SmartArtColorPalette::Colorful,
            width_emu: 4_572_000,
            height_emu: 2_743_200,
            nodes: vec![
                SmartArtNode {
                    id: "m1".to_owned(),
                    label: "Q1 Launch".to_owned(),
                    role: SmartArtNodeRole::Subordinate,
                    children: Vec::new(),
                },
                SmartArtNode {
                    id: "m2".to_owned(),
                    label: "Q2 Scale".to_owned(),
                    role: SmartArtNodeRole::Subordinate,
                    children: Vec::new(),
                },
            ],
        };
        let upd = store
            .transact([TreeDocOp::UpdateSmartArt {
                drawing_id: did,
                spec: timeline_spec.clone(),
            }])
            .expect("update smartart");
        assert!(
            upd.touched_parts
                .iter()
                .any(|p| p.as_str() == "word/diagrams/drawing1.xml")
        );
        let updated_drawing = String::from_utf8(
            crate::serialize_ooxml_part(
                find_diagram_drawing_part(store.package(), &main_id, did).expect("drawing1"),
            )
            .expect("serialize"),
        )
        .expect("utf8");
        assert!(updated_drawing.contains("Q1 Launch"));
        assert!(!updated_drawing.contains("Chief of Staff"));

        store.undo().expect("undo UpdateSmartArt");
        assert_eq!(
            read_smartart_spec(store.package(), &main_id, did),
            Some(org_spec)
        );
        let undone_drawing = String::from_utf8(
            crate::serialize_ooxml_part(
                find_diagram_drawing_part(store.package(), &main_id, did).expect("drawing1"),
            )
            .expect("serialize"),
        )
        .expect("utf8");
        assert!(undone_drawing.contains("Chief of Staff"));
        assert!(!undone_drawing.contains("Q1 Launch"));

        store.redo().expect("redo UpdateSmartArt");
        assert_eq!(
            read_smartart_spec(store.package(), &main_id, did),
            Some(timeline_spec)
        );
    }

    fn verify_qr_v1_hello() {
        use rocx_contracts::QrErrorCorrection;

        use crate::barcode::encode_qr_matrix;

        let qr = encode_qr_matrix(b"HELLO", QrErrorCorrection::M).expect("QR V1-M HELLO");
        assert_eq!(qr.version, 1);
        assert_eq!(qr.size, 21);
        assert!(qr.mask < 8);
        const EXPECTED_M_FORMAT: [u16; 8] = [
            0x5412, 0x5125, 0x5E7C, 0x5B4B, 0x45F9, 0x40CE, 0x4F97, 0x4AA0,
        ];
        assert_eq!(qr.format_bits, EXPECTED_M_FORMAT[usize::from(qr.mask)]);
        assert!(qr.module(13, 8));
        assert!(qr.module(0, 0));
        assert!(!qr.module(1, 1));
        assert!(qr.module(2, 2));
        assert!(!qr.module(7, 7));
        let expected_msb = ((qr.format_bits >> 14) & 1) != 0;
        let expected_lsb = (qr.format_bits & 1) != 0;
        assert_eq!(qr.module(8, 0), expected_msb);
        assert_eq!(qr.module(20, 8), expected_msb);
        assert_eq!(qr.module(0, 8), expected_lsb);
        assert_eq!(qr.module(8, 20), expected_lsb);
        let codewords = qr.decode_unmasked_codewords();
        assert_eq!(codewords.len(), 26);
        assert_eq!(
            &codewords[..16],
            &[
                0x40, 0x54, 0x84, 0x54, 0xC4, 0xC4, 0xF0, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xEC,
                0x11, 0xEC
            ]
        );
        assert!(crate::barcode::verify_gf256_rs_syndrome(&codewords, 10));
    }

    fn verify_1d_barcode_validation_and_vectors() {
        use rocx_contracts::{BarcodeSymbology, QrErrorCorrection};

        use crate::barcode::{BarcodeSpec, code128_checksum_and_patterns, render_barcode_svg};

        let ean_valid = BarcodeSpec {
            symbology: BarcodeSymbology::Ean13,
            payload: "4006381333931".to_owned(),
            ec_level: QrErrorCorrection::M,
            fg_hex: "000000".to_owned(),
            bg_hex: Some("FFFFFF".to_owned()),
            show_human_text: true,
            width_emu: 2_743_200,
            height_emu: 1_143_000,
        };
        let ean_svg = render_barcode_svg(&ean_valid).expect("valid EAN-13");
        assert!(ean_svg.contains("<svg xmlns=\"http://www.w3.org/2000/svg\""));
        assert!(ean_svg.contains("<rect "));
        let ean_12 = BarcodeSpec {
            payload: "400638133393".to_owned(),
            ..ean_valid.clone()
        };
        assert_eq!(
            render_barcode_svg(&ean_12).expect("12-digit EAN-13"),
            ean_svg
        );
        let ean_bad_check = BarcodeSpec {
            payload: "4006381333930".to_owned(),
            ..ean_valid.clone()
        };
        assert!(matches!(
            ean_bad_check.validate(),
            Err(StoreRejection::InvalidArgs(_))
        ));

        let (c128_check, c128_syms) = code128_checksum_and_patterns("ABC").expect("Code 128 ABC");
        assert_eq!(c128_check, 1);
        assert_eq!(c128_syms, vec![104, 33, 34, 35, 1, 106]);

        let bad_c128 = BarcodeSpec {
            symbology: BarcodeSymbology::Code128,
            payload: "BAD\x01CHAR".to_owned(),
            ..ean_valid.clone()
        };
        assert!(matches!(
            bad_c128.validate(),
            Err(StoreRejection::InvalidArgs(_))
        ));

        let bad_c39 = BarcodeSpec {
            symbology: BarcodeSymbology::Code39,
            payload: "lowercase".to_owned(),
            ..ean_valid.clone()
        };
        assert!(matches!(
            bad_c39.validate(),
            Err(StoreRejection::InvalidArgs(_))
        ));
        let bad_c39_star = BarcodeSpec {
            symbology: BarcodeSymbology::Code39,
            payload: "*ABC*".to_owned(),
            ..ean_valid
        };
        assert!(matches!(
            bad_c39_star.validate(),
            Err(StoreRejection::InvalidArgs(_))
        ));
    }

    fn verify_barcode_store_ops_round_trip() {
        use rocx_contracts::{BarcodeSymbology, QrErrorCorrection};

        use crate::barcode::BarcodeSpec;
        use crate::ops::find_element_in_part;

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Barcode host</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = pkg_from_doc_xml(&doc);
        let mut store = TreeDocumentStore::new(pkg);
        let p0 = store.index().paragraphs()[0];

        let qr_spec = BarcodeSpec {
            symbology: BarcodeSymbology::QrCode,
            payload: "HELLO".to_owned(),
            ec_level: QrErrorCorrection::M,
            fg_hex: "112233".to_owned(),
            bg_hex: Some("FFFFFF".to_owned()),
            show_human_text: false,
            width_emu: 1_828_800,
            height_emu: 1_828_800,
        };
        let chg = store
            .transact([TreeDocOp::InsertBarcode {
                paragraph_id: p0,
                offset: 0,
                spec: qr_spec.clone(),
                anchor: None,
            }])
            .expect("InsertBarcode");
        let drawing_id = chg.created_nodes[0];
        let media1 = PartId::new("word/media/image1.svg").unwrap();
        assert!(store.package().raw_part(&media1).is_some());
        store
            .package()
            .validate_invariants()
            .expect("post-insert invariants");
        let drawing = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
        assert_eq!(
            crate::barcode::read_barcode_spec(drawing),
            Some(qr_spec.clone())
        );

        let c39_spec = BarcodeSpec {
            symbology: BarcodeSymbology::Code39,
            payload: "ROCX-42".to_owned(),
            ec_level: QrErrorCorrection::H,
            fg_hex: "000000".to_owned(),
            bg_hex: None,
            show_human_text: true,
            width_emu: 2_743_200,
            height_emu: 914_400,
        };
        store
            .transact([TreeDocOp::UpdateBarcode {
                drawing_id,
                spec: c39_spec.clone(),
            }])
            .expect("UpdateBarcode");
        let media2 = PartId::new("word/media/image2.svg").unwrap();
        assert!(store.package().raw_part(&media1).is_none());
        assert!(store.package().raw_part(&media2).is_some());
        store
            .package()
            .validate_invariants()
            .expect("post-update invariants");
        let drawing_after = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
        assert_eq!(
            crate::barcode::read_barcode_spec(drawing_after),
            Some(c39_spec)
        );

        store.undo().expect("undo UpdateBarcode");
        assert!(store.package().raw_part(&media1).is_some());
        assert!(store.package().raw_part(&media2).is_none());
        let drawing_undo = find_element_in_part(store.package().main_part(), drawing_id).unwrap();
        assert_eq!(
            crate::barcode::read_barcode_spec(drawing_undo),
            Some(qr_spec)
        );

        store.redo().expect("redo UpdateBarcode");
        assert!(store.package().raw_part(&media2).is_some());
        store
            .transact([TreeDocOp::DeleteDrawing { drawing_id }])
            .expect("DeleteDrawing");
        assert!(store.package().raw_part(&media2).is_none());
        store.undo().expect("undo DeleteDrawing");
        assert!(store.package().raw_part(&media2).is_some());
        store.undo().expect("undo UpdateBarcode 2");
        store.undo().expect("undo InsertBarcode");
        assert!(store.package().raw_part(&media1).is_none());
        store
            .package()
            .validate_invariants()
            .expect("post-undo-all invariants");
    }

    #[test]
    fn barcode_qr_code128_ean13_code39_emit_valid_vectors_and_reject_bad_payloads() {
        verify_qr_v1_hello();
        verify_1d_barcode_validation_and_vectors();
        verify_barcode_store_ops_round_trip();
    }
}
