use super::{
    AppliedOpSummary, Arc, BTreeMap, BTreeSet, CompressedImageTarget, DrawingCrop, ImpactClass,
    InlineInsertOptions, NodeId, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement,
    OoxmlNode, OoxmlPackage, OoxmlPart, OoxmlText, PartId, PartIndex, PrefixTag, REL_TYPE_IMAGE,
    RelsAttrBuilder, ResourceLimits, ST_POSITIVE_COORDINATE_MAX, ShapeInsertArgs, ShapeInsertSpec,
    ShapeStrokeDash, ShapeTextInsets, ShapeVerticalAnchor, StoreRejection, TargetMode,
    ValidatedCompressTarget, WPS_NS, WmlBuilder, XmlNamespace, a_elem, add_relationship,
    allocate_media_part_id, allocate_unique_doc_pr_id, build_anchor_container, build_doc_pr,
    collect_blip_rel_ids, commit_part_to_package, ensure_drawing_ns_bindings,
    ensure_ns_bindings_if_absent, ensure_raw_part, find_element_indexed, gc_removed_drawing_rel,
    insert_inline_nodes_at_offset, is_valid_xml_text, map_store_err, push_unique_part,
    relative_media_target, rels_part_for, replace_element_in_part, require_editable_drawing,
    require_paragraph_editable, resolve_allowlisted_image_mime, rewrite_blips_with_embed,
    unprefixed_attr, update_blip_fill_crop, validate_emu_dimensions, validate_non_empty_xml,
    validate_position_spec, validate_wrap_spec, wp_elem,
};

pub(super) fn collect_media_usage_counts(pkg: &OoxmlPackage) -> BTreeMap<PartId, usize> {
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

pub(super) fn validate_compress_targets<'a>(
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

pub(super) fn compute_in_place_eligible_media(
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

pub(super) fn apply_part_compress_edits(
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

pub(super) fn apply_compress_drawing_images(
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

pub(super) fn wps_elem(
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

pub(super) fn ensure_shape_ns_bindings(
    part: &OoxmlPart,
    drawing: Arc<OoxmlElement>,
) -> Arc<OoxmlElement> {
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

pub(super) fn normalize_rgb_hex(raw: &str) -> Result<String, StoreRejection> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(StoreRejection::InvalidArgs(format!(
            "invalid 6-digit RGB hex color `{raw}`"
        )));
    }
    Ok(hex.to_ascii_uppercase())
}

pub(super) fn validate_insets(insets: ShapeTextInsets) -> Result<(), StoreRejection> {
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

pub(super) fn validate_stroke_width_emu(w: i64) -> Result<(), StoreRejection> {
    if !(0..=ST_POSITIVE_COORDINATE_MAX).contains(&w) {
        return Err(StoreRejection::InvalidArgs(format!(
            "stroke_width_emu ({w}) must be in 0..={ST_POSITIVE_COORDINATE_MAX}"
        )));
    }
    Ok(())
}

pub(super) fn build_shape_fill_node(
    fill_hex: Option<&str>,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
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

pub(super) fn validate_line_end_type(kind: Option<&str>) -> Result<(), StoreRejection> {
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

pub(super) fn build_shape_ln_node(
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

pub(super) fn build_txbx_content_paragraphs(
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

pub(super) fn build_txbx_content_elem(
    text: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let paras = build_txbx_content_paragraphs(text, builder, alloc);
    builder.generic_wml(alloc.alloc(), "txbxContent", Vec::new(), paras)
}

pub(super) fn build_body_pr_attrs(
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

pub(super) fn build_shape_graphic_subtree(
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

pub(super) fn apply_insert_shape(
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
