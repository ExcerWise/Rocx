use super::{
    Arc, BTreeMap, EditSide, EmitKind, EmitParaRunCtx, EmittedSpanItem, FingerprintCtx,
    InlineCluster, InlineToken, LinkKey, MAX_COMPARE_TOKENS_PER_PARA, MAX_DIFF_EDIT_STEPS,
    MergeConflictPolicy, MergeContext, MergeStoryParts, NodeIdAllocator, NodeKind, OoxmlAttribute,
    OoxmlElement, OoxmlNode, ParaEmitState, PropDiffInput, ReviewError, SectPrCtx, SidePropInput,
    TaggedEditSpan, ThreeWayPropInput, TokenEditSpan, TokenMatchKey, TokenPayload, WmlCtx,
    XmlNamespace, advance_side_cursor_over_cluster, bounded_myers_diff,
    build_diffed_prop_container, clean_prop_children, clone_fresh_ids, collect_token_edit_spans,
    elem_utf16_len, emit_span_nodes, emit_whole_block_replace_conflict, extract_ppr_sect_pr,
    find_ppr, is_rsid_attr, merge_both_changed_props, node_fingerprint_with_ctx,
    prop_container_kind, props_equal_with_ctx, sect_pr_signature, sort_prop_children,
    spans_overlap, strip_rsid_attrs, token_text_slice, tokenize_paragraph, wrap_diff_span_nodes,
};

pub(super) fn build_inline_clusters(
    edits_o: &[TokenEditSpan],
    edits_t: &[TokenEditSpan],
) -> Vec<InlineCluster> {
    let mut tagged: Vec<TaggedEditSpan> = edits_o
        .iter()
        .map(|&span| TaggedEditSpan {
            side: EditSide::Ours,
            span,
        })
        .chain(edits_t.iter().map(|&span| TaggedEditSpan {
            side: EditSide::Theirs,
            span,
        }))
        .collect();
    tagged.sort_by_key(|t| (t.span.b_start, t.span.b_end));

    let mut raw_ranges: Vec<(usize, usize, bool, bool)> = Vec::new();
    for item in tagged {
        let (s, e) = (item.span.b_start, item.span.b_end);
        let is_o = item.side == EditSide::Ours;
        let is_t = item.side == EditSide::Theirs;
        if let Some((cs, ce, ho, ht)) = raw_ranges.last_mut()
            && spans_overlap(*cs, *ce, s, e)
        {
            *cs = (*cs).min(s);
            *ce = (*ce).max(e);
            *ho |= is_o;
            *ht |= is_t;
        } else {
            raw_ranges.push((s, e, is_o, is_t));
        }
    }

    let mut clusters = Vec::with_capacity(raw_ranges.len());
    let (mut b_cur, mut o_cur, mut t_cur) = (0usize, 0usize, 0usize);
    let (mut o_idx, mut t_idx) = (0usize, 0usize);
    for (cb_start, cb_end, has_ours, has_theirs) in raw_ranges {
        let eq_len = cb_start - b_cur;
        o_cur += eq_len;
        t_cur += eq_len;
        let (co_start, co_end) =
            advance_side_cursor_over_cluster(edits_o, &mut o_idx, &mut o_cur, cb_start, cb_end);
        let (ct_start, ct_end) =
            advance_side_cursor_over_cluster(edits_t, &mut t_idx, &mut t_cur, cb_start, cb_end);
        b_cur = cb_end;
        clusters.push(InlineCluster {
            cb_start,
            cb_end,
            co_start,
            co_end,
            ct_start,
            ct_end,
            has_ours,
            has_theirs,
        });
    }
    clusters
}

pub(super) fn sect_pr_equal_between(a: &SectPrCtx<'_>, b: &SectPrCtx<'_>) -> bool {
    match (a.sp, b.sp) {
        (None, None) => true,
        (Some(sa), Some(sb)) => {
            sect_pr_signature(sa, a.pkg, a.part, a.hf) == sect_pr_signature(sb, b.pkg, b.part, b.hf)
        }
        _ => false,
    }
}

pub(super) fn merge_paragraph_three_way(
    ctx: &mut MergeContext,
    base_para: &OoxmlElement,
    ours_para: &OoxmlElement,
    theirs_para: &OoxmlElement,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    let base_ppr = find_ppr(base_para).map(Arc::as_ref);
    let ours_ppr = find_ppr(ours_para).map(Arc::as_ref);
    let theirs_ppr = find_ppr(theirs_para).map(Arc::as_ref);
    let base_sect = extract_ppr_sect_pr(base_ppr);
    let ours_sect = extract_ppr_sect_pr(ours_ppr);
    let theirs_sect = extract_ppr_sect_pr(theirs_ppr);

    let base_sp_ctx = SectPrCtx {
        pkg: &ctx.out_pkg,
        part: story.out_part,
        sp: base_sect.as_deref(),
        hf: None,
    };
    let o_sect_eq = sect_pr_equal_between(
        &base_sp_ctx,
        &SectPrCtx {
            pkg: &ctx.ours.rev_flat,
            part: story.ours_part,
            sp: ours_sect.as_deref(),
            hf: Some(&ctx.ours.matched_hf_rev_to_out),
        },
    );
    let t_sect_eq = sect_pr_equal_between(
        &base_sp_ctx,
        &SectPrCtx {
            pkg: &ctx.theirs.rev_flat,
            part: story.theirs_part,
            sp: theirs_sect.as_deref(),
            hf: Some(&ctx.theirs.matched_hf_rev_to_out),
        },
    );
    if !o_sect_eq || !t_sect_eq {
        let mut out = Vec::new();
        emit_whole_block_replace_conflict(
            ctx,
            base_para,
            ours_para,
            theirs_para,
            story,
            alloc,
            &mut out,
        )?;
        return Ok(out);
    }

    let base_tokens = tokenize_paragraph(base_para, ctx.base_fp_ctx(story.out_part));
    let ours_tokens =
        tokenize_paragraph(ours_para, ctx.side_fp_ctx(EditSide::Ours, story.ours_part));
    let theirs_tokens = tokenize_paragraph(
        theirs_para,
        ctx.side_fp_ctx(EditSide::Theirs, story.theirs_part),
    );

    if base_tokens.len() > MAX_COMPARE_TOKENS_PER_PARA
        || ours_tokens.len() > MAX_COMPARE_TOKENS_PER_PARA
        || theirs_tokens.len() > MAX_COMPARE_TOKENS_PER_PARA
    {
        let mut out = Vec::new();
        emit_whole_block_replace_conflict(
            ctx,
            base_para,
            ours_para,
            theirs_para,
            story,
            alloc,
            &mut out,
        )?;
        return Ok(out);
    }

    let base_keys: Vec<TokenMatchKey> = base_tokens.iter().map(InlineToken::match_key).collect();
    let ours_keys: Vec<TokenMatchKey> = ours_tokens.iter().map(InlineToken::match_key).collect();
    let theirs_keys: Vec<TokenMatchKey> =
        theirs_tokens.iter().map(InlineToken::match_key).collect();

    let Some(ops_bo) = bounded_myers_diff(&base_keys, &ours_keys, MAX_DIFF_EDIT_STEPS) else {
        let mut out = Vec::new();
        emit_whole_block_replace_conflict(
            ctx,
            base_para,
            ours_para,
            theirs_para,
            story,
            alloc,
            &mut out,
        )?;
        return Ok(out);
    };
    let Some(ops_bt) = bounded_myers_diff(&base_keys, &theirs_keys, MAX_DIFF_EDIT_STEPS) else {
        let mut out = Vec::new();
        emit_whole_block_replace_conflict(
            ctx,
            base_para,
            ours_para,
            theirs_para,
            story,
            alloc,
            &mut out,
        )?;
        return Ok(out);
    };

    let edits_o = collect_token_edit_spans(&ops_bo);
    let edits_t = collect_token_edit_spans(&ops_bt);
    let clusters = build_inline_clusters(&edits_o, &edits_t);

    let (new_ppr, ppr_changed, ppr_conflict) = merge_prop_container(
        ctx,
        &ThreeWayPropInput {
            local: "pPr",
            base: base_ppr,
            ours: ours_ppr,
            theirs: theirs_ppr,
            live_sect_pr: base_sect,
        },
        story,
        alloc,
    )?;

    let mut children = Vec::new();
    if let Some(ppr) = new_ppr {
        children.push(OoxmlNode::Element(ppr));
    }

    let mut para_conflicts: Vec<(usize, usize)> = Vec::new();
    let mut live_cursor = 0usize;
    let mut b_cur = 0usize;
    let mut o_cur = 0usize;
    let mut t_cur = 0usize;
    let mut any_inline_changed = ppr_changed;
    let mut emit = ParaEmitState {
        story,
        alloc,
        children: &mut children,
        live_cursor: &mut live_cursor,
        para_conflicts: &mut para_conflicts,
    };

    for cluster in clusters {
        if cluster.cb_start > b_cur {
            let eq_len = cluster.cb_start - b_cur;
            let _ = emit_three_way_equal_tokens(
                ctx,
                &base_tokens[b_cur..cluster.cb_start],
                &ours_tokens[o_cur..o_cur + eq_len],
                &theirs_tokens[t_cur..t_cur + eq_len],
                &mut emit,
            )?;
        }
        any_inline_changed = true;
        emit_inline_cluster(
            ctx,
            &base_tokens[cluster.cb_start..cluster.cb_end],
            &ours_tokens[cluster.co_start..cluster.co_end],
            &theirs_tokens[cluster.ct_start..cluster.ct_end],
            &cluster,
            &mut emit,
        )?;
        b_cur = cluster.cb_end;
        o_cur = cluster.co_end;
        t_cur = cluster.ct_end;
    }

    if b_cur < base_tokens.len() {
        any_inline_changed |= emit_three_way_equal_tokens(
            ctx,
            &base_tokens[b_cur..],
            &ours_tokens[o_cur..],
            &theirs_tokens[t_cur..],
            &mut emit,
        )?;
    }

    if any_inline_changed {
        ctx.stats.modified_paragraphs += 1;
    }
    let para_el = story.builder.elem(
        emit.alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        children,
    );
    let para_id = para_el.id;
    if ppr_conflict {
        ctx.record_prop_conflict_comment(story.out_part, para_id, 0, live_cursor);
    }
    for (s, e) in para_conflicts {
        ctx.record_prop_conflict_comment(story.out_part, para_id, s, e);
    }
    Ok(vec![OoxmlNode::Element(para_el)])
}

pub(super) fn token_slices_convergent(
    ours: &[InlineToken],
    theirs: &[InlineToken],
    compare_formatting: bool,
) -> bool {
    if ours.len() != theirs.len() {
        return false;
    }
    ours.iter().zip(theirs.iter()).all(|(o, t)| {
        o.match_key() == t.match_key() && (!compare_formatting || o.rpr_sig == t.rpr_sig)
    })
}

pub(super) fn emit_inline_cluster(
    ctx: &mut MergeContext,
    base_slice: &[InlineToken],
    ours_slice: &[InlineToken],
    theirs_slice: &[InlineToken],
    cluster: &InlineCluster,
    emit: &mut ParaEmitState<'_>,
) -> Result<(), ReviewError> {
    if !cluster.has_theirs {
        return emit_side_del_ins_tokens(ctx, EditSide::Ours, base_slice, ours_slice, emit);
    }
    if !cluster.has_ours {
        return emit_side_del_ins_tokens(ctx, EditSide::Theirs, base_slice, theirs_slice, emit);
    }
    if token_slices_convergent(ours_slice, theirs_slice, ctx.opts.compare_formatting) {
        return emit_side_del_ins_tokens(ctx, EditSide::Ours, base_slice, ours_slice, emit);
    }

    ctx.stats.conflict_count += 1;
    match ctx.opts.conflict_policy {
        MergeConflictPolicy::PreferOurs => {
            emit_side_del_ins_tokens(ctx, EditSide::Ours, base_slice, ours_slice, emit)
        }
        MergeConflictPolicy::PreferTheirs => {
            emit_side_del_ins_tokens(ctx, EditSide::Theirs, base_slice, theirs_slice, emit)
        }
        MergeConflictPolicy::KeepBothAsTracked => {
            let del_author_side = if ours_slice.is_empty() || !theirs_slice.is_empty() {
                EditSide::Ours
            } else {
                EditSide::Theirs
            };
            if !base_slice.is_empty() {
                emit_wrapped_tokens(ctx, del_author_side, EmitKind::Delete, base_slice, emit)?;
            }
            let c_start = *emit.live_cursor;
            if !ours_slice.is_empty() {
                emit_wrapped_tokens(ctx, EditSide::Ours, EmitKind::Insert, ours_slice, emit)?;
            }
            if !theirs_slice.is_empty() {
                emit_wrapped_tokens(ctx, EditSide::Theirs, EmitKind::Insert, theirs_slice, emit)?;
            }
            emit.para_conflicts.push((c_start, *emit.live_cursor));
            Ok(())
        }
    }
}

pub(super) fn emit_side_del_ins_tokens(
    ctx: &mut MergeContext,
    side: EditSide,
    base_slice: &[InlineToken],
    side_slice: &[InlineToken],
    emit: &mut ParaEmitState<'_>,
) -> Result<(), ReviewError> {
    if !base_slice.is_empty() {
        emit_wrapped_tokens(ctx, side, EmitKind::Delete, base_slice, emit)?;
    }
    if !side_slice.is_empty() {
        emit_wrapped_tokens(ctx, side, EmitKind::Insert, side_slice, emit)?;
    }
    Ok(())
}

pub(super) fn emit_wrapped_tokens(
    ctx: &mut MergeContext,
    side: EditSide,
    kind: EmitKind,
    tokens: &[InlineToken],
    emit: &mut ParaEmitState<'_>,
) -> Result<(), ReviewError> {
    let items: Vec<EmittedSpanItem<'_>> = tokens
        .iter()
        .map(|tok| match kind {
            EmitKind::Delete => EmittedSpanItem {
                kind: EmitKind::Delete,
                orig_tok: Some(tok),
                rev_tok: None,
            },
            EmitKind::Insert => EmittedSpanItem {
                kind: EmitKind::Insert,
                orig_tok: None,
                rev_tok: Some(tok),
            },
            EmitKind::Equal => EmittedSpanItem {
                kind: EmitKind::Equal,
                orig_tok: Some(tok),
                rev_tok: Some(tok),
            },
        })
        .collect();
    let rev_part = match side {
        EditSide::Ours => emit.story.ours_part,
        EditSide::Theirs => emit.story.theirs_part,
    };
    let emit_ctx = EmitParaRunCtx {
        builder: emit.story.builder,
        orig_part: emit.story.out_part,
        rev_part,
    };
    let nodes = ctx.run_side_emit(side, |sctx| {
        emit_span_nodes(&items, &emit_ctx, sctx, emit.alloc)
    })?;
    if kind == EmitKind::Insert {
        for n in &nodes {
            if let Some(el) = n.as_element() {
                *emit.live_cursor += elem_utf16_len(el, 0);
            }
        }
    }
    ctx.run_side_emit(side, |sctx| {
        wrap_diff_span_nodes(kind, nodes, &emit_ctx, sctx, emit.alloc, emit.children)
    })
}

pub(super) fn emit_three_way_equal_tokens(
    ctx: &mut MergeContext,
    base_slice: &[InlineToken],
    ours_slice: &[InlineToken],
    theirs_slice: &[InlineToken],
    emit: &mut ParaEmitState<'_>,
) -> Result<bool, ReviewError> {
    let mut changed = false;
    let mut idx = 0usize;
    while idx < base_slice.len() {
        let is_para_atom = matches!(base_slice[idx].payload, TokenPayload::ParaAtom { .. });
        let start = idx;
        idx += 1;
        let first_bucket = equal_token_fmt_bucket(
            &base_slice[start],
            &ours_slice[start],
            &theirs_slice[start],
            ctx.opts.compare_formatting,
        );
        while idx < base_slice.len() && !is_para_atom {
            if matches!(base_slice[idx].payload, TokenPayload::ParaAtom { .. }) {
                break;
            }
            if equal_token_fmt_bucket(
                &base_slice[idx],
                &ours_slice[idx],
                &theirs_slice[idx],
                ctx.opts.compare_formatting,
            ) != first_bucket
            {
                break;
            }
            idx += 1;
        }
        let seg_start_cursor = *emit.live_cursor;
        let (seg_nodes, seg_changed, seg_conflict) = emit_three_way_equal_segment(
            ctx,
            &base_slice[start..idx],
            &ours_slice[start..idx],
            &theirs_slice[start..idx],
            emit.story,
            emit.alloc,
        )?;
        changed |= seg_changed;
        for node in seg_nodes {
            if let Some(el) = node.as_element() {
                *emit.live_cursor += elem_utf16_len(el, 0);
            }
            emit.children.push(node);
        }
        if seg_conflict {
            emit.para_conflicts
                .push((seg_start_cursor, *emit.live_cursor));
        }
    }
    Ok(changed)
}

pub(super) fn equal_token_fmt_bucket<'a>(
    b: &'a InlineToken,
    o: &'a InlineToken,
    t: &'a InlineToken,
    compare_fmt: bool,
) -> (Vec<String>, Vec<String>, Vec<String>, Option<&'a LinkKey>) {
    if compare_fmt {
        (
            b.rpr_sig.clone(),
            o.rpr_sig.clone(),
            t.rpr_sig.clone(),
            b.link_key.as_ref(),
        )
    } else {
        (
            b.rpr_sig.clone(),
            b.rpr_sig.clone(),
            b.rpr_sig.clone(),
            b.link_key.as_ref(),
        )
    }
}

pub(super) fn emit_three_way_equal_segment(
    ctx: &mut MergeContext,
    base_seg: &[InlineToken],
    ours_seg: &[InlineToken],
    theirs_seg: &[InlineToken],
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(Vec<OoxmlNode>, bool, bool), ReviewError> {
    if matches!(base_seg[0].payload, TokenPayload::ParaAtom { .. }) {
        let items: Vec<EmittedSpanItem<'_>> = base_seg
            .iter()
            .zip(ours_seg.iter())
            .map(|(b, o)| EmittedSpanItem {
                kind: EmitKind::Equal,
                orig_tok: Some(b),
                rev_tok: Some(o),
            })
            .collect();
        let emit_ctx = EmitParaRunCtx {
            builder: story.builder,
            orig_part: story.out_part,
            rev_part: story.ours_part,
        };
        let nodes = ctx.run_side_emit(EditSide::Ours, |sctx| {
            emit_span_nodes(&items, &emit_ctx, sctx, alloc)
        })?;
        return Ok((nodes, false, false));
    }

    let (rpr, rpr_changed, rpr_conflict) = merge_prop_container(
        ctx,
        &ThreeWayPropInput {
            local: "rPr",
            base: base_seg[0].rpr.as_deref(),
            ours: ours_seg[0].rpr.as_deref(),
            theirs: theirs_seg[0].rpr.as_deref(),
            live_sect_pr: None,
        },
        story,
        alloc,
    )?;

    let mut run_children = Vec::new();
    if let Some(rp) = rpr
        && !rp.children.is_empty()
    {
        run_children.push(OoxmlNode::Element(rp));
    }

    let mut text_buf = String::new();
    for tok in base_seg {
        if let Some(piece) = token_text_slice(tok) {
            text_buf.push_str(piece);
        } else {
            if !text_buf.is_empty() {
                run_children.push(OoxmlNode::Element(story.builder.text_elem(
                    alloc.alloc(),
                    alloc.alloc(),
                    false,
                    &text_buf,
                )));
                text_buf.clear();
            }
            if let TokenPayload::RunAtom { elem, .. } = &tok.payload {
                run_children.push(OoxmlNode::Element(clone_fresh_ids(elem, alloc)));
            }
        }
    }
    if !text_buf.is_empty() {
        run_children.push(OoxmlNode::Element(story.builder.text_elem(
            alloc.alloc(),
            alloc.alloc(),
            false,
            &text_buf,
        )));
    }

    let run = story
        .builder
        .elem(alloc.alloc(), NodeKind::Run, "r", Vec::new(), run_children);
    let mut nodes = vec![OoxmlNode::Element(run)];
    if let Some(shell) = &base_seg[0].link_shell {
        let link_el = clone_base_link_shell(shell, nodes, story.builder, alloc);
        nodes = vec![OoxmlNode::Element(link_el)];
    }
    Ok((nodes, rpr_changed, rpr_conflict))
}

pub(super) fn clone_base_link_shell(
    shell: &OoxmlElement,
    children: Vec<OoxmlNode>,
    builder: &WmlCtx,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let attrs: Vec<OoxmlAttribute> = shell
        .attributes
        .iter()
        .filter(|a| !is_rsid_attr(a))
        .map(|a| {
            if a.namespace == XmlNamespace::Wml {
                builder.attr(&a.local_name, a.value.as_ref())
            } else {
                a.clone()
            }
        })
        .collect();
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: shell.kind,
        prefix_tag: builder.prefix_tag,
        namespace: XmlNamespace::Wml,
        local_name: Arc::clone(&shell.local_name),
        meta: shell.meta.clone(),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

// ---------------------------------------------------------------------------
// 3-way property container merging
// ---------------------------------------------------------------------------

pub(super) fn merge_prop_container(
    ctx: &mut MergeContext,
    input: &ThreeWayPropInput<'_>,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(Option<Arc<OoxmlElement>>, bool, bool), ReviewError> {
    let ignore_sect = input.local == "pPr";
    let kind = prop_container_kind(input.local);

    if !ctx.opts.compare_formatting {
        let mut nodes = clean_prop_children(input.base, ignore_sect, alloc);
        if let Some(sp) = input.live_sect_pr.clone() {
            nodes.push(OoxmlNode::Element(strip_rsid_attrs(&sp, alloc)));
        }
        let sorted = sort_prop_children(input.local, nodes);
        return Ok((
            (!sorted.is_empty()).then(|| {
                story
                    .builder
                    .elem(alloc.alloc(), kind, input.local, vec![], sorted)
            }),
            false,
            false,
        ));
    }

    let base_fctx = Some(ctx.base_fp_ctx(story.out_part));
    let ours_fctx = Some(ctx.side_fp_ctx(EditSide::Ours, story.ours_part));
    let theirs_fctx = Some(ctx.side_fp_ctx(EditSide::Theirs, story.theirs_part));

    let o_changed =
        !props_equal_with_ctx(input.base, input.ours, ignore_sect, base_fctx, ours_fctx);
    let t_changed = !props_equal_with_ctx(
        input.base,
        input.theirs,
        ignore_sect,
        base_fctx,
        theirs_fctx,
    );

    if !o_changed && !t_changed {
        let mut nodes = clean_prop_children(input.base, ignore_sect, alloc);
        if let Some(sp) = input.live_sect_pr.clone() {
            nodes.push(OoxmlNode::Element(strip_rsid_attrs(&sp, alloc)));
        }
        let sorted = sort_prop_children(input.local, nodes);
        return Ok((
            (!sorted.is_empty()).then(|| {
                story
                    .builder
                    .elem(alloc.alloc(), kind, input.local, vec![], sorted)
            }),
            false,
            false,
        ));
    }

    if !t_changed
        || (o_changed
            && props_equal_with_ctx(
                input.ours,
                input.theirs,
                ignore_sect,
                ours_fctx,
                theirs_fctx,
            ))
    {
        let side_in = SidePropInput {
            local: input.local,
            orig: input.base,
            rev: input.ours,
            live_sect_pr: input.live_sect_pr.clone(),
        };
        let (c, chg) = run_side_prop_diff(ctx, EditSide::Ours, &side_in, story, alloc)?;
        return Ok((c, chg, false));
    }

    if !o_changed {
        let side_in = SidePropInput {
            local: input.local,
            orig: input.base,
            rev: input.theirs,
            live_sect_pr: input.live_sect_pr.clone(),
        };
        let (c, chg) = run_side_prop_diff(ctx, EditSide::Theirs, &side_in, story, alloc)?;
        return Ok((c, chg, false));
    }

    merge_both_changed_props(ctx, input, story, alloc)
}

pub(super) fn run_side_prop_diff(
    ctx: &mut MergeContext,
    side: EditSide,
    prop_in: &SidePropInput<'_>,
    story: MergeStoryParts<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(Option<Arc<OoxmlElement>>, bool), ReviewError> {
    let rev_part = match side {
        EditSide::Ours => story.ours_part,
        EditSide::Theirs => story.theirs_part,
    };
    let input = PropDiffInput {
        local: prop_in.local,
        orig: prop_in.orig,
        rev: prop_in.rev,
        live_sect_pr: prop_in.live_sect_pr.clone(),
        src_rev_part: rev_part,
        dst_part: story.out_part,
    };
    ctx.run_side_emit(side, |sctx| {
        build_diffed_prop_container(&input, story.builder, sctx, alloc)
    })
}

pub(super) fn group_prop_nodes_by_key(
    nodes: Vec<OoxmlNode>,
    fctx: Option<FingerprintCtx<'_>>,
) -> BTreeMap<(String, String), (Vec<OoxmlNode>, Vec<String>)> {
    let mut map: BTreeMap<(String, String), (Vec<OoxmlNode>, Vec<String>)> = BTreeMap::new();
    for node in nodes {
        let Some(ce) = node.as_element() else {
            continue;
        };
        let key = (
            ce.namespace.as_str().to_owned(),
            ce.local_name.as_ref().to_owned(),
        );
        let sig = node_fingerprint_with_ctx(&node, 0, fctx);
        let entry = map.entry(key).or_default();
        entry.0.push(node);
        entry.1.push(sig);
    }
    for (_, sigs) in map.values_mut() {
        sigs.sort();
    }
    map
}
