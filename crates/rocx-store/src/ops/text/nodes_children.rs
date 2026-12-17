use super::{
    AppliedOpSummary, Arc, ImpactClass, InlineAtomInsert, InlineInsertOptions, MAX_INLINE_DEPTH,
    NodeId, NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId,
    PartIndex, StoreRejection, TreeDocOp, WmlBuilder, ancestor_sdt_lock, apply_delete_text,
    apply_insert_atom, apply_split_paragraph, clone_ppr_without_sect_pr, collect_subtree_ids,
    commit_part_to_package, elem_utf16_len, find_element_indexed, find_ppr, is_ppr, is_run_like,
    is_skipped_inline, is_transparent_inline_wrapper, replace_element_in_part, sdt_content_index,
    split_paragraph_runs_at, subtree_has_locked_sdt, subtree_has_revision_markup,
    update_field_depth_for_run, validate_inline_plain_text,
};

pub(crate) fn merge_joined_ppr(
    first: &OoxmlElement,
    second: &OoxmlElement,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let second_sect = find_ppr(second).and_then(|(_, ppr)| {
        ppr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("sectPr"))
            .cloned()
    });
    let mut merged_children = find_ppr(first)
        .and_then(|(_, ppr)| clone_ppr_without_sect_pr(ppr, alloc))
        .map_or_else(Vec::new, |ppr| ppr.children.to_vec());

    if let Some(sect) = second_sect {
        let insert_at = merged_children
            .iter()
            .position(|c| c.as_element().is_some_and(|e| e.is_wml("pPrChange")))
            .unwrap_or(merged_children.len());
        merged_children.insert(insert_at, OoxmlNode::Element(sect));
    }

    if merged_children.is_empty() {
        return None;
    }

    Some(builder.elem(
        find_ppr(first).map_or_else(|| alloc.alloc(), |(_, p)| p.id),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        merged_children,
    ))
}

pub(super) fn apply_join_paragraphs(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    first_id: NodeId,
    second_id: NodeId,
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
    let parent_id = loc1.parent.ok_or(StoreRejection::NotAdjacentSiblings)?;

    let first = find_element_indexed(&part, index, first_id).ok_or(StoreRejection::NodeNotFound)?;
    let second =
        find_element_indexed(&part, index, second_id).ok_or(StoreRejection::NodeNotFound)?;
    if first.kind != NodeKind::Paragraph || second.kind != NodeKind::Paragraph {
        return Err(StoreRejection::InvalidOperation(
            "JoinParagraphs requires two paragraphs".to_owned(),
        ));
    }

    if subtree_has_revision_markup(first) || subtree_has_revision_markup(second) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock1 = ancestor_sdt_lock(&part, index, first_id);
    let lock2 = ancestor_sdt_lock(&part, index, second_id);
    if lock1.content_locked
        || lock1.data_bound
        || lock2.content_locked
        || lock2.data_bound
        || subtree_has_locked_sdt(first)
        || subtree_has_locked_sdt(second)
    {
        return Err(StoreRejection::ContentControlLocked);
    }

    let builder = WmlBuilder::for_part(&part);
    let mut joined_children = Vec::new();
    if let Some(ppr) = merge_joined_ppr(first, second, &builder, alloc) {
        joined_children.push(OoxmlNode::Element(ppr));
    }
    for c in &first.children {
        if c.as_element().is_some_and(|e| is_ppr(e)) {
            continue;
        }
        joined_children.push(c.clone());
    }
    for c in &second.children {
        if c.as_element().is_some_and(|e| is_ppr(e)) {
            continue;
        }
        joined_children.push(c.clone());
    }

    let merged_first = first.with_children(joined_children);
    let parent =
        find_element_indexed(&part, index, parent_id).ok_or(StoreRejection::NodeNotFound)?;
    let mut next_parent_children = parent.children.to_vec();
    next_parent_children[loc1.child_index] = OoxmlNode::Element(merged_first);
    next_parent_children.remove(loc2.child_index);

    let updated_parent = parent.with_children(next_parent_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![first_id],
        created_nodes: Vec::new(),
        deleted_nodes: vec![second_id],
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn contains_section_mark(elem: &OoxmlElement) -> bool {
    if elem.kind == NodeKind::Paragraph {
        return find_ppr(elem).is_some_and(|(_, ppr)| {
            ppr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| c.is_wml("sectPr"))
        });
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|e| contains_section_mark(e))
}

pub(super) fn count_flattened_blocks(
    children: &[OoxmlNode],
    excluded: NodeId,
) -> (usize, Option<NodeKind>) {
    let mut count = 0usize;
    let mut last_kind = None;
    for child in children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.id == excluded {
            continue;
        }
        if matches!(ce.kind, NodeKind::Paragraph | NodeKind::Table) {
            count += 1;
            last_kind = Some(ce.kind);
        } else if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
            && let Some(content) = ce
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| {
                    c.kind == NodeKind::ContentControlContent
                        || (c.kind == NodeKind::Generic && c.is_wml("sdtContent"))
                })
        {
            let (sub_cnt, sub_last) = count_flattened_blocks(&content.children, excluded);
            count += sub_cnt;
            if sub_last.is_some() {
                last_kind = sub_last;
            }
        }
    }
    (count, last_kind)
}

pub(super) fn apply_delete_block(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    block_id: NodeId,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let loc = index
        .location(block_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let parent_id = loc.parent.ok_or(StoreRejection::InvalidOperation(
        "cannot delete part root".to_owned(),
    ))?;
    let block = find_element_indexed(&part, index, block_id).ok_or(StoreRejection::NodeNotFound)?;
    if !matches!(
        block.kind,
        NodeKind::Paragraph | NodeKind::Table | NodeKind::TableRow
    ) {
        return Err(StoreRejection::InvalidOperation(
            "DeleteBlock requires paragraph, table, or tableRow".to_owned(),
        ));
    }

    if subtree_has_revision_markup(block) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(&part, index, block_id);
    if lock.content_locked
        || lock.wrapper_locked
        || lock.data_bound
        || subtree_has_locked_sdt(block)
    {
        return Err(StoreRejection::ContentControlLocked);
    }
    let parent =
        find_element_indexed(&part, index, parent_id).ok_or(StoreRejection::NodeNotFound)?;
    let doomed = check_block_subtree_removable(&part, index, block, parent_id, loc.story_root)?;

    let mut next_children = parent.children.to_vec();
    next_children.remove(loc.child_index);
    let updated_parent = parent.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![parent_id],
        created_nodes: Vec::new(),
        deleted_nodes: doomed,
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn enclosing_non_sdt_container<'a>(
    part: &'a OoxmlPart,
    index: &PartIndex,
    start_parent_id: NodeId,
) -> Option<&'a Arc<OoxmlElement>> {
    let mut cur = Some(start_parent_id);
    let mut steps = 0usize;
    while let Some(pid) = cur {
        steps += 1;
        if steps > 1024 {
            break;
        }
        let elem = find_element_indexed(part, index, pid)?;
        if matches!(
            elem.kind,
            NodeKind::ContentControlContent | NodeKind::ContentControl
        ) || elem.is_wml("sdtContent")
            || elem.is_wml("sdt")
        {
            cur = index.parent_of(pid);
            continue;
        }
        return Some(elem);
    }
    None
}

pub(crate) fn is_story_root_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::Body | NodeKind::Note | NodeKind::Comment
    ) || elem.is_wml("hdr")
        || elem.is_wml("ftr")
        || elem.is_wml("txbxContent")
}

pub(super) fn apply_replace_story_blocks(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    story_root_id: NodeId,
    paragraphs: &[String],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if paragraphs.is_empty() {
        return Err(StoreRejection::BlockRequired);
    }
    for line in paragraphs {
        validate_inline_plain_text("paragraph", line)?;
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let story_root =
        find_element_indexed(&part, index, story_root_id).ok_or(StoreRejection::NodeNotFound)?;
    if !is_story_root_elem(story_root) {
        return Err(StoreRejection::InvalidArgs(
            "target node is not a story root".to_owned(),
        ));
    }
    if subtree_has_revision_markup(story_root) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    if subtree_has_locked_sdt(story_root) {
        return Err(StoreRejection::ContentControlLocked);
    }

    let builder = WmlBuilder::for_part(&part);
    let body_sect_pr = if story_root.kind == NodeKind::Body {
        story_root
            .children
            .iter()
            .rev()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("sectPr"))
            .cloned()
    } else {
        None
    };

    let mut deleted = Vec::new();
    for child in &story_root.children {
        if let Some(ce) = child.as_element() {
            if body_sect_pr.as_ref().is_some_and(|s| s.id == ce.id) {
                continue;
            }
            collect_subtree_ids(ce, &mut deleted);
        }
    }

    let mut next_children = Vec::with_capacity(paragraphs.len() + 1);
    let mut created = Vec::with_capacity(paragraphs.len());
    for line in paragraphs {
        let p_id = alloc.alloc();
        created.push(p_id);
        let p_children = if line.is_empty() {
            Vec::new()
        } else {
            let t = builder.text_elem(alloc, line);
            let run = builder.elem(
                alloc.alloc(),
                NodeKind::Run,
                "r",
                Vec::new(),
                vec![OoxmlNode::Element(t)],
            );
            vec![OoxmlNode::Element(run)]
        };
        let para = builder.elem(p_id, NodeKind::Paragraph, "p", Vec::new(), p_children);
        next_children.push(OoxmlNode::Element(para));
    }
    if let Some(sect_pr) = body_sect_pr {
        next_children.push(OoxmlNode::Element(sect_pr));
    }

    let updated_root = story_root.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, story_root_id, updated_root)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![story_root_id],
        created_nodes: created,
        deleted_nodes: deleted,
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn insert_nodes_into_children_inner(
    children: &[OoxmlNode],
    offset: usize,
    nodes: &[OoxmlNode],
    opts: InlineInsertOptions,
    depth: usize,
) -> Result<(Vec<OoxmlNode>, bool), StoreRejection> {
    if depth > MAX_INLINE_DEPTH {
        return Ok((children.to_vec(), false));
    }
    let mut cursor = 0usize;
    let mut field_depth = 0usize;
    let mut inserted = false;
    let mut out = Vec::with_capacity(children.len() + nodes.len());
    let mut fallback_idx: Option<usize> = if offset == 0 {
        let after_ppr = children
            .iter()
            .position(|n| n.as_element().is_none_or(|e| !is_ppr(e)))
            .unwrap_or(children.len());
        Some(after_ppr)
    } else {
        None
    };

    for child in children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        if inserted {
            out.push(child.clone());
            continue;
        }
        if is_ppr(ce) {
            out.push(child.clone());
            if offset == 0 && fallback_idx.is_none_or(|i| i < out.len()) {
                fallback_idx = Some(out.len());
            }
            continue;
        }
        if is_run_like(ce) {
            let len = elem_utf16_len(ce);
            let c_start = cursor;
            let c_end = c_start + len;
            let prev_fd = field_depth;
            update_field_depth_for_run(ce, &mut field_depth);
            out.push(child.clone());
            cursor = c_end;
            if c_start < offset && offset < c_end {
                return Err(StoreRejection::InvalidOperation(
                    "cannot insert inside unsplit run".to_owned(),
                ));
            }
            if c_end == offset && field_depth == 0 && (offset > 0 || prev_fd == 0) {
                fallback_idx = Some(out.len());
            }
            continue;
        }
        if is_skipped_inline(ce) {
            out.push(child.clone());
            continue;
        }

        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = c_start + len;
        let strictly_inside = c_start < offset && offset < c_end;

        if strictly_inside && field_depth == 0 {
            if ce.kind == NodeKind::Hyperlink {
                if !opts.allow_inside_hyperlink {
                    return Err(StoreRejection::InvalidOperation(
                        "cannot insert this element inside a hyperlink".to_owned(),
                    ));
                }
                let (nested, did) = insert_nodes_into_children_inner(
                    &ce.children,
                    offset - c_start,
                    nodes,
                    opts,
                    depth + 1,
                )?;
                out.push(OoxmlNode::Element(ce.with_children(nested)));
                inserted = did;
            } else if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
                && let Some(content_idx) = sdt_content_index(ce)
                && let Some(content) = ce.children[content_idx].as_element()
            {
                if !opts.allow_inside_sdt {
                    return Err(StoreRejection::InvalidOperation(
                        "cannot insert this element inside a content control".to_owned(),
                    ));
                }
                let (nested, did) = insert_nodes_into_children_inner(
                    &content.children,
                    offset - c_start,
                    nodes,
                    opts,
                    depth + 1,
                )?;
                let mut next_sdt = ce.children.to_vec();
                next_sdt[content_idx] = OoxmlNode::Element(content.with_children(nested));
                out.push(OoxmlNode::Element(ce.with_children(next_sdt)));
                inserted = did;
            } else if is_transparent_inline_wrapper(ce) {
                let (nested, did) = insert_nodes_into_children_inner(
                    &ce.children,
                    offset - c_start,
                    nodes,
                    opts,
                    depth + 1,
                )?;
                out.push(OoxmlNode::Element(ce.with_children(nested)));
                inserted = did;
            } else {
                return Err(StoreRejection::InvalidOperation(
                    "cannot insert inside a field or atomic element".to_owned(),
                ));
            }
        } else {
            out.push(child.clone());
        }

        cursor = c_end;
        if !inserted && cursor == offset && field_depth == 0 && offset > 0 {
            fallback_idx = Some(out.len());
        }
    }

    if !inserted && let Some(at) = fallback_idx {
        out.splice(at..at, nodes.iter().cloned());
        inserted = true;
    }
    Ok((out, inserted))
}

/// Inserts inline elements at UTF-16 `offset` in `para` outside complex fields.
pub(crate) fn insert_inline_nodes_at_offset(
    para: &Arc<OoxmlElement>,
    offset: usize,
    nodes: Vec<OoxmlNode>,
    opts: InlineInsertOptions,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let split_para = split_paragraph_runs_at(para, offset, builder, alloc)?;
    let (next_children, inserted) =
        insert_nodes_into_children_inner(&split_para.children, offset, &nodes, opts, 0)?;
    if !inserted {
        return Err(StoreRejection::InvalidOperation(
            "cannot insert at target offset inside a complex field".to_owned(),
        ));
    }
    Ok(split_para.with_children(next_children))
}

/// Verifies removing `block` from `parent_id` respects section marks and `BlockRequired` rules.
pub(crate) fn check_block_subtree_removable(
    part: &OoxmlPart,
    index: &PartIndex,
    block: &OoxmlElement,
    parent_id: NodeId,
    story_root_id: NodeId,
) -> Result<Vec<NodeId>, StoreRejection> {
    if contains_section_mark(block) {
        return Err(StoreRejection::InvalidOperation(
            "cannot delete block containing section mark".to_owned(),
        ));
    }
    let parent =
        find_element_indexed(part, index, parent_id).ok_or(StoreRejection::NodeNotFound)?;
    if block.kind == NodeKind::TableRow && parent.kind == NodeKind::Table {
        let rows_left = parent
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::TableRow && e.id != block.id)
            .count();
        if rows_left == 0 {
            return Err(StoreRejection::BlockRequired);
        }
    }
    if let Some(enclosing) = enclosing_non_sdt_container(part, index, parent_id)
        && enclosing.kind == NodeKind::TableCell
    {
        let (blocks_left, _) = count_flattened_blocks(&enclosing.children, block.id);
        if blocks_left == 0 {
            return Err(StoreRejection::BlockRequired);
        }
    }
    let mut doomed = Vec::new();
    collect_subtree_ids(block, &mut doomed);
    let doomed_para_count = index
        .paragraphs()
        .iter()
        .filter(|pid| doomed.contains(pid))
        .count();
    if index.paragraphs().len().saturating_sub(doomed_para_count) == 0 {
        return Err(StoreRejection::BlockRequired);
    }
    if let Some(story_root) = find_element_indexed(part, index, story_root_id) {
        let (story_blocks_left, last_kind) = count_flattened_blocks(&story_root.children, block.id);
        if story_blocks_left == 0 || last_kind == Some(NodeKind::Table) {
            return Err(StoreRejection::BlockRequired);
        }
    }
    Ok(doomed)
}

pub(super) fn apply_move_body_block_range(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    start_index: usize,
    end_index: usize,
    target_index: usize,
) -> Result<AppliedOpSummary, StoreRejection> {
    if target_part != pkg.main_part_id() {
        return Err(StoreRejection::InvalidOperation(
            "MoveBodyBlockRange only targets main document body".to_owned(),
        ));
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let body = part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
        .ok_or(StoreRejection::NodeNotFound)?;
    let movable_len = body
        .children
        .iter()
        .position(|n| n.as_element().is_some_and(|e| e.is_wml("sectPr")))
        .unwrap_or(body.children.len());

    if start_index >= end_index {
        return Err(StoreRejection::InvalidArgs(
            "MoveBodyBlockRange requires start_index < end_index".to_owned(),
        ));
    }
    if end_index > movable_len || target_index > movable_len {
        return Err(StoreRejection::InvalidArgs(
            "MoveBodyBlockRange cannot move or cross body sectPr or exceed bounds".to_owned(),
        ));
    }
    if start_index < target_index && target_index < end_index {
        return Err(StoreRejection::InvalidArgs(
            "MoveBodyBlockRange target_index cannot lie inside [start_index, end_index)".to_owned(),
        ));
    }
    if target_index == start_index || target_index == end_index {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::FlowStructural,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }

    let mut next_children = body.children.to_vec();
    let moved_len = end_index - start_index;
    if target_index < start_index {
        next_children[target_index..end_index].rotate_right(moved_len);
    } else {
        next_children[start_index..target_index].rotate_left(moved_len);
    }
    let updated_body = body.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, body.id, updated_body)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![body.id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn apply_text_op(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op: &TreeDocOp,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    match op {
        TreeDocOp::InsertText {
            paragraph_id,
            offset,
            text,
        } => apply_insert_atom(
            pkg,
            index,
            target_part,
            *paragraph_id,
            *offset,
            &InlineAtomInsert::Text(text),
            alloc,
        ),
        TreeDocOp::DeleteText {
            paragraph_id,
            start,
            end,
        } => apply_delete_text(pkg, index, target_part, *paragraph_id, *start, *end, alloc),
        TreeDocOp::InsertTab {
            paragraph_id,
            offset,
        } => apply_insert_atom(
            pkg,
            index,
            target_part,
            *paragraph_id,
            *offset,
            &InlineAtomInsert::Tab,
            alloc,
        ),
        TreeDocOp::InsertHardBreak {
            paragraph_id,
            offset,
        } => apply_insert_atom(
            pkg,
            index,
            target_part,
            *paragraph_id,
            *offset,
            &InlineAtomInsert::HardBreak,
            alloc,
        ),
        TreeDocOp::InsertPageBreak {
            paragraph_id,
            offset,
        } => apply_insert_atom(
            pkg,
            index,
            target_part,
            *paragraph_id,
            *offset,
            &InlineAtomInsert::PageBreak,
            alloc,
        ),
        TreeDocOp::SplitParagraph {
            paragraph_id,
            offset,
            tail_style_id,
        } => apply_split_paragraph(
            pkg,
            index,
            target_part,
            *paragraph_id,
            *offset,
            tail_style_id.as_deref(),
            alloc,
        ),
        TreeDocOp::JoinParagraphs {
            first_id,
            second_id,
        } => apply_join_paragraphs(pkg, index, target_part, *first_id, *second_id, alloc),
        TreeDocOp::DeleteBlock { block_id } => {
            apply_delete_block(pkg, index, target_part, *block_id)
        }
        TreeDocOp::MoveBodyBlockRange {
            start_index,
            end_index,
            target_index,
        } => apply_move_body_block_range(
            pkg,
            index,
            target_part,
            *start_index,
            *end_index,
            *target_index,
        ),
        TreeDocOp::ReplaceStoryBlocks {
            story_root_id,
            paragraphs,
        } => apply_replace_story_blocks(pkg, index, target_part, *story_root_id, paragraphs, alloc),
        _ => Err(StoreRejection::InvalidOperation(
            "unexpected non-text op in apply_text_op".to_owned(),
        )),
    }
}
