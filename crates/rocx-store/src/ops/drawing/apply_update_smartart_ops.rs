use super::{
    AppliedOpSummary, Arc, BarcodeInsertArgs, BarcodeSpec, DGM_NS, DrawingAnchorSpec, ElementMeta,
    ImpactClass, InlineInsertOptions, NodeId, NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode,
    OoxmlPackage, OoxmlPart, PartId, PartIndex, PicturePartsArgs, PrefixTag,
    REL_TYPE_DIAGRAM_COLORS, REL_TYPE_DIAGRAM_DATA, REL_TYPE_DIAGRAM_DRAWING,
    REL_TYPE_DIAGRAM_LAYOUT, REL_TYPE_DIAGRAM_QUICK_STYLE, REL_TYPE_IMAGE, RelsAttrBuilder,
    SmartArtInsertArgs, SmartArtPartIds, SmartArtSpec, StoreRejection, TargetMode, WmlBuilder,
    XmlNamespace, a_elem, add_relationship, allocate_media_part_id, allocate_smartart_part_ids,
    allocate_unique_diagram_drawing_part_id, allocate_unique_doc_pr_id, build_anchor_container,
    build_barcode_ext_node, build_diagram_colors_part, build_diagram_data_part_with_drawing,
    build_diagram_drawing_part, build_diagram_layout_part, build_diagram_quick_style_part,
    build_doc_pr, build_graphic_subtree, collect_blip_rel_ids, commit_part_to_package,
    data_model_ext_rel_id, ensure_drawing_ns_bindings, ensure_ns_bindings_if_absent, ensure_part,
    ensure_raw_part, find_dgm_rel_ids, gc_removed_drawing_rel, insert_inline_nodes_at_offset,
    is_barcode_ext, map_store_err, push_unique_part, read_barcode_spec, relative_media_target,
    rels_part_for, render_barcode_svg, replace_element_in_part, require_editable_drawing,
    require_paragraph_editable, rewrite_blips_with_embed, unprefixed_attr, update_picture_xfrm_ext,
    upsert_unprefixed_attr, validate_image_payload, validate_position_spec, validate_smartart_spec,
    validate_wrap_spec, wp_elem,
};

pub(super) fn ensure_smartart_ns_bindings(
    part: &OoxmlPart,
    drawing: Arc<OoxmlElement>,
) -> Arc<OoxmlElement> {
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

pub(super) fn write_and_link_smartart_parts(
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

pub(super) fn build_smartart_drawing_element(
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

pub(super) fn apply_insert_smartart(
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

pub(super) fn rewrite_drawing_extent(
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

pub(super) fn resolve_diagram_target_part(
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

pub(super) fn apply_update_smartart(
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

pub(super) fn update_blip_ext_lst_barcode(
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

pub(super) fn rewrite_blip_barcode_metadata(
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

pub(super) fn build_barcode_drawing_element(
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

pub(super) fn apply_insert_barcode(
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

pub(super) fn apply_update_barcode(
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
