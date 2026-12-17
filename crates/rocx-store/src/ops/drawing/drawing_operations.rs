use super::{
    AppliedOpSummary, Arc, DrawingInsertArgs, ImpactClass, InlineInsertOptions, NodeId,
    NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart,
    PartId, PartIndex, PicturePartsArgs, REL_TYPE_AUDIO, REL_TYPE_DIAGRAM_COLORS,
    REL_TYPE_DIAGRAM_DATA, REL_TYPE_DIAGRAM_DRAWING, REL_TYPE_DIAGRAM_LAYOUT,
    REL_TYPE_DIAGRAM_QUICK_STYLE, REL_TYPE_IMAGE, REL_TYPE_MEDIA, REL_TYPE_OLE_OBJECT,
    REL_TYPE_PACKAGE, REL_TYPE_VIDEO, RelsAttrBuilder, StoreRejection, TargetMode, WmlBuilder,
    XmlNamespace, a_elem, add_relationship, allocate_media_part_id, allocate_unique_doc_pr_id,
    ancestor_sdt_lock, build_anchor_container, build_doc_pr, build_graphic_subtree,
    collect_subtree_ids, commit_part_to_package, ensure_ns_bindings_if_absent, ensure_raw_part,
    find_element_indexed, has_revision_ancestor, insert_inline_nodes_at_offset,
    is_part_targeted_by_any_rel, is_rpr, is_run_like, is_valid_xml_text, map_store_err,
    part_references_rel_id, push_unique_part, relative_media_target, rels_part_for, remove_part,
    remove_relationship, replace_element_in_part, require_paragraph_editable,
    subtree_has_revision_markup, unprefixed_attr, upsert_unprefixed_attr, validate_emu_dimensions,
    validate_image_payload, validate_non_empty_xml, validate_position_spec, validate_wrap_spec,
    wp_elem,
};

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

pub(super) fn apply_insert_drawing(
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

pub(super) fn is_gc_owned_drawing_rel_type(rel_type: &str) -> bool {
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

pub(super) fn collect_blip_rel_ids(elem: &OoxmlElement, out: &mut Vec<String>) {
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

pub(super) fn rewrite_blips_with_embed(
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

pub(super) fn apply_replace_drawing_resource(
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

pub(super) fn apply_delete_drawing(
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

pub(super) fn is_sp_pr_elem(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::PictureShapeProperties
        || (elem.namespace == XmlNamespace::Wps && elem.local_name.as_ref() == "spPr")
}

pub(super) fn is_dml_named(elem: &OoxmlElement, local: &str) -> bool {
    elem.namespace == XmlNamespace::DrawingMl && elem.local_name.as_ref() == local
}

pub(super) fn update_picture_xfrm_ext(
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

pub(super) fn apply_resize_drawing(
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
