use super::{
    AppliedOpSummary, Arc, BTreeMap, ContentControlKind, ImpactClass, MAX_SDT_WALK_DEPTH, NodeId,
    NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId, PartIndex,
    ResolvedDataBinding, SdtPrBuildArgs, StoreRejection, WmlBuilder, XPathTarget, XmlNamespace,
    ancestor_sdt_lock, apply_xml_value_to_sdt_element, build_sdt_pr, clone_subtree_fresh_ids,
    clone_xpath_item_in_part, collect_bound_sdt_ids, collect_subtree_ids, commit_part_to_package,
    ensure_ns_bindings_if_absent, ensure_part, evaluate_xpath_read, evaluate_xpath_write,
    extract_sdt_display_text, find_element_indexed, find_sdt_pr, has_revision_ancestor,
    is_story_part_for_forms, map_store_err, parse_data_binding, parse_prefix_mappings,
    parse_sdt_form_props, parse_xpath, push_unique_part, remove_xpath_item_in_part,
    reorder_xpath_items_in_part, replace_element_in_part, resolve_binding_spec,
    resolve_custom_xml_parts, resolve_sdt_binding_target, sdt_content_index, sdt_has_w15_kind,
    sdt_own_lock_state, subtree_has_revision_markup,
};

pub(super) fn write_back_and_refresh_siblings(
    pkg: &mut OoxmlPackage,
    primary_index: &mut PartIndex,
    primary_part_id: &PartId,
    origin_sdt_id: NodeId,
    binding: &ResolvedDataBinding,
    xml_val: &str,
    touched_parts: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    let cx_part = pkg
        .part(&binding.custom_xml_part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let updated_cx = evaluate_xpath_write(
        &cx_part,
        &binding.expr,
        &binding.prefixes,
        xml_val,
        binding.context_path.as_deref(),
    )
    .map_err(StoreRejection::from)?
    .ok_or(StoreRejection::ContentControlLocked)?;
    ensure_part(pkg, updated_cx).map_err(map_store_err)?;
    push_unique_part(touched_parts, binding.custom_xml_part_id.clone());

    let main_id = pkg.main_part_id().clone();
    let story_ids: Vec<PartId> = pkg
        .parts()
        .keys()
        .filter(|pid| is_story_part_for_forms(pid, &main_id))
        .cloned()
        .collect();
    for story_id in story_ids {
        let Some(mut cur_part) = pkg.part(&story_id).cloned() else {
            continue;
        };
        let mut cur_index = PartIndex::build(&cur_part);
        let mut bound_ids = Vec::new();
        collect_bound_sdt_ids(&cur_part.root, 0, &mut bound_ids);
        let mut alloc = NodeIdAllocator::from_part(&cur_part);
        let mut modified = false;
        for sid in bound_ids {
            if story_id == *primary_part_id && sid == origin_sdt_id {
                continue;
            }
            let Some(other_bind) = resolve_sdt_binding_target(pkg, &cur_part, &cur_index, sid)
            else {
                continue;
            };
            if other_bind.custom_xml_part_id != binding.custom_xml_part_id
                || other_bind.target != binding.target
            {
                continue;
            }
            let Some(sdt_elem) = find_element_indexed(&cur_part, &cur_index, sid).cloned() else {
                continue;
            };
            if sdt_own_lock_state(&sdt_elem).content_locked {
                continue;
            }
            if let Some(next_sdt) = apply_xml_value_to_sdt_element(
                &cur_part, &cur_index, &sdt_elem, xml_val, &mut alloc,
            )? {
                cur_part = replace_element_in_part(&cur_part, &cur_index, sid, next_sdt)?;
                cur_index = PartIndex::build(&cur_part);
                modified = true;
            }
        }
        if modified {
            ensure_part(pkg, cur_part.clone()).map_err(map_store_err)?;
            push_unique_part(touched_parts, story_id.clone());
            if story_id == *primary_part_id {
                *primary_index = cur_index;
            }
        }
    }
    Ok(())
}

/// Synchronizes `customXml/item*.xml` and sibling SDTs after direct paragraph text mutations inside a data-bound SDT.
pub(crate) fn sync_bound_sdts_for_paragraph(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    part_id: &PartId,
    paragraph_id: NodeId,
    touched_parts: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    let part = pkg
        .part(part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut sdt_ids = Vec::new();
    let mut cur = index.parent_of(paragraph_id);
    for _ in 0..MAX_SDT_WALK_DEPTH {
        let Some(pid) = cur else {
            break;
        };
        if let Some(el) = find_element_indexed(&part, index, pid)
            && el.kind == NodeKind::ContentControl
            && !sdt_has_w15_kind(el, "repeatingSection")
            && parse_data_binding(el).is_some()
        {
            sdt_ids.push(pid);
            break;
        }
        cur = index.parent_of(pid);
    }
    if let Some(para) = find_element_indexed(&part, index, paragraph_id) {
        collect_bound_sdt_ids(para, 0, &mut sdt_ids);
    }
    for sdt_id in sdt_ids {
        let Some(cur_part) = pkg.part(part_id).cloned() else {
            continue;
        };
        let Some(binding) = resolve_sdt_binding_target(pkg, &cur_part, index, sdt_id) else {
            continue;
        };
        let Some(sdt_elem) = find_element_indexed(&cur_part, index, sdt_id) else {
            continue;
        };
        let props = parse_sdt_form_props(sdt_elem);
        let text_val = if props.showing_placeholder {
            String::new()
        } else {
            extract_sdt_display_text(sdt_elem)
        };
        write_back_and_refresh_siblings(
            pkg,
            index,
            part_id,
            sdt_id,
            &binding,
            &text_val,
            touched_parts,
        )?;
    }
    Ok(())
}

/// Pushes current XML node values from `customXml/item*.xml` into all matching data-bound `<w:sdt>` controls.
pub fn sync_sdts_from_custom_xml(pkg: &mut OoxmlPackage) -> Result<Vec<PartId>, StoreRejection> {
    let mut touched = Vec::new();
    let main_id = pkg.main_part_id().clone();
    let story_ids: Vec<PartId> = pkg
        .parts()
        .keys()
        .filter(|pid| is_story_part_for_forms(pid, &main_id))
        .cloned()
        .collect();
    for story_id in story_ids {
        let Some(mut cur_part) = pkg.part(&story_id).cloned() else {
            continue;
        };
        let mut cur_index = PartIndex::build(&cur_part);
        let mut bound_ids = Vec::new();
        collect_bound_sdt_ids(&cur_part.root, 0, &mut bound_ids);
        let mut alloc = NodeIdAllocator::from_part(&cur_part);
        let mut modified = false;
        for sid in bound_ids {
            let Some(binding) = resolve_sdt_binding_target(pkg, &cur_part, &cur_index, sid) else {
                continue;
            };
            let Some(cx_part) = pkg.part(&binding.custom_xml_part_id) else {
                continue;
            };
            let Ok(Some(xml_val)) = evaluate_xpath_read(
                cx_part,
                &binding.expr,
                &binding.prefixes,
                binding.context_path.as_deref(),
            ) else {
                continue;
            };
            let Some(sdt_elem) = find_element_indexed(&cur_part, &cur_index, sid).cloned() else {
                continue;
            };
            if sdt_own_lock_state(&sdt_elem).content_locked {
                continue;
            }
            if let Some(next_sdt) = apply_xml_value_to_sdt_element(
                &cur_part, &cur_index, &sdt_elem, &xml_val, &mut alloc,
            )? {
                cur_part = replace_element_in_part(&cur_part, &cur_index, sid, next_sdt)?;
                cur_index = PartIndex::build(&cur_part);
                modified = true;
            }
        }
        if modified {
            ensure_part(pkg, cur_part).map_err(map_store_err)?;
            push_unique_part(&mut touched, story_id);
        }
    }
    Ok(touched)
}

/// Updates a `customXml/item*.xml` node via bounded XPath and pushes the new value to all bound SDTs.
pub fn update_custom_xml_node_and_sync(
    pkg: &mut OoxmlPackage,
    store_item_id: Option<&str>,
    xpath: &str,
    prefix_mappings: Option<&str>,
    new_value: &str,
) -> Result<Vec<PartId>, StoreRejection> {
    let expr = parse_xpath(xpath).map_err(StoreRejection::from)?;
    let prefixes = match prefix_mappings {
        Some(raw) => parse_prefix_mappings(raw).map_err(StoreRejection::from)?,
        None => BTreeMap::new(),
    };
    let candidates = resolve_custom_xml_parts(pkg, store_item_id);
    let mut touched = Vec::new();
    for part_id in candidates {
        let Some(cx_part) = pkg.part(&part_id).cloned() else {
            continue;
        };
        if let Some(updated_cx) = evaluate_xpath_write(&cx_part, &expr, &prefixes, new_value, None)
            .map_err(StoreRejection::from)?
        {
            ensure_part(pkg, updated_cx).map_err(map_store_err)?;
            push_unique_part(&mut touched, part_id);
            break;
        }
    }
    if touched.is_empty() {
        return Err(StoreRejection::NodeNotFound);
    }
    for story_part in sync_sdts_from_custom_xml(pkg)? {
        push_unique_part(&mut touched, story_part);
    }
    Ok(touched)
}

pub(super) fn find_repeating_section_items(content: &OoxmlElement) -> Vec<(usize, NodeId)> {
    content
        .children
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            c.as_element()
                .filter(|e| {
                    e.kind == NodeKind::ContentControl
                        && sdt_has_w15_kind(e, "repeatingSectionItem")
                })
                .map(|e| (i, e.id))
        })
        .collect()
}

pub(super) fn repeating_section_allows_insert_delete(section_sdt: &OoxmlElement) -> bool {
    let Some((_, pr)) = find_sdt_pr(section_sdt) else {
        return true;
    };
    for ce in pr.children.iter().filter_map(OoxmlNode::as_element) {
        if ce.namespace == XmlNamespace::W15 && ce.local_name.as_ref() == "repeatingSection" {
            let blocked = ce
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| {
                    c.namespace == XmlNamespace::W15
                        && c.local_name.as_ref() == "doNotAllowInsertDeleteSection"
                        && c.attr(&XmlNamespace::W15, "val")
                            .is_none_or(|v| v != "0" && !v.eq_ignore_ascii_case("false"))
                });
            return !blocked;
        }
    }
    true
}

pub(super) fn resolve_repeating_xml_items(
    pkg: &OoxmlPackage,
    section_sdt: &OoxmlElement,
) -> Option<(PartId, Vec<Vec<usize>>)> {
    let db = parse_data_binding(section_sdt)?;
    let (cx_id, targets, _, _) = resolve_binding_spec(pkg, &db, None)?;
    let paths: Vec<Vec<usize>> = targets
        .into_iter()
        .filter_map(|t| match t {
            XPathTarget::Element(p) => Some(p),
            XPathTarget::Attribute { .. } => None,
        })
        .collect();
    (!paths.is_empty()).then_some((cx_id, paths))
}

pub(super) fn build_empty_repeating_item_sdt(
    part: &OoxmlPart,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let pr = build_sdt_pr(
        part,
        &SdtPrBuildArgs {
            alias: None,
            tag: None,
            lock: None,
            kind: &ContentControlKind::RepeatingSectionItem,
            placeholder: None,
            showing_placeholder: false,
            tab_index: None,
            required: false,
            validation: None,
        },
        builder,
        alloc,
    );
    let run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Text,
            "t",
            Vec::new(),
            Vec::new(),
        ))],
    );
    let para = builder.elem(
        alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        vec![OoxmlNode::Element(run)],
    );
    let content = builder.elem(
        alloc.alloc(),
        NodeKind::ContentControlContent,
        "sdtContent",
        Vec::new(),
        vec![OoxmlNode::Element(para)],
    );
    builder.elem(
        alloc.alloc(),
        NodeKind::ContentControl,
        "sdt",
        Vec::new(),
        vec![OoxmlNode::Element(pr), OoxmlNode::Element(content)],
    )
}

pub(super) fn apply_insert_repeating_section_item(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    repeating_section_id: NodeId,
    insert_at: Option<usize>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let section_sdt = find_element_indexed(&part, index, repeating_section_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if section_sdt.kind != NodeKind::ContentControl
        || !sdt_has_w15_kind(&section_sdt, "repeatingSection")
    {
        return Err(StoreRejection::InvalidOperation(
            "target must be a w15:repeatingSection content control".to_owned(),
        ));
    }
    if has_revision_ancestor(&part, index, repeating_section_id)
        || subtree_has_revision_markup(&section_sdt)
    {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let anc = ancestor_sdt_lock(&part, index, repeating_section_id);
    if anc.content_locked || sdt_own_lock_state(&section_sdt).content_locked {
        return Err(StoreRejection::ContentControlLocked);
    }
    if !repeating_section_allows_insert_delete(&section_sdt) {
        return Err(StoreRejection::ContentControlLocked);
    }
    let content_idx = sdt_content_index(&section_sdt).ok_or_else(|| {
        StoreRejection::InvalidOperation("repeatingSection missing sdtContent".to_owned())
    })?;
    let content = section_sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    let items = find_repeating_section_items(content);
    let item_ordinal = insert_at.unwrap_or(items.len()).min(items.len());
    let template_elem = items
        .get(item_ordinal.saturating_sub(1))
        .or_else(|| items.first())
        .and_then(|&(ci, _)| content.children.get(ci).and_then(OoxmlNode::as_element));

    let builder = WmlBuilder::for_part(&part);
    let new_item = match template_elem {
        Some(tmpl) => clone_subtree_fresh_ids(tmpl, alloc),
        None => build_empty_repeating_item_sdt(&part, &builder, alloc),
    };
    let created_id = new_item.id;
    let raw_insert_idx = if items.is_empty() {
        content.children.len()
    } else if item_ordinal >= items.len() {
        items[items.len() - 1].0 + 1
    } else {
        items[item_ordinal].0
    };

    let mut next_content_ch = content.children.to_vec();
    next_content_ch.insert(raw_insert_idx, OoxmlNode::Element(new_item));
    let mut next_sdt_ch = section_sdt.children.to_vec();
    next_sdt_ch[content_idx] = OoxmlNode::Element(content.with_children(next_content_ch));
    let updated_section = ensure_ns_bindings_if_absent(
        &part,
        section_sdt.with_children(next_sdt_ch),
        &[("w15", XmlNamespace::W15)],
    );
    let updated_part =
        replace_element_in_part(&part, index, repeating_section_id, updated_section)?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone()];
    if let Some((cx_id, xml_paths)) = resolve_repeating_xml_items(pkg, &section_sdt)
        && let Some(cx_part) = pkg.part(&cx_id).cloned()
    {
        let src_ord = item_ordinal.saturating_sub(1).min(xml_paths.len() - 1);
        let insert_child_idx = if item_ordinal >= xml_paths.len() {
            xml_paths[xml_paths.len() - 1].last().copied().unwrap_or(0) + 1
        } else {
            xml_paths[item_ordinal].last().copied().unwrap_or(0)
        };
        let updated_cx = clone_xpath_item_in_part(&cx_part, &xml_paths[src_ord], insert_child_idx)?;
        ensure_part(pkg, updated_cx).map_err(map_store_err)?;
        push_unique_part(&mut touched_parts, cx_id);
        sync_and_rebuild_part_index(pkg, index, target_part, &mut touched_parts)?;
    }

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![repeating_section_id],
        created_nodes: vec![created_id],
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn sync_and_rebuild_part_index(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    touched_parts: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    let mut rebuilt = false;
    for extra in sync_sdts_from_custom_xml(pkg)? {
        if &extra == target_part
            && !rebuilt
            && let Some(p) = pkg.part(target_part)
        {
            *index = PartIndex::build(p);
            rebuilt = true;
        }
        push_unique_part(touched_parts, extra);
    }
    Ok(())
}

pub(super) fn apply_duplicate_repeating_section_item(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    item_sdt_id: NodeId,
    insert_after: bool,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let item_sdt = find_element_indexed(&part, index, item_sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if item_sdt.kind != NodeKind::ContentControl
        || !sdt_has_w15_kind(&item_sdt, "repeatingSectionItem")
    {
        return Err(StoreRejection::InvalidOperation(
            "DuplicateRepeatingSectionItem target must be a w15:repeatingSectionItem".to_owned(),
        ));
    }
    let content_id = index
        .parent_of(item_sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let section_id = index
        .parent_of(content_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let section_sdt = find_element_indexed(&part, index, section_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if !sdt_has_w15_kind(&section_sdt, "repeatingSection") {
        return Err(StoreRejection::InvalidOperation(
            "repeatingSectionItem must reside inside a w15:repeatingSection".to_owned(),
        ));
    }
    if has_revision_ancestor(&part, index, section_id) || subtree_has_revision_markup(&section_sdt)
    {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let anc = ancestor_sdt_lock(&part, index, section_id);
    if anc.content_locked || sdt_own_lock_state(&section_sdt).content_locked {
        return Err(StoreRejection::ContentControlLocked);
    }
    if !repeating_section_allows_insert_delete(&section_sdt) {
        return Err(StoreRejection::ContentControlLocked);
    }

    let content_idx = sdt_content_index(&section_sdt).ok_or(StoreRejection::NodeNotFound)?;
    let content = section_sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    let items = find_repeating_section_items(content);
    let pos_in_items = items
        .iter()
        .position(|&(_, id)| id == item_sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let raw_idx = items[pos_in_items].0 + usize::from(insert_after);
    let cloned = clone_subtree_fresh_ids(&item_sdt, alloc);
    let created_id = cloned.id;

    let mut next_content_ch = content.children.to_vec();
    next_content_ch.insert(raw_idx, OoxmlNode::Element(cloned));
    let mut next_sdt_ch = section_sdt.children.to_vec();
    next_sdt_ch[content_idx] = OoxmlNode::Element(content.with_children(next_content_ch));
    let updated_part = replace_element_in_part(
        &part,
        index,
        section_id,
        section_sdt.with_children(next_sdt_ch),
    )?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone()];
    if let Some((cx_id, xml_paths)) = resolve_repeating_xml_items(pkg, &section_sdt)
        && pos_in_items < xml_paths.len()
        && let Some(cx_part) = pkg.part(&cx_id).cloned()
    {
        let child_idx =
            xml_paths[pos_in_items].last().copied().unwrap_or(0) + usize::from(insert_after);
        let updated_cx = clone_xpath_item_in_part(&cx_part, &xml_paths[pos_in_items], child_idx)?;
        ensure_part(pkg, updated_cx).map_err(map_store_err)?;
        push_unique_part(&mut touched_parts, cx_id);
        sync_and_rebuild_part_index(pkg, index, target_part, &mut touched_parts)?;
    }

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![section_id],
        created_nodes: vec![created_id],
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn subtree_has_explicit_locked_sdt(elem: &OoxmlElement, depth: usize) -> bool {
    if depth > MAX_SDT_WALK_DEPTH {
        return false;
    }
    if elem.kind == NodeKind::ContentControl || elem.is_wml("sdt") {
        let lock = sdt_own_lock_state(elem);
        if lock.wrapper_locked || lock.content_locked {
            return true;
        }
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| subtree_has_explicit_locked_sdt(ce, depth + 1))
}

pub(super) fn apply_remove_repeating_section_item(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    item_sdt_id: NodeId,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let item_sdt = find_element_indexed(&part, index, item_sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if item_sdt.kind != NodeKind::ContentControl
        || !sdt_has_w15_kind(&item_sdt, "repeatingSectionItem")
    {
        return Err(StoreRejection::InvalidOperation(
            "RemoveRepeatingSectionItem target must be a w15:repeatingSectionItem".to_owned(),
        ));
    }
    let content_id = index
        .parent_of(item_sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let section_id = index
        .parent_of(content_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let section_sdt = find_element_indexed(&part, index, section_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if !sdt_has_w15_kind(&section_sdt, "repeatingSection") {
        return Err(StoreRejection::InvalidOperation(
            "repeatingSectionItem must reside inside a w15:repeatingSection".to_owned(),
        ));
    }
    if has_revision_ancestor(&part, index, section_id) || subtree_has_revision_markup(&item_sdt) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let anc = ancestor_sdt_lock(&part, index, section_id);
    if anc.content_locked
        || sdt_own_lock_state(&section_sdt).content_locked
        || sdt_own_lock_state(&item_sdt).wrapper_locked
        || subtree_has_explicit_locked_sdt(&item_sdt, 0)
    {
        return Err(StoreRejection::ContentControlLocked);
    }
    if !repeating_section_allows_insert_delete(&section_sdt) {
        return Err(StoreRejection::ContentControlLocked);
    }

    let content_idx = sdt_content_index(&section_sdt).ok_or(StoreRejection::NodeNotFound)?;
    let content = section_sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    let items = find_repeating_section_items(content);
    if items.len() <= 1 {
        return Err(StoreRejection::BlockRequired);
    }
    let pos_in_items = items
        .iter()
        .position(|&(_, id)| id == item_sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let mut deleted = Vec::new();
    collect_subtree_ids(&item_sdt, &mut deleted);

    let mut next_content_ch = content.children.to_vec();
    next_content_ch.remove(items[pos_in_items].0);
    let mut next_sdt_ch = section_sdt.children.to_vec();
    next_sdt_ch[content_idx] = OoxmlNode::Element(content.with_children(next_content_ch));
    let updated_part = replace_element_in_part(
        &part,
        index,
        section_id,
        section_sdt.with_children(next_sdt_ch),
    )?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone()];
    if let Some((cx_id, xml_paths)) = resolve_repeating_xml_items(pkg, &section_sdt)
        && pos_in_items < xml_paths.len()
        && let Some(cx_part) = pkg.part(&cx_id).cloned()
    {
        let updated_cx = remove_xpath_item_in_part(&cx_part, &xml_paths[pos_in_items])?;
        ensure_part(pkg, updated_cx).map_err(map_store_err)?;
        push_unique_part(&mut touched_parts, cx_id);
        sync_and_rebuild_part_index(pkg, index, target_part, &mut touched_parts)?;
    }

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![section_id],
        created_nodes: Vec::new(),
        deleted_nodes: deleted,
        touched_parts,
    })
}

pub(super) fn apply_reorder_repeating_section_item(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    item_sdt_id: NodeId,
    target_index: usize,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let item_sdt = find_element_indexed(&part, index, item_sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if item_sdt.kind != NodeKind::ContentControl
        || !sdt_has_w15_kind(&item_sdt, "repeatingSectionItem")
    {
        return Err(StoreRejection::InvalidOperation(
            "ReorderRepeatingSectionItem target must be a w15:repeatingSectionItem".to_owned(),
        ));
    }
    let content_id = index
        .parent_of(item_sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let section_id = index
        .parent_of(content_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let section_sdt = find_element_indexed(&part, index, section_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if !sdt_has_w15_kind(&section_sdt, "repeatingSection") {
        return Err(StoreRejection::InvalidOperation(
            "repeatingSectionItem must reside inside a w15:repeatingSection".to_owned(),
        ));
    }
    if has_revision_ancestor(&part, index, section_id) || subtree_has_revision_markup(&section_sdt)
    {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let anc = ancestor_sdt_lock(&part, index, section_id);
    if anc.content_locked || sdt_own_lock_state(&section_sdt).content_locked {
        return Err(StoreRejection::ContentControlLocked);
    }

    let content_idx = sdt_content_index(&section_sdt).ok_or(StoreRejection::NodeNotFound)?;
    let content = section_sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    let items = find_repeating_section_items(content);
    let from_idx = items
        .iter()
        .position(|&(_, id)| id == item_sdt_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    if target_index >= items.len() {
        return Err(StoreRejection::OutOfBounds);
    }
    if from_idx == target_index {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::FlowStructural,
            dirty_nodes: vec![section_id],
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }

    let mut reordered_nodes: Vec<OoxmlNode> = items
        .iter()
        .filter_map(|&(ci, _)| content.children.get(ci).cloned())
        .collect();
    let moved = reordered_nodes.remove(from_idx);
    reordered_nodes.insert(target_index, moved);
    let mut next_content_ch = content.children.to_vec();
    for (&(slot_idx, _), node) in items.iter().zip(reordered_nodes) {
        next_content_ch[slot_idx] = node;
    }

    let mut next_sdt_ch = section_sdt.children.to_vec();
    next_sdt_ch[content_idx] = OoxmlNode::Element(content.with_children(next_content_ch));
    let updated_part = replace_element_in_part(
        &part,
        index,
        section_id,
        section_sdt.with_children(next_sdt_ch),
    )?;
    commit_part_to_package(pkg, index, updated_part);

    let mut touched_parts = vec![target_part.clone()];
    if let Some((cx_id, xml_paths)) = resolve_repeating_xml_items(pkg, &section_sdt)
        && from_idx < xml_paths.len()
        && target_index < xml_paths.len()
        && let Some(cx_part) = pkg.part(&cx_id).cloned()
        && let Some(updated_cx) =
            reorder_xpath_items_in_part(&cx_part, &xml_paths, from_idx, target_index)?
    {
        ensure_part(pkg, updated_cx).map_err(map_store_err)?;
        push_unique_part(&mut touched_parts, cx_id);
        sync_and_rebuild_part_index(pkg, index, target_part, &mut touched_parts)?;
    }

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![section_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}
