use super::{
    Arc, ElementMeta, FingerprintCtx, MAX_RECURSION_DEPTH, NodeIdAllocator, NodeKind,
    OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, OoxmlText, PackageSyncCtx,
    PartId, PropDiffInput, REL_TYPE_FOOTER, REL_TYPE_HEADER, ReviewError, SideCompareCtx,
    SideSyncState, TargetMode, WmlCtx, XmlNamespace, add_relationship, clean_prop_children,
    ensure_part, ensure_raw_part, is_rsid_attr, is_story_xml_part, is_transient_wml_meta,
    part_name_key, property_order_rank, strip_rsid_attrs,
};

pub(super) fn hash128_hex(bytes: &[u8]) -> String {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x9e37_79b9_7f4a_7c15;
    for &b in bytes {
        h1 ^= u64::from(b);
        h1 = h1.wrapping_mul(0x0100_0000_01b3);
        h2 = h2
            .wrapping_add(u64::from(b))
            .wrapping_mul(0xbf58_476d_1ce4_e5b9);
        h2 ^= h2 >> 30;
    }
    format!("{h1:016x}{h2:016x}")
}

pub(super) fn canonical_rel_attr_sig(fctx: FingerprintCtx<'_>, rid: &str) -> String {
    let Some(rel) = fctx.pkg.relationships().find_by_id(Some(fctx.part_id), rid) else {
        return format!("missing:{rid}");
    };
    if rel.target_mode == TargetMode::External {
        return format!("ext|{}|{}", rel.rel_type, rel.raw_target);
    }
    let Some(target) = rel.resolved_target.as_ref() else {
        return format!("unresolved|{}|{}", rel.rel_type, rel.raw_target);
    };
    if !matches!(rel.rel_type.as_str(), REL_TYPE_HEADER | REL_TYPE_FOOTER)
        && let Some(raw_bytes) = fctx.pkg.raw_part(target)
    {
        return format!(
            "raw|{}|{}|{}",
            rel.rel_type,
            raw_bytes.len(),
            hash128_hex(raw_bytes)
        );
    }
    let canonical = fctx.hf_alias.and_then(|m| m.get(target)).unwrap_or(target);
    let canon_key = part_name_key(canonical.as_str());
    if !matches!(rel.rel_type.as_str(), REL_TYPE_HEADER | REL_TYPE_FOOTER)
        && let Some(part) = fctx.pkg.part(target)
        && !is_story_xml_part(part)
    {
        let part_fp = elem_fingerprint_with_ctx(&part.root, 0, None);
        if rel.rel_type == rocx_store::REL_TYPE_IMAGE {
            return format!("imgxml|{}|{part_fp}", rel.rel_type);
        }
        return format!("xml|{}|{}|{part_fp}", rel.rel_type, canon_key);
    }
    format!("int|{}|{}", rel.rel_type, canon_key)
}

pub(super) fn format_fingerprint_attr(
    elem: &OoxmlElement,
    attr: &OoxmlAttribute,
    ctx: Option<FingerprintCtx<'_>>,
) -> String {
    if attr.namespace == XmlNamespace::Rels
        && let Some(fctx) = ctx
    {
        let resolved = canonical_rel_attr_sig(fctx, &attr.value);
        return format!("{}|{}={resolved}", attr.namespace.as_str(), attr.local_name);
    }
    if attr.namespace == XmlNamespace::Wml
        && attr.local_name.as_ref() == "val"
        && elem.is_wml("numId")
        && let Some(fctx) = ctx
        && let Some(remap) = fctx.num_id_remap
        && let Some(mapped) = remap.get(attr.value.as_ref())
    {
        return format!("{}|{}={mapped}", attr.namespace.as_str(), attr.local_name);
    }
    if attr.namespace == XmlNamespace::Wml
        && attr.local_name.as_ref() == "id"
        && matches!(
            elem.local_name.as_ref(),
            "footnoteReference" | "endnoteReference"
        )
        && let Some(fctx) = ctx
        && let Some(remap) = fctx.note_id_remap
        && let Some(mapped) = remap.get(&(
            elem.local_name.as_ref().to_owned(),
            attr.value.as_ref().to_owned(),
        ))
    {
        return format!("{}|{}={mapped}", attr.namespace.as_str(), attr.local_name);
    }
    format!(
        "{}|{}={}",
        attr.namespace.as_str(),
        attr.local_name,
        attr.value
    )
}

pub(super) fn node_fingerprint(node: &OoxmlNode, depth: usize) -> String {
    node_fingerprint_with_ctx(node, depth, None)
}

pub(crate) fn node_fingerprint_with_ctx(
    node: &OoxmlNode,
    depth: usize,
    ctx: Option<FingerprintCtx<'_>>,
) -> String {
    if depth > MAX_RECURSION_DEPTH {
        return String::new();
    }
    match node {
        OoxmlNode::Text(t) => format!("#{}", t.value),
        OoxmlNode::Element(e) => elem_fingerprint_with_ctx(e, depth, ctx),
    }
}

pub(crate) fn elem_fingerprint_with_ctx(
    elem: &OoxmlElement,
    depth: usize,
    ctx: Option<FingerprintCtx<'_>>,
) -> String {
    if depth > MAX_RECURSION_DEPTH {
        return elem.local_name.as_ref().to_owned();
    }
    let mut attrs: Vec<String> = elem
        .attributes
        .iter()
        .filter(|a| !is_rsid_attr(a))
        .filter(|a| !(a.namespace == XmlNamespace::Xml && a.local_name.as_ref() == "space"))
        .filter(|a| {
            !(a.namespace == XmlNamespace::W14
                && matches!(a.local_name.as_ref(), "paraId" | "textId"))
        })
        .map(|a| format_fingerprint_attr(elem, a, ctx))
        .collect();
    attrs.sort();
    let children: Vec<String> = elem
        .children
        .iter()
        .filter(|c| {
            c.as_element()
                .is_none_or(|ce| !is_transient_wml_meta(ce, false))
        })
        .map(|c| node_fingerprint_with_ctx(c, depth + 1, ctx))
        .collect();
    format!(
        "{}:{}({})[{}]",
        elem.namespace.as_str(),
        elem.local_name,
        attrs.join(","),
        children.join("|")
    )
}

pub(crate) fn clean_prop_signature(
    container: Option<&OoxmlElement>,
    ignore_sect_pr: bool,
    ctx: Option<FingerprintCtx<'_>>,
) -> Vec<String> {
    let mut dummy = NodeIdAllocator::new();
    let nodes = clean_prop_children(container, ignore_sect_pr, &mut dummy);
    let mut sigs: Vec<String> = nodes
        .iter()
        .map(|n| node_fingerprint_with_ctx(n, 0, ctx))
        .collect();
    sigs.sort();
    sigs
}

pub(crate) fn props_equal_with_ctx(
    orig: Option<&OoxmlElement>,
    rev: Option<&OoxmlElement>,
    ignore_sect_pr: bool,
    orig_ctx: Option<FingerprintCtx<'_>>,
    rev_ctx: Option<FingerprintCtx<'_>>,
) -> bool {
    clean_prop_signature(orig, ignore_sect_pr, orig_ctx)
        == clean_prop_signature(rev, ignore_sect_pr, rev_ctx)
}

pub(crate) fn sort_prop_children(
    container_local: &str,
    children: Vec<OoxmlNode>,
) -> Vec<OoxmlNode> {
    if container_local == "pPr" {
        return sort_ppr_children(children);
    }
    let change_local = match container_local {
        "tblPr" => "tblPrChange",
        "tblPrEx" => "tblPrExChange",
        "trPr" => "trPrChange",
        "tcPr" => "tcPrChange",
        _ => "rPrChange",
    };
    let change_rank = property_order_rank(container_local, &XmlNamespace::Wml, change_local)
        .unwrap_or(usize::MAX);
    let mut ranked = Vec::new();
    let mut unranked = Vec::new();
    let mut trailing = Vec::new();

    for (seq, node) in children.into_iter().enumerate() {
        let Some(ce) = node.as_element() else {
            unranked.push(node);
            continue;
        };
        if let Some(rank) = property_order_rank(container_local, &ce.namespace, &ce.local_name) {
            if rank >= change_rank {
                trailing.push((rank, seq, node));
            } else {
                ranked.push((rank, seq, node));
            }
        } else {
            unranked.push(node);
        }
    }
    ranked.sort_by_key(|(r, s, _)| (*r, *s));
    trailing.sort_by_key(|(r, s, _)| (*r, *s));
    let mut out: Vec<OoxmlNode> = ranked.into_iter().map(|(_, _, n)| n).collect();
    out.extend(unranked);
    out.extend(trailing.into_iter().map(|(_, _, n)| n));
    out
}

pub(super) fn sort_ppr_children(children: Vec<OoxmlNode>) -> Vec<OoxmlNode> {
    let rpr_rank = property_order_rank("pPr", &XmlNamespace::Wml, "rPr").unwrap_or(usize::MAX - 2);
    let mut before = Vec::new();
    let mut unranked = Vec::new();
    let mut rprs = Vec::new();
    let mut after = Vec::new();

    for (seq, node) in children.into_iter().enumerate() {
        let Some(ce) = node.as_element() else {
            unranked.push(node);
            continue;
        };
        if ce.kind == NodeKind::RunProperties || ce.is_wml("rPr") {
            rprs.push(node);
        } else if let Some(rank) = property_order_rank("pPr", &ce.namespace, &ce.local_name) {
            if rank < rpr_rank {
                before.push((rank, seq, node));
            } else {
                after.push((rank, seq, node));
            }
        } else {
            unranked.push(node);
        }
    }
    before.sort_by_key(|(r, s, _)| (*r, *s));
    after.sort_by_key(|(r, s, _)| (*r, *s));
    let mut out: Vec<OoxmlNode> = before.into_iter().map(|(_, _, n)| n).collect();
    out.extend(unranked);
    out.extend(rprs);
    out.extend(after.into_iter().map(|(_, _, n)| n));
    out
}

pub(crate) fn prop_container_kind(local: &str) -> NodeKind {
    match local {
        "pPr" => NodeKind::ParagraphProperties,
        "rPr" => NodeKind::RunProperties,
        "tblPr" => NodeKind::TableProperties,
        _ => NodeKind::Generic,
    }
}

pub(crate) fn prop_change_local(container_local: &str) -> &'static str {
    match container_local {
        "pPr" => "pPrChange",
        "rPr" => "rPrChange",
        "tblPr" => "tblPrChange",
        "trPr" => "trPrChange",
        "tcPr" => "tcPrChange",
        _ => "rPrChange",
    }
}

pub(crate) fn collect_clean_revised_prop_nodes(
    rev_el: &OoxmlElement,
    ignore_sect: bool,
    src_rev_part: &PartId,
    dst_part: &PartId,
    builder: &WmlCtx,
    sync: &mut PackageSyncCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Vec<OoxmlNode>, ReviewError> {
    let mut rev_nodes = Vec::new();
    for child in &rev_el.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_transient_wml_meta(ce, ignore_sect) {
            continue;
        }
        if ce.kind == NodeKind::RunProperties || ce.is_wml("rPr") {
            let inner = collect_clean_revised_prop_nodes(
                ce,
                false,
                src_rev_part,
                dst_part,
                builder,
                sync,
                alloc,
            )?;
            if !inner.is_empty() {
                rev_nodes.push(OoxmlNode::Element(builder.elem(
                    alloc.alloc(),
                    NodeKind::RunProperties,
                    "rPr",
                    Vec::new(),
                    inner,
                )));
            }
            continue;
        }
        rev_nodes.push(OoxmlNode::Element(clone_revised_subtree(
            ce,
            builder,
            sync,
            src_rev_part,
            dst_part,
            alloc,
        )?));
    }
    Ok(rev_nodes)
}

pub(crate) fn build_diffed_prop_container(
    input: &PropDiffInput<'_>,
    builder: &WmlCtx,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<(Option<Arc<OoxmlElement>>, bool), ReviewError> {
    let ignore_sect = input.local == "pPr";
    let kind = prop_container_kind(input.local);

    if !ctx.compare_formatting {
        let mut nodes = clean_prop_children(input.orig, ignore_sect, alloc);
        if let Some(sp) = input.live_sect_pr.clone() {
            nodes.push(OoxmlNode::Element(strip_rsid_attrs(&sp, alloc)));
        }
        let sorted = sort_prop_children(input.local, nodes);
        return Ok((
            (!sorted.is_empty())
                .then(|| builder.elem(alloc.alloc(), kind, input.local, vec![], sorted)),
            false,
        ));
    }

    let equal = props_equal_with_ctx(
        input.orig,
        input.rev,
        ignore_sect,
        Some(ctx.orig_fp_ctx(input.dst_part)),
        Some(ctx.rev_fp_ctx(input.src_rev_part)),
    );
    let mut rev_nodes = match input.rev {
        Some(rev_el) => {
            let mut sync = ctx.sync_ctx();
            collect_clean_revised_prop_nodes(
                rev_el,
                ignore_sect,
                input.src_rev_part,
                input.dst_part,
                builder,
                &mut sync,
                alloc,
            )?
        }
        None => Vec::new(),
    };
    if let Some(sp) = input.live_sect_pr.clone() {
        rev_nodes.push(OoxmlNode::Element(strip_rsid_attrs(&sp, alloc)));
    }
    if !equal {
        let rev_id = ctx.alloc_rev_id()?;
        ctx.stats.formatting_changes += 1;
        let orig_snap = clean_prop_children(input.orig, ignore_sect, alloc);
        let snap_container = builder.elem(alloc.alloc(), kind, input.local, Vec::new(), orig_snap);
        let attrs = builder.rev_attrs(&rev_id, ctx.author, ctx.date);
        let change_el = builder.generic_wml(
            alloc.alloc(),
            prop_change_local(input.local),
            attrs,
            vec![OoxmlNode::Element(snap_container)],
        );
        rev_nodes.push(OoxmlNode::Element(change_el));
    }

    let sorted = sort_prop_children(input.local, rev_nodes);
    let container = (!sorted.is_empty())
        .then(|| builder.elem(alloc.alloc(), kind, input.local, vec![], sorted));
    Ok((container, !equal))
}

// ---------------------------------------------------------------------------
// Subtree cloning, deleted conversion, relationship/style/numbering tracking
// ---------------------------------------------------------------------------

pub(super) fn record_revised_references(elem: &OoxmlElement, side: &mut SideSyncState) {
    if elem.namespace != XmlNamespace::Wml {
        return;
    }
    match elem.local_name.as_ref() {
        "pStyle" | "rStyle" | "tblStyle" => {
            if let Some(val) = elem.wml_attr("val")
                && !val.is_empty()
            {
                side.used_styles.insert(val.to_owned());
            }
        }
        "numId" => {
            if let Some(val) = elem.wml_attr("val")
                && !val.is_empty()
            {
                side.used_num_ids.insert(val.to_owned());
            }
        }
        "footnoteReference" | "endnoteReference" => {
            if let Some(id) = elem.wml_attr("id")
                && !id.is_empty()
            {
                side.used_note_refs
                    .entry(elem.local_name.as_ref().to_owned())
                    .or_default()
                    .insert(id.to_owned());
            }
        }
        _ => {}
    }
}

pub(crate) fn clone_revised_subtree(
    elem: &OoxmlElement,
    builder: &WmlCtx,
    sync: &mut PackageSyncCtx<'_>,
    src_part: &PartId,
    dst_part: &PartId,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, ReviewError> {
    record_revised_references(elem, sync.side);

    let mut children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        match child {
            OoxmlNode::Text(t) => children.push(OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: t.value.clone(),
            }))),
            OoxmlNode::Element(ce) => {
                let cloned = clone_revised_subtree(ce, builder, sync, src_part, dst_part, alloc)?;
                if is_unmapped_hf_ref(&cloned) {
                    continue;
                }
                children.push(OoxmlNode::Element(cloned));
            }
        }
    }

    let mut attributes = Vec::with_capacity(elem.attributes.len());
    for attr in &elem.attributes {
        if is_rsid_attr(attr) {
            continue;
        }
        if attr.namespace == XmlNamespace::Rels {
            if let Some(mapped) = remap_relationship_id(sync, src_part, dst_part, &attr.value)? {
                attributes.push(OoxmlAttribute::new(
                    XmlNamespace::Rels,
                    Arc::clone(&attr.local_name),
                    attr.prefix.clone(),
                    mapped,
                ));
            }
        } else if attr.namespace == XmlNamespace::Wml {
            let val = if elem.namespace == XmlNamespace::Wml
                && elem.local_name.as_ref() == "numId"
                && attr.local_name.as_ref() == "val"
            {
                sync.side
                    .rev_num_id_remap
                    .get(attr.value.as_ref())
                    .map_or(attr.value.as_ref(), String::as_str)
            } else if elem.namespace == XmlNamespace::Wml
                && matches!(
                    elem.local_name.as_ref(),
                    "footnoteReference" | "endnoteReference"
                )
                && attr.local_name.as_ref() == "id"
            {
                sync.side
                    .note_id_remap
                    .get(&(
                        elem.local_name.as_ref().to_owned(),
                        attr.value.as_ref().to_owned(),
                    ))
                    .map_or(attr.value.as_ref(), String::as_str)
            } else {
                attr.value.as_ref()
            };
            attributes.push(builder.attr(&attr.local_name, val));
        } else {
            attributes.push(attr.clone());
        }
    }

    let (prefix_tag, custom_prefix) = if elem.namespace == XmlNamespace::Wml {
        (builder.prefix_tag, builder.custom_prefix.clone())
    } else {
        (
            elem.prefix_tag,
            elem.meta.as_deref().and_then(|m| m.custom_prefix.clone()),
        )
    };
    let bindings = elem.namespace_bindings().to_vec();

    Ok(Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: attributes.into_boxed_slice(),
        children: children.into_boxed_slice(),
    }))
}

pub(crate) fn is_unmapped_hf_ref(elem: &OoxmlElement) -> bool {
    elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "headerReference" | "footerReference"
        )
        && elem.attr(&XmlNamespace::Rels, "id").is_none()
}

pub(super) fn find_matching_external_rel(
    pkg: &OoxmlPackage,
    dst_part: &PartId,
    rel_type: &str,
    raw_target: &str,
) -> Option<String> {
    pkg.relationships()
        .for_owner(Some(dst_part))
        .iter()
        .find(|r| {
            r.target_mode == TargetMode::External
                && r.rel_type == rel_type
                && r.raw_target == raw_target
        })
        .map(|r| r.id.clone())
}

pub(super) fn find_or_add_internal_rel(
    pkg: &mut OoxmlPackage,
    dst_part: &PartId,
    rel_type: &str,
    dest_target: &PartId,
) -> Result<String, ReviewError> {
    let rel_target = relative_target_from(dst_part, dest_target);
    if let Some(existing) = pkg
        .relationships()
        .for_owner(Some(dst_part))
        .iter()
        .find(|r| {
            r.target_mode == TargetMode::Internal
                && r.rel_type == rel_type
                && r.raw_target == rel_target
        })
    {
        return Ok(existing.id.clone());
    }
    Ok(add_relationship(
        pkg,
        Some(dst_part),
        rel_type,
        &rel_target,
        TargetMode::Internal,
    )?)
}

pub(crate) fn remap_relationship_id(
    sync: &mut PackageSyncCtx<'_>,
    src_part: &PartId,
    dst_part: &PartId,
    old_rid: &str,
) -> Result<Option<String>, ReviewError> {
    let Some(rel) = sync
        .side
        .rev_flat
        .relationships()
        .find_by_id(Some(src_part), old_rid)
        .cloned()
    else {
        return Ok(None);
    };

    if rel.target_mode == TargetMode::External {
        if let Some(existing_id) =
            find_matching_external_rel(sync.out_pkg, dst_part, &rel.rel_type, &rel.raw_target)
        {
            return Ok(Some(existing_id));
        }
        let added = add_relationship(
            sync.out_pkg,
            Some(dst_part),
            &rel.rel_type,
            &rel.raw_target,
            TargetMode::External,
        )?;
        return Ok(Some(added));
    }

    let Some(target_id) = rel.resolved_target.clone() else {
        return Ok(None);
    };
    if sync.side.rev_flat.raw_part(&target_id).is_some() {
        let dest_target = ensure_non_colliding_raw_target(sync, &target_id)?;
        return Ok(Some(find_or_add_internal_rel(
            sync.out_pkg,
            dst_part,
            &rel.rel_type,
            &dest_target,
        )?));
    }
    if matches!(rel.rel_type.as_str(), REL_TYPE_HEADER | REL_TYPE_FOOTER)
        && let Some(dest_hf) = resolve_or_copy_revised_hf_part(sync, &target_id)?
    {
        return Ok(Some(find_or_add_internal_rel(
            sync.out_pkg,
            dst_part,
            &rel.rel_type,
            &dest_hf,
        )?));
    }
    Ok(None)
}

pub(super) fn resolve_or_copy_revised_hf_part(
    sync: &mut PackageSyncCtx<'_>,
    src_target: &PartId,
) -> Result<Option<PartId>, ReviewError> {
    if let Some(matched) = sync.side.matched_hf_rev_to_out.get(src_target) {
        return Ok(Some(matched.clone()));
    }
    if let Some(cached) = sync.side.remapped_hf_parts.get(src_target) {
        return Ok(Some(cached.clone()));
    }
    let Some(rev_part) = sync.side.rev_flat.part(src_target).cloned() else {
        return Ok(None);
    };

    let dest_id = pick_free_hf_part_id(sync.out_pkg, src_target)?;
    sync.side
        .remapped_hf_parts
        .insert(src_target.clone(), dest_id.clone());

    let builder = WmlCtx::for_part(&rev_part);
    let mut alloc = NodeIdAllocator::new();
    let cloned_root = clone_revised_subtree(
        &rev_part.root,
        &builder,
        sync,
        src_target,
        &dest_id,
        &mut alloc,
    )?;
    ensure_part(
        sync.out_pkg,
        OoxmlPart {
            part_id: dest_id.clone(),
            content_type: rev_part.content_type,
            root: cloned_root,
        },
    )?;
    Ok(Some(dest_id))
}

pub(super) fn pick_free_hf_part_id(
    pkg: &OoxmlPackage,
    preferred: &PartId,
) -> Result<PartId, ReviewError> {
    if pkg.part(preferred).is_none() && pkg.raw_part(preferred).is_none() {
        return Ok(preferred.clone());
    }
    let file_name = preferred
        .as_str()
        .rsplit_once('/')
        .map_or(preferred.as_str(), |(_, f)| f);
    for idx in 1usize..10_000 {
        let candidate = PartId::new(format!("word/cmp_hf_{idx}_{file_name}"))?;
        if pkg.part(&candidate).is_none() && pkg.raw_part(&candidate).is_none() {
            return Ok(candidate);
        }
    }
    Err(ReviewError::ResourceLimitExceeded(
        "exhausted header/footer slots during comparison".to_owned(),
    ))
}

pub(super) fn ensure_non_colliding_raw_target(
    sync: &mut PackageSyncCtx<'_>,
    src_target: &PartId,
) -> Result<PartId, ReviewError> {
    if let Some(cached) = sync.side.remapped_raw_parts.get(src_target) {
        return Ok(cached.clone());
    }
    let Some(raw_slice) = sync.side.rev_flat.raw_part(src_target) else {
        return Err(ReviewError::InvalidInput(format!(
            "missing raw target `{}`",
            src_target.as_str()
        )));
    };
    let ct = sync
        .side
        .rev_flat
        .content_types()
        .resolve(src_target.as_str())
        .unwrap_or("application/octet-stream")
        .to_owned();

    if sync.out_pkg.raw_part(src_target) == Some(raw_slice) {
        sync.side
            .remapped_raw_parts
            .insert(src_target.clone(), src_target.clone());
        return Ok(src_target.clone());
    }
    if sync.out_pkg.raw_part(src_target).is_none() && sync.out_pkg.part(src_target).is_none() {
        let owned = raw_slice.to_vec();
        ensure_raw_part(sync.out_pkg, src_target.clone(), &ct, owned)?;
        sync.side
            .remapped_raw_parts
            .insert(src_target.clone(), src_target.clone());
        return Ok(src_target.clone());
    }

    let file_name = src_target
        .as_str()
        .rsplit_once('/')
        .map_or(src_target.as_str(), |(_, f)| f);
    for idx in 1usize..10_000 {
        let candidate = PartId::new(format!("word/media/cmp_{idx}_{file_name}"))?;
        if sync.out_pkg.raw_part(&candidate) == Some(raw_slice) {
            sync.side
                .remapped_raw_parts
                .insert(src_target.clone(), candidate.clone());
            return Ok(candidate);
        }
        if sync.out_pkg.raw_part(&candidate).is_none() && sync.out_pkg.part(&candidate).is_none() {
            let owned = raw_slice.to_vec();
            ensure_raw_part(sync.out_pkg, candidate.clone(), &ct, owned)?;
            sync.side
                .remapped_raw_parts
                .insert(src_target.clone(), candidate.clone());
            return Ok(candidate);
        }
    }
    Err(ReviewError::ResourceLimitExceeded(
        "exhausted unique media part slots during comparison".to_owned(),
    ))
}

pub(crate) fn relative_target_from(owner: &PartId, target: &PartId) -> String {
    match owner.as_str().rsplit_once('/') {
        Some((dir, _)) => {
            let prefix = format!("{dir}/");
            target
                .as_str()
                .strip_prefix(&prefix)
                .map_or_else(|| format!("/{}", target.as_str()), str::to_owned)
        }
        None => target.as_str().to_owned(),
    }
}
