use super::{
    AnchorPlacement, AnchorResolveCtx, Arc, BTreeMap, BTreeSet, BlockBox, CompatibilityProfile,
    CompatibilityRule, DocumentViewMode, DrawingBox, DrawingWrapKind, ExtractedWatermark,
    FlowReadEnv, HeaderFooterBox, HeaderFooterCatalog, HeaderFooterRole, HeaderWrapGeom, HfEvalRef,
    HfFramePageGeom, HfProofSink, LayoutError, LayoutOptions, MAX_HEADER_FOOTER_PARTS, NodeId,
    OoxmlNode, OoxmlPackage, PageHeaderFooterOutcome, ParsedHfPart, PartId, REL_TYPE_FOOTER,
    REL_TYPE_HEADER, Rect, ResolvePageHfArgs, SectionSpec, StoryBlock, TargetMode, ThemeCatalog,
    WatermarkBox, XmlNamespace, blocks_have_fields, collect_hf_anchored_drawings,
    collect_hf_table_anchored_drawings, effective_page_lr_margins, extract_watermarks_from_para,
    find_hf_anchor_origin, layout_hf_part, layout_hf_textbox_content, merge_hf_box_rect, on_off_str,
    parse_anchored_drawing, push_shifted_hf_frame_anchors, resolve_anchor_placement,
    resolve_wm_rect, settings_part_id, shift_blocks_xy, shift_hf_floating_tables,
    walk_story_blocks_with_package_for_mode, wml_attr,
};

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
                            slot_blocks
                                .and_then(|bs| find_hf_anchor_origin(bs, hf_anchor.para_id, None))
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
                let reparsed = hf_anchor.drawing_el.as_deref().and_then(|drawing_el| {
                    let mut layout_tbx = |txbx_content: &rocx_store::OoxmlElement,
                                          params: crate::drawing::TextboxLayoutParams|
                     -> Vec<BlockBox> {
                        layout_hf_textbox_content(
                            txbx_content,
                            pid,
                            params,
                            args.page_info,
                            args.settlement,
                            args.is_pass_two,
                            read,
                        )
                    };
                    parse_anchored_drawing(
                        drawing_el,
                        pid,
                        Some(read.pkg),
                        read.theme,
                        crate::drawing::DrawingResolveOptions {
                            measurer: Some(read.measurer),
                            layout_tbx: Some(&mut layout_tbx),
                            preprobed_media: read.options.preprobed_media,
                            strict_sandbox_media: read.options.strict_sandbox_media,
                            ..crate::drawing::DrawingResolveOptions::default()
                        },
                    )
                });
                let parsed_ref = reparsed.as_ref().unwrap_or(&hf_anchor.parsed);
                let (placement, obs_opt) = resolve_anchor_placement(parsed_ref, ctx, read.compat);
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

pub(super) fn shift_opt_rect(rect: Option<Rect>, dx: f64, dy: f64) -> Option<Rect> {
    rect.map(|r| Rect::new(r.x0 + dx, r.y0 + dy, r.x1 + dx, r.y1 + dy))
}

pub(super) fn apply_header_top_and_bottom_wraps(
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
