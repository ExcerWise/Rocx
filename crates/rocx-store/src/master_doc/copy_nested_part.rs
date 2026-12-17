use super::{
    Arc, BTreeMap, BTreeSet, BookmarkAllocator, CONTENT_TYPE_FOOTER, CONTENT_TYPE_HEADER,
    ChapterRemapCtx, ElementMeta, MAX_WALK_DEPTH, MergedSubdocBlocks, NamespaceBinding,
    NodeIdAllocator, NodeKind, NoteKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage,
    OoxmlPart, OoxmlText, PackageInvariantCode, PartId, REL_TYPE_CHART, REL_TYPE_DIAGRAM_COLORS,
    REL_TYPE_DIAGRAM_DATA, REL_TYPE_DIAGRAM_DRAWING, REL_TYPE_DIAGRAM_LAYOUT,
    REL_TYPE_DIAGRAM_QUICK_STYLE, REL_TYPE_FOOTER, REL_TYPE_HEADER, REL_TYPE_HYPERLINK, StoreError,
    TargetMode, WmlBuilder, XmlNamespace, add_relationship, ensure_part, ensure_raw_part,
    find_body, is_payload_relationship_type, map_rej_to_store_err, merge_subdoc_bibliography,
    merge_subdoc_comments, merge_subdoc_notes, merge_subdoc_numbering, merge_subdoc_styles,
    part_name_key, remap_cloned_element, remove_part, remove_relationship, upsert_sect_child,
};

pub(super) fn clone_sect_children(
    base_sect: Option<&OoxmlElement>,
    force_next_page: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (Vec<OoxmlNode>, Vec<NamespaceBinding>) {
    let mut sect_children = match base_sect {
        Some(base) => base
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|c| !c.is_wml("sectPrChange") && !(force_next_page && c.is_wml("type")))
            .map(|c| OoxmlNode::Element(adapt_element_fresh(c, builder, alloc)))
            .collect::<Vec<_>>(),
        None => Vec::new(),
    };
    if force_next_page {
        let type_elem = builder.generic_wml(
            alloc.alloc(),
            "type",
            vec![builder.attr("val", "nextPage")],
            Vec::new(),
        );
        upsert_sect_child(&mut sect_children, "type", type_elem);
    }
    let bindings = base_sect
        .map(|b| b.namespace_bindings().to_vec())
        .unwrap_or_default();
    (sect_children, bindings)
}

pub(super) fn build_body_trailing_sect(
    base_sect: &OoxmlElement,
    force_next_page: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let (sect_children, bindings) =
        clone_sect_children(Some(base_sect), force_next_page, builder, alloc);
    let sect_elem = builder.generic_wml(alloc.alloc(), "sectPr", Vec::new(), sect_children);
    attach_missing_bindings(sect_elem, &bindings)
}

pub(super) fn build_next_page_sect_paragraph(
    base_sect: Option<&OoxmlElement>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let (sect_children, bindings) = clone_sect_children(base_sect, true, builder, alloc);
    let sect_elem = builder.generic_wml(alloc.alloc(), "sectPr", Vec::new(), sect_children);
    let sect_elem = attach_missing_bindings(sect_elem, &bindings);
    let ppr_elem = builder.elem(
        alloc.alloc(),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        vec![OoxmlNode::Element(sect_elem)],
    );
    builder.elem(
        alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        vec![OoxmlNode::Element(ppr_elem)],
    )
}

pub(super) fn adapt_element_fresh(
    elem: &OoxmlElement,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let children = elem
        .children
        .iter()
        .map(|c| match c {
            OoxmlNode::Element(ce) => OoxmlNode::Element(adapt_element_fresh(ce, builder, alloc)),
            OoxmlNode::Text(t) => OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: t.value.clone(),
            })),
        })
        .collect::<Vec<_>>();
    let (prefix_tag, custom_prefix) = if elem.namespace == XmlNamespace::Wml {
        (builder.prefix_tag, builder.custom_prefix.clone())
    } else {
        (
            elem.prefix_tag,
            elem.meta.as_deref().and_then(|m| m.custom_prefix.clone()),
        )
    };
    let attrs: Vec<OoxmlAttribute> = elem
        .attributes
        .iter()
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
        kind: elem.kind,
        prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(elem.namespace_bindings().to_vec())),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(super) fn truncate_with_suffix(base: &str, suffix: &str, max_len: usize) -> String {
    let keep = max_len.saturating_sub(suffix.len());
    let mut end = 0usize;
    for (idx, ch) in base.char_indices() {
        if idx + ch.len_utf8() <= keep {
            end = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    let mut out = base[..end].to_owned();
    out.push_str(suffix);
    out
}

pub(super) fn merge_single_subdoc(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
    chapter_idx: usize,
    bookmarks: &mut BookmarkAllocator,
    alloc: &mut NodeIdAllocator,
) -> Result<MergedSubdocBlocks, StoreError> {
    let num_id_map = merge_subdoc_numbering(out_pkg, sub_pkg)?;
    merge_subdoc_styles(out_pkg, sub_pkg, &num_id_map)?;
    let bib_tag_map = merge_subdoc_bibliography(out_pkg, sub_pkg, chapter_idx)?;

    let mut ctx = ChapterRemapCtx {
        num_id_map,
        bib_tag_map,
        ..ChapterRemapCtx::default()
    };

    let sub_main = sub_pkg.main_part();
    let sub_body = find_body(sub_main).map_err(map_rej_to_store_err)?;
    collect_subdoc_bookmarks(sub_body, chapter_idx, bookmarks, &mut ctx, 0);

    let mut copied_parts = BTreeMap::new();
    ctx.comment_id_map = merge_subdoc_comments(
        out_pkg,
        sub_pkg,
        chapter_idx,
        bookmarks,
        &ctx,
        &mut copied_parts,
    )?;
    ctx.fn_id_map = merge_subdoc_notes(
        out_pkg,
        sub_pkg,
        NoteKind::Footnote,
        chapter_idx,
        bookmarks,
        &ctx,
        &mut copied_parts,
    )?;
    ctx.en_id_map = merge_subdoc_notes(
        out_pkg,
        sub_pkg,
        NoteKind::Endnote,
        chapter_idx,
        bookmarks,
        &ctx,
        &mut copied_parts,
    )?;
    ctx.rid_map = copy_owner_relationships(
        out_pkg,
        sub_pkg,
        sub_pkg.main_part_id(),
        out_pkg.main_part_id().clone(),
        chapter_idx,
        true,
        &ctx,
        bookmarks,
        &mut copied_parts,
    )?;

    let extra_bindings = merge_subdoc_root_bindings(out_pkg, sub_pkg)?;
    let out_main = out_pkg.main_part();
    let builder = WmlBuilder::for_part(out_main);
    let mut blocks = Vec::new();
    let mut trailing_sect = None;
    for child in &sub_body.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        let cloned = remap_cloned_element(ce, &ctx, &builder, alloc, 0);
        let with_bindings = attach_missing_bindings(cloned, &extra_bindings);
        if ce.is_wml("sectPr") {
            trailing_sect = Some(with_bindings);
            continue;
        }
        blocks.push(with_bindings);
    }

    Ok(MergedSubdocBlocks {
        blocks,
        trailing_sect,
    })
}

pub(super) fn collect_referenced_hf_rids(elem: &OoxmlElement, out: &mut BTreeSet<String>) {
    if (elem.is_wml("headerReference") || elem.is_wml("footerReference"))
        && let Some(rid) = elem.attr(&XmlNamespace::Rels, "id")
    {
        out.insert(rid.to_owned());
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_referenced_hf_rids(ce, out);
        }
    }
}

pub(super) fn is_part_targeted(pkg: &OoxmlPackage, target: &PartId) -> bool {
    let key = part_name_key(target.as_str());
    pkg.relationships().all().any(|rel| {
        rel.target_mode == TargetMode::Internal
            && rel
                .resolved_target
                .as_ref()
                .is_some_and(|t| part_name_key(t.as_str()) == key)
    })
}

pub(super) fn gc_unreferenced_main_hf_parts(pkg: &mut OoxmlPackage) -> Result<(), StoreError> {
    let main_id = pkg.main_part_id().clone();
    let mut referenced = BTreeSet::new();
    collect_referenced_hf_rids(&pkg.main_part().root, &mut referenced);

    let stale: Vec<(String, Option<PartId>)> = pkg
        .relationships()
        .for_owner(Some(&main_id))
        .iter()
        .filter(|r| {
            (r.rel_type == REL_TYPE_HEADER || r.rel_type == REL_TYPE_FOOTER)
                && !referenced.contains(&r.id)
        })
        .map(|r| {
            let target = (r.target_mode == TargetMode::Internal)
                .then(|| r.resolved_target.clone())
                .flatten();
            (r.id.clone(), target)
        })
        .collect();

    for (rid, target_part) in stale {
        remove_relationship(pkg, Some(&main_id), &rid)?;
        let Some(hf_part_id) = target_part else {
            continue;
        };
        if is_part_targeted(pkg, &hf_part_id) {
            continue;
        }
        let child_targets: Vec<PartId> = pkg
            .relationships()
            .for_owner(Some(&hf_part_id))
            .iter()
            .filter_map(|r| {
                (r.target_mode == TargetMode::Internal)
                    .then(|| r.resolved_target.clone())
                    .flatten()
            })
            .collect();
        let _ = remove_part(pkg, &hf_part_id)?;
        for child_id in child_targets {
            if !is_part_targeted(pkg, &child_id) {
                let _ = remove_part(pkg, &child_id)?;
            }
        }
    }
    Ok(())
}

pub(super) fn merge_root_bindings(
    target_part: &mut OoxmlPart,
    inherited: &[NamespaceBinding],
) -> (bool, Vec<NamespaceBinding>) {
    let mut root_bindings = target_part.root.namespace_bindings().to_vec();
    let mut root_changed = false;
    let mut per_node_fallback = Vec::new();

    for b in inherited {
        if b.prefix.is_empty() {
            continue;
        }
        if let Some(existing) = root_bindings.iter().find(|x| x.prefix == b.prefix) {
            if existing.namespace != b.namespace {
                per_node_fallback.push(b.clone());
            }
        } else {
            root_bindings.push(b.clone());
            root_changed = true;
        }
    }

    if root_changed {
        let custom_prefix = target_part
            .root
            .meta
            .as_deref()
            .and_then(|m| m.custom_prefix.clone());
        target_part.root = Arc::new(OoxmlElement {
            id: target_part.root.id,
            kind: target_part.root.kind,
            prefix_tag: target_part.root.prefix_tag,
            namespace: target_part.root.namespace.clone(),
            local_name: Arc::clone(&target_part.root.local_name),
            meta: ElementMeta::from_parts(custom_prefix, Arc::from(root_bindings)),
            attributes: target_part.root.attributes.clone(),
            children: target_part.root.children.clone(),
        });
    }

    (root_changed, per_node_fallback)
}

pub(super) fn merge_subdoc_root_bindings(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
) -> Result<Vec<NamespaceBinding>, StoreError> {
    let sub_main = sub_pkg.main_part();
    let mut inherited = sub_main.root.namespace_bindings().to_vec();
    if let Ok(sub_body) = find_body(sub_main) {
        for b in sub_body.namespace_bindings() {
            if !inherited.iter().any(|x| x.prefix == b.prefix) {
                inherited.push(b.clone());
            }
        }
    }

    let mut main_part = out_pkg.main_part().clone();
    let (root_changed, per_block_fallback) = merge_root_bindings(&mut main_part, &inherited);
    if root_changed {
        ensure_part(out_pkg, main_part)?;
    }

    Ok(per_block_fallback)
}

pub(super) fn attach_missing_bindings(
    elem: Arc<OoxmlElement>,
    extra: &[NamespaceBinding],
) -> Arc<OoxmlElement> {
    if extra.is_empty() {
        return elem;
    }
    let mut bindings = elem.namespace_bindings().to_vec();
    let mut changed = false;
    for b in extra {
        if !bindings.iter().any(|x| x.prefix == b.prefix) {
            bindings.push(b.clone());
            changed = true;
        }
    }
    if !changed {
        return elem;
    }
    let custom_prefix = elem.meta.as_deref().and_then(|m| m.custom_prefix.clone());
    Arc::new(OoxmlElement {
        id: elem.id,
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: elem.attributes.clone(),
        children: elem.children.clone(),
    })
}

pub(super) fn collect_subdoc_bookmarks(
    elem: &OoxmlElement,
    chapter_idx: usize,
    bookmarks: &mut BookmarkAllocator,
    ctx: &mut ChapterRemapCtx,
    depth: usize,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    if elem.kind == NodeKind::BookmarkStart || elem.is_wml("bookmarkStart") {
        if let Some(old_id) = elem.wml_attr("id")
            && !ctx.bm_id_map.contains_key(old_id)
        {
            let new_id = bookmarks.allocate_id(Some(old_id));
            ctx.bm_id_map.insert(old_id.to_owned(), new_id);
        }
        if let Some(old_name) = elem.wml_attr("name")
            && !ctx.bm_name_map.contains_key(old_name)
        {
            let new_name = bookmarks.allocate_name(old_name, chapter_idx);
            if new_name != old_name {
                ctx.bm_name_map.insert(old_name.to_owned(), new_name);
            }
        }
    } else if (elem.kind == NodeKind::BookmarkEnd || elem.is_wml("bookmarkEnd"))
        && let Some(old_id) = elem.wml_attr("id")
        && !ctx.bm_id_map.contains_key(old_id)
    {
        let new_id = bookmarks.allocate_id(Some(old_id));
        ctx.bm_id_map.insert(old_id.to_owned(), new_id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_subdoc_bookmarks(ce, chapter_idx, bookmarks, ctx, depth + 1);
        }
    }
}

pub(super) fn sanitize_media_filename(part_path: &str) -> String {
    let raw_name = part_path.rsplit('/').next().unwrap_or("asset.bin");
    let mut out = String::with_capacity(raw_name.len().min(64));
    for ch in raw_name.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            out.push(ch);
        } else {
            out.push('_');
        }
        if out.len() >= 64 {
            break;
        }
    }
    if out.is_empty() || out.starts_with('.') {
        format!("asset{out}")
    } else {
        out
    }
}

pub(super) fn infer_media_mime(part_path: &str) -> &'static str {
    let ext = part_path.rsplit('.').next().map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("bmp") => "image/bmp",
        Some("tif" | "tiff") => "image/tiff",
        Some("webp") => "image/webp",
        Some("jxl") => "image/jxl",
        Some("svg") => "image/svg+xml",
        Some("xlsx") => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        Some("xlsm") => "application/vnd.ms-excel.sheet.macroEnabled.12",
        Some("xls") => "application/vnd.ms-excel",
        Some("bin") => "application/vnd.openxmlformats-officedocument.oleObject",
        _ => "application/octet-stream",
    }
}

pub(super) fn part_name_exists(pkg: &OoxmlPackage, candidate: &PartId) -> bool {
    let key = part_name_key(candidate.as_str());
    pkg.parts()
        .keys()
        .any(|id| part_name_key(id.as_str()) == key)
        || pkg
            .raw_parts()
            .keys()
            .any(|id| part_name_key(id.as_str()) == key)
}

pub(super) fn allocate_unique_part_in_dir(
    pkg: &OoxmlPackage,
    chapter_idx: usize,
    src_part: &PartId,
    default_dir: &str,
) -> Result<PartId, StoreError> {
    let dir = src_part
        .as_str()
        .rsplit_once('/')
        .map_or(default_dir, |(d, _)| d);
    let clean = sanitize_media_filename(src_part.as_str());
    let first = PartId::new(format!("{dir}/subdoc_{}_{}", chapter_idx + 1, clean))?;
    if !part_name_exists(pkg, &first) {
        return Ok(first);
    }
    let mut seq = 2usize;
    loop {
        let cand = PartId::new(format!(
            "{dir}/subdoc_{}_{}_{}",
            chapter_idx + 1,
            seq,
            clean
        ))?;
        if !part_name_exists(pkg, &cand) {
            return Ok(cand);
        }
        seq = seq.saturating_add(1);
    }
}

pub(super) fn allocate_unique_media_part_id(
    pkg: &OoxmlPackage,
    chapter_idx: usize,
    src_part: &PartId,
) -> Result<PartId, StoreError> {
    allocate_unique_part_in_dir(pkg, chapter_idx, src_part, "word/media")
}

pub(super) fn allocate_unique_hf_part_id(
    pkg: &OoxmlPackage,
    chapter_idx: usize,
    is_header: bool,
) -> Result<PartId, StoreError> {
    let stem = if is_header { "header" } else { "footer" };
    let mut seq = 1usize;
    loop {
        let cand = PartId::new(format!(
            "word/{stem}_subdoc_{}_{}.xml",
            chapter_idx + 1,
            seq
        ))?;
        if !part_name_exists(pkg, &cand) {
            return Ok(cand);
        }
        seq = seq.saturating_add(1);
    }
}

pub(super) fn rel_target_from_owner(owner: &PartId, target: &PartId) -> String {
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

pub(super) fn is_diagram_or_chart_rel_type(rel_type: &str) -> bool {
    matches!(
        rel_type,
        REL_TYPE_DIAGRAM_DATA
            | REL_TYPE_DIAGRAM_LAYOUT
            | REL_TYPE_DIAGRAM_COLORS
            | REL_TYPE_DIAGRAM_QUICK_STYLE
            | REL_TYPE_DIAGRAM_DRAWING
            | REL_TYPE_CHART
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn copy_payload_relationship(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
    out_owner: &PartId,
    rel: &crate::opc::Relationship,
    chapter_idx: usize,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<Option<String>, StoreError> {
    if rel.target_mode == TargetMode::External {
        let new_id = add_relationship(
            out_pkg,
            Some(out_owner),
            &rel.rel_type,
            &rel.raw_target,
            TargetMode::External,
        )?;
        return Ok(Some(new_id));
    }
    let Some(target) = &rel.resolved_target else {
        return Ok(None);
    };
    let key = part_name_key(target.as_str());
    let dest_id = if let Some(existing) = copied_parts.get(&key) {
        existing.clone()
    } else {
        let allocated = allocate_unique_media_part_id(out_pkg, chapter_idx, target)?;
        if let Some(bytes) = sub_pkg.raw_part(target) {
            let ct = sub_pkg
                .content_types()
                .resolve(target.as_str())
                .unwrap_or_else(|| infer_media_mime(target.as_str()));
            ensure_raw_part(out_pkg, allocated.clone(), ct, bytes.to_vec())?;
        } else if let Some(part) = sub_pkg.part(target) {
            let mut cloned = part.clone();
            cloned.part_id = allocated.clone();
            ensure_part(out_pkg, cloned)?;
        } else {
            return Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::DanglingRelationshipTarget,
                message: format!("subdocument media part `{}` is missing", target.as_str()),
            });
        }
        copied_parts.insert(key, allocated.clone());
        allocated
    };
    let rel_target = rel_target_from_owner(out_owner, &dest_id);
    let new_id = add_relationship(
        out_pkg,
        Some(out_owner),
        &rel.rel_type,
        &rel_target,
        TargetMode::Internal,
    )?;
    Ok(Some(new_id))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn copy_nested_part_graph(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
    out_owner: &PartId,
    rel: &crate::opc::Relationship,
    chapter_idx: usize,
    base_ctx: &ChapterRemapCtx,
    bookmarks: &mut BookmarkAllocator,
    copied_parts: &mut BTreeMap<String, PartId>,
    depth: usize,
) -> Result<Option<String>, StoreError> {
    if rel.target_mode == TargetMode::External {
        let new_id = add_relationship(
            out_pkg,
            Some(out_owner),
            &rel.rel_type,
            &rel.raw_target,
            TargetMode::External,
        )?;
        return Ok(Some(new_id));
    }
    let Some(target) = &rel.resolved_target else {
        return Ok(None);
    };
    let key = part_name_key(target.as_str());
    let dest_id = if let Some(existing) = copied_parts.get(&key) {
        existing.clone()
    } else if depth > MAX_WALK_DEPTH {
        return Ok(None);
    } else {
        let allocated = allocate_unique_part_in_dir(out_pkg, chapter_idx, target, "word/media")?;
        copied_parts.insert(key, allocated.clone());
        if let Some(src_part) = sub_pkg.part(target) {
            let mut dest_part = OoxmlPart {
                part_id: allocated.clone(),
                content_type: src_part.content_type.clone(),
                root: Arc::clone(&src_part.root),
            };
            ensure_part(out_pkg, dest_part.clone())?;

            let mut nested_rid_map = BTreeMap::new();
            for child_rel in sub_pkg.relationships().for_owner(Some(target)) {
                if let Some(new_child_rid) = copy_nested_part_graph(
                    out_pkg,
                    sub_pkg,
                    &allocated,
                    child_rel,
                    chapter_idx,
                    base_ctx,
                    bookmarks,
                    copied_parts,
                    depth + 1,
                )? {
                    nested_rid_map.insert(child_rel.id.clone(), new_child_rid);
                }
            }

            let mut nested_ctx = ChapterRemapCtx {
                rid_map: nested_rid_map,
                num_id_map: base_ctx.num_id_map.clone(),
                fn_id_map: base_ctx.fn_id_map.clone(),
                en_id_map: base_ctx.en_id_map.clone(),
                comment_id_map: base_ctx.comment_id_map.clone(),
                para_id_map: base_ctx.para_id_map.clone(),
                durable_id_map: base_ctx.durable_id_map.clone(),
                bm_id_map: BTreeMap::new(),
                bm_name_map: base_ctx.bm_name_map.clone(),
                bib_tag_map: base_ctx.bib_tag_map.clone(),
            };
            collect_subdoc_bookmarks(&dest_part.root, chapter_idx, bookmarks, &mut nested_ctx, 0);
            let builder = WmlBuilder::for_part(&dest_part);
            let mut alloc = NodeIdAllocator::from_part(&dest_part);
            dest_part.root =
                remap_cloned_element(&dest_part.root, &nested_ctx, &builder, &mut alloc, 0);
            ensure_part(out_pkg, dest_part)?;
        } else if let Some(bytes) = sub_pkg.raw_part(target) {
            let ct = sub_pkg
                .content_types()
                .resolve(target.as_str())
                .unwrap_or_else(|| infer_media_mime(target.as_str()));
            ensure_raw_part(out_pkg, allocated.clone(), ct, bytes.to_vec())?;
        } else {
            return Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::DanglingRelationshipTarget,
                message: format!("subdocument nested part `{}` is missing", target.as_str()),
            });
        }
        allocated
    };

    let rel_target = rel_target_from_owner(out_owner, &dest_id);
    let new_id = add_relationship(
        out_pkg,
        Some(out_owner),
        &rel.rel_type,
        &rel_target,
        TargetMode::Internal,
    )?;
    Ok(Some(new_id))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn copy_header_footer_relationship(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
    out_owner: &PartId,
    rel: &crate::opc::Relationship,
    chapter_idx: usize,
    base_ctx: &ChapterRemapCtx,
    bookmarks: &mut BookmarkAllocator,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<Option<String>, StoreError> {
    if rel.target_mode != TargetMode::Internal {
        return Ok(None);
    }
    let Some(src_part_id) = &rel.resolved_target else {
        return Ok(None);
    };
    let Some(src_part) = sub_pkg.part(src_part_id) else {
        return Ok(None);
    };
    let is_header = rel.rel_type == REL_TYPE_HEADER;
    let dest_id = allocate_unique_hf_part_id(out_pkg, chapter_idx, is_header)?;
    let expected_ct = if is_header {
        CONTENT_TYPE_HEADER
    } else {
        CONTENT_TYPE_FOOTER
    };
    let mut dest_part = OoxmlPart {
        part_id: dest_id.clone(),
        content_type: expected_ct.to_owned(),
        root: Arc::clone(&src_part.root),
    };
    ensure_part(out_pkg, dest_part.clone())?;
    let hf_rid_map = copy_owner_relationships(
        out_pkg,
        sub_pkg,
        src_part_id,
        dest_id.clone(),
        chapter_idx,
        false,
        base_ctx,
        bookmarks,
        copied_parts,
    )?;
    let mut hf_ctx = ChapterRemapCtx {
        rid_map: hf_rid_map,
        num_id_map: base_ctx.num_id_map.clone(),
        fn_id_map: base_ctx.fn_id_map.clone(),
        en_id_map: base_ctx.en_id_map.clone(),
        comment_id_map: base_ctx.comment_id_map.clone(),
        para_id_map: base_ctx.para_id_map.clone(),
        durable_id_map: base_ctx.durable_id_map.clone(),
        bm_id_map: BTreeMap::new(),
        bm_name_map: base_ctx.bm_name_map.clone(),
        bib_tag_map: base_ctx.bib_tag_map.clone(),
    };
    collect_subdoc_bookmarks(&dest_part.root, chapter_idx, bookmarks, &mut hf_ctx, 0);
    if !hf_ctx.rid_map.is_empty()
        || !hf_ctx.num_id_map.is_empty()
        || !hf_ctx.bm_id_map.is_empty()
        || !hf_ctx.bm_name_map.is_empty()
        || !hf_ctx.bib_tag_map.is_empty()
        || !hf_ctx.comment_id_map.is_empty()
    {
        let builder = WmlBuilder::for_part(&dest_part);
        let mut alloc = NodeIdAllocator::from_part(&dest_part);
        dest_part.root = remap_cloned_element(&dest_part.root, &hf_ctx, &builder, &mut alloc, 0);
        ensure_part(out_pkg, dest_part)?;
    }
    let rel_target = rel_target_from_owner(out_owner, &dest_id);
    let new_id = add_relationship(
        out_pkg,
        Some(out_owner),
        &rel.rel_type,
        &rel_target,
        TargetMode::Internal,
    )?;
    Ok(Some(new_id))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn copy_owner_relationships(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
    sub_owner: &PartId,
    out_owner: PartId,
    chapter_idx: usize,
    allow_hf: bool,
    base_ctx: &ChapterRemapCtx,
    bookmarks: &mut BookmarkAllocator,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<BTreeMap<String, String>, StoreError> {
    let mut rid_map = BTreeMap::new();
    for rel in sub_pkg.relationships().for_owner(Some(sub_owner)) {
        if is_payload_relationship_type(&rel.rel_type) {
            if let Some(new_id) = copy_payload_relationship(
                out_pkg,
                sub_pkg,
                &out_owner,
                rel,
                chapter_idx,
                copied_parts,
            )? {
                rid_map.insert(rel.id.clone(), new_id);
            }
        } else if rel.rel_type == REL_TYPE_HYPERLINK {
            if rel.target_mode == TargetMode::External {
                let new_id = add_relationship(
                    out_pkg,
                    Some(&out_owner),
                    REL_TYPE_HYPERLINK,
                    &rel.raw_target,
                    TargetMode::External,
                )?;
                rid_map.insert(rel.id.clone(), new_id);
            }
        } else if is_diagram_or_chart_rel_type(&rel.rel_type) {
            if let Some(new_id) = copy_nested_part_graph(
                out_pkg,
                sub_pkg,
                &out_owner,
                rel,
                chapter_idx,
                base_ctx,
                bookmarks,
                copied_parts,
                0,
            )? {
                rid_map.insert(rel.id.clone(), new_id);
            }
        } else if allow_hf
            && (rel.rel_type == REL_TYPE_HEADER || rel.rel_type == REL_TYPE_FOOTER)
            && let Some(new_id) = copy_header_footer_relationship(
                out_pkg,
                sub_pkg,
                &out_owner,
                rel,
                chapter_idx,
                base_ctx,
                bookmarks,
                copied_parts,
            )?
        {
            rid_map.insert(rel.id.clone(), new_id);
        }
    }
    Ok(rid_map)
}
