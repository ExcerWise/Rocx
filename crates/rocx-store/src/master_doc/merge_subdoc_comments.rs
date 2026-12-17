use super::{
    Arc, BTreeMap, BTreeSet, BibSource, BookmarkAllocator, CONTENT_TYPE_COMMENTS,
    CONTENT_TYPE_COMMENTS_EXTENDED, CONTENT_TYPE_COMMENTS_EXTENSIBLE, CONTENT_TYPE_COMMENTS_IDS,
    ChapterRemapCtx, ElementMeta, EngineError, MAX_BIB_SOURCES, MAX_BIB_TAG_LEN, MAX_WALK_DEPTH,
    NodeIdAllocator, NodeKind, NoteKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId,
    REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_COMMENTS_EXTENSIBLE,
    REL_TYPE_COMMENTS_IDS, REL_TYPE_NUMBERING, StoreError, TargetMode, WmlBuilder, XmlNamespace,
    adapt_element_fresh, adapt_existing_elem_wml_attr, add_relationship, allocate_positive_note_id,
    attach_missing_bindings, collect_subdoc_bookmarks, copy_owner_relationships,
    ensure_notes_part_with_separators, ensure_numbering_part, ensure_part,
    import_styles_from_template, insert_abstract_and_num_in_order, map_rej_to_store_err,
    merge_root_bindings, next_unused_wml_id, parse_i64_bytes, part_name_key,
    read_bibliography_from_package, rel_target_from_owner, remap_cloned_element,
    resolve_notes_part_id, styles_part, truncate_with_suffix,
    write_bibliography_to_package_with_parts,
};

pub(super) fn resolve_numbering_part_id(pkg: &OoxmlPackage) -> Option<PartId> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == REL_TYPE_NUMBERING
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && pkg.part(target).is_some()
        {
            return Some(target.clone());
        }
    }
    PartId::new("word/numbering.xml")
        .ok()
        .filter(|id| pkg.part(id).is_some())
}

pub(super) fn merge_subdoc_numbering(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
) -> Result<BTreeMap<String, String>, StoreError> {
    let Some(sub_num_id) = resolve_numbering_part_id(sub_pkg) else {
        return Ok(BTreeMap::new());
    };
    let Some(sub_num_part) = sub_pkg.part(&sub_num_id) else {
        return Ok(BTreeMap::new());
    };
    let has_entries = sub_num_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|e| e.is_wml("abstractNum") || e.is_wml("num"));
    if !has_entries {
        return Ok(BTreeMap::new());
    }

    let out_num_id = ensure_numbering_part(out_pkg)?;
    let mut out_num_part = out_pkg
        .part(&out_num_id)
        .ok_or_else(|| StoreError::MissingPart(out_num_id.clone()))?
        .clone();

    let mut abs_id_map: BTreeMap<String, String> = BTreeMap::new();
    let mut num_id_map: BTreeMap<String, String> = BTreeMap::new();
    let builder = WmlBuilder::for_part(&out_num_part);
    let mut alloc = NodeIdAllocator::from_part(&out_num_part);

    let mut next_abs = next_unused_wml_id(&out_num_part, "abstractNum", "abstractNumId", 0);
    let mut next_num = next_unused_wml_id(&out_num_part, "num", "numId", 1);

    let mut pending_abs = Vec::new();
    for child in &sub_num_part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.is_wml("abstractNum")
            && let Some(old_abs) = elem.wml_attr("abstractNumId")
        {
            let new_abs = next_abs.to_string();
            next_abs = next_abs.saturating_add(1);
            abs_id_map.insert(old_abs.to_owned(), new_abs.clone());
            let cloned = adapt_element_with_attr_override(
                elem,
                "abstractNumId",
                &new_abs,
                &builder,
                &mut alloc,
            );
            pending_abs.push(cloned);
        }
    }

    let mut pending_nums = Vec::new();
    for child in &sub_num_part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.is_wml("num")
            && let Some(old_num) = elem.wml_attr("numId")
        {
            let new_num = next_num.to_string();
            next_num = next_num.saturating_add(1);
            num_id_map.insert(old_num.to_owned(), new_num.clone());
            let cloned = remap_num_element(elem, &new_num, &abs_id_map, &builder, &mut alloc);
            pending_nums.push(cloned);
        }
    }

    for abs in pending_abs {
        let dummy_num = pending_nums.first().cloned();
        if let Some(num) = dummy_num {
            out_num_part.root =
                insert_abstract_and_num_in_order(&out_num_part.root, Some(abs), num);
            pending_nums.remove(0);
        } else {
            out_num_part.root = insert_abstract_only(&out_num_part.root, abs);
        }
    }
    for num in pending_nums {
        out_num_part.root = insert_abstract_and_num_in_order(&out_num_part.root, None, num);
    }

    ensure_part(out_pkg, out_num_part)?;
    Ok(num_id_map)
}

pub(super) fn insert_abstract_only(
    root: &Arc<OoxmlElement>,
    abs: Arc<OoxmlElement>,
) -> Arc<OoxmlElement> {
    let mut next_children = Vec::with_capacity(root.children.len() + 1);
    let mut inserted = false;
    for child in &root.children {
        let is_num_or_cleanup = child
            .as_element()
            .is_some_and(|e| e.is_wml("num") || e.is_wml("numIdMacAtCleanup"));
        if is_num_or_cleanup && !inserted {
            next_children.push(OoxmlNode::Element(Arc::clone(&abs)));
            inserted = true;
        }
        next_children.push(child.clone());
    }
    if !inserted {
        next_children.push(OoxmlNode::Element(abs));
    }
    root.with_children(next_children)
}

pub(super) fn adapt_element_with_attr_override(
    elem: &OoxmlElement,
    attr_local: &str,
    new_val: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let adapted = adapt_element_fresh(elem, builder, alloc);
    let mut attrs = Vec::with_capacity(adapted.attributes.len() + 1);
    let mut replaced = false;
    for a in &adapted.attributes {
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
    adapted.with_attributes(attrs)
}

pub(super) fn remap_num_element(
    elem: &OoxmlElement,
    new_num_id: &str,
    abs_id_map: &BTreeMap<String, String>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut base = adapt_element_with_attr_override(elem, "numId", new_num_id, builder, alloc);
    let mut changed = false;
    let next_children = base
        .children
        .iter()
        .map(|node| {
            let Some(ce) = node.as_element() else {
                return node.clone();
            };
            if ce.is_wml("abstractNumId")
                && let Some(old_abs) = ce.wml_attr("val")
                && let Some(new_abs) = abs_id_map.get(old_abs)
            {
                changed = true;
                return OoxmlNode::Element(adapt_element_with_attr_override(
                    ce, "val", new_abs, builder, alloc,
                ));
            }
            node.clone()
        })
        .collect::<Vec<_>>();
    if changed {
        base = base.with_children(next_children);
    }
    base
}

pub(super) fn merge_subdoc_styles(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
    num_id_map: &BTreeMap<String, String>,
) -> Result<(), StoreError> {
    let report = import_styles_from_template(out_pkg, sub_pkg, None, false, false)
        .map_err(map_rej_to_store_err)?;
    if report.imported_style_ids.is_empty() || num_id_map.is_empty() {
        return Ok(());
    }
    let Some(styles) = styles_part(out_pkg).cloned() else {
        return Ok(());
    };
    let imported: BTreeSet<&str> = report
        .imported_style_ids
        .iter()
        .map(String::as_str)
        .collect();
    let builder = WmlBuilder::for_part(&styles);
    let mut alloc = NodeIdAllocator::from_part(&styles);
    let empty_ctx = ChapterRemapCtx {
        num_id_map: num_id_map.clone(),
        ..ChapterRemapCtx::default()
    };
    let mut changed = false;
    let next_children = styles
        .root
        .children
        .iter()
        .map(|node| {
            let Some(ce) = node.as_element() else {
                return node.clone();
            };
            if ce.is_wml("style")
                && ce
                    .wml_attr("styleId")
                    .is_some_and(|sid| imported.contains(sid))
            {
                changed = true;
                return OoxmlNode::Element(remap_cloned_element(
                    ce, &empty_ctx, &builder, &mut alloc, 0,
                ));
            }
            node.clone()
        })
        .collect::<Vec<_>>();
    if changed {
        ensure_part(
            out_pkg,
            OoxmlPart {
                part_id: styles.part_id,
                content_type: styles.content_type,
                root: styles.root.with_children(next_children),
            },
        )?;
    }
    Ok(())
}

pub(super) fn sources_equal_ignoring_tag(a: &BibSource, b: &BibSource) -> bool {
    a.source_type == b.source_type
        && a.title == b.title
        && a.authors == b.authors
        && a.year == b.year
        && a.publisher == b.publisher
        && a.city == b.city
        && a.journal_name == b.journal_name
        && a.volume == b.volume
        && a.issue == b.issue
        && a.pages == b.pages
        && a.url == b.url
        && a.doi == b.doi
        && a.access_date == b.access_date
}

pub(super) fn allocate_bib_tag(
    existing: &BTreeMap<String, BibSource>,
    base_tag: &str,
    chapter_idx: usize,
) -> String {
    let first = truncate_with_suffix(
        base_tag,
        &format!("_ch{}", chapter_idx + 1),
        MAX_BIB_TAG_LEN,
    );
    if !existing.contains_key(&first) {
        return first;
    }
    let mut seq = 2usize;
    loop {
        let cand = truncate_with_suffix(
            base_tag,
            &format!("_ch{}_{}", chapter_idx + 1, seq),
            MAX_BIB_TAG_LEN,
        );
        if !existing.contains_key(&cand) {
            return cand;
        }
        seq = seq.saturating_add(1);
    }
}

pub(super) fn merge_subdoc_bibliography(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
    chapter_idx: usize,
) -> Result<BTreeMap<String, String>, StoreError> {
    let sub_bib = read_bibliography_from_package(sub_pkg);
    if sub_bib.sources.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut out_bib = read_bibliography_from_package(out_pkg);
    let mut tag_map = BTreeMap::new();

    for (tag, mut src) in sub_bib.sources {
        if let Some(existing) = out_bib.sources.get(&tag) {
            if sources_equal_ignoring_tag(existing, &src) {
                continue;
            }
            if out_bib.sources.len() >= MAX_BIB_SOURCES {
                return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                    format!("merged bibliography exceeds {MAX_BIB_SOURCES} sources"),
                )));
            }
            let new_tag = allocate_bib_tag(&out_bib.sources, &tag, chapter_idx);
            src.tag = new_tag.clone();
            out_bib.sources.insert(new_tag.clone(), src);
            tag_map.insert(tag, new_tag);
        } else {
            if out_bib.sources.len() >= MAX_BIB_SOURCES {
                return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                    format!("merged bibliography exceeds {MAX_BIB_SOURCES} sources"),
                )));
            }
            out_bib.sources.insert(tag, src);
        }
    }

    write_bibliography_to_package_with_parts(out_pkg, &out_bib)?;
    Ok(tag_map)
}

pub(super) fn resolve_main_related_part_id(
    pkg: &OoxmlPackage,
    rel_type: &str,
    fallback_path: &str,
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
    PartId::new(fallback_path)
        .ok()
        .filter(|id| pkg.part(id).is_some())
}

pub(super) fn ensure_owner_rel_to_part(
    pkg: &mut OoxmlPackage,
    owner: Option<&PartId>,
    rel_type: &str,
    target_id: &PartId,
) -> Result<(), StoreError> {
    let has_rel = pkg.relationships().for_owner(owner).iter().any(|r| {
        r.rel_type == rel_type
            && r.target_mode == TargetMode::Internal
            && r.resolved_target
                .as_ref()
                .is_some_and(|t| part_name_key(t.as_str()) == part_name_key(target_id.as_str()))
    });
    if !has_rel {
        let rel_target = match owner {
            Some(owner_id) => rel_target_from_owner(owner_id, target_id),
            None => target_id.as_str().to_owned(),
        };
        add_relationship(pkg, owner, rel_type, &rel_target, TargetMode::Internal)?;
    }
    Ok(())
}

pub(super) fn ensure_main_rel_to_part(
    pkg: &mut OoxmlPackage,
    rel_type: &str,
    target_id: &PartId,
) -> Result<(), StoreError> {
    let main_id = pkg.main_part_id().clone();
    ensure_owner_rel_to_part(pkg, Some(&main_id), rel_type, target_id)
}

pub(super) fn collect_all_hex_attr_values(
    pkg: &OoxmlPackage,
    local_names: &[&str],
) -> BTreeSet<String> {
    let mut used = BTreeSet::new();
    let mut stack = Vec::new();
    for (part_id, part) in pkg.parts() {
        if part_id.as_str().ends_with(".rels") {
            continue;
        }
        stack.push(part.root.as_ref());
        while let Some(elem) = stack.pop() {
            for attr in &elem.attributes {
                if local_names.contains(&attr.local_name.as_ref()) {
                    used.insert(attr.value.to_ascii_uppercase());
                }
            }
            for child in &elem.children {
                if let Some(ce) = child.as_element() {
                    stack.push(ce.as_ref());
                }
            }
        }
    }
    used
}

pub(super) fn allocate_fresh_8hex(used: &mut BTreeSet<String>, seed: &mut u32) -> String {
    loop {
        if *seed == 0 {
            *seed = 1;
        }
        let cand = format!("{:08X}", *seed);
        *seed = seed.wrapping_add(1);
        if used.insert(cand.clone()) {
            return cand;
        }
    }
}

pub(super) fn collect_subdoc_hex_ids_from_elem(
    elem: &OoxmlElement,
    local_names: &[&str],
    used: &mut BTreeSet<String>,
    remap: &mut BTreeMap<String, String>,
    seed: &mut u32,
    depth: usize,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    for attr in &elem.attributes {
        if local_names.contains(&attr.local_name.as_ref()) {
            let upper = attr.value.to_ascii_uppercase();
            if !remap.contains_key(&upper) && !used.insert(upper.clone()) {
                let fresh = allocate_fresh_8hex(used, seed);
                remap.insert(upper, fresh);
            }
        }
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_subdoc_hex_ids_from_elem(ce, local_names, used, remap, seed, depth + 1);
        }
    }
}

pub(super) fn ensure_comments_target_part(
    out_pkg: &mut OoxmlPackage,
    rel_type: &str,
    default_path: &str,
    default_ct: &str,
    template_root: &OoxmlElement,
) -> Result<OoxmlPart, StoreError> {
    if let Some(existing_id) = resolve_main_related_part_id(out_pkg, rel_type, default_path) {
        ensure_main_rel_to_part(out_pkg, rel_type, &existing_id)?;
        return out_pkg
            .part(&existing_id)
            .cloned()
            .ok_or(StoreError::MissingPart(existing_id));
    }
    let part_id = PartId::new(default_path)?;
    let mut alloc = NodeIdAllocator::new();
    let custom_prefix = template_root
        .meta
        .as_deref()
        .and_then(|m| m.custom_prefix.clone());
    let root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: template_root.kind,
        prefix_tag: template_root.prefix_tag,
        namespace: template_root.namespace.clone(),
        local_name: Arc::clone(&template_root.local_name),
        meta: ElementMeta::from_parts(
            custom_prefix,
            Arc::from(template_root.namespace_bindings().to_vec()),
        ),
        attributes: template_root.attributes.clone(),
        children: Box::new([]),
    });
    let part = OoxmlPart {
        part_id: part_id.clone(),
        content_type: default_ct.to_owned(),
        root,
    };
    ensure_part(out_pkg, part.clone())?;
    ensure_main_rel_to_part(out_pkg, rel_type, &part_id)?;
    Ok(part)
}

pub(super) fn merge_comment_extension_part(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
    rel_type: &str,
    default_path: &str,
    default_ct: &str,
    ctx: &ChapterRemapCtx,
) -> Result<(), StoreError> {
    let Some(sub_part_id) = resolve_main_related_part_id(sub_pkg, rel_type, default_path) else {
        return Ok(());
    };
    let Some(sub_part) = sub_pkg.part(&sub_part_id) else {
        return Ok(());
    };
    let entries: Vec<&Arc<OoxmlElement>> = sub_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .collect();
    if entries.is_empty() {
        return Ok(());
    }
    let mut out_part =
        ensure_comments_target_part(out_pkg, rel_type, default_path, default_ct, &sub_part.root)?;
    let (_, extra_bindings) =
        merge_root_bindings(&mut out_part, sub_part.root.namespace_bindings());
    let builder = WmlBuilder::for_part(&out_part);
    let mut alloc = NodeIdAllocator::from_part(&out_part);
    let mut next_children = out_part.root.children.to_vec();
    for entry in entries {
        let cloned = remap_cloned_element(entry, ctx, &builder, &mut alloc, 0);
        let with_bindings = attach_missing_bindings(cloned, &extra_bindings);
        next_children.push(OoxmlNode::Element(with_bindings));
    }
    out_part.root = out_part.root.with_children(next_children);
    ensure_part(out_pkg, out_part)?;
    Ok(())
}

pub(super) fn merge_subdoc_comments(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
    chapter_idx: usize,
    bookmarks: &mut BookmarkAllocator,
    base_ctx: &ChapterRemapCtx,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<BTreeMap<String, String>, StoreError> {
    let Some(sub_comments_id) =
        resolve_main_related_part_id(sub_pkg, REL_TYPE_COMMENTS, "word/comments.xml")
    else {
        return Ok(BTreeMap::new());
    };
    let Some(sub_comments_part) = sub_pkg.part(&sub_comments_id) else {
        return Ok(BTreeMap::new());
    };
    let sub_comments: Vec<&Arc<OoxmlElement>> = sub_comments_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::Comment || e.is_wml("comment"))
        .collect();
    if sub_comments.is_empty() {
        return Ok(BTreeMap::new());
    }

    let mut out_comments_part = ensure_comments_target_part(
        out_pkg,
        REL_TYPE_COMMENTS,
        "word/comments.xml",
        CONTENT_TYPE_COMMENTS,
        &sub_comments_part.root,
    )?;
    let (_, extra_bindings) = merge_root_bindings(
        &mut out_comments_part,
        sub_comments_part.root.namespace_bindings(),
    );

    let mut used_comment_ids = BTreeSet::new();
    let mut next_comment_num: i64 = 0;
    for child in &out_comments_part.root.children {
        if let Some(ce) = child.as_element()
            && (ce.kind == NodeKind::Comment || ce.is_wml("comment"))
            && let Some(id) = ce.wml_attr("id")
        {
            used_comment_ids.insert(id.to_owned());
            if let Some(parsed) = parse_i64_bytes(id.as_bytes())
                && parsed >= next_comment_num
            {
                next_comment_num = parsed.saturating_add(1);
            }
        }
    }

    let mut used_para_ids = collect_all_hex_attr_values(out_pkg, &["paraId", "paraIdParent"]);
    let mut used_durable_ids = collect_all_hex_attr_values(out_pkg, &["durableId"]);
    let mut para_id_map = BTreeMap::new();
    let mut durable_id_map = BTreeMap::new();
    let mut hex_seed: u32 = ((chapter_idx as u32) + 1).saturating_mul(0x1000);

    collect_subdoc_hex_ids_from_elem(
        &sub_comments_part.root,
        &["paraId"],
        &mut used_para_ids,
        &mut para_id_map,
        &mut hex_seed,
        0,
    );
    for (rel_type, fallback_path, attr_names) in [
        (
            REL_TYPE_COMMENTS_EXTENDED,
            "word/commentsExtended.xml",
            &["paraId", "paraIdParent"][..],
        ),
        (
            REL_TYPE_COMMENTS_IDS,
            "word/commentsIds.xml",
            &["paraId"][..],
        ),
    ] {
        if let Some(pid) = resolve_main_related_part_id(sub_pkg, rel_type, fallback_path)
            && let Some(part) = sub_pkg.part(&pid)
        {
            collect_subdoc_hex_ids_from_elem(
                &part.root,
                attr_names,
                &mut used_para_ids,
                &mut para_id_map,
                &mut hex_seed,
                0,
            );
        }
    }
    for (rel_type, fallback_path) in [
        (REL_TYPE_COMMENTS_IDS, "word/commentsIds.xml"),
        (REL_TYPE_COMMENTS_EXTENSIBLE, "word/commentsExtensible.xml"),
    ] {
        if let Some(pid) = resolve_main_related_part_id(sub_pkg, rel_type, fallback_path)
            && let Some(part) = sub_pkg.part(&pid)
        {
            collect_subdoc_hex_ids_from_elem(
                &part.root,
                &["durableId"],
                &mut used_durable_ids,
                &mut durable_id_map,
                &mut hex_seed,
                0,
            );
        }
    }

    let comment_rid_map = copy_owner_relationships(
        out_pkg,
        sub_pkg,
        &sub_comments_id,
        out_comments_part.part_id.clone(),
        chapter_idx,
        false,
        base_ctx,
        bookmarks,
        copied_parts,
    )?;

    let mut comment_ctx = ChapterRemapCtx {
        rid_map: comment_rid_map,
        num_id_map: base_ctx.num_id_map.clone(),
        fn_id_map: base_ctx.fn_id_map.clone(),
        en_id_map: base_ctx.en_id_map.clone(),
        comment_id_map: BTreeMap::new(),
        para_id_map: para_id_map.clone(),
        durable_id_map: durable_id_map.clone(),
        bm_id_map: BTreeMap::new(),
        bm_name_map: base_ctx.bm_name_map.clone(),
        bib_tag_map: base_ctx.bib_tag_map.clone(),
    };
    for c in &sub_comments {
        collect_subdoc_bookmarks(c, chapter_idx, bookmarks, &mut comment_ctx, 0);
    }

    let mut comment_id_map = BTreeMap::new();
    let builder = WmlBuilder::for_part(&out_comments_part);
    let mut alloc = NodeIdAllocator::from_part(&out_comments_part);
    let mut next_children = out_comments_part.root.children.to_vec();

    for c in sub_comments {
        let Some(old_id) = c.wml_attr("id") else {
            continue;
        };
        let new_id = if used_comment_ids.insert(old_id.to_owned()) {
            if let Some(parsed) = parse_i64_bytes(old_id.as_bytes())
                && parsed >= next_comment_num
            {
                next_comment_num = parsed.saturating_add(1);
            }
            old_id.to_owned()
        } else {
            loop {
                let cand = next_comment_num.to_string();
                next_comment_num = next_comment_num.saturating_add(1);
                if used_comment_ids.insert(cand.clone()) {
                    break cand;
                }
            }
        };
        comment_id_map.insert(old_id.to_owned(), new_id.clone());
        let remapped = remap_cloned_element(c, &comment_ctx, &builder, &mut alloc, 0);
        let updated = adapt_existing_elem_wml_attr(&remapped, "id", &new_id, &builder);
        let updated = attach_missing_bindings(updated, &extra_bindings);
        next_children.push(OoxmlNode::Element(updated));
    }

    out_comments_part.root = out_comments_part.root.with_children(next_children);
    ensure_part(out_pkg, out_comments_part)?;

    let ext_ctx = ChapterRemapCtx {
        para_id_map,
        durable_id_map,
        ..ChapterRemapCtx::default()
    };
    merge_comment_extension_part(
        out_pkg,
        sub_pkg,
        REL_TYPE_COMMENTS_EXTENDED,
        "word/commentsExtended.xml",
        CONTENT_TYPE_COMMENTS_EXTENDED,
        &ext_ctx,
    )?;
    merge_comment_extension_part(
        out_pkg,
        sub_pkg,
        REL_TYPE_COMMENTS_IDS,
        "word/commentsIds.xml",
        CONTENT_TYPE_COMMENTS_IDS,
        &ext_ctx,
    )?;
    merge_comment_extension_part(
        out_pkg,
        sub_pkg,
        REL_TYPE_COMMENTS_EXTENSIBLE,
        "word/commentsExtensible.xml",
        CONTENT_TYPE_COMMENTS_EXTENSIBLE,
        &ext_ctx,
    )?;

    Ok(comment_id_map)
}

pub(super) fn merge_subdoc_notes(
    out_pkg: &mut OoxmlPackage,
    sub_pkg: &OoxmlPackage,
    note_kind: NoteKind,
    chapter_idx: usize,
    bookmarks: &mut BookmarkAllocator,
    base_ctx: &ChapterRemapCtx,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<BTreeMap<String, String>, StoreError> {
    let Some(sub_notes_id) = resolve_notes_part_id(sub_pkg, note_kind) else {
        return Ok(BTreeMap::new());
    };
    let Some(sub_notes_part) = sub_pkg.part(&sub_notes_id) else {
        return Ok(BTreeMap::new());
    };
    let positive_notes: Vec<&Arc<OoxmlElement>> = sub_notes_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| {
            e.kind == NodeKind::Note
                && e.wml_attr("id")
                    .and_then(|v| parse_i64_bytes(v.as_bytes()))
                    .is_some_and(|id| id >= 1)
        })
        .collect();
    if positive_notes.is_empty() {
        return Ok(BTreeMap::new());
    }

    let mut touched = Vec::new();
    let mut out_notes_part = ensure_notes_part_with_separators(out_pkg, note_kind, &mut touched)
        .map_err(map_rej_to_store_err)?;
    let (_, extra_bindings) = merge_root_bindings(
        &mut out_notes_part,
        sub_notes_part.root.namespace_bindings(),
    );
    let note_rid_map = copy_owner_relationships(
        out_pkg,
        sub_pkg,
        &sub_notes_id,
        out_notes_part.part_id.clone(),
        chapter_idx,
        false,
        base_ctx,
        bookmarks,
        copied_parts,
    )?;

    let mut note_ctx = ChapterRemapCtx {
        rid_map: note_rid_map,
        num_id_map: base_ctx.num_id_map.clone(),
        comment_id_map: base_ctx.comment_id_map.clone(),
        para_id_map: base_ctx.para_id_map.clone(),
        durable_id_map: base_ctx.durable_id_map.clone(),
        bm_name_map: base_ctx.bm_name_map.clone(),
        bib_tag_map: base_ctx.bib_tag_map.clone(),
        ..ChapterRemapCtx::default()
    };
    for note in &positive_notes {
        collect_subdoc_bookmarks(note, chapter_idx, bookmarks, &mut note_ctx, 0);
    }

    let mut note_id_map = BTreeMap::new();
    let builder = WmlBuilder::for_part(&out_notes_part);
    let mut alloc = NodeIdAllocator::from_part(&out_notes_part);
    let mut next_children = out_notes_part.root.children.to_vec();

    for note in positive_notes {
        let Some(old_id) = note.wml_attr("id") else {
            continue;
        };
        let new_id = allocate_positive_note_id(&out_notes_part).to_string();
        note_id_map.insert(old_id.to_owned(), new_id.clone());
        let remapped = remap_cloned_element(note, &note_ctx, &builder, &mut alloc, 0);
        let updated = adapt_existing_elem_wml_attr(&remapped, "id", &new_id, &builder);
        let updated = attach_missing_bindings(updated, &extra_bindings);
        next_children.push(OoxmlNode::Element(updated));
        out_notes_part.root = out_notes_part.root.with_children(next_children.clone());
    }

    ensure_part(out_pkg, out_notes_part)?;
    Ok(note_id_map)
}
