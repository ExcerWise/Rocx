use super::{
    ADEC_NS, AppliedOpSummary, Arc, CROP_SCALE_MAX, DECORATIVE_EXT_URI, DrawingCrop,
    DrawingMetadataArgs, DrawingPositionSpec, DrawingWrap, ElementMeta, ExtractedDrawingParts,
    HyperlinkUpdateCtx, ImpactClass, NamespaceBinding, NodeId, NodeIdAllocator, NodeKind,
    OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId, PartIndex, PrefixTag,
    REL_TYPE_HYPERLINK, StoreRejection, TargetMode, XmlNamespace, a_elem, add_relationship,
    allocate_unique_doc_pr_id, build_doc_pr, build_position_h, build_position_v,
    build_wrap_element, commit_part_to_package, default_position_spec, map_store_err,
    push_unique_part, rels_part_for, remove_unprefixed_attr, replace_element_in_part,
    require_editable_drawing, unprefixed_attr, upsert_unprefixed_attr, validate_position_spec,
    validate_wrap_spec, wp_elem,
};

pub(super) fn validate_crop(crop: DrawingCrop) -> Result<(), StoreRejection> {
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

pub(super) fn update_blip_fill_crop(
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

pub(super) fn apply_crop_drawing(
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

pub(super) fn extract_drawing_parts(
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

pub(super) fn rebuild_anchor_preserving(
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

pub(super) fn apply_position_drawing(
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

pub(super) fn apply_set_drawing_wrap(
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

pub(super) fn ext_has_decorative_true(ext_elem: &OoxmlElement) -> bool {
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

pub(super) fn build_decorative_ext(alloc: &mut NodeIdAllocator) -> OoxmlNode {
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

pub(super) fn is_decorative_ext(node: &OoxmlNode) -> bool {
    node.as_element().is_some_and(|e| {
        e.namespace == XmlNamespace::DrawingMl
            && e.local_name.as_ref() == "ext"
            && e.attr(&XmlNamespace::None, "uri") == Some(DECORATIVE_EXT_URI)
    })
}

pub(super) fn update_ext_lst_decorative(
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

pub(super) fn apply_pr_metadata_attrs(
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

pub(super) fn update_cnv_pr_metadata(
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

pub(super) fn update_doc_pr_hyperlink(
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
