use super::{
    AppliedOpSummary, Arc, BTreeSet, ImpactClass, MAX_LINKED_TEXTBOX_CHAIN, NodeId,
    NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId, PartIndex,
    ShapePresetKind, ShapeStrokeDash, ShapeStylePatch, ShapeTextInsets, ShapeUpdateSpec,
    ShapeVerticalAnchor, StoreRejection, TxbxChainGraph, ValidatedShapeColors, WmlBuilder,
    XmlNamespace, a_elem, build_shape_fill_node, build_txbx_content_paragraphs,
    clone_subtree_fresh_ids, commit_part_to_package, ensure_shape_ns_bindings, is_dml_named,
    is_ppr, is_valid_xml_text, normalize_rgb_hex, parse_i64_bytes, remove_unprefixed_attr,
    replace_element_in_part, require_editable_drawing, unprefixed_attr, upsert_unprefixed_attr,
    validate_insets, validate_stroke_width_emu, wps_elem,
};

pub(super) fn find_first_wsp(elem: &OoxmlElement) -> Option<&OoxmlElement> {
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

pub(super) fn find_direct_child<'a>(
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

pub(super) fn rewrite_wsp_in_drawing(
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

pub(super) fn update_sp_pr_style(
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

pub(super) fn update_sp_pr_preset(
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

pub(super) fn update_sp_pr_fill(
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

pub(super) fn update_sp_pr_ln(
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

pub(super) fn update_wsp_body_pr(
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

pub(super) fn replace_wsp_txbx_text(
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

pub(super) fn set_cnv_sp_pr_txbox(
    children: &mut Vec<OoxmlNode>,
    is_txbx: bool,
    alloc: &mut NodeIdAllocator,
) {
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

pub(super) fn validate_shape_update(
    update: &ShapeUpdateSpec,
) -> Result<ValidatedShapeColors, StoreRejection> {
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

pub(super) fn apply_update_shape_style(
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

pub(super) fn parse_u32_attr(elem: &OoxmlElement, name: &str) -> Option<u32> {
    let raw = elem.attr(&XmlNamespace::None, name)?.trim();
    parse_i64_bytes(raw.as_bytes()).and_then(|v| u32::try_from(v).ok())
}

pub(super) fn collect_txbx_graph(part: &OoxmlPart) -> TxbxChainGraph {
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

pub(super) fn allocate_unique_txbx_id(used: &BTreeSet<u32>) -> u32 {
    let mut cand = 1u32;
    while used.contains(&cand) {
        cand = cand.saturating_add(1);
    }
    cand
}

pub(super) fn is_empty_placeholder_paragraph(node: &OoxmlNode) -> bool {
    let Some(p) = node.as_element().filter(|e| e.is_wml("p")) else {
        return false;
    };
    !p.children.iter().any(|c| match c {
        OoxmlNode::Text(t) => !t.value.is_empty(),
        OoxmlNode::Element(ce) => !is_ppr(ce),
    })
}

pub(super) fn extract_txbx_paragraphs(wsp: &OoxmlElement) -> Vec<OoxmlNode> {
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

pub(super) fn merge_txbx_paragraphs_onto_head(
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

pub(super) fn replace_txbx_with_linked(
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

pub(super) fn apply_link_text_boxes(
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
