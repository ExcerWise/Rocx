use super::{
    Arc, BTreeSet, BlockKind, ComparableBlock, DiffOp, EmitParaRunCtx, FingerprintCtx,
    MAX_COMPARE_BLOCKS, MAX_DIFF_EDIT_STEPS, MAX_HUNK_DP_CELLS, MAX_RECURSION_DEPTH,
    NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, ParaDiffResult, ParsedTable, PropDiffInput,
    ReviewError, SideCompareCtx, bounded_myers_diff, build_diffed_prop_container,
    clean_prop_children, clone_fresh_ids, clone_orig_to_deleted, clone_revised_subtree,
    collect_clean_revised_prop_nodes, diff_paragraph, diff_table, elem_fingerprint_with_ctx,
    sort_prop_children,
};

pub(super) fn collect_block_text_tokens(
    elem: &OoxmlElement,
    out: &mut BTreeSet<String>,
    depth: usize,
) {
    if depth > MAX_RECURSION_DEPTH {
        return;
    }
    for child in &elem.children {
        match child {
            OoxmlNode::Text(t) => {
                for word in t.value.split_whitespace() {
                    if !word.is_empty() {
                        out.insert(word.to_owned());
                    }
                }
            }
            OoxmlNode::Element(ce) => collect_block_text_tokens(ce, out, depth + 1),
        }
    }
}

pub(crate) fn block_kind(elem: &OoxmlElement) -> BlockKind {
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        BlockKind::Paragraph
    } else if elem.kind == NodeKind::Table || elem.is_wml("tbl") {
        BlockKind::Table
    } else {
        BlockKind::Other
    }
}

pub(crate) fn build_comparable_block(
    elem: &Arc<OoxmlElement>,
    table_opaque: bool,
    fctx: FingerprintCtx<'_>,
) -> ComparableBlock {
    let kind = block_kind(elem);
    let fingerprint = if table_opaque && kind == BlockKind::Table {
        "__OPAQUE_TABLE__".to_owned()
    } else {
        elem_fingerprint_with_ctx(elem, 0, Some(fctx))
    };
    let mut text_tokens = BTreeSet::new();
    collect_block_text_tokens(elem, &mut text_tokens, 0);
    ComparableBlock {
        kind,
        fingerprint,
        text_tokens,
        elem: Arc::clone(elem),
    }
}

/// Wraps a whole inserted block (`<w:p>` or `<w:tbl>`) in a block-level `<w:ins>` (`NodeKind::Generic`),
/// matching the M7 `rocx-store` / `rocx-layout` block revision boundary.
pub(crate) fn wrap_inserted_block(
    elem: &OoxmlElement,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<OoxmlNode, ReviewError> {
    let mut sync = ctx.sync_ctx();
    let cloned = clone_revised_subtree(
        elem,
        emit_ctx.builder,
        &mut sync,
        emit_ctx.rev_part,
        emit_ctx.orig_part,
        alloc,
    )?;
    let rev_id = ctx.alloc_rev_id()?;
    ctx.stats.inserted_blocks += 1;
    let attrs = emit_ctx.builder.rev_attrs(&rev_id, ctx.author, ctx.date);
    let ins = emit_ctx.builder.generic_wml(
        alloc.alloc(),
        "ins",
        attrs,
        vec![OoxmlNode::Element(cloned)],
    );
    Ok(OoxmlNode::Element(ins))
}

/// Wraps a whole deleted block (`<w:p>` or `<w:tbl>`) in a block-level `<w:del>` (`NodeKind::Generic`),
/// matching the M7 `rocx-store` / `rocx-layout` block revision boundary.
pub(crate) fn wrap_deleted_block(
    elem: &OoxmlElement,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<OoxmlNode, ReviewError> {
    let deleted = clone_orig_to_deleted(elem, emit_ctx.builder, alloc);
    let rev_id = ctx.alloc_rev_id()?;
    ctx.stats.deleted_blocks += 1;
    let attrs = emit_ctx.builder.rev_attrs(&rev_id, ctx.author, ctx.date);
    let del = emit_ctx.builder.generic_wml(
        alloc.alloc(),
        "del",
        attrs,
        vec![OoxmlNode::Element(deleted)],
    );
    Ok(OoxmlNode::Element(del))
}

pub(super) fn hunk_pair_score(a: &ComparableBlock, b: &ComparableBlock) -> Option<usize> {
    if a.kind != b.kind || a.kind == BlockKind::Other {
        return None;
    }
    if a.text_tokens.is_empty() && b.text_tokens.is_empty() {
        return Some(1);
    }
    let shared = a.text_tokens.intersection(&b.text_tokens).count();
    (shared > 0).then_some(shared * 100 + 1)
}

pub(super) fn backtrack_hunk_dp(
    orig: &[&ComparableBlock],
    rev: &[&ComparableBlock],
    dp: &[Vec<usize>],
) -> Vec<(Option<usize>, Option<usize>)> {
    let m = orig.len();
    let n = rev.len();
    let mut pairs = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < m && j < n {
        if let Some(score) = hunk_pair_score(orig[i], rev[j])
            && dp[i][j] == dp[i + 1][j + 1].saturating_add(score)
        {
            pairs.push((Some(i), Some(j)));
            i += 1;
            j += 1;
        } else if dp[i + 1][j] >= dp[i][j + 1] {
            pairs.push((Some(i), None));
            i += 1;
        } else {
            pairs.push((None, Some(j)));
            j += 1;
        }
    }
    pairs.extend((i..m).map(|oi| (Some(oi), None)));
    pairs.extend((j..n).map(|rj| (None, Some(rj))));
    pairs
}

pub(crate) fn pair_hunk_indices(
    orig: &[&ComparableBlock],
    rev: &[&ComparableBlock],
) -> Vec<(Option<usize>, Option<usize>)> {
    let m = orig.len();
    let n = rev.len();
    if m == 0 {
        return (0..n).map(|j| (None, Some(j))).collect();
    }
    if n == 0 {
        return (0..m).map(|i| (Some(i), None)).collect();
    }
    if m == 1 && n == 1 && orig[0].kind == rev[0].kind && orig[0].kind != BlockKind::Other {
        return vec![(Some(0), Some(0))];
    }
    if m.saturating_mul(n) > MAX_HUNK_DP_CELLS {
        let mut out: Vec<(Option<usize>, Option<usize>)> =
            (0..m).map(|i| (Some(i), None)).collect();
        out.extend((0..n).map(|j| (None, Some(j))));
        return out;
    }

    let mut dp = vec![vec![0usize; n + 1]; m + 1];
    for i in (0..m).rev() {
        for j in (0..n).rev() {
            let best = dp[i + 1][j].max(dp[i][j + 1]);
            dp[i][j] = match hunk_pair_score(orig[i], rev[j]) {
                Some(score) => best.max(dp[i + 1][j + 1].saturating_add(score)),
                None => best,
            };
        }
    }
    backtrack_hunk_dp(orig, rev, &dp)
}

pub(crate) fn emit_matched_pair(
    orig: &ComparableBlock,
    rev: &ComparableBlock,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    match orig.kind {
        BlockKind::Paragraph => {
            match diff_paragraph(&orig.elem, &rev.elem, emit_ctx, ctx, alloc)? {
                ParaDiffResult::Unchanged(p) | ParaDiffResult::Modified(p) => {
                    Ok(vec![OoxmlNode::Element(p)])
                }
                ParaDiffResult::ReplaceWholeBlock => Ok(vec![
                    wrap_deleted_block(&orig.elem, emit_ctx, ctx, alloc)?,
                    wrap_inserted_block(&rev.elem, emit_ctx, ctx, alloc)?,
                ]),
                ParaDiffResult::FallbackWholeBlock => {
                    ctx.stats.fallback_whole_block_diffs += 1;
                    Ok(vec![
                        wrap_deleted_block(&orig.elem, emit_ctx, ctx, alloc)?,
                        wrap_inserted_block(&rev.elem, emit_ctx, ctx, alloc)?,
                    ])
                }
            }
        }
        BlockKind::Table => {
            if !ctx.compare_tables {
                return Ok(vec![OoxmlNode::Element(clone_fresh_ids(&orig.elem, alloc))]);
            }
            diff_table(&orig.elem, &rev.elem, emit_ctx, ctx, alloc)
        }
        BlockKind::Other => Ok(vec![
            wrap_deleted_block(&orig.elem, emit_ctx, ctx, alloc)?,
            wrap_inserted_block(&rev.elem, emit_ctx, ctx, alloc)?,
        ]),
    }
}

pub(super) fn emit_fallback_middle(
    orig_slice: &[Arc<OoxmlElement>],
    rev_slice: &[Arc<OoxmlElement>],
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
    out: &mut Vec<OoxmlNode>,
) -> Result<(), ReviewError> {
    ctx.stats.fallback_whole_block_diffs += 1;
    for elem in orig_slice {
        if !ctx.compare_tables && block_kind(elem) == BlockKind::Table {
            out.push(OoxmlNode::Element(clone_fresh_ids(elem, alloc)));
        } else {
            out.push(wrap_deleted_block(elem, emit_ctx, ctx, alloc)?);
        }
    }
    if ctx.compare_tables {
        for elem in rev_slice {
            out.push(wrap_inserted_block(elem, emit_ctx, ctx, alloc)?);
        }
    } else {
        for elem in rev_slice {
            if block_kind(elem) != BlockKind::Table {
                out.push(wrap_inserted_block(elem, emit_ctx, ctx, alloc)?);
            }
        }
    }
    Ok(())
}

pub(crate) fn align_block_slices(
    orig_elems: &[Arc<OoxmlElement>],
    rev_elems: &[Arc<OoxmlElement>],
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    if orig_elems.len() > MAX_COMPARE_BLOCKS || rev_elems.len() > MAX_COMPARE_BLOCKS {
        let mut out = Vec::new();
        emit_fallback_middle(orig_elems, rev_elems, emit_ctx, ctx, alloc, &mut out)?;
        return Ok(out);
    }

    let table_opaque = !ctx.compare_tables;
    let orig_fctx = ctx.orig_fp_ctx(emit_ctx.orig_part);
    let rev_fctx = ctx.rev_fp_ctx(emit_ctx.rev_part);
    let orig_blocks: Vec<ComparableBlock> = orig_elems
        .iter()
        .map(|e| build_comparable_block(e, table_opaque, orig_fctx))
        .collect();
    let rev_blocks: Vec<ComparableBlock> = rev_elems
        .iter()
        .map(|e| build_comparable_block(e, table_opaque, rev_fctx))
        .collect();

    let orig_fps: Vec<&str> = orig_blocks.iter().map(|b| b.fingerprint.as_str()).collect();
    let rev_fps: Vec<&str> = rev_blocks.iter().map(|b| b.fingerprint.as_str()).collect();
    let Some(ops) = bounded_myers_diff(&orig_fps, &rev_fps, MAX_DIFF_EDIT_STEPS) else {
        let mut out = Vec::new();
        emit_fallback_middle(orig_elems, rev_elems, emit_ctx, ctx, alloc, &mut out)?;
        return Ok(out);
    };

    let mut out = Vec::new();
    let mut idx = 0usize;
    while idx < ops.len() {
        if let DiffOp::Equal(i, _) = ops[idx] {
            out.push(OoxmlNode::Element(clone_fresh_ids(
                &orig_blocks[i].elem,
                alloc,
            )));
            idx += 1;
            continue;
        }
        let mut orig_hunk: Vec<&ComparableBlock> = Vec::new();
        let mut rev_hunk: Vec<&ComparableBlock> = Vec::new();
        while idx < ops.len() && !matches!(ops[idx], DiffOp::Equal(_, _)) {
            match ops[idx] {
                DiffOp::Delete(i) => orig_hunk.push(&orig_blocks[i]),
                DiffOp::Insert(j) => rev_hunk.push(&rev_blocks[j]),
                DiffOp::Equal(_, _) => break,
            }
            idx += 1;
        }
        emit_aligned_hunk(&orig_hunk, &rev_hunk, emit_ctx, ctx, alloc, &mut out)?;
    }
    Ok(out)
}

pub(super) fn emit_aligned_hunk(
    orig_hunk: &[&ComparableBlock],
    rev_hunk: &[&ComparableBlock],
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
    out: &mut Vec<OoxmlNode>,
) -> Result<(), ReviewError> {
    for (o_idx, r_idx) in pair_hunk_indices(orig_hunk, rev_hunk) {
        match (o_idx, r_idx) {
            (Some(oi), Some(rj)) => {
                out.extend(emit_matched_pair(
                    orig_hunk[oi],
                    rev_hunk[rj],
                    emit_ctx,
                    ctx,
                    alloc,
                )?);
            }
            (Some(oi), None) => {
                if !ctx.compare_tables && orig_hunk[oi].kind == BlockKind::Table {
                    out.push(OoxmlNode::Element(clone_fresh_ids(
                        &orig_hunk[oi].elem,
                        alloc,
                    )));
                } else {
                    out.push(wrap_deleted_block(
                        &orig_hunk[oi].elem,
                        emit_ctx,
                        ctx,
                        alloc,
                    )?);
                }
            }
            (None, Some(rj)) => {
                if !ctx.compare_tables && rev_hunk[rj].kind == BlockKind::Table {
                    continue;
                }
                out.push(wrap_inserted_block(
                    &rev_hunk[rj].elem,
                    emit_ctx,
                    ctx,
                    alloc,
                )?);
            }
            (None, None) => {}
        }
    }
    Ok(())
}

pub(crate) fn parse_table(tbl: &OoxmlElement) -> ParsedTable<'_> {
    let mut tbl_pr = None;
    let mut tbl_grid = None;
    let mut rows = Vec::new();
    for child in &tbl.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::TableProperties || ce.is_wml("tblPr") {
            tbl_pr = Some(ce);
        } else if ce.kind == NodeKind::TableGrid || ce.is_wml("tblGrid") {
            tbl_grid = Some(ce);
        } else if ce.kind == NodeKind::TableRow || ce.is_wml("tr") {
            rows.push(Arc::clone(ce));
        }
    }
    ParsedTable {
        tbl_pr,
        tbl_grid,
        rows,
    }
}

pub(crate) fn row_cells(tr: &OoxmlElement) -> Vec<Arc<OoxmlElement>> {
    tr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|ce| ce.kind == NodeKind::TableCell || ce.is_wml("tc"))
        .cloned()
        .collect()
}

pub(crate) fn row_comparable(tr: &Arc<OoxmlElement>, fctx: FingerprintCtx<'_>) -> ComparableBlock {
    let mut text_tokens = BTreeSet::new();
    collect_block_text_tokens(tr, &mut text_tokens, 0);
    ComparableBlock {
        kind: BlockKind::Paragraph,
        fingerprint: elem_fingerprint_with_ctx(tr, 0, Some(fctx)),
        text_tokens,
        elem: Arc::clone(tr),
    }
}

pub(super) fn wrap_cell_paragraphs_for_row(
    cell: &OoxmlElement,
    rev_id: &str,
    deleted: bool,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, ReviewError> {
    let mut children = Vec::with_capacity(cell.children.len());
    for child in &cell.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("tcPr") {
            let el = if deleted {
                clone_orig_to_deleted(ce, emit_ctx.builder, alloc)
            } else {
                let mut sync = ctx.sync_ctx();
                clone_revised_subtree(
                    ce,
                    emit_ctx.builder,
                    &mut sync,
                    emit_ctx.rev_part,
                    emit_ctx.orig_part,
                    alloc,
                )?
            };
            children.push(OoxmlNode::Element(el));
            continue;
        }
        if ce.kind == NodeKind::Paragraph || ce.is_wml("p") {
            children.push(OoxmlNode::Element(wrap_row_paragraph(
                ce, rev_id, deleted, emit_ctx, ctx, alloc,
            )?));
        } else {
            let block = if deleted {
                clone_orig_to_deleted(ce, emit_ctx.builder, alloc)
            } else {
                let mut sync = ctx.sync_ctx();
                clone_revised_subtree(
                    ce,
                    emit_ctx.builder,
                    &mut sync,
                    emit_ctx.rev_part,
                    emit_ctx.orig_part,
                    alloc,
                )?
            };
            let attrs = emit_ctx.builder.rev_attrs(rev_id, ctx.author, ctx.date);
            let local = if deleted { "del" } else { "ins" };
            let wrap = emit_ctx.builder.generic_wml(
                alloc.alloc(),
                local,
                attrs,
                vec![OoxmlNode::Element(block)],
            );
            children.push(OoxmlNode::Element(wrap));
        }
    }
    Ok(emit_ctx
        .builder
        .elem(alloc.alloc(), NodeKind::TableCell, "tc", vec![], children))
}

pub(super) fn wrap_row_paragraph(
    para: &OoxmlElement,
    rev_id: &str,
    deleted: bool,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, ReviewError> {
    let mut ppr_node = None;
    let mut inline_nodes = Vec::new();
    for child in &para.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::ParagraphProperties || ce.is_wml("pPr") {
            let ppr_clean = if deleted {
                clean_prop_children(Some(ce), false, alloc)
            } else {
                let mut sync = ctx.sync_ctx();
                collect_clean_revised_prop_nodes(
                    ce,
                    false,
                    emit_ctx.rev_part,
                    emit_ctx.orig_part,
                    emit_ctx.builder,
                    &mut sync,
                    alloc,
                )?
            };
            if !ppr_clean.is_empty() {
                ppr_node = Some(OoxmlNode::Element(emit_ctx.builder.elem(
                    alloc.alloc(),
                    NodeKind::ParagraphProperties,
                    "pPr",
                    Vec::new(),
                    ppr_clean,
                )));
            }
            continue;
        }
        let cloned = if deleted {
            clone_orig_to_deleted(ce, emit_ctx.builder, alloc)
        } else {
            let mut sync = ctx.sync_ctx();
            clone_revised_subtree(
                ce,
                emit_ctx.builder,
                &mut sync,
                emit_ctx.rev_part,
                emit_ctx.orig_part,
                alloc,
            )?
        };
        inline_nodes.push(OoxmlNode::Element(cloned));
    }

    let mut out = Vec::new();
    if let Some(ppr) = ppr_node {
        out.push(ppr);
    }
    if !inline_nodes.is_empty() {
        let attrs = emit_ctx.builder.rev_attrs(rev_id, ctx.author, ctx.date);
        let (kind, local) = if deleted {
            (NodeKind::RevisionDelete, "del")
        } else {
            (NodeKind::RevisionInsert, "ins")
        };
        let wrapper = emit_ctx
            .builder
            .elem(alloc.alloc(), kind, local, attrs, inline_nodes);
        out.push(OoxmlNode::Element(wrapper));
    }
    Ok(emit_ctx
        .builder
        .elem(alloc.alloc(), NodeKind::Paragraph, "p", Vec::new(), out))
}

pub(crate) fn build_marked_row(
    tr: &OoxmlElement,
    deleted: bool,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, ReviewError> {
    let rev_id = ctx.alloc_rev_id()?;
    let existing_trpr = tr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("trPr"))
        .map(Arc::as_ref);
    let mut trpr_children = match (existing_trpr, deleted) {
        (Some(trpr), false) => {
            let mut sync = ctx.sync_ctx();
            collect_clean_revised_prop_nodes(
                trpr,
                false,
                emit_ctx.rev_part,
                emit_ctx.orig_part,
                emit_ctx.builder,
                &mut sync,
                alloc,
            )?
        }
        (orig_opt, _) => clean_prop_children(orig_opt, false, alloc),
    };
    let marker_local = if deleted { "del" } else { "ins" };
    let marker_attrs = emit_ctx.builder.rev_attrs(&rev_id, ctx.author, ctx.date);
    let marker =
        emit_ctx
            .builder
            .generic_wml(alloc.alloc(), marker_local, marker_attrs, Vec::new());
    trpr_children.push(OoxmlNode::Element(marker));
    let sorted_trpr = sort_prop_children("trPr", trpr_children);
    let trpr_el = emit_ctx
        .builder
        .generic_wml(alloc.alloc(), "trPr", Vec::new(), sorted_trpr);

    let mut out_children = vec![OoxmlNode::Element(trpr_el)];
    for cell in row_cells(tr) {
        out_children.push(OoxmlNode::Element(wrap_cell_paragraphs_for_row(
            &cell, &rev_id, deleted, emit_ctx, ctx, alloc,
        )?));
    }
    Ok(emit_ctx.builder.elem(
        alloc.alloc(),
        NodeKind::TableRow,
        "tr",
        Vec::new(),
        out_children,
    ))
}

pub(super) fn diff_matched_cell(
    orig_tc: &OoxmlElement,
    rev_tc: &OoxmlElement,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(Arc<OoxmlElement>, bool), ReviewError> {
    let orig_tcpr = orig_tc
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tcPr"))
        .map(Arc::as_ref);
    let rev_tcpr = rev_tc
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("tcPr"))
        .map(Arc::as_ref);
    let (new_tcpr, tcpr_changed) = build_diffed_prop_container(
        &PropDiffInput {
            local: "tcPr",
            orig: orig_tcpr,
            rev: rev_tcpr,
            live_sect_pr: None,
            src_rev_part: emit_ctx.rev_part,
            dst_part: emit_ctx.orig_part,
        },
        emit_ctx.builder,
        ctx,
        alloc,
    )?;

    let orig_blocks: Vec<Arc<OoxmlElement>> = orig_tc
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| !e.is_wml("tcPr"))
        .cloned()
        .collect();
    let rev_blocks: Vec<Arc<OoxmlElement>> = rev_tc
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| !e.is_wml("tcPr"))
        .cloned()
        .collect();

    let prev_mods = (
        ctx.stats.modified_paragraphs,
        ctx.stats.inserted_blocks,
        ctx.stats.deleted_blocks,
        ctx.stats.formatting_changes,
    );
    let diffed_blocks = align_block_slices(&orig_blocks, &rev_blocks, emit_ctx, ctx, alloc)?;
    let cell_changed = tcpr_changed
        || prev_mods
            != (
                ctx.stats.modified_paragraphs,
                ctx.stats.inserted_blocks,
                ctx.stats.deleted_blocks,
                ctx.stats.formatting_changes,
            );

    let mut children = Vec::new();
    if let Some(tcpr) = new_tcpr {
        children.push(OoxmlNode::Element(tcpr));
    }
    children.extend(diffed_blocks);
    Ok((
        emit_ctx
            .builder
            .elem(alloc.alloc(), NodeKind::TableCell, "tc", vec![], children),
        cell_changed,
    ))
}

pub(crate) fn diff_matched_row(
    orig_tr: &OoxmlElement,
    rev_tr: &OoxmlElement,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(Vec<OoxmlNode>, bool, bool), ReviewError> {
    let orig_cells = row_cells(orig_tr);
    let rev_cells = row_cells(rev_tr);
    if orig_cells.len() != rev_cells.len() {
        let del_row = build_marked_row(orig_tr, true, emit_ctx, ctx, alloc)?;
        let ins_row = build_marked_row(rev_tr, false, emit_ctx, ctx, alloc)?;
        return Ok((
            vec![OoxmlNode::Element(del_row), OoxmlNode::Element(ins_row)],
            true,
            false,
        ));
    }

    let orig_trpr = orig_tr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("trPr"))
        .map(Arc::as_ref);
    let rev_trpr = rev_tr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("trPr"))
        .map(Arc::as_ref);
    let (new_trpr, mut changed) = build_diffed_prop_container(
        &PropDiffInput {
            local: "trPr",
            orig: orig_trpr,
            rev: rev_trpr,
            live_sect_pr: None,
            src_rev_part: emit_ctx.rev_part,
            dst_part: emit_ctx.orig_part,
        },
        emit_ctx.builder,
        ctx,
        alloc,
    )?;

    let mut row_children = Vec::new();
    if let Some(trpr) = new_trpr {
        row_children.push(OoxmlNode::Element(trpr));
    }
    for (oc, rc) in orig_cells.iter().zip(rev_cells.iter()) {
        let (cell_el, cell_chg) = diff_matched_cell(oc, rc, emit_ctx, ctx, alloc)?;
        changed |= cell_chg;
        row_children.push(OoxmlNode::Element(cell_el));
    }
    let row_el = emit_ctx.builder.elem(
        alloc.alloc(),
        NodeKind::TableRow,
        "tr",
        vec![],
        row_children,
    );
    Ok((vec![OoxmlNode::Element(row_el)], changed, true))
}
