use super::{
    ACCEPTED_PARAGRAPH_PROPERTIES, ACCEPTED_RUN_PROPERTIES, ADDITIVE_RUN_PROPERTIES,
    AppliedOpSummary, Arc, ImpactClass, InlineInsertOptions, MAX_TWIPS_SIGNED, NodeId,
    NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, OoxmlProperty,
    PartId, PartIndex, RubySpec, SetParagraphPropsInput, StoreRejection, TabStopWrite, WmlBuilder,
    ancestor_sdt_lock, build_ruby_elem, clone_subtree_fresh_ids, collect_subtree_ids,
    commit_part_to_package, delete_range_from_children, elem_utf16_len,
    filter_rpr_typography_children, find_element_indexed, find_ppr, find_rpr,
    insert_inline_nodes_at_offset, is_ppr, is_rpr, is_run_like, is_skipped_inline,
    merged_property_children, paragraph_utf16_len, ppr_has_revision_markup,
    project_final_paragraph_text, replace_element_in_part, require_paragraph_editable,
    sort_property_children, validate_properties, validate_ruby_spec,
};

pub(super) fn find_first_rpr_in_range(
    children: &[OoxmlNode],
    start: usize,
    end: usize,
) -> Option<Arc<OoxmlElement>> {
    let mut cursor = 0usize;
    for child in children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_skipped_inline(ce) {
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;
        cursor = c_end;
        if c_end <= start || c_start >= end {
            continue;
        }
        if is_run_like(ce) {
            return find_rpr(ce).map(|(_, r)| Arc::clone(r));
        }
        if let Some(found) =
            find_first_rpr_in_range(&ce.children, start.saturating_sub(c_start), end - c_start)
        {
            return Some(found);
        }
    }
    None
}

pub(super) fn slice_utf16_plain_text(
    full: &str,
    start: usize,
    end: usize,
) -> Result<String, StoreRejection> {
    if start == end {
        return Ok(String::new());
    }
    let mut cur = 0usize;
    let mut b_start = None;
    let mut b_end = None;
    for (idx, ch) in full.char_indices() {
        if cur == start {
            b_start = Some(idx);
        }
        cur += ch.len_utf16();
        if cur == end {
            b_end = Some(idx + ch.len_utf8());
            break;
        }
    }
    match (b_start, b_end) {
        (Some(s), Some(e)) => Ok(full[s..e].to_owned()),
        _ => Err(StoreRejection::OutOfBounds),
    }
}

pub(super) fn apply_insert_ruby(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    (paragraph_id, start, end, spec): (NodeId, usize, usize, &RubySpec),
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if start > end {
        return Err(StoreRejection::InvalidArgs(
            "InsertRuby requires start <= end".to_owned(),
        ));
    }
    validate_ruby_spec(spec)?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(&part, index, paragraph_id, start, end, true)?;
    let builder = WmlBuilder::for_part(&part);

    let base_text = match &spec.base_text {
        Some(explicit) => explicit.clone(),
        None => {
            if start == end {
                return Err(StoreRejection::InvalidArgs(
                    "InsertRuby at collapsed caret requires base_text".to_owned(),
                ));
            }
            let full = project_final_paragraph_text(para);
            let sliced = slice_utf16_plain_text(&full, start, end)?;
            if sliced.is_empty() || sliced.contains('\u{FFFC}') {
                return Err(StoreRejection::InvalidArgs(
                    "InsertRuby selected range must contain plain text".to_owned(),
                ));
            }
            sliced
        }
    };

    let template_rpr = if start < end {
        find_first_rpr_in_range(&para.children, start, end)
    } else {
        None
    };
    let ruby_elem = build_ruby_elem(
        spec,
        &base_text,
        template_rpr.as_ref(),
        None,
        &builder,
        alloc,
    );
    let ruby_id = ruby_elem.id;
    let wrapper_run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(ruby_elem)],
    );

    let base_children = if start < end {
        delete_range_from_children(&para.children, start, end, &builder, alloc)?
    } else {
        para.children.to_vec()
    };
    let temp_para = para.with_children(base_children);
    let updated_para = insert_inline_nodes_at_offset(
        &temp_para,
        start,
        vec![OoxmlNode::Element(wrapper_run)],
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
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: vec![ruby_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn rebuild_matched_ruby(
    elem: &OoxmlElement,
    spec: &RubySpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let existing_base = elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::RubyBase || c.is_wml("rubyBase"))
        .cloned();
    let template_rpr = existing_base
        .as_ref()
        .and_then(|b| {
            b.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| is_run_like(c))
        })
        .and_then(|r| find_rpr(r).map(|(_, rp)| Arc::clone(rp)));
    if let Some(ref new_base) = spec.base_text {
        let built = build_ruby_elem(spec, new_base, template_rpr.as_ref(), None, builder, alloc);
        return Ok(elem.with_children(built.children.to_vec()));
    }
    let keep_base = existing_base.ok_or(StoreRejection::InvalidOperation(
        "existing w:ruby missing w:rubyBase".to_owned(),
    ))?;
    let built = build_ruby_elem(
        spec,
        "",
        template_rpr.as_ref(),
        Some(keep_base),
        builder,
        alloc,
    );
    Ok(elem.with_children(built.children.to_vec()))
}

pub(super) fn update_ruby_in_nodes(
    nodes: &[OoxmlNode],
    ruby_node_id: NodeId,
    spec: &RubySpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(Vec<OoxmlNode>, bool), StoreRejection> {
    let mut out = Vec::with_capacity(nodes.len());
    let mut found = false;
    for node in nodes {
        let Some(elem) = node.as_element() else {
            out.push(node.clone());
            continue;
        };
        if elem.id == ruby_node_id && (elem.kind == NodeKind::Ruby || elem.is_wml("ruby")) {
            let updated = rebuild_matched_ruby(elem, spec, builder, alloc)?;
            out.push(OoxmlNode::Element(updated));
            found = true;
        } else if !found && !elem.children.is_empty() {
            let (next_ch, child_found) =
                update_ruby_in_nodes(&elem.children, ruby_node_id, spec, builder, alloc)?;
            found = child_found;
            out.push(OoxmlNode::Element(if child_found {
                elem.with_children(next_ch)
            } else {
                Arc::clone(elem)
            }));
        } else {
            out.push(node.clone());
        }
    }
    Ok((out, found))
}

pub(super) fn apply_update_ruby(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    ruby_node_id: NodeId,
    spec: &RubySpec,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_ruby_spec(spec)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para_len = {
        let p =
            find_element_indexed(&part, index, paragraph_id).ok_or(StoreRejection::NodeNotFound)?;
        paragraph_utf16_len(p)
    };
    let para = require_paragraph_editable(&part, index, paragraph_id, 0, para_len, true)?;
    let builder = WmlBuilder::for_part(&part);
    let (next_children, found) =
        update_ruby_in_nodes(&para.children, ruby_node_id, spec, &builder, alloc)?;
    if !found {
        return Err(StoreRejection::NodeNotFound);
    }
    let updated_para = para.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn unwrap_ruby_in_run(
    run: &Arc<OoxmlElement>,
    ruby_idx: usize,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Vec<OoxmlNode> {
    let ruby_elem = run.children[ruby_idx].as_element().expect("ruby");
    let base_nodes: Vec<OoxmlNode> = ruby_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::RubyBase || c.is_wml("rubyBase"))
        .map(|b| b.children.to_vec())
        .unwrap_or_default();
    let left: Vec<OoxmlNode> = run.children[..ruby_idx].to_vec();
    let has_left = left
        .iter()
        .any(|c| c.as_element().is_some_and(|e| !is_rpr(e)));
    let right = &run.children[ruby_idx + 1..];
    let has_right = right
        .iter()
        .any(|c| c.as_element().is_some_and(|e| !is_rpr(e)));
    if !has_left && !has_right {
        return base_nodes;
    }
    let mut unwrapped = Vec::new();
    if has_left {
        unwrapped.push(OoxmlNode::Element(run.with_children(left)));
    }
    unwrapped.extend(base_nodes);
    if has_right {
        let mut r_ch = Vec::new();
        if let Some((_, rp)) = find_rpr(run) {
            if has_left {
                let cloned_rp = clone_subtree_fresh_ids(rp, alloc);
                collect_subtree_ids(&cloned_rp, created);
                r_ch.push(OoxmlNode::Element(cloned_rp));
            } else {
                r_ch.push(OoxmlNode::Element(Arc::clone(rp)));
            }
        }
        r_ch.extend(
            right
                .iter()
                .filter(|c| !c.as_element().is_some_and(|e| is_rpr(e)))
                .cloned(),
        );
        let right_run = if has_left {
            let new_id = alloc.alloc();
            created.push(new_id);
            Arc::new(OoxmlElement {
                id: new_id,
                kind: run.kind,
                prefix_tag: run.prefix_tag,
                namespace: run.namespace.clone(),
                local_name: Arc::clone(&run.local_name),
                meta: run.meta.clone(),
                attributes: run.attributes.clone(),
                children: r_ch.into_boxed_slice(),
            })
        } else {
            run.with_children(r_ch)
        };
        unwrapped.push(OoxmlNode::Element(right_run));
    }
    unwrapped
}

pub(super) fn remove_ruby_from_nodes(
    nodes: &[OoxmlNode],
    ruby_node_id: NodeId,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Result<(Vec<OoxmlNode>, bool), StoreRejection> {
    let mut out = Vec::with_capacity(nodes.len());
    let mut found = false;
    for node in nodes {
        let Some(elem) = node.as_element() else {
            out.push(node.clone());
            continue;
        };
        if !found
            && is_run_like(elem)
            && let Some(ruby_idx) = elem.children.iter().position(|c| {
                c.as_element().is_some_and(|e| {
                    e.id == ruby_node_id && (e.kind == NodeKind::Ruby || e.is_wml("ruby"))
                })
            })
        {
            out.extend(unwrap_ruby_in_run(elem, ruby_idx, alloc, created));
            found = true;
            continue;
        }
        if !found && !elem.children.is_empty() {
            let (next_ch, child_found) =
                remove_ruby_from_nodes(&elem.children, ruby_node_id, alloc, created)?;
            found = child_found;
            out.push(OoxmlNode::Element(if child_found {
                elem.with_children(next_ch)
            } else {
                Arc::clone(elem)
            }));
        } else {
            out.push(node.clone());
        }
    }
    Ok((out, found))
}

pub(super) fn apply_remove_ruby(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    ruby_node_id: NodeId,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para_len = {
        let p =
            find_element_indexed(&part, index, paragraph_id).ok_or(StoreRejection::NodeNotFound)?;
        paragraph_utf16_len(p)
    };
    let para = require_paragraph_editable(&part, index, paragraph_id, 0, para_len, true)?;
    let mut created = Vec::new();
    let (next_children, found) =
        remove_ruby_from_nodes(&para.children, ruby_node_id, alloc, &mut created)?;
    if !found {
        return Err(StoreRejection::NodeNotFound);
    }
    let updated_para = para.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: created,
        deleted_nodes: vec![ruby_node_id],
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn update_paragraph_with_ppr_children(
    para: &Arc<OoxmlElement>,
    next_ppr_children: Vec<OoxmlNode>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let existing_ppr = find_ppr(para).map(|(_, e)| e);
    let mut next_para_children = Vec::with_capacity(para.children.len() + 1);
    if !next_ppr_children.is_empty() {
        let sorted = sort_property_children("pPr", next_ppr_children);
        let new_ppr = match existing_ppr {
            Some(prev) => prev.with_children(sorted),
            None => builder.elem(
                alloc.alloc(),
                NodeKind::ParagraphProperties,
                "pPr",
                Vec::new(),
                sorted,
            ),
        };
        next_para_children.push(OoxmlNode::Element(new_ppr));
    }
    for child in &para.children {
        if child.as_element().is_some_and(|e| is_ppr(e)) {
            continue;
        }
        next_para_children.push(child.clone());
    }
    para.with_children(next_para_children)
}

pub(super) fn require_paragraph_for_ppr<'a>(
    part: &'a OoxmlPart,
    index: &PartIndex,
    paragraph_id: NodeId,
) -> Result<&'a Arc<OoxmlElement>, StoreRejection> {
    let para =
        find_element_indexed(part, index, paragraph_id).ok_or(StoreRejection::NodeNotFound)?;
    if para.kind != NodeKind::Paragraph {
        return Err(StoreRejection::InvalidOperation(
            "target node is not a paragraph".to_owned(),
        ));
    }
    if ppr_has_revision_markup(para) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(part, index, paragraph_id);
    if lock.content_locked {
        return Err(StoreRejection::ContentControlLocked);
    }
    Ok(para)
}

pub(super) fn apply_ppr_boolean_override(
    pkg: &OoxmlPackage,
    next_ppr_children: &mut Vec<OoxmlNode>,
    local_name: &str,
    override_val: Option<bool>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    let Some(suppress) = override_val else {
        return;
    };
    next_ppr_children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml(local_name)));
    if suppress {
        next_ppr_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            local_name,
            Vec::new(),
            Vec::new(),
        )));
        return;
    }
    let p_style_id = next_ppr_children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pStyle"))
        .and_then(|e| e.wml_attr("val"));
    if crate::styles::model::style_inherited_ppr_flag(pkg, p_style_id, local_name) {
        next_ppr_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            local_name,
            vec![builder.attr("val", "0")],
            Vec::new(),
        )));
    }
}

pub(crate) fn apply_suppress_line_numbers_override(
    pkg: &OoxmlPackage,
    next_ppr_children: &mut Vec<OoxmlNode>,
    suppress_line_numbers: Option<bool>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    apply_ppr_boolean_override(
        pkg,
        next_ppr_children,
        "suppressLineNumbers",
        suppress_line_numbers,
        builder,
        alloc,
    );
}

pub(crate) fn apply_suppress_auto_hyphens_override(
    pkg: &OoxmlPackage,
    next_ppr_children: &mut Vec<OoxmlNode>,
    suppress_auto_hyphens: Option<bool>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    apply_ppr_boolean_override(
        pkg,
        next_ppr_children,
        "suppressAutoHyphens",
        suppress_auto_hyphens,
        builder,
        alloc,
    );
}

pub(super) fn apply_set_paragraph_properties(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    input: &SetParagraphPropsInput<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_properties(input.properties, &ACCEPTED_PARAGRAPH_PROPERTIES, &[])?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_for_ppr(&part, index, input.paragraph_id)?;
    let builder = WmlBuilder::for_part(&part);

    let prior = find_ppr(para).map_or(&[][..], |(_, p)| &p.children);
    let mut next_ppr_children = merged_property_children(
        "pPr",
        prior,
        input.properties,
        &ACCEPTED_PARAGRAPH_PROPERTIES,
        &[],
        &builder,
        alloc,
    );
    apply_suppress_line_numbers_override(
        pkg,
        &mut next_ppr_children,
        input.suppress_line_numbers,
        &builder,
        alloc,
    );
    apply_suppress_auto_hyphens_override(
        pkg,
        &mut next_ppr_children,
        input.suppress_auto_hyphens,
        &builder,
        alloc,
    );
    let updated_para = update_paragraph_with_ppr_children(para, next_ppr_children, &builder, alloc);
    let updated_part = replace_element_in_part(&part, index, input.paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![input.paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn apply_set_paragraph_mark_properties(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    properties: &[OoxmlProperty],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_properties(
        properties,
        &ACCEPTED_RUN_PROPERTIES,
        &ADDITIVE_RUN_PROPERTIES,
    )?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_for_ppr(&part, index, paragraph_id)?;
    let builder = WmlBuilder::for_part(&part);

    let ppr_children = find_ppr(para).map_or(&[][..], |(_, p)| &p.children);
    let existing_mark_rpr = ppr_children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| is_rpr(e));
    let prior_rpr = existing_mark_rpr.map_or(&[][..], |r| &r.children);
    let next_rpr_children = merged_property_children(
        "rPr",
        prior_rpr,
        properties,
        &ACCEPTED_RUN_PROPERTIES,
        &ADDITIVE_RUN_PROPERTIES,
        &builder,
        alloc,
    );

    let mut next_ppr_children: Vec<OoxmlNode> = ppr_children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !is_rpr(e)))
        .cloned()
        .collect();
    if !next_rpr_children.is_empty() {
        let new_rpr = match existing_mark_rpr {
            Some(prev) => prev.with_children(next_rpr_children),
            None => builder.elem(
                alloc.alloc(),
                NodeKind::RunProperties,
                "rPr",
                Vec::new(),
                next_rpr_children,
            ),
        };
        next_ppr_children.push(OoxmlNode::Element(new_rpr));
    }

    let updated_para = update_paragraph_with_ppr_children(para, next_ppr_children, &builder, alloc);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn apply_clear_paragraph_mark_typography(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_for_ppr(&part, index, paragraph_id)?;
    let builder = WmlBuilder::for_part(&part);

    let ppr_children = find_ppr(para).map_or(&[][..], |(_, p)| &p.children);
    let Some(existing_mark_rpr) = ppr_children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| is_rpr(e))
    else {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::ParagraphLocal,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    };
    let next_rpr_children =
        filter_rpr_typography_children(&existing_mark_rpr.children, true, true, true, true, 0);
    if next_rpr_children.len() == existing_mark_rpr.children.len() {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::ParagraphLocal,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }

    let mut next_ppr_children: Vec<OoxmlNode> = ppr_children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !is_rpr(e)))
        .cloned()
        .collect();
    if !next_rpr_children.is_empty() {
        let sorted = sort_property_children("rPr", next_rpr_children);
        next_ppr_children.push(OoxmlNode::Element(existing_mark_rpr.with_children(sorted)));
    }
    let updated_para = update_paragraph_with_ppr_children(para, next_ppr_children, &builder, alloc);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn validate_tab_stops(stops: &[TabStopWrite]) -> Result<(), StoreRejection> {
    for stop in stops {
        if !(-MAX_TWIPS_SIGNED..=MAX_TWIPS_SIGNED).contains(&stop.position_twips) {
            return Err(StoreRejection::InvalidArgs(format!(
                "tab stop position {} out of bounds",
                stop.position_twips
            )));
        }
    }
    Ok(())
}
