use super::{
    Arc, BTreeMap, BookmarkAllocator, ElementMeta, EngineError, ExpandedSubdocProjection,
    HoistedParaPiece, LifecycleSummary, MAX_MASTER_AGGREGATE_BYTES, MAX_MASTER_SUBDOCS,
    MAX_WALK_DEPTH, MasterSubDocEntry, MergedSubdocBlocks, NodeId, NodeIdAllocator, NodeKind,
    OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId, REL_TYPE_SUBDOCUMENT,
    RawParaSplitPiece, ReplaceSubdocsCtx, StoreError, StoreRejection, StoryScope, SubdocSlotCtx,
    SubdocSlotOutcome, WmlBuilder, XmlNamespace, adapt_element_fresh, body_sect_pr,
    build_body_trailing_sect, build_next_page_sect_paragraph, ensure_part,
    ensure_part_rels_binding, find_body, gc_unreferenced_main_hf_parts, is_subdoc_elem,
    list_master_subdocs, map_rej_to_store_err, map_store_err, merge_single_subdoc,
    package_expanded_bytes, package_has_subdocs, push_unique_part, remove_relationship,
    replace_element_in_part, validate_ncname, validate_package_invariants,
};

pub(super) fn clone_ppr_for_split(
    ppr: &OoxmlElement,
    keep_sect_pr: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let cloned = adapt_element_fresh(ppr, builder, alloc);
    if keep_sect_pr {
        return Some(cloned);
    }
    let filtered: Vec<OoxmlNode> = cloned
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("sectPr")))
        .cloned()
        .collect();
    if filtered.is_empty() && cloned.attributes.is_empty() {
        None
    } else {
        Some(cloned.with_children(filtered))
    }
}

pub(super) fn nodes_have_non_ws_content(nodes: &[OoxmlNode]) -> bool {
    nodes.iter().any(|n| match n {
        OoxmlNode::Element(_) => true,
        OoxmlNode::Text(t) => !t.value.trim().is_empty(),
    })
}

pub(super) fn split_para_around_subdocs<F>(
    para: &OoxmlElement,
    is_target_subdoc: F,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Vec<HoistedParaPiece>>
where
    F: Fn(&OoxmlElement) -> bool,
{
    if para.kind != NodeKind::Paragraph && !para.is_wml("p") {
        return None;
    }
    let has_target = para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|c| is_subdoc_elem(c) && is_target_subdoc(c));
    if !has_target {
        return None;
    }

    let ppr = para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))
        .map(Arc::as_ref);

    let mut raw_pieces = Vec::new();
    let mut pending = Vec::new();
    for child in &para.children {
        if let Some(ce) = child.as_element() {
            if ce.is_wml("pPr") {
                continue;
            }
            if is_subdoc_elem(ce) && is_target_subdoc(ce) {
                if nodes_have_non_ws_content(&pending) {
                    raw_pieces.push(RawParaSplitPiece::Runs(std::mem::take(&mut pending)));
                } else {
                    pending.clear();
                }
                raw_pieces.push(RawParaSplitPiece::Subdoc(ce.id));
                continue;
            }
        }
        pending.push(child.clone());
    }
    if nodes_have_non_ws_content(&pending) {
        raw_pieces.push(RawParaSplitPiece::Runs(pending));
    }

    let total = raw_pieces.len();
    let mut out = Vec::with_capacity(total);
    for (idx, piece) in raw_pieces.into_iter().enumerate() {
        match piece {
            RawParaSplitPiece::Subdoc(id) => out.push(HoistedParaPiece::Subdoc(id)),
            RawParaSplitPiece::Runs(runs) => {
                let is_last = idx + 1 == total;
                let mut children = Vec::with_capacity(runs.len() + 1);
                if let Some(ppr_elem) = ppr
                    && let Some(cloned_ppr) = clone_ppr_for_split(ppr_elem, is_last, builder, alloc)
                {
                    children.push(OoxmlNode::Element(cloned_ppr));
                }
                children.extend(runs);
                let custom_prefix = para.meta.as_deref().and_then(|m| m.custom_prefix.clone());
                let p_elem = Arc::new(OoxmlElement {
                    id: alloc.alloc(),
                    kind: NodeKind::Paragraph,
                    prefix_tag: para.prefix_tag,
                    namespace: para.namespace.clone(),
                    local_name: Arc::clone(&para.local_name),
                    meta: ElementMeta::from_parts(
                        custom_prefix,
                        Arc::from(para.namespace_bindings().to_vec()),
                    ),
                    attributes: para.attributes.clone(),
                    children: children.into_boxed_slice(),
                });
                out.push(HoistedParaPiece::Paragraph(p_elem));
            }
        }
    }
    Some(out)
}

pub(super) fn build_hoisted_rest_tail(
    remaining_pieces: &[HoistedParaPiece],
    parent_rest: &[OoxmlNode],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let mut tail = Vec::with_capacity(remaining_pieces.len() + parent_rest.len());
    for piece in remaining_pieces {
        match piece {
            HoistedParaPiece::Paragraph(p) => tail.push(OoxmlNode::Element(Arc::clone(p))),
            HoistedParaPiece::Subdoc(_) => {
                // Non-sect placeholder so `has_following` accurately reflects a subsequent subdoc.
                let placeholder = builder.elem(
                    alloc.alloc(),
                    NodeKind::Paragraph,
                    "p",
                    Vec::new(),
                    Vec::new(),
                );
                tail.push(OoxmlNode::Element(placeholder));
            }
        }
    }
    tail.extend(parent_rest.iter().cloned());
    tail
}

/// Executes [`crate::ops::LifecycleOp::ReplaceSubDocumentWithBlocks`].
pub(crate) fn apply_replace_subdocument_with_blocks(
    pkg: &mut OoxmlPackage,
    rel_id: &str,
    subdoc_package: &OoxmlPackage,
    insert_section_break: bool,
) -> Result<LifecycleSummary, StoreRejection> {
    validate_ncname("subdocument relId", rel_id)?;
    if package_has_subdocs(subdoc_package) {
        return Err(StoreRejection::InvalidOperation(
            "nested subdocument recursion is forbidden".to_owned(),
        ));
    }
    let agg_bytes = package_expanded_bytes(pkg)
        .map_err(map_store_err)?
        .saturating_add(package_expanded_bytes(subdoc_package).map_err(map_store_err)?);
    if agg_bytes > MAX_MASTER_AGGREGATE_BYTES {
        return Err(StoreRejection::InvalidArgs(format!(
            "master aggregate payload exceeds {MAX_MASTER_AGGREGATE_BYTES} bytes"
        )));
    }

    let entries = list_master_subdocs(pkg);
    let target_entry = entries
        .into_iter()
        .find(|e| e.rel_id == rel_id)
        .ok_or(StoreRejection::NodeNotFound)?;

    let before_parts: BTreeMap<PartId, OoxmlPart> = pkg.parts().clone();
    let before_raw: BTreeMap<PartId, Vec<u8>> = pkg.raw_parts().clone();
    let mut bookmarks = BookmarkAllocator::from_package(pkg);
    let mut main_alloc = NodeIdAllocator::from_part(pkg.main_part());
    let merged = merge_single_subdoc(
        pkg,
        subdoc_package,
        target_entry.order,
        &mut bookmarks,
        &mut main_alloc,
    )
    .map_err(map_store_err)?;

    let main_id = pkg.main_part_id().clone();
    let main_part = pkg.main_part().clone();
    let body = find_body(&main_part)?.clone();
    let trailing_sect = body_sect_pr(&body).cloned();
    let builder = WmlBuilder::for_part(&main_part);

    let mut replaced = false;
    let mut created_nodes = Vec::new();
    let mut deleted_nodes = vec![target_entry.node_id];
    let mut next_children = Vec::with_capacity(body.children.len() + merged.blocks.len() + 2);
    let mut replacement_body_sect: Option<Arc<OoxmlElement>> = None;
    let mut skip_next_empty_sect = false;
    for (idx, node) in body.children.iter().enumerate() {
        if skip_next_empty_sect {
            skip_next_empty_sect = false;
            if is_empty_sect_para(node) {
                continue;
            }
        }
        let Some(ce) = node.as_element() else {
            next_children.push(node.clone());
            continue;
        };
        if !replaced && is_subdoc_elem(ce) && ce.attr(&XmlNamespace::Rels, "id") == Some(rel_id) {
            replaced = true;
            let mut sub_ctx = SubdocSlotCtx {
                insert_breaks: insert_section_break,
                master_trailing_sect: trailing_sect.as_deref(),
                builder: &builder,
                alloc: &mut main_alloc,
            };
            let rest = &body.children[idx + 1..];
            let outcome = emit_subdoc_replacement_into_body(
                &merged,
                rest,
                &mut next_children,
                &mut sub_ctx,
                true,
            );
            created_nodes.extend(outcome.created_ids);
            replacement_body_sect = outcome.body_trailing_sect;
            skip_next_empty_sect = outcome.skip_next_empty_sect;
            continue;
        }
        if !replaced
            && let Some(pieces) = split_para_around_subdocs(
                ce,
                |sub_ce| sub_ce.attr(&XmlNamespace::Rels, "id") == Some(rel_id),
                &builder,
                &mut main_alloc,
            )
        {
            replaced = true;
            deleted_nodes.push(ce.id);
            let parent_rest = &body.children[idx + 1..];
            for (p_idx, piece) in pieces.iter().enumerate() {
                match piece {
                    HoistedParaPiece::Paragraph(p) => {
                        created_nodes.push(p.id);
                        next_children.push(OoxmlNode::Element(Arc::clone(p)));
                    }
                    HoistedParaPiece::Subdoc(_) => {
                        let tail_owned;
                        let rest = if p_idx + 1 == pieces.len() {
                            parent_rest
                        } else {
                            tail_owned = build_hoisted_rest_tail(
                                &pieces[p_idx + 1..],
                                parent_rest,
                                &builder,
                                &mut main_alloc,
                            );
                            &tail_owned
                        };
                        let mut sub_ctx = SubdocSlotCtx {
                            insert_breaks: insert_section_break,
                            master_trailing_sect: trailing_sect.as_deref(),
                            builder: &builder,
                            alloc: &mut main_alloc,
                        };
                        let outcome = emit_subdoc_replacement_into_body(
                            &merged,
                            rest,
                            &mut next_children,
                            &mut sub_ctx,
                            true,
                        );
                        created_nodes.extend(outcome.created_ids);
                        replacement_body_sect = outcome.body_trailing_sect;
                        skip_next_empty_sect = outcome.skip_next_empty_sect;
                    }
                }
            }
            continue;
        }
        if ce.is_wml("sectPr")
            && let Some(new_sect) = replacement_body_sect.take()
        {
            created_nodes.push(new_sect.id);
            next_children.push(OoxmlNode::Element(new_sect));
            continue;
        }
        next_children.push(node.clone());
    }
    if let Some(new_sect) = replacement_body_sect.take() {
        created_nodes.push(new_sect.id);
        next_children.push(OoxmlNode::Element(new_sect));
    }

    if !replaced {
        return Err(StoreRejection::InvalidOperation(
            "cannot unlink subdocument nested inside non-body wrappers".to_owned(),
        ));
    }

    let updated_body = body.with_children(next_children);
    let index = crate::tree::PartIndex::build(&main_part);
    let mut updated_main = replace_element_in_part(&main_part, &index, body.id, updated_body)?;
    ensure_part_rels_binding(&mut updated_main);
    ensure_part(pkg, updated_main).map_err(map_store_err)?;
    remove_relationship(pkg, Some(&main_id), rel_id).map_err(map_store_err)?;
    gc_unreferenced_main_hf_parts(pkg).map_err(map_store_err)?;
    validate_package_invariants(pkg).map_err(map_store_err)?;

    let mut touched = vec![main_id];
    for (pid, part) in pkg.parts() {
        if before_parts.get(pid).is_none_or(|old| old != part) {
            push_unique_part(&mut touched, pid.clone());
        }
    }
    for pid in before_parts.keys() {
        if !pkg.parts().contains_key(pid) {
            push_unique_part(&mut touched, pid.clone());
        }
    }
    for (pid, bytes) in pkg.raw_parts() {
        if before_raw.get(pid).is_none_or(|old| old != bytes) {
            push_unique_part(&mut touched, pid.clone());
        }
    }
    for pid in before_raw.keys() {
        if !pkg.raw_parts().contains_key(pid) {
            push_unique_part(&mut touched, pid.clone());
        }
    }
    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes,
        deleted_nodes,
        touched_parts: touched,
    })
}

/// Deterministically merges `subdocs` into `master`, replacing `<w:subDoc>` entries in order
/// and returning both the assembled package and exact [`ExpandedSubdocProjection`] spans.
pub fn merge_subdocs_into_master_with_spans(
    master: &OoxmlPackage,
    subdocs: &[(&str, &OoxmlPackage)],
    insert_chapter_section_breaks: bool,
) -> Result<(OoxmlPackage, Vec<ExpandedSubdocProjection>), StoreError> {
    let entries = list_master_subdocs(master);
    if entries.len() > MAX_MASTER_SUBDOCS || subdocs.len() > MAX_MASTER_SUBDOCS {
        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
            format!("master document chapters exceed limit of {MAX_MASTER_SUBDOCS}"),
        )));
    }
    let resolved_pairs = match_subdocs_to_entries(&entries, subdocs)?;

    let mut total_bytes = package_expanded_bytes(master)?;
    for (_, sub_pkg) in &resolved_pairs {
        if package_has_subdocs(sub_pkg) {
            return Err(StoreError::InvalidArgs(
                "nested subdocument recursion is forbidden".to_owned(),
            ));
        }
        total_bytes = total_bytes.saturating_add(package_expanded_bytes(sub_pkg)?);
        if total_bytes > MAX_MASTER_AGGREGATE_BYTES {
            return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                format!(
                    "master document aggregate payload exceeds {MAX_MASTER_AGGREGATE_BYTES} bytes"
                ),
            )));
        }
    }

    let mut out_pkg = master.clone();
    let mut bookmarks = BookmarkAllocator::from_package(&out_pkg);
    let mut alloc = NodeIdAllocator::from_part(out_pkg.main_part());
    let mut replacement_blocks: BTreeMap<NodeId, MergedSubdocBlocks> = BTreeMap::new();
    let mut entry_meta: BTreeMap<NodeId, (&str, &str)> = BTreeMap::new();

    for (entry, sub_pkg) in &resolved_pairs {
        let merged = merge_single_subdoc(
            &mut out_pkg,
            sub_pkg,
            entry.order,
            &mut bookmarks,
            &mut alloc,
        )?;
        replacement_blocks.insert(entry.node_id, merged);
        entry_meta.insert(
            entry.node_id,
            (entry.rel_id.as_str(), entry.target_path.as_str()),
        );
    }

    let main_id = out_pkg.main_part_id().clone();
    let mut main_part = out_pkg.main_part().clone();
    ensure_part_rels_binding(&mut main_part);
    let body = find_body(&main_part).map_err(map_rej_to_store_err)?.clone();
    let trailing_sect = body_sect_pr(&body).cloned();
    let builder = WmlBuilder::for_part(&main_part);

    let body_arc = Arc::clone(&body);
    let mut spans_by_node: BTreeMap<NodeId, ExpandedSubdocProjection> = BTreeMap::new();
    let mut replace_ctx = ReplaceSubdocsCtx {
        replacements: &replacement_blocks,
        entry_meta: &entry_meta,
        spans_out: &mut spans_by_node,
        insert_breaks: insert_chapter_section_breaks,
        trailing_sect: trailing_sect.as_deref(),
        builder: &builder,
        alloc: &mut alloc,
    };
    let next_body = replace_subdocs_in_elem(&body_arc, &mut replace_ctx, 0);
    let index = crate::tree::PartIndex::build(&main_part);
    let updated_main = replace_element_in_part(&main_part, &index, body.id, next_body)
        .map_err(map_rej_to_store_err)?;
    ensure_part(&mut out_pkg, updated_main)?;

    let subdoc_rids: Vec<String> = out_pkg
        .relationships()
        .for_owner(Some(&main_id))
        .iter()
        .filter(|r| r.rel_type == REL_TYPE_SUBDOCUMENT)
        .map(|r| r.id.clone())
        .collect();
    for rid in subdoc_rids {
        remove_relationship(&mut out_pkg, Some(&main_id), &rid)?;
    }
    gc_unreferenced_main_hf_parts(&mut out_pkg)?;

    if package_expanded_bytes(&out_pkg)? > MAX_MASTER_AGGREGATE_BYTES {
        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
            format!("assembled book exceeds {MAX_MASTER_AGGREGATE_BYTES} bytes"),
        )));
    }
    validate_package_invariants(&out_pkg)?;

    let mut ordered_spans = Vec::with_capacity(entries.len());
    for entry in &entries {
        if let Some(span) = spans_by_node.remove(&entry.node_id) {
            ordered_spans.push(span);
        }
    }
    Ok((out_pkg, ordered_spans))
}

/// Deterministically merges `subdocs` into `master`, replacing `<w:subDoc>` entries in order,
/// remapping conflicting IDs/parts, merging styles/numbering/bibliography/bookmarks, and validating invariants.
pub fn assemble_master_document(
    master: &OoxmlPackage,
    subdocs: &[(&str, &OoxmlPackage)],
    insert_chapter_section_breaks: bool,
) -> Result<OoxmlPackage, StoreError> {
    merge_subdocs_into_master_with_spans(master, subdocs, insert_chapter_section_breaks)
        .map(|(pkg, _)| pkg)
}

pub(super) fn match_subdocs_to_entries<'a, 'b>(
    entries: &'b [MasterSubDocEntry],
    subdocs: &[(&str, &'a OoxmlPackage)],
) -> Result<Vec<(&'b MasterSubDocEntry, &'a OoxmlPackage)>, StoreError> {
    let mut out = Vec::with_capacity(entries.len());
    for (idx, entry) in entries.iter().enumerate() {
        let matched = if subdocs.len() == entries.len()
            && (subdocs[idx].0 == entry.rel_id || subdocs[idx].0 == entry.target_path)
        {
            Some(subdocs[idx].1)
        } else {
            subdocs
                .iter()
                .find(|(k, _)| *k == entry.rel_id)
                .or_else(|| subdocs.iter().find(|(k, _)| *k == entry.target_path))
                .map(|(_, pkg)| *pkg)
        };
        let pkg = matched.ok_or_else(|| {
            StoreError::InvalidArgs(format!(
                "missing subdocument package for `{}` ({})",
                entry.target_path, entry.rel_id
            ))
        })?;
        out.push((entry, pkg));
    }
    Ok(out)
}

pub(super) fn is_non_empty_body_block(node: &OoxmlNode) -> bool {
    let Some(elem) = node.as_element() else {
        return false;
    };
    if elem.is_wml("sectPr") {
        return false;
    }
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        return elem.children.iter().any(|c| match c {
            OoxmlNode::Element(ce) => !ce.is_wml("pPr"),
            OoxmlNode::Text(t) => !t.value.trim().is_empty(),
        });
    }
    true
}

pub(super) fn node_ends_with_sect_pr(node: &OoxmlNode) -> bool {
    node.as_element().is_some_and(|e| {
        e.is_wml("p")
            && e.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|ppr| {
                    ppr.is_wml("pPr")
                        && ppr
                            .children
                            .iter()
                            .filter_map(OoxmlNode::as_element)
                            .any(|c| c.is_wml("sectPr"))
                })
    })
}

pub(super) fn is_empty_sect_para(node: &OoxmlNode) -> bool {
    node_ends_with_sect_pr(node)
        && node.as_element().is_some_and(|e| {
            !e.children.iter().any(|c| match c {
                OoxmlNode::Element(ce) => !ce.is_wml("pPr"),
                OoxmlNode::Text(t) => !t.value.trim().is_empty(),
            })
        })
}

pub(super) fn emit_subdoc_replacement_into_body(
    merged: &MergedSubdocBlocks,
    rest_children: &[OoxmlNode],
    next_children: &mut Vec<OoxmlNode>,
    ctx: &mut SubdocSlotCtx<'_>,
    at_body_root: bool,
) -> SubdocSlotOutcome {
    let mut created_ids = Vec::with_capacity(merged.blocks.len() + 2);
    let mut block_ids = Vec::with_capacity(merged.blocks.len());
    let has_preceding = next_children.iter().any(is_non_empty_body_block);
    let prev_has_sect = next_children.last().is_some_and(node_ends_with_sect_pr);
    let has_following = rest_children
        .iter()
        .any(|n| n.as_element().is_some_and(|e| !e.is_wml("sectPr")));

    let mut leading_break_id = None;
    if ctx.insert_breaks && has_preceding && !prev_has_sect {
        let brk = build_next_page_sect_paragraph(ctx.master_trailing_sect, ctx.builder, ctx.alloc);
        leading_break_id = Some(brk.id);
        created_ids.push(brk.id);
        next_children.push(OoxmlNode::Element(brk));
    }

    for blk in &merged.blocks {
        block_ids.push(blk.id);
        created_ids.push(blk.id);
        next_children.push(OoxmlNode::Element(Arc::clone(blk)));
    }

    let mut trailing_break_id = None;
    let mut body_trailing_sect = None;
    let mut skip_next_empty_sect = false;
    if ctx.insert_breaks {
        if has_following {
            let next_is_empty = rest_children.first().is_some_and(is_empty_sect_para);
            if !next_is_empty || merged.trailing_sect.is_some() {
                let ch_sect = merged.trailing_sect.as_deref().or(ctx.master_trailing_sect);
                let brk = build_next_page_sect_paragraph(ch_sect, ctx.builder, ctx.alloc);
                trailing_break_id = Some(brk.id);
                created_ids.push(brk.id);
                next_children.push(OoxmlNode::Element(brk));
                skip_next_empty_sect = next_is_empty;
            }
        } else if at_body_root && let Some(ch_sect) = merged.trailing_sect.as_deref() {
            body_trailing_sect = Some(build_body_trailing_sect(
                ch_sect,
                has_preceding,
                ctx.builder,
                ctx.alloc,
            ));
        }
    }

    SubdocSlotOutcome {
        created_ids,
        block_ids,
        leading_break_id,
        trailing_break_id,
        body_trailing_sect,
        skip_next_empty_sect,
    }
}

pub(super) fn record_span_for_slot(
    ctx: &mut ReplaceSubdocsCtx<'_>,
    subdoc_node_id: NodeId,
    outcome: &SubdocSlotOutcome,
) {
    if let Some(&(rel_id, target_path)) = ctx.entry_meta.get(&subdoc_node_id) {
        ctx.spans_out.insert(
            subdoc_node_id,
            ExpandedSubdocProjection {
                rel_id: rel_id.to_owned(),
                target_path: target_path.to_owned(),
                block_ids: outcome.block_ids.clone(),
                leading_break_id: outcome.leading_break_id,
                trailing_break_id: outcome.trailing_break_id,
            },
        );
    }
}

pub(super) fn replace_subdocs_in_elem(
    elem: &Arc<OoxmlElement>,
    ctx: &mut ReplaceSubdocsCtx<'_>,
    depth: usize,
) -> Arc<OoxmlElement> {
    if depth > MAX_WALK_DEPTH {
        return Arc::clone(elem);
    }
    let at_body_root = depth == 0 || elem.is_wml("body");
    let mut next_children = Vec::with_capacity(elem.children.len());
    let mut final_body_sect: Option<Arc<OoxmlElement>> = None;
    let mut skip_next_empty_sect = false;

    for (idx, child) in elem.children.iter().enumerate() {
        if skip_next_empty_sect {
            skip_next_empty_sect = false;
            if is_empty_sect_para(child) {
                continue;
            }
        }
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if is_subdoc_elem(ce)
            && let Some(merged) = ctx.replacements.get(&ce.id)
        {
            let mut slot_ctx = SubdocSlotCtx {
                insert_breaks: ctx.insert_breaks,
                master_trailing_sect: ctx.trailing_sect,
                builder: ctx.builder,
                alloc: ctx.alloc,
            };
            let outcome = emit_subdoc_replacement_into_body(
                merged,
                &elem.children[idx + 1..],
                &mut next_children,
                &mut slot_ctx,
                at_body_root,
            );
            record_span_for_slot(ctx, ce.id, &outcome);
            if outcome.body_trailing_sect.is_some() {
                final_body_sect = outcome.body_trailing_sect;
            }
            skip_next_empty_sect = outcome.skip_next_empty_sect;
            continue;
        }
        if let Some(pieces) = split_para_around_subdocs(
            ce,
            |sub_ce| ctx.replacements.contains_key(&sub_ce.id),
            ctx.builder,
            ctx.alloc,
        ) {
            let parent_rest = &elem.children[idx + 1..];
            for (p_idx, piece) in pieces.iter().enumerate() {
                match piece {
                    HoistedParaPiece::Paragraph(p) => {
                        next_children.push(OoxmlNode::Element(Arc::clone(p)));
                    }
                    HoistedParaPiece::Subdoc(sub_id) => {
                        let Some(merged) = ctx.replacements.get(sub_id) else {
                            continue;
                        };
                        let tail_owned;
                        let rest = if p_idx + 1 == pieces.len() {
                            parent_rest
                        } else {
                            tail_owned = build_hoisted_rest_tail(
                                &pieces[p_idx + 1..],
                                parent_rest,
                                ctx.builder,
                                ctx.alloc,
                            );
                            &tail_owned
                        };
                        let mut slot_ctx = SubdocSlotCtx {
                            insert_breaks: ctx.insert_breaks,
                            master_trailing_sect: ctx.trailing_sect,
                            builder: ctx.builder,
                            alloc: ctx.alloc,
                        };
                        let outcome = emit_subdoc_replacement_into_body(
                            merged,
                            rest,
                            &mut next_children,
                            &mut slot_ctx,
                            at_body_root,
                        );
                        record_span_for_slot(ctx, *sub_id, &outcome);
                        if outcome.body_trailing_sect.is_some() {
                            final_body_sect = outcome.body_trailing_sect;
                        }
                        skip_next_empty_sect = outcome.skip_next_empty_sect;
                    }
                }
            }
            continue;
        }
        if at_body_root
            && ce.is_wml("sectPr")
            && let Some(body_sect) = final_body_sect.take()
        {
            next_children.push(OoxmlNode::Element(body_sect));
            continue;
        }
        let updated = replace_subdocs_in_elem(ce, ctx, depth + 1);
        next_children.push(OoxmlNode::Element(updated));
    }
    if at_body_root && let Some(body_sect) = final_body_sect.take() {
        next_children.push(OoxmlNode::Element(body_sect));
    }
    elem.with_children(next_children)
}
