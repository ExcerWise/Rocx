use super::{
    AppliedOpSummary, Arc, ImpactClass, InlineAtomInsert, NodeId, NodeIdAllocator, NodeKind,
    OoxmlElement, OoxmlNode, OoxmlPackage, PartId, PartIndex, SplitPair, StoreRejection,
    WmlBuilder, XmlNamespace, clone_ppr_without_sect_pr, clone_subtree_fresh_ids,
    commit_part_to_package, concat_text_children, elem_utf16_len, find_element_indexed, find_ppr,
    find_rpr, insert_atom_into_children, is_ppr, is_rpr, is_run_like, is_skipped_inline,
    is_transparent_inline_wrapper, is_unit_atom, paragraph_utf16_len, ppr_has_revision_markup,
    replace_element_in_part, require_paragraph_editable, require_paragraph_editable_in_pkg,
    sdt_content_index, sync_bound_sdts_for_paragraph, utf16_offset_to_byte_offset,
    validate_inline_plain_text, validate_non_empty_xml,
};

pub(super) fn delete_range_from_run(
    run: &Arc<OoxmlElement>,
    del_start: usize,
    del_end: usize,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Option<Arc<OoxmlElement>>, StoreRejection> {
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(run.children.len());
    let mut kept_non_rpr = false;

    for child in &run.children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        if is_rpr(ce) {
            out.push(child.clone());
            continue;
        }
        if is_skipped_inline(ce) {
            out.push(child.clone());
            kept_non_rpr = true;
            continue;
        }
        if ce.kind == NodeKind::Text {
            let text = concat_text_children(ce);
            let len = text.encode_utf16().count();
            let c_start = cursor;
            let c_end = cursor + len;
            cursor = c_end;
            if del_end <= c_start || del_start >= c_end {
                out.push(child.clone());
                kept_non_rpr = true;
                continue;
            }
            let clip_s = del_start.saturating_sub(c_start);
            let clip_e = (del_end - c_start).min(len);
            let b_s = utf16_offset_to_byte_offset(&text, clip_s)?;
            let b_e = utf16_offset_to_byte_offset(&text, clip_e)?;
            let mut remaining = String::with_capacity(text.len() - (b_e - b_s));
            remaining.push_str(&text[..b_s]);
            remaining.push_str(&text[b_e..]);
            if !remaining.is_empty() {
                out.push(OoxmlNode::Element(builder.text_elem(alloc, &remaining)));
                kept_non_rpr = true;
            }
        } else {
            let len = elem_utf16_len(ce);
            let c_start = cursor;
            let c_end = cursor + len;
            cursor = c_end;
            if del_start <= c_start && c_end <= del_end && len > 0 {
                continue;
            }
            out.push(child.clone());
            kept_non_rpr = true;
        }
    }

    if kept_non_rpr {
        Ok(Some(run.with_children(out)))
    } else {
        Ok(None)
    }
}

pub(crate) fn delete_range_from_children(
    children: &[OoxmlNode],
    del_start: usize,
    del_end: usize,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, StoreRejection> {
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(children.len());

    for child in children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        if is_skipped_inline(ce) {
            out.push(child.clone());
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;
        cursor = c_end;

        if del_end <= c_start || del_start >= c_end {
            out.push(child.clone());
            continue;
        }

        if is_run_like(ce) {
            let local_s = del_start.saturating_sub(c_start);
            let local_e = (del_end - c_start).min(len);
            if let Some(updated) = delete_range_from_run(ce, local_s, local_e, builder, alloc)? {
                out.push(OoxmlNode::Element(updated));
            }
        } else if ce.kind == NodeKind::Hyperlink
            || ce.kind == NodeKind::FldSimple
            || is_transparent_inline_wrapper(ce)
        {
            let local_s = del_start.saturating_sub(c_start);
            let local_e = (del_end - c_start).min(len);
            let nested =
                delete_range_from_children(&ce.children, local_s, local_e, builder, alloc)?;
            if nested.iter().any(|n| {
                n.as_element()
                    .is_some_and(|e| elem_utf16_len(e) > 0 || is_skipped_inline(e))
            }) {
                out.push(OoxmlNode::Element(ce.with_children(nested)));
            }
        } else if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
            && let Some(content_idx) = sdt_content_index(ce)
            && let Some(content) = ce.children[content_idx].as_element()
        {
            let local_s = del_start.saturating_sub(c_start);
            let local_e = (del_end - c_start).min(len);
            let nested =
                delete_range_from_children(&content.children, local_s, local_e, builder, alloc)?;
            let mut next_sdt_children = ce.children.to_vec();
            next_sdt_children[content_idx] = OoxmlNode::Element(content.with_children(nested));
            out.push(OoxmlNode::Element(ce.with_children(next_sdt_children)));
        } else if is_unit_atom(ce) && del_start <= c_start && c_end <= del_end {
            continue;
        } else {
            out.push(child.clone());
        }
    }

    Ok(out)
}

/// Splits any `<w:r>` straddling `split_offset` so `split_offset` lands on a run boundary.
pub(crate) fn split_paragraph_runs_at(
    paragraph: &Arc<OoxmlElement>,
    split_offset: usize,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    split_paragraph_runs_at_mode(paragraph, split_offset, false, builder, alloc)
}

/// Like [`split_paragraph_runs_at`], also descending into `<w:ins>` and `<w:moveTo>` wrappers.
pub(crate) fn split_paragraph_runs_at_tracked(
    paragraph: &Arc<OoxmlElement>,
    split_offset: usize,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    split_paragraph_runs_at_mode(paragraph, split_offset, true, builder, alloc)
}

pub(super) fn split_paragraph_runs_at_mode(
    paragraph: &Arc<OoxmlElement>,
    split_offset: usize,
    descend_revisions: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    if split_offset == 0 || split_offset >= paragraph_utf16_len(paragraph) {
        return Ok(Arc::clone(paragraph));
    }
    let next_children = split_children_at_mode(
        &paragraph.children,
        split_offset,
        descend_revisions,
        builder,
        alloc,
    )?;
    Ok(paragraph.with_children(next_children))
}

pub(super) fn is_tracked_split_wrapper(elem: &OoxmlElement, descend_revisions: bool) -> bool {
    descend_revisions
        && (matches!(
            elem.kind,
            NodeKind::RevisionInsert | NodeKind::RevisionMoveTo
        ) || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(elem.local_name.as_ref(), "ins" | "moveTo")))
}

pub(super) fn split_children_at_mode(
    children: &[OoxmlNode],
    split_offset: usize,
    descend_revisions: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, StoreRejection> {
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(children.len() + 1);

    for child in children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        if is_skipped_inline(ce) {
            out.push(child.clone());
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;
        cursor = c_end;

        if split_offset <= c_start || split_offset >= c_end {
            out.push(child.clone());
            continue;
        }

        let local_split = split_offset - c_start;
        if is_run_like(ce) {
            let (left_run, right_run) = split_run_node(ce, local_split, builder, alloc)?;
            if let Some(lr) = left_run {
                out.push(OoxmlNode::Element(lr));
            }
            if let Some(rr) = right_run {
                out.push(OoxmlNode::Element(rr));
            }
        } else if ce.kind == NodeKind::Hyperlink
            || ce.kind == NodeKind::FldSimple
            || is_transparent_inline_wrapper(ce)
            || is_tracked_split_wrapper(ce, descend_revisions)
        {
            let split_nested = split_children_at_mode(
                &ce.children,
                local_split,
                descend_revisions,
                builder,
                alloc,
            )?;
            out.push(OoxmlNode::Element(ce.with_children(split_nested)));
        } else if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
            && let Some(content_idx) = sdt_content_index(ce)
            && let Some(content) = ce.children[content_idx].as_element()
        {
            let split_nested = split_children_at_mode(
                &content.children,
                local_split,
                descend_revisions,
                builder,
                alloc,
            )?;
            let mut next_sdt_children = ce.children.to_vec();
            next_sdt_children[content_idx] =
                OoxmlNode::Element(content.with_children(split_nested));
            out.push(OoxmlNode::Element(ce.with_children(next_sdt_children)));
        } else {
            out.push(child.clone());
        }
    }
    Ok(out)
}

pub(crate) fn split_run_node(
    run: &Arc<OoxmlElement>,
    local_split: usize,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<SplitPair, StoreRejection> {
    let rpr = find_rpr(run).map(|(_, elem)| elem);
    let mut left_content = Vec::new();
    let mut right_content = Vec::new();
    let mut cursor = 0usize;

    for child in &run.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_rpr(ce) {
            continue;
        }
        if is_skipped_inline(ce) {
            if cursor <= local_split {
                left_content.push(child.clone());
            } else {
                right_content.push(child.clone());
            }
            continue;
        }
        if ce.kind == NodeKind::Text {
            let full = concat_text_children(ce);
            let len = full.encode_utf16().count();
            let c_start = cursor;
            let c_end = cursor + len;
            cursor = c_end;
            if c_end <= local_split {
                left_content.push(child.clone());
            } else if c_start >= local_split {
                right_content.push(child.clone());
            } else {
                let byte_pos = utf16_offset_to_byte_offset(&full, local_split - c_start)?;
                let left_txt = &full[..byte_pos];
                let right_txt = &full[byte_pos..];
                if !left_txt.is_empty() {
                    left_content.push(OoxmlNode::Element(builder.text_elem(alloc, left_txt)));
                }
                if !right_txt.is_empty() {
                    right_content.push(OoxmlNode::Element(builder.text_elem(alloc, right_txt)));
                }
            }
        } else {
            let len = elem_utf16_len(ce);
            if cursor + len <= local_split {
                left_content.push(child.clone());
            } else {
                right_content.push(child.clone());
            }
            cursor += len;
        }
    }

    let left_run = if left_content.is_empty() {
        None
    } else {
        let mut children = Vec::with_capacity(left_content.len() + 1);
        if let Some(prop) = rpr {
            children.push(OoxmlNode::Element(Arc::clone(prop)));
        }
        children.extend(left_content);
        Some(run.with_children(children))
    };

    let right_run = if right_content.is_empty() {
        None
    } else {
        let mut children = Vec::with_capacity(right_content.len() + 1);
        if let Some(prop) = rpr {
            children.push(OoxmlNode::Element(clone_subtree_fresh_ids(prop, alloc)));
        }
        children.extend(right_content);
        Some(Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: run.kind,
            prefix_tag: run.prefix_tag,
            namespace: run.namespace.clone(),
            local_name: Arc::clone(&run.local_name),
            meta: run.meta.clone(),
            attributes: run.attributes.clone(),
            children: children.into_boxed_slice(),
        }))
    };

    Ok((left_run, right_run))
}

pub(super) fn apply_insert_atom(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    offset: usize,
    atom: &InlineAtomInsert<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if let InlineAtomInsert::Text(s) = atom {
        validate_inline_plain_text("text", s)?;
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable_in_pkg(pkg, &part, index, paragraph_id, offset, offset)?;
    let builder = WmlBuilder::for_part(&part);
    let next_children = insert_atom_into_children(&para.children, offset, atom, &builder, alloc)?;
    let updated_para = para.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone()];
    sync_bound_sdts_for_paragraph(pkg, index, target_part, paragraph_id, &mut touched_parts)?;

    let impact = match atom {
        InlineAtomInsert::PageBreak => ImpactClass::FlowStructural,
        _ => ImpactClass::TextLocal,
    };
    Ok(AppliedOpSummary {
        impact,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn apply_delete_text(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    start: usize,
    end: usize,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if start >= end {
        return Err(StoreRejection::InvalidArgs(
            "DeleteText requires start < end".to_owned(),
        ));
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable_in_pkg(pkg, &part, index, paragraph_id, start, end)?;
    let builder = WmlBuilder::for_part(&part);
    let next_children = delete_range_from_children(&para.children, start, end, &builder, alloc)?;
    let updated_para = para.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone()];
    sync_bound_sdts_for_paragraph(pkg, index, target_part, paragraph_id, &mut touched_parts)?;

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn build_tail_ppr(
    head_ppr: Option<&Arc<OoxmlElement>>,
    tail_style_id: Option<&str>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let mut base_children: Vec<OoxmlNode> = head_ppr
        .and_then(|p| clone_ppr_without_sect_pr(p, alloc))
        .map_or_else(Vec::new, |p| p.children.to_vec());

    // Preserve head paragraph's trailing w:sectPr on the tail (matches Word section split).
    if let Some(sect_pr) = head_ppr.and_then(|p| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("sectPr"))
    }) {
        base_children.push(OoxmlNode::Element(Arc::clone(sect_pr)));
    }

    if let Some(style_id) = tail_style_id {
        base_children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("pStyle")));
        let pstyle = builder.generic_wml(
            alloc.alloc(),
            "pStyle",
            vec![builder.attr("val", style_id)],
            Vec::new(),
        );
        base_children.insert(0, OoxmlNode::Element(pstyle));
    }

    if base_children.is_empty() {
        return None;
    }

    Some(builder.elem(
        alloc.alloc(),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        base_children,
    ))
}

pub(crate) fn split_inline_sdt_mode(
    sdt: &Arc<OoxmlElement>,
    local_split: usize,
    descend_revisions: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<SplitPair, StoreRejection> {
    let Some(content_idx) = sdt_content_index(sdt) else {
        return Ok((Some(Arc::clone(sdt)), None));
    };
    let Some(content) = sdt.children[content_idx].as_element() else {
        return Ok((Some(Arc::clone(sdt)), None));
    };
    let (left_c, right_c) =
        split_container_at_mode(content, local_split, descend_revisions, builder, alloc)?;
    let left = left_c.map(|lc| {
        let mut children = sdt.children.to_vec();
        children[content_idx] = OoxmlNode::Element(lc);
        sdt.with_children(children)
    });
    let right = right_c.map(|rc| {
        let mut children = Vec::with_capacity(sdt.children.len());
        for (idx, child) in sdt.children.iter().enumerate() {
            if idx == content_idx {
                children.push(OoxmlNode::Element(rc.clone()));
            } else if let Some(ce) = child.as_element() {
                children.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)));
            }
        }
        Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: sdt.kind,
            prefix_tag: sdt.prefix_tag,
            namespace: sdt.namespace.clone(),
            local_name: Arc::clone(&sdt.local_name),
            meta: sdt.meta.clone(),
            attributes: sdt.attributes.clone(),
            children: children.into_boxed_slice(),
        })
    });
    Ok((left, right))
}

pub(crate) fn split_container_at_mode(
    container: &Arc<OoxmlElement>,
    local_split: usize,
    descend_revisions: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<SplitPair, StoreRejection> {
    let pre = split_children_at_mode(
        &container.children,
        local_split,
        descend_revisions,
        builder,
        alloc,
    )?;
    let mut left_children = Vec::new();
    let mut right_children = Vec::new();
    let mut cursor = 0usize;
    for node in pre {
        let Some(ce) = node.as_element() else {
            continue;
        };
        let len = elem_utf16_len(ce);
        if cursor + len <= local_split {
            left_children.push(node);
        } else if cursor >= local_split {
            right_children.push(node);
        } else if ce.kind == NodeKind::Hyperlink
            || ce.kind == NodeKind::FldSimple
            || is_transparent_inline_wrapper(ce)
            || is_tracked_split_wrapper(ce, descend_revisions)
        {
            let (l, r) = split_container_at_mode(
                ce,
                local_split - cursor,
                descend_revisions,
                builder,
                alloc,
            )?;
            if let Some(le) = l {
                left_children.push(OoxmlNode::Element(le));
            }
            if let Some(re) = r {
                right_children.push(OoxmlNode::Element(re));
            }
        } else if ce.kind == NodeKind::ContentControl || ce.is_wml("sdt") {
            let (l, r) =
                split_inline_sdt_mode(ce, local_split - cursor, descend_revisions, builder, alloc)?;
            if let Some(le) = l {
                left_children.push(OoxmlNode::Element(le));
            }
            if let Some(re) = r {
                right_children.push(OoxmlNode::Element(re));
            }
        } else {
            left_children.push(node);
        }
        cursor += len;
    }
    let left = (!left_children.is_empty()).then(|| container.with_children(left_children));
    let right = (!right_children.is_empty()).then(|| {
        Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: container.kind,
            prefix_tag: container.prefix_tag,
            namespace: container.namespace.clone(),
            local_name: Arc::clone(&container.local_name),
            meta: container.meta.clone(),
            attributes: container.attributes.clone(),
            children: right_children.into_boxed_slice(),
        })
    });
    Ok((left, right))
}

pub(super) fn apply_split_paragraph(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    offset: usize,
    tail_style_id: Option<&str>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if let Some(style_id) = tail_style_id {
        validate_non_empty_xml("tail_style_id", style_id)?;
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(&part, index, paragraph_id, offset, offset, true)?;
    if ppr_has_revision_markup(para) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let parent_id = index
        .parent_of(paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let loc = index
        .location(paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let parent =
        find_element_indexed(&part, index, parent_id).ok_or(StoreRejection::NodeNotFound)?;

    let builder = WmlBuilder::for_part(&part);
    let head_ppr_orig = find_ppr(para).map(|(_, p)| Arc::clone(p));
    let tail_ppr = build_tail_ppr(head_ppr_orig.as_ref(), tail_style_id, &builder, alloc);

    let mut head_children: Vec<OoxmlNode> = Vec::new();
    if let Some(ppr) = head_ppr_orig
        .as_ref()
        .and_then(|p| clone_ppr_without_sect_pr(p, alloc))
    {
        head_children.push(OoxmlNode::Element(ppr));
    }
    let mut tail_children: Vec<OoxmlNode> = Vec::new();
    if let Some(ppr) = tail_ppr {
        tail_children.push(OoxmlNode::Element(ppr));
    }

    let mut cursor = 0usize;
    for child in &para.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_ppr(ce) {
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;
        cursor = c_end;

        if len == 0 {
            if c_start <= offset {
                head_children.push(child.clone());
            } else {
                tail_children.push(child.clone());
            }
            continue;
        }
        if c_end <= offset {
            head_children.push(child.clone());
        } else if c_start >= offset {
            tail_children.push(child.clone());
        } else if is_run_like(ce) {
            let (left, right) = split_run_node(ce, offset - c_start, &builder, alloc)?;
            if let Some(l) = left {
                head_children.push(OoxmlNode::Element(l));
            }
            if let Some(r) = right {
                tail_children.push(OoxmlNode::Element(r));
            }
        } else if ce.kind == NodeKind::Hyperlink
            || ce.kind == NodeKind::FldSimple
            || is_transparent_inline_wrapper(ce)
        {
            let (left, right) =
                split_container_at_mode(ce, offset - c_start, false, &builder, alloc)?;
            if let Some(l) = left {
                head_children.push(OoxmlNode::Element(l));
            }
            if let Some(r) = right {
                tail_children.push(OoxmlNode::Element(r));
            }
        } else if ce.kind == NodeKind::ContentControl || ce.is_wml("sdt") {
            let (left, right) =
                split_inline_sdt_mode(ce, offset - c_start, false, &builder, alloc)?;
            if let Some(l) = left {
                head_children.push(OoxmlNode::Element(l));
            }
            if let Some(r) = right {
                tail_children.push(OoxmlNode::Element(r));
            }
        } else {
            head_children.push(child.clone());
        }
    }

    let tail_id = alloc.alloc();
    let head_para = para.with_children(head_children);
    let tail_para = builder.elem(tail_id, NodeKind::Paragraph, "p", Vec::new(), tail_children);

    let mut next_parent_children = parent.children.to_vec();
    next_parent_children[loc.child_index] = OoxmlNode::Element(head_para);
    next_parent_children.insert(loc.child_index + 1, OoxmlNode::Element(tail_para));
    let updated_parent = parent.with_children(next_parent_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![paragraph_id],
        created_nodes: vec![tail_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}
