use super::{
    Arc, BTreeMap, BTreeSet, CONTENT_TYPE_COMMENTS_EXTENSIBLE, CONTENT_TYPE_COMMENTS_IDS,
    CONTENT_TYPE_PEOPLE, CommentMention, CommentReaction, CommentTaskState, ElementMeta,
    MAX_ACTIVE_SCAN_NODES, MAX_VALID_HEX_ID, NamespaceBinding, NodeIdAllocator, NodeKind,
    OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId, PrefixTag,
    REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENSIBLE, REL_TYPE_COMMENTS_IDS, REL_TYPE_PEOPLE,
    StoreRejection, W16CEX_NS, W16CID_NS, W16SE_NS, XmlNamespace, attr_by_local,
    collect_existing_para_ids_upper, custom_attr, ensure_ns_bindings_if_absent, ensure_part,
    ensure_rel_to_part, extract_comment_para_id, find_related_part_id, is_story_xml_part,
    make_custom_elem, normalize_iso8601_datetime, push_unique_part, rels_part_for, remove_part,
    resolve_ns_prefix,
};

pub(super) fn collect_active_comments_meta(pkg: &OoxmlPackage) -> Vec<(String, Option<String>)> {
    let Some(comments_id) = find_related_part_id(pkg, REL_TYPE_COMMENTS, "word/comments.xml")
    else {
        return Vec::new();
    };
    let Some(comments_part) = pkg.part(&comments_id) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for child in &comments_part.root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind != NodeKind::Comment {
            continue;
        }
        if let Some(pid) = extract_comment_para_id(ce) {
            let date = ce.wml_attr("date").map(str::to_owned);
            out.push((pid.to_ascii_uppercase(), date));
        }
    }
    out
}

pub(super) fn allocate_unique_hex_id(used: &mut BTreeSet<String>, hint: &mut u32) -> String {
    loop {
        if *hint == 0 || *hint > MAX_VALID_HEX_ID {
            *hint = 1;
        }
        let cand = format!("{:08X}", *hint);
        *hint = hint.saturating_add(1);
        if used.insert(cand.clone()) {
            return cand;
        }
    }
}

pub(super) fn build_empty_sidecar_part(
    part_id: PartId,
    content_type: &str,
    ns: XmlNamespace,
    prefix: &str,
    local: &str,
) -> OoxmlPart {
    let mut alloc = NodeIdAllocator::new();
    let (prefix_tag, custom_prefix) = PrefixTag::from_prefix(Some(prefix));
    let root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag,
        namespace: ns.clone(),
        local_name: Arc::from(local),
        meta: ElementMeta::from_parts(
            custom_prefix,
            Arc::from(vec![NamespaceBinding {
                prefix: prefix.to_owned(),
                namespace: ns,
            }]),
        ),
        attributes: Box::new([]),
        children: Box::new([]),
    });
    OoxmlPart {
        part_id,
        content_type: content_type.to_owned(),
        root,
    }
}

pub(super) fn remove_sidecar_if_present(
    pkg: &mut OoxmlPackage,
    rel_type: &str,
    fallback_path: &str,
    touched: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    let main_id = pkg.main_part_id().clone();
    if let Some(part_id) = find_related_part_id(pkg, rel_type, fallback_path)
        && remove_part(pkg, &part_id)
            .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?
    {
        push_unique_part(touched, part_id);
        if let Ok(rels_id) = rels_part_for(Some(&main_id)) {
            push_unique_part(touched, rels_id);
        }
    }
    Ok(())
}

pub(super) fn sync_comments_ids_part(
    pkg: &mut OoxmlPackage,
    active_comments: &[(String, Option<String>)],
    touched: &mut Vec<PartId>,
) -> Result<Vec<(String, String, Option<String>)>, StoreRejection> {
    if active_comments.is_empty() {
        remove_sidecar_if_present(pkg, REL_TYPE_COMMENTS_IDS, "word/commentsIds.xml", touched)?;
        return Ok(Vec::new());
    }

    let w16cid_ns = XmlNamespace::from_uri(W16CID_NS);
    let existing_part_id = find_related_part_id(pkg, REL_TYPE_COMMENTS_IDS, "word/commentsIds.xml");
    let part = match existing_part_id.as_ref().and_then(|id| pkg.part(id)) {
        Some(p) => p.clone(),
        None => {
            let pid = PartId::new("word/commentsIds.xml")
                .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
            build_empty_sidecar_part(
                pid,
                CONTENT_TYPE_COMMENTS_IDS,
                w16cid_ns.clone(),
                "w16cid",
                "commentsIds",
            )
        }
    };

    let w16cid_prefix = resolve_ns_prefix(&part.root, &w16cid_ns, "w16cid");
    let mut existing_by_para: BTreeMap<String, Arc<OoxmlElement>> = BTreeMap::new();
    let mut used_ids = collect_existing_para_ids_upper(pkg);
    let mut max_small_did = 0u32;

    let mut record_used_durable_id = |did: &str| {
        let did_upper = did.to_ascii_uppercase();
        if let Ok(parsed) = u32::from_str_radix(&did_upper, 16)
            && parsed <= MAX_VALID_HEX_ID
        {
            max_small_did = max_small_did.max(parsed);
        }
        used_ids.insert(did_upper);
    };

    for child in &part.root.children {
        if let Some(ce) = child.as_element()
            && ce.local_name.as_ref() == "commentId"
            && let Some(pid) = attr_by_local(ce, "paraId")
        {
            let pid_upper = pid.to_ascii_uppercase();
            if let Some(did) = attr_by_local(ce, "durableId") {
                record_used_durable_id(did);
            }
            existing_by_para
                .entry(pid_upper)
                .or_insert_with(|| Arc::clone(ce));
        }
    }
    if let Some(cex_id) = find_related_part_id(
        pkg,
        REL_TYPE_COMMENTS_EXTENSIBLE,
        "word/commentsExtensible.xml",
    ) && let Some(cex_part) = pkg.part(&cex_id)
    {
        for child in &cex_part.root.children {
            if let Some(ce) = child.as_element()
                && ce.local_name.as_ref() == "commentExtensible"
                && let Some(did) = attr_by_local(ce, "durableId")
            {
                record_used_durable_id(did);
            }
        }
    }

    let mut next_hint = max_small_did.saturating_add(1);
    let mut alloc = NodeIdAllocator::from_part(&part);
    let mut next_children = Vec::with_capacity(active_comments.len());
    let mut mapped = Vec::with_capacity(active_comments.len());
    let mut needs_write =
        existing_part_id.is_none() || existing_by_para.len() != active_comments.len();

    for (para_id_upper, date_opt) in active_comments {
        if let Some(existing) = existing_by_para.get(para_id_upper)
            && let Some(did) = attr_by_local(existing, "durableId")
        {
            next_children.push(OoxmlNode::Element(Arc::clone(existing)));
            mapped.push((
                para_id_upper.clone(),
                did.to_ascii_uppercase(),
                date_opt.clone(),
            ));
        } else {
            needs_write = true;
            let did = allocate_unique_hex_id(&mut used_ids, &mut next_hint);
            let elem = make_custom_elem(
                alloc.alloc(),
                w16cid_ns.clone(),
                &w16cid_prefix,
                "commentId",
                vec![
                    custom_attr(
                        w16cid_ns.clone(),
                        &w16cid_prefix,
                        "paraId",
                        para_id_upper.as_str(),
                    ),
                    custom_attr(w16cid_ns.clone(), &w16cid_prefix, "durableId", did.as_str()),
                ],
                Vec::new(),
            );
            next_children.push(OoxmlNode::Element(elem));
            mapped.push((para_id_upper.clone(), did, date_opt.clone()));
        }
    }

    let part_id = part.part_id.clone();
    if needs_write {
        let next_root = ensure_ns_bindings_if_absent(
            &part,
            part.root.with_children(next_children),
            &[(w16cid_prefix.as_str(), w16cid_ns)],
        );
        let updated = OoxmlPart {
            part_id: part_id.clone(),
            content_type: CONTENT_TYPE_COMMENTS_IDS.to_owned(),
            root: next_root,
        };
        ensure_part(pkg, updated).map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
        push_unique_part(touched, part_id.clone());
    }
    ensure_rel_to_part(pkg, REL_TYPE_COMMENTS_IDS, &part_id, touched)?;
    Ok(mapped)
}

pub(super) fn normalize_comment_date_utc(raw: &str) -> String {
    let trimmed = raw.trim();
    normalize_iso8601_datetime(trimmed).unwrap_or_else(|| trimmed.to_owned())
}

pub(super) fn sync_comments_extensible_part(
    pkg: &mut OoxmlPackage,
    mapped: &[(String, String, Option<String>)],
    touched: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    if mapped.is_empty() {
        remove_sidecar_if_present(
            pkg,
            REL_TYPE_COMMENTS_EXTENSIBLE,
            "word/commentsExtensible.xml",
            touched,
        )?;
        return Ok(());
    }

    let w16cex_ns = XmlNamespace::from_uri(W16CEX_NS);
    let existing_part_id = find_related_part_id(
        pkg,
        REL_TYPE_COMMENTS_EXTENSIBLE,
        "word/commentsExtensible.xml",
    );
    let part = match existing_part_id.as_ref().and_then(|id| pkg.part(id)) {
        Some(p) => p.clone(),
        None => {
            let pid = PartId::new("word/commentsExtensible.xml")
                .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
            build_empty_sidecar_part(
                pid,
                CONTENT_TYPE_COMMENTS_EXTENSIBLE,
                w16cex_ns.clone(),
                "w16cex",
                "commentsExtensible",
            )
        }
    };

    let w16cex_prefix = resolve_ns_prefix(&part.root, &w16cex_ns, "w16cex");
    let mut existing_by_did: BTreeMap<String, Arc<OoxmlElement>> = BTreeMap::new();
    for child in &part.root.children {
        if let Some(ce) = child.as_element()
            && ce.local_name.as_ref() == "commentExtensible"
            && let Some(did) = attr_by_local(ce, "durableId")
        {
            existing_by_did
                .entry(did.to_ascii_uppercase())
                .or_insert_with(|| Arc::clone(ce));
        }
    }

    let mut alloc = NodeIdAllocator::from_part(&part);
    let mut next_children = Vec::with_capacity(mapped.len());
    let mut needs_write = existing_part_id.is_none() || existing_by_did.len() != mapped.len();

    for (_, did_upper, date_opt) in mapped {
        if let Some(existing) = existing_by_did.get(did_upper) {
            next_children.push(OoxmlNode::Element(Arc::clone(existing)));
        } else {
            needs_write = true;
            let mut attrs = vec![custom_attr(
                w16cex_ns.clone(),
                &w16cex_prefix,
                "durableId",
                did_upper.as_str(),
            )];
            if let Some(date) = date_opt.as_deref().filter(|d| !d.trim().is_empty()) {
                attrs.push(custom_attr(
                    w16cex_ns.clone(),
                    &w16cex_prefix,
                    "dateUtc",
                    normalize_comment_date_utc(date),
                ));
            }
            let elem = make_custom_elem(
                alloc.alloc(),
                w16cex_ns.clone(),
                &w16cex_prefix,
                "commentExtensible",
                attrs,
                Vec::new(),
            );
            next_children.push(OoxmlNode::Element(elem));
        }
    }

    let part_id = part.part_id.clone();
    if needs_write {
        let next_root = ensure_ns_bindings_if_absent(
            &part,
            part.root.with_children(next_children),
            &[(w16cex_prefix.as_str(), w16cex_ns)],
        );
        let updated = OoxmlPart {
            part_id: part_id.clone(),
            content_type: CONTENT_TYPE_COMMENTS_EXTENSIBLE.to_owned(),
            root: next_root,
        };
        ensure_part(pkg, updated).map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
        push_unique_part(touched, part_id.clone());
    }
    ensure_rel_to_part(pkg, REL_TYPE_COMMENTS_EXTENSIBLE, &part_id, touched)?;
    Ok(())
}

pub(super) fn is_revision_author_carrier(elem: &OoxmlElement) -> bool {
    elem.kind.is_content_revision_kind()
        || (elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "ins"
                    | "del"
                    | "moveFrom"
                    | "moveTo"
                    | "rPrChange"
                    | "pPrChange"
                    | "tblPrChange"
                    | "tblPrExChange"
                    | "trPrChange"
                    | "tcPrChange"
                    | "sectPrChange"
                    | "tblGridChange"
                    | "cellIns"
                    | "cellDel"
                    | "cellMerge"
                    | "numberingChange"
                    | "customXmlInsRangeStart"
                    | "customXmlDelRangeStart"
                    | "customXmlMoveFromRangeStart"
                    | "customXmlMoveToRangeStart"
            ))
}

pub(crate) fn collect_active_package_authors(pkg: &OoxmlPackage) -> BTreeSet<String> {
    let mut authors = BTreeSet::new();
    let mut visited = 0usize;

    if let Some(cid) = find_related_part_id(pkg, REL_TYPE_COMMENTS, "word/comments.xml")
        && let Some(cpart) = pkg.part(&cid)
    {
        for child in &cpart.root.children {
            if let Some(ce) = child.as_element()
                && ce.kind == NodeKind::Comment
                && let Some(a) = ce.wml_attr("author").filter(|s| !s.trim().is_empty())
            {
                authors.insert(a.to_owned());
            }
        }
    }
    if let Some(cex_id) = find_related_part_id(
        pkg,
        REL_TYPE_COMMENTS_EXTENSIBLE,
        "word/commentsExtensible.xml",
    ) && let Some(cex_part) = pkg.part(&cex_id)
    {
        let mut stack = vec![cex_part.root.as_ref()];
        while let Some(elem) = stack.pop() {
            if visited >= MAX_ACTIVE_SCAN_NODES {
                break;
            }
            visited += 1;
            let local = elem.local_name.as_ref();
            if local == "reaction"
                && let Some(a) = attr_by_local(elem, "author").filter(|s| !s.trim().is_empty())
            {
                authors.insert(a.to_owned());
            } else if matches!(local, "task" | "commentExtensible")
                && let Some(a) = attr_by_local(elem, "assignee").filter(|s| !s.trim().is_empty())
            {
                authors.insert(a.to_owned());
            }
            for child in &elem.children {
                if let Some(ce) = child.as_element() {
                    stack.push(ce.as_ref());
                }
            }
        }
    }

    for part in pkg.parts().values() {
        if !is_story_xml_part(part) {
            continue;
        }
        let mut stack = vec![part.root.as_ref()];
        while let Some(elem) = stack.pop() {
            if visited >= MAX_ACTIVE_SCAN_NODES {
                break;
            }
            visited += 1;
            if is_revision_author_carrier(elem)
                && let Some(a) = elem.wml_attr("author").filter(|s| !s.trim().is_empty())
            {
                authors.insert(a.to_owned());
            }
            for child in &elem.children {
                if let Some(ce) = child.as_element() {
                    stack.push(ce.as_ref());
                }
            }
        }
    }
    authors
}

pub(crate) fn sync_people_part(
    pkg: &mut OoxmlPackage,
    required_authors: &BTreeSet<String>,
    prune_unlisted: bool,
    touched: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    let existing_part_id = find_related_part_id(pkg, REL_TYPE_PEOPLE, "word/people.xml");
    if existing_part_id.is_none() && required_authors.is_empty() {
        return Ok(());
    }

    let part = match existing_part_id.as_ref().and_then(|id| pkg.part(id)) {
        Some(p) => p.clone(),
        None => {
            let pid = PartId::new("word/people.xml")
                .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
            build_empty_sidecar_part(pid, CONTENT_TYPE_PEOPLE, XmlNamespace::W15, "w15", "people")
        }
    };

    let w15_prefix = resolve_ns_prefix(&part.root, &XmlNamespace::W15, "w15");
    let mut existing_authors = BTreeSet::new();
    let mut next_children = Vec::with_capacity(part.root.children.len() + required_authors.len());
    let mut changed = existing_part_id.is_none();

    for child in &part.root.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if ce.local_name.as_ref() == "person" {
            let author = ce
                .attr(&XmlNamespace::W15, "author")
                .or_else(|| attr_by_local(ce, "author"))
                .unwrap_or("");
            if prune_unlisted && !required_authors.contains(author) {
                changed = true;
                continue;
            }
            if !author.is_empty() && existing_authors.insert(author.to_owned()) {
                next_children.push(child.clone());
            } else {
                changed = true;
            }
        } else {
            next_children.push(child.clone());
        }
    }

    let mut alloc = NodeIdAllocator::from_part(&part);
    for author in required_authors {
        if author.trim().is_empty() || existing_authors.contains(author) {
            continue;
        }
        changed = true;
        existing_authors.insert(author.clone());
        let presence = make_custom_elem(
            alloc.alloc(),
            XmlNamespace::W15,
            &w15_prefix,
            "presenceInfo",
            vec![
                custom_attr(XmlNamespace::W15, &w15_prefix, "providerId", "None"),
                custom_attr(XmlNamespace::W15, &w15_prefix, "userId", author.as_str()),
            ],
            Vec::new(),
        );
        let person = make_custom_elem(
            alloc.alloc(),
            XmlNamespace::W15,
            &w15_prefix,
            "person",
            vec![custom_attr(
                XmlNamespace::W15,
                &w15_prefix,
                "author",
                author.as_str(),
            )],
            vec![OoxmlNode::Element(presence)],
        );
        next_children.push(OoxmlNode::Element(person));
    }

    if existing_authors.is_empty() && prune_unlisted {
        remove_sidecar_if_present(pkg, REL_TYPE_PEOPLE, "word/people.xml", touched)?;
        return Ok(());
    }

    let part_id = part.part_id.clone();
    if changed {
        let next_root = ensure_ns_bindings_if_absent(
            &part,
            part.root.with_children(next_children),
            &[(w15_prefix.as_str(), XmlNamespace::W15)],
        );
        let updated = OoxmlPart {
            part_id: part_id.clone(),
            content_type: CONTENT_TYPE_PEOPLE.to_owned(),
            root: next_root,
        };
        ensure_part(pkg, updated).map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
        push_unique_part(touched, part_id.clone());
    }
    ensure_rel_to_part(pkg, REL_TYPE_PEOPLE, &part_id, touched)?;
    Ok(())
}

pub(crate) fn sync_people_for_revision_author(
    pkg: &mut OoxmlPackage,
    author: &str,
    touched: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    if author.trim().is_empty() {
        return Ok(());
    }
    if let Some(pid) = find_related_part_id(pkg, REL_TYPE_PEOPLE, "word/people.xml")
        && let Some(part) = pkg.part(&pid)
        && part.root.children.iter().any(|c| {
            c.as_element().is_some_and(|ce| {
                ce.local_name.as_ref() == "person"
                    && ce
                        .attr(&XmlNamespace::W15, "author")
                        .or_else(|| attr_by_local(ce, "author"))
                        == Some(author)
            })
        })
    {
        ensure_rel_to_part(pkg, REL_TYPE_PEOPLE, &pid, touched)?;
        return Ok(());
    }
    let mut authors = collect_active_package_authors(pkg);
    authors.insert(author.to_owned());
    sync_people_part(pkg, &authors, false, touched)
}

pub(crate) fn prune_people_if_present(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    if find_related_part_id(pkg, REL_TYPE_PEOPLE, "word/people.xml").is_none() {
        return Ok(());
    }
    let active = collect_active_package_authors(pkg);
    sync_people_part(pkg, &active, true, touched)
}

pub(super) fn sync_comments_metadata_parts(
    pkg: &mut OoxmlPackage,
    touched: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    let active_comments = collect_active_comments_meta(pkg);
    let mapped = sync_comments_ids_part(pkg, &active_comments, touched)?;
    sync_comments_extensible_part(pkg, &mapped, touched)?;
    let active_authors = collect_active_package_authors(pkg);
    sync_people_part(pkg, &active_authors, true, touched)?;
    Ok(())
}

pub(super) fn lookup_durable_id_for_para(
    pkg: &OoxmlPackage,
    para_id_upper: &str,
) -> Option<String> {
    let ids_id = find_related_part_id(pkg, REL_TYPE_COMMENTS_IDS, "word/commentsIds.xml")?;
    let ids_part = pkg.part(&ids_id)?;
    for child in &ids_part.root.children {
        if let Some(ce) = child.as_element()
            && ce.local_name.as_ref() == "commentId"
            && attr_by_local(ce, "paraId").is_some_and(|p| p.eq_ignore_ascii_case(para_id_upper))
        {
            return attr_by_local(ce, "durableId").map(str::to_ascii_uppercase);
        }
    }
    None
}

pub(super) fn update_extensible_entry_for_para<F>(
    pkg: &mut OoxmlPackage,
    para_id_upper: &str,
    touched: &mut Vec<PartId>,
    mut mutate: F,
) -> Result<(), StoreRejection>
where
    F: FnMut(
        &OoxmlElement,
        &mut NodeIdAllocator,
    ) -> (Arc<OoxmlElement>, Vec<(&'static str, XmlNamespace)>),
{
    let Some(did_upper) = lookup_durable_id_for_para(pkg, para_id_upper) else {
        return Ok(());
    };
    let Some(cex_id) = find_related_part_id(
        pkg,
        REL_TYPE_COMMENTS_EXTENSIBLE,
        "word/commentsExtensible.xml",
    ) else {
        return Ok(());
    };
    let Some(cex_part) = pkg.part(&cex_id).cloned() else {
        return Ok(());
    };
    let mut alloc = NodeIdAllocator::from_part(&cex_part);
    let mut extra_ns: Vec<(&'static str, XmlNamespace)> = Vec::new();
    let mut found = false;
    let mut next_children = Vec::with_capacity(cex_part.root.children.len());

    for child in &cex_part.root.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if ce.local_name.as_ref() == "commentExtensible"
            && attr_by_local(ce, "durableId").is_some_and(|d| d.eq_ignore_ascii_case(&did_upper))
        {
            found = true;
            let (updated_ce, bindings) = mutate(ce, &mut alloc);
            extra_ns.extend(bindings);
            next_children.push(OoxmlNode::Element(updated_ce));
        } else {
            next_children.push(child.clone());
        }
    }
    if !found {
        return Ok(());
    }
    let next_root = ensure_ns_bindings_if_absent(
        &cex_part,
        cex_part.root.with_children(next_children),
        &extra_ns,
    );
    let updated = OoxmlPart {
        part_id: cex_id.clone(),
        content_type: cex_part.content_type,
        root: next_root,
    };
    ensure_part(pkg, updated).map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
    push_unique_part(touched, cex_id);
    Ok(())
}

pub(super) fn replace_task_on_extensible(
    elem: &OoxmlElement,
    task: Option<&CommentTaskState>,
    alloc: &mut NodeIdAllocator,
) -> (Arc<OoxmlElement>, Vec<(&'static str, XmlNamespace)>) {
    let w16cex_ns = XmlNamespace::from_uri(W16CEX_NS);
    let next_attrs: Vec<OoxmlAttribute> = elem
        .attributes
        .iter()
        .filter(|a| {
            !matches!(
                a.local_name.as_ref(),
                "task" | "taskDone" | "assignee" | "assigneeUserId" | "providerId" | "taskTitle"
            )
        })
        .cloned()
        .collect();
    let mut next_children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .filter(|c| {
            c.as_element()
                .is_none_or(|e| e.local_name.as_ref() != "task")
        })
        .cloned()
        .collect();

    if let Some(t) = task
        && (t.is_task || t.done || t.assignee.is_some() || t.title.is_some())
    {
        let mut t_attrs = vec![
            custom_attr(
                w16cex_ns.clone(),
                "w16cex",
                "isTask",
                if t.is_task { "1" } else { "0" },
            ),
            custom_attr(
                w16cex_ns.clone(),
                "w16cex",
                "done",
                if t.done { "1" } else { "0" },
            ),
        ];
        if let Some(ref a) = t.assignee {
            t_attrs.push(custom_attr(
                w16cex_ns.clone(),
                "w16cex",
                "assignee",
                a.as_str(),
            ));
        }
        if let Some(ref uid) = t.assignee_user_id {
            t_attrs.push(custom_attr(
                w16cex_ns.clone(),
                "w16cex",
                "assigneeUserId",
                uid.as_str(),
            ));
        }
        if let Some(ref pid) = t.provider_id {
            t_attrs.push(custom_attr(
                w16cex_ns.clone(),
                "w16cex",
                "providerId",
                pid.as_str(),
            ));
        }
        if let Some(ref title) = t.title {
            t_attrs.push(custom_attr(
                w16cex_ns.clone(),
                "w16cex",
                "title",
                title.as_str(),
            ));
        }
        next_children.push(OoxmlNode::Element(make_custom_elem(
            alloc.alloc(),
            w16cex_ns.clone(),
            "w16cex",
            "task",
            t_attrs,
            Vec::new(),
        )));
    }
    let updated = elem
        .with_attributes(next_attrs)
        .with_children(next_children);
    (updated, vec![("w16cex", w16cex_ns)])
}

pub(super) fn replace_mentions_on_extensible(
    elem: &OoxmlElement,
    mentions: &[CommentMention],
    alloc: &mut NodeIdAllocator,
) -> (Arc<OoxmlElement>, Vec<(&'static str, XmlNamespace)>) {
    let w16se_ns = XmlNamespace::from_uri(W16SE_NS);
    let mut next_children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .filter(|c| {
            c.as_element()
                .is_none_or(|e| e.local_name.as_ref() != "mention")
        })
        .cloned()
        .collect();
    let mut needs_w16se = false;

    for m in mentions {
        needs_w16se = true;
        let mut attrs = vec![
            custom_attr(w16se_ns.clone(), "w16se", "display", m.display.as_str()),
            custom_attr(
                w16se_ns.clone(),
                "w16se",
                "paraIndex",
                m.paragraph_index.to_string(),
            ),
            custom_attr(
                w16se_ns.clone(),
                "w16se",
                "utf16Start",
                m.utf16_start.to_string(),
            ),
            custom_attr(
                w16se_ns.clone(),
                "w16se",
                "utf16End",
                m.utf16_end.to_string(),
            ),
        ];
        if let Some(ref h) = m.handle {
            attrs.push(custom_attr(w16se_ns.clone(), "w16se", "handle", h.as_str()));
        }
        if let Some(ref uid) = m.user_id {
            attrs.push(custom_attr(
                w16se_ns.clone(),
                "w16se",
                "userId",
                uid.as_str(),
            ));
        }
        next_children.push(OoxmlNode::Element(make_custom_elem(
            alloc.alloc(),
            w16se_ns.clone(),
            "w16se",
            "mention",
            attrs,
            Vec::new(),
        )));
    }
    let bindings = if needs_w16se {
        vec![("w16se", w16se_ns)]
    } else {
        Vec::new()
    };
    (elem.with_children(next_children), bindings)
}

pub(super) fn upsert_reaction_on_extensible(
    elem: &OoxmlElement,
    reaction: &CommentReaction,
    alloc: &mut NodeIdAllocator,
) -> (Arc<OoxmlElement>, Vec<(&'static str, XmlNamespace)>) {
    let w16cex_ns = XmlNamespace::from_uri(W16CEX_NS);
    let mut next_children: Vec<OoxmlNode> = Vec::with_capacity(elem.children.len() + 1);

    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && ce.local_name.as_ref() == "reaction"
            && attr_by_local(ce, "type")
                .or_else(|| attr_by_local(ce, "reactionType"))
                .or_else(|| attr_by_local(ce, "emoji"))
                == Some(reaction.reaction_type.as_str())
            && attr_by_local(ce, "author") == Some(reaction.author.as_str())
        {
            continue;
        }
        next_children.push(child.clone());
    }

    let mut attrs = vec![
        custom_attr(
            w16cex_ns.clone(),
            "w16cex",
            "type",
            reaction.reaction_type.as_str(),
        ),
        custom_attr(
            w16cex_ns.clone(),
            "w16cex",
            "author",
            reaction.author.as_str(),
        ),
    ];
    if let Some(ref uid) = reaction.user_id {
        attrs.push(custom_attr(
            w16cex_ns.clone(),
            "w16cex",
            "userId",
            uid.as_str(),
        ));
    }
    if let Some(ref pid) = reaction.provider_id {
        attrs.push(custom_attr(
            w16cex_ns.clone(),
            "w16cex",
            "providerId",
            pid.as_str(),
        ));
    }
    if let Some(dt) = reaction
        .date_utc
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        attrs.push(custom_attr(
            w16cex_ns.clone(),
            "w16cex",
            "dateUtc",
            normalize_comment_date_utc(dt),
        ));
    }
    next_children.push(OoxmlNode::Element(make_custom_elem(
        alloc.alloc(),
        w16cex_ns.clone(),
        "w16cex",
        "reaction",
        attrs,
        Vec::new(),
    )));
    (
        elem.with_children(next_children),
        vec![("w16cex", w16cex_ns)],
    )
}

pub(super) fn reaction_matches(elem: &OoxmlElement, reaction_type: &str, author: &str) -> bool {
    elem.local_name.as_ref() == "reaction"
        && attr_by_local(elem, "type")
            .or_else(|| attr_by_local(elem, "reactionType"))
            .or_else(|| attr_by_local(elem, "emoji"))
            == Some(reaction_type)
        && attr_by_local(elem, "author") == Some(author)
}

pub(super) fn remove_reaction_from_extensible(
    elem: &OoxmlElement,
    reaction_type: &str,
    author: &str,
) -> (Arc<OoxmlElement>, Vec<(&'static str, XmlNamespace)>) {
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if reaction_matches(ce, reaction_type, author) {
            continue;
        }
        if ce.local_name.as_ref() == "reactions" {
            let kept: Vec<OoxmlNode> = ce
                .children
                .iter()
                .filter(|inner| {
                    inner
                        .as_element()
                        .is_none_or(|re| !reaction_matches(re, reaction_type, author))
                })
                .cloned()
                .collect();
            if !kept.is_empty() {
                next_children.push(OoxmlNode::Element(ce.with_children(kept)));
            }
            continue;
        }
        next_children.push(child.clone());
    }
    (elem.with_children(next_children), Vec::new())
}

pub(super) fn apply_extensible_mentions_and_task(
    pkg: &mut OoxmlPackage,
    para_id_upper: &str,
    mentions: &[CommentMention],
    task: Option<&CommentTaskState>,
    touched: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    if mentions.is_empty() && task.is_none() {
        return Ok(());
    }
    update_extensible_entry_for_para(pkg, para_id_upper, touched, |elem, alloc| {
        let (with_mentions, mut bindings) = replace_mentions_on_extensible(elem, mentions, alloc);
        if let Some(t) = task {
            let (with_task, task_bindings) =
                replace_task_on_extensible(&with_mentions, Some(t), alloc);
            bindings.extend(task_bindings);
            (with_task, bindings)
        } else {
            (with_mentions, bindings)
        }
    })?;
    let active_authors = collect_active_package_authors(pkg);
    sync_people_part(pkg, &active_authors, false, touched)
}

pub(super) fn apply_extensible_mentions_only(
    pkg: &mut OoxmlPackage,
    para_id_upper: &str,
    mentions: &[CommentMention],
    touched: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    update_extensible_entry_for_para(pkg, para_id_upper, touched, |elem, alloc| {
        replace_mentions_on_extensible(elem, mentions, alloc)
    })
}
