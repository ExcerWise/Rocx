use super::{
    Arc, BTreeMap, BTreeSet, BookmarkAllocator, CONTENT_TYPE_COMMENTS,
    CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_COMMENTS_EXTENSIBLE, CONTENT_TYPE_COMMENTS_IDS,
    ChapterRemapCtx, CommentParaMaps, ExtractedRefs, MAX_COMMENT_THREAD_DEPTH,
    MAX_COMMENT_THREAD_ITERS, MAX_WALK_DEPTH, MoveRangeScan, NodeIdAllocator, NodeKind,
    OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId, REL_TYPE_COMMENTS,
    REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_COMMENTS_EXTENSIBLE, REL_TYPE_COMMENTS_IDS,
    ReviewRangeTracker, StoreError, VecDeque, WmlBuilder, adapt_element_fresh,
    attach_missing_bindings, attr_upper_by_local, collect_elem_para_ids,
    collect_extracted_refs_from_elem, copy_selected_owner_relationships,
    ensure_comments_target_part, ensure_numbering_part, ensure_part,
    insert_abstract_and_num_in_order, insert_abstract_only, is_subdoc_elem, merge_root_bindings,
    remap_cloned_element, resolve_main_related_part_id, resolve_numbering_part_id,
};

pub(super) fn add_comment_thread_edge(adj: &mut BTreeMap<String, Vec<String>>, a: &str, b: &str) {
    if a.is_empty() || b.is_empty() || a == b {
        return;
    }
    adj.entry(a.to_owned()).or_default().push(b.to_owned());
    adj.entry(b.to_owned()).or_default().push(a.to_owned());
}

pub(super) fn collect_comment_para_maps(src_comments_part: &OoxmlPart) -> CommentParaMaps {
    let mut comment_to_paras: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut para_to_comments: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for child in &src_comments_part.root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if !(ce.kind == NodeKind::Comment || ce.is_wml("comment")) {
            continue;
        }
        let Some(cid) = ce.wml_attr("id") else {
            continue;
        };
        let mut p_ids = BTreeSet::new();
        collect_elem_para_ids(ce, &mut p_ids, 0);
        for pid in p_ids {
            comment_to_paras
                .entry(cid.to_owned())
                .or_default()
                .push(pid.clone());
            para_to_comments
                .entry(pid)
                .or_default()
                .push(cid.to_owned());
        }
    }
    (comment_to_paras, para_to_comments)
}

pub(super) fn collect_comment_thread_edges(
    master: &OoxmlPackage,
    para_to_comments: &BTreeMap<String, Vec<String>>,
) -> BTreeMap<String, Vec<String>> {
    let mut para_adj: BTreeMap<String, Vec<String>> = BTreeMap::new();
    if let Some(ext_id) = resolve_main_related_part_id(
        master,
        REL_TYPE_COMMENTS_EXTENDED,
        "word/commentsExtended.xml",
    ) && let Some(ext_part) = master.part(&ext_id)
    {
        for ce in ext_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
        {
            if let (Some(pid), Some(parent_pid)) = (
                attr_upper_by_local(ce, "paraId"),
                attr_upper_by_local(ce, "paraIdParent"),
            ) {
                add_comment_thread_edge(&mut para_adj, &parent_pid, &pid);
            }
        }
    }

    if let Some(ids_id) =
        resolve_main_related_part_id(master, REL_TYPE_COMMENTS_IDS, "word/commentsIds.xml")
        && let Some(ids_part) = master.part(&ids_id)
    {
        let mut durable_to_para: BTreeMap<String, String> = BTreeMap::new();
        for ce in ids_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
        {
            if let (Some(pid), Some(did)) = (
                attr_upper_by_local(ce, "paraId"),
                attr_upper_by_local(ce, "durableId"),
            ) {
                durable_to_para.insert(did, pid);
            }
        }
        for ce in ids_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
        {
            let Some(parent_ref) = attr_upper_by_local(ce, "parentId") else {
                continue;
            };
            let child_para = attr_upper_by_local(ce, "paraId").or_else(|| {
                attr_upper_by_local(ce, "durableId").and_then(|d| durable_to_para.get(&d).cloned())
            });
            let parent_para = durable_to_para.get(&parent_ref).cloned().or_else(|| {
                (para_to_comments.contains_key(&parent_ref) || para_adj.contains_key(&parent_ref))
                    .then_some(parent_ref)
            });
            if let (Some(p_para), Some(c_para)) = (parent_para, child_para) {
                add_comment_thread_edge(&mut para_adj, &p_para, &c_para);
            }
        }
    }
    para_adj
}

pub(super) fn enqueue_comment_paras(
    pids: &[String],
    depth: usize,
    visited: &mut BTreeSet<String>,
    queue: &mut VecDeque<(String, usize)>,
) {
    for pid in pids {
        if visited.insert(pid.clone()) {
            queue.push_back((pid.clone(), depth));
        }
    }
}

pub(super) fn expand_comment_thread_ids(
    master: &OoxmlPackage,
    src_comments_part: &OoxmlPart,
    initial_comment_ids: &BTreeSet<String>,
) -> BTreeSet<String> {
    if initial_comment_ids.is_empty() {
        return BTreeSet::new();
    }
    let (comment_to_paras, para_to_comments) = collect_comment_para_maps(src_comments_part);
    let para_adj = collect_comment_thread_edges(master, &para_to_comments);

    let mut expanded = initial_comment_ids.clone();
    let mut visited_paras = BTreeSet::new();
    let mut queue = VecDeque::new();
    for cid in initial_comment_ids {
        if let Some(pids) = comment_to_paras.get(cid) {
            enqueue_comment_paras(pids, 0, &mut visited_paras, &mut queue);
        }
    }

    let mut iters = 0usize;
    while iters < MAX_COMMENT_THREAD_ITERS
        && let Some((para_id, depth)) = queue.pop_front()
    {
        iters += 1;
        if let Some(cids) = para_to_comments.get(&para_id) {
            for cid in cids {
                if expanded.insert(cid.clone())
                    && depth < MAX_COMMENT_THREAD_DEPTH
                    && let Some(pids) = comment_to_paras.get(cid)
                {
                    enqueue_comment_paras(pids, depth + 1, &mut visited_paras, &mut queue);
                }
            }
        }
        if depth < MAX_COMMENT_THREAD_DEPTH
            && let Some(neighbors) = para_adj.get(&para_id)
        {
            enqueue_comment_paras(neighbors, depth + 1, &mut visited_paras, &mut queue);
        }
    }

    expanded
}

pub(super) fn extract_comments_from_master(
    master: &OoxmlPackage,
    out_pkg: &mut OoxmlPackage,
    comment_ids: &BTreeSet<String>,
    global_refs: &mut ExtractedRefs,
    bookmarks: &mut BookmarkAllocator,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<(), StoreError> {
    if comment_ids.is_empty() {
        return Ok(());
    }
    let Some(src_comments_id) =
        resolve_main_related_part_id(master, REL_TYPE_COMMENTS, "word/comments.xml")
    else {
        return Ok(());
    };
    let Some(src_comments_part) = master.part(&src_comments_id) else {
        return Ok(());
    };
    let expanded_comment_ids = expand_comment_thread_ids(master, src_comments_part, comment_ids);
    let selected_comments: Vec<&Arc<OoxmlElement>> = src_comments_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| {
            (e.kind == NodeKind::Comment || e.is_wml("comment"))
                && e.wml_attr("id")
                    .is_some_and(|id| expanded_comment_ids.contains(id))
        })
        .collect();
    if selected_comments.is_empty() {
        return Ok(());
    }

    let mut c_refs = ExtractedRefs::default();
    let mut para_ids = BTreeSet::new();
    for c in &selected_comments {
        collect_extracted_refs_from_elem(c, &mut c_refs, 0);
        collect_elem_para_ids(c, &mut para_ids, 0);
    }
    global_refs.num_ids.extend(c_refs.num_ids);
    global_refs.style_ids.extend(c_refs.style_ids);
    global_refs.bib_tags.extend(c_refs.bib_tags);

    let mut out_comments_part = ensure_comments_target_part(
        out_pkg,
        REL_TYPE_COMMENTS,
        "word/comments.xml",
        CONTENT_TYPE_COMMENTS,
        &src_comments_part.root,
    )?;
    let (_, extra_bindings) = merge_root_bindings(
        &mut out_comments_part,
        src_comments_part.root.namespace_bindings(),
    );
    let empty_ctx = ChapterRemapCtx::default();
    let comment_rid_map = copy_selected_owner_relationships(
        out_pkg,
        master,
        &src_comments_id,
        &out_comments_part.part_id,
        &c_refs.body_rids,
        &empty_ctx,
        bookmarks,
        copied_parts,
    )?;
    let comment_ctx = ChapterRemapCtx {
        rid_map: comment_rid_map,
        ..ChapterRemapCtx::default()
    };
    let builder = WmlBuilder::for_part(&out_comments_part);
    let mut alloc = NodeIdAllocator::from_part(&out_comments_part);
    let mut next_children = out_comments_part.root.children.to_vec();
    for c in selected_comments {
        let remapped = remap_cloned_element(c, &comment_ctx, &builder, &mut alloc, 0);
        let with_bindings = attach_missing_bindings(remapped, &extra_bindings);
        next_children.push(OoxmlNode::Element(with_bindings));
    }
    out_comments_part.root = out_comments_part.root.with_children(next_children);
    ensure_part(out_pkg, out_comments_part)?;

    if let Some(src_ext_id) = resolve_main_related_part_id(
        master,
        REL_TYPE_COMMENTS_EXTENDED,
        "word/commentsExtended.xml",
    ) && let Some(src_ext_part) = master.part(&src_ext_id)
    {
        let matched: Vec<&Arc<OoxmlElement>> = src_ext_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| {
                e.attributes.iter().any(|a| {
                    a.local_name.as_ref() == "paraId"
                        && para_ids.contains(&a.value.to_ascii_uppercase())
                })
            })
            .collect();
        if !matched.is_empty() {
            let mut out_ext = ensure_comments_target_part(
                out_pkg,
                REL_TYPE_COMMENTS_EXTENDED,
                "word/commentsExtended.xml",
                CONTENT_TYPE_COMMENTS_EXTENDED,
                &src_ext_part.root,
            )?;
            let (_, ext_bindings) =
                merge_root_bindings(&mut out_ext, src_ext_part.root.namespace_bindings());
            let b = WmlBuilder::for_part(&out_ext);
            let mut a = NodeIdAllocator::from_part(&out_ext);
            let mut kids = out_ext.root.children.to_vec();
            for m in matched {
                let adapted =
                    attach_missing_bindings(adapt_element_fresh(m, &b, &mut a), &ext_bindings);
                kids.push(OoxmlNode::Element(adapted));
            }
            out_ext.root = out_ext.root.with_children(kids);
            ensure_part(out_pkg, out_ext)?;
        }
    }

    let mut durable_ids = BTreeSet::new();
    if let Some(src_ids_id) =
        resolve_main_related_part_id(master, REL_TYPE_COMMENTS_IDS, "word/commentsIds.xml")
        && let Some(src_ids_part) = master.part(&src_ids_id)
    {
        let matched: Vec<&Arc<OoxmlElement>> = src_ids_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| {
                e.attributes.iter().any(|a| {
                    a.local_name.as_ref() == "paraId"
                        && para_ids.contains(&a.value.to_ascii_uppercase())
                })
            })
            .collect();
        if !matched.is_empty() {
            let mut out_ids = ensure_comments_target_part(
                out_pkg,
                REL_TYPE_COMMENTS_IDS,
                "word/commentsIds.xml",
                CONTENT_TYPE_COMMENTS_IDS,
                &src_ids_part.root,
            )?;
            let (_, ids_bindings) =
                merge_root_bindings(&mut out_ids, src_ids_part.root.namespace_bindings());
            let b = WmlBuilder::for_part(&out_ids);
            let mut a = NodeIdAllocator::from_part(&out_ids);
            let mut kids = out_ids.root.children.to_vec();
            for m in matched {
                for attr in &m.attributes {
                    if attr.local_name.as_ref() == "durableId" {
                        durable_ids.insert(attr.value.to_ascii_uppercase());
                    }
                }
                let adapted =
                    attach_missing_bindings(adapt_element_fresh(m, &b, &mut a), &ids_bindings);
                kids.push(OoxmlNode::Element(adapted));
            }
            out_ids.root = out_ids.root.with_children(kids);
            ensure_part(out_pkg, out_ids)?;
        }
    }

    if !durable_ids.is_empty()
        && let Some(src_cex_id) = resolve_main_related_part_id(
            master,
            REL_TYPE_COMMENTS_EXTENSIBLE,
            "word/commentsExtensible.xml",
        )
        && let Some(src_cex_part) = master.part(&src_cex_id)
    {
        let matched: Vec<&Arc<OoxmlElement>> = src_cex_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| {
                e.attributes.iter().any(|a| {
                    a.local_name.as_ref() == "durableId"
                        && durable_ids.contains(&a.value.to_ascii_uppercase())
                })
            })
            .collect();
        if !matched.is_empty() {
            let mut out_cex = ensure_comments_target_part(
                out_pkg,
                REL_TYPE_COMMENTS_EXTENSIBLE,
                "word/commentsExtensible.xml",
                CONTENT_TYPE_COMMENTS_EXTENSIBLE,
                &src_cex_part.root,
            )?;
            let (_, cex_bindings) =
                merge_root_bindings(&mut out_cex, src_cex_part.root.namespace_bindings());
            let b = WmlBuilder::for_part(&out_cex);
            let mut a = NodeIdAllocator::from_part(&out_cex);
            let mut kids = out_cex.root.children.to_vec();
            for m in matched {
                let adapted =
                    attach_missing_bindings(adapt_element_fresh(m, &b, &mut a), &cex_bindings);
                kids.push(OoxmlNode::Element(adapted));
            }
            out_cex.root = out_cex.root.with_children(kids);
            ensure_part(out_pkg, out_cex)?;
        }
    }

    Ok(())
}

pub(super) fn extract_numbering_from_master(
    master: &OoxmlPackage,
    out_pkg: &mut OoxmlPackage,
    num_ids: &BTreeSet<String>,
    bookmarks: &mut BookmarkAllocator,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<(), StoreError> {
    if num_ids.is_empty() {
        return Ok(());
    }
    let Some(src_num_id) = resolve_numbering_part_id(master) else {
        return Ok(());
    };
    let Some(src_num_part) = master.part(&src_num_id) else {
        return Ok(());
    };

    let selected_nums: Vec<&Arc<OoxmlElement>> = src_num_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("num") && e.wml_attr("numId").is_some_and(|id| num_ids.contains(id)))
        .collect();
    if selected_nums.is_empty() {
        return Ok(());
    }

    let mut abs_ids = BTreeSet::new();
    for num in &selected_nums {
        for child in &num.children {
            if let Some(ce) = child.as_element()
                && ce.is_wml("abstractNumId")
                && let Some(val) = ce.wml_attr("val")
            {
                abs_ids.insert(val.to_owned());
            }
        }
    }
    let selected_abs: Vec<&Arc<OoxmlElement>> = src_num_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| {
            e.is_wml("abstractNum")
                && e.wml_attr("abstractNumId")
                    .is_some_and(|id| abs_ids.contains(id))
        })
        .collect();

    let mut num_refs = ExtractedRefs::default();
    for abs in &selected_abs {
        collect_extracted_refs_from_elem(abs, &mut num_refs, 0);
    }

    let out_num_id = ensure_numbering_part(out_pkg)?;
    let mut out_num_part = out_pkg
        .part(&out_num_id)
        .ok_or_else(|| StoreError::MissingPart(out_num_id.clone()))?
        .clone();
    let empty_ctx = ChapterRemapCtx::default();
    let num_rid_map = copy_selected_owner_relationships(
        out_pkg,
        master,
        &src_num_id,
        &out_num_id,
        &num_refs.body_rids,
        &empty_ctx,
        bookmarks,
        copied_parts,
    )?;
    let num_ctx = ChapterRemapCtx {
        rid_map: num_rid_map,
        ..ChapterRemapCtx::default()
    };
    let builder = WmlBuilder::for_part(&out_num_part);
    let mut alloc = NodeIdAllocator::from_part(&out_num_part);

    let mut pending_abs: Vec<Arc<OoxmlElement>> = selected_abs
        .into_iter()
        .map(|abs| remap_cloned_element(abs, &num_ctx, &builder, &mut alloc, 0))
        .collect();
    let mut pending_nums: Vec<Arc<OoxmlElement>> = selected_nums
        .into_iter()
        .map(|num| remap_cloned_element(num, &num_ctx, &builder, &mut alloc, 0))
        .collect();

    for abs in pending_abs.drain(..) {
        if !pending_nums.is_empty() {
            let num = pending_nums.remove(0);
            out_num_part.root =
                insert_abstract_and_num_in_order(&out_num_part.root, Some(abs), num);
        } else {
            out_num_part.root = insert_abstract_only(&out_num_part.root, abs);
        }
    }
    for num in pending_nums {
        out_num_part.root = insert_abstract_and_num_in_order(&out_num_part.root, None, num);
    }
    ensure_part(out_pkg, out_num_part)?;
    Ok(())
}

pub(super) fn strip_nested_subdocs_from_elem(
    elem: &Arc<OoxmlElement>,
    depth: usize,
) -> Arc<OoxmlElement> {
    if depth > MAX_WALK_DEPTH {
        return Arc::clone(elem);
    }
    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if is_subdoc_elem(ce) {
            changed = true;
            continue;
        }
        let updated = strip_nested_subdocs_from_elem(ce, depth + 1);
        if !Arc::ptr_eq(&updated, ce) {
            changed = true;
        }
        next_children.push(OoxmlNode::Element(updated));
    }
    if changed {
        elem.with_children(next_children)
    } else {
        Arc::clone(elem)
    }
}

pub(super) fn record_move_marker(
    order: &mut Vec<String>,
    map: &mut BTreeMap<String, MoveRangeScan>,
    id: &str,
    is_start: bool,
) {
    if !map.contains_key(id) {
        order.push(id.to_owned());
    }
    let st = map.entry(id.to_owned()).or_default();
    if is_start {
        st.has_start = true;
        st.unclosed_start = true;
    } else if st.unclosed_start {
        st.unclosed_start = false;
    } else if !st.has_start {
        st.needs_prepend_start = true;
    }
}

pub(super) fn scan_review_markers_in_elem(
    elem: &OoxmlElement,
    tracker: &mut ReviewRangeTracker,
    depth: usize,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    if (elem.kind == NodeKind::CommentRangeStart || elem.is_wml("commentRangeStart"))
        && let Some(id) = elem.wml_attr("id")
    {
        if !tracker.comments.contains_key(id) {
            tracker.comment_order.push(id.to_owned());
        }
        let st = tracker.comments.entry(id.to_owned()).or_default();
        st.has_start = true;
        st.unclosed_start = true;
    } else if (elem.kind == NodeKind::CommentRangeEnd || elem.is_wml("commentRangeEnd"))
        && let Some(id) = elem.wml_attr("id")
    {
        if !tracker.comments.contains_key(id) {
            tracker.comment_order.push(id.to_owned());
        }
        let st = tracker.comments.entry(id.to_owned()).or_default();
        st.has_end = true;
        if st.unclosed_start {
            st.unclosed_start = false;
        } else if !st.has_start {
            st.needs_prepend_start = true;
        }
    } else if (elem.kind == NodeKind::CommentReference || elem.is_wml("commentReference"))
        && let Some(id) = elem.wml_attr("id")
    {
        if !tracker.comments.contains_key(id) {
            tracker.comment_order.push(id.to_owned());
        }
        let st = tracker.comments.entry(id.to_owned()).or_default();
        st.has_ref = true;
        if !st.has_start {
            st.needs_prepend_start = true;
        }
    } else if (elem.kind == NodeKind::MoveFromRangeStart || elem.is_wml("moveFromRangeStart"))
        && let Some(id) = elem.wml_attr("id")
    {
        record_move_marker(
            &mut tracker.move_from_order,
            &mut tracker.move_from,
            id,
            true,
        );
    } else if (elem.kind == NodeKind::MoveFromRangeEnd || elem.is_wml("moveFromRangeEnd"))
        && let Some(id) = elem.wml_attr("id")
    {
        record_move_marker(
            &mut tracker.move_from_order,
            &mut tracker.move_from,
            id,
            false,
        );
    } else if (elem.kind == NodeKind::MoveToRangeStart || elem.is_wml("moveToRangeStart"))
        && let Some(id) = elem.wml_attr("id")
    {
        record_move_marker(&mut tracker.move_to_order, &mut tracker.move_to, id, true);
    } else if (elem.kind == NodeKind::MoveToRangeEnd || elem.is_wml("moveToRangeEnd"))
        && let Some(id) = elem.wml_attr("id")
    {
        record_move_marker(&mut tracker.move_to_order, &mut tracker.move_to, id, false);
    }

    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            scan_review_markers_in_elem(ce, tracker, depth + 1);
        }
    }
}

pub(super) fn make_range_marker_node(
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    kind: NodeKind,
    local_name: &str,
    id: &str,
) -> OoxmlNode {
    let elem = builder.elem(
        alloc.alloc(),
        kind,
        local_name,
        vec![builder.attr("id", id)],
        Vec::new(),
    );
    OoxmlNode::Element(elem)
}

pub(super) fn balance_split_review_ranges(
    blocks: &mut Vec<Arc<OoxmlElement>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    if blocks.is_empty() {
        return;
    }
    let mut tracker = ReviewRangeTracker::default();
    for blk in blocks.iter() {
        scan_review_markers_in_elem(blk, &mut tracker, 0);
    }

    let mut prepend_nodes = Vec::new();
    for id in &tracker.comment_order {
        if let Some(st) = tracker.comments.get_mut(id)
            && st.needs_prepend_start
        {
            prepend_nodes.push(make_range_marker_node(
                builder,
                alloc,
                NodeKind::CommentRangeStart,
                "commentRangeStart",
                id,
            ));
            if !st.has_end {
                st.unclosed_start = true;
            }
        }
    }
    for id in &tracker.move_from_order {
        if tracker
            .move_from
            .get(id)
            .is_some_and(|s| s.needs_prepend_start)
        {
            prepend_nodes.push(make_range_marker_node(
                builder,
                alloc,
                NodeKind::MoveFromRangeStart,
                "moveFromRangeStart",
                id,
            ));
        }
    }
    for id in &tracker.move_to_order {
        if tracker
            .move_to
            .get(id)
            .is_some_and(|s| s.needs_prepend_start)
        {
            prepend_nodes.push(make_range_marker_node(
                builder,
                alloc,
                NodeKind::MoveToRangeStart,
                "moveToRangeStart",
                id,
            ));
        }
    }

    let mut append_nodes = Vec::new();
    for id in &tracker.comment_order {
        if let Some(st) = tracker.comments.get(id)
            && st.unclosed_start
        {
            append_nodes.push(make_range_marker_node(
                builder,
                alloc,
                NodeKind::CommentRangeEnd,
                "commentRangeEnd",
                id,
            ));
            if !st.has_ref {
                let ref_marker = make_range_marker_node(
                    builder,
                    alloc,
                    NodeKind::CommentReference,
                    "commentReference",
                    id,
                );
                let run = builder.elem(
                    alloc.alloc(),
                    NodeKind::Run,
                    "r",
                    Vec::new(),
                    vec![ref_marker],
                );
                append_nodes.push(OoxmlNode::Element(run));
            }
        }
    }
    for id in &tracker.move_from_order {
        if tracker.move_from.get(id).is_some_and(|s| s.unclosed_start) {
            append_nodes.push(make_range_marker_node(
                builder,
                alloc,
                NodeKind::MoveFromRangeEnd,
                "moveFromRangeEnd",
                id,
            ));
        }
    }
    for id in &tracker.move_to_order {
        if tracker.move_to.get(id).is_some_and(|s| s.unclosed_start) {
            append_nodes.push(make_range_marker_node(
                builder,
                alloc,
                NodeKind::MoveToRangeEnd,
                "moveToRangeEnd",
                id,
            ));
        }
    }

    if !prepend_nodes.is_empty() {
        let first_is_para = blocks
            .first()
            .is_some_and(|p| p.kind == NodeKind::Paragraph || p.is_wml("p"));
        if first_is_para {
            let first = &mut blocks[0];
            let ppr_after_idx = first
                .children
                .iter()
                .position(|c| {
                    c.kind() == Some(NodeKind::ParagraphProperties)
                        || c.as_element().is_some_and(|e| e.is_wml("pPr"))
                })
                .map_or(0, |i| i + 1);
            let mut next_children = Vec::with_capacity(first.children.len() + prepend_nodes.len());
            next_children.extend_from_slice(&first.children[..ppr_after_idx]);
            next_children.extend(prepend_nodes);
            next_children.extend_from_slice(&first.children[ppr_after_idx..]);
            *first = first.with_children(next_children);
        } else {
            let para = builder.elem(
                alloc.alloc(),
                NodeKind::Paragraph,
                "p",
                Vec::new(),
                prepend_nodes,
            );
            blocks.insert(0, para);
        }
    }

    if !append_nodes.is_empty() {
        let last_is_para = blocks
            .last()
            .is_some_and(|p| p.kind == NodeKind::Paragraph || p.is_wml("p"));
        if last_is_para {
            if let Some(last) = blocks.last_mut() {
                let mut next_children =
                    Vec::with_capacity(last.children.len() + append_nodes.len());
                next_children.extend(last.children.iter().cloned());
                next_children.extend(append_nodes);
                *last = last.with_children(next_children);
            }
        } else {
            let para = builder.elem(
                alloc.alloc(),
                NodeKind::Paragraph,
                "p",
                Vec::new(),
                append_nodes,
            );
            blocks.push(para);
        }
    }
}
