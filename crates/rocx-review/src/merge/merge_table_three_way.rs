use super::{
    Arc, BTreeSet, BaseBlockStatus, ComparableBlock, DiffOp, EditSide, EmitParaRunCtx,
    MAX_COMPARE_BLOCKS, MAX_DIFF_EDIT_STEPS, MergeConflictPolicy, MergeContext, MergeStoryParts,
    NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, ReviewError, SideBlockPlan, SideBlocks,
    SourceSide, StoryEmitSink, ThreeWayPropInput, bounded_myers_diff, build_diffed_tbl_grid,
    clean_prop_children, clone_fresh_ids, collect_clean_revised_prop_nodes, collect_row_pair_plan,
    emit_marked_side_row, emit_merged_base_row, emit_whole_block_replace_conflict,
    find_first_para_id_in_node, group_prop_nodes_by_key, merge_prop_container,
    ordered_grid_col_sigs, parse_table, prop_change_local, prop_container_kind,
    record_block_anchors, row_comparable, sort_prop_children, strip_rsid_attrs,
    table_grids_compatible,
};

pub(super) fn merge_both_changed_props(
    ctx: &mut MergeContext,
    input: &ThreeWayPropInput<'_>,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(Option<Arc<OoxmlElement>>, bool, bool), ReviewError> {
    let local = input.local;
    let base = input.base;
    let ours = input.ours;
    let theirs = input.theirs;
    let live_sect_pr = input.live_sect_pr.clone();
    let ignore_sect = local == "pPr";
    let kind = prop_container_kind(local);

    let mut dummy = NodeIdAllocator::new();
    let base_nodes = clean_prop_children(base, ignore_sect, &mut dummy);
    let ours_nodes = match ours {
        Some(el) => {
            let mut sync = ctx.sync_ctx(EditSide::Ours);
            collect_clean_revised_prop_nodes(
                el,
                ignore_sect,
                story.ours_part,
                story.out_part,
                story.builder,
                &mut sync,
                alloc,
            )?
        }
        None => Vec::new(),
    };
    let theirs_nodes = match theirs {
        Some(el) => {
            let mut sync = ctx.sync_ctx(EditSide::Theirs);
            collect_clean_revised_prop_nodes(
                el,
                ignore_sect,
                story.theirs_part,
                story.out_part,
                story.builder,
                &mut sync,
                alloc,
            )?
        }
        None => Vec::new(),
    };

    let base_map = group_prop_nodes_by_key(base_nodes, Some(ctx.base_fp_ctx(story.out_part)));
    let ours_map = group_prop_nodes_by_key(
        ours_nodes,
        Some(ctx.side_fp_ctx(EditSide::Ours, story.ours_part)),
    );
    let theirs_map = group_prop_nodes_by_key(
        theirs_nodes,
        Some(ctx.side_fp_ctx(EditSide::Theirs, story.theirs_part)),
    );

    let mut all_keys: BTreeSet<(String, String)> = base_map.keys().cloned().collect();
    all_keys.extend(ours_map.keys().cloned());
    all_keys.extend(theirs_map.keys().cloned());

    let mut live_nodes = Vec::new();
    let mut has_conflict = false;
    let mut ours_contributed = false;
    let mut theirs_contributed = false;
    let mut conflict_props: BTreeSet<String> = BTreeSet::new();

    for key in all_keys {
        let b_sigs = base_map.get(&key).map(|v| &v.1);
        let o_sigs = ours_map.get(&key).map(|v| &v.1);
        let t_sigs = theirs_map.get(&key).map(|v| &v.1);
        let o_chg = o_sigs != b_sigs;
        let t_chg = t_sigs != b_sigs;

        if !o_chg && !t_chg {
            if let Some((nodes, _)) = base_map.get(&key) {
                for n in nodes {
                    if let Some(el) = n.as_element() {
                        live_nodes.push(OoxmlNode::Element(clone_fresh_ids(el, alloc)));
                    }
                }
            }
        } else if !t_chg || (o_chg && o_sigs == t_sigs) {
            ours_contributed = true;
            if o_chg && t_chg {
                theirs_contributed = true;
            }
            if let Some((nodes, _)) = ours_map.get(&key) {
                live_nodes.extend(nodes.iter().cloned());
            }
        } else if !o_chg {
            theirs_contributed = true;
            if let Some((nodes, _)) = theirs_map.get(&key) {
                live_nodes.extend(nodes.iter().cloned());
            }
        } else {
            has_conflict = true;
            conflict_props.insert(key.1.clone());
            match ctx.opts.conflict_policy {
                MergeConflictPolicy::PreferTheirs => {
                    theirs_contributed = true;
                    if let Some((nodes, _)) = theirs_map.get(&key) {
                        live_nodes.extend(nodes.iter().cloned());
                    }
                }
                MergeConflictPolicy::PreferOurs => {
                    ours_contributed = true;
                    if let Some((nodes, _)) = ours_map.get(&key) {
                        live_nodes.extend(nodes.iter().cloned());
                    }
                }
                MergeConflictPolicy::KeepBothAsTracked => {
                    ours_contributed = true;
                    theirs_contributed = true;
                    if let Some((nodes, _)) = ours_map.get(&key) {
                        live_nodes.extend(nodes.iter().cloned());
                    }
                }
            }
        }
    }

    if has_conflict {
        ctx.stats.conflict_count += 1;
    }
    if let Some(sp) = live_sect_pr {
        live_nodes.push(OoxmlNode::Element(strip_rsid_attrs(&sp, alloc)));
    }

    let rev_id = ctx.alloc_rev_id()?;
    let author = match (ours_contributed, theirs_contributed) {
        (true, true) => format!(
            "{} & {}",
            ctx.author_for(EditSide::Ours),
            ctx.author_for(EditSide::Theirs)
        ),
        (false, true) => ctx.author_for(EditSide::Theirs).to_owned(),
        _ => ctx.author_for(EditSide::Ours).to_owned(),
    };
    let orig_snap = clean_prop_children(base, ignore_sect, alloc);
    let snap_container = story
        .builder
        .elem(alloc.alloc(), kind, local, Vec::new(), orig_snap);
    let attrs = story.builder.rev_attrs(&rev_id, &author, &ctx.date);
    let change_el = story.builder.generic_wml(
        alloc.alloc(),
        prop_change_local(local),
        attrs,
        vec![OoxmlNode::Element(snap_container)],
    );
    live_nodes.push(OoxmlNode::Element(change_el));

    let sorted = sort_prop_children(local, live_nodes);
    let container = (!sorted.is_empty()).then(|| {
        story
            .builder
            .elem(alloc.alloc(), kind, local, vec![], sorted)
    });
    let emit_conflict_comment =
        has_conflict && ctx.opts.conflict_policy == MergeConflictPolicy::KeepBothAsTracked;
    if emit_conflict_comment {
        ctx.pending_prop_conflict_props.extend(conflict_props);
    }
    Ok((container, true, emit_conflict_comment))
}

// ---------------------------------------------------------------------------
// 3-way table alignment & merge
// ---------------------------------------------------------------------------

pub(super) fn merge_table_three_way(
    ctx: &mut MergeContext,
    base_tbl: &OoxmlElement,
    ours_tbl: &OoxmlElement,
    theirs_tbl: &OoxmlElement,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    let base_p = parse_table(base_tbl);
    let ours_p = parse_table(ours_tbl);
    let theirs_p = parse_table(theirs_tbl);

    if base_p.rows.is_empty()
        || ours_p.rows.is_empty()
        || theirs_p.rows.is_empty()
        || base_p.rows.len() > MAX_COMPARE_BLOCKS
        || ours_p.rows.len() > MAX_COMPARE_BLOCKS
        || theirs_p.rows.len() > MAX_COMPARE_BLOCKS
    {
        let mut out = Vec::new();
        emit_whole_block_replace_conflict(
            ctx, base_tbl, ours_tbl, theirs_tbl, story, alloc, &mut out,
        )?;
        return Ok(out);
    }

    let base_fctx = ctx.base_fp_ctx(story.out_part);
    let ours_fctx = ctx.side_fp_ctx(EditSide::Ours, story.ours_part);
    let theirs_fctx = ctx.side_fp_ctx(EditSide::Theirs, story.theirs_part);

    let base_rows: Vec<ComparableBlock> = base_p
        .rows
        .iter()
        .map(|r| row_comparable(r, base_fctx))
        .collect();
    let ours_rows: Vec<ComparableBlock> = ours_p
        .rows
        .iter()
        .map(|r| row_comparable(r, ours_fctx))
        .collect();
    let theirs_rows: Vec<ComparableBlock> = theirs_p
        .rows
        .iter()
        .map(|r| row_comparable(r, theirs_fctx))
        .collect();

    let base_fps: Vec<&str> = base_rows.iter().map(|b| b.fingerprint.as_str()).collect();
    let ours_fps: Vec<&str> = ours_rows.iter().map(|b| b.fingerprint.as_str()).collect();
    let theirs_fps: Vec<&str> = theirs_rows.iter().map(|b| b.fingerprint.as_str()).collect();

    let Some(ops_bo) = bounded_myers_diff(&base_fps, &ours_fps, MAX_DIFF_EDIT_STEPS) else {
        let mut out = Vec::new();
        emit_whole_block_replace_conflict(
            ctx, base_tbl, ours_tbl, theirs_tbl, story, alloc, &mut out,
        )?;
        return Ok(out);
    };
    let Some(ops_bt) = bounded_myers_diff(&base_fps, &theirs_fps, MAX_DIFF_EDIT_STEPS) else {
        let mut out = Vec::new();
        emit_whole_block_replace_conflict(
            ctx, base_tbl, ours_tbl, theirs_tbl, story, alloc, &mut out,
        )?;
        return Ok(out);
    };

    let row_pairs_bo = collect_row_pair_plan(&ops_bo, &base_rows, &ours_rows);
    let row_pairs_bt = collect_row_pair_plan(&ops_bt, &base_rows, &theirs_rows);

    let compat_bo = table_grids_compatible(
        base_p.tbl_grid,
        ours_p.tbl_grid,
        &row_pairs_bo,
        &base_p.rows,
        &ours_p.rows,
    );
    let compat_bt = table_grids_compatible(
        base_p.tbl_grid,
        theirs_p.tbl_grid,
        &row_pairs_bt,
        &base_p.rows,
        &theirs_p.rows,
    );
    if !compat_bo || !compat_bt {
        let mut out = Vec::new();
        emit_whole_block_replace_conflict(
            ctx, base_tbl, ours_tbl, theirs_tbl, story, alloc, &mut out,
        )?;
        return Ok(out);
    }

    let ours_plan = build_row_plan(base_p.rows.len(), &row_pairs_bo);
    let theirs_plan = build_row_plan(base_p.rows.len(), &row_pairs_bt);

    let (new_tblpr, tblpr_chg, tblpr_conflict) = merge_prop_container(
        ctx,
        &ThreeWayPropInput {
            local: "tblPr",
            base: base_p.tbl_pr.map(Arc::as_ref),
            ours: ours_p.tbl_pr.map(Arc::as_ref),
            theirs: theirs_p.tbl_pr.map(Arc::as_ref),
            live_sect_pr: None,
        },
        story,
        alloc,
    )?;
    let (new_grid, grid_chg, grid_conflict) = merge_tbl_grid(
        ctx,
        base_p.tbl_grid,
        ours_p.tbl_grid,
        theirs_p.tbl_grid,
        story,
        alloc,
    )?;

    let mut tbl_children = Vec::new();
    if let Some(tp) = new_tblpr {
        tbl_children.push(OoxmlNode::Element(tp));
    }
    if let Some(g) = new_grid {
        tbl_children.push(OoxmlNode::Element(g));
    }

    let mut rows_changed = false;
    let row_sides = SideBlocks {
        ours: &ours_rows,
        theirs: &theirs_rows,
    };
    let mut sink = StoryEmitSink {
        story,
        alloc,
        out: &mut tbl_children,
    };
    for b_idx in 0..=base_rows.len() {
        rows_changed |= emit_table_gap_rows(
            ctx,
            &ours_plan.inserts[b_idx],
            &theirs_plan.inserts[b_idx],
            &row_sides,
            &mut sink,
        )?;
        if b_idx < base_rows.len() {
            rows_changed |= emit_merged_base_row(
                ctx,
                &base_rows[b_idx],
                ours_plan.mapping[b_idx],
                theirs_plan.mapping[b_idx],
                &row_sides,
                &mut sink,
            )?;
        }
    }

    if tblpr_chg || grid_chg || rows_changed {
        ctx.stats.modified_tables += 1;
    }
    let out_tbl = story.builder.elem(
        sink.alloc.alloc(),
        NodeKind::Table,
        "tbl",
        Vec::new(),
        tbl_children,
    );
    let out_node = OoxmlNode::Element(out_tbl);
    if (tblpr_conflict || grid_conflict)
        && let Some(pid) = find_first_para_id_in_node(&out_node)
    {
        ctx.record_prop_conflict_comment(story.out_part, pid, 0, 0);
    }
    Ok(vec![out_node])
}

pub(super) fn build_row_plan(
    base_len: usize,
    pairs: &[(Option<usize>, Option<usize>)],
) -> SideBlockPlan {
    let mut mapping = vec![BaseBlockStatus::Deleted; base_len];
    let mut inserts = vec![Vec::new(); base_len + 1];
    let mut pending = Vec::new();

    for &(oi, rj) in pairs {
        match (oi, rj) {
            (Some(b), Some(s)) => {
                if !pending.is_empty() {
                    inserts[b].append(&mut pending);
                }
                mapping[b] = BaseBlockStatus::Modified(s);
            }
            (Some(b), None) => {
                if !pending.is_empty() {
                    inserts[b].append(&mut pending);
                }
                mapping[b] = BaseBlockStatus::Deleted;
            }
            (None, Some(s)) => pending.push(s),
            (None, None) => {}
        }
    }
    if !pending.is_empty() {
        inserts[base_len].extend(pending);
    }
    SideBlockPlan { mapping, inserts }
}

pub(super) fn merge_tbl_grid(
    ctx: &mut MergeContext,
    base_grid: Option<&Arc<OoxmlElement>>,
    ours_grid: Option<&Arc<OoxmlElement>>,
    theirs_grid: Option<&Arc<OoxmlElement>>,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(Option<Arc<OoxmlElement>>, bool, bool), ReviewError> {
    let (Some(bg), Some(og), Some(tg)) = (base_grid, ours_grid, theirs_grid) else {
        return Ok((None, false, false));
    };
    let b_sigs = ordered_grid_col_sigs(bg);
    let o_sigs = ordered_grid_col_sigs(og);
    let t_sigs = ordered_grid_col_sigs(tg);
    let o_chg = o_sigs != b_sigs;
    let t_chg = t_sigs != b_sigs;

    if !ctx.opts.compare_formatting || (!o_chg && !t_chg) {
        let clean = clean_prop_children(Some(bg), false, alloc);
        return Ok((
            Some(
                story
                    .builder
                    .elem(alloc.alloc(), NodeKind::TableGrid, "tblGrid", vec![], clean),
            ),
            false,
            false,
        ));
    }
    if !t_chg || (o_chg && o_sigs == t_sigs) {
        let emit_ctx = EmitParaRunCtx {
            builder: story.builder,
            orig_part: story.out_part,
            rev_part: story.ours_part,
        };
        let (g, chg) = ctx.run_side_emit(EditSide::Ours, |sctx| {
            build_diffed_tbl_grid(base_grid, ours_grid, &emit_ctx, sctx, alloc)
        })?;
        return Ok((g, chg, false));
    }
    if !o_chg {
        let emit_ctx = EmitParaRunCtx {
            builder: story.builder,
            orig_part: story.out_part,
            rev_part: story.theirs_part,
        };
        let (g, chg) = ctx.run_side_emit(EditSide::Theirs, |sctx| {
            build_diffed_tbl_grid(base_grid, theirs_grid, &emit_ctx, sctx, alloc)
        })?;
        return Ok((g, chg, false));
    }

    ctx.stats.conflict_count += 1;
    let (win_side, win_grid, emit_comment) = match ctx.opts.conflict_policy {
        MergeConflictPolicy::PreferTheirs => (EditSide::Theirs, theirs_grid, false),
        MergeConflictPolicy::PreferOurs => (EditSide::Ours, ours_grid, false),
        MergeConflictPolicy::KeepBothAsTracked => (EditSide::Ours, ours_grid, true),
    };
    let rev_part = match win_side {
        EditSide::Ours => story.ours_part,
        EditSide::Theirs => story.theirs_part,
    };
    let emit_ctx = EmitParaRunCtx {
        builder: story.builder,
        orig_part: story.out_part,
        rev_part,
    };
    let (g, chg) = ctx.run_side_emit(win_side, |sctx| {
        build_diffed_tbl_grid(base_grid, win_grid, &emit_ctx, sctx, alloc)
    })?;
    Ok((g, chg, emit_comment))
}

pub(super) fn emit_table_gap_rows(
    ctx: &mut MergeContext,
    ours_ins: &[usize],
    theirs_ins: &[usize],
    sides: &SideBlocks<'_>,
    sink: &mut StoryEmitSink<'_>,
) -> Result<bool, ReviewError> {
    if ours_ins.is_empty() && theirs_ins.is_empty() {
        return Ok(false);
    }
    let mut changed = false;
    if theirs_ins.is_empty() {
        for &oi in ours_ins {
            emit_marked_side_row(
                ctx,
                EditSide::Ours,
                false,
                &sides.ours[oi].elem,
                sink.story,
                sink.alloc,
                sink.out,
            )?;
            changed = true;
        }
        return Ok(changed);
    }
    if ours_ins.is_empty() {
        for &ti in theirs_ins {
            emit_marked_side_row(
                ctx,
                EditSide::Theirs,
                false,
                &sides.theirs[ti].elem,
                sink.story,
                sink.alloc,
                sink.out,
            )?;
            changed = true;
        }
        return Ok(changed);
    }

    let ours_fps: Vec<&str> = ours_ins
        .iter()
        .map(|&oi| sides.ours[oi].fingerprint.as_str())
        .collect();
    let theirs_fps: Vec<&str> = theirs_ins
        .iter()
        .map(|&ti| sides.theirs[ti].fingerprint.as_str())
        .collect();
    if let Some(ops) = bounded_myers_diff(&ours_fps, &theirs_fps, MAX_DIFF_EDIT_STEPS) {
        let mut idx = 0usize;
        while idx < ops.len() {
            if let DiffOp::Equal(oi_pos, ti_pos) = ops[idx] {
                let row_node_idx = sink.out.len();
                emit_marked_side_row(
                    ctx,
                    EditSide::Ours,
                    false,
                    &sides.ours[ours_ins[oi_pos]].elem,
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
                if let Some(node) = sink.out.get(row_node_idx) {
                    record_block_anchors(
                        ctx,
                        SourceSide::Theirs,
                        sink.story.theirs_part,
                        &sides.theirs[theirs_ins[ti_pos]].elem,
                        sink.story.out_part,
                        node,
                    );
                }
                changed = true;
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
            changed |= emit_table_gap_conflict_hunk(ctx, &o_hunk, &t_hunk, sides, sink)?;
        }
    } else {
        changed |= emit_table_gap_conflict_hunk(ctx, ours_ins, theirs_ins, sides, sink)?;
    }
    Ok(changed)
}

pub(super) fn emit_table_gap_conflict_hunk(
    ctx: &mut MergeContext,
    o_hunk: &[usize],
    t_hunk: &[usize],
    sides: &SideBlocks<'_>,
    sink: &mut StoryEmitSink<'_>,
) -> Result<bool, ReviewError> {
    if t_hunk.is_empty() {
        for &oi in o_hunk {
            emit_marked_side_row(
                ctx,
                EditSide::Ours,
                false,
                &sides.ours[oi].elem,
                sink.story,
                sink.alloc,
                sink.out,
            )?;
        }
        return Ok(!o_hunk.is_empty());
    }
    if o_hunk.is_empty() {
        for &ti in t_hunk {
            emit_marked_side_row(
                ctx,
                EditSide::Theirs,
                false,
                &sides.theirs[ti].elem,
                sink.story,
                sink.alloc,
                sink.out,
            )?;
        }
        return Ok(!t_hunk.is_empty());
    }

    ctx.stats.conflict_count += 1;
    match ctx.opts.conflict_policy {
        MergeConflictPolicy::PreferOurs => {
            for &oi in o_hunk {
                emit_marked_side_row(
                    ctx,
                    EditSide::Ours,
                    false,
                    &sides.ours[oi].elem,
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
            }
        }
        MergeConflictPolicy::PreferTheirs => {
            for &ti in t_hunk {
                emit_marked_side_row(
                    ctx,
                    EditSide::Theirs,
                    false,
                    &sides.theirs[ti].elem,
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
            }
        }
        MergeConflictPolicy::KeepBothAsTracked => {
            let start_idx = sink.out.len();
            for &oi in o_hunk {
                emit_marked_side_row(
                    ctx,
                    EditSide::Ours,
                    false,
                    &sides.ours[oi].elem,
                    sink.story,
                    sink.alloc,
                    sink.out,
                )?;
            }
            for &ti in t_hunk {
                emit_marked_side_row(
                    ctx,
                    EditSide::Theirs,
                    false,
                    &sides.theirs[ti].elem,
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
    Ok(true)
}
