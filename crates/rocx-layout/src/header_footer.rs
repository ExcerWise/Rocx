//! Header/footer variant resolution (`first` / `even` / `default`, `w:titlePg`,
//! `w:evenAndOddHeaders`, per-slot section inheritance), static vs dynamic caching
//! (`PAGE`, `NUMPAGES`, `SECTIONPAGES`, `SECTION`, `STYLEREF`), effective top/bottom
//! margin pushing (preserving negative exact margins), and VML/WordArt watermark extraction.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use kurbo::Rect;
use rocx_contracts::{DocumentViewMode, NodeId, PartId};
use rocx_store::{
    OoxmlElement, OoxmlNode, OoxmlPackage, REL_TYPE_FOOTER, REL_TYPE_HEADER, TargetMode,
    XmlNamespace, settings_part_id,
};

use crate::LayoutError;
use crate::cascade::FrameVAnchor;
use crate::compat::{CompatibilityProfile, CompatibilityRule};
use crate::drawing::{
    AnchorResolveCtx, DrawingWrapKind, ParsedAnchoredDrawing, WrapObstacle, drawing_is_anchored,
    parse_anchored_drawing, resolve_anchor_placement,
};
use crate::fields::{FieldSettlementState, ParagraphPageInfo};
use crate::limits::MAX_HEADER_FOOTER_PARTS;
use crate::line_break::{
    FlowBuildContext, FlowReadEnv, FrameAnchorEntry, HfFloatingTableEntry, HfFramePageGeom,
    LayoutOptions, NoteMarkContext, ProofChunkSpec, StoryFragmentOpts, layout_hf_textbox_content,
    layout_story_blocks_unbounded_with_frames,
};
use crate::model::{
    AnchorPlacement, BlockBox, DrawingBox, HeaderFooterBox, HeaderFooterRole, WatermarkBox,
};
use crate::section::{
    SectionSpec, effective_page_lr_margins, on_off_str, shift_blocks_xy, shift_drawing_box,
    wml_attr,
};
use crate::theme::{RgbColor, ThemeCatalog};
use crate::walker::{ParaCommentSpan, StoryBlock, walk_story_blocks_with_package_for_mode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WmAlign {
    Center,
    Start,
    End,
    Explicit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WmRel {
    Margin,
    Page,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct WmRectSpec {
    width_pt: f64,
    height_pt: f64,
    margin_left_pt: f64,
    margin_top_pt: f64,
    h_align: WmAlign,
    h_rel: WmRel,
    v_align: WmAlign,
    v_rel: WmRel,
}

#[derive(Debug, Clone)]
pub(crate) struct ExtractedTextWatermark {
    text: Arc<str>,
    font_family: Arc<str>,
    font_size_pt: f32,
    color: RgbColor,
    opacity: f32,
    rotation_deg: f64,
    placement: WmRectSpec,
}

#[derive(Debug, Clone)]
pub(crate) struct ExtractedPictureWatermark {
    node_id: NodeId,
    part_id: PartId,
    embed_rel_id: Option<Arc<str>>,
    rotation_deg: f64,
    placement: WmRectSpec,
}

#[derive(Debug, Clone)]
pub(crate) enum ExtractedWatermark {
    Text(ExtractedTextWatermark),
    Picture(ExtractedPictureWatermark),
}

/// Floating anchor extracted from a header/footer paragraph or table cell.
#[derive(Debug, Clone)]
pub(crate) struct ParsedHfAnchor {
    pub(crate) para_id: NodeId,
    pub(crate) in_table_cell: bool,
    pub(crate) drawing_el: Option<Arc<OoxmlElement>>,
    pub(crate) parsed: ParsedAnchoredDrawing,
}

/// Parsed single header or footer part with watermark blocks separated out of `flow_blocks`.
#[derive(Debug, Clone)]
pub(crate) struct ParsedHfPart {
    pub(crate) part_id: PartId,
    pub(crate) flow_blocks: Vec<StoryBlock>,
    pub(crate) watermarks: Vec<ExtractedWatermark>,
    pub(crate) floating_anchors: Vec<ParsedHfAnchor>,
    pub(crate) has_dynamic_fields: bool,
}

/// Document-wide header/footer catalog and resolved per-section inherited slots.
pub(crate) struct HeaderFooterCatalog {
    pub(crate) even_and_odd_headers: bool,
    pub(crate) section_slots: Vec<[Option<PartId>; 6]>,
    pub(crate) parts: BTreeMap<PartId, ParsedHfPart>,
}

/// Cached laid-out static header/footer blocks, height, frame anchors, and proofing chunks.
#[derive(Clone)]
pub(crate) struct CachedHfEntry {
    pub(crate) blocks: Vec<BlockBox>,
    pub(crate) height_pt: f64,
    pub(crate) frame_anchors: Vec<FrameAnchorEntry>,
    pub(crate) proof_chunks: Vec<(NodeId, Vec<ProofChunkSpec>)>,
    pub(crate) comment_spans: Vec<((PartId, NodeId), Vec<ParaCommentSpan>)>,
}

/// Proofing output sink that emits static `(PartId, width)` chunks at most once per pass.
pub(crate) struct HfProofSink<'a> {
    pub(crate) chunks: &'a mut Vec<(NodeId, Vec<ProofChunkSpec>)>,
    pub(crate) emitted_static: &'a mut BTreeSet<(PartId, u64)>,
}

/// Cache of static laid-out header/footer fragments keyed by `(part_id, width_thousandths)`.
#[derive(Default)]
pub(crate) struct HfLayoutCache {
    entries: BTreeMap<(PartId, u64), CachedHfEntry>,
}

/// Resolved header/footer, watermark, and effective margin outcome for one page.
pub(crate) struct PageHeaderFooterOutcome {
    pub(crate) margin_left_pt: f64,
    pub(crate) margin_right_pt: f64,
    pub(crate) effective_top_pt: f64,
    pub(crate) effective_bottom_pt: f64,
    pub(crate) headers: Vec<HeaderFooterBox>,
    pub(crate) footers: Vec<HeaderFooterBox>,
    pub(crate) watermarks: Vec<WatermarkBox>,
    pub(crate) watermark_anchors: Vec<AnchorPlacement>,
    pub(crate) wrap_obstacles: Vec<WrapObstacle>,
    pub(crate) comment_spans: Vec<((PartId, NodeId), Vec<ParaCommentSpan>)>,
}

mod page_header_footer;

pub(crate) use self::page_header_footer::{
    build_hf_catalog, resolve_page_header_footer, select_hf_roles,
};

mod vml_watermark_shape;
pub(crate) use self::vml_watermark_shape::{any_rel_attr, parse_css_length_pt, parse_css_props};
use self::vml_watermark_shape::{
    blocks_have_fields, collect_hf_anchored_drawings, collect_hf_table_anchored_drawings,
    extract_watermarks_from_para, find_hf_anchor_origin, layout_hf_part, merge_hf_box_rect,
    push_shifted_hf_frame_anchors, resolve_wm_rect, shift_hf_floating_tables,
};
#[cfg(test)]
use self::vml_watermark_shape::{normalize_degrees, parse_opacity, parse_vml_color};

/// Cache borrow mode permitting lock-free read-only margin probes during pagination.
pub(crate) enum HfCacheAccess<'a> {
    Mutable(&'a mut HfLayoutCache),
    ReadOnly(&'a HfLayoutCache),
}

impl HfCacheAccess<'_> {
    fn get_cached(&self, key: &(PartId, u64)) -> Option<&CachedHfEntry> {
        match self {
            Self::Mutable(c) => c.entries.get(key),
            Self::ReadOnly(c) => c.entries.get(key),
        }
    }

    fn insert_cached(&mut self, key: (PartId, u64), val: CachedHfEntry) {
        if let Self::Mutable(c) = self {
            c.entries.insert(key, val);
        }
    }
}

/// Parameters for resolving headers, footers, watermarks, and effective margins for one page.
pub(crate) struct ResolvePageHfArgs<'a> {
    pub(crate) catalog: &'a HeaderFooterCatalog,
    pub(crate) cache: HfCacheAccess<'a>,
    pub(crate) section_index: usize,
    pub(crate) spec: &'a SectionSpec,
    pub(crate) section_page_index: usize,
    pub(crate) page_info: &'a ParagraphPageInfo,
    pub(crate) settlement: &'a FieldSettlementState,
    pub(crate) is_pass_two: bool,
    pub(crate) is_blank_filler: bool,
}

#[derive(Clone, Copy)]
struct HeaderWrapGeom {
    hdr_y0: f64,
    eff_left: f64,
    content_w: f64,
    width_pt: f64,
    height_pt: f64,
    margin_top_pt: f64,
    margin_bottom_pt: f64,
}

#[derive(Clone, Copy)]
struct HfEvalRef<'a> {
    page_info: &'a ParagraphPageInfo,
    settlement: &'a FieldSettlementState,
    is_pass_two: bool,
}

type HfFragmentResult = (
    Vec<BlockBox>,
    f64,
    Vec<FrameAnchorEntry>,
    Vec<HfFloatingTableEntry>,
    Vec<((PartId, NodeId), Vec<ParaCommentSpan>)>,
);

#[cfg(test)]
mod tests;
