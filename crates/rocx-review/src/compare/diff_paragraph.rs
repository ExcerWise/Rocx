use super::{
    Arc, BTreeMap, DiffOp, EmitKind, EmitParaRunCtx, EmittedSpanItem, FingerprintCtx, InlineToken,
    LinkKey, MAX_COMPARE_TOKENS_PER_PARA, MAX_DIFF_EDIT_STEPS, NodeIdAllocator, NodeKind,
    OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlText, ParaDiffResult, PartId,
    PropDiffInput, ReviewError, SideCompareCtx, TargetMode, TokenAccumulator, TokenMatchKey,
    TokenPayload, WmlCtx, XmlNamespace, bounded_myers_diff, build_diffed_prop_container,
    canonical_rel_attr_sig, clean_prop_children, clone_revised_subtree, elem_fingerprint_with_ctx,
    format_fingerprint_attr, is_rsid_attr, is_transient_wml_meta, props_equal_with_ctx,
    remap_relationship_id, text_needs_xml_space_preserve, xml_space_preserve_attr,
};

pub(crate) fn clone_orig_to_deleted(
    elem: &OoxmlElement,
    builder: &WmlCtx,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    if elem.kind == NodeKind::Text
        || (elem.namespace == XmlNamespace::Wml && elem.local_name.as_ref() == "t")
    {
        let mut text = String::new();
        for c in &elem.children {
            if let Some(t) = c.as_text() {
                text.push_str(&t.value);
            }
        }
        return builder.text_elem(alloc.alloc(), alloc.alloc(), true, &text);
    }
    if elem.kind == NodeKind::InstrText
        || (elem.namespace == XmlNamespace::Wml && elem.local_name.as_ref() == "instrText")
    {
        let mut text = String::new();
        for c in &elem.children {
            if let Some(t) = c.as_text() {
                text.push_str(&t.value);
            }
        }
        let mut attrs = Vec::new();
        if text_needs_xml_space_preserve(&text) {
            attrs.push(xml_space_preserve_attr());
        }
        let leaf = OoxmlNode::Text(Arc::new(OoxmlText {
            id: alloc.alloc(),
            value: Box::from(text),
        }));
        return builder.generic_wml(alloc.alloc(), "delInstrText", attrs, vec![leaf]);
    }

    let children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| match c {
            OoxmlNode::Text(t) => OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: t.value.clone(),
            })),
            OoxmlNode::Element(ce) => OoxmlNode::Element(clone_orig_to_deleted(ce, builder, alloc)),
        })
        .collect();
    let attrs: Vec<OoxmlAttribute> = elem
        .attributes
        .iter()
        .filter(|a| !is_rsid_attr(a))
        .cloned()
        .collect();

    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: elem.meta.clone(),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(crate) fn clone_fresh_ids(
    elem: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| match c {
            OoxmlNode::Text(t) => OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: t.value.clone(),
            })),
            OoxmlNode::Element(ce) => OoxmlNode::Element(clone_fresh_ids(ce, alloc)),
        })
        .collect();
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: elem.meta.clone(),
        attributes: elem.attributes.clone(),
        children: children.into_boxed_slice(),
    })
}

pub(super) fn build_link_key(link: &OoxmlElement, fctx: FingerprintCtx<'_>) -> LinkKey {
    let mut resolved_target = None;
    let mut attrs_sig = Vec::new();
    for attr in &link.attributes {
        if attr.namespace == XmlNamespace::Rels && attr.local_name.as_ref() == "id" {
            resolved_target = Some(canonical_rel_attr_sig(fctx, &attr.value));
            continue;
        }
        if is_rsid_attr(attr) {
            continue;
        }
        attrs_sig.push(format_fingerprint_attr(link, attr, Some(fctx)));
    }
    attrs_sig.sort();
    LinkKey {
        attrs_sig,
        resolved_target,
    }
}

pub(super) fn push_text_tokens(
    text: &str,
    rpr: &Option<Arc<OoxmlElement>>,
    rpr_sig: &[String],
    link_shell: &Option<Arc<OoxmlElement>>,
    link_key: &Option<LinkKey>,
    out: &mut Vec<InlineToken>,
) {
    let mut chars = text.char_indices().peekable();
    while let Some((start, ch)) = chars.next() {
        let payload = if ch.is_whitespace() {
            let mut end = start + ch.len_utf8();
            while let Some(&(idx, next_ch)) = chars.peek() {
                if next_ch.is_whitespace() {
                    end = idx + next_ch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            TokenPayload::Space(text[start..end].to_owned())
        } else if ch.is_alphanumeric() || ch == '_' {
            let mut end = start + ch.len_utf8();
            while let Some(&(idx, next_ch)) = chars.peek() {
                if next_ch.is_alphanumeric() || next_ch == '_' {
                    end = idx + next_ch.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            TokenPayload::Word(text[start..end].to_owned())
        } else {
            // Single scalar value: supplementary-plane surrogate pairs (emojis) stay intact.
            TokenPayload::Punct(ch.to_string())
        };
        out.push(InlineToken {
            payload,
            rpr: rpr.clone(),
            rpr_sig: rpr_sig.to_vec(),
            link_shell: link_shell.clone(),
            link_key: link_key.clone(),
        });
    }
}

pub(super) fn flush_pending_text(
    pending: &mut String,
    rpr: &Option<Arc<OoxmlElement>>,
    rpr_sig: &[String],
    link_shell: &Option<Arc<OoxmlElement>>,
    link_key: &Option<LinkKey>,
    out: &mut Vec<InlineToken>,
) {
    if !pending.is_empty() {
        push_text_tokens(pending, rpr, rpr_sig, link_shell, link_key, out);
        pending.clear();
    }
}

pub(crate) fn tokenize_paragraph(
    para: &OoxmlElement,
    fctx: FingerprintCtx<'_>,
) -> Vec<InlineToken> {
    let mut acc = TokenAccumulator::new(fctx);
    acc.walk_para_children(&para.children, None, None);
    acc.flush();
    acc.tokens
}

pub(crate) fn find_ppr(para: &OoxmlElement) -> Option<&Arc<OoxmlElement>> {
    para.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::ParagraphProperties || c.is_wml("pPr"))
}

pub(crate) fn extract_ppr_sect_pr(ppr: Option<&OoxmlElement>) -> Option<Arc<OoxmlElement>> {
    ppr.and_then(|p| {
        p.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|c| c.is_wml("sectPr"))
            .cloned()
    })
}

pub(super) fn sect_child_sig(
    ce: &OoxmlElement,
    pkg: &OoxmlPackage,
    owner_part: &PartId,
    hf_alias: Option<&BTreeMap<PartId, PartId>>,
) -> String {
    if ce.namespace == XmlNamespace::Wml
        && matches!(
            ce.local_name.as_ref(),
            "headerReference" | "footerReference"
        )
        && let Some(rid) = ce.attr(&XmlNamespace::Rels, "id")
        && let Some(rel) = pkg.relationships().find_by_id(Some(owner_part), rid)
        && rel.target_mode == TargetMode::Internal
        && let Some(target) = &rel.resolved_target
    {
        let canonical = hf_alias.and_then(|m| m.get(target)).unwrap_or(target);
        let hf_type = ce.wml_attr("type").unwrap_or("default");
        return format!("hf:{}:{hf_type}:{}", ce.local_name, canonical.as_str());
    }
    elem_fingerprint_with_ctx(
        ce,
        0,
        Some(FingerprintCtx {
            pkg,
            part_id: owner_part,
            hf_alias,
            num_id_remap: None,
            note_id_remap: None,
        }),
    )
}

pub(crate) fn sect_pr_signature(
    sect: &OoxmlElement,
    pkg: &OoxmlPackage,
    owner_part: &PartId,
    hf_alias: Option<&BTreeMap<PartId, PartId>>,
) -> (Vec<String>, Vec<String>) {
    let mut attrs: Vec<String> = sect
        .attributes
        .iter()
        .filter(|a| !is_rsid_attr(a))
        .map(|a| format!("{}|{}={}", a.namespace.as_str(), a.local_name, a.value))
        .collect();
    attrs.sort();
    let mut children: Vec<String> = sect
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|ce| !is_transient_wml_meta(ce, false))
        .map(|ce| sect_child_sig(ce, pkg, owner_part, hf_alias))
        .collect();
    children.sort();
    (attrs, children)
}

pub(crate) fn sect_pr_semantically_equal(
    orig: Option<&OoxmlElement>,
    rev: Option<&OoxmlElement>,
    orig_part: &PartId,
    rev_part: &PartId,
    ctx: &SideCompareCtx<'_>,
) -> bool {
    match (orig, rev) {
        (None, None) => true,
        (Some(o), Some(r)) => {
            sect_pr_signature(o, ctx.out_pkg, orig_part, None)
                == sect_pr_signature(
                    r,
                    &ctx.side.rev_flat,
                    rev_part,
                    Some(&ctx.side.matched_hf_rev_to_out),
                )
        }
        _ => false,
    }
}

pub(super) fn group_diff_ops_for_emit<'a>(
    ops: &[DiffOp],
    orig_tokens: &'a [InlineToken],
    rev_tokens: &'a [InlineToken],
) -> Vec<Vec<EmittedSpanItem<'a>>> {
    let mut runs: Vec<Vec<EmittedSpanItem<'a>>> = Vec::new();
    let mut idx = 0usize;
    while idx < ops.len() {
        if let DiffOp::Equal(i, j) = ops[idx] {
            let mut eq_group = vec![EmittedSpanItem {
                kind: EmitKind::Equal,
                orig_tok: Some(&orig_tokens[i]),
                rev_tok: Some(&rev_tokens[j]),
            }];
            idx += 1;
            while idx < ops.len() {
                if let DiffOp::Equal(ni, nj) = ops[idx] {
                    eq_group.push(EmittedSpanItem {
                        kind: EmitKind::Equal,
                        orig_tok: Some(&orig_tokens[ni]),
                        rev_tok: Some(&rev_tokens[nj]),
                    });
                    idx += 1;
                } else {
                    break;
                }
            }
            runs.push(eq_group);
            continue;
        }
        let mut dels = Vec::new();
        let mut inss = Vec::new();
        while idx < ops.len() && !matches!(ops[idx], DiffOp::Equal(_, _)) {
            match ops[idx] {
                DiffOp::Delete(i) => dels.push(EmittedSpanItem {
                    kind: EmitKind::Delete,
                    orig_tok: Some(&orig_tokens[i]),
                    rev_tok: None,
                }),
                DiffOp::Insert(j) => inss.push(EmittedSpanItem {
                    kind: EmitKind::Insert,
                    orig_tok: None,
                    rev_tok: Some(&rev_tokens[j]),
                }),
                DiffOp::Equal(_, _) => break,
            }
            idx += 1;
        }
        if !dels.is_empty() {
            runs.push(dels);
        }
        if !inss.is_empty() {
            runs.push(inss);
        }
    }
    runs
}

pub(super) fn resolve_token_rpr(
    item: &EmittedSpanItem<'_>,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Option<Arc<OoxmlElement>>, ReviewError> {
    match item.kind {
        EmitKind::Delete => Ok(item.orig_tok.and_then(|t| t.rpr.as_ref()).map(|r| {
            let clean = clean_prop_children(Some(r), false, alloc);
            emit_ctx
                .builder
                .elem(alloc.alloc(), NodeKind::RunProperties, "rPr", vec![], clean)
        })),
        EmitKind::Insert => {
            let Some(r) = item.rev_tok.and_then(|t| t.rpr.as_ref()) else {
                return Ok(None);
            };
            let mut sync = ctx.sync_ctx();
            let clean_r = clone_revised_subtree(
                r,
                emit_ctx.builder,
                &mut sync,
                emit_ctx.rev_part,
                emit_ctx.orig_part,
                alloc,
            )?;
            let inner = clean_prop_children(Some(&clean_r), false, alloc);
            Ok((!inner.is_empty()).then(|| {
                emit_ctx
                    .builder
                    .elem(alloc.alloc(), NodeKind::RunProperties, "rPr", vec![], inner)
            }))
        }
        EmitKind::Equal => {
            let orig_rpr = item.orig_tok.and_then(|t| t.rpr.as_deref());
            let rev_rpr = item.rev_tok.and_then(|t| t.rpr.as_deref());
            let input = PropDiffInput {
                local: "rPr",
                orig: orig_rpr,
                rev: rev_rpr,
                live_sect_pr: None,
                src_rev_part: emit_ctx.rev_part,
                dst_part: emit_ctx.orig_part,
            };
            let (rpr, _) = build_diffed_prop_container(&input, emit_ctx.builder, ctx, alloc)?;
            Ok(rpr)
        }
    }
}

pub(crate) fn token_text_slice(tok: &InlineToken) -> Option<&str> {
    match &tok.payload {
        TokenPayload::Word(s) | TokenPayload::Space(s) | TokenPayload::Punct(s) => Some(s.as_str()),
        TokenPayload::RunAtom { .. } | TokenPayload::ParaAtom { .. } => None,
    }
}

pub(crate) fn item_fmt_bucket(
    item: &EmittedSpanItem<'_>,
    compare_formatting: bool,
) -> (Vec<String>, Vec<String>, Option<LinkKey>) {
    let orig_sig = item.orig_tok.map(|t| t.rpr_sig.clone()).unwrap_or_default();
    let rev_sig = if compare_formatting || item.orig_tok.is_none() {
        item.rev_tok.map(|t| t.rpr_sig.clone()).unwrap_or_default()
    } else {
        orig_sig.clone()
    };
    let link = item
        .orig_tok
        .or(item.rev_tok)
        .and_then(|t| t.link_key.clone());
    (orig_sig, rev_sig, link)
}

pub(super) fn emit_atom_node(
    tok: &InlineToken,
    deleted: bool,
    from_revised: bool,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(bool, Arc<OoxmlElement>), ReviewError> {
    let is_para_atom = matches!(tok.payload, TokenPayload::ParaAtom { .. });
    let elem = match &tok.payload {
        TokenPayload::RunAtom { elem, .. } | TokenPayload::ParaAtom { elem, .. } => elem,
        TokenPayload::Word(_) | TokenPayload::Space(_) | TokenPayload::Punct(_) => {
            unreachable!("only atom payloads reach emit_atom_node")
        }
    };
    let cloned = if deleted {
        clone_orig_to_deleted(elem, emit_ctx.builder, alloc)
    } else if from_revised {
        let mut sync = ctx.sync_ctx();
        clone_revised_subtree(
            elem,
            emit_ctx.builder,
            &mut sync,
            emit_ctx.rev_part,
            emit_ctx.orig_part,
            alloc,
        )?
    } else {
        clone_fresh_ids(elem, alloc)
    };
    Ok((is_para_atom, cloned))
}

pub(super) fn item_token<'a>(
    item: &'a EmittedSpanItem<'a>,
) -> Result<&'a InlineToken, ReviewError> {
    item.orig_tok.or(item.rev_tok).ok_or_else(|| {
        ReviewError::InvalidInput("internal compare invariant: emitted item missing token".into())
    })
}

pub(super) fn emit_run_segment(
    segment: &[&EmittedSpanItem<'_>],
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    let deleted = segment[0].kind == EmitKind::Delete;
    let from_revised = segment[0].kind == EmitKind::Insert;
    let rep_tok = item_token(segment[0])?;

    if matches!(rep_tok.payload, TokenPayload::ParaAtom { .. }) {
        let mut nodes = Vec::with_capacity(segment.len());
        for item in segment {
            let tok = item_token(item)?;
            let (_, el) = emit_atom_node(tok, deleted, from_revised, emit_ctx, ctx, alloc)?;
            nodes.push(OoxmlNode::Element(el));
        }
        return Ok(nodes);
    }

    let rpr = resolve_token_rpr(segment[0], emit_ctx, ctx, alloc)?;
    let mut run_children = Vec::new();
    if let Some(rp) = rpr
        && !rp.children.is_empty()
    {
        run_children.push(OoxmlNode::Element(rp));
    }

    let mut text_buf = String::new();
    for item in segment {
        let tok = item_token(item)?;
        if let Some(piece) = token_text_slice(tok) {
            text_buf.push_str(piece);
        } else {
            if !text_buf.is_empty() {
                run_children.push(OoxmlNode::Element(emit_ctx.builder.text_elem(
                    alloc.alloc(),
                    alloc.alloc(),
                    deleted,
                    &text_buf,
                )));
                text_buf.clear();
            }
            let (_, atom) = emit_atom_node(tok, deleted, from_revised, emit_ctx, ctx, alloc)?;
            run_children.push(OoxmlNode::Element(atom));
        }
    }
    if !text_buf.is_empty() {
        run_children.push(OoxmlNode::Element(emit_ctx.builder.text_elem(
            alloc.alloc(),
            alloc.alloc(),
            deleted,
            &text_buf,
        )));
    }

    let run = emit_ctx
        .builder
        .elem(alloc.alloc(), NodeKind::Run, "r", Vec::new(), run_children);
    Ok(vec![OoxmlNode::Element(run)])
}

pub(super) fn opt_arc_elem_ptr_eq(
    a: Option<&Arc<OoxmlElement>>,
    b: Option<&Arc<OoxmlElement>>,
) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => Arc::ptr_eq(x, y),
        _ => false,
    }
}

pub(super) fn items_share_arc_style(a: &EmittedSpanItem<'_>, b: &EmittedSpanItem<'_>) -> bool {
    opt_arc_elem_ptr_eq(
        a.orig_tok.and_then(|t| t.rpr.as_ref()),
        b.orig_tok.and_then(|t| t.rpr.as_ref()),
    ) && opt_arc_elem_ptr_eq(
        a.rev_tok.and_then(|t| t.rpr.as_ref()),
        b.rev_tok.and_then(|t| t.rpr.as_ref()),
    ) && a.orig_tok.or(a.rev_tok).and_then(|t| t.link_key.as_ref())
        == b.orig_tok.or(b.rev_tok).and_then(|t| t.link_key.as_ref())
}

pub(crate) fn emit_span_nodes(
    span: &[EmittedSpanItem<'_>],
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    let mut out = Vec::new();
    let mut idx = 0usize;
    while idx < span.len() {
        let first_para_atom = matches!(
            span[idx].orig_tok.or(span[idx].rev_tok).map(|t| &t.payload),
            Some(TokenPayload::ParaAtom { .. })
        );
        let start = idx;
        idx += 1;
        let mut first_bucket = None;
        while idx < span.len() && !first_para_atom {
            let next_para_atom = matches!(
                span[idx].orig_tok.or(span[idx].rev_tok).map(|t| &t.payload),
                Some(TokenPayload::ParaAtom { .. })
            );
            if next_para_atom {
                break;
            }
            if !items_share_arc_style(&span[start], &span[idx]) {
                let first = first_bucket
                    .get_or_insert_with(|| item_fmt_bucket(&span[start], ctx.compare_formatting));
                if item_fmt_bucket(&span[idx], ctx.compare_formatting) != *first {
                    break;
                }
            }
            idx += 1;
        }
        let slice_refs: Vec<&EmittedSpanItem<'_>> = span[start..idx].iter().collect();
        let run_nodes = emit_run_segment(&slice_refs, emit_ctx, ctx, alloc)?;
        let rep = item_token(&span[start])?;
        if let Some(shell) = &rep.link_shell {
            let from_revised = span[start].kind == EmitKind::Insert;
            let link_el = clone_link_shell_with_children(
                shell,
                run_nodes,
                from_revised,
                emit_ctx,
                ctx,
                alloc,
            )?;
            out.push(OoxmlNode::Element(link_el));
        } else {
            out.extend(run_nodes);
        }
    }
    Ok(out)
}

pub(super) fn clone_link_shell_with_children(
    shell: &OoxmlElement,
    children: Vec<OoxmlNode>,
    from_revised: bool,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, ReviewError> {
    let mut attrs = Vec::with_capacity(shell.attributes.len());
    for a in &shell.attributes {
        if is_rsid_attr(a) {
            continue;
        }
        if a.namespace == XmlNamespace::Rels && from_revised {
            let mut sync = ctx.sync_ctx();
            if let Some(mapped) =
                remap_relationship_id(&mut sync, emit_ctx.rev_part, emit_ctx.orig_part, &a.value)?
            {
                attrs.push(OoxmlAttribute::new(
                    XmlNamespace::Rels,
                    Arc::clone(&a.local_name),
                    a.prefix.clone(),
                    mapped,
                ));
            }
        } else if a.namespace == XmlNamespace::Wml {
            attrs.push(emit_ctx.builder.attr(&a.local_name, a.value.as_ref()));
        } else {
            attrs.push(a.clone());
        }
    }
    Ok(Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: shell.kind,
        prefix_tag: emit_ctx.builder.prefix_tag,
        namespace: XmlNamespace::Wml,
        local_name: Arc::clone(&shell.local_name),
        meta: shell.meta.clone(),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    }))
}

pub(super) fn paragraph_ops_have_rpr_edit(
    ops: &[DiffOp],
    orig_tokens: &[InlineToken],
    rev_tokens: &[InlineToken],
) -> bool {
    ops.iter().any(|op| {
        if let DiffOp::Equal(i, j) = *op {
            orig_tokens[i].rpr_sig != rev_tokens[j].rpr_sig
        } else {
            false
        }
    })
}

pub(crate) fn wrap_diff_span_nodes(
    span_kind: EmitKind,
    nodes: Vec<OoxmlNode>,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
    children: &mut Vec<OoxmlNode>,
) -> Result<(), ReviewError> {
    if nodes.is_empty() {
        return Ok(());
    }
    match span_kind {
        EmitKind::Equal => children.extend(nodes),
        EmitKind::Delete | EmitKind::Insert => {
            let rev_id = ctx.alloc_rev_id()?;
            let attrs = emit_ctx.builder.rev_attrs(&rev_id, ctx.author, ctx.date);
            let (kind, local) = if span_kind == EmitKind::Delete {
                (NodeKind::RevisionDelete, "del")
            } else {
                (NodeKind::RevisionInsert, "ins")
            };
            let el = emit_ctx
                .builder
                .elem(alloc.alloc(), kind, local, attrs, nodes);
            children.push(OoxmlNode::Element(el));
        }
    }
    Ok(())
}

pub(crate) fn diff_paragraph(
    orig_para: &OoxmlElement,
    rev_para: &OoxmlElement,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<ParaDiffResult, ReviewError> {
    let orig_ppr = find_ppr(orig_para).map(Arc::as_ref);
    let rev_ppr = find_ppr(rev_para).map(Arc::as_ref);
    let orig_sect = extract_ppr_sect_pr(orig_ppr);
    let rev_sect = extract_ppr_sect_pr(rev_ppr);
    if !sect_pr_semantically_equal(
        orig_sect.as_deref(),
        rev_sect.as_deref(),
        emit_ctx.orig_part,
        emit_ctx.rev_part,
        ctx,
    ) {
        return Ok(ParaDiffResult::ReplaceWholeBlock);
    }

    let orig_tokens = tokenize_paragraph(orig_para, ctx.orig_fp_ctx(emit_ctx.orig_part));
    let rev_tokens = tokenize_paragraph(rev_para, ctx.rev_fp_ctx(emit_ctx.rev_part));
    if orig_tokens.len() > MAX_COMPARE_TOKENS_PER_PARA
        || rev_tokens.len() > MAX_COMPARE_TOKENS_PER_PARA
    {
        return Ok(ParaDiffResult::FallbackWholeBlock);
    }

    let orig_keys: Vec<TokenMatchKey> = orig_tokens.iter().map(InlineToken::match_key).collect();
    let rev_keys: Vec<TokenMatchKey> = rev_tokens.iter().map(InlineToken::match_key).collect();
    let Some(ops) = bounded_myers_diff(&orig_keys, &rev_keys, MAX_DIFF_EDIT_STEPS) else {
        return Ok(ParaDiffResult::FallbackWholeBlock);
    };

    let has_text_edit = ops.iter().any(|op| !matches!(op, DiffOp::Equal(_, _)));
    let has_rpr_edit =
        ctx.compare_formatting && paragraph_ops_have_rpr_edit(&ops, &orig_tokens, &rev_tokens);
    let has_ppr_edit = ctx.compare_formatting
        && !props_equal_with_ctx(
            orig_ppr,
            rev_ppr,
            true,
            Some(ctx.orig_fp_ctx(emit_ctx.orig_part)),
            Some(ctx.rev_fp_ctx(emit_ctx.rev_part)),
        );

    if !has_text_edit && !has_rpr_edit && !has_ppr_edit {
        return Ok(ParaDiffResult::Unchanged(clone_fresh_ids(orig_para, alloc)));
    }

    let (new_ppr, _) = build_diffed_prop_container(
        &PropDiffInput {
            local: "pPr",
            orig: orig_ppr,
            rev: rev_ppr,
            live_sect_pr: orig_sect,
            src_rev_part: emit_ctx.rev_part,
            dst_part: emit_ctx.orig_part,
        },
        emit_ctx.builder,
        ctx,
        alloc,
    )?;

    let mut children = Vec::new();
    if let Some(ppr) = new_ppr {
        children.push(OoxmlNode::Element(ppr));
    }
    let runs = group_diff_ops_for_emit(&ops, &orig_tokens, &rev_tokens);
    for span in runs {
        let span_kind = span[0].kind;
        let nodes = emit_span_nodes(&span, emit_ctx, ctx, alloc)?;
        wrap_diff_span_nodes(span_kind, nodes, emit_ctx, ctx, alloc, &mut children)?;
    }

    ctx.stats.modified_paragraphs += 1;
    let para_el = emit_ctx.builder.elem(
        alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        children,
    );
    Ok(ParaDiffResult::Modified(para_el))
}
