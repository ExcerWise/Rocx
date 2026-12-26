use super::{
    Arc, BTreeMap, BTreeSet, ComparableBlock, DiffOp, ElementMeta, EmitParaRunCtx,
    MAX_COMPARE_BLOCKS, MAX_DIFF_EDIT_STEPS, NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode,
    OoxmlPackage, OoxmlPart, PartId, PropDiffInput, REL_TYPE_FOOTER, REL_TYPE_HEADER, ReviewError,
    SideCompareCtx, TargetMode, WmlCtx, XmlNamespace, align_block_slices, bounded_myers_diff,
    build_diffed_prop_container, build_marked_row, clean_prop_children, clone_fresh_ids,
    clone_revised_subtree, diff_matched_row, ensure_part, find_ppr, is_rsid_attr,
    is_transient_wml_meta, is_unmapped_hf_ref, node_fingerprint, pair_hunk_indices, parse_table,
    row_cells, row_comparable, sect_pr_semantically_equal, strip_rsid_attrs, wrap_deleted_block,
    wrap_inserted_block,
};

pub(super) fn wml_child_val_usize(parent: &OoxmlElement, local: &str) -> Option<usize> {
    parent
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local))
        .and_then(|e| e.wml_attr("val"))
        .and_then(|v| v.trim().parse::<usize>().ok())
}

pub(super) fn row_logical_col_count(tr: &OoxmlElement) -> usize {
    let trpr_span = tr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("trPr"))
        .map_or(0usize, |trpr| {
            wml_child_val_usize(trpr, "gridBefore")
                .unwrap_or(0)
                .saturating_add(wml_child_val_usize(trpr, "gridAfter").unwrap_or(0))
        });
    let cell_span: usize = tr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|ce| ce.kind == NodeKind::TableCell || ce.is_wml("tc"))
        .map(|tc| {
            tc.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("tcPr"))
                .and_then(|tcpr| wml_child_val_usize(tcpr, "gridSpan"))
                .unwrap_or(1)
                .max(1)
        })
        .fold(0usize, usize::saturating_add);
    trpr_span.saturating_add(cell_span)
}

pub(super) fn tbl_grid_cols(tbl_grid: Option<&Arc<OoxmlElement>>) -> Vec<Arc<OoxmlElement>> {
    let Some(grid) = tbl_grid else {
        return Vec::new();
    };
    grid.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("gridCol"))
        .cloned()
        .collect()
}

pub(super) fn row_pair_exceeds_grid(
    row_pairs: &[(Option<usize>, Option<usize>)],
    orig_rows: &[Arc<OoxmlElement>],
    rev_rows: &[Arc<OoxmlElement>],
    grid_cols: usize,
) -> bool {
    if grid_cols == 0 {
        return false;
    }
    row_pairs.iter().any(|&(oi, rj)| match (oi, rj) {
        (Some(i), Some(j)) => {
            row_logical_col_count(&orig_rows[i]) > grid_cols
                || row_logical_col_count(&rev_rows[j]) > grid_cols
        }
        (None, Some(j)) => row_logical_col_count(&rev_rows[j]) > grid_cols,
        (Some(i), None) => row_logical_col_count(&orig_rows[i]) > grid_cols,
        (None, None) => false,
    })
}

pub(crate) fn table_grids_compatible(
    orig_grid: Option<&Arc<OoxmlElement>>,
    rev_grid: Option<&Arc<OoxmlElement>>,
    row_pairs: &[(Option<usize>, Option<usize>)],
    orig_rows: &[Arc<OoxmlElement>],
    rev_rows: &[Arc<OoxmlElement>],
) -> bool {
    if orig_grid.is_some() != rev_grid.is_some() {
        return false;
    }
    let orig_cols = tbl_grid_cols(orig_grid);
    let rev_cols = tbl_grid_cols(rev_grid);
    if orig_cols.len() != rev_cols.len() {
        return false;
    }
    !row_pair_exceeds_grid(row_pairs, orig_rows, rev_rows, orig_cols.len())
}

pub(crate) fn ordered_grid_col_sigs(grid: &OoxmlElement) -> Vec<String> {
    let mut alloc = NodeIdAllocator::new();
    clean_prop_children(Some(grid), false, &mut alloc)
        .iter()
        .map(|n| node_fingerprint(n, 0))
        .collect()
}

pub(crate) fn build_diffed_tbl_grid(
    orig_grid: Option<&Arc<OoxmlElement>>,
    rev_grid: Option<&Arc<OoxmlElement>>,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(Option<Arc<OoxmlElement>>, bool), ReviewError> {
    let (Some(og), Some(rg)) = (orig_grid, rev_grid) else {
        return Ok((None, false));
    };
    let grids_equal = ordered_grid_col_sigs(og) == ordered_grid_col_sigs(rg);
    if grids_equal || !ctx.compare_formatting {
        let clean = clean_prop_children(Some(og), false, alloc);
        return Ok((
            Some(emit_ctx.builder.elem(
                alloc.alloc(),
                NodeKind::TableGrid,
                "tblGrid",
                vec![],
                clean,
            )),
            false,
        ));
    }

    let rev_id = ctx.alloc_rev_id()?;
    ctx.stats.formatting_changes += 1;
    let orig_snap_children = clean_prop_children(Some(og), false, alloc);
    let orig_snap = emit_ctx.builder.elem(
        alloc.alloc(),
        NodeKind::TableGrid,
        "tblGrid",
        Vec::new(),
        orig_snap_children,
    );
    let change_attrs = emit_ctx.builder.rev_attrs(&rev_id, ctx.author, ctx.date);
    let change_el = emit_ctx.builder.generic_wml(
        alloc.alloc(),
        "tblGridChange",
        change_attrs,
        vec![OoxmlNode::Element(orig_snap)],
    );

    let mut rev_children = clean_prop_children(Some(rg), false, alloc);
    rev_children.push(OoxmlNode::Element(change_el));
    Ok((
        Some(emit_ctx.builder.elem(
            alloc.alloc(),
            NodeKind::TableGrid,
            "tblGrid",
            Vec::new(),
            rev_children,
        )),
        true,
    ))
}

pub(crate) fn diff_table(
    orig_tbl: &OoxmlElement,
    rev_tbl: &OoxmlElement,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    let orig_p = parse_table(orig_tbl);
    let rev_p = parse_table(rev_tbl);
    if orig_p.rows.is_empty() || rev_p.rows.is_empty() {
        return Ok(vec![
            wrap_deleted_block(orig_tbl, emit_ctx, ctx, alloc)?,
            wrap_inserted_block(rev_tbl, emit_ctx, ctx, alloc)?,
        ]);
    }
    if orig_p.rows.len() > MAX_COMPARE_BLOCKS || rev_p.rows.len() > MAX_COMPARE_BLOCKS {
        ctx.stats.fallback_whole_block_diffs += 1;
        return Ok(vec![
            wrap_deleted_block(orig_tbl, emit_ctx, ctx, alloc)?,
            wrap_inserted_block(rev_tbl, emit_ctx, ctx, alloc)?,
        ]);
    }

    let orig_fctx = ctx.orig_fp_ctx(emit_ctx.orig_part);
    let rev_fctx = ctx.rev_fp_ctx(emit_ctx.rev_part);
    let orig_row_blocks: Vec<ComparableBlock> = orig_p
        .rows
        .iter()
        .map(|r| row_comparable(r, orig_fctx))
        .collect();
    let rev_row_blocks: Vec<ComparableBlock> = rev_p
        .rows
        .iter()
        .map(|r| row_comparable(r, rev_fctx))
        .collect();
    let orig_fps: Vec<&str> = orig_row_blocks
        .iter()
        .map(|b| b.fingerprint.as_str())
        .collect();
    let rev_fps: Vec<&str> = rev_row_blocks
        .iter()
        .map(|b| b.fingerprint.as_str())
        .collect();

    let Some(ops) = bounded_myers_diff(&orig_fps, &rev_fps, MAX_DIFF_EDIT_STEPS) else {
        ctx.stats.fallback_whole_block_diffs += 1;
        return Ok(vec![
            wrap_deleted_block(orig_tbl, emit_ctx, ctx, alloc)?,
            wrap_inserted_block(rev_tbl, emit_ctx, ctx, alloc)?,
        ]);
    };

    let row_pairs = collect_row_pair_plan(&ops, &orig_row_blocks, &rev_row_blocks);
    let has_kept_anchor = row_pairs.iter().any(|(oi, rj)| match (oi, rj) {
        (Some(i), Some(j)) => row_cells(&orig_p.rows[*i]).len() == row_cells(&rev_p.rows[*j]).len(),
        _ => false,
    });
    if !has_kept_anchor
        || !table_grids_compatible(
            orig_p.tbl_grid,
            rev_p.tbl_grid,
            &row_pairs,
            &orig_p.rows,
            &rev_p.rows,
        )
    {
        // Whole-table delete+insert preserves grid column counts and avoids 0-row tables.
        return Ok(vec![
            wrap_deleted_block(orig_tbl, emit_ctx, ctx, alloc)?,
            wrap_inserted_block(rev_tbl, emit_ctx, ctx, alloc)?,
        ]);
    }

    let (new_tblpr, mut tbl_changed) = build_diffed_prop_container(
        &PropDiffInput {
            local: "tblPr",
            orig: orig_p.tbl_pr.map(Arc::as_ref),
            rev: rev_p.tbl_pr.map(Arc::as_ref),
            live_sect_pr: None,
            src_rev_part: emit_ctx.rev_part,
            dst_part: emit_ctx.orig_part,
        },
        emit_ctx.builder,
        ctx,
        alloc,
    )?;

    let (new_grid, grid_changed) =
        build_diffed_tbl_grid(orig_p.tbl_grid, rev_p.tbl_grid, emit_ctx, ctx, alloc)?;
    tbl_changed |= grid_changed;

    let mut tbl_children = Vec::new();
    if let Some(tp) = new_tblpr {
        tbl_children.push(OoxmlNode::Element(tp));
    }
    if let Some(grid) = new_grid {
        tbl_children.push(OoxmlNode::Element(grid));
    }
    tbl_changed |= emit_table_row_entries(
        &row_pairs,
        &orig_row_blocks,
        &rev_row_blocks,
        emit_ctx,
        ctx,
        alloc,
        &mut tbl_children,
    )?;

    if tbl_changed {
        ctx.stats.modified_tables += 1;
    }
    let out_tbl = emit_ctx.builder.elem(
        alloc.alloc(),
        NodeKind::Table,
        "tbl",
        Vec::new(),
        tbl_children,
    );
    Ok(vec![OoxmlNode::Element(out_tbl)])
}

pub(super) fn emit_table_row_entries(
    row_pairs: &[(Option<usize>, Option<usize>)],
    orig_rows: &[ComparableBlock],
    rev_rows: &[ComparableBlock],
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
    tbl_children: &mut Vec<OoxmlNode>,
) -> Result<bool, ReviewError> {
    let mut changed = false;
    for &(oi, rj) in row_pairs {
        match (oi, rj) {
            (Some(i), Some(j)) if orig_rows[i].fingerprint == rev_rows[j].fingerprint => {
                tbl_children.push(OoxmlNode::Element(clone_fresh_ids(
                    &orig_rows[i].elem,
                    alloc,
                )));
            }
            (Some(i), Some(j)) => {
                let (nodes, chg, _) =
                    diff_matched_row(&orig_rows[i].elem, &rev_rows[j].elem, emit_ctx, ctx, alloc)?;
                changed |= chg;
                tbl_children.extend(nodes);
            }
            (Some(i), None) => {
                changed = true;
                tbl_children.push(OoxmlNode::Element(build_marked_row(
                    &orig_rows[i].elem,
                    true,
                    emit_ctx,
                    ctx,
                    alloc,
                )?));
            }
            (None, Some(j)) => {
                changed = true;
                tbl_children.push(OoxmlNode::Element(build_marked_row(
                    &rev_rows[j].elem,
                    false,
                    emit_ctx,
                    ctx,
                    alloc,
                )?));
            }
            (None, None) => {}
        }
    }
    Ok(changed)
}

pub(crate) fn collect_row_pair_plan(
    ops: &[DiffOp],
    orig_rows: &[ComparableBlock],
    rev_rows: &[ComparableBlock],
) -> Vec<(Option<usize>, Option<usize>)> {
    let mut plan = Vec::new();
    let mut idx = 0usize;
    while idx < ops.len() {
        if let DiffOp::Equal(i, j) = ops[idx] {
            plan.push((Some(i), Some(j)));
            idx += 1;
            continue;
        }
        let mut dels = Vec::new();
        let mut inss = Vec::new();
        while idx < ops.len() && !matches!(ops[idx], DiffOp::Equal(_, _)) {
            match ops[idx] {
                DiffOp::Delete(i) => dels.push(i),
                DiffOp::Insert(j) => inss.push(j),
                DiffOp::Equal(_, _) => break,
            }
            idx += 1;
        }
        let oh: Vec<&ComparableBlock> = dels.iter().map(|&i| &orig_rows[i]).collect();
        let rh: Vec<&ComparableBlock> = inss.iter().map(|&j| &rev_rows[j]).collect();
        for (oi, rj) in pair_hunk_indices(&oh, &rh) {
            plan.push((oi.map(|k| dels[k]), rj.map(|k| inss[k])));
        }
    }
    plan
}

// ---------------------------------------------------------------------------
// Body, Header/Footer, Footnote/Endnote story coordination
// ---------------------------------------------------------------------------

pub(crate) fn merge_root_bindings(
    orig_root: &OoxmlElement,
    rev_root: &OoxmlElement,
) -> OoxmlElement {
    let mut bindings = orig_root.namespace_bindings().to_vec();
    for b in rev_root.namespace_bindings() {
        if !bindings.iter().any(|eb| eb.prefix == b.prefix) {
            bindings.push(b.clone());
        }
    }
    let has_rels = bindings.iter().any(|b| b.namespace == XmlNamespace::Rels);
    if !has_rels && !bindings.iter().any(|b| b.prefix == "r") {
        bindings.push(rocx_store::NamespaceBinding {
            prefix: "r".to_owned(),
            namespace: XmlNamespace::Rels,
        });
    }
    let custom = orig_root
        .meta
        .as_deref()
        .and_then(|m| m.custom_prefix.clone());
    OoxmlElement {
        id: orig_root.id,
        kind: orig_root.kind,
        prefix_tag: orig_root.prefix_tag,
        namespace: orig_root.namespace.clone(),
        local_name: Arc::clone(&orig_root.local_name),
        meta: ElementMeta::from_parts(custom, Arc::from(bindings)),
        attributes: orig_root.attributes.clone(),
        children: orig_root.children.clone(),
    }
}

pub(crate) fn split_story_blocks(
    root: &OoxmlElement,
) -> (Vec<Arc<OoxmlElement>>, Option<Arc<OoxmlElement>>) {
    let mut blocks = Vec::new();
    let mut sect_pr = None;
    for child in &root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("sectPr") {
            sect_pr = Some(Arc::clone(ce));
        } else {
            blocks.push(Arc::clone(ce));
        }
    }
    (blocks, sect_pr)
}

pub(crate) fn build_body_sect_pr(
    orig_sect_pr: Option<&Arc<OoxmlElement>>,
    rev_sect_pr: Option<&Arc<OoxmlElement>>,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Option<Arc<OoxmlElement>>, ReviewError> {
    if orig_sect_pr.is_none() && rev_sect_pr.is_none() {
        return Ok(None);
    }
    if sect_pr_semantically_equal(
        orig_sect_pr.map(Arc::as_ref),
        rev_sect_pr.map(Arc::as_ref),
        emit_ctx.orig_part,
        emit_ctx.rev_part,
        ctx,
    ) {
        return Ok(orig_sect_pr.map(|sp| strip_rsid_attrs(sp, alloc)));
    }

    let mut live_attrs = Vec::new();
    let mut live_children = Vec::new();
    if let Some(rev_sp) = rev_sect_pr {
        for attr in &rev_sp.attributes {
            if !is_rsid_attr(attr) && attr.namespace == XmlNamespace::Wml {
                live_attrs.push(emit_ctx.builder.attr(&attr.local_name, attr.value.as_ref()));
            }
        }
        let mut sync = ctx.sync_ctx();
        for child in &rev_sp.children {
            let Some(ce) = child.as_element() else {
                continue;
            };
            if is_transient_wml_meta(ce, false) {
                continue;
            }
            let cloned = clone_revised_subtree(
                ce,
                emit_ctx.builder,
                &mut sync,
                emit_ctx.rev_part,
                emit_ctx.orig_part,
                alloc,
            )?;
            if !is_unmapped_hf_ref(&cloned) {
                live_children.push(OoxmlNode::Element(cloned));
            }
        }
    }

    let snap_children: Vec<OoxmlNode> = orig_sect_pr
        .map(|orig_sp| {
            orig_sp
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|ce| !is_transient_wml_meta(ce, false))
                .map(|ce| OoxmlNode::Element(strip_rsid_attrs(ce, alloc)))
                .collect()
        })
        .unwrap_or_default();

    let rev_id = ctx.alloc_rev_id()?;
    ctx.stats.formatting_changes += 1;
    let snap_sect =
        emit_ctx
            .builder
            .generic_wml(alloc.alloc(), "sectPr", Vec::new(), snap_children);
    let change_attrs = emit_ctx.builder.rev_attrs(&rev_id, ctx.author, ctx.date);
    let change_el = emit_ctx.builder.generic_wml(
        alloc.alloc(),
        "sectPrChange",
        change_attrs,
        vec![OoxmlNode::Element(snap_sect)],
    );
    live_children.push(OoxmlNode::Element(change_el));

    Ok(Some(emit_ctx.builder.generic_wml(
        alloc.alloc(),
        "sectPr",
        live_attrs,
        live_children,
    )))
}

pub(super) fn compare_body_part(ctx: &mut SideCompareCtx<'_>) -> Result<(), ReviewError> {
    let orig_id = ctx.out_pkg.main_part_id().clone();
    let rev_id = ctx.side.rev_flat.main_part_id().clone();
    let orig_part = ctx.out_pkg.main_part().clone();
    let rev_part = ctx.side.rev_flat.main_part().clone();
    let builder = WmlCtx::for_part(&orig_part);
    let mut alloc = NodeIdAllocator::new();

    let Some(orig_body) = orig_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
        .cloned()
    else {
        return Ok(());
    };
    let Some(rev_body) = rev_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
        .cloned()
    else {
        return Ok(());
    };

    let (orig_blocks, orig_sect_pr) = split_story_blocks(&orig_body);
    let (rev_blocks, rev_sect_pr) = split_story_blocks(&rev_body);

    let emit_ctx = EmitParaRunCtx {
        builder: &builder,
        orig_part: &orig_id,
        rev_part: &rev_id,
    };
    let mut new_body_children =
        align_block_slices(&orig_blocks, &rev_blocks, &emit_ctx, ctx, &mut alloc)?;
    if let Some(sp) = build_body_sect_pr(
        orig_sect_pr.as_ref(),
        rev_sect_pr.as_ref(),
        &emit_ctx,
        ctx,
        &mut alloc,
    )? {
        new_body_children.push(OoxmlNode::Element(sp));
    }

    let new_body = builder.elem(
        alloc.alloc(),
        NodeKind::Body,
        "body",
        Vec::new(),
        new_body_children,
    );
    let merged_root_base = merge_root_bindings(&orig_part.root, &rev_part.root);
    let mut root_children = Vec::new();
    for child in &orig_part.root.children {
        if let Some(ce) = child.as_element()
            && (ce.kind == NodeKind::Body || ce.is_wml("body"))
        {
            root_children.push(OoxmlNode::Element(Arc::clone(&new_body)));
        } else if let Some(ce) = child.as_element() {
            root_children.push(OoxmlNode::Element(clone_fresh_ids(ce, &mut alloc)));
        }
    }
    let updated_root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        children: root_children.into_boxed_slice(),
        ..merged_root_base
    });
    ensure_part(
        ctx.out_pkg,
        OoxmlPart {
            part_id: orig_part.part_id,
            content_type: orig_part.content_type,
            root: updated_root,
        },
    )?;
    Ok(())
}

pub(super) fn collect_sect_hf_refs(
    pkg: &OoxmlPackage,
) -> BTreeMap<(usize, &'static str, String), PartId> {
    let mut map = BTreeMap::new();
    let main_id = pkg.main_part_id();
    let Some(body) = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))
    else {
        return map;
    };

    let mut sect_idx = 0usize;
    for child in &body.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        let sect_opt = if ce.is_wml("sectPr") {
            Some(ce.as_ref())
        } else if ce.kind == NodeKind::Paragraph || ce.is_wml("p") {
            find_ppr(ce).and_then(|ppr| {
                ppr.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|x| x.is_wml("sectPr"))
                    .map(Arc::as_ref)
            })
        } else {
            None
        };
        if let Some(sect) = sect_opt {
            record_sect_hf(pkg, main_id, sect, sect_idx, &mut map);
            sect_idx += 1;
        }
    }
    map
}

pub(super) fn record_sect_hf(
    pkg: &OoxmlPackage,
    main_id: &PartId,
    sect: &OoxmlElement,
    sect_idx: usize,
    out: &mut BTreeMap<(usize, &'static str, String), PartId>,
) {
    for child in &sect.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        let tag = match ce.local_name.as_ref() {
            "headerReference" if ce.namespace == XmlNamespace::Wml => "hdr",
            "footerReference" if ce.namespace == XmlNamespace::Wml => "ftr",
            _ => continue,
        };
        let hf_type = ce.wml_attr("type").unwrap_or("default").to_owned();
        if let Some(rid) = ce.attr(&XmlNamespace::Rels, "id")
            && let Some(rel) = pkg.relationships().find_by_id(Some(main_id), rid)
            && rel.target_mode == TargetMode::Internal
            && matches!(rel.rel_type.as_str(), REL_TYPE_HEADER | REL_TYPE_FOOTER)
            && let Some(target) = &rel.resolved_target
        {
            out.insert((sect_idx, tag, hf_type), target.clone());
        }
    }
}

pub(crate) fn collect_matched_hf_pairs(
    orig_pkg: &OoxmlPackage,
    rev_flat: &OoxmlPackage,
) -> Vec<(PartId, PartId)> {
    let orig_refs = collect_sect_hf_refs(orig_pkg);
    let rev_refs = collect_sect_hf_refs(rev_flat);
    let mut paired: Vec<(PartId, PartId)> = Vec::new();
    let mut seen_orig = BTreeSet::new();
    let mut seen_rev = BTreeSet::new();

    for (key, orig_pid) in &orig_refs {
        if let Some(rev_pid) = rev_refs.get(key)
            && seen_orig.insert(orig_pid.clone())
        {
            seen_rev.insert(rev_pid.clone());
            paired.push((orig_pid.clone(), rev_pid.clone()));
        }
    }

    for part in orig_pkg.parts().values() {
        if (part.root.is_wml("hdr") || part.root.is_wml("ftr"))
            && !seen_orig.contains(&part.part_id)
            && !seen_rev.contains(&part.part_id)
            && rev_flat.part(&part.part_id).is_some()
        {
            paired.push((part.part_id.clone(), part.part_id.clone()));
        }
    }

    paired
}

pub(super) fn compare_flat_story_part(
    orig_pid: &PartId,
    rev_pid: &PartId,
    ctx: &mut SideCompareCtx<'_>,
) -> Result<(), ReviewError> {
    let Some(orig_part) = ctx.out_pkg.part(orig_pid).cloned() else {
        return Ok(());
    };
    let Some(rev_part) = ctx.side.rev_flat.part(rev_pid).cloned() else {
        return Ok(());
    };
    let builder = WmlCtx::for_part(&orig_part);
    let mut alloc = NodeIdAllocator::new();
    let orig_blocks: Vec<Arc<OoxmlElement>> = orig_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .cloned()
        .collect();
    let rev_blocks: Vec<Arc<OoxmlElement>> = rev_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .cloned()
        .collect();
    let emit_ctx = EmitParaRunCtx {
        builder: &builder,
        orig_part: orig_pid,
        rev_part: rev_pid,
    };
    let new_children = align_block_slices(&orig_blocks, &rev_blocks, &emit_ctx, ctx, &mut alloc)?;
    let merged_root = merge_root_bindings(&orig_part.root, &rev_part.root);
    let updated_root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        children: new_children.into_boxed_slice(),
        ..merged_root
    });
    ensure_part(
        ctx.out_pkg,
        OoxmlPart {
            part_id: orig_part.part_id,
            content_type: orig_part.content_type,
            root: updated_root,
        },
    )?;
    Ok(())
}

pub(crate) fn find_notes_part_id(
    pkg: &OoxmlPackage,
    rel_type: &str,
    default_path: &str,
) -> Option<PartId> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == rel_type
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && pkg.part(target).is_some()
        {
            return Some(target.clone());
        }
    }
    PartId::new(default_path)
        .ok()
        .filter(|id| pkg.part(id).is_some())
}
