use super::{
    ACCEPTED_RUN_PROPERTIES, ADDITIVE_RUN_PROPERTIES, AppliedOpSummary, Arc, ImpactClass, NodeId,
    NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlProperty, PartId,
    PartIndex, RevisionMeta, StoreRejection, TrackedDelCtx, TrackedParagraphTarget, WmlBuilder,
    XmlNamespace, ancestor_sdt_lock, clean_rpr_snapshot_children, clone_ppr_without_sect_pr,
    clone_subtree_fresh_ids, collect_subtree_ids, commit_part_to_package, convert_run_to_deleted,
    elem_utf16_len, find_element_indexed, find_ppr, find_rpr, flush_pending_del_runs,
    is_inline_descent_wrapper, is_ins_or_moveto_wrapper, is_ppr, is_rpr, is_run_like,
    is_skipped_inline, is_transparent_inline_wrapper, merged_property_children,
    read_tracking_settings, replace_element_in_part, require_paragraph_editable_with_revisions,
    sdt_content_index, sort_property_children, split_container_at_mode, split_inline_sdt_mode,
    split_paragraph_runs_at_tracked, split_run_node, validate_properties,
};

pub(super) fn delete_tracked_container_child(
    ce: &Arc<OoxmlElement>,
    local_s: usize,
    local_e: usize,
    active_ins_author: Option<&str>,
    ctx: &mut TrackedDelCtx<'_>,
) -> Option<OoxmlNode> {
    if is_ins_or_moveto_wrapper(ce) {
        let next_author = if ce.kind == NodeKind::RevisionInsert || ce.is_wml("ins") {
            Some(ce.wml_attr("author").unwrap_or(""))
        } else {
            active_ins_author
        };
        let nested = delete_tracked_in_children(&ce.children, local_s, local_e, next_author, ctx);
        let has_kept = nested
            .iter()
            .any(|n| n.as_element().is_some_and(|e| !is_rpr(e) && !is_ppr(e)));
        if has_kept {
            return Some(OoxmlNode::Element(ce.with_children(nested)));
        }
        ctx.deleted.push(ce.id);
        return None;
    }
    if ce.kind == NodeKind::Hyperlink
        || ce.kind == NodeKind::FldSimple
        || is_transparent_inline_wrapper(ce)
    {
        let nested =
            delete_tracked_in_children(&ce.children, local_s, local_e, active_ins_author, ctx);
        return Some(OoxmlNode::Element(ce.with_children(nested)));
    }
    if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
        && let Some(idx) = sdt_content_index(ce)
        && let Some(content) = ce.children[idx].as_element()
    {
        let nested =
            delete_tracked_in_children(&content.children, local_s, local_e, active_ins_author, ctx);
        let mut next_sdt = ce.children.to_vec();
        next_sdt[idx] = OoxmlNode::Element(content.with_children(nested));
        return Some(OoxmlNode::Element(ce.with_children(next_sdt)));
    }
    Some(OoxmlNode::Element(Arc::clone(ce)))
}

pub(super) fn delete_tracked_in_children(
    children: &[OoxmlNode],
    del_start: usize,
    del_end: usize,
    active_ins_author: Option<&str>,
    ctx: &mut TrackedDelCtx<'_>,
) -> Vec<OoxmlNode> {
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(children.len());
    let mut pending_del_runs: Vec<Arc<OoxmlElement>> = Vec::new();
    let same_ins_author = active_ins_author == Some(ctx.meta.author.as_str());

    for child in children {
        let Some(ce) = child.as_element() else {
            flush_pending_del_runs(&mut pending_del_runs, &mut out, ctx);
            out.push(child.clone());
            continue;
        };
        if is_skipped_inline(ce) {
            flush_pending_del_runs(&mut pending_del_runs, &mut out, ctx);
            out.push(child.clone());
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;
        cursor = c_end;

        if len == 0 || c_end <= del_start || c_start >= del_end {
            flush_pending_del_runs(&mut pending_del_runs, &mut out, ctx);
            out.push(child.clone());
            continue;
        }
        if is_run_like(ce) {
            collect_subtree_ids(ce, ctx.deleted);
            if same_ins_author {
                flush_pending_del_runs(&mut pending_del_runs, &mut out, ctx);
            } else {
                pending_del_runs.push(convert_run_to_deleted(
                    ce,
                    ctx.builder,
                    ctx.alloc,
                    ctx.created,
                ));
            }
            continue;
        }

        flush_pending_del_runs(&mut pending_del_runs, &mut out, ctx);
        let local_s = del_start.saturating_sub(c_start);
        let local_e = (del_end - c_start).min(len);
        if let Some(kept) =
            delete_tracked_container_child(ce, local_s, local_e, active_ins_author, ctx)
        {
            out.push(kept);
        }
    }
    flush_pending_del_runs(&mut pending_del_runs, &mut out, ctx);
    out
}

pub(super) fn apply_delete_tracked_range(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target: &TrackedParagraphTarget,
    meta: &RevisionMeta,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if target.start >= target.end {
        return Err(StoreRejection::InvalidArgs(
            "DeleteTrackedRange requires start < end".to_owned(),
        ));
    }
    let part = pkg
        .part(&target.part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable_with_revisions(
        &part,
        index,
        target.paragraph_id,
        target.start,
        target.end,
        true,
        false,
    )?;

    let builder = WmlBuilder::for_part(&part);
    let split_s = split_paragraph_runs_at_tracked(para, target.start, &builder, alloc)?;
    let split_both = split_paragraph_runs_at_tracked(&split_s, target.end, &builder, alloc)?;

    let mut created_nodes = Vec::new();
    let mut deleted_nodes = Vec::new();
    let mut ctx = TrackedDelCtx {
        meta,
        builder: &builder,
        alloc,
        created: &mut created_nodes,
        deleted: &mut deleted_nodes,
    };
    let next_children = delete_tracked_in_children(
        &split_both.children,
        target.start,
        target.end,
        None,
        &mut ctx,
    );
    let updated_para = split_both.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, target.paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: vec![target.paragraph_id],
        created_nodes,
        deleted_nodes,
        touched_parts: vec![target.part_id.clone()],
    })
}

pub(super) fn strip_mark_rev_from_ppr_children(children: Vec<OoxmlNode>) -> Vec<OoxmlNode> {
    let mut out = Vec::with_capacity(children.len());
    for child in children {
        let Some(ce) = child.as_element() else {
            out.push(child);
            continue;
        };
        if ce.is_wml("pPrChange") {
            continue;
        }
        if is_rpr(ce) {
            let kept: Vec<OoxmlNode> = ce
                .children
                .iter()
                .filter(|n| {
                    n.as_element().is_none_or(|e| {
                        !(e.namespace == XmlNamespace::Wml
                            && matches!(
                                e.local_name.as_ref(),
                                "ins" | "del" | "moveFrom" | "moveTo"
                            ))
                    })
                })
                .cloned()
                .collect();
            if !kept.is_empty() {
                out.push(OoxmlNode::Element(ce.with_children(kept)));
            }
            continue;
        }
        out.push(child);
    }
    out
}

pub(super) fn attach_paragraph_mark_revision(
    ppr: Option<Arc<OoxmlElement>>,
    mark_local: &str,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut base_children: Vec<OoxmlNode> =
        ppr.as_ref().map_or_else(Vec::new, |p| p.children.to_vec());

    let mark_elem = builder.generic_wml(alloc.alloc(), mark_local, meta.attrs(builder), Vec::new());
    let existing_rpr_pos = base_children
        .iter()
        .position(|c| c.as_element().is_some_and(|e| is_rpr(e)));

    if let Some(pos) = existing_rpr_pos
        && let Some(rpr_elem) = base_children[pos].as_element()
    {
        let mut rpr_children: Vec<OoxmlNode> = rpr_elem
            .children
            .iter()
            .filter(|n| {
                n.as_element().is_none_or(|e| {
                    !(e.namespace == XmlNamespace::Wml
                        && matches!(e.local_name.as_ref(), "ins" | "del" | "moveFrom" | "moveTo"))
                })
            })
            .cloned()
            .collect();
        rpr_children.push(OoxmlNode::Element(mark_elem));
        let sorted_rpr = sort_property_children("rPr", rpr_children);
        base_children[pos] = OoxmlNode::Element(rpr_elem.with_children(sorted_rpr));
    } else {
        let new_rpr = builder.elem(
            alloc.alloc(),
            NodeKind::RunProperties,
            "rPr",
            Vec::new(),
            vec![OoxmlNode::Element(mark_elem)],
        );
        base_children.push(OoxmlNode::Element(new_rpr));
    }

    let sorted_ppr = sort_property_children("pPr", base_children);
    match ppr {
        Some(existing) => existing.with_children(sorted_ppr),
        None => builder.elem(
            alloc.alloc(),
            NodeKind::ParagraphProperties,
            "pPr",
            Vec::new(),
            sorted_ppr,
        ),
    }
}

pub(super) fn build_tracked_tail_ppr(
    head_ppr_orig: Option<&Arc<OoxmlElement>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let mut tail_ppr_children = head_ppr_orig
        .and_then(|p| clone_ppr_without_sect_pr(p, alloc))
        .map_or_else(Vec::new, |p| {
            strip_mark_rev_from_ppr_children(p.children.to_vec())
        });
    if let Some(sect_pr) = head_ppr_orig.and_then(|p| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("sectPr"))
    }) {
        tail_ppr_children.push(OoxmlNode::Element(clone_subtree_fresh_ids(sect_pr, alloc)));
    }
    (!tail_ppr_children.is_empty()).then(|| {
        let sorted = sort_property_children("pPr", tail_ppr_children);
        builder.elem(
            alloc.alloc(),
            NodeKind::ParagraphProperties,
            "pPr",
            Vec::new(),
            sorted,
        )
    })
}

pub(super) fn route_split_inline_child(
    child: &OoxmlNode,
    ce: &Arc<OoxmlElement>,
    bounds: (usize, usize, usize),
    head_children: &mut Vec<OoxmlNode>,
    tail_children: &mut Vec<OoxmlNode>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(), StoreRejection> {
    let (c_start, c_end, offset) = bounds;
    let len = c_end - c_start;
    if len == 0 {
        if c_start <= offset {
            head_children.push(child.clone());
        } else {
            tail_children.push(child.clone());
        }
        return Ok(());
    }
    if c_end <= offset {
        head_children.push(child.clone());
        return Ok(());
    }
    if c_start >= offset {
        tail_children.push(child.clone());
        return Ok(());
    }
    let (left, right) = if is_run_like(ce) {
        split_run_node(ce, offset - c_start, builder, alloc)?
    } else if is_inline_descent_wrapper(ce) {
        split_container_at_mode(ce, offset - c_start, true, builder, alloc)?
    } else if ce.kind == NodeKind::ContentControl || ce.is_wml("sdt") {
        split_inline_sdt_mode(ce, offset - c_start, true, builder, alloc)?
    } else {
        (Some(Arc::clone(ce)), None)
    };
    if let Some(l) = left {
        head_children.push(OoxmlNode::Element(l));
    }
    if let Some(r) = right {
        tail_children.push(OoxmlNode::Element(r));
    }
    Ok(())
}

pub(super) fn apply_split_paragraph_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    offset: usize,
    meta: &RevisionMeta,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable_with_revisions(
        &part,
        index,
        paragraph_id,
        offset,
        offset,
        true,
        false,
    )?;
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
    let head_ppr_base = head_ppr_orig
        .as_ref()
        .and_then(|p| clone_ppr_without_sect_pr(p, alloc));
    let head_ppr = attach_paragraph_mark_revision(head_ppr_base, "ins", meta, &builder, alloc);
    let tail_ppr = build_tracked_tail_ppr(head_ppr_orig.as_ref(), &builder, alloc);

    let mut head_children = vec![OoxmlNode::Element(head_ppr)];
    let mut tail_children = Vec::new();
    if let Some(tppr) = tail_ppr {
        tail_children.push(OoxmlNode::Element(tppr));
    }

    let mut cursor = 0usize;
    for child in &para.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_ppr(ce) {
            continue;
        }
        let c_start = cursor;
        let c_end = cursor + elem_utf16_len(ce);
        cursor = c_end;
        route_split_inline_child(
            child,
            ce,
            (c_start, c_end, offset),
            &mut head_children,
            &mut tail_children,
            &builder,
            alloc,
        )?;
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

pub(super) fn apply_join_paragraphs_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    first_id: NodeId,
    second_id: NodeId,
    meta: &RevisionMeta,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if first_id == second_id {
        return Err(StoreRejection::NotAdjacentSiblings);
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let loc1 = index
        .location(first_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let loc2 = index
        .location(second_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    if loc1.parent != loc2.parent
        || loc1.parent.is_none()
        || loc1.child_index + 1 != loc2.child_index
    {
        return Err(StoreRejection::NotAdjacentSiblings);
    }
    let first = find_element_indexed(&part, index, first_id).ok_or(StoreRejection::NodeNotFound)?;
    let second =
        find_element_indexed(&part, index, second_id).ok_or(StoreRejection::NodeNotFound)?;
    if first.kind != NodeKind::Paragraph || second.kind != NodeKind::Paragraph {
        return Err(StoreRejection::InvalidOperation(
            "JoinParagraphsTracked requires two paragraphs".to_owned(),
        ));
    }
    let l1 = ancestor_sdt_lock(&part, index, first_id);
    let l2 = ancestor_sdt_lock(&part, index, second_id);
    if l1.content_locked || l1.data_bound || l2.content_locked || l2.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    let builder = WmlBuilder::for_part(&part);
    let orig_ppr = find_ppr(first).map(|(_, p)| Arc::clone(p));
    let updated_ppr = attach_paragraph_mark_revision(orig_ppr, "del", meta, &builder, alloc);

    let mut next_children = Vec::with_capacity(first.children.len() + 1);
    next_children.push(OoxmlNode::Element(updated_ppr));
    for child in &first.children {
        if child.as_element().is_none_or(|e| !is_ppr(e)) {
            next_children.push(child.clone());
        }
    }

    let updated_first = first.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, first_id, updated_first)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![first_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn filter_prior_without_pr_change(
    live_prior: &[OoxmlNode],
    change_local: &str,
) -> Vec<OoxmlNode> {
    live_prior
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml(change_local)))
        .cloned()
        .collect()
}

pub(super) fn replace_leading_pr(
    children: &[OoxmlNode],
    new_pr: Option<Arc<OoxmlElement>>,
    is_target_pr: fn(&OoxmlElement) -> bool,
) -> Vec<OoxmlNode> {
    let extra = usize::from(new_pr.is_some());
    let mut out = Vec::with_capacity(children.len() + extra);
    if let Some(pr) = new_pr {
        out.push(OoxmlNode::Element(pr));
    }
    for child in children {
        if child.as_element().is_none_or(|e| !is_target_pr(e)) {
            out.push(child.clone());
        }
    }
    out
}

pub(super) fn build_rpr_with_tracked_change(
    run: &Arc<OoxmlElement>,
    properties: &[OoxmlProperty],
    meta: Option<&RevisionMeta>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let existing_rpr = find_rpr(run).map(|(_, r)| r);
    let live_prior = existing_rpr.map_or(&[][..], |r| &r.children);
    let filtered_prior;
    let merge_prior = match meta {
        Some(_) => {
            filtered_prior = filter_prior_without_pr_change(live_prior, "rPrChange");
            &filtered_prior[..]
        }
        None => live_prior,
    };
    let mut merged = merged_property_children(
        "rPr",
        merge_prior,
        properties,
        &ACCEPTED_RUN_PROPERTIES,
        &ADDITIVE_RUN_PROPERTIES,
        builder,
        alloc,
    );
    if let Some(meta) = meta {
        let prior_clean_children =
            existing_rpr.map_or_else(Vec::new, |r| clean_rpr_snapshot_children(r, alloc));
        let snapshot_rpr = builder.elem(
            alloc.alloc(),
            NodeKind::RunProperties,
            "rPr",
            Vec::new(),
            prior_clean_children,
        );
        let change_elem = builder.generic_wml(
            alloc.alloc(),
            "rPrChange",
            meta.attrs(builder),
            vec![OoxmlNode::Element(snapshot_rpr)],
        );
        merged.push(OoxmlNode::Element(change_elem));
    }
    let sorted = sort_property_children("rPr", merged);
    let new_rpr = (!sorted.is_empty()).then(|| match existing_rpr {
        Some(prev) => prev.with_children(sorted),
        None => builder.elem(
            alloc.alloc(),
            NodeKind::RunProperties,
            "rPr",
            Vec::new(),
            sorted,
        ),
    });
    run.with_children(replace_leading_pr(&run.children, new_rpr, is_rpr))
}

pub(super) fn format_tracked_runs_in_children(
    children: &[OoxmlNode],
    range: (usize, usize),
    properties: &[OoxmlProperty],
    meta: Option<&RevisionMeta>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let (start, end) = range;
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

        if len == 0 || c_end <= start || c_start >= end {
            out.push(child.clone());
            continue;
        }
        let sub_range = (start.saturating_sub(c_start), (end - c_start).min(len));
        if is_run_like(ce) {
            out.push(OoxmlNode::Element(build_rpr_with_tracked_change(
                ce, properties, meta, builder, alloc,
            )));
        } else if is_inline_descent_wrapper(ce) {
            let nested = format_tracked_runs_in_children(
                &ce.children,
                sub_range,
                properties,
                meta,
                builder,
                alloc,
            );
            out.push(OoxmlNode::Element(ce.with_children(nested)));
        } else if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
            && let Some(idx) = sdt_content_index(ce)
            && let Some(content) = ce.children[idx].as_element()
        {
            let nested = format_tracked_runs_in_children(
                &content.children,
                sub_range,
                properties,
                meta,
                builder,
                alloc,
            );
            let mut next_sdt = ce.children.to_vec();
            next_sdt[idx] = OoxmlNode::Element(content.with_children(nested));
            out.push(OoxmlNode::Element(ce.with_children(next_sdt)));
        } else {
            out.push(child.clone());
        }
    }
    out
}

pub(super) fn apply_set_run_properties_tracked(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target: &TrackedParagraphTarget,
    properties: &[OoxmlProperty],
    meta: &RevisionMeta,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if target.start >= target.end {
        return Err(StoreRejection::InvalidArgs(
            "SetRunPropertiesTracked requires start < end".to_owned(),
        ));
    }
    validate_properties(
        properties,
        &ACCEPTED_RUN_PROPERTIES,
        &ADDITIVE_RUN_PROPERTIES,
    )?;
    let change_meta = (!read_tracking_settings(pkg).do_not_track_formatting).then_some(meta);
    let part = pkg
        .part(&target.part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable_with_revisions(
        &part,
        index,
        target.paragraph_id,
        target.start,
        target.end,
        true,
        false,
    )?;

    let builder = WmlBuilder::for_part(&part);
    let split_s = split_paragraph_runs_at_tracked(para, target.start, &builder, alloc)?;
    let split_both = split_paragraph_runs_at_tracked(&split_s, target.end, &builder, alloc)?;
    let next_children = format_tracked_runs_in_children(
        &split_both.children,
        (target.start, target.end),
        properties,
        change_meta,
        &builder,
        alloc,
    );
    let updated_para = split_both.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, target.paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![target.paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target.part_id.clone()],
    })
}

pub(super) fn clean_ppr_snapshot_children(
    ppr: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let mut out = Vec::new();
    for child in &ppr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("sectPr") || ce.is_wml("pPrChange") {
            continue;
        }
        if is_rpr(ce) {
            let clean = clean_rpr_snapshot_children(ce, alloc);
            if !clean.is_empty() {
                let cloned = Arc::new(OoxmlElement {
                    id: alloc.alloc(),
                    children: clean.into_boxed_slice(),
                    ..ce.as_ref().clone()
                });
                out.push(OoxmlNode::Element(cloned));
            }
            continue;
        }
        out.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)));
    }
    out
}
