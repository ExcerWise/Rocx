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
    LayoutOptions, NoteMarkContext, ProofChunkSpec, StoryFragmentOpts,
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

/// Reads `<w:evenAndOddHeaders/>` from `word/settings.xml`.
pub(crate) fn read_even_and_odd_headers_setting(pkg: &OoxmlPackage) -> bool {
    let Some(settings_id) = settings_part_id(pkg) else {
        return false;
    };
    let Some(part) = pkg.part(&settings_id) else {
        return false;
    };
    for child in &part.root.children {
        let OoxmlNode::Element(el) = child else {
            continue;
        };
        if el.namespace == XmlNamespace::Wml && el.local_name.as_ref() == "evenAndOddHeaders" {
            return wml_attr(el, "val").is_none_or(on_off_str);
        }
    }
    false
}

/// Collects and parses all referenced header/footer parts with Word's per-slot section inheritance.
pub(crate) fn build_hf_catalog(
    pkg: &OoxmlPackage,
    section_specs: &[SectionSpec],
    theme: &ThemeCatalog,
    options: &LayoutOptions<'_>,
) -> Result<HeaderFooterCatalog, LayoutError> {
    if matches!(
        options.view_mode,
        DocumentViewMode::WebLayout | DocumentViewMode::Draft
    ) {
        return Ok(HeaderFooterCatalog {
            even_and_odd_headers: false,
            section_slots: vec![Default::default(); section_specs.len()],
            parts: BTreeMap::new(),
        });
    }
    let even_and_odd_headers = read_even_and_odd_headers_setting(pkg);
    let main_id = pkg.main_part_id();
    let rels = pkg.relationships();

    let mut section_slots: Vec<[Option<PartId>; 6]> = Vec::with_capacity(section_specs.len());
    let mut prev_slots: [Option<PartId>; 6] = Default::default();
    let mut referenced_parts = BTreeSet::new();

    for spec in section_specs {
        let mut slots: [Option<PartId>; 6] = Default::default();
        for (idx, rel_opt) in spec.hf_rels.iter().enumerate() {
            if let Some(rid) = rel_opt.as_deref()
                && let Some(rel) = rels.find_by_id(Some(main_id), rid)
                && rel.target_mode == TargetMode::Internal
                && (rel.rel_type == REL_TYPE_HEADER || rel.rel_type == REL_TYPE_FOOTER)
                && let Some(target_id) = &rel.resolved_target
            {
                referenced_parts.insert(target_id.clone());
                slots[idx] = Some(target_id.clone());
                continue;
            }
            // Inherit omitted slots from previous section
            slots[idx] = prev_slots[idx].clone();
        }
        prev_slots = slots.clone();
        section_slots.push(slots);
    }

    if referenced_parts.len() > MAX_HEADER_FOOTER_PARTS {
        return Err(LayoutError::ResourceLimitExceeded(format!(
            "document exceeded {MAX_HEADER_FOOTER_PARTS} header/footer parts"
        )));
    }

    let mut parts = BTreeMap::new();
    for part_id in referenced_parts {
        let Some(part) = pkg.part(&part_id) else {
            continue;
        };
        let (raw_blocks, _) = walk_story_blocks_with_package_for_mode(
            pkg,
            &part_id,
            &part.root,
            options.markup_mode,
            &options.markup_filter,
        );
        let mut flow_blocks = Vec::with_capacity(raw_blocks.len());
        let mut watermarks = Vec::new();
        let mut floating_anchors = Vec::new();
        for blk in raw_blocks {
            match blk {
                StoryBlock::Paragraph(sp) => {
                    let only_wm = extract_watermarks_from_para(
                        pkg,
                        &part_id,
                        sp.element.as_ref(),
                        &mut watermarks,
                    );
                    collect_hf_anchored_drawings(
                        pkg,
                        &part_id,
                        sp.element.as_ref(),
                        sp.element.id,
                        false,
                        theme,
                        options,
                        &mut floating_anchors,
                    );
                    if !only_wm {
                        flow_blocks.push(StoryBlock::Paragraph(sp));
                    }
                }
                StoryBlock::Table(tbl) => {
                    collect_hf_table_anchored_drawings(
                        pkg,
                        &part_id,
                        tbl.element.as_ref(),
                        theme,
                        options,
                        &mut floating_anchors,
                    );
                    flow_blocks.push(StoryBlock::Table(tbl));
                }
                StoryBlock::SubDocument { .. } => {}
            }
        }
        let has_dynamic_fields = blocks_have_fields(&flow_blocks);
        parts.insert(
            part_id.clone(),
            ParsedHfPart {
                part_id,
                flow_blocks,
                watermarks,
                floating_anchors,
                has_dynamic_fields,
            },
        );
    }

    Ok(HeaderFooterCatalog {
        even_and_odd_headers,
        section_slots,
        parts,
    })
}

/// Resolves active `(HeaderFooterRole, FooterRole)` for a section page under `titlePg` & `evenAndOddHeaders`.
#[must_use]
pub(crate) fn select_hf_roles(
    spec: &SectionSpec,
    even_and_odd_headers: bool,
    section_page_index: usize,
    display_page_number: u32,
) -> (HeaderFooterRole, HeaderFooterRole) {
    if spec.title_pg && section_page_index == 0 {
        (HeaderFooterRole::HeaderFirst, HeaderFooterRole::FooterFirst)
    } else if even_and_odd_headers && display_page_number.is_multiple_of(2) {
        (HeaderFooterRole::HeaderEven, HeaderFooterRole::FooterEven)
    } else {
        (
            HeaderFooterRole::HeaderDefault,
            HeaderFooterRole::FooterDefault,
        )
    }
}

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

/// Computes effective page margins, laid-out headers/footers, and extracted watermark backdrops.
pub(crate) fn resolve_page_header_footer(
    mut args: ResolvePageHfArgs<'_>,
    read: FlowReadEnv<'_>,
    mut proof_out: Option<&mut HfProofSink<'_>>,
) -> Result<PageHeaderFooterOutcome, LayoutError> {
    let (eff_left, eff_right) =
        effective_page_lr_margins(args.spec, args.page_info.display_page_number);
    let content_w = (args.spec.width_pt - eff_left - eff_right).max(36.0);

    if args.is_blank_filler {
        return Ok(PageHeaderFooterOutcome {
            margin_left_pt: eff_left,
            margin_right_pt: eff_right,
            effective_top_pt: args.spec.margin_top_pt,
            effective_bottom_pt: (args.spec.height_pt - args.spec.margin_bottom_pt)
                .max(args.spec.margin_top_pt + 18.0),
            headers: Vec::new(),
            footers: Vec::new(),
            watermarks: Vec::new(),
            watermark_anchors: Vec::new(),
            wrap_obstacles: Vec::new(),
            comment_spans: Vec::new(),
        });
    }

    let (hdr_role, ftr_role) = select_hf_roles(
        args.spec,
        args.catalog.even_and_odd_headers,
        args.section_page_index,
        args.page_info.display_page_number,
    );
    let slots = args
        .catalog
        .section_slots
        .get(args.section_index)
        .cloned()
        .unwrap_or_default();

    let hdr_part = slots[hdr_role as usize]
        .as_ref()
        .and_then(|pid| args.catalog.parts.get(pid));
    let ftr_part = slots[ftr_role as usize]
        .as_ref()
        .and_then(|pid| args.catalog.parts.get(pid));

    let eval = HfEvalRef {
        page_info: args.page_info,
        settlement: args.settlement,
        is_pass_two: args.is_pass_two,
    };

    let frame_geom = HfFramePageGeom {
        page_width_pt: args.spec.width_pt,
        page_height_pt: args.spec.height_pt,
        eff_left_pt: eff_left,
        eff_right_pt: eff_right,
        margin_top_pt: args.spec.margin_top_pt,
        margin_bottom_pt: args.spec.margin_bottom_pt,
        display_page_number: args.page_info.display_page_number,
    };

    let (mut hdr_blocks_raw, mut hdr_h, hdr_frames, mut hdr_float_tables, mut hdr_comments) =
        if let Some(part) = hdr_part {
            layout_hf_part(
                part,
                &mut args.cache,
                content_w,
                frame_geom,
                eval,
                read,
                proof_out.as_deref_mut(),
            )?
        } else {
            (Vec::new(), 0.0, Vec::new(), Vec::new(), Vec::new())
        };
    let (ftr_blocks_raw, ftr_h, ftr_frames, mut ftr_float_tables, ftr_comments) =
        if let Some(part) = ftr_part {
            layout_hf_part(
                part,
                &mut args.cache,
                content_w,
                frame_geom,
                eval,
                read,
                proof_out,
            )?
        } else {
            (Vec::new(), 0.0, Vec::new(), Vec::new(), Vec::new())
        };
    hdr_comments.extend(ftr_comments);

    let header_present = !hdr_blocks_raw.is_empty() || !hdr_float_tables.is_empty();
    let footer_present = !ftr_blocks_raw.is_empty() || !ftr_float_tables.is_empty();
    let max_push_cap = (args.spec.height_pt * 0.45).max(args.spec.margin_top_pt);

    let top_gutter = if args.spec.gutter_at_top {
        args.spec.gutter_pt
    } else {
        0.0
    };
    let hdr_y0 = (args.spec.header_distance_pt + top_gutter).max(0.0);
    let hdr_pre_shift_origins = if let Some(part) = hdr_part
        && !hdr_blocks_raw.is_empty()
    {
        apply_header_top_and_bottom_wraps(
            part,
            &mut hdr_blocks_raw,
            &mut hdr_h,
            HeaderWrapGeom {
                hdr_y0,
                eff_left,
                content_w,
                width_pt: args.spec.width_pt,
                height_pt: args.spec.height_pt,
                margin_top_pt: args.spec.margin_top_pt,
                margin_bottom_pt: args.spec.margin_bottom_pt,
            },
            read.compat,
        )
    } else {
        BTreeMap::new()
    };
    shift_hf_floating_tables(&mut hdr_float_tables, hdr_y0);
    let hdr_float_bottom_pt = hdr_float_tables
        .iter()
        .map(|e| e.block.rect().y1)
        .filter(|&y1| y1.is_finite() && y1 <= max_push_cap)
        .fold(0.0_f64, f64::max);

    let effective_top_pt = if args.spec.margin_top_signed_pt < 0.0 {
        args.spec.margin_top_pt
    } else if header_present {
        args.spec
            .margin_top_pt
            .max((hdr_y0 + hdr_h).max(hdr_float_bottom_pt).min(max_push_cap))
    } else {
        args.spec.margin_top_pt
    };

    let bottom_cap = (args.spec.height_pt * 0.45).max(args.spec.margin_bottom_pt);
    let effective_bottom_margin = if args.spec.margin_bottom_signed_pt < 0.0 {
        args.spec.margin_bottom_pt
    } else if footer_present {
        args.spec
            .margin_bottom_pt
            .max((args.spec.footer_distance_pt + ftr_h).min(bottom_cap))
    } else {
        args.spec.margin_bottom_pt
    };
    let effective_bottom_pt =
        (args.spec.height_pt - effective_bottom_margin).max(effective_top_pt + 18.0);

    let mut headers = Vec::new();
    if let Some(part) = hdr_part
        && header_present
    {
        let has_inline = !hdr_blocks_raw.is_empty();
        let mut blocks = hdr_blocks_raw;
        shift_blocks_xy(&mut blocks, eff_left, hdr_y0);
        let inline_rect = Rect::new(eff_left, hdr_y0, eff_left + content_w, hdr_y0 + hdr_h);
        let mut box_rect = merge_hf_box_rect(has_inline.then_some(inline_rect), &hdr_float_tables);
        for entry in hdr_float_tables {
            box_rect = box_rect.union(entry.block.rect());
            blocks.push(entry.block);
        }
        headers.push(HeaderFooterBox {
            role: hdr_role,
            part_id: part.part_id.clone(),
            rect: box_rect,
            blocks: Arc::from(blocks),
        });
    }

    let mut footers = Vec::new();
    let ftr_y0 = (args.spec.height_pt - args.spec.footer_distance_pt - ftr_h).max(0.0);
    shift_hf_floating_tables(&mut ftr_float_tables, ftr_y0);
    if let Some(part) = ftr_part
        && footer_present
    {
        let has_inline = !ftr_blocks_raw.is_empty();
        let mut blocks = ftr_blocks_raw;
        shift_blocks_xy(&mut blocks, eff_left, ftr_y0);
        let inline_rect = Rect::new(eff_left, ftr_y0, eff_left + content_w, ftr_y0 + ftr_h);
        let mut box_rect = merge_hf_box_rect(has_inline.then_some(inline_rect), &ftr_float_tables);
        for entry in ftr_float_tables {
            box_rect = box_rect.union(entry.block.rect());
            blocks.push(entry.block);
        }
        footers.push(HeaderFooterBox {
            role: ftr_role,
            part_id: part.part_id.clone(),
            rect: box_rect,
            blocks: Arc::from(blocks),
        });
    }

    let margin_rect = Rect::new(
        eff_left,
        effective_top_pt,
        eff_left + content_w,
        effective_bottom_pt,
    );
    let page_rect = Rect::new(0.0, 0.0, args.spec.width_pt, args.spec.height_pt);
    let mut watermarks = Vec::new();
    let mut watermark_anchors = Vec::new();
    push_shifted_hf_frame_anchors(hdr_frames, hdr_y0, &mut watermark_anchors);
    push_shifted_hf_frame_anchors(ftr_frames, ftr_y0, &mut watermark_anchors);
    let mut wrap_obstacles = Vec::new();
    let hf_anchors_wrap = read
        .compat
        .applies(CompatibilityRule::HeaderFooterAnchorsWrapText);
    for (slot_idx, slot_pid, anchor_y, slot_blocks) in [
        (
            0usize,
            slots[hdr_role as usize].as_ref(),
            hdr_y0,
            headers.first().map(|h| h.blocks.as_ref()),
        ),
        (
            1usize,
            slots[ftr_role as usize].as_ref(),
            ftr_y0,
            footers.first().map(|f| f.blocks.as_ref()),
        ),
    ] {
        let Some(pid) = slot_pid else {
            continue;
        };
        if let Some(part) = args.catalog.parts.get(pid) {
            for wm in &part.watermarks {
                match wm {
                    ExtractedWatermark::Text(twm) => {
                        let rect = resolve_wm_rect(&twm.placement, margin_rect, page_rect);
                        watermarks.push(WatermarkBox {
                            text: twm.text.clone(),
                            font_family: twm.font_family.clone(),
                            font_size_pt: twm.font_size_pt,
                            color: twm.color,
                            opacity: twm.opacity,
                            rotation_deg: twm.rotation_deg,
                            rect,
                        });
                    }
                    ExtractedWatermark::Picture(pwm) => {
                        let rect = resolve_wm_rect(&pwm.placement, margin_rect, page_rect);
                        watermark_anchors.push(AnchorPlacement {
                            node_id: pwm.node_id,
                            rect,
                            behind_doc: true,
                            allow_overlap: true,
                            wrap_polygon_pt: Arc::from([]),
                            drawing: Some(Arc::new(DrawingBox {
                                node_id: pwm.node_id,
                                part_id: pwm.part_id.clone(),
                                embed_rel_id: pwm.embed_rel_id.clone(),
                                rect,
                                rotation_deg: pwm.rotation_deg,
                                flip_h: false,
                                flip_v: false,
                                opacity: 1.0,
                                crop: crate::drawing::CropRectFraction::default(),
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
                                style_extras: None,
                            })),
                        });
                    }
                }
            }
            for hf_anchor in &part.floating_anchors {
                let origin = if slot_idx == 0 {
                    hdr_pre_shift_origins
                        .get(&hf_anchor.para_id)
                        .copied()
                        .or_else(|| {
                            slot_blocks.and_then(|bs| find_hf_anchor_origin(bs, hf_anchor.para_id, None))
                        })
                } else {
                    slot_blocks.and_then(|bs| find_hf_anchor_origin(bs, hf_anchor.para_id, None))
                };
                let ctx = match origin {
                    Some((para_rect, Some(cell_rect)))
                        if hf_anchor.in_table_cell && hf_anchor.parsed.layout_in_cell =>
                    {
                        AnchorResolveCtx {
                            page_rect,
                            margin_rect,
                            col_rect: Rect::new(
                                para_rect.x0,
                                cell_rect.y0,
                                para_rect.x1,
                                cell_rect.y1,
                            ),
                            anchor_para_y_pt: para_rect.y0,
                            anchor_line_y_pt: para_rect.y0,
                            anchor_char_x_pt: para_rect.x0,
                            page_index: args.page_info.page_index,
                            mirror_margins: args.spec.mirror_margins,
                            in_header_footer: true,
                        }
                    }
                    Some((para_rect, _)) => AnchorResolveCtx {
                        page_rect,
                        margin_rect,
                        col_rect: margin_rect,
                        anchor_para_y_pt: para_rect.y0,
                        anchor_line_y_pt: para_rect.y0,
                        anchor_char_x_pt: para_rect.x0,
                        page_index: args.page_info.page_index,
                        mirror_margins: args.spec.mirror_margins,
                        in_header_footer: true,
                    },
                    None => AnchorResolveCtx {
                        page_rect,
                        margin_rect,
                        col_rect: margin_rect,
                        anchor_para_y_pt: anchor_y,
                        anchor_line_y_pt: anchor_y,
                        anchor_char_x_pt: eff_left,
                        page_index: args.page_info.page_index,
                        mirror_margins: args.spec.mirror_margins,
                        in_header_footer: true,
                    },
                };
                let (placement, obs_opt) =
                    resolve_anchor_placement(&hf_anchor.parsed, ctx, read.compat);
                watermark_anchors.push(placement);
                if hf_anchors_wrap && let Some(obs) = obs_opt {
                    wrap_obstacles.push(obs);
                }
            }
        }
    }

    Ok(PageHeaderFooterOutcome {
        margin_left_pt: eff_left,
        margin_right_pt: eff_right,
        effective_top_pt,
        effective_bottom_pt,
        headers,
        footers,
        watermarks,
        watermark_anchors,
        wrap_obstacles,
        comment_spans: hdr_comments,
    })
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

fn shift_opt_rect(rect: Option<Rect>, dx: f64, dy: f64) -> Option<Rect> {
    rect.map(|r| Rect::new(r.x0 + dx, r.y0 + dy, r.x1 + dx, r.y1 + dy))
}

fn apply_header_top_and_bottom_wraps(
    hdr_part: &ParsedHfPart,
    hdr_blocks_raw: &mut [BlockBox],
    hdr_h: &mut f64,
    geom: HeaderWrapGeom,
    compat: &CompatibilityProfile,
) -> BTreeMap<NodeId, (Rect, Option<Rect>)> {
    let mut pre_shift_origins = BTreeMap::new();
    let page_rect = Rect::new(0.0, 0.0, geom.width_pt, geom.height_pt);
    let prov_bottom = (geom.height_pt - geom.margin_bottom_pt).max(geom.margin_top_pt + 18.0);
    let prov_margin_rect = Rect::new(
        geom.eff_left,
        geom.margin_top_pt,
        geom.eff_left + geom.content_w,
        prov_bottom,
    );

    for hf_anchor in &hdr_part.floating_anchors {
        if hf_anchor.in_table_cell || hf_anchor.parsed.wrap_kind != DrawingWrapKind::TopAndBottom {
            continue;
        }
        let Some((para_local, cell_local)) =
            find_hf_anchor_origin(hdr_blocks_raw, hf_anchor.para_id, None)
        else {
            continue;
        };
        let para_page = Rect::new(
            para_local.x0 + geom.eff_left,
            para_local.y0 + geom.hdr_y0,
            para_local.x1 + geom.eff_left,
            para_local.y1 + geom.hdr_y0,
        );
        let cell_page = shift_opt_rect(cell_local, geom.eff_left, geom.hdr_y0);
        let ctx = AnchorResolveCtx {
            page_rect,
            margin_rect: prov_margin_rect,
            col_rect: prov_margin_rect,
            anchor_para_y_pt: para_page.y0,
            anchor_line_y_pt: para_page.y0,
            anchor_char_x_pt: para_page.x0,
            page_index: 0,
            mirror_margins: false,
            in_header_footer: true,
        };
        let (_, obs_opt) = resolve_anchor_placement(&hf_anchor.parsed, ctx, compat);
        let Some(obs) = obs_opt else {
            continue;
        };
        if obs.outer_rect.y0 < para_page.y1 - 0.5 && obs.outer_rect.y1 > para_page.y0 + 0.5 {
            pre_shift_origins
                .entry(hf_anchor.para_id)
                .or_insert((para_page, cell_page));
            let dy = (obs.outer_rect.y1 - para_page.y0).max(0.0);
            if dy > 1e-4 {
                for blk in hdr_blocks_raw.iter_mut() {
                    if blk.rect().y0 >= para_local.y0 - 0.5 {
                        shift_blocks_xy(std::slice::from_mut(blk), 0.0, dy);
                    }
                }
                *hdr_h = hdr_blocks_raw
                    .iter()
                    .map(|b| b.rect().y1)
                    .fold(*hdr_h, f64::max);
            }
        }
    }
    pre_shift_origins
}

fn find_hf_anchor_origin(
    blocks: &[BlockBox],
    target_para_id: NodeId,
    enclosing_cell: Option<Rect>,
) -> Option<(Rect, Option<Rect>)> {
    for blk in blocks {
        match blk {
            BlockBox::Paragraph(p) => {
                if p.paragraph_id == target_para_id {
                    return Some((p.content_rect, enclosing_cell));
                }
            }
            BlockBox::Table(t) => {
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        if let Some(found) =
                            find_hf_anchor_origin(&cell.blocks, target_para_id, Some(cell.rect))
                        {
                            return Some(found);
                        }
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
    None
}

fn collect_hf_table_anchored_drawings(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    tbl: &OoxmlElement,
    theme: &ThemeCatalog,
    options: &LayoutOptions<'_>,
    out: &mut Vec<ParsedHfAnchor>,
) {
    let mut stack = vec![tbl];
    let mut visited = 0_usize;
    while let Some(el) = stack.pop() {
        visited += 1;
        if visited > 16_384 {
            break;
        }
        if el.is_wml("p") {
            collect_hf_anchored_drawings(pkg, part_id, el, el.id, true, theme, options, out);
            continue;
        }
        for child in el.children.iter().rev() {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_hf_anchored_drawings(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    para: &OoxmlElement,
    para_id: NodeId,
    in_table_cell: bool,
    theme: &ThemeCatalog,
    options: &LayoutOptions<'_>,
    out: &mut Vec<ParsedHfAnchor>,
) {
    let mut stack = vec![para];
    let mut visited = 0_usize;
    while let Some(el) = stack.pop() {
        visited += 1;
        if visited > 4_096 {
            break;
        }
        if el.local_name.as_ref() == "AlternateContent" {
            let chosen = el
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.local_name.as_ref() == "Choice")
                .or_else(|| {
                    el.children
                        .iter()
                        .filter_map(OoxmlNode::as_element)
                        .find(|c| c.local_name.as_ref() == "Fallback")
                });
            if let Some(branch) = chosen {
                stack.push(branch);
            }
            continue;
        }
        if el.is_wml("drawing") && drawing_is_anchored(el) {
            if let Some(parsed) = parse_anchored_drawing(
                el,
                part_id,
                Some(pkg),
                theme,
                crate::drawing::DrawingResolveOptions {
                    preprobed_media: options.preprobed_media,
                    strict_sandbox_media: options.strict_sandbox_media,
                    ..crate::drawing::DrawingResolveOptions::default()
                },
            ) {
                out.push(ParsedHfAnchor {
                    para_id,
                    in_table_cell,
                    parsed,
                });
            }
            continue;
        }
        for child in el.children.iter().rev() {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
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

fn shift_hf_floating_tables(entries: &mut [HfFloatingTableEntry], slot_y0: f64) {
    if slot_y0 == 0.0 {
        return;
    }
    for entry in entries {
        if entry.v_anchor_is_text {
            shift_blocks_xy(std::slice::from_mut(&mut entry.block), 0.0, slot_y0);
        }
    }
}

fn merge_hf_box_rect(inline_rect: Option<Rect>, floats: &[HfFloatingTableEntry]) -> Rect {
    inline_rect
        .or_else(|| floats.first().map(|e| e.block.rect()))
        .unwrap_or(Rect::ZERO)
}

fn push_shifted_hf_frame_anchors(
    entries: Vec<FrameAnchorEntry>,
    slot_y0: f64,
    out: &mut Vec<AnchorPlacement>,
) {
    for mut entry in entries {
        if entry.v_anchor == FrameVAnchor::Text && slot_y0 != 0.0 {
            entry.placement.rect = Rect::new(
                entry.placement.rect.x0,
                entry.placement.rect.y0 + slot_y0,
                entry.placement.rect.x1,
                entry.placement.rect.y1 + slot_y0,
            );
            if let Some(drawing) = entry.placement.drawing.as_mut() {
                shift_drawing_box(Arc::make_mut(drawing), 0.0, slot_y0);
            }
        }
        out.push(entry.placement);
    }
}

fn layout_hf_part(
    part: &ParsedHfPart,
    cache: &mut HfCacheAccess<'_>,
    content_width: f64,
    frame_geom: HfFramePageGeom,
    eval: HfEvalRef<'_>,
    read: FlowReadEnv<'_>,
    proof_out: Option<&mut HfProofSink<'_>>,
) -> Result<HfFragmentResult, LayoutError> {
    if part.flow_blocks.is_empty() {
        return Ok((Vec::new(), 0.0, Vec::new(), Vec::new(), Vec::new()));
    }
    let width_key = (content_width * 1_000.0).round().max(1.0) as u64;
    let cache_key = (part.part_id.clone(), width_key);
    let allow_cache = !part.has_dynamic_fields
        && !part_has_frame_pr(&part.flow_blocks)
        && !part_has_floating_table(&part.flow_blocks);
    if allow_cache && let Some(cached) = cache.get_cached(&cache_key) {
        if let Some(sink) = proof_out
            && sink.emitted_static.insert(cache_key)
        {
            sink.chunks.extend(cached.proof_chunks.iter().cloned());
        }
        return Ok((
            cached.blocks.clone(),
            cached.height_pt,
            cached.frame_anchors.clone(),
            Vec::new(),
            cached.comment_spans.clone(),
        ));
    }

    let mut local_proof = Vec::new();
    let collect_comments = read.collect_comments_active();
    let mut local_comments = BTreeMap::new();
    let mut flow_ctx = FlowBuildContext {
        read,
        proof_chunks: &mut local_proof,
        comment_spans: collect_comments.then_some(&mut local_comments),
    };
    let out = layout_story_blocks_unbounded_with_frames(
        &part.flow_blocks,
        StoryFragmentOpts {
            part_id: &part.part_id,
            col_width: content_width,
            page_info: eval.page_info,
            settlement: eval.settlement,
            is_pass_two: eval.is_pass_two,
            note_ctx: NoteMarkContext::default(),
            vertical_mode: rocx_fonts::VerticalLayoutMode::Horizontal,
            font_scale: 1.0,
            ln_spc_reduction: 0.0,
        },
        &mut flow_ctx,
        frame_geom,
    )?;
    let comment_spans: Vec<_> = local_comments.into_iter().collect();

    if let Some(sink) = proof_out
        && (!allow_cache || sink.emitted_static.insert(cache_key.clone()))
    {
        sink.chunks.extend(local_proof.iter().cloned());
    }

    if allow_cache && out.frame_anchors.is_empty() && out.float_tables.is_empty() {
        cache.insert_cached(
            cache_key,
            CachedHfEntry {
                blocks: out.blocks.clone(),
                height_pt: out.height_pt,
                frame_anchors: out.frame_anchors.clone(),
                proof_chunks: local_proof,
                comment_spans: comment_spans.clone(),
            },
        );
    }
    Ok((
        out.blocks,
        out.height_pt,
        out.frame_anchors,
        out.float_tables,
        comment_spans,
    ))
}

fn part_has_floating_table(blocks: &[StoryBlock]) -> bool {
    blocks.iter().any(|b| match b {
        StoryBlock::Table(t) => t.element.children.iter().any(|c| {
            c.as_element()
                .filter(|e| e.is_wml("tblPr"))
                .is_some_and(|pr| {
                    pr.children
                        .iter()
                        .any(|pc| pc.as_element().is_some_and(|e| e.is_wml("tblpPr")))
                })
        }),
        _ => false,
    })
}

fn part_has_frame_pr(blocks: &[StoryBlock]) -> bool {
    blocks.iter().any(|b| match b {
        StoryBlock::Paragraph(p) => elem_has_frame_pr(p.element.as_ref()),
        _ => false,
    })
}

fn elem_has_frame_pr(el: &OoxmlElement) -> bool {
    el.children.iter().any(|child| {
        let Some(p_pr) = child.as_element().filter(|e| e.is_wml("pPr")) else {
            return false;
        };
        p_pr.children
            .iter()
            .any(|p_child| p_child.as_element().is_some_and(|e| e.is_wml("framePr")))
    })
}

fn blocks_have_fields(blocks: &[StoryBlock]) -> bool {
    blocks.iter().any(|b| match b {
        StoryBlock::Paragraph(p) => elem_has_fields(p.element.as_ref()),
        StoryBlock::Table(t) => elem_has_fields(t.element.as_ref()),
        StoryBlock::SubDocument { .. } => false,
    })
}

fn elem_has_fields(el: &OoxmlElement) -> bool {
    if matches!(
        el.local_name.as_ref(),
        "fldSimple" | "fldChar" | "instrText"
    ) && el.namespace == XmlNamespace::Wml
    {
        return true;
    }
    for child in &el.children {
        if let OoxmlNode::Element(ce) = child
            && elem_has_fields(ce)
        {
            return true;
        }
    }
    false
}

/// Scans a header/footer paragraph for VML watermarks; returns `true` when the paragraph holds ONLY watermarks.
fn extract_watermarks_from_para(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    para_el: &OoxmlElement,
    out: &mut Vec<ExtractedWatermark>,
) -> bool {
    let mut found_wm = false;
    let mut has_other_content = false;
    scan_para_for_wm(
        pkg,
        part_id,
        para_el,
        out,
        &mut found_wm,
        &mut has_other_content,
    );
    found_wm && !has_other_content
}

fn scan_para_for_wm(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    el: &OoxmlElement,
    out: &mut Vec<ExtractedWatermark>,
    found_wm: &mut bool,
    has_other_content: &mut bool,
) {
    for child in &el.children {
        let OoxmlNode::Element(ce) = child else {
            continue;
        };
        if ce.namespace == XmlNamespace::Wml {
            match ce.local_name.as_ref() {
                "pPr" | "rPr" | "proofErr" | "bookmarkStart" | "bookmarkEnd" => continue,
                "r" | "ins" | "moveTo" | "hyperlink" | "sdt" | "sdtContent" => {
                    scan_para_for_wm(pkg, part_id, ce, out, found_wm, has_other_content);
                    continue;
                }
                "pict" => {
                    let before = out.len();
                    extract_pict_watermarks(pkg, part_id, ce, out);
                    if out.len() > before {
                        *found_wm = true;
                        if pict_has_non_watermark_shapes(ce) {
                            *has_other_content = true;
                        }
                    } else {
                        *has_other_content = true;
                    }
                    continue;
                }
                _ => {
                    *has_other_content = true;
                    continue;
                }
            }
        }
        *has_other_content = true;
    }
}

fn pict_has_non_watermark_shapes(pict: &OoxmlElement) -> bool {
    for child in &pict.children {
        let OoxmlNode::Element(ce) = child else {
            continue;
        };
        if ce.namespace == XmlNamespace::Vml
            && ce.local_name.as_ref() == "shape"
            && !is_watermark_shape(ce)
        {
            return true;
        }
    }
    false
}

fn extract_pict_watermarks(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    pict: &OoxmlElement,
    out: &mut Vec<ExtractedWatermark>,
) {
    for child in &pict.children {
        let OoxmlNode::Element(shape) = child else {
            continue;
        };
        if shape.namespace == XmlNamespace::Vml
            && shape.local_name.as_ref() == "shape"
            && is_watermark_shape(shape)
        {
            if let Some(wm) = parse_vml_watermark_shape(pkg, part_id, shape) {
                out.push(wm);
            }
        } else if shape.namespace == XmlNamespace::Vml && shape.local_name.as_ref() == "group" {
            extract_pict_watermarks(pkg, part_id, shape, out);
        }
    }
}

fn is_watermark_shape(shape: &OoxmlElement) -> bool {
    if let Some(id) = any_attr(shape, "id") {
        let lower = id.to_ascii_lowercase();
        if lower.contains("watermark") || lower.contains("powerpluswatermark") {
            return true;
        }
    }
    let style = any_attr(shape, "style").unwrap_or("");
    let props = parse_css_props(style);
    let is_abs_back = props.get("position").is_some_and(|p| p == "absolute")
        && props
            .get("z-index")
            .and_then(|z| z.parse::<i64>().ok())
            .is_some_and(|z| z < 0);
    let has_textpath = find_vml_child(shape, "textpath").is_some();
    let has_imagedata = find_vml_child(shape, "imagedata").is_some();
    has_textpath || (has_imagedata && is_abs_back)
}

fn parse_vml_watermark_shape(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    shape: &OoxmlElement,
) -> Option<ExtractedWatermark> {
    let style_raw = any_attr(shape, "style").unwrap_or("");
    let props = parse_css_props(style_raw);
    let width_pt = props
        .get("width")
        .and_then(|v| parse_css_length_pt(v))
        .unwrap_or(468.0)
        .max(12.0);
    let height_pt = props
        .get("height")
        .and_then(|v| parse_css_length_pt(v))
        .unwrap_or(117.0)
        .max(12.0);
    let margin_left_pt = props
        .get("margin-left")
        .and_then(|v| parse_css_length_pt(v))
        .unwrap_or(0.0);
    let margin_top_pt = props
        .get("margin-top")
        .and_then(|v| parse_css_length_pt(v))
        .unwrap_or(0.0);
    let rotation_deg = props
        .get("rotation")
        .and_then(|v| v.trim_end_matches("deg").trim().parse::<f64>().ok())
        .map_or(0.0, normalize_degrees);

    let h_align = match props.get("mso-position-horizontal").map(String::as_str) {
        Some("center") => WmAlign::Center,
        Some("left") => WmAlign::Start,
        Some("right") => WmAlign::End,
        _ => WmAlign::Explicit,
    };
    let h_rel = match props
        .get("mso-position-horizontal-relative")
        .map(String::as_str)
    {
        Some("page") => WmRel::Page,
        _ => WmRel::Margin,
    };
    let v_align = match props.get("mso-position-vertical").map(String::as_str) {
        Some("center") => WmAlign::Center,
        Some("top") => WmAlign::Start,
        Some("bottom") => WmAlign::End,
        _ => WmAlign::Explicit,
    };
    let v_rel = match props
        .get("mso-position-vertical-relative")
        .map(String::as_str)
    {
        Some("page") => WmRel::Page,
        _ => WmRel::Margin,
    };

    let placement = WmRectSpec {
        width_pt,
        height_pt,
        margin_left_pt,
        margin_top_pt,
        h_align,
        h_rel,
        v_align,
        v_rel,
    };

    if let Some(tp) = find_vml_child(shape, "textpath") {
        let text = any_attr(tp, "string").unwrap_or("").to_owned();
        if text.is_empty() {
            return None;
        }
        let tp_style = any_attr(tp, "style").unwrap_or("");
        let tp_props = parse_css_props(tp_style);
        let font_family = tp_props
            .get("font-family")
            .map(|s| s.trim_matches(|c| c == '"' || c == '\'').trim().to_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Calibri".to_owned());
        let parsed_sz = tp_props
            .get("font-size")
            .and_then(|s| parse_css_length_pt(s));
        let font_size_pt = match parsed_sz {
            Some(sz) if sz > 2.0 => sz as f32,
            _ => {
                let chars = text.chars().count().max(1) as f64;
                ((height_pt * 0.72).min(width_pt / (chars * 0.55))).clamp(12.0, height_pt.max(12.0))
                    as f32
            }
        };
        let color = any_attr(shape, "fillcolor")
            .and_then(parse_vml_color)
            .unwrap_or_else(|| RgbColor::new(0xC0, 0xC0, 0xC0));
        let opacity = find_vml_child(shape, "fill")
            .and_then(|f| any_attr(f, "opacity"))
            .and_then(parse_opacity)
            .unwrap_or(0.5);
        return Some(ExtractedWatermark::Text(ExtractedTextWatermark {
            text: Arc::from(text),
            font_family: Arc::from(font_family),
            font_size_pt,
            color,
            opacity,
            rotation_deg,
            placement,
        }));
    }

    if let Some(img) = find_vml_child(shape, "imagedata") {
        let rid = any_rel_attr(img);
        let valid_embed = rid.and_then(|id| {
            let rel = pkg.relationships().find_by_id(Some(part_id), id)?;
            (rel.target_mode == TargetMode::Internal).then(|| Arc::from(id))
        });
        return Some(ExtractedWatermark::Picture(ExtractedPictureWatermark {
            node_id: shape.id,
            part_id: part_id.clone(),
            embed_rel_id: valid_embed,
            rotation_deg,
            placement,
        }));
    }

    None
}

fn resolve_wm_rect(spec: &WmRectSpec, margin_rect: Rect, page_rect: Rect) -> Rect {
    let href = match spec.h_rel {
        WmRel::Margin => margin_rect,
        WmRel::Page => page_rect,
    };
    let vref = match spec.v_rel {
        WmRel::Margin => margin_rect,
        WmRel::Page => page_rect,
    };
    let x0 = match spec.h_align {
        WmAlign::Center => href.x0 + (href.width() - spec.width_pt) * 0.5,
        WmAlign::Start => href.x0,
        WmAlign::End => href.x1 - spec.width_pt,
        WmAlign::Explicit => href.x0 + spec.margin_left_pt,
    };
    let y0 = match spec.v_align {
        WmAlign::Center => vref.y0 + (vref.height() - spec.height_pt) * 0.5,
        WmAlign::Start => vref.y0,
        WmAlign::End => vref.y1 - spec.height_pt,
        WmAlign::Explicit => vref.y0 + spec.margin_top_pt,
    };
    Rect::new(x0, y0, x0 + spec.width_pt, y0 + spec.height_pt)
}

fn find_vml_child<'a>(parent: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    parent.children.iter().find_map(|c| {
        let OoxmlNode::Element(el) = c else {
            return None;
        };
        (el.namespace == XmlNamespace::Vml && el.local_name.as_ref() == local)
            .then_some(el.as_ref())
    })
}

fn any_attr<'a>(el: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    el.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

pub(crate) fn any_rel_attr(el: &OoxmlElement) -> Option<&str> {
    el.attributes
        .iter()
        .find(|a| {
            (a.namespace == XmlNamespace::Rels
                || a.namespace == XmlNamespace::Vml
                || a.namespace == XmlNamespace::None
                || a.namespace.as_str() == rocx_store::OLE_OFFICE_NS)
                && (a.local_name.as_ref() == "id"
                    || a.local_name.as_ref() == "relid"
                    || a.local_name.as_ref() == "embed")
        })
        .map(|a| a.value.as_ref())
}

pub(crate) fn parse_css_props(style: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for decl in style.split(';') {
        if let Some((k, v)) = decl.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_owned();
            if !key.is_empty() && !val.is_empty() {
                out.insert(key, val);
            }
        }
    }
    out
}

pub(crate) fn parse_css_length_pt(raw: &str) -> Option<f64> {
    let s = raw.trim().to_ascii_lowercase();
    if let Some(v) = s.strip_suffix("pt") {
        v.trim().parse::<f64>().ok().filter(|n| n.is_finite())
    } else if let Some(v) = s.strip_suffix("in") {
        v.trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(|n| n * 72.0)
    } else if let Some(v) = s.strip_suffix("cm") {
        v.trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(|n| n * 72.0 / 2.54)
    } else if let Some(v) = s.strip_suffix("mm") {
        v.trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(|n| n * 72.0 / 25.4)
    } else if let Some(v) = s.strip_suffix("px") {
        v.trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite())
            .map(|n| n * 0.75)
    } else {
        s.parse::<f64>().ok().filter(|n| n.is_finite())
    }
}

fn normalize_degrees(deg: f64) -> f64 {
    if !deg.is_finite() {
        return 0.0;
    }
    ((deg % 360.0) + 360.0) % 360.0
}

fn parse_opacity(raw: &str) -> Option<f32> {
    let s = raw.trim();
    if let Some(pct) = s.strip_suffix('%') {
        pct.trim()
            .parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| (v / 100.0).clamp(0.0, 1.0))
    } else {
        s.parse::<f32>()
            .ok()
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, 1.0))
    }
}

fn parse_vml_color(raw: &str) -> Option<RgbColor> {
    let trimmed = raw.split_whitespace().next()?;
    match trimmed.to_ascii_lowercase().as_str() {
        "silver" => Some(RgbColor::new(0xC0, 0xC0, 0xC0)),
        "gray" | "grey" => Some(RgbColor::new(0x80, 0x80, 0x80)),
        "black" => Some(RgbColor::new(0x00, 0x00, 0x00)),
        "white" => Some(RgbColor::new(0xFF, 0xFF, 0xFF)),
        "red" => Some(RgbColor::new(0xFF, 0x00, 0x00)),
        "blue" => Some(RgbColor::new(0x00, 0x00, 0xFF)),
        _ => RgbColor::from_hex(trimmed),
    }
}

#[cfg(test)]
mod tests {
    use rocx_store::{
        CONTENT_TYPE_FOOTER, CONTENT_TYPE_HEADER, REL_TYPE_FOOTER, REL_TYPE_HEADER, VML_NS, WML_NS,
    };

    use super::{normalize_degrees, parse_opacity, parse_vml_color};
    use crate::line_break::{LayoutOptions, layout_document_full};
    use crate::model::HeaderFooterRole;
    use crate::tests::{ExtraTestPart, build_test_pkg_extra, bundled_measurer};
    use crate::theme::RgbColor;

    #[test]
    fn headers_footers_variants_inheritance_dynamic_fields_and_watermark() {
        let hdr_first = format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:fldSimple w:instr="PAGE"/><w:r><w:t> FirstHdr</w:t></w:r></w:p></w:hdr>"#
        );
        let hdr_even = format!(
            r#"<w:hdr xmlns:w="{WML_NS}" xmlns:v="{VML_NS}"><w:p><w:r><w:pict><v:shape id="PowerPlusWaterMarkObject1" style="position:absolute;width:120pt;height:40pt;rotation:315"><v:textpath string="CONFIDENTIAL" style="font-family:Calibri;font-size:24pt"/></v:shape></w:pict></w:r><w:r><w:t>EvenHdr</w:t></w:r></w:p></w:hdr>"#
        );
        let hdr_default = format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:fldSimple w:instr="STYLEREF Heading1"/></w:p></w:hdr>"#
        );
        let ftr_default = format!(
            r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Total </w:t></w:r><w:fldSimple w:instr="NUMPAGES"/></w:p></w:ftr>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>SecOneHead</w:t></w:r></w:p>
                <w:p><w:r><w:br w:type="page"/><w:t>PageTwoEven</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:titlePg/><w:headerReference w:type="first" r:id="rIdHF"/><w:headerReference w:type="even" r:id="rIdHE"/><w:headerReference w:type="default" r:id="rIdHD"/><w:footerReference w:type="default" r:id="rIdFD"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="-720" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720"/></w:sectPr></w:pPr><w:r><w:t>SecOneEnd</w:t></w:r></w:p>
                <w:p><w:r><w:t>SectionTwoInherited</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:basedOn w:val="Normal"/></w:style>
            </w:styles>"#
        );
        let settings =
            format!(r#"<w:settings xmlns:w="{WML_NS}"><w:evenAndOddHeaders/></w:settings>"#);
        let pkg = build_test_pkg_extra(
            &doc,
            &styles,
            &settings,
            None,
            None,
            &[
                ExtraTestPart {
                    part_path: "word/header1.xml",
                    content_type: CONTENT_TYPE_HEADER,
                    rel_id: "rIdHF",
                    rel_type: REL_TYPE_HEADER,
                    target: "header1.xml",
                    xml: &hdr_first,
                },
                ExtraTestPart {
                    part_path: "word/header2.xml",
                    content_type: CONTENT_TYPE_HEADER,
                    rel_id: "rIdHE",
                    rel_type: REL_TYPE_HEADER,
                    target: "header2.xml",
                    xml: &hdr_even,
                },
                ExtraTestPart {
                    part_path: "word/header3.xml",
                    content_type: CONTENT_TYPE_HEADER,
                    rel_id: "rIdHD",
                    rel_type: REL_TYPE_HEADER,
                    target: "header3.xml",
                    xml: &hdr_default,
                },
                ExtraTestPart {
                    part_path: "word/footer1.xml",
                    content_type: CONTENT_TYPE_FOOTER,
                    rel_id: "rIdFD",
                    rel_type: REL_TYPE_FOOTER,
                    target: "footer1.xml",
                    xml: &ftr_default,
                },
            ],
        );
        let measurer = bundled_measurer();
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        assert!(layout.pages.len() >= 3);
        assert_eq!(
            layout.pages[0].headers[0].role,
            HeaderFooterRole::HeaderFirst
        );
        assert_eq!(
            layout.pages[1].headers[0].role,
            HeaderFooterRole::HeaderEven
        );
        assert!(!layout.pages[1].watermarks.is_empty());
        assert_eq!(
            layout.pages[2].headers[0].role,
            HeaderFooterRole::HeaderDefault
        );
        assert!(layout.pages[0].footers.is_empty());
        assert!(layout.pages[1].footers.is_empty());
        assert!(!layout.pages[2].footers.is_empty());

        assert_eq!(
            parse_vml_color("silver"),
            Some(RgbColor::new(0xC0, 0xC0, 0xC0))
        );
        assert_eq!(
            parse_vml_color("red"),
            Some(RgbColor::new(0xFF, 0x00, 0x00))
        );
        assert_eq!(parse_vml_color("unknown"), None);
        assert!((parse_opacity("50%").expect("pct") - 0.5).abs() < 1e-6);
        assert!((normalize_degrees(-45.0) - 315.0).abs() < 1e-6);
        assert_eq!(normalize_degrees(f64::NAN), 0.0);
    }

    #[test]
    fn footer_frame_pr_places_anchor_at_page_coords_without_pushing_margin() {
        let ftr_xml = format!(
            r#"<w:ftr xmlns:w="{WML_NS}">
                <w:p><w:pPr><w:pStyle w:val="Fuzeile"/><w:framePr w:w="3788" w:hRule="auto" w:wrap="around" w:x="7939" w:y="568"/></w:pPr><w:r><w:t>Line One</w:t></w:r></w:p>
                <w:p><w:pPr><w:pStyle w:val="Fuzeile"/><w:framePr w:w="3788" w:hRule="auto" w:wrap="around" w:x="7939" w:y="568"/></w:pPr><w:r><w:t>Line Two</w:t></w:r></w:p>
            </w:ftr>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
                <w:p><w:r><w:t>Body text</w:t></w:r></w:p>
                <w:sectPr>
                    <w:footerReference w:type="default" r:id="rIdF1"/>
                    <w:pgSz w:w="11906" w:h="16838"/>
                    <w:pgMar w:top="1440" w:right="1418" w:bottom="851" w:left="567" w:header="454" w:footer="567"/>
                </w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="20"/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="Fuzeile">
                    <w:basedOn w:val="Normal"/>
                    <w:pPr><w:framePr w:w="3742" w:wrap="around" w:vAnchor="page" w:hAnchor="page" w:x="7293" w:y="443"/></w:pPr>
                </w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg_extra(
            &doc,
            &styles,
            &settings,
            None,
            None,
            &[ExtraTestPart {
                part_path: "word/footer1.xml",
                content_type: CONTENT_TYPE_FOOTER,
                rel_id: "rIdF1",
                rel_type: REL_TYPE_FOOTER,
                target: "footer1.xml",
                xml: &ftr_xml,
            }],
        );
        let measurer = bundled_measurer();
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        assert_eq!(layout.pages.len(), 1);
        let page = &layout.pages[0];
        assert!(page.footers.is_empty(), "framePr-only footer has no flow blocks");
        assert_eq!(page.floating_anchors.len(), 1);
        let anchor = &page.floating_anchors[0];
        assert!((anchor.rect.x0 - 396.95).abs() < 0.5, "got x0={}", anchor.rect.x0);
        assert!((anchor.rect.y0 - 28.4).abs() < 0.5, "got y0={}", anchor.rect.y0);
        let db = anchor.drawing.as_ref().expect("frame drawing");
        assert_eq!(db.textbox_blocks.len(), 2);
    }

    #[test]
    fn header_floating_table_uses_page_coords_and_pushes_body_top() {
        let hdr_xml = format!(
            r#"<w:hdr xmlns:w="{WML_NS}">
                <w:tbl>
                    <w:tblPr>
                        <w:tblpPr w:horzAnchor="page" w:vertAnchor="page" w:tblpX="1212" w:tblpY="729"/>
                        <w:tblW w:w="9615.0" w:type="dxa"/>
                    </w:tblPr>
                    <w:tblGrid><w:gridCol w:w="4000"/><w:gridCol w:w="5615"/></w:tblGrid>
                    <w:tr>
                        <w:trPr><w:trHeight w:val="1470" w:hRule="atLeast"/></w:trPr>
                        <w:tc><w:p><w:r><w:t>Logo</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>Centered Heading</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:p/>
            </w:hdr>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
                <w:p><w:r><w:t>Body text</w:t></w:r></w:p>
                <w:sectPr>
                    <w:headerReference w:type="default" r:id="rIdH1"/>
                    <w:pgSz w:w="11906" w:h="16838"/>
                    <w:pgMar w:top="1134" w:right="1800" w:bottom="1134" w:left="1800" w:header="720" w:footer="720"/>
                </w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial"/><w:sz w:val="20"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg_extra(
            &doc,
            &styles,
            &settings,
            None,
            None,
            &[ExtraTestPart {
                part_path: "word/header1.xml",
                content_type: CONTENT_TYPE_HEADER,
                rel_id: "rIdH1",
                rel_type: REL_TYPE_HEADER,
                target: "header1.xml",
                xml: &hdr_xml,
            }],
        );
        let measurer = bundled_measurer();
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("hf float");
        let page = &layout.pages[0];
        assert_eq!(page.headers.len(), 1);
        let tbl_blk = page.headers[0]
            .blocks
            .iter()
            .find_map(|b| match b {
                crate::model::BlockBox::Table(t) => Some(t),
                _ => None,
            })
            .expect("floating header table block");
        assert!(
            (tbl_blk.rect.x0 - 60.6).abs() < 0.5,
            "page-anchored floating header table must be at x=60.6pt (not margin-shifted 150.6pt), got {}",
            tbl_blk.rect.x0
        );
        assert!(
            (tbl_blk.rect.y0 - 36.45).abs() < 0.5,
            "page-anchored floating header table must be at y=36.45pt, got {}",
            tbl_blk.rect.y0
        );
        let body_y0 = page.columns[0].blocks[0].rect().y0;
        assert!(
            body_y0 >= tbl_blk.rect.y1 - 0.5,
            "body top ({body_y0}) must clear floating header table bottom ({})",
            tbl_blk.rect.y1
        );
    }

    #[test]
    fn header_wrap_top_and_bottom_pushes_header_flow_below_logo_while_wrap_none_does_not() {
        let wp_ns = rocx_store::WP_NS;
        let a_ns = rocx_store::DRAWINGML_NS;
        let run_case = |wrap_tag: &str| {
            let hdr_xml = format!(
                r#"<w:hdr xmlns:w="{WML_NS}" xmlns:wp="{wp_ns}" xmlns:a="{a_ns}">
                    <w:p>
                        <w:r><w:t>HEADER TOP LINE</w:t></w:r>
                        <w:r><w:drawing><wp:anchor allowOverlap="1" behindDoc="0" distT="0" distB="0" distL="0" distR="0" relativeHeight="0" simplePos="0">
                            <wp:simplePos x="0" y="0"/>
                            <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                            <wp:positionV relativeFrom="paragraph"><wp:posOffset>-124459</wp:posOffset></wp:positionV>
                            <wp:extent cx="1022985" cy="991235"/>
                            <wp:effectExtent l="0" t="0" r="0" b="0"/>
                            {wrap_tag}
                            <wp:docPr id="1" name="Seal"/>
                            <a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/2006/picture"/></a:graphic>
                        </wp:anchor></w:drawing></w:r>
                    </w:p>
                    <w:p><w:r><w:t>SECOND HEADER LINE</w:t></w:r></w:p>
                </w:hdr>"#
            );
            let doc = format!(
                r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>
                    <w:p><w:r><w:t>Body text</w:t></w:r></w:p>
                    <w:sectPr>
                        <w:headerReference w:type="default" r:id="rIdH1"/>
                        <w:pgSz w:w="11907" w:h="16840"/>
                        <w:pgMar w:top="1418" w:right="1701" w:bottom="1078" w:left="1701" w:header="567" w:footer="709"/>
                    </w:sectPr>
                </w:body></w:document>"#
            );
            let styles = format!(
                r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial"/><w:sz w:val="20"/></w:rPr></w:style></w:styles>"#
            );
            let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
            let pkg = build_test_pkg_extra(
                &doc,
                &styles,
                &settings,
                None,
                None,
                &[ExtraTestPart {
                    part_path: "word/header1.xml",
                    content_type: CONTENT_TYPE_HEADER,
                    rel_id: "rIdH1",
                    rel_type: REL_TYPE_HEADER,
                    target: "header1.xml",
                    xml: &hdr_xml,
                }],
            );
            let measurer = bundled_measurer();
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("hdr wrap")
        };

        let tb_layout = run_case(r#"<wp:wrapTopAndBottom distT="0" distB="0"/>"#);
        let none_layout = run_case(r#"<wp:wrapNone/>"#);

        let tb_page = &tb_layout.pages[0];
        let none_page = &none_layout.pages[0];
        let tb_logo = &tb_page.floating_anchors[0].rect;
        let none_logo = &none_page.floating_anchors[0].rect;
        assert!(
            (tb_logo.y0 - none_logo.y0).abs() < 0.25,
            "wrapTopAndBottom logo must stay anchored at pre-shift y ({} vs {})",
            tb_logo.y0,
            none_logo.y0
        );

        let tb_hdr_p0_y0 = tb_page.headers[0].blocks[0].rect().y0;
        let tb_hdr_p1_y0 = tb_page.headers[0].blocks[1].rect().y0;
        let none_hdr_p0_y0 = none_page.headers[0].blocks[0].rect().y0;
        assert!(
            tb_hdr_p0_y0 >= tb_logo.y1 - 0.5 && tb_hdr_p0_y0 > none_hdr_p0_y0 + 50.0,
            "wrapTopAndBottom must push header p0 ({tb_hdr_p0_y0}) below logo y1 ({}) vs wrapNone ({none_hdr_p0_y0})",
            tb_logo.y1
        );
        assert!(
            tb_hdr_p1_y0 > tb_hdr_p0_y0 + 5.0,
            "subsequent header p1 ({tb_hdr_p1_y0}) must shift cleanly below p0 ({tb_hdr_p0_y0})"
        );
        let tb_body_y0 = tb_page.columns[0].blocks[0].rect().y0;
        let none_body_y0 = none_page.columns[0].blocks[0].rect().y0;
        assert!(
            tb_body_y0 > none_body_y0 + 40.0 && tb_body_y0 >= tb_page.headers[0].rect.y1 - 0.5,
            "body top ({tb_body_y0}) must expand below shifted header ({}) vs wrapNone ({none_body_y0})",
            tb_page.headers[0].rect.y1
        );
    }
}
