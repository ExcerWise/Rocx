use super::{
    AppliedOpSummary, BookmarkInsertArgs, HashSet, HyperlinkInsertArgs, ImpactClass, NodeId,
    NodeIdAllocator, NodeKind, OoxmlElement, OoxmlPackage, OoxmlPart, PartId, PartIndex,
    StoreRejection, TreeDocOp, WmlBuilder, XmlNamespace, allocate_bookmark_id, ancestor_sdt_lock,
    apply_insert_hyperlink, apply_remove_hyperlink, apply_set_hyperlink_target,
    commit_part_to_package, find_element_indexed, has_revision_ancestor, insert_markers_at_offset,
    remove_nodes_by_id, replace_element_in_part, require_paragraph_editable,
    split_paragraph_runs_at, validate_non_empty_xml,
};

pub(super) fn apply_insert_bookmark(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: BookmarkInsertArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let BookmarkInsertArgs {
        paragraph_id,
        start,
        end,
        name,
    } = args;
    if start > end {
        return Err(StoreRejection::InvalidArgs(
            "InsertBookmark requires start <= end".to_owned(),
        ));
    }
    validate_non_empty_xml("bookmark name", name)?;
    if index.bookmark(name).is_some() {
        return Err(StoreRejection::InvalidArgs(format!(
            "bookmark `{name}` already exists"
        )));
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let _para = require_paragraph_editable(&part, index, paragraph_id, start, end, true)?;
    let para = _para;

    let builder = WmlBuilder::for_part(&part);
    let bm_num_id = allocate_bookmark_id(&part);
    let bm_num_str = bm_num_id.to_string();

    let mut cur_para = split_paragraph_runs_at(para, start, &builder, alloc)?;
    if end > start {
        cur_para = split_paragraph_runs_at(&cur_para, end, &builder, alloc)?;
    }

    let start_node_id = alloc.alloc();
    let end_node_id = alloc.alloc();
    let bm_start = builder.elem(
        start_node_id,
        NodeKind::BookmarkStart,
        "bookmarkStart",
        vec![
            builder.attr("id", bm_num_str.as_str()),
            builder.attr("name", name),
        ],
        Vec::new(),
    );
    let bm_end = builder.elem(
        end_node_id,
        NodeKind::BookmarkEnd,
        "bookmarkEnd",
        vec![builder.attr("id", bm_num_str)],
        Vec::new(),
    );

    // Collapsed point bookmarks insert both markers adjacent in one pass; non-empty ranges insert end then start.
    let updated_children = if start == end {
        let (after_pair, _) =
            insert_markers_at_offset(&cur_para.children, start, &[bm_start, bm_end], true, 0);
        after_pair
    } else {
        let (after_end, _) = insert_markers_at_offset(&cur_para.children, end, &[bm_end], false, 0);
        let (after_start, _) = insert_markers_at_offset(&after_end, start, &[bm_start], true, 0);
        after_start
    };

    let updated_para = cur_para.with_children(updated_children);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: vec![start_node_id, end_node_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn collect_matching_bookmark_ends(
    elem: &OoxmlElement,
    wml_id: &str,
    out: &mut Vec<NodeId>,
) {
    if elem.kind == NodeKind::BookmarkEnd
        && elem
            .wml_attr("id")
            .or_else(|| elem.attr(&XmlNamespace::None, "id"))
            == Some(wml_id)
    {
        out.push(elem.id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_matching_bookmark_ends(ce, wml_id, out);
        }
    }
}

pub(super) fn apply_delete_bookmark(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    name: &str,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_non_empty_xml("bookmark name", name)?;
    let start_node_id = index.bookmark(name).ok_or(StoreRejection::NodeNotFound)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let start_elem =
        find_element_indexed(&part, index, start_node_id).ok_or(StoreRejection::NodeNotFound)?;
    let bm_wml_id = start_elem
        .wml_attr("id")
        .or_else(|| start_elem.attr(&XmlNamespace::None, "id"))
        .ok_or_else(|| {
            StoreRejection::InvalidOperation("bookmarkStart is missing w:id".to_owned())
        })?;

    let mut doomed_vec = vec![start_node_id];
    collect_matching_bookmark_ends(&part.root, bm_wml_id, &mut doomed_vec);

    let mut dirty = Vec::new();
    for &id in &doomed_vec {
        if has_revision_ancestor(&part, index, id) {
            return Err(StoreRejection::TrackedChangesUnsupported);
        }
        let lock = ancestor_sdt_lock(&part, index, id);
        if lock.content_locked || lock.data_bound {
            return Err(StoreRejection::ContentControlLocked);
        }
        if let Some(pid) = index.parent_of(id)
            && !dirty.contains(&pid)
        {
            dirty.push(pid);
        }
    }

    let doomed_set: HashSet<NodeId> = doomed_vec.iter().copied().collect();
    let next_root = remove_nodes_by_id(&part.root, &doomed_set);
    let updated_part = OoxmlPart {
        part_id: part.part_id,
        content_type: part.content_type,
        root: next_root,
    };
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: dirty,
        created_nodes: Vec::new(),
        deleted_nodes: doomed_vec,
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn apply_link_op(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op: &TreeDocOp,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    match op {
        TreeDocOp::InsertHyperlink {
            paragraph_id,
            start,
            end,
            url,
            anchor,
            tooltip,
        } => apply_insert_hyperlink(
            pkg,
            index,
            target_part,
            HyperlinkInsertArgs {
                paragraph_id: *paragraph_id,
                start: *start,
                end: *end,
                url: url.as_deref(),
                anchor: anchor.as_deref(),
                tooltip: tooltip.as_deref(),
            },
            alloc,
        ),
        TreeDocOp::SetHyperlinkTarget {
            hyperlink_id,
            url,
            anchor,
            tooltip,
        } => apply_set_hyperlink_target(
            pkg,
            index,
            target_part,
            *hyperlink_id,
            url.as_deref(),
            anchor.as_deref(),
            tooltip.as_ref(),
        ),
        TreeDocOp::RemoveHyperlink { hyperlink_id } => {
            apply_remove_hyperlink(pkg, index, target_part, *hyperlink_id)
        }
        TreeDocOp::InsertBookmark {
            paragraph_id,
            start,
            end,
            name,
        } => apply_insert_bookmark(
            pkg,
            index,
            target_part,
            BookmarkInsertArgs {
                paragraph_id: *paragraph_id,
                start: *start,
                end: *end,
                name,
            },
            alloc,
        ),
        TreeDocOp::DeleteBookmark { name } => apply_delete_bookmark(pkg, index, target_part, name),
        _ => Err(StoreRejection::InvalidOperation(
            "unexpected non-link op in apply_link_op".to_owned(),
        )),
    }
}
