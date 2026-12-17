use super::{
    BaseBlockStatus, BlockKind, ComparableBlock, DiffOp, EditSide, EmitParaRunCtx,
    MergeConflictPolicy, MergeContext, MergeStoryParts, NodeId, NodeIdAllocator, NodeKind,
    OoxmlElement, OoxmlNode, PartId, ReviewError, SideBlocks, SourceSide, StoryEmitSink,
    TokenEditSpan, clone_fresh_ids, emit_matched_pair, merge_paragraph_three_way,
    merge_table_three_way, wrap_deleted_block, wrap_inserted_block,
};

pub(super) fn emit_merged_base_block(
    ctx: &mut MergeContext,
    base_blk: &ComparableBlock,
    ours_status: BaseBlockStatus,
    theirs_status: BaseBlockStatus,
    sides: &SideBlocks<'_>,
    sink: &mut StoryEmitSink<'_>,
) -> Result<(), ReviewError> {
    match (ours_status, theirs_status) {
        (BaseBlockStatus::Unchanged(oi), BaseBlockStatus::Unchanged(ti)) => {
            let cloned = clone_fresh_ids(&base_blk.elem, sink.alloc);
            let node = OoxmlNode::Element(cloned);
            record_block_anchors(
                ctx,
                SourceSide::Base,
                sink.story.out_part,
                &base_blk.elem,
                sink.story.out_part,
                &node,
            );
            record_block_anchors(
                ctx,
                SourceSide::Ours,
                sink.story.ours_part,
                &sides.ours[oi].elem,
                sink.story.out_part,
                &node,
            );
            record_block_anchors(
                ctx,
                SourceSide::Theirs,
                sink.story.theirs_part,
                &sides.theirs[ti].elem,
                sink.story.out_part,
                &node,
            );
            sink.out.push(node);
        }
        (BaseBlockStatus::Deleted, BaseBlockStatus::Unchanged(ti)) => {
            let node =
                emit_filtered_side_delete(ctx, EditSide::Ours, base_blk, sink.story, sink.alloc)?;
            record_block_anchors(
                ctx,
                SourceSide::Theirs,
                sink.story.theirs_part,
                &sides.theirs[ti].elem,
                sink.story.out_part,
                &node,
            );
            sink.out.push(node);
        }
        (BaseBlockStatus::Unchanged(oi), BaseBlockStatus::Deleted) => {
            let node =
                emit_filtered_side_delete(ctx, EditSide::Theirs, base_blk, sink.story, sink.alloc)?;
            record_block_anchors(
                ctx,
                SourceSide::Ours,
                sink.story.ours_part,
                &sides.ours[oi].elem,
                sink.story.out_part,
                &node,
            );
            sink.out.push(node);
        }
        (BaseBlockStatus::Deleted, BaseBlockStatus::Deleted) => {
            let node =
                emit_filtered_side_delete(ctx, EditSide::Ours, base_blk, sink.story, sink.alloc)?;
            sink.out.push(node);
        }
        (BaseBlockStatus::Modified(oi), BaseBlockStatus::Unchanged(ti)) => {
            let nodes = emit_single_side_matched(
                ctx,
                EditSide::Ours,
                base_blk,
                &sides.ours[oi],
                sink.story,
                sink.alloc,
            )?;
            for node in &nodes {
                record_block_anchors(
                    ctx,
                    SourceSide::Base,
                    sink.story.out_part,
                    &base_blk.elem,
                    sink.story.out_part,
                    node,
                );
                record_block_anchors(
                    ctx,
                    SourceSide::Ours,
                    sink.story.ours_part,
                    &sides.ours[oi].elem,
                    sink.story.out_part,
                    node,
                );
                record_block_anchors(
                    ctx,
                    SourceSide::Theirs,
                    sink.story.theirs_part,
                    &sides.theirs[ti].elem,
                    sink.story.out_part,
                    node,
                );
            }
            sink.out.extend(nodes);
        }
        (BaseBlockStatus::Unchanged(oi), BaseBlockStatus::Modified(ti)) => {
            let nodes = emit_single_side_matched(
                ctx,
                EditSide::Theirs,
                base_blk,
                &sides.theirs[ti],
                sink.story,
                sink.alloc,
            )?;
            for node in &nodes {
                record_block_anchors(
                    ctx,
                    SourceSide::Base,
                    sink.story.out_part,
                    &base_blk.elem,
                    sink.story.out_part,
                    node,
                );
                record_block_anchors(
                    ctx,
                    SourceSide::Ours,
                    sink.story.ours_part,
                    &sides.ours[oi].elem,
                    sink.story.out_part,
                    node,
                );
                record_block_anchors(
                    ctx,
                    SourceSide::Theirs,
                    sink.story.theirs_part,
                    &sides.theirs[ti].elem,
                    sink.story.out_part,
                    node,
                );
            }
            sink.out.extend(nodes);
        }
        (BaseBlockStatus::Deleted, BaseBlockStatus::Modified(ti)) => {
            emit_delete_vs_modify_conflict(
                ctx,
                EditSide::Ours,
                base_blk,
                &sides.theirs[ti],
                sink.story,
                sink.alloc,
                sink.out,
            )?;
        }
        (BaseBlockStatus::Modified(oi), BaseBlockStatus::Deleted) => {
            emit_delete_vs_modify_conflict(
                ctx,
                EditSide::Theirs,
                base_blk,
                &sides.ours[oi],
                sink.story,
                sink.alloc,
                sink.out,
            )?;
        }
        (BaseBlockStatus::Modified(oi), BaseBlockStatus::Modified(ti)) => {
            emit_both_modified_block(
                ctx,
                base_blk,
                &sides.ours[oi],
                &sides.theirs[ti],
                sink.story,
                sink.alloc,
                sink.out,
            )?;
        }
    }
    Ok(())
}

pub(super) fn emit_filtered_side_delete(
    ctx: &mut MergeContext,
    side: EditSide,
    base_blk: &ComparableBlock,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<OoxmlNode, ReviewError> {
    let node = if !ctx.opts.compare_tables && base_blk.kind == BlockKind::Table {
        OoxmlNode::Element(clone_fresh_ids(&base_blk.elem, alloc))
    } else {
        emit_side_deleted_block(ctx, side, &base_blk.elem, story, alloc)?
    };
    record_block_anchors(
        ctx,
        SourceSide::Base,
        story.out_part,
        &base_blk.elem,
        story.out_part,
        &node,
    );
    Ok(node)
}

pub(super) fn emit_single_side_matched(
    ctx: &mut MergeContext,
    side: EditSide,
    base_blk: &ComparableBlock,
    side_blk: &ComparableBlock,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    let rev_part = match side {
        EditSide::Ours => story.ours_part,
        EditSide::Theirs => story.theirs_part,
    };
    let emit_ctx = EmitParaRunCtx {
        builder: story.builder,
        orig_part: story.out_part,
        rev_part,
    };
    ctx.run_side_emit(side, |sctx| {
        emit_matched_pair(base_blk, side_blk, &emit_ctx, sctx, alloc)
    })
}

pub(super) fn emit_delete_vs_modify_conflict(
    ctx: &mut MergeContext,
    deleted_by: EditSide,
    base_blk: &ComparableBlock,
    mod_blk: &ComparableBlock,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
    out: &mut Vec<OoxmlNode>,
) -> Result<(), ReviewError> {
    let modified_by = match deleted_by {
        EditSide::Ours => EditSide::Theirs,
        EditSide::Theirs => EditSide::Ours,
    };
    if !ctx.opts.compare_tables && base_blk.kind == BlockKind::Table {
        out.push(OoxmlNode::Element(clone_fresh_ids(&base_blk.elem, alloc)));
        return Ok(());
    }
    ctx.stats.conflict_count += 1;
    let mod_part = match modified_by {
        EditSide::Ours => story.ours_part,
        EditSide::Theirs => story.theirs_part,
    };

    match ctx.opts.conflict_policy {
        MergeConflictPolicy::PreferOurs => {
            if deleted_by == EditSide::Ours {
                out.push(emit_filtered_side_delete(
                    ctx,
                    EditSide::Ours,
                    base_blk,
                    story,
                    alloc,
                )?);
            } else {
                let nodes =
                    emit_single_side_matched(ctx, EditSide::Ours, base_blk, mod_blk, story, alloc)?;
                for n in &nodes {
                    record_block_anchors(
                        ctx,
                        SourceSide::Base,
                        story.out_part,
                        &base_blk.elem,
                        story.out_part,
                        n,
                    );
                    record_block_anchors(
                        ctx,
                        SourceSide::Ours,
                        story.ours_part,
                        &mod_blk.elem,
                        story.out_part,
                        n,
                    );
                }
                out.extend(nodes);
            }
        }
        MergeConflictPolicy::PreferTheirs => {
            if deleted_by == EditSide::Theirs {
                out.push(emit_filtered_side_delete(
                    ctx,
                    EditSide::Theirs,
                    base_blk,
                    story,
                    alloc,
                )?);
            } else {
                let nodes = emit_single_side_matched(
                    ctx,
                    EditSide::Theirs,
                    base_blk,
                    mod_blk,
                    story,
                    alloc,
                )?;
                for n in &nodes {
                    record_block_anchors(
                        ctx,
                        SourceSide::Base,
                        story.out_part,
                        &base_blk.elem,
                        story.out_part,
                        n,
                    );
                    record_block_anchors(
                        ctx,
                        SourceSide::Theirs,
                        story.theirs_part,
                        &mod_blk.elem,
                        story.out_part,
                        n,
                    );
                }
                out.extend(nodes);
            }
        }
        MergeConflictPolicy::KeepBothAsTracked => {
            let del_node = emit_side_deleted_block(ctx, deleted_by, &base_blk.elem, story, alloc)?;
            let ins_node = emit_side_inserted_block(ctx, modified_by, &mod_blk.elem, story, alloc)?;
            record_block_anchors(
                ctx,
                SourceSide::Base,
                story.out_part,
                &base_blk.elem,
                story.out_part,
                &del_node,
            );
            record_block_anchors(
                ctx,
                modified_by.as_source(),
                mod_part,
                &mod_blk.elem,
                story.out_part,
                &ins_node,
            );
            let comment_para = find_first_para_id_in_node(&ins_node)
                .or_else(|| find_first_para_id_in_node(&del_node));
            if deleted_by == EditSide::Ours {
                out.push(del_node);
                out.push(ins_node);
            } else {
                out.push(ins_node);
                out.push(del_node);
            }
            if let Some(pid) = comment_para {
                ctx.record_conflict_comment(story.out_part, pid, 0, 0);
            }
        }
    }
    Ok(())
}

pub(super) fn emit_both_modified_block(
    ctx: &mut MergeContext,
    base_blk: &ComparableBlock,
    ours_blk: &ComparableBlock,
    theirs_blk: &ComparableBlock,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
    out: &mut Vec<OoxmlNode>,
) -> Result<(), ReviewError> {
    if ours_blk.fingerprint == theirs_blk.fingerprint {
        let nodes =
            emit_single_side_matched(ctx, EditSide::Ours, base_blk, ours_blk, story, alloc)?;
        for node in &nodes {
            record_block_anchors(
                ctx,
                SourceSide::Base,
                story.out_part,
                &base_blk.elem,
                story.out_part,
                node,
            );
            record_block_anchors(
                ctx,
                SourceSide::Ours,
                story.ours_part,
                &ours_blk.elem,
                story.out_part,
                node,
            );
            record_block_anchors(
                ctx,
                SourceSide::Theirs,
                story.theirs_part,
                &theirs_blk.elem,
                story.out_part,
                node,
            );
        }
        out.extend(nodes);
        return Ok(());
    }

    match (base_blk.kind, ours_blk.kind, theirs_blk.kind) {
        (BlockKind::Paragraph, BlockKind::Paragraph, BlockKind::Paragraph) => {
            let nodes = merge_paragraph_three_way(
                ctx,
                &base_blk.elem,
                &ours_blk.elem,
                &theirs_blk.elem,
                story,
                alloc,
            )?;
            for node in &nodes {
                record_block_anchors(
                    ctx,
                    SourceSide::Base,
                    story.out_part,
                    &base_blk.elem,
                    story.out_part,
                    node,
                );
                record_block_anchors(
                    ctx,
                    SourceSide::Ours,
                    story.ours_part,
                    &ours_blk.elem,
                    story.out_part,
                    node,
                );
                record_block_anchors(
                    ctx,
                    SourceSide::Theirs,
                    story.theirs_part,
                    &theirs_blk.elem,
                    story.out_part,
                    node,
                );
            }
            out.extend(nodes);
        }
        (BlockKind::Table, BlockKind::Table, BlockKind::Table) => {
            if !ctx.opts.compare_tables {
                let node = OoxmlNode::Element(clone_fresh_ids(&base_blk.elem, alloc));
                record_block_anchors(
                    ctx,
                    SourceSide::Base,
                    story.out_part,
                    &base_blk.elem,
                    story.out_part,
                    &node,
                );
                out.push(node);
                return Ok(());
            }
            let nodes = merge_table_three_way(
                ctx,
                &base_blk.elem,
                &ours_blk.elem,
                &theirs_blk.elem,
                story,
                alloc,
            )?;
            out.extend(nodes);
        }
        _ => {
            emit_whole_block_replace_conflict(
                ctx,
                &base_blk.elem,
                &ours_blk.elem,
                &theirs_blk.elem,
                story,
                alloc,
                out,
            )?;
        }
    }
    Ok(())
}

pub(super) fn emit_whole_block_replace_conflict(
    ctx: &mut MergeContext,
    base_el: &OoxmlElement,
    ours_el: &OoxmlElement,
    theirs_el: &OoxmlElement,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
    out: &mut Vec<OoxmlNode>,
) -> Result<(), ReviewError> {
    ctx.stats.conflict_count += 1;
    match ctx.opts.conflict_policy {
        MergeConflictPolicy::PreferOurs => {
            let del = emit_side_deleted_block(ctx, EditSide::Ours, base_el, story, alloc)?;
            let ins = emit_side_inserted_block(ctx, EditSide::Ours, ours_el, story, alloc)?;
            record_block_anchors(
                ctx,
                SourceSide::Base,
                story.out_part,
                base_el,
                story.out_part,
                &del,
            );
            record_block_anchors(
                ctx,
                SourceSide::Ours,
                story.ours_part,
                ours_el,
                story.out_part,
                &ins,
            );
            out.push(del);
            out.push(ins);
        }
        MergeConflictPolicy::PreferTheirs => {
            let del = emit_side_deleted_block(ctx, EditSide::Theirs, base_el, story, alloc)?;
            let ins = emit_side_inserted_block(ctx, EditSide::Theirs, theirs_el, story, alloc)?;
            record_block_anchors(
                ctx,
                SourceSide::Base,
                story.out_part,
                base_el,
                story.out_part,
                &del,
            );
            record_block_anchors(
                ctx,
                SourceSide::Theirs,
                story.theirs_part,
                theirs_el,
                story.out_part,
                &ins,
            );
            out.push(del);
            out.push(ins);
        }
        MergeConflictPolicy::KeepBothAsTracked => {
            let del = emit_side_deleted_block(ctx, EditSide::Ours, base_el, story, alloc)?;
            let ins_o = emit_side_inserted_block(ctx, EditSide::Ours, ours_el, story, alloc)?;
            let ins_t = emit_side_inserted_block(ctx, EditSide::Theirs, theirs_el, story, alloc)?;
            record_block_anchors(
                ctx,
                SourceSide::Base,
                story.out_part,
                base_el,
                story.out_part,
                &del,
            );
            record_block_anchors(
                ctx,
                SourceSide::Ours,
                story.ours_part,
                ours_el,
                story.out_part,
                &ins_o,
            );
            record_block_anchors(
                ctx,
                SourceSide::Theirs,
                story.theirs_part,
                theirs_el,
                story.out_part,
                &ins_t,
            );
            let comment_pid = find_first_para_id_in_node(&ins_o)
                .or_else(|| find_first_para_id_in_node(&ins_t))
                .or_else(|| find_first_para_id_in_node(&del));
            out.push(del);
            out.push(ins_o);
            out.push(ins_t);
            if let Some(pid) = comment_pid {
                ctx.record_conflict_comment(story.out_part, pid, 0, 0);
            }
        }
    }
    Ok(())
}

pub(super) fn emit_side_inserted_block(
    ctx: &mut MergeContext,
    side: EditSide,
    elem: &OoxmlElement,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<OoxmlNode, ReviewError> {
    let rev_part = match side {
        EditSide::Ours => story.ours_part,
        EditSide::Theirs => story.theirs_part,
    };
    let emit_ctx = EmitParaRunCtx {
        builder: story.builder,
        orig_part: story.out_part,
        rev_part,
    };
    ctx.run_side_emit(side, |sctx| {
        wrap_inserted_block(elem, &emit_ctx, sctx, alloc)
    })
}

pub(super) fn emit_side_deleted_block(
    ctx: &mut MergeContext,
    side: EditSide,
    elem: &OoxmlElement,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<OoxmlNode, ReviewError> {
    let rev_part = match side {
        EditSide::Ours => story.ours_part,
        EditSide::Theirs => story.theirs_part,
    };
    let emit_ctx = EmitParaRunCtx {
        builder: story.builder,
        orig_part: story.out_part,
        rev_part,
    };
    ctx.run_side_emit(side, |sctx| {
        wrap_deleted_block(elem, &emit_ctx, sctx, alloc)
    })
}

pub(super) fn record_block_anchors(
    ctx: &mut MergeContext,
    src_side: SourceSide,
    src_part: &PartId,
    src_elem: &OoxmlElement,
    dst_part: &PartId,
    dst_node: &OoxmlNode,
) {
    let mut src_paras = Vec::new();
    let mut dst_paras = Vec::new();
    collect_elem_para_ids(src_elem, &mut src_paras);
    if let Some(de) = dst_node.as_element() {
        collect_elem_para_ids(de, &mut dst_paras);
    }
    for (idx, sp) in src_paras.into_iter().enumerate() {
        if let Some(dp) = dst_paras.get(idx).or_else(|| dst_paras.first()).copied() {
            ctx.record_anchor(src_side, src_part, sp, dst_part, dp);
        }
    }
}

pub(super) fn collect_elem_para_ids(elem: &OoxmlElement, out: &mut Vec<NodeId>) {
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        out.push(elem.id);
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_elem_para_ids(ce, out);
        }
    }
}

pub(super) fn find_first_para_id_in_node(node: &OoxmlNode) -> Option<NodeId> {
    let el = node.as_element()?;
    let mut ids = Vec::new();
    collect_elem_para_ids(el, &mut ids);
    ids.into_iter().next()
}

pub(super) fn collect_token_edit_spans(ops: &[DiffOp]) -> Vec<TokenEditSpan> {
    let mut spans = Vec::new();
    let mut b_pos = 0usize;
    let mut s_pos = 0usize;
    let mut idx = 0usize;
    while idx < ops.len() {
        if let DiffOp::Equal(_, _) = ops[idx] {
            b_pos += 1;
            s_pos += 1;
            idx += 1;
            continue;
        }
        let b_start = b_pos;
        while idx < ops.len() && !matches!(ops[idx], DiffOp::Equal(_, _)) {
            match ops[idx] {
                DiffOp::Delete(_) => b_pos += 1,
                DiffOp::Insert(_) => s_pos += 1,
                DiffOp::Equal(_, _) => break,
            }
            idx += 1;
        }
        spans.push(TokenEditSpan {
            b_start,
            b_end: b_pos,
            side_end: s_pos,
        });
    }
    spans
}

pub(super) fn spans_overlap(a_start: usize, a_end: usize, b_start: usize, b_end: usize) -> bool {
    if a_start == a_end && b_start == b_end {
        a_start == b_start
    } else if a_start == a_end {
        b_start < a_start && a_start < b_end
    } else if b_start == b_end {
        a_start < b_start && b_start < a_end
    } else {
        a_start < b_end && b_start < a_end
    }
}

pub(super) fn advance_side_cursor_over_cluster(
    edits: &[TokenEditSpan],
    e_idx: &mut usize,
    s_cur: &mut usize,
    cb_start: usize,
    cb_end: usize,
) -> (usize, usize) {
    let start = *s_cur;
    let mut b_pos = cb_start;
    while *e_idx < edits.len() {
        let ed = edits[*e_idx];
        let in_cluster = if cb_start == cb_end {
            ed.b_start == cb_start && ed.b_end == cb_start
        } else {
            ed.b_start >= cb_start
                && ed.b_end <= cb_end
                && !(ed.b_start == cb_end && ed.b_end == cb_end)
        };
        if !in_cluster {
            break;
        }
        *s_cur += ed.b_start - b_pos;
        *s_cur = ed.side_end;
        b_pos = ed.b_end;
        *e_idx += 1;
    }
    *s_cur += cb_end - b_pos;
    (start, *s_cur)
}
