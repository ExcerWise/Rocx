use super::{
    Arc, BTreeMap, CONTENT_TYPE_FOOTER, CONTENT_TYPE_HEADER, MailMergeError, NodeIdAllocator,
    NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId,
    REL_TYPE_FOOTER, REL_TYPE_HEADER, TargetMode, WmlBuilder, add_relationship, ensure_part,
    parse_i64_bytes, rels_attr_id, wml_attr_val,
};

pub(super) fn max_bookmark_id_in_part(part: &OoxmlPart) -> i64 {
    let mut max_id = 0i64;
    let mut stack = vec![part.root.as_ref()];
    while let Some(el) = stack.pop() {
        if (el.is_wml("bookmarkStart") || el.is_wml("bookmarkEnd"))
            && let Some(raw) = wml_attr_val(el, "id")
            && let Some(parsed) = parse_i64_bytes(raw.as_bytes())
        {
            max_id = max_id.max(parsed);
        }
        for c in &el.children {
            if let Some(ce) = c.as_element() {
                stack.push(ce.as_ref());
            }
        }
    }
    max_id
}

pub(super) fn split_body_blocks_and_sect_pr(
    part: &OoxmlPart,
) -> (Vec<OoxmlNode>, Option<Arc<OoxmlElement>>) {
    let Some(body) = part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("body") || e.local_name.as_ref() == "body")
    else {
        return (Vec::new(), None);
    };
    let mut blocks = Vec::with_capacity(body.children.len());
    let mut sect_pr = None;
    for child in &body.children {
        if let Some(ce) = child.as_element()
            && (ce.is_wml("sectPr") || ce.local_name.as_ref() == "sectPr")
        {
            sect_pr = Some(Arc::clone(ce));
        } else {
            blocks.push(child.clone());
        }
    }
    (blocks, sect_pr)
}

pub(super) fn replace_body_children(
    part: &OoxmlPart,
    new_body_children: Vec<OoxmlNode>,
    alloc: &mut NodeIdAllocator,
) -> OoxmlPart {
    let next_root_children: Vec<OoxmlNode> = part
        .root
        .children
        .iter()
        .map(|node| {
            if let Some(el) = node.as_element()
                && (el.is_wml("body") || el.local_name.as_ref() == "body")
            {
                OoxmlNode::Element(el.with_children(new_body_children.clone()))
            } else {
                node.clone()
            }
        })
        .collect();
    let _ = alloc;
    OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: part.root.with_children(next_root_children),
    }
}

pub(super) fn build_section_break_paragraph(
    main_part: &OoxmlPart,
    sect_pr: Option<&OoxmlElement>,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let builder = WmlBuilder::for_part(main_part);
    let sect_node = match sect_pr {
        Some(existing) => OoxmlNode::Element(ensure_next_page_sect_type(existing, &builder, alloc)),
        None => {
            let type_el = OoxmlNode::Element(builder.elem(
                alloc.alloc(),
                NodeKind::Generic,
                "type",
                vec![builder.attr("val", "nextPage")],
                Vec::new(),
            ));
            OoxmlNode::Element(builder.elem(
                alloc.alloc(),
                NodeKind::Generic,
                "sectPr",
                Vec::new(),
                vec![type_el],
            ))
        }
    };
    let ppr = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        vec![sect_node],
    ));
    OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        vec![ppr],
    ))
}

pub(super) fn ensure_next_page_sect_type(
    sect_pr: &OoxmlElement,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut children: Vec<OoxmlNode> = sect_pr
        .children
        .iter()
        .filter(|n| {
            n.as_element()
                .is_none_or(|e| !e.is_wml("type") && e.local_name.as_ref() != "type")
        })
        .cloned()
        .collect();
    let type_node = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Generic,
        "type",
        vec![builder.attr("val", "nextPage")],
        Vec::new(),
    ));
    let insert_idx = children
        .iter()
        .position(|n| {
            n.as_element().is_some_and(|e| {
                !e.is_wml("headerReference")
                    && !e.is_wml("footerReference")
                    && !e.is_wml("footnotePr")
                    && !e.is_wml("endnotePr")
            })
        })
        .unwrap_or(children.len());
    children.insert(insert_idx, type_node);
    sect_pr.with_children(children)
}

pub(super) fn clone_section_hf_parts_if_needed(
    out_pkg: &mut OoxmlPackage,
    src_pkg: &OoxmlPackage,
    sect_pr: &OoxmlElement,
    merge_seq: u32,
) -> Result<Arc<OoxmlElement>, MailMergeError> {
    let main_id = out_pkg.main_part_id().clone();
    let mut rid_remap: BTreeMap<String, String> = BTreeMap::new();
    for child in sect_pr.children.iter().filter_map(OoxmlNode::as_element) {
        let is_hdr =
            child.is_wml("headerReference") || child.local_name.as_ref() == "headerReference";
        let is_ftr =
            child.is_wml("footerReference") || child.local_name.as_ref() == "footerReference";
        if !is_hdr && !is_ftr {
            continue;
        }
        let Some(old_rid) = rels_attr_id(child) else {
            continue;
        };
        if rid_remap.contains_key(old_rid) {
            continue;
        }
        let Some(rel) = src_pkg.relationships().find_by_id(Some(&main_id), old_rid) else {
            continue;
        };
        let Some(src_part_id) = &rel.resolved_target else {
            continue;
        };
        let Some(src_part) = src_pkg.part(src_part_id) else {
            continue;
        };
        let Some(out_existing) = out_pkg.part(src_part_id) else {
            continue;
        };
        if src_part.root == out_existing.root {
            continue;
        }
        let prefix = if is_hdr { "header" } else { "footer" };
        let new_part_name = format!("word/{prefix}_mm_{merge_seq}_{old_rid}.xml");
        let new_part_id = PartId::new(&new_part_name)
            .map_err(|err| MailMergeError::InvalidData(err.to_string()))?;
        let content_type = if is_hdr {
            CONTENT_TYPE_HEADER
        } else {
            CONTENT_TYPE_FOOTER
        };
        let rel_type = if is_hdr {
            REL_TYPE_HEADER
        } else {
            REL_TYPE_FOOTER
        };
        let cloned_part = OoxmlPart {
            part_id: new_part_id.clone(),
            content_type: content_type.to_owned(),
            root: Arc::clone(&src_part.root),
        };
        ensure_part(out_pkg, cloned_part)?;
        let raw_target = format!("{prefix}_mm_{merge_seq}_{old_rid}.xml");
        let new_rid = add_relationship(
            out_pkg,
            Some(&main_id),
            rel_type,
            &raw_target,
            TargetMode::Internal,
        )?;
        rid_remap.insert(old_rid.to_owned(), new_rid);
    }
    if rid_remap.is_empty() {
        return Ok(Arc::new(sect_pr.clone()));
    }
    let next_children: Vec<OoxmlNode> = sect_pr
        .children
        .iter()
        .map(|n| {
            let Some(ce) = n.as_element() else {
                return n.clone();
            };
            if let Some(old_rid) = rels_attr_id(ce)
                && let Some(new_rid) = rid_remap.get(old_rid)
            {
                let attrs: Vec<OoxmlAttribute> = ce
                    .attributes
                    .iter()
                    .map(|a| {
                        if a.local_name.as_ref() == "id" {
                            OoxmlAttribute::new(
                                a.namespace.clone(),
                                "id",
                                a.prefix.clone(),
                                new_rid.as_str(),
                            )
                        } else {
                            a.clone()
                        }
                    })
                    .collect();
                return OoxmlNode::Element(Arc::new(OoxmlElement {
                    id: ce.id,
                    kind: ce.kind,
                    prefix_tag: ce.prefix_tag,
                    namespace: ce.namespace.clone(),
                    local_name: Arc::clone(&ce.local_name),
                    meta: ce.meta.clone(),
                    attributes: attrs.into_boxed_slice(),
                    children: ce.children.clone(),
                }));
            }
            n.clone()
        })
        .collect();
    Ok(sect_pr.with_children(next_children))
}
