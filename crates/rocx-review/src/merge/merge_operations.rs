use super::{
    Arc, BTreeMap, BTreeSet, BaseBlockStatus, BlockKind, ComparableBlock, DiffOp, EditSide,
    MAX_COMPARE_BLOCKS, MAX_DIFF_EDIT_STEPS, MergeConflictPolicy, MergeContext, MergeStoryParts,
    NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart, PartId,
    REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES, ReviewError, SideBlockPlan, SideBlocks, SourceSide,
    StoryEmitSink, WmlCtx, bounded_myers_diff, build_comparable_block, clone_fresh_ids,
    emit_merged_base_block, emit_side_deleted_block, emit_side_inserted_block, ensure_part,
    find_first_para_id_in_node, find_notes_part_id, index_notes_by_id, is_rsid_attr,
    is_separator_note, match_non_separator_note, merge_root_bindings, pair_hunk_indices,
    record_block_anchors,
};

pub(super) fn merge_matched_hf_stories(
    ctx: &mut MergeContext,
    ours_hf: &[(PartId, PartId)],
    theirs_hf: &[(PartId, PartId)],
) -> Result<(), ReviewError> {
    let ours_map: BTreeMap<PartId, PartId> = ours_hf.iter().cloned().collect();
    let theirs_map: BTreeMap<PartId, PartId> = theirs_hf.iter().cloned().collect();
    let mut base_hf_ids: BTreeSet<PartId> = ours_map.keys().cloned().collect();
    base_hf_ids.extend(theirs_map.keys().cloned());

    for base_pid in base_hf_ids {
        let ours_pid = ours_map.get(&base_pid).cloned();
        let theirs_pid = theirs_map.get(&base_pid).cloned();
        merge_flat_story_part(ctx, &base_pid, ours_pid.as_ref(), theirs_pid.as_ref())?;
    }
    Ok(())
}

pub(super) fn merge_flat_story_part(
    ctx: &mut MergeContext,
    base_pid: &PartId,
    ours_pid: Option<&PartId>,
    theirs_pid: Option<&PartId>,
) -> Result<(), ReviewError> {
    let Some(base_part) = ctx.out_pkg.part(base_pid).cloned() else {
        return Ok(());
    };
    let ours_part = ours_pid.and_then(|id| ctx.ours.rev_flat.part(id).cloned());
    let theirs_part = theirs_pid.and_then(|id| ctx.theirs.rev_flat.part(id).cloned());
    let base_blocks: Vec<Arc<OoxmlElement>> = base_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .cloned()
        .collect();
    let ours_blocks = ours_part.as_ref().map_or_else(
        || base_blocks.clone(),
        |p| collect_element_children(&p.root),
    );
    let theirs_blocks = theirs_part.as_ref().map_or_else(
        || base_blocks.clone(),
        |p| collect_element_children(&p.root),
    );

    let builder = WmlCtx::for_part(&base_part);
    let mut alloc = NodeIdAllocator::new();
    let ours_eff_pid = ours_pid.unwrap_or(base_pid);
    let theirs_eff_pid = theirs_pid.unwrap_or(base_pid);
    let story = MergeStoryParts {
        out_part: base_pid,
        ours_part: ours_eff_pid,
        theirs_part: theirs_eff_pid,
        builder: &builder,
    };
    let new_children = merge_block_slices(
        ctx,
        &base_blocks,
        &ours_blocks,
        &theirs_blocks,
        story,
        &mut alloc,
    )?;

    let mut merged_root = base_part.root.as_ref().clone();
    if let Some(op) = &ours_part {
        merged_root = merge_root_bindings(&merged_root, &op.root);
    }
    if let Some(tp) = &theirs_part {
        merged_root = merge_root_bindings(&merged_root, &tp.root);
    }
    let updated_root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        children: new_children.into_boxed_slice(),
        ..merged_root
    });
    ensure_part(
        &mut ctx.out_pkg,
        OoxmlPart {
            part_id: base_part.part_id,
            content_type: base_part.content_type,
            root: updated_root,
        },
    )?;
    Ok(())
}

pub(super) fn collect_element_children(elem: &OoxmlElement) -> Vec<Arc<OoxmlElement>> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .cloned()
        .collect()
}

pub(super) fn merge_matched_notes(ctx: &mut MergeContext) -> Result<(), ReviewError> {
    merge_notes_kind(ctx, REL_TYPE_FOOTNOTES, "word/footnotes.xml")?;
    merge_notes_kind(ctx, REL_TYPE_ENDNOTES, "word/endnotes.xml")?;
    Ok(())
}

pub(super) fn merge_notes_kind(
    ctx: &mut MergeContext,
    rel_type: &str,
    default_path: &str,
) -> Result<(), ReviewError> {
    let Some(base_pid) = find_notes_part_id(&ctx.out_pkg, rel_type, default_path) else {
        return Ok(());
    };
    let Some(base_part) = ctx.out_pkg.part(&base_pid).cloned() else {
        return Ok(());
    };
    let ours_pid = find_notes_part_id(&ctx.ours.rev_flat, rel_type, default_path);
    let theirs_pid = find_notes_part_id(&ctx.theirs.rev_flat, rel_type, default_path);
    let ours_part = ours_pid
        .as_ref()
        .and_then(|id| ctx.ours.rev_flat.part(id).cloned());
    let theirs_part = theirs_pid
        .as_ref()
        .and_then(|id| ctx.theirs.rev_flat.part(id).cloned());

    let ours_by_id = ours_part
        .as_ref()
        .map_or_else(BTreeMap::new, |p| index_notes_by_id(p).0);
    let theirs_by_id = theirs_part
        .as_ref()
        .map_or_else(BTreeMap::new, |p| index_notes_by_id(p).0);

    let builder = WmlCtx::for_part(&base_part);
    let mut alloc = NodeIdAllocator::new();
    let story = MergeStoryParts {
        out_part: &base_pid,
        ours_part: ours_pid.as_ref().unwrap_or(&base_pid),
        theirs_part: theirs_pid.as_ref().unwrap_or(&base_pid),
        builder: &builder,
    };

    let mut out_notes = Vec::with_capacity(base_part.root.children.len());
    for child in &base_part.root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::Note && !is_separator_note(ce) {
            let on = match_non_separator_note(ce, &ours_by_id);
            let tn = match_non_separator_note(ce, &theirs_by_id);
            let merged_note = merge_single_note(ctx, ce, on, tn, story, &mut alloc)?;
            out_notes.push(OoxmlNode::Element(merged_note));
        } else {
            out_notes.push(OoxmlNode::Element(clone_fresh_ids(ce, &mut alloc)));
        }
    }

    let mut merged_root = base_part.root.as_ref().clone();
    if let Some(op) = &ours_part {
        merged_root = merge_root_bindings(&merged_root, &op.root);
    }
    if let Some(tp) = &theirs_part {
        merged_root = merge_root_bindings(&merged_root, &tp.root);
    }
    let updated_root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        children: out_notes.into_boxed_slice(),
        ..merged_root
    });
    ensure_part(
        &mut ctx.out_pkg,
        OoxmlPart {
            part_id: base_part.part_id,
            content_type: base_part.content_type,
            root: updated_root,
        },
    )?;
    Ok(())
}

pub(super) fn merge_single_note(
    ctx: &mut MergeContext,
    base_note: &OoxmlElement,
    ours_note: Option<&Arc<OoxmlElement>>,
    theirs_note: Option<&Arc<OoxmlElement>>,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, ReviewError> {
    let base_blocks = collect_element_children(base_note);
    let ours_blocks =
        ours_note.map_or_else(|| base_blocks.clone(), |n| collect_element_children(n));
    let theirs_blocks =
        theirs_note.map_or_else(|| base_blocks.clone(), |n| collect_element_children(n));
    let merged_blocks = merge_block_slices(
        ctx,
        &base_blocks,
        &ours_blocks,
        &theirs_blocks,
        story,
        alloc,
    )?;
    let attrs: Vec<OoxmlAttribute> = base_note
        .attributes
        .iter()
        .filter(|a| !is_rsid_attr(a))
        .cloned()
        .collect();
    Ok(story.builder.elem(
        alloc.alloc(),
        NodeKind::Note,
        &base_note.local_name,
        attrs,
        merged_blocks,
    ))
}

pub(super) fn build_side_block_plan(
    base: &[ComparableBlock],
    side: &[ComparableBlock],
    ops: &[DiffOp],
) -> SideBlockPlan {
    let mut mapping = vec![BaseBlockStatus::Deleted; base.len()];
    let mut inserts = vec![Vec::new(); base.len() + 1];

    let mut idx = 0usize;
    while idx < ops.len() {
        if let DiffOp::Equal(bi, si) = ops[idx] {
            mapping[bi] = BaseBlockStatus::Unchanged(si);
            idx += 1;
            continue;
        }
        let mut orig_indices = Vec::new();
        let mut side_indices = Vec::new();
        while idx < ops.len() && !matches!(ops[idx], DiffOp::Equal(_, _)) {
            match ops[idx] {
                DiffOp::Delete(bi) => orig_indices.push(bi),
                DiffOp::Insert(si) => side_indices.push(si),
                DiffOp::Equal(_, _) => break,
            }
            idx += 1;
        }
        let orig_refs: Vec<&ComparableBlock> = orig_indices.iter().map(|&i| &base[i]).collect();
        let side_refs: Vec<&ComparableBlock> = side_indices.iter().map(|&j| &side[j]).collect();
        let tail_gap = orig_indices.last().map_or_else(
            || {
                ops[idx..]
                    .iter()
                    .find_map(|op| match *op {
                        DiffOp::Equal(bi, _) | DiffOp::Delete(bi) => Some(bi),
                        DiffOp::Insert(_) => None,
                    })
                    .unwrap_or(base.len())
            },
            |&last_b| last_b + 1,
        );

        let mut pending_inserts = Vec::new();
        for (oi, sj) in pair_hunk_indices(&orig_refs, &side_refs) {
            match (oi, sj) {
                (Some(o), Some(s)) => {
                    let b_idx = orig_indices[o];
                    if !pending_inserts.is_empty() {
                        inserts[b_idx].append(&mut pending_inserts);
                    }
                    mapping[b_idx] = BaseBlockStatus::Modified(side_indices[s]);
                }
                (Some(o), None) => {
                    let b_idx = orig_indices[o];
                    if !pending_inserts.is_empty() {
                        inserts[b_idx].append(&mut pending_inserts);
                    }
                    mapping[b_idx] = BaseBlockStatus::Deleted;
                }
                (None, Some(s)) => pending_inserts.push(side_indices[s]),
                (None, None) => {}
            }
        }
        if !pending_inserts.is_empty() {
            inserts[tail_gap].extend(pending_inserts);
        }
    }

    SideBlockPlan { mapping, inserts }
}

pub(super) fn merge_block_slices(
    ctx: &mut MergeContext,
    base_elems: &[Arc<OoxmlElement>],
    ours_elems: &[Arc<OoxmlElement>],
    theirs_elems: &[Arc<OoxmlElement>],
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    if base_elems.len() > MAX_COMPARE_BLOCKS
        || ours_elems.len() > MAX_COMPARE_BLOCKS
        || theirs_elems.len() > MAX_COMPARE_BLOCKS
    {
        return emit_three_way_fallback_blocks(
            ctx,
            base_elems,
            ours_elems,
            theirs_elems,
            story,
            alloc,
        );
    }

    let table_opaque = !ctx.opts.compare_tables;
    let base_fctx = ctx.base_fp_ctx(story.out_part);
    let ours_fctx = ctx.side_fp_ctx(EditSide::Ours, story.ours_part);
    let theirs_fctx = ctx.side_fp_ctx(EditSide::Theirs, story.theirs_part);

    let base_blocks: Vec<ComparableBlock> = base_elems
        .iter()
        .map(|e| build_comparable_block(e, table_opaque, base_fctx))
        .collect();
    let ours_blocks: Vec<ComparableBlock> = ours_elems
        .iter()
        .map(|e| build_comparable_block(e, table_opaque, ours_fctx))
        .collect();
    let theirs_blocks: Vec<ComparableBlock> = theirs_elems
        .iter()
        .map(|e| build_comparable_block(e, table_opaque, theirs_fctx))
        .collect();

    let base_fps: Vec<&str> = base_blocks.iter().map(|b| b.fingerprint.as_str()).collect();
    let ours_fps: Vec<&str> = ours_blocks.iter().map(|b| b.fingerprint.as_str()).collect();
    let theirs_fps: Vec<&str> = theirs_blocks
        .iter()
        .map(|b| b.fingerprint.as_str())
        .collect();

    let Some(ops_bo) = bounded_myers_diff(&base_fps, &ours_fps, MAX_DIFF_EDIT_STEPS) else {
        return emit_three_way_fallback_blocks(
            ctx,
            base_elems,
            ours_elems,
            theirs_elems,
            story,
            alloc,
        );
    };
    let Some(ops_bt) = bounded_myers_diff(&base_fps, &theirs_fps, MAX_DIFF_EDIT_STEPS) else {
        return emit_three_way_fallback_blocks(
            ctx,
            base_elems,
            ours_elems,
            theirs_elems,
            story,
            alloc,
        );
    };

    let ours_plan = build_side_block_plan(&base_blocks, &ours_blocks, &ops_bo);
    let theirs_plan = build_side_block_plan(&base_blocks, &theirs_blocks, &ops_bt);

    let mut out = Vec::new();
    let sides = SideBlocks {
        ours: &ours_blocks,
        theirs: &theirs_blocks,
    };
    let mut sink = StoryEmitSink {
        story,
        alloc,
        out: &mut out,
    };
    for b_idx in 0..=base_blocks.len() {
        emit_gap_inserts(
            ctx,
            &ours_plan.inserts[b_idx],
            &theirs_plan.inserts[b_idx],
            &sides,
            &mut sink,
        )?;
        if b_idx < base_blocks.len() {
            emit_merged_base_block(
                ctx,
                &base_blocks[b_idx],
                ours_plan.mapping[b_idx],
                theirs_plan.mapping[b_idx],
                &sides,
                &mut sink,
            )?;
        }
    }
    Ok(out)
}

pub(super) fn emit_three_way_fallback_blocks(
    ctx: &mut MergeContext,
    base_elems: &[Arc<OoxmlElement>],
    ours_elems: &[Arc<OoxmlElement>],
    theirs_elems: &[Arc<OoxmlElement>],
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    ctx.stats.conflict_count += 1;
    let mut out = Vec::new();
    match ctx.opts.conflict_policy {
        MergeConflictPolicy::PreferOurs => {
            for elem in base_elems {
                out.push(emit_side_deleted_block(
                    ctx,
                    EditSide::Ours,
                    elem,
                    story,
                    alloc,
                )?);
            }
            for elem in ours_elems {
                out.push(emit_side_inserted_block(
                    ctx,
                    EditSide::Ours,
                    elem,
                    story,
                    alloc,
                )?);
            }
        }
        MergeConflictPolicy::PreferTheirs => {
            for elem in base_elems {
                out.push(emit_side_deleted_block(
                    ctx,
                    EditSide::Theirs,
                    elem,
                    story,
                    alloc,
                )?);
            }
            for elem in theirs_elems {
                out.push(emit_side_inserted_block(
                    ctx,
                    EditSide::Theirs,
                    elem,
                    story,
                    alloc,
                )?);
            }
        }
        MergeConflictPolicy::KeepBothAsTracked => {
            for elem in base_elems {
                out.push(emit_side_deleted_block(
                    ctx,
                    EditSide::Ours,
                    elem,
                    story,
                    alloc,
                )?);
            }
            let mut first_para = None;
            for elem in ours_elems {
                let node = emit_side_inserted_block(ctx, EditSide::Ours, elem, story, alloc)?;
                if first_para.is_none() {
                    first_para = find_first_para_id_in_node(&node);
                }
                out.push(node);
            }
            for elem in theirs_elems {
                let node = emit_side_inserted_block(ctx, EditSide::Theirs, elem, story, alloc)?;
                if first_para.is_none() {
                    first_para = find_first_para_id_in_node(&node);
                }
                out.push(node);
            }
            if let Some(pid) = first_para {
                ctx.record_conflict_comment(story.out_part, pid, 0, 0);
            }
        }
    }
    Ok(out)
}

pub(super) fn emit_gap_inserts(
    ctx: &mut MergeContext,
    ours_ins: &[usize],
    theirs_ins: &[usize],
    sides: &SideBlocks<'_>,
    sink: &mut StoryEmitSink<'_>,
) -> Result<(), ReviewError> {
    if ours_ins.is_empty() && theirs_ins.is_empty() {
        return Ok(());
    }
    if theirs_ins.is_empty() {
        for &oi in ours_ins {
            emit_filtered_side_insert(
                ctx,
                EditSide::Ours,
                &sides.ours[oi],
                sink.story,
                sink.alloc,
                sink.out,
            )?;
        }
        return Ok(());
    }
    if ours_ins.is_empty() {
        for &ti in theirs_ins {
            emit_filtered_side_insert(
                ctx,
                EditSide::Theirs,
                &sides.theirs[ti],
                sink.story,
                sink.alloc,
                sink.out,
            )?;
        }
        return Ok(());
    }

    let ours_fps: Vec<&str> = ours_ins
        .iter()
        .map(|&oi| sides.ours[oi].fingerprint.as_str())
        .collect();
    let theirs_fps: Vec<&str> = theirs_ins
        .iter()
        .map(|&ti| sides.theirs[ti].fingerprint.as_str())
        .collect();
    let Some(ops) = bounded_myers_diff(&ours_fps, &theirs_fps, MAX_DIFF_EDIT_STEPS) else {
        return emit_gap_conflict_hunk(ctx, ours_ins, theirs_ins, sides, sink);
    };

    let mut idx = 0usize;
    while idx < ops.len() {
        if let DiffOp::Equal(oi_pos, ti_pos) = ops[idx] {
            let ob = &sides.ours[ours_ins[oi_pos]];
            let tb = &sides.theirs[theirs_ins[ti_pos]];
            let len_before = sink.out.len();
            emit_filtered_side_insert(ctx, EditSide::Ours, ob, sink.story, sink.alloc, sink.out)?;
            if let Some(node) = sink.out.get(len_before) {
                record_block_anchors(
                    ctx,
                    SourceSide::Theirs,
                    sink.story.theirs_part,
                    &tb.elem,
                    sink.story.out_part,
                    node,
                );
            }
            idx += 1;
            continue;
        }
        let mut o_hunk = Vec::new();
        let mut t_hunk = Vec::new();
        while idx < ops.len() && !matches!(ops[idx], DiffOp::Equal(_, _)) {
            match ops[idx] {
                DiffOp::Delete(oi_pos) => o_hunk.push(ours_ins[oi_pos]),
                DiffOp::Insert(ti_pos) => t_hunk.push(theirs_ins[ti_pos]),
                DiffOp::Equal(_, _) => break,
            }
            idx += 1;
        }
        emit_gap_conflict_hunk(ctx, &o_hunk, &t_hunk, sides, sink)?;
    }
    Ok(())
}

pub(super) fn emit_gap_conflict_hunk(
    ctx: &mut MergeContext,
    o_hunk: &[usize],
    t_hunk: &[usize],
    sides: &SideBlocks<'_>,
    sink: &mut StoryEmitSink<'_>,
) -> Result<(), ReviewError> {
    if t_hunk.is_empty() {
        for &oi in o_hunk {
            emit_filtered_side_insert(
                ctx,
                EditSide::Ours,
                &sides.ours[oi],
                sink.story,
                sink.alloc,
                sink.out,
            )?;
        }
        return Ok(());
    }
    if o_hunk.is_empty() {
        for &ti in t_hunk {
            emit_filtered_side_insert(
                ctx,
                EditSide::Theirs,
                &sides.theirs[ti],
                sink.story,
                sink.alloc,
                sink.out,
            )?;
        }
        return Ok(());
    }

    ctx.stats.conflict_count += 1;
    match ctx.opts.conflict_policy {
        MergeConflictPolicy::PreferOurs => {
            for &oi in o_hunk {
                emit_filtered_side_insert(
                    ctx,
                    EditSide::Ours,
                    &sides.ours[oi],
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
            }
        }
        MergeConflictPolicy::PreferTheirs => {
            for &ti in t_hunk {
                emit_filtered_side_insert(
                    ctx,
                    EditSide::Theirs,
                    &sides.theirs[ti],
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
            }
        }
        MergeConflictPolicy::KeepBothAsTracked => {
            let start_idx = sink.out.len();
            for &oi in o_hunk {
                emit_filtered_side_insert(
                    ctx,
                    EditSide::Ours,
                    &sides.ours[oi],
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
            }
            for &ti in t_hunk {
                emit_filtered_side_insert(
                    ctx,
                    EditSide::Theirs,
                    &sides.theirs[ti],
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
            }
            if let Some(pid) = sink.out[start_idx..]
                .iter()
                .find_map(find_first_para_id_in_node)
            {
                ctx.record_conflict_comment(sink.story.out_part, pid, 0, 0);
            }
        }
    }
    Ok(())
}

pub(super) fn emit_filtered_side_insert(
    ctx: &mut MergeContext,
    side: EditSide,
    block: &ComparableBlock,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
    out: &mut Vec<OoxmlNode>,
) -> Result<(), ReviewError> {
    if !ctx.opts.compare_tables && block.kind == BlockKind::Table {
        return Ok(());
    }
    let node = emit_side_inserted_block(ctx, side, &block.elem, story, alloc)?;
    let src_part = match side {
        EditSide::Ours => story.ours_part,
        EditSide::Theirs => story.theirs_part,
    };
    record_block_anchors(
        ctx,
        side.as_source(),
        src_part,
        &block.elem,
        story.out_part,
        &node,
    );
    out.push(node);
    Ok(())
}
