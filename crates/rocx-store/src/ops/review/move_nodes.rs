use super::{
    AppliedOpSummary, Arc, BTreeSet, CustomXmlResolveState, ImpactClass, MAX_REVIEW_DEPTH,
    MergeMode, MoveReplaceCtx, MoveTrackedRangeReq, NodeId, NodeIdAllocator, NodeKind,
    OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId, PartIndex, ResolveRevisionsCfg,
    RevisionMeta, RevisionSelection, StoreRejection, WmlBuilder, ancestor_sdt_lock,
    clone_subtree_fresh_ids, collect_subtree_ids, commit_part_to_package, convert_run_to_deleted,
    elem_utf16_len, find_element_indexed, find_tc_pr, find_tr_pr, is_inline_descent_wrapper,
    is_ins_or_moveto_wrapper, is_ppr, is_rpr, is_run_like, is_skipped_inline, is_story_xml_part,
    is_transparent_inline_wrapper, read_tracking_settings, replace_element_in_part,
    require_paragraph_editable_with_revisions, resolve_element_revisions, sdt_content_index,
    split_container_at_mode, split_paragraph_runs_at_tracked, subtree_has_locked_sdt,
    update_field_depth_run, validate_non_empty_xml,
};

pub(super) fn apply_accept_or_reject_revisions(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    revision_ids: &BTreeSet<String>,
    accept: bool,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if revision_ids.is_empty() {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::TextLocal,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }
    for id in revision_ids {
        validate_non_empty_xml("revision_id", id)?;
    }

    let story_part_ids: Vec<PartId> = pkg
        .parts()
        .values()
        .filter(|p| is_story_xml_part(p))
        .map(|p| p.part_id.clone())
        .collect();

    let mut touched_parts = Vec::new();
    for pid in story_part_ids {
        let Some(part) = pkg.part(&pid).cloned() else {
            continue;
        };
        let builder = WmlBuilder::for_part(&part);
        let mut local_alloc;
        let part_alloc = if &pid == target_part {
            &mut *alloc
        } else {
            local_alloc = NodeIdAllocator::from_part(&part);
            &mut local_alloc
        };
        let mut cx_state = CustomXmlResolveState::default();
        let out = resolve_element_revisions(
            &part.root,
            ResolveRevisionsCfg {
                target_ids: RevisionSelection::Ids(revision_ids),
                accept,
                merge_mode: MergeMode::Strict,
            },
            &mut cx_state,
            &builder,
            part_alloc,
        )?;
        if !out.changed {
            continue;
        }
        let next_root = out
            .nodes
            .into_iter()
            .find_map(|n| n.as_element().cloned())
            .ok_or_else(|| StoreRejection::InvalidOperation("missing story root".to_owned()))?;
        let updated_part = OoxmlPart {
            part_id: part.part_id.clone(),
            content_type: part.content_type.clone(),
            root: next_root,
        };
        if &pid == target_part {
            commit_part_to_package(pkg, index, updated_part);
        } else {
            Arc::make_mut(&mut pkg.parts).insert(pid.clone(), updated_part);
        }
        touched_parts.push(pid);
    }

    if !touched_parts.is_empty() {
        crate::ops::comments::prune_people_if_present(pkg, &mut touched_parts)?;
    }

    let impact = if touched_parts.iter().any(|p| p != target_part) {
        ImpactClass::Global
    } else if touched_parts.is_empty() {
        ImpactClass::TextLocal
    } else {
        ImpactClass::FlowStructural
    };

    Ok(AppliedOpSummary {
        impact,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(crate) fn accept_all_revisions_in_part(
    part: &OoxmlPart,
) -> Result<Option<OoxmlPart>, StoreRejection> {
    let builder = WmlBuilder::for_part(part);
    let mut alloc = NodeIdAllocator::from_part(part);
    let mut cx_state = CustomXmlResolveState::default();
    let out = resolve_element_revisions(
        &part.root,
        ResolveRevisionsCfg {
            target_ids: RevisionSelection::All,
            accept: true,
            merge_mode: MergeMode::StripUnmergeable,
        },
        &mut cx_state,
        &builder,
        &mut alloc,
    )?;
    if !out.changed {
        return Ok(None);
    }
    let next_root = out
        .nodes
        .into_iter()
        .find_map(|n| n.as_element().cloned())
        .ok_or_else(|| StoreRejection::InvalidOperation("missing part root".to_owned()))?;
    Ok(Some(OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: next_root,
    }))
}

pub(super) fn sequential_meta(base_id: i64, offset: i64, template: &RevisionMeta) -> RevisionMeta {
    RevisionMeta {
        rev_id: base_id.saturating_add(offset).to_string(),
        author: template.author.clone(),
        date: template.date.clone(),
    }
}

pub(super) fn collect_clean_runs_in_range(
    children: &[OoxmlNode],
    start: usize,
    end: usize,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Vec<Arc<OoxmlElement>> {
    let mut out = Vec::new();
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
        if len == 0 || c_end <= start || c_start >= end {
            continue;
        }
        if is_run_like(ce) {
            let cloned = clone_subtree_fresh_ids(ce, alloc);
            collect_subtree_ids(&cloned, created);
            out.push(cloned);
            continue;
        }
        let local_s = start.saturating_sub(c_start);
        let local_e = (end - c_start).min(len);
        if is_inline_descent_wrapper(ce) {
            out.extend(collect_clean_runs_in_range(
                &ce.children,
                local_s,
                local_e,
                alloc,
                created,
            ));
        } else if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
            && let Some(idx) = sdt_content_index(ce)
            && let Some(content) = ce.children[idx].as_element()
        {
            out.extend(collect_clean_runs_in_range(
                &content.children,
                local_s,
                local_e,
                alloc,
                created,
            ));
        }
    }
    out
}

pub(super) fn insert_nodes_into_children(
    children: &[OoxmlNode],
    offset: usize,
    nodes_to_insert: &[OoxmlNode],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    depth: usize,
) -> Result<(Vec<OoxmlNode>, bool), StoreRejection> {
    if depth > MAX_REVIEW_DEPTH {
        return Ok((children.to_vec(), false));
    }
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(children.len() + nodes_to_insert.len());
    let mut inserted = false;
    let mut field_depth = 0usize;
    let mut insert_pos = (offset == 0).then(|| {
        children
            .iter()
            .position(|n| n.as_element().is_none_or(|e| !is_ppr(e)))
            .unwrap_or(children.len())
    });

    for child in children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        if inserted || is_skipped_inline(ce) {
            out.push(child.clone());
            continue;
        }
        if is_ppr(ce) {
            out.push(child.clone());
            if offset == 0 && insert_pos.is_none_or(|i| i < out.len()) {
                insert_pos = Some(out.len());
            }
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;
        cursor = c_end;

        if is_run_like(ce) {
            update_field_depth_run(ce, &mut field_depth);
            if field_depth == 0 && offset == c_start && len > 0 {
                out.extend(nodes_to_insert.iter().cloned());
                out.push(child.clone());
                inserted = true;
            } else {
                out.push(child.clone());
                if field_depth == 0 && offset == c_end {
                    insert_pos = Some(out.len());
                }
            }
            continue;
        }

        if offset > c_start && offset < c_end {
            let local_offset = offset - c_start;
            if is_ins_or_moveto_wrapper(ce) {
                let (left, right) =
                    split_container_at_mode(ce, local_offset, true, builder, alloc)?;
                if let Some(l) = left {
                    out.push(OoxmlNode::Element(l));
                }
                out.extend(nodes_to_insert.iter().cloned());
                if let Some(r) = right {
                    out.push(OoxmlNode::Element(r));
                }
                inserted = true;
                continue;
            }
            if ce.kind == NodeKind::Hyperlink
                || ce.kind == NodeKind::FldSimple
                || is_transparent_inline_wrapper(ce)
            {
                let (nested, did) = insert_nodes_into_children(
                    &ce.children,
                    local_offset,
                    nodes_to_insert,
                    builder,
                    alloc,
                    depth + 1,
                )?;
                out.push(OoxmlNode::Element(ce.with_children(nested)));
                inserted = did;
                continue;
            }
            if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
                && field_depth == 0
                && let Some(idx) = sdt_content_index(ce)
                && let Some(content) = ce.children[idx].as_element()
            {
                let (nested, did) = insert_nodes_into_children(
                    &content.children,
                    local_offset,
                    nodes_to_insert,
                    builder,
                    alloc,
                    depth + 1,
                )?;
                let mut next_sdt = ce.children.to_vec();
                next_sdt[idx] = OoxmlNode::Element(content.with_children(nested));
                out.push(OoxmlNode::Element(ce.with_children(next_sdt)));
                inserted = did;
                continue;
            }
        }

        out.push(child.clone());
        if field_depth == 0 && offset == c_end {
            insert_pos = Some(out.len());
        }
    }

    if !inserted && (depth == 0 || offset <= cursor) {
        let pos = insert_pos.unwrap_or(out.len());
        for (i, n) in nodes_to_insert.iter().enumerate() {
            out.insert(pos + i, n.clone());
        }
        inserted = true;
    }
    Ok((out, inserted))
}

pub(super) fn replace_range_in_children_with_nodes(
    children: &[OoxmlNode],
    start: usize,
    end: usize,
    ctx: &mut MoveReplaceCtx<'_>,
) -> Vec<OoxmlNode> {
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(children.len() + ctx.replacement.len());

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
        if is_run_like(ce) {
            collect_subtree_ids(ce, ctx.deleted);
            if !ctx.inserted {
                out.extend(ctx.replacement.iter().cloned());
                ctx.inserted = true;
            }
            continue;
        }

        let local_s = start.saturating_sub(c_start);
        let local_e = (end - c_start).min(len);
        if is_ins_or_moveto_wrapper(ce)
            || ce.kind == NodeKind::Hyperlink
            || ce.kind == NodeKind::FldSimple
            || is_transparent_inline_wrapper(ce)
        {
            let nested = replace_range_in_children_with_nodes(&ce.children, local_s, local_e, ctx);
            let has_kept = nested
                .iter()
                .any(|n| n.as_element().is_some_and(|e| !is_rpr(e) && !is_ppr(e)));
            if has_kept || !is_ins_or_moveto_wrapper(ce) {
                out.push(OoxmlNode::Element(ce.with_children(nested)));
            } else {
                ctx.deleted.push(ce.id);
            }
        } else if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
            && let Some(idx) = sdt_content_index(ce)
            && let Some(content) = ce.children[idx].as_element()
        {
            let nested =
                replace_range_in_children_with_nodes(&content.children, local_s, local_e, ctx);
            let mut next_sdt = ce.children.to_vec();
            next_sdt[idx] = OoxmlNode::Element(content.with_children(nested));
            out.push(OoxmlNode::Element(ce.with_children(next_sdt)));
        } else {
            out.push(child.clone());
        }
    }
    out
}

pub(super) fn build_move_nodes(
    runs: &[Arc<OoxmlElement>],
    req: &MoveTrackedRangeReq<'_>,
    do_not_track_moves: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> (Vec<OoxmlNode>, Vec<OoxmlNode>) {
    let del_runs: Vec<OoxmlNode> = runs
        .iter()
        .map(|r| OoxmlNode::Element(convert_run_to_deleted(r, builder, alloc, created)))
        .collect();
    let ins_runs: Vec<OoxmlNode> = runs
        .iter()
        .map(|r| OoxmlNode::Element(Arc::clone(r)))
        .collect();

    if do_not_track_moves {
        let del_meta = sequential_meta(req.base_revision_id, 0, req.meta);
        let ins_meta = sequential_meta(req.base_revision_id, 1, req.meta);
        let del_id = alloc.alloc();
        let ins_id = alloc.alloc();
        created.push(del_id);
        created.push(ins_id);
        let del_elem = builder.elem(
            del_id,
            NodeKind::RevisionDelete,
            "del",
            del_meta.attrs(builder),
            del_runs,
        );
        let ins_elem = builder.elem(
            ins_id,
            NodeKind::RevisionInsert,
            "ins",
            ins_meta.attrs(builder),
            ins_runs,
        );
        return (
            vec![OoxmlNode::Element(del_elem)],
            vec![OoxmlNode::Element(ins_elem)],
        );
    }

    let mf_range_meta = sequential_meta(req.base_revision_id, 0, req.meta);
    let mf_meta = sequential_meta(req.base_revision_id, 1, req.meta);
    let mt_range_meta = sequential_meta(req.base_revision_id, 2, req.meta);
    let mt_meta = sequential_meta(req.base_revision_id, 3, req.meta);

    let mut mf_start_attrs = vec![
        builder.attr("id", mf_range_meta.rev_id.as_str()),
        builder.attr("name", req.move_name),
        builder.attr("author", mf_range_meta.author.as_str()),
    ];
    if !mf_range_meta.date.is_empty() {
        mf_start_attrs.push(builder.attr("date", mf_range_meta.date.as_str()));
    }
    let mut mt_start_attrs = vec![
        builder.attr("id", mt_range_meta.rev_id.as_str()),
        builder.attr("name", req.move_name),
        builder.attr("author", mt_range_meta.author.as_str()),
    ];
    if !mt_range_meta.date.is_empty() {
        mt_start_attrs.push(builder.attr("date", mt_range_meta.date.as_str()));
    }

    let mf_s_id = alloc.alloc();
    let mf_id = alloc.alloc();
    let mf_e_id = alloc.alloc();
    let mt_s_id = alloc.alloc();
    let mt_id = alloc.alloc();
    let mt_e_id = alloc.alloc();
    created.extend([mf_s_id, mf_id, mf_e_id, mt_s_id, mt_id, mt_e_id]);

    let mf_start = builder.elem(
        mf_s_id,
        NodeKind::MoveFromRangeStart,
        "moveFromRangeStart",
        mf_start_attrs,
        Vec::new(),
    );
    let mf_elem = builder.elem(
        mf_id,
        NodeKind::RevisionMoveFrom,
        "moveFrom",
        mf_meta.attrs(builder),
        del_runs,
    );
    let mf_end = builder.elem(
        mf_e_id,
        NodeKind::MoveFromRangeEnd,
        "moveFromRangeEnd",
        vec![builder.attr("id", mf_range_meta.rev_id.as_str())],
        Vec::new(),
    );

    let mt_start = builder.elem(
        mt_s_id,
        NodeKind::MoveToRangeStart,
        "moveToRangeStart",
        mt_start_attrs,
        Vec::new(),
    );
    let mt_elem = builder.elem(
        mt_id,
        NodeKind::RevisionMoveTo,
        "moveTo",
        mt_meta.attrs(builder),
        ins_runs,
    );
    let mt_end = builder.elem(
        mt_e_id,
        NodeKind::MoveToRangeEnd,
        "moveToRangeEnd",
        vec![builder.attr("id", mt_range_meta.rev_id.as_str())],
        Vec::new(),
    );

    (
        vec![
            OoxmlNode::Element(mf_start),
            OoxmlNode::Element(mf_elem),
            OoxmlNode::Element(mf_end),
        ],
        vec![
            OoxmlNode::Element(mt_start),
            OoxmlNode::Element(mt_elem),
            OoxmlNode::Element(mt_end),
        ],
    )
}

pub(super) fn apply_move_tracked_range(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    req: &MoveTrackedRangeReq<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if req.source_start >= req.source_end {
        return Err(StoreRejection::InvalidArgs(
            "MoveTrackedRange requires source_start < source_end".to_owned(),
        ));
    }
    validate_non_empty_xml("move_name", req.move_name)?;
    if req.source_paragraph_id == req.target_paragraph_id
        && req.target_offset > req.source_start
        && req.target_offset < req.source_end
    {
        return Err(StoreRejection::InvalidArgs(
            "cannot move range inside itself".to_owned(),
        ));
    }

    let part = pkg
        .part(req.part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let src_para = require_paragraph_editable_with_revisions(
        &part,
        index,
        req.source_paragraph_id,
        req.source_start,
        req.source_end,
        true,
        false,
    )?;
    let _ = require_paragraph_editable_with_revisions(
        &part,
        index,
        req.target_paragraph_id,
        req.target_offset,
        req.target_offset,
        true,
        false,
    )?;

    let builder = WmlBuilder::for_part(&part);
    let split_s = split_paragraph_runs_at_tracked(src_para, req.source_start, &builder, alloc)?;
    let split_both = split_paragraph_runs_at_tracked(&split_s, req.source_end, &builder, alloc)?;

    let mut created_nodes = Vec::new();
    let mut deleted_nodes = Vec::new();
    let runs = collect_clean_runs_in_range(
        &split_both.children,
        req.source_start,
        req.source_end,
        alloc,
        &mut created_nodes,
    );
    if runs.is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "MoveTrackedRange found no movable runs in source range".to_owned(),
        ));
    }

    let do_not_track_moves = read_tracking_settings(pkg).do_not_track_moves;
    let (from_nodes, to_nodes) = build_move_nodes(
        &runs,
        req,
        do_not_track_moves,
        &builder,
        alloc,
        &mut created_nodes,
    );

    let mut replace_ctx = MoveReplaceCtx {
        replacement: &from_nodes,
        inserted: false,
        deleted: &mut deleted_nodes,
    };
    let src_children = replace_range_in_children_with_nodes(
        &split_both.children,
        req.source_start,
        req.source_end,
        &mut replace_ctx,
    );
    let updated_src = split_both.with_children(src_children);
    let part_after_src =
        replace_element_in_part(&part, index, req.source_paragraph_id, updated_src)?;
    let index_after_src = PartIndex::build(&part_after_src);

    let adjusted_offset = if req.source_paragraph_id == req.target_paragraph_id
        && req.target_offset >= req.source_end
    {
        req.target_offset - (req.source_end - req.source_start)
    } else {
        req.target_offset
    };

    let dst_para = find_element_indexed(&part_after_src, &index_after_src, req.target_paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let split_dst = split_paragraph_runs_at_tracked(dst_para, adjusted_offset, &builder, alloc)?;
    let (dst_children, _) = insert_nodes_into_children(
        &split_dst.children,
        adjusted_offset,
        &to_nodes,
        &builder,
        alloc,
        0,
    )?;
    let updated_dst = split_dst.with_children(dst_children);
    let final_part = replace_element_in_part(
        &part_after_src,
        &index_after_src,
        req.target_paragraph_id,
        updated_dst,
    )?;
    commit_part_to_package(pkg, index, final_part);

    let mut dirty_nodes = vec![req.source_paragraph_id];
    if req.target_paragraph_id != req.source_paragraph_id {
        dirty_nodes.push(req.target_paragraph_id);
    }

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes,
        created_nodes,
        deleted_nodes,
        touched_parts: vec![req.part_id.clone()],
    })
}

pub(super) fn require_table_editable_for_tracked<'a>(
    part: &'a OoxmlPart,
    index: &PartIndex,
    table_id: NodeId,
    check_subtree_locks: bool,
) -> Result<&'a Arc<OoxmlElement>, StoreRejection> {
    let tbl = find_element_indexed(part, index, table_id).ok_or(StoreRejection::NodeNotFound)?;
    if tbl.kind != NodeKind::Table {
        return Err(StoreRejection::InvalidOperation(
            "target node is not a table".to_owned(),
        ));
    }
    let lock = ancestor_sdt_lock(part, index, table_id);
    if lock.content_locked
        || lock.data_bound
        || (check_subtree_locks && subtree_has_locked_sdt(tbl))
    {
        return Err(StoreRejection::ContentControlLocked);
    }
    Ok(tbl)
}

pub(super) fn row_is_tracked_deleted(tr: &OoxmlElement) -> bool {
    find_tr_pr(tr).is_some_and(|trpr| {
        trpr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| c.is_wml("del"))
    })
}

pub(super) fn cell_is_tracked_deleted(tc: &OoxmlElement) -> bool {
    find_tc_pr(tc).is_some_and(|tcpr| {
        tcpr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| c.is_wml("cellDel"))
    })
}

pub(super) fn wrap_paragraph_runs_in_rev(
    para: &Arc<OoxmlElement>,
    is_del: bool,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Arc<OoxmlElement> {
    let (rev_kind, rev_local) = if is_del {
        (NodeKind::RevisionDelete, "del")
    } else {
        (NodeKind::RevisionInsert, "ins")
    };
    let mut next_children = Vec::with_capacity(para.children.len());
    let mut pending = Vec::new();
    for child in &para.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if is_ppr(ce) {
            next_children.push(child.clone());
            continue;
        }
        if is_run_like(ce) {
            let mapped = if is_del {
                convert_run_to_deleted(ce, builder, alloc, created)
            } else {
                clone_subtree_fresh_ids(ce, alloc)
            };
            pending.push(mapped);
            continue;
        }
        if !pending.is_empty() {
            let rev_id = alloc.alloc();
            created.push(rev_id);
            let rev_children = pending.drain(..).map(OoxmlNode::Element).collect();
            next_children.push(OoxmlNode::Element(builder.elem(
                rev_id,
                rev_kind,
                rev_local,
                meta.attrs(builder),
                rev_children,
            )));
        }
        next_children.push(child.clone());
    }
    if !pending.is_empty() {
        let rev_id = alloc.alloc();
        created.push(rev_id);
        let rev_children = pending.drain(..).map(OoxmlNode::Element).collect();
        next_children.push(OoxmlNode::Element(builder.elem(
            rev_id,
            rev_kind,
            rev_local,
            meta.attrs(builder),
            rev_children,
        )));
    }
    para.with_children(next_children)
}

pub(super) fn convert_paragraph_runs_to_del(
    para: &Arc<OoxmlElement>,
    meta: &RevisionMeta,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Arc<OoxmlElement> {
    wrap_paragraph_runs_in_rev(para, true, meta, builder, alloc, created)
}
