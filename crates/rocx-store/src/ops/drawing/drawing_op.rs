use super::{
    AppliedOpSummary, Arc, BTreeSet, BarcodeInsertArgs, DrawingInsertArgs, DrawingMetadataArgs,
    DrawingTransformArgs, ImpactClass, NodeId, NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode,
    OoxmlPackage, OoxmlPart, PartId, PartIndex, ShapeInsertArgs, ShapePresetKind, ShapeStrokeDash,
    ShapeSummary, ShapeTextInsets, ShapeVerticalAnchor, SmartArtInsertArgs, SmartArtPartIds,
    StoreRejection, TreeDocOp, TxbxChainGraph, WmlBuilder, XmlNamespace,
    apply_compress_drawing_images, apply_crop_drawing, apply_delete_drawing, apply_insert_barcode,
    apply_insert_drawing, apply_insert_shape, apply_insert_smartart, apply_link_text_boxes,
    apply_position_drawing, apply_replace_drawing_resource, apply_resize_drawing,
    apply_set_drawing_behind_doc, apply_set_drawing_effects, apply_set_drawing_metadata,
    apply_set_drawing_opacity, apply_set_drawing_wrap, apply_transform_drawing,
    apply_update_barcode, apply_update_shape_style, apply_update_smartart, build_txbx_content_elem,
    collect_txbx_graph, commit_part_to_package, find_direct_child, find_element_in_part,
    find_element_indexed, find_first_wsp, parse_i64_bytes, parse_u32_attr,
    part_exists_case_insensitive, project_final_paragraph_text, remove_unprefixed_attr,
    replace_element_in_part, require_editable_drawing, rewrite_wsp_in_drawing, unprefixed_attr,
    upsert_unprefixed_attr, wps_elem,
};

pub(super) fn replace_linked_with_standalone_txbx(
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

pub(super) fn renumber_follower_seq(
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

pub(super) fn strip_txbx_id_on_drawing(
    part: OoxmlPart,
    head_id: NodeId,
) -> Result<OoxmlPart, StoreRejection> {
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

pub(super) fn collect_unlink_sibling_ids(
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

pub(super) fn apply_unlink_text_box(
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

pub(super) fn read_dml_fill_hex(container: &OoxmlElement) -> Option<String> {
    if find_direct_child(container, &XmlNamespace::DrawingMl, "noFill").is_some() {
        return None;
    }
    let sf = find_direct_child(container, &XmlNamespace::DrawingMl, "solidFill")?;
    let srgb = find_direct_child(sf, &XmlNamespace::DrawingMl, "srgbClr")?;
    srgb.attr(&XmlNamespace::None, "val")
        .map(str::to_ascii_uppercase)
}

pub(super) fn parse_stroke_dash_token(val: &str) -> ShapeStrokeDash {
    match val {
        "dash" | "lgDash" | "sysDash" => ShapeStrokeDash::Dash,
        "dot" | "sysDot" => ShapeStrokeDash::Dot,
        "dashDot" | "lgDashDot" | "lgDashDotDot" | "sysDashDot" | "sysDashDotDot" => {
            ShapeStrokeDash::DashDot
        }
        _ => ShapeStrokeDash::from_prst_str(val).unwrap_or(ShapeStrokeDash::Solid),
    }
}

pub(super) fn extract_wsp_txbx_body_text(wsp: &OoxmlElement) -> String {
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

pub(super) fn allocate_smartart_part_ids(
    pkg: &OoxmlPackage,
) -> Result<SmartArtPartIds, StoreRejection> {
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

pub(super) fn allocate_unique_diagram_drawing_part_id(
    pkg: &OoxmlPackage,
    preferred_idx: Option<u32>,
) -> Result<PartId, StoreRejection> {
    if let Some(idx) = preferred_idx {
        let cand = format!("word/diagrams/drawing{idx}.xml");
        if !part_exists_case_insensitive(pkg, &cand) {
            return PartId::new(cand).map_err(|e| StoreRejection::InvalidOperation(e.to_string()));
        }
    }
    for idx in 1u32..100_000 {
        let cand = format!("word/diagrams/drawing{idx}.xml");
        if !part_exists_case_insensitive(pkg, &cand) {
            return PartId::new(cand).map_err(|e| StoreRejection::InvalidOperation(e.to_string()));
        }
    }
    Err(StoreRejection::InvalidOperation(
        "exhausted SmartArt diagram drawing part slots".to_owned(),
    ))
}
