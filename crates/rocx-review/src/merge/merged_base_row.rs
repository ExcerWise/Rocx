use super::{
    Arc, AuthorIdentity, BTreeMap, BTreeSet, BaseBlockStatus, CommentEntry, CommentService,
    ComparableBlock, EditSide, EmitParaRunCtx, ExtractedCommentThread, MAX_AUTHOR_NAME_BYTES,
    MAX_MERGE_DEPTH, MergeConflictPolicy, MergeContext, MergeStoryParts, MergedThreadPlan, NodeId,
    NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, PartId, ResolvedThread,
    ReviewError, SideBlocks, SourceSide, StoryEmitSink, ThreadDedupKey, ThreeWayPropInput,
    TrackedAuthoringConfig, TreePackageStore, build_marked_row, clone_fresh_ids, diff_matched_row,
    find_element_in_part, find_first_para_id_in_node, is_inline_unit_atom,
    is_skipped_comment_anchor_elem, is_valid_xml_text, merge_block_slices, merge_prop_container,
    record_block_anchors, row_cells,
};

pub(super) fn emit_marked_side_row(
    ctx: &mut MergeContext,
    side: EditSide,
    deleted: bool,
    tr: &OoxmlElement,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
    tbl_children: &mut Vec<OoxmlNode>,
) -> Result<(), ReviewError> {
    let rev_part = match side {
        EditSide::Ours => story.ours_part,
        EditSide::Theirs => story.theirs_part,
    };
    let emit_ctx = EmitParaRunCtx {
        builder: story.builder,
        orig_part: story.out_part,
        rev_part,
    };
    let row = ctx.run_side_emit(side, |sctx| {
        build_marked_row(tr, deleted, &emit_ctx, sctx, alloc)
    })?;
    let node = OoxmlNode::Element(row);
    let (src_side, src_part) = if deleted {
        (SourceSide::Base, story.out_part)
    } else {
        (side.as_source(), rev_part)
    };
    record_block_anchors(ctx, src_side, src_part, tr, story.out_part, &node);
    tbl_children.push(node);
    Ok(())
}

pub(super) fn emit_merged_base_row(
    ctx: &mut MergeContext,
    base_row: &ComparableBlock,
    ours_status: BaseBlockStatus,
    theirs_status: BaseBlockStatus,
    sides: &SideBlocks<'_>,
    sink: &mut StoryEmitSink<'_>,
) -> Result<bool, ReviewError> {
    match (ours_status, theirs_status) {
        (BaseBlockStatus::Deleted, BaseBlockStatus::Deleted) => {
            emit_marked_side_row(
                ctx,
                EditSide::Ours,
                true,
                &base_row.elem,
                sink.story,
                sink.alloc,
                sink.out,
            )?;
            Ok(true)
        }
        (BaseBlockStatus::Deleted, BaseBlockStatus::Modified(ti)) => {
            if sides.theirs[ti].fingerprint == base_row.fingerprint {
                emit_marked_side_row(
                    ctx,
                    EditSide::Ours,
                    true,
                    &base_row.elem,
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
                return Ok(true);
            }
            emit_row_delete_vs_modify(
                ctx,
                EditSide::Ours,
                base_row,
                &sides.theirs[ti],
                sink.story,
                sink.alloc,
                sink.out,
            )
        }
        (BaseBlockStatus::Modified(oi), BaseBlockStatus::Deleted) => {
            if sides.ours[oi].fingerprint == base_row.fingerprint {
                emit_marked_side_row(
                    ctx,
                    EditSide::Theirs,
                    true,
                    &base_row.elem,
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
                return Ok(true);
            }
            emit_row_delete_vs_modify(
                ctx,
                EditSide::Theirs,
                base_row,
                &sides.ours[oi],
                sink.story,
                sink.alloc,
                sink.out,
            )
        }
        (BaseBlockStatus::Modified(oi), BaseBlockStatus::Modified(ti)) => {
            let o_row = &sides.ours[oi];
            let t_row = &sides.theirs[ti];
            let o_same = o_row.fingerprint == base_row.fingerprint;
            let t_same = t_row.fingerprint == base_row.fingerprint;
            if o_same && t_same {
                let node = OoxmlNode::Element(clone_fresh_ids(&base_row.elem, sink.alloc));
                record_block_anchors(
                    ctx,
                    SourceSide::Base,
                    sink.story.out_part,
                    &base_row.elem,
                    sink.story.out_part,
                    &node,
                );
                record_block_anchors(
                    ctx,
                    SourceSide::Ours,
                    sink.story.ours_part,
                    &o_row.elem,
                    sink.story.out_part,
                    &node,
                );
                record_block_anchors(
                    ctx,
                    SourceSide::Theirs,
                    sink.story.theirs_part,
                    &t_row.elem,
                    sink.story.out_part,
                    &node,
                );
                sink.out.push(node);
                return Ok(false);
            }
            if t_same || o_row.fingerprint == t_row.fingerprint {
                return emit_single_side_matched_row(
                    ctx,
                    EditSide::Ours,
                    &base_row.elem,
                    &o_row.elem,
                    sink.story,
                    sink.alloc,
                    sink.out,
                );
            }
            if o_same {
                return emit_single_side_matched_row(
                    ctx,
                    EditSide::Theirs,
                    &base_row.elem,
                    &t_row.elem,
                    sink.story,
                    sink.alloc,
                    sink.out,
                );
            }
            merge_both_modified_row(
                ctx,
                &base_row.elem,
                &o_row.elem,
                &t_row.elem,
                sink.story,
                sink.alloc,
                sink.out,
            )
        }
        _ => Ok(false),
    }
}

pub(super) fn emit_single_side_matched_row(
    ctx: &mut MergeContext,
    side: EditSide,
    base_tr: &OoxmlElement,
    side_tr: &OoxmlElement,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
    tbl_children: &mut Vec<OoxmlNode>,
) -> Result<bool, ReviewError> {
    let rev_part = match side {
        EditSide::Ours => story.ours_part,
        EditSide::Theirs => story.theirs_part,
    };
    let emit_ctx = EmitParaRunCtx {
        builder: story.builder,
        orig_part: story.out_part,
        rev_part,
    };
    let (nodes, chg, _) = ctx.run_side_emit(side, |sctx| {
        diff_matched_row(base_tr, side_tr, &emit_ctx, sctx, alloc)
    })?;
    for n in &nodes {
        record_block_anchors(
            ctx,
            SourceSide::Base,
            story.out_part,
            base_tr,
            story.out_part,
            n,
        );
        record_block_anchors(ctx, side.as_source(), rev_part, side_tr, story.out_part, n);
    }
    tbl_children.extend(nodes);
    Ok(chg)
}

pub(super) fn emit_row_delete_vs_modify(
    ctx: &mut MergeContext,
    deleted_by: EditSide,
    base_row: &ComparableBlock,
    mod_row: &ComparableBlock,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
    tbl_children: &mut Vec<OoxmlNode>,
) -> Result<bool, ReviewError> {
    let modified_by = match deleted_by {
        EditSide::Ours => EditSide::Theirs,
        EditSide::Theirs => EditSide::Ours,
    };
    ctx.stats.conflict_count += 1;
    match ctx.opts.conflict_policy {
        MergeConflictPolicy::PreferOurs => {
            if deleted_by == EditSide::Ours {
                emit_marked_side_row(
                    ctx,
                    EditSide::Ours,
                    true,
                    &base_row.elem,
                    story,
                    alloc,
                    tbl_children,
                )?;
                Ok(true)
            } else {
                emit_single_side_matched_row(
                    ctx,
                    EditSide::Ours,
                    &base_row.elem,
                    &mod_row.elem,
                    story,
                    alloc,
                    tbl_children,
                )
            }
        }
        MergeConflictPolicy::PreferTheirs => {
            if deleted_by == EditSide::Theirs {
                emit_marked_side_row(
                    ctx,
                    EditSide::Theirs,
                    true,
                    &base_row.elem,
                    story,
                    alloc,
                    tbl_children,
                )?;
                Ok(true)
            } else {
                emit_single_side_matched_row(
                    ctx,
                    EditSide::Theirs,
                    &base_row.elem,
                    &mod_row.elem,
                    story,
                    alloc,
                    tbl_children,
                )
            }
        }
        MergeConflictPolicy::KeepBothAsTracked => {
            let start_idx = tbl_children.len();
            if deleted_by == EditSide::Ours {
                emit_marked_side_row(
                    ctx,
                    EditSide::Ours,
                    true,
                    &base_row.elem,
                    story,
                    alloc,
                    tbl_children,
                )?;
                emit_marked_side_row(
                    ctx,
                    EditSide::Theirs,
                    false,
                    &mod_row.elem,
                    story,
                    alloc,
                    tbl_children,
                )?;
            } else {
                emit_marked_side_row(
                    ctx,
                    EditSide::Ours,
                    false,
                    &mod_row.elem,
                    story,
                    alloc,
                    tbl_children,
                )?;
                emit_marked_side_row(
                    ctx,
                    EditSide::Theirs,
                    true,
                    &base_row.elem,
                    story,
                    alloc,
                    tbl_children,
                )?;
            }
            if let Some(pid) = tbl_children[start_idx..]
                .iter()
                .find_map(find_first_para_id_in_node)
            {
                ctx.record_conflict_comment(story.out_part, pid, 0, 0);
            }
            let _ = modified_by;
            Ok(true)
        }
    }
}

pub(super) fn merge_both_modified_row(
    ctx: &mut MergeContext,
    base_tr: &OoxmlElement,
    ours_tr: &OoxmlElement,
    theirs_tr: &OoxmlElement,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
    tbl_children: &mut Vec<OoxmlNode>,
) -> Result<bool, ReviewError> {
    let base_cells = row_cells(base_tr);
    let ours_cells = row_cells(ours_tr);
    let theirs_cells = row_cells(theirs_tr);
    if base_cells.len() != ours_cells.len() || base_cells.len() != theirs_cells.len() {
        ctx.stats.conflict_count += 1;
        match ctx.opts.conflict_policy {
            MergeConflictPolicy::PreferOurs => {
                return emit_single_side_matched_row(
                    ctx,
                    EditSide::Ours,
                    base_tr,
                    ours_tr,
                    story,
                    alloc,
                    tbl_children,
                );
            }
            MergeConflictPolicy::PreferTheirs => {
                return emit_single_side_matched_row(
                    ctx,
                    EditSide::Theirs,
                    base_tr,
                    theirs_tr,
                    story,
                    alloc,
                    tbl_children,
                );
            }
            MergeConflictPolicy::KeepBothAsTracked => {
                let start_idx = tbl_children.len();
                emit_marked_side_row(
                    ctx,
                    EditSide::Ours,
                    true,
                    base_tr,
                    story,
                    alloc,
                    tbl_children,
                )?;
                emit_marked_side_row(
                    ctx,
                    EditSide::Ours,
                    false,
                    ours_tr,
                    story,
                    alloc,
                    tbl_children,
                )?;
                emit_marked_side_row(
                    ctx,
                    EditSide::Theirs,
                    false,
                    theirs_tr,
                    story,
                    alloc,
                    tbl_children,
                )?;
                if let Some(pid) = tbl_children[start_idx..]
                    .iter()
                    .find_map(find_first_para_id_in_node)
                {
                    ctx.record_conflict_comment(story.out_part, pid, 0, 0);
                }
                return Ok(true);
            }
        }
    }

    let (new_trpr, mut changed, trpr_conflict) = merge_prop_container(
        ctx,
        &ThreeWayPropInput {
            local: "trPr",
            base: find_child_wml(base_tr, "trPr"),
            ours: find_child_wml(ours_tr, "trPr"),
            theirs: find_child_wml(theirs_tr, "trPr"),
            live_sect_pr: None,
        },
        story,
        alloc,
    )?;

    let mut row_children = Vec::new();
    if let Some(trpr) = new_trpr {
        row_children.push(OoxmlNode::Element(trpr));
    }
    let row_conflict = trpr_conflict;
    for ((bc, oc), tc) in base_cells
        .iter()
        .zip(ours_cells.iter())
        .zip(theirs_cells.iter())
    {
        let (cell_el, cell_chg) = merge_matched_cell(ctx, bc, oc, tc, story, alloc)?;
        changed |= cell_chg;
        row_children.push(OoxmlNode::Element(cell_el));
    }
    let row_el = story.builder.elem(
        alloc.alloc(),
        NodeKind::TableRow,
        "tr",
        vec![],
        row_children,
    );
    let node = OoxmlNode::Element(row_el);
    if row_conflict && let Some(pid) = find_first_para_id_in_node(&node) {
        ctx.record_prop_conflict_comment(story.out_part, pid, 0, 0);
    }
    tbl_children.push(node);
    Ok(changed)
}

pub(super) fn find_child_wml<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
        .map(Arc::as_ref)
}

pub(super) fn merge_matched_cell(
    ctx: &mut MergeContext,
    base_tc: &OoxmlElement,
    ours_tc: &OoxmlElement,
    theirs_tc: &OoxmlElement,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(Arc<OoxmlElement>, bool), ReviewError> {
    let (new_tcpr, tcpr_chg, tcpr_conflict) = merge_prop_container(
        ctx,
        &ThreeWayPropInput {
            local: "tcPr",
            base: find_child_wml(base_tc, "tcPr"),
            ours: find_child_wml(ours_tc, "tcPr"),
            theirs: find_child_wml(theirs_tc, "tcPr"),
            live_sect_pr: None,
        },
        story,
        alloc,
    )?;

    let cell_blocks = |tc: &OoxmlElement| -> Vec<Arc<OoxmlElement>> {
        tc.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| !e.is_wml("tcPr"))
            .cloned()
            .collect()
    };
    let prev_stats = ctx.stats;
    let merged_blocks = merge_block_slices(
        ctx,
        &cell_blocks(base_tc),
        &cell_blocks(ours_tc),
        &cell_blocks(theirs_tc),
        story,
        alloc,
    )?;
    let blocks_chg = prev_stats != ctx.stats;

    let mut children = Vec::new();
    if let Some(tcpr) = new_tcpr {
        children.push(OoxmlNode::Element(tcpr));
    }
    children.extend(merged_blocks);
    let cell_el = story
        .builder
        .elem(alloc.alloc(), NodeKind::TableCell, "tc", vec![], children);
    if tcpr_conflict
        && let Some(pid) = find_first_para_id_in_node(&OoxmlNode::Element(Arc::clone(&cell_el)))
    {
        ctx.record_prop_conflict_comment(story.out_part, pid, 0, 0);
    }
    Ok((cell_el, tcpr_chg || blocks_chg))
}

pub(super) fn resolve_thread_to_out(
    ctx: &MergeContext,
    side: SourceSide,
    thread: &ExtractedCommentThread,
) -> Option<ResolvedThread> {
    let mapped_part = match side {
        SourceSide::Base => thread.part_id.clone(),
        SourceSide::Ours => ctx
            .ours
            .matched_hf_rev_to_out
            .get(&thread.part_id)
            .cloned()
            .unwrap_or_else(|| thread.part_id.clone()),
        SourceSide::Theirs => ctx
            .theirs
            .matched_hf_rev_to_out
            .get(&thread.part_id)
            .cloned()
            .unwrap_or_else(|| thread.part_id.clone()),
    };
    let (out_part, out_para) = ctx
        .anchor_map
        .get(&(side, thread.part_id.clone(), thread.para_node_id))
        .cloned()
        .or_else(|| {
            ctx.fallback_first_para
                .get(&mapped_part)
                .map(|&pid| (mapped_part.clone(), pid))
        })
        .or_else(|| {
            let main = ctx.out_pkg.main_part_id().clone();
            ctx.fallback_first_para.get(&main).map(|&pid| (main, pid))
        })?;
    let key = ThreadDedupKey {
        part_id: out_part,
        para_id: out_para,
        author: thread.root.author.clone(),
        text: normalize_comment_text(&thread.root.text),
    };
    Some(ResolvedThread {
        key,
        orig_para_id: thread.root.para_id.clone(),
        root: thread.root.clone(),
        replies: thread.replies.clone(),
        done: thread.done,
        start: thread.start,
        end: thread.end,
    })
}

pub(super) fn normalize_comment_text(raw: &str) -> String {
    raw.replace("\r\n", "\n").replace('\r', "\n")
}

pub(super) fn sanitize_comment_author(
    author: &str,
    initials: Option<&str>,
    fallback: &str,
) -> AuthorIdentity {
    let candidate = if author.trim().is_empty() || !is_valid_xml_text(author) {
        fallback
    } else {
        author
    };
    let clipped = clip_utf8_bytes(candidate, MAX_AUTHOR_NAME_BYTES);
    AuthorIdentity::new(clipped, initials)
        .or_else(|_| AuthorIdentity::new(clipped, None))
        .unwrap_or_else(|_| AuthorIdentity {
            name: fallback.to_owned(),
            initials: fallback.chars().take(1).collect(),
        })
}

pub(super) fn clip_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

pub(super) fn sanitize_comment_date(raw: Option<&str>, fallback: &str) -> Option<String> {
    raw.filter(|d| !d.trim().is_empty() && is_valid_xml_text(d) && !d.contains(['\n', '\r', '\t']))
        .map(str::to_owned)
        .or_else(|| Some(fallback.to_owned()))
}

pub(super) fn find_base_match(
    base_list: &[ResolvedThread],
    cand: &ResolvedThread,
) -> Option<usize> {
    base_list.iter().position(|b| {
        b.key == cand.key
            || (b.orig_para_id.is_some()
                && b.orig_para_id == cand.orig_para_id
                && b.key.part_id == cand.key.part_id
                && b.key.author == cand.key.author
                && b.key.text == cand.key.text)
    })
}

pub(super) fn clamp_anchor_range_for_para(
    para: &OoxmlElement,
    start: usize,
    end: usize,
) -> (usize, usize) {
    let mut utf16_units = Vec::new();
    collect_live_utf16_units(para, &mut utf16_units, 0);
    let max_len = utf16_units.len();
    let s = snap_off_surrogate(&utf16_units, start.min(max_len));
    let e = snap_off_surrogate(&utf16_units, end.min(max_len).max(s));
    (s, e)
}

pub(super) fn collect_live_utf16_units(elem: &OoxmlElement, units: &mut Vec<u16>, depth: usize) {
    if depth > MAX_MERGE_DEPTH || is_skipped_comment_anchor_elem(elem) {
        return;
    }
    if elem.kind == NodeKind::Text || elem.is_wml("t") {
        for t in elem.children.iter().filter_map(OoxmlNode::as_text) {
            units.extend(t.value.encode_utf16());
        }
        return;
    }
    if is_inline_unit_atom(elem) {
        units.push(0x0020);
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_live_utf16_units(ce, units, depth + 1);
        }
    }
}

pub(super) fn snap_off_surrogate(units: &[u16], pos: usize) -> usize {
    if pos > 0
        && pos < units.len()
        && (0xD800..=0xDBFF).contains(&units[pos - 1])
        && (0xDC00..=0xDFFF).contains(&units[pos])
    {
        pos - 1
    } else {
        pos
    }
}

pub(super) fn reply_sig(r: &CommentEntry) -> (String, String) {
    (r.author.clone(), normalize_comment_text(&r.text))
}

pub(super) fn build_merged_thread_plans(
    ctx: &MergeContext,
    base_comments: &[ExtractedCommentThread],
    ours_comments: &[ExtractedCommentThread],
    theirs_comments: &[ExtractedCommentThread],
) -> Vec<MergedThreadPlan> {
    let base_res: Vec<ResolvedThread> = base_comments
        .iter()
        .filter_map(|t| resolve_thread_to_out(ctx, SourceSide::Base, t))
        .collect();
    if !ctx.opts.merge_comments {
        return base_res
            .into_iter()
            .map(|thread| MergedThreadPlan {
                thread,
                added_count: 0,
            })
            .collect();
    }

    let ours_res: Vec<ResolvedThread> = ours_comments
        .iter()
        .filter_map(|t| resolve_thread_to_out(ctx, SourceSide::Ours, t))
        .collect();
    let theirs_res: Vec<ResolvedThread> = theirs_comments
        .iter()
        .filter_map(|t| resolve_thread_to_out(ctx, SourceSide::Theirs, t))
        .collect();

    let mut matched_ours_to_base: BTreeMap<usize, ResolvedThread> = BTreeMap::new();
    let mut new_ours = Vec::new();
    for ot in ours_res {
        if let Some(b_idx) = find_base_match(&base_res, &ot) {
            matched_ours_to_base.entry(b_idx).or_insert(ot);
        } else {
            new_ours.push(ot);
        }
    }

    let mut matched_theirs_to_base: BTreeMap<usize, ResolvedThread> = BTreeMap::new();
    let mut new_theirs = Vec::new();
    for tt in theirs_res {
        if let Some(b_idx) = find_base_match(&base_res, &tt) {
            matched_theirs_to_base.entry(b_idx).or_insert(tt);
        } else {
            new_theirs.push(tt);
        }
    }

    let mut plans = Vec::new();
    for (b_idx, bt) in base_res.into_iter().enumerate() {
        let om = matched_ours_to_base.remove(&b_idx);
        let tm = matched_theirs_to_base.remove(&b_idx);
        if let Some(plan) = merge_existing_base_thread(bt, om, tm, ctx.opts.conflict_policy) {
            plans.push(plan);
        }
    }

    let mut seen_new_keys: BTreeMap<ThreadDedupKey, usize> = BTreeMap::new();
    for ot in new_ours {
        if let Some(&pos) = seen_new_keys.get(&ot.key) {
            merge_duplicate_new_thread(&mut plans[pos], ot);
        } else {
            let pos = plans.len();
            seen_new_keys.insert(ot.key.clone(), pos);
            let added_count = 1 + ot.replies.len();
            plans.push(MergedThreadPlan {
                thread: ot,
                added_count,
            });
        }
    }
    for tt in new_theirs {
        if let Some(&pos) = seen_new_keys.get(&tt.key) {
            merge_duplicate_new_thread(&mut plans[pos], tt);
        } else {
            let pos = plans.len();
            seen_new_keys.insert(tt.key.clone(), pos);
            let added_count = 1 + tt.replies.len();
            plans.push(MergedThreadPlan {
                thread: tt,
                added_count,
            });
        }
    }
    plans
}

pub(super) fn thread_modified_against_base(base: &ResolvedThread, side: &ResolvedThread) -> bool {
    if side.done != base.done || side.replies.len() != base.replies.len() {
        return true;
    }
    let base_replies: BTreeSet<(String, String)> = base.replies.iter().map(reply_sig).collect();
    side.replies
        .iter()
        .any(|reply| !base_replies.contains(&reply_sig(reply)))
}

pub(super) fn keep_one_sided_base_thread(
    base: &ResolvedThread,
    kept: &ResolvedThread,
    keep_policy: MergeConflictPolicy,
    policy: MergeConflictPolicy,
) -> bool {
    policy == keep_policy
        || policy == MergeConflictPolicy::KeepBothAsTracked
        || thread_modified_against_base(base, kept)
}

pub(super) fn merge_existing_base_thread(
    mut bt: ResolvedThread,
    om: Option<ResolvedThread>,
    tm: Option<ResolvedThread>,
    policy: MergeConflictPolicy,
) -> Option<MergedThreadPlan> {
    let (o_t, t_t) = match (om, tm) {
        (None, None) => return None,
        (Some(o), None) => {
            if keep_one_sided_base_thread(&bt, &o, MergeConflictPolicy::PreferOurs, policy) {
                (Some(o), None)
            } else {
                return None;
            }
        }
        (None, Some(t)) => {
            if keep_one_sided_base_thread(&bt, &t, MergeConflictPolicy::PreferTheirs, policy) {
                (None, Some(t))
            } else {
                return None;
            }
        }
        (Some(o), Some(t)) => (Some(o), Some(t)),
    };

    let mut seen_replies: BTreeSet<(String, String)> = bt.replies.iter().map(reply_sig).collect();
    let mut added_count = 0usize;
    let mut done = bt.done;
    for side_t in [o_t, t_t].into_iter().flatten() {
        if side_t.done != bt.done {
            done = side_t.done;
        }
        for r in side_t.replies {
            if seen_replies.insert(reply_sig(&r)) {
                bt.replies.push(r);
                added_count += 1;
            }
        }
    }
    bt.done = done;
    Some(MergedThreadPlan {
        thread: bt,
        added_count,
    })
}

pub(super) fn merge_duplicate_new_thread(existing: &mut MergedThreadPlan, dup: ResolvedThread) {
    let mut seen: BTreeSet<(String, String)> =
        existing.thread.replies.iter().map(reply_sig).collect();
    for r in dup.replies {
        if seen.insert(reply_sig(&r)) {
            existing.thread.replies.push(r);
            existing.added_count += 1;
        }
    }
    existing.thread.done |= dup.done;
}

pub(super) fn apply_comments_and_conflicts(
    ctx: &mut MergeContext,
    base_comments: &[ExtractedCommentThread],
    ours_comments: &[ExtractedCommentThread],
    theirs_comments: &[ExtractedCommentThread],
) -> Result<usize, ReviewError> {
    let plans = build_merged_thread_plans(ctx, base_comments, ours_comments, theirs_comments);
    if plans.is_empty() && ctx.pending_conflicts.is_empty() {
        return Ok(0);
    }

    let conflict_text = ctx.conflict_comment_text();
    let conflict_cfg = TrackedAuthoringConfig {
        author: AuthorIdentity {
            name: "Merge".to_owned(),
            initials: "M".to_owned(),
        },
        date_override: Some(ctx.date.clone()),
    };

    let mut store = TreePackageStore::new(ctx.out_pkg.clone());
    let mut merged_count = 0usize;
    let mut seen_conflicts: BTreeSet<(PartId, NodeId, usize, usize)> = BTreeSet::new();

    for pending in &ctx.pending_conflicts {
        if !seen_conflicts.insert((
            pending.part_id.clone(),
            pending.para_id,
            pending.start,
            pending.end,
        )) {
            continue;
        }
        let Some((s, e)) = clamped_range_in_store(
            store.package(),
            &pending.part_id,
            pending.para_id,
            pending.start,
            pending.end,
        ) else {
            continue;
        };
        let text = pending.detail.as_deref().unwrap_or(&conflict_text);
        let _ = CommentService::create_comment(
            &mut store,
            &pending.part_id,
            pending.para_id,
            s,
            e,
            text,
            &conflict_cfg,
        )?;
    }

    for plan in plans {
        let Some((s, e)) = clamped_range_in_store(
            store.package(),
            &plan.thread.key.part_id,
            plan.thread.key.para_id,
            plan.thread.start,
            plan.thread.end,
        ) else {
            continue;
        };
        let root_cfg = TrackedAuthoringConfig {
            author: sanitize_comment_author(
                &plan.thread.root.author,
                plan.thread.root.initials.as_deref(),
                &ctx.ours_author,
            ),
            date_override: sanitize_comment_date(plan.thread.root.date.as_deref(), &ctx.date),
        };
        let root_text = normalize_comment_text(&plan.thread.root.text);
        let root_id = CommentService::create_comment(
            &mut store,
            &plan.thread.key.part_id,
            plan.thread.key.para_id,
            s,
            e,
            &root_text,
            &root_cfg,
        )?;
        for reply in &plan.thread.replies {
            let reply_cfg = TrackedAuthoringConfig {
                author: sanitize_comment_author(
                    &reply.author,
                    reply.initials.as_deref(),
                    &ctx.ours_author,
                ),
                date_override: sanitize_comment_date(reply.date.as_deref(), &ctx.date),
            };
            let reply_text = normalize_comment_text(&reply.text);
            let _ =
                CommentService::reply_to_comment(&mut store, &root_id, &reply_text, &reply_cfg)?;
        }
        if plan.thread.done {
            CommentService::set_thread_done(&mut store, &root_id, true)?;
        }
        merged_count += plan.added_count;
    }

    ctx.out_pkg = store.package().clone();
    Ok(merged_count)
}

pub(super) fn clamped_range_in_store(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    para_id: NodeId,
    start: usize,
    end: usize,
) -> Option<(usize, usize)> {
    let part = pkg.part(part_id)?;
    let para = find_element_in_part(part, para_id)?;
    if para.kind != NodeKind::Paragraph {
        return None;
    }
    Some(clamp_anchor_range_for_para(para, start, end))
}
