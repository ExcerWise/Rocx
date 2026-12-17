use super::{
    AppliedOpSummary, Arc, HashSet, HyperlinkInsertArgs, ImpactClass, MAX_INLINE_DEPTH, NodeId,
    NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart,
    PartId, PartIndex, REL_TYPE_HYPERLINK, RelsAttrBuilder, SanitizedLinkTarget, StoreRejection,
    TargetMode, WmlBuilder, XmlNamespace, add_relationship, ancestor_sdt_lock,
    commit_part_to_package, elem_utf16_len, find_element_indexed, has_revision_ancestor, is_ppr,
    is_skipped_inline, is_transparent_inline_wrapper, parse_i32_bytes, rels_part_for,
    remove_relationship, replace_element_in_part, require_paragraph_editable,
    sanitize_hyperlink_url, sdt_content_index, split_paragraph_runs_at,
    subtree_has_revision_markup, update_field_depth_for_run, validate_non_empty_xml,
};

pub(super) fn check_hyperlink_non_overlapping(
    children: &[OoxmlNode],
    q_start: usize,
    q_end: usize,
    cursor: &mut usize,
    depth: usize,
) -> Result<(), StoreRejection> {
    if depth > MAX_INLINE_DEPTH {
        return Ok(());
    }
    for child in children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_skipped_inline(ce) || is_ppr(ce) {
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = *cursor;
        let c_end = c_start + len;
        if ce.kind == NodeKind::Hyperlink || ce.is_wml("hyperlink") {
            if q_start < c_end && q_end > c_start {
                return Err(StoreRejection::InvalidOperation(
                    "cannot nest or overlap an existing hyperlink".to_owned(),
                ));
            }
            *cursor = c_end;
            continue;
        }
        if ce.kind == NodeKind::FldSimple {
            if q_start < c_end && q_end > c_start && !(q_start <= c_start && q_end >= c_end) {
                return Err(StoreRejection::InvalidOperation(
                    "cannot insert hyperlink partially inside a simple field".to_owned(),
                ));
            }
            let mut inner_cursor = c_start;
            check_hyperlink_non_overlapping(
                &ce.children,
                q_start,
                q_end,
                &mut inner_cursor,
                depth + 1,
            )?;
            *cursor = c_end;
            continue;
        }
        if ce.kind == NodeKind::ContentControl || ce.is_wml("sdt") {
            let partially_crossed = q_start < c_end
                && q_end > c_start
                && !((q_start >= c_start && q_end <= c_end)
                    || (q_start <= c_start && q_end >= c_end));
            if partially_crossed {
                return Err(StoreRejection::InvalidOperation(
                    "hyperlink range cannot straddle content control boundary".to_owned(),
                ));
            }
            if let Some(idx) = sdt_content_index(ce)
                && let Some(content) = ce.children[idx].as_element()
            {
                let mut inner_cursor = c_start;
                check_hyperlink_non_overlapping(
                    &content.children,
                    q_start,
                    q_end,
                    &mut inner_cursor,
                    depth + 1,
                )?;
            }
            *cursor = c_end;
            continue;
        }
        if is_transparent_inline_wrapper(ce) {
            let partially_crossed = q_start < c_end
                && q_end > c_start
                && !((q_start >= c_start && q_end <= c_end)
                    || (q_start <= c_start && q_end >= c_end));
            if partially_crossed {
                return Err(StoreRejection::InvalidOperation(
                    "hyperlink range cannot straddle inline wrapper boundary".to_owned(),
                ));
            }
            let mut inner_cursor = c_start;
            check_hyperlink_non_overlapping(
                &ce.children,
                q_start,
                q_end,
                &mut inner_cursor,
                depth + 1,
            )?;
            *cursor = c_end;
            continue;
        }
        *cursor = c_end;
    }
    Ok(())
}

pub(crate) fn check_field_balance_for_range(
    children: &[OoxmlNode],
    q_start: usize,
    q_end: usize,
) -> Result<(), StoreRejection> {
    let mut cursor = 0usize;
    let mut field_depth = 0usize;
    let mut depth_at_start = None;

    for child in children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_ppr(ce) {
            continue;
        }
        if depth_at_start.is_none() && cursor >= q_start {
            depth_at_start = Some(field_depth);
        }
        let len = elem_utf16_len(ce);
        let c_end = cursor + len;
        if ce.kind == NodeKind::Run || ce.is_wml("r") {
            let prev_depth = field_depth;
            update_field_depth_for_run(ce, &mut field_depth);
            if field_depth != prev_depth && cursor >= q_start && c_end <= q_end {
                return Err(StoreRejection::InvalidOperation(
                    "hyperlink range cannot partially enclose complex field delimiters".to_owned(),
                ));
            }
        }
        cursor = c_end;
        if cursor >= q_end {
            if let Some(d_start) = depth_at_start
                && d_start != field_depth
            {
                return Err(StoreRejection::InvalidOperation(
                    "hyperlink range crosses an unbalanced complex field".to_owned(),
                ));
            }
            break;
        }
    }
    Ok(())
}

pub(super) fn wrap_children_with_hyperlink(
    children: &[OoxmlNode],
    q_start: usize,
    q_end: usize,
    hyperlink_template: &Arc<OoxmlElement>,
    depth: usize,
) -> Result<(Vec<OoxmlNode>, bool), StoreRejection> {
    if depth > MAX_INLINE_DEPTH {
        return Ok((children.to_vec(), false));
    }
    let mut cursor = 0usize;
    let mut before = Vec::new();
    let mut wrapped = Vec::new();
    let mut after = Vec::new();
    let mut inside_range = false;

    for child in children {
        let Some(ce) = child.as_element() else {
            if inside_range {
                wrapped.push(child.clone());
            } else {
                before.push(child.clone());
            }
            continue;
        };
        if is_ppr(ce) {
            before.push(child.clone());
            continue;
        }

        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = c_start + len;

        // Descend if range lies strictly inside an unlocked SDT or transparent wrapper.
        if len > 0 && q_start >= c_start && q_end <= c_end {
            if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
                && !(q_start == c_start && q_end == c_end)
                && let Some(idx) = sdt_content_index(ce)
                && let Some(content) = ce.children[idx].as_element()
            {
                let (nested, did_wrap) = wrap_children_with_hyperlink(
                    &content.children,
                    q_start - c_start,
                    q_end - c_start,
                    hyperlink_template,
                    depth + 1,
                )?;
                if did_wrap {
                    let mut out = before;
                    let mut next_sdt = ce.children.to_vec();
                    next_sdt[idx] = OoxmlNode::Element(content.with_children(nested));
                    out.push(OoxmlNode::Element(ce.with_children(next_sdt)));
                    let remaining_idx = children
                        .iter()
                        .position(|n| n.as_element().is_some_and(|e| e.id == ce.id))
                        .map_or(children.len(), |i| i + 1);
                    out.extend(children[remaining_idx..].iter().cloned());
                    return Ok((out, true));
                }
            } else if is_transparent_inline_wrapper(ce) && !(q_start == c_start && q_end == c_end) {
                let (nested, did_wrap) = wrap_children_with_hyperlink(
                    &ce.children,
                    q_start - c_start,
                    q_end - c_start,
                    hyperlink_template,
                    depth + 1,
                )?;
                if did_wrap {
                    let mut out = before;
                    out.push(OoxmlNode::Element(ce.with_children(nested)));
                    let remaining_idx = children
                        .iter()
                        .position(|n| n.as_element().is_some_and(|e| e.id == ce.id))
                        .map_or(children.len(), |i| i + 1);
                    out.extend(children[remaining_idx..].iter().cloned());
                    return Ok((out, true));
                }
            }
        }

        if len == 0 {
            if inside_range && c_start < q_end {
                wrapped.push(child.clone());
            } else if c_end <= q_start && !inside_range {
                before.push(child.clone());
            } else {
                after.push(child.clone());
            }
            continue;
        }

        cursor = c_end;
        if c_end <= q_start {
            before.push(child.clone());
        } else if c_start >= q_end {
            inside_range = false;
            after.push(child.clone());
        } else {
            inside_range = true;
            wrapped.push(child.clone());
            if cursor >= q_end {
                inside_range = false;
            }
        }
    }

    if wrapped.is_empty() {
        return Ok((children.to_vec(), false));
    }

    let hyperlink = hyperlink_template.with_children(wrapped);
    let mut out = before;
    out.push(OoxmlNode::Element(hyperlink));
    out.extend(after);
    Ok((out, true))
}

pub(super) fn sanitize_and_validate_link_target(
    url: Option<&str>,
    anchor: Option<&str>,
    tooltip: Option<&str>,
) -> Result<SanitizedLinkTarget, StoreRejection> {
    if url.is_none() && anchor.is_none() {
        return Err(StoreRejection::InvalidArgs(
            "hyperlink requires at least one of `url` or `anchor`".to_owned(),
        ));
    }
    let clean_url = match url {
        Some(raw) => Some(sanitize_hyperlink_url(raw).ok_or_else(|| {
            StoreRejection::InvalidArgs(format!("disallowed or invalid hyperlink URL `{raw}`"))
        })?),
        None => None,
    };
    let clean_anchor = match anchor {
        Some(a) => {
            validate_non_empty_xml("hyperlink anchor", a)?;
            Some(a.to_owned())
        }
        None => None,
    };
    let clean_tooltip = match tooltip {
        Some(t) => {
            validate_non_empty_xml("hyperlink tooltip", t)?;
            Some(t.to_owned())
        }
        None => None,
    };
    Ok((clean_url, clean_anchor, clean_tooltip))
}

pub(super) fn apply_insert_hyperlink(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: HyperlinkInsertArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if args.start >= args.end {
        return Err(StoreRejection::InvalidArgs(
            "InsertHyperlink requires start < end".to_owned(),
        ));
    }
    let (clean_url, clean_anchor, clean_tooltip) =
        sanitize_and_validate_link_target(args.url, args.anchor, args.tooltip)?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para =
        require_paragraph_editable(&part, index, args.paragraph_id, args.start, args.end, true)?;

    let mut check_cursor = 0usize;
    check_hyperlink_non_overlapping(&para.children, args.start, args.end, &mut check_cursor, 0)?;
    check_field_balance_for_range(&para.children, args.start, args.end)?;

    let wml_builder = WmlBuilder::for_part(&part);
    let rels_builder = RelsAttrBuilder::for_part(&part);

    let split_start = split_paragraph_runs_at(para, args.start, &wml_builder, alloc)?;
    let split_both = split_paragraph_runs_at(&split_start, args.end, &wml_builder, alloc)?;

    let mut touched_parts = vec![target_part.clone()];
    let mut impact = ImpactClass::ParagraphLocal;
    let mut attrs = Vec::new();

    if let Some(ref u) = clean_url {
        let rid = add_relationship(
            pkg,
            Some(target_part),
            REL_TYPE_HYPERLINK,
            u,
            TargetMode::External,
        )
        .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
        attrs.push(rels_builder.attr("id", &rid));
        let rels_part = rels_part_for(Some(target_part))
            .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
        touched_parts.push(rels_part);
        impact = ImpactClass::Global;
    }
    if let Some(ref a) = clean_anchor {
        attrs.push(wml_builder.attr("anchor", a.as_str()));
    }
    if let Some(ref t) = clean_tooltip {
        attrs.push(wml_builder.attr("tooltip", t.as_str()));
    }

    let link_id = alloc.alloc();
    let link_template = rels_builder.with_rels_binding_if_needed(wml_builder.elem(
        link_id,
        NodeKind::Hyperlink,
        "hyperlink",
        attrs,
        Vec::new(),
    ));

    let (next_children, did_wrap) = wrap_children_with_hyperlink(
        &split_both.children,
        args.start,
        args.end,
        &link_template,
        0,
    )?;
    if !did_wrap {
        return Err(StoreRejection::InvalidOperation(
            "could not wrap target UTF-16 range in a hyperlink".to_owned(),
        ));
    }

    let updated_para = split_both.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, args.paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact,
        dirty_nodes: vec![args.paragraph_id],
        created_nodes: vec![link_id],
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(crate) fn part_references_rel_id(elem: &OoxmlElement, rel_id: &str) -> bool {
    if elem
        .attributes
        .iter()
        .any(|a| a.namespace == XmlNamespace::Rels && a.value.as_ref() == rel_id)
    {
        return true;
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| part_references_rel_id(ce, rel_id))
}

pub(crate) fn maybe_gc_hyperlink_rel(
    pkg: &mut OoxmlPackage,
    updated_part: &OoxmlPart,
    target_part: &PartId,
    old_rid: &str,
    touched_parts: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    if part_references_rel_id(&updated_part.root, old_rid) {
        return Ok(());
    }
    let is_hyperlink_rel = pkg
        .relationships()
        .find_by_id(Some(target_part), old_rid)
        .is_some_and(|r| r.rel_type == REL_TYPE_HYPERLINK);
    if !is_hyperlink_rel {
        return Ok(());
    }
    if remove_relationship(pkg, Some(target_part), old_rid)
        .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?
        .is_some()
    {
        let rels_part = rels_part_for(Some(target_part))
            .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
        if !touched_parts.contains(&rels_part) {
            touched_parts.push(rels_part);
        }
    }
    Ok(())
}

pub(super) fn apply_set_hyperlink_target(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    hyperlink_id: NodeId,
    url: Option<&str>,
    anchor: Option<&str>,
    tooltip: Option<&Option<String>>,
) -> Result<AppliedOpSummary, StoreRejection> {
    let tooltip_ref = tooltip.and_then(|o| o.as_deref());
    let (clean_url, clean_anchor, clean_tooltip) =
        sanitize_and_validate_link_target(url, anchor, tooltip_ref)?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let link = find_element_indexed(&part, index, hyperlink_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if link.kind != NodeKind::Hyperlink {
        return Err(StoreRejection::InvalidOperation(
            "SetHyperlinkTarget target must be a hyperlink".to_owned(),
        ));
    }
    if has_revision_ancestor(&part, index, hyperlink_id) || subtree_has_revision_markup(&link) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(&part, index, hyperlink_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    let wml_builder = WmlBuilder::for_part(&part);
    let rels_builder = RelsAttrBuilder::for_part(&part);
    let old_rid = link.attr(&XmlNamespace::Rels, "id").map(str::to_owned);

    let mut touched_parts = vec![target_part.clone()];
    let mut impact = ImpactClass::ParagraphLocal;
    let mut next_rid: Option<String> = None;
    let mut old_rid_to_gc: Option<String> = None;

    match clean_url {
        Some(ref target_url) => {
            let can_reuse = old_rid.as_deref().is_some_and(|rid| {
                pkg.relationships()
                    .find_by_id(Some(target_part), rid)
                    .is_some_and(|r| {
                        r.rel_type == REL_TYPE_HYPERLINK
                            && r.target_mode == TargetMode::External
                            && r.raw_target == *target_url
                    })
            });
            if can_reuse {
                next_rid = old_rid.clone();
            } else {
                let rid = add_relationship(
                    pkg,
                    Some(target_part),
                    REL_TYPE_HYPERLINK,
                    target_url,
                    TargetMode::External,
                )
                .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
                next_rid = Some(rid);
                old_rid_to_gc = old_rid;
                let rels_part = rels_part_for(Some(target_part))
                    .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
                touched_parts.push(rels_part);
                impact = ImpactClass::Global;
            }
        }
        None => {
            old_rid_to_gc = old_rid;
        }
    }

    // Preserve tgtFrame, docLocation, history, and any unknown attributes.
    let mut next_attrs: Vec<OoxmlAttribute> = link
        .attributes
        .iter()
        .filter(|a| {
            let is_rid = a.namespace == XmlNamespace::Rels && a.local_name.as_ref() == "id";
            let is_anchor = a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == "anchor";
            let is_tooltip = a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == "tooltip";
            !is_rid && !is_anchor && !(tooltip.is_some() && is_tooltip)
        })
        .cloned()
        .collect();

    if let Some(ref rid) = next_rid {
        next_attrs.push(rels_builder.attr("id", rid));
    }
    if let Some(ref a) = clean_anchor {
        next_attrs.push(wml_builder.attr("anchor", a.as_str()));
    }
    if tooltip.is_some()
        && let Some(ref t) = clean_tooltip
    {
        next_attrs.push(wml_builder.attr("tooltip", t.as_str()));
    }

    let mut updated_link = wml_builder.with_updated_attrs(&link, next_attrs, None);
    if next_rid.is_some() {
        updated_link = rels_builder.with_rels_binding_if_needed(updated_link);
    }

    let updated_part = replace_element_in_part(&part, index, hyperlink_id, updated_link)?;
    if let Some(ref old) = old_rid_to_gc {
        maybe_gc_hyperlink_rel(pkg, &updated_part, target_part, old, &mut touched_parts)?;
        if touched_parts.len() > 1 {
            impact = ImpactClass::Global;
        }
    }
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact,
        dirty_nodes: vec![hyperlink_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn apply_remove_hyperlink(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    hyperlink_id: NodeId,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let loc = index
        .location(hyperlink_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let parent_id = loc.parent.ok_or(StoreRejection::InvalidOperation(
        "hyperlink cannot be part root".to_owned(),
    ))?;
    let link = find_element_indexed(&part, index, hyperlink_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if link.kind != NodeKind::Hyperlink {
        return Err(StoreRejection::InvalidOperation(
            "RemoveHyperlink target must be a hyperlink".to_owned(),
        ));
    }
    if has_revision_ancestor(&part, index, hyperlink_id) || subtree_has_revision_markup(&link) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(&part, index, hyperlink_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    let old_rid = link.attr(&XmlNamespace::Rels, "id").map(str::to_owned);
    let parent =
        find_element_indexed(&part, index, parent_id).ok_or(StoreRejection::NodeNotFound)?;
    let mut next_children = Vec::with_capacity(parent.children.len() + link.children.len());
    for (idx, child) in parent.children.iter().enumerate() {
        if idx == loc.child_index {
            next_children.extend(link.children.iter().cloned());
        } else {
            next_children.push(child.clone());
        }
    }

    let updated_parent = parent.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;

    let mut touched_parts = vec![target_part.clone()];
    let mut impact = ImpactClass::ParagraphLocal;
    if let Some(ref rid) = old_rid {
        maybe_gc_hyperlink_rel(pkg, &updated_part, target_part, rid, &mut touched_parts)?;
        if touched_parts.len() > 1 {
            impact = ImpactClass::Global;
        }
    }
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact,
        dirty_nodes: vec![parent_id],
        created_nodes: Vec::new(),
        deleted_nodes: vec![hyperlink_id],
        touched_parts,
    })
}

pub(crate) fn allocate_bookmark_id(part: &OoxmlPart) -> i32 {
    let mut used = HashSet::new();
    let mut max_id = 0i32;

    fn scan(elem: &OoxmlElement, used: &mut HashSet<i32>, max_id: &mut i32) {
        if matches!(elem.kind, NodeKind::BookmarkStart | NodeKind::BookmarkEnd)
            && let Some(raw) = elem
                .wml_attr("id")
                .or_else(|| elem.attr(&XmlNamespace::None, "id"))
            && let Some(id) = parse_i32_bytes(raw.as_bytes())
        {
            used.insert(id);
            if id > *max_id {
                *max_id = id;
            }
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                scan(ce, used, max_id);
            }
        }
    }

    scan(&part.root, &mut used, &mut max_id);
    let mut candidate = max_id.saturating_add(1).max(1);
    while used.contains(&candidate) {
        candidate = candidate.checked_add(1).unwrap_or(0);
    }
    candidate
}

pub(super) fn insert_markers_at_offset(
    children: &[OoxmlNode],
    offset: usize,
    markers: &[Arc<OoxmlElement>],
    insert_before_at_boundary: bool,
    depth: usize,
) -> (Vec<OoxmlNode>, bool) {
    if depth > MAX_INLINE_DEPTH {
        return (children.to_vec(), false);
    }
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(children.len() + markers.len());
    let mut inserted = false;

    for child in children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        if inserted {
            out.push(child.clone());
            continue;
        }
        if is_ppr(ce) {
            out.push(child.clone());
            continue;
        }
        if is_skipped_inline(ce) {
            if insert_before_at_boundary && cursor == offset && ce.kind == NodeKind::BookmarkEnd {
                out.extend(markers.iter().cloned().map(OoxmlNode::Element));
                inserted = true;
            }
            out.push(child.clone());
            continue;
        }

        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;

        if (insert_before_at_boundary || offset == 0) && offset == c_start {
            out.extend(markers.iter().cloned().map(OoxmlNode::Element));
            out.push(child.clone());
            inserted = true;
            cursor = c_end;
            continue;
        }

        if offset > c_start && offset < c_end {
            if ce.kind == NodeKind::Hyperlink
                || ce.kind == NodeKind::FldSimple
                || is_transparent_inline_wrapper(ce)
            {
                let (nested, did) = insert_markers_at_offset(
                    &ce.children,
                    offset - c_start,
                    markers,
                    insert_before_at_boundary,
                    depth + 1,
                );
                out.push(OoxmlNode::Element(ce.with_children(nested)));
                inserted = did;
                cursor = c_end;
                continue;
            } else if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
                && let Some(idx) = sdt_content_index(ce)
                && let Some(content) = ce.children[idx].as_element()
            {
                let (nested, did) = insert_markers_at_offset(
                    &content.children,
                    offset - c_start,
                    markers,
                    insert_before_at_boundary,
                    depth + 1,
                );
                let mut next_sdt = ce.children.to_vec();
                next_sdt[idx] = OoxmlNode::Element(content.with_children(nested));
                out.push(OoxmlNode::Element(ce.with_children(next_sdt)));
                inserted = did;
                cursor = c_end;
                continue;
            }
        }

        out.push(child.clone());
        cursor = c_end;
        if !insert_before_at_boundary && cursor == offset && len > 0 {
            out.extend(markers.iter().cloned().map(OoxmlNode::Element));
            inserted = true;
        }
    }

    if !inserted && depth == 0 {
        out.extend(markers.iter().cloned().map(OoxmlNode::Element));
        inserted = true;
    }
    (out, inserted)
}
