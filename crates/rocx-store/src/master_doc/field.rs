use super::{
    Arc, BTreeMap, BTreeSet, ChapterRemapCtx, ElementMeta, EngineError, ExpandedSubdocProjection,
    FieldInstrToken, MAX_MASTER_SUBDOCS, MAX_WALK_DEPTH, NodeId, NodeIdAllocator, NodeKind,
    OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlText, REL_TYPE_SUBDOCUMENT,
    StoreError, TargetMode, WmlBuilder, XmlNamespace, adapt_element_fresh, add_relationship,
    add_relationship_preserving_id, body_has_r_conflict, ensure_part, ensure_part_rels_binding,
    find_body, gc_unreferenced_main_hf_parts, make_subdoc_element, map_rej_to_store_err,
    replace_element_in_part, validate_ncname, validate_package_invariants,
    validate_subdoc_target_path,
};

pub(super) fn adapt_existing_elem_wml_attr(
    elem: &OoxmlElement,
    attr_local: &str,
    new_val: &str,
    builder: &WmlBuilder,
) -> Arc<OoxmlElement> {
    let mut attrs = Vec::with_capacity(elem.attributes.len() + 1);
    let mut replaced = false;
    for a in &elem.attributes {
        if a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == attr_local {
            attrs.push(builder.attr(attr_local, new_val));
            replaced = true;
        } else {
            attrs.push(a.clone());
        }
    }
    if !replaced {
        attrs.push(builder.attr(attr_local, new_val));
    }
    elem.with_attributes(attrs)
}

pub(super) fn scan_quoted_field_token(
    instr: &str,
    quote_start: usize,
) -> Option<(FieldInstrToken, usize)> {
    let inner_start = quote_start + 1;
    let mut value = String::new();
    let mut has_escapes = false;
    let mut chars = instr[inner_start..].char_indices().peekable();
    while let Some((idx, ch)) = chars.next() {
        if ch == '"' {
            let end_cursor = inner_start + idx + 1;
            let (replace_start, replace_end) = if has_escapes {
                (quote_start, end_cursor)
            } else {
                (inner_start, inner_start + idx)
            };
            return Some((
                FieldInstrToken {
                    replace_start,
                    replace_end,
                    value,
                    quoted: true,
                    has_escapes,
                },
                end_cursor,
            ));
        }
        if ch == '\\'
            && let Some(&(_, next)) = chars.peek()
            && matches!(next, '"' | '\\')
        {
            chars.next();
            value.push(next);
            has_escapes = true;
            continue;
        }
        value.push(ch);
    }
    None
}

pub(super) fn scan_unquoted_field_token(
    instr: &str,
    tok_start: usize,
) -> Option<(FieldInstrToken, usize)> {
    let mut end_rel = 0usize;
    let mut chars = instr[tok_start..].char_indices();
    if let Some((idx, ch)) = chars.next() {
        end_rel = idx + ch.len_utf8();
        if ch == '\\' {
            if let Some((n_idx, n_ch)) = chars.next()
                && !n_ch.is_whitespace()
            {
                end_rel = n_idx + n_ch.len_utf8();
            }
        } else {
            for (c_idx, c_ch) in chars {
                if c_ch.is_whitespace() || c_ch == '\\' {
                    break;
                }
                end_rel = c_idx + c_ch.len_utf8();
            }
        }
    }
    if end_rel == 0 {
        return None;
    }
    let tok_end = tok_start + end_rel;
    Some((
        FieldInstrToken {
            replace_start: tok_start,
            replace_end: tok_end,
            value: instr[tok_start..tok_end].to_owned(),
            quoted: false,
            has_escapes: false,
        },
        tok_end,
    ))
}

pub(super) fn next_field_token(instr: &str, cursor: &mut usize) -> Option<FieldInstrToken> {
    let ws_skip = instr[*cursor..]
        .char_indices()
        .find(|(_, c)| !c.is_whitespace())
        .map(|(i, _)| i)?;
    *cursor += ws_skip;
    let (tok, next_cursor) = if instr[*cursor..].starts_with('"') {
        scan_quoted_field_token(instr, *cursor)?
    } else {
        scan_unquoted_field_token(instr, *cursor)?
    };
    *cursor = next_cursor;
    Some(tok)
}

pub(super) fn field_switch_takes_arg(kw: &str, sw: &str) -> bool {
    let lower = sw.to_ascii_lowercase();
    matches!(lower.as_str(), "\\*" | "\\#" | "\\@")
        || (kw.eq_ignore_ascii_case("CITATION")
            && matches!(
                lower.as_str(),
                "\\l" | "\\p" | "\\f" | "\\s" | "\\v" | "\\m"
            ))
}

pub(super) fn escape_field_quotes(val: &str) -> String {
    let mut out = String::with_capacity(val.len() + 2);
    out.push('"');
    for ch in val.chars() {
        if matches!(ch, '"' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

pub(super) fn find_field_target_replacement(
    instr: &str,
    ctx: &ChapterRemapCtx,
) -> Option<(usize, usize, String)> {
    let mut cursor = 0usize;
    let kw_tok = next_field_token(instr, &mut cursor)?;
    let kw = kw_tok.value.as_str();
    let is_citation = kw.eq_ignore_ascii_case("CITATION");
    let is_ref = kw.eq_ignore_ascii_case("REF")
        || kw.eq_ignore_ascii_case("PAGEREF")
        || kw.eq_ignore_ascii_case("NOTEREF");
    if !is_citation && !is_ref {
        return None;
    }

    while let Some(tok) = next_field_token(instr, &mut cursor) {
        if !tok.quoted && tok.value.starts_with('\\') {
            if field_switch_takes_arg(kw, &tok.value) {
                let _ = next_field_token(instr, &mut cursor)?;
            }
            continue;
        }
        let mapped = if is_citation {
            ctx.bib_tag_map.get(&tok.value)
        } else {
            ctx.bm_name_map.get(&tok.value)
        }?;
        let replacement = if tok.quoted && tok.has_escapes {
            escape_field_quotes(mapped)
        } else {
            mapped.clone()
        };
        return Some((tok.replace_start, tok.replace_end, replacement));
    }
    None
}

pub(super) fn rewrite_field_instruction(instr: &str, ctx: &ChapterRemapCtx) -> Option<String> {
    let (start, end, new_tok) = find_field_target_replacement(instr, ctx)?;
    let mut out = String::with_capacity(instr.len() + new_tok.len());
    out.push_str(&instr[..start]);
    out.push_str(&new_tok);
    out.push_str(&instr[end..]);
    Some(out)
}

pub(super) fn collect_segments_rewrite(
    segs: &[(NodeId, String)],
    ctx: &ChapterRemapCtx,
    out: &mut BTreeMap<NodeId, String>,
) {
    if segs.is_empty() {
        return;
    }
    let total_len: usize = segs.iter().map(|(_, s)| s.len()).sum();
    let mut full = String::with_capacity(total_len);
    for (_, s) in segs {
        full.push_str(s);
    }
    let Some((span_start, span_end, new_tok)) = find_field_target_replacement(&full, ctx) else {
        return;
    };
    if span_start >= span_end {
        return;
    }
    let mut offset = 0usize;
    let mut inserted = false;
    for (nid, seg) in segs {
        let seg_start = offset;
        let seg_end = offset + seg.len();
        offset = seg_end;
        if seg_end <= span_start || seg_start >= span_end {
            continue;
        }
        let local_start = span_start.saturating_sub(seg_start);
        let local_end = (span_end - seg_start).min(seg.len());
        let mut next = String::with_capacity(seg.len() + new_tok.len());
        next.push_str(&seg[..local_start]);
        if !inserted {
            next.push_str(&new_tok);
            inserted = true;
        }
        next.push_str(&seg[local_end..]);
        out.insert(*nid, next);
    }
}

pub(super) fn collect_elem_text(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    for n in &elem.children {
        if let Some(t) = n.as_text() {
            out.push_str(&t.value);
        }
    }
    out
}

pub(super) fn scan_para_field_runs(
    elem: &OoxmlElement,
    ctx: &ChapterRemapCtx,
    stack: &mut Vec<(bool, Vec<(NodeId, String)>)>,
    rewrites: &mut BTreeMap<NodeId, String>,
    depth: usize,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if depth > 0 && (ce.kind == NodeKind::Paragraph || ce.is_wml("p")) {
            continue;
        }
        if ce.kind == NodeKind::FldChar || ce.is_wml("fldChar") {
            match ce.wml_attr("fldCharType") {
                Some("begin") => stack.push((false, Vec::new())),
                Some("separate") => {
                    if let Some(top) = stack.last_mut() {
                        top.0 = true;
                    }
                }
                Some("end") => {
                    if let Some((_, segs)) = stack.pop() {
                        collect_segments_rewrite(&segs, ctx, rewrites);
                    }
                }
                _ => {}
            }
        } else if ce.kind == NodeKind::InstrText || ce.is_wml("instrText") {
            let txt = collect_elem_text(ce);
            if let Some((in_result, segs)) = stack.last_mut() {
                if !*in_result {
                    segs.push((ce.id, txt));
                }
            } else {
                collect_segments_rewrite(&[(ce.id, txt)], ctx, rewrites);
            }
        } else {
            scan_para_field_runs(ce, ctx, stack, rewrites, depth + 1);
        }
    }
}

pub(super) fn apply_para_instr_rewrites(
    elem: &Arc<OoxmlElement>,
    rewrites: &BTreeMap<NodeId, String>,
    alloc: &mut NodeIdAllocator,
    depth: usize,
) -> Arc<OoxmlElement> {
    if depth > MAX_WALK_DEPTH {
        return Arc::clone(elem);
    }
    if (elem.kind == NodeKind::InstrText || elem.is_wml("instrText"))
        && let Some(next_val) = rewrites.get(&elem.id)
    {
        let next_children = if next_val.is_empty() {
            Vec::new()
        } else {
            vec![OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: Box::from(next_val.as_str()),
            }))]
        };
        return elem.with_children(next_children);
    }
    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if depth > 0 && (ce.kind == NodeKind::Paragraph || ce.is_wml("p")) {
            next_children.push(child.clone());
            continue;
        }
        let updated = apply_para_instr_rewrites(ce, rewrites, alloc, depth + 1);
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

pub(super) fn rewrite_para_complex_fields(
    para: Arc<OoxmlElement>,
    ctx: &ChapterRemapCtx,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    if ctx.bm_name_map.is_empty() && ctx.bib_tag_map.is_empty() {
        return para;
    }
    let mut stack = Vec::new();
    let mut rewrites = BTreeMap::new();
    scan_para_field_runs(&para, ctx, &mut stack, &mut rewrites, 0);
    if rewrites.is_empty() {
        return para;
    }
    apply_para_instr_rewrites(&para, &rewrites, alloc, 0)
}

pub(super) fn remap_cloned_element(
    elem: &OoxmlElement,
    ctx: &ChapterRemapCtx,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    depth: usize,
) -> Arc<OoxmlElement> {
    if depth > MAX_WALK_DEPTH {
        return adapt_element_fresh(elem, builder, alloc);
    }

    let mut children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        match child {
            OoxmlNode::Element(ce) => {
                if (ce.is_wml("headerReference") || ce.is_wml("footerReference"))
                    && ce
                        .attr(&XmlNamespace::Rels, "id")
                        .is_none_or(|id| !ctx.rid_map.contains_key(id))
                {
                    continue;
                }
                children.push(OoxmlNode::Element(remap_cloned_element(
                    ce,
                    ctx,
                    builder,
                    alloc,
                    depth + 1,
                )));
            }
            OoxmlNode::Text(t) => {
                children.push(OoxmlNode::Text(Arc::new(OoxmlText {
                    id: alloc.alloc(),
                    value: t.value.clone(),
                })));
            }
        }
    }

    let attrs = remap_element_attributes(elem, ctx, builder);
    let (prefix_tag, custom_prefix) = if elem.namespace == XmlNamespace::Wml {
        (builder.prefix_tag, builder.custom_prefix.clone())
    } else {
        (
            elem.prefix_tag,
            elem.meta.as_deref().and_then(|m| m.custom_prefix.clone()),
        )
    };
    let rebuilt = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(elem.namespace_bindings().to_vec())),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    });
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        rewrite_para_complex_fields(rebuilt, ctx, alloc)
    } else {
        rebuilt
    }
}

pub(super) fn remap_element_attributes(
    elem: &OoxmlElement,
    ctx: &ChapterRemapCtx,
    builder: &WmlBuilder,
) -> Vec<OoxmlAttribute> {
    elem.attributes
        .iter()
        .map(|attr| {
            if attr.namespace == XmlNamespace::Rels
                && let Some(new_rid) = ctx.rid_map.get(attr.value.as_ref())
            {
                return OoxmlAttribute {
                    namespace: XmlNamespace::Rels,
                    local_name: Arc::clone(&attr.local_name),
                    prefix: attr.prefix.clone(),
                    value: Box::from(new_rid.as_str()),
                };
            }
            if attr.namespace == XmlNamespace::None
                && attr.local_name.as_ref() == "relId"
                && elem.local_name.as_ref() == "dataModelExt"
                && let Some(new_rid) = ctx.rid_map.get(attr.value.as_ref())
            {
                return OoxmlAttribute {
                    namespace: XmlNamespace::None,
                    local_name: Arc::clone(&attr.local_name),
                    prefix: attr.prefix.clone(),
                    value: Box::from(new_rid.as_str()),
                };
            }
            if matches!(attr.local_name.as_ref(), "paraId" | "paraIdParent")
                && let Some(new_pid) = ctx.para_id_map.get(&attr.value.to_ascii_uppercase())
            {
                return OoxmlAttribute {
                    namespace: attr.namespace.clone(),
                    local_name: Arc::clone(&attr.local_name),
                    prefix: attr.prefix.clone(),
                    value: Box::from(new_pid.as_str()),
                };
            }
            if attr.local_name.as_ref() == "durableId"
                && let Some(new_did) = ctx.durable_id_map.get(&attr.value.to_ascii_uppercase())
            {
                return OoxmlAttribute {
                    namespace: attr.namespace.clone(),
                    local_name: Arc::clone(&attr.local_name),
                    prefix: attr.prefix.clone(),
                    value: Box::from(new_did.as_str()),
                };
            }
            if attr.local_name.as_ref() == "parentId"
                && let Some(new_parent) = ctx
                    .durable_id_map
                    .get(&attr.value.to_ascii_uppercase())
                    .or_else(|| ctx.para_id_map.get(&attr.value.to_ascii_uppercase()))
            {
                return OoxmlAttribute {
                    namespace: attr.namespace.clone(),
                    local_name: Arc::clone(&attr.local_name),
                    prefix: attr.prefix.clone(),
                    value: Box::from(new_parent.as_str()),
                };
            }
            if attr.namespace != XmlNamespace::Wml {
                return attr.clone();
            }
            let local = attr.local_name.as_ref();
            let val = attr.value.as_ref();
            let mapped: Option<&str> = match () {
                _ if elem.is_wml("numId") && local == "val" && val != "0" => {
                    ctx.num_id_map.get(val).map(String::as_str)
                }
                _ if elem.is_wml("footnoteReference") && local == "id" => {
                    ctx.fn_id_map.get(val).map(String::as_str)
                }
                _ if elem.is_wml("endnoteReference") && local == "id" => {
                    ctx.en_id_map.get(val).map(String::as_str)
                }
                _ if (elem.kind == NodeKind::CommentRangeStart
                    || elem.kind == NodeKind::CommentRangeEnd
                    || elem.kind == NodeKind::CommentReference
                    || elem.is_wml("commentRangeStart")
                    || elem.is_wml("commentRangeEnd")
                    || elem.is_wml("commentReference"))
                    && local == "id" =>
                {
                    ctx.comment_id_map.get(val).map(String::as_str)
                }
                _ if (elem.kind == NodeKind::BookmarkStart
                    || elem.kind == NodeKind::BookmarkEnd
                    || elem.is_wml("bookmarkStart")
                    || elem.is_wml("bookmarkEnd"))
                    && local == "id" =>
                {
                    ctx.bm_id_map.get(val).map(String::as_str)
                }
                _ if (elem.kind == NodeKind::BookmarkStart || elem.is_wml("bookmarkStart"))
                    && local == "name" =>
                {
                    ctx.bm_name_map.get(val).map(String::as_str)
                }
                _ if (elem.kind == NodeKind::Hyperlink || elem.is_wml("hyperlink"))
                    && local == "anchor" =>
                {
                    ctx.bm_name_map.get(val).map(String::as_str)
                }
                _ => None,
            };
            if let Some(new_val) = mapped {
                return builder.attr(local, new_val);
            }
            if (elem.kind == NodeKind::FldSimple || elem.is_wml("fldSimple"))
                && local == "instr"
                && let Some(rewritten) = rewrite_field_instruction(val, ctx)
            {
                return builder.attr(local, rewritten);
            }
            builder.attr(local, val)
        })
        .collect()
}

/// Collapses an expanded master package back into `<w:p><w:subDoc r:id="..."/></w:p>` links
/// using `spans`, removing injected section-break paragraphs and preserving authored relationships.
pub fn collapse_expanded_master_package(
    expanded: &OoxmlPackage,
    spans: &[ExpandedSubdocProjection],
) -> Result<OoxmlPackage, StoreError> {
    if spans.len() > MAX_MASTER_SUBDOCS {
        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
            format!("master document chapters exceed limit of {MAX_MASTER_SUBDOCS}"),
        )));
    }
    for span in spans {
        validate_ncname("subdocument relId", &span.rel_id).map_err(map_rej_to_store_err)?;
        validate_subdoc_target_path(&span.target_path).map_err(map_rej_to_store_err)?;
    }

    let mut out_pkg = expanded.clone();
    let main_id = out_pkg.main_part_id().clone();
    let mut main_part = out_pkg.main_part().clone();
    ensure_part_rels_binding(&mut main_part);
    let body = find_body(&main_part).map_err(map_rej_to_store_err)?.clone();

    let mut span_rel_ids = Vec::with_capacity(spans.len());
    for span in spans {
        let resolved_rid = match out_pkg
            .relationships()
            .find_by_id(Some(&main_id), &span.rel_id)
        {
            Some(existing)
                if existing.rel_type == REL_TYPE_SUBDOCUMENT
                    && existing.target_mode == TargetMode::External =>
            {
                existing.id.clone()
            }
            Some(_) => add_relationship(
                &mut out_pkg,
                Some(&main_id),
                REL_TYPE_SUBDOCUMENT,
                &span.target_path,
                TargetMode::External,
            )?,
            None => add_relationship_preserving_id(
                &mut out_pkg,
                Some(&main_id),
                &span.rel_id,
                REL_TYPE_SUBDOCUMENT,
                &span.target_path,
                TargetMode::External,
            )?,
        };
        span_rel_ids.push(resolved_rid);
    }

    let mut break_ids = BTreeSet::new();
    let mut block_to_span = BTreeMap::new();
    let mut surviving_blocks_by_span = vec![false; spans.len()];
    for (s_idx, span) in spans.iter().enumerate() {
        if let Some(id) = span.leading_break_id {
            break_ids.insert(id);
        }
        if let Some(id) = span.trailing_break_id {
            break_ids.insert(id);
        }
        for &bid in &span.block_ids {
            block_to_span.insert(bid, s_idx);
        }
    }
    for child in &body.children {
        if let Some(ce) = child.as_element()
            && let Some(&s_idx) = block_to_span.get(&ce.id)
        {
            surviving_blocks_by_span[s_idx] = true;
        }
    }
    let mut break_anchor_to_span = BTreeMap::new();
    for (s_idx, span) in spans.iter().enumerate() {
        if !surviving_blocks_by_span[s_idx]
            && let Some(bid) = span.leading_break_id.or(span.trailing_break_id)
        {
            break_anchor_to_span.insert(bid, s_idx);
        }
    }

    let bind_rels_here = body_has_r_conflict(&main_part.root);
    let builder = WmlBuilder::for_part(&main_part);
    let mut alloc = NodeIdAllocator::from_part(&main_part);
    let mut emitted = vec![false; spans.len()];
    let mut next_children = Vec::with_capacity(body.children.len());

    let make_subdoc_para = |rid: &str, alloc: &mut NodeIdAllocator| -> OoxmlNode {
        let p_id = alloc.alloc();
        let sub_id = alloc.alloc();
        let sub_elem = make_subdoc_element(sub_id, rid, &builder, bind_rels_here);
        let p_elem = builder.elem(
            p_id,
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            vec![OoxmlNode::Element(sub_elem)],
        );
        OoxmlNode::Element(p_elem)
    };

    for child in &body.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if let Some(&s_idx) = block_to_span.get(&ce.id) {
            if !emitted[s_idx] {
                emitted[s_idx] = true;
                next_children.push(make_subdoc_para(&span_rel_ids[s_idx], &mut alloc));
            }
            continue;
        }
        if break_ids.contains(&ce.id) {
            if let Some(&s_idx) = break_anchor_to_span.get(&ce.id)
                && !emitted[s_idx]
            {
                emitted[s_idx] = true;
                next_children.push(make_subdoc_para(&span_rel_ids[s_idx], &mut alloc));
            }
            continue;
        }
        if ce.is_wml("sectPr") {
            for (s_idx, was_emitted) in emitted.iter_mut().enumerate() {
                if !*was_emitted {
                    *was_emitted = true;
                    next_children.push(make_subdoc_para(&span_rel_ids[s_idx], &mut alloc));
                }
            }
        }
        next_children.push(child.clone());
    }
    for (s_idx, was_emitted) in emitted.iter_mut().enumerate() {
        if !*was_emitted {
            *was_emitted = true;
            next_children.push(make_subdoc_para(&span_rel_ids[s_idx], &mut alloc));
        }
    }

    let updated_body = body.with_children(next_children);
    let index = crate::tree::PartIndex::build(&main_part);
    let updated_main = replace_element_in_part(&main_part, &index, body.id, updated_body)
        .map_err(map_rej_to_store_err)?;
    ensure_part(&mut out_pkg, updated_main)?;
    gc_unreferenced_main_hf_parts(&mut out_pkg)?;
    validate_package_invariants(&out_pkg)?;
    Ok(out_pkg)
}
