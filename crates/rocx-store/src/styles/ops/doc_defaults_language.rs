use super::{
    Arc, BTreeSet, ElementMeta, Entry, HashMap, HashSet, MAX_CYCLE_CHECK_STEPS, NodeIdAllocator,
    NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, OoxmlProperty, PartId, PrefixTag,
    StoreRejection, StyleKind, StyleOpSummary, StylePPrPatchRef, TableStylePatch, VecDeque,
    WmlBuilder, XmlNamespace, adapt_wml_subtree, apply_ppr_patch_to_style,
    apply_rpr_patch_to_container, apply_tbl_pr_patch, apply_tc_pr_patch, apply_tr_pr_patch,
    build_num_pr, build_simple_prop_elem, clear_default_for_kind, ensure_part, ensure_styles_part,
    find_style_elem, find_wml_child, map_store_err, push_unique_part, rels_part_for,
    remove_wml_attr, replace_style_in_part, sort_property_children, sort_styles_root_children,
    style_kind_of, styles_part, styles_part_id, subtree_has_revision_markup, upsert_style_shortcut,
    validate_ncname, validate_non_empty_xml, validate_table_style_patch,
};

pub(super) fn apply_table_style_containers(
    children: &mut Vec<OoxmlNode>,
    patch: &TableStylePatch,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(), StoreRejection> {
    apply_ppr_patch_to_style(
        children,
        &StylePPrPatchRef {
            p_pr: patch.p_pr.as_deref(),
            p_borders: None,
            p_tabs: None,
            p_num_pr: None,
            redact: None,
            rocx_prefix: "rocx",
        },
        builder,
        alloc,
    );
    apply_rpr_patch_to_container(children, patch.r_pr.as_deref(), builder, alloc);
    apply_tbl_pr_patch(children, patch, builder, alloc)?;
    apply_tr_pr_patch(children, patch.tr_pr.as_deref(), builder, alloc);
    apply_tc_pr_patch(children, patch, builder, alloc)?;
    Ok(())
}

pub(super) fn apply_modify_table_style(
    pkg: &mut OoxmlPackage,
    style_id: &str,
    patch: TableStylePatch,
) -> Result<StyleOpSummary, StoreRejection> {
    validate_non_empty_xml("style_id", style_id)?;
    validate_table_style_patch(&patch)?;

    let styles_id = styles_part_id(pkg).ok_or(StoreRejection::NodeNotFound)?;
    let part = pkg
        .part(&styles_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let style_elem = find_style_elem(&part, style_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();

    if style_kind_of(&style_elem) != StyleKind::Table {
        return Err(StoreRejection::InvalidOperation(format!(
            "style `{style_id}` is not a table style"
        )));
    }
    if subtree_has_revision_markup(&style_elem) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }

    let mut alloc = NodeIdAllocator::from_part(&part);
    let builder = WmlBuilder::for_part(&part);
    let mut style_children = style_elem.children.to_vec();

    if let Some(region) = patch.region {
        let region_str = region.as_wml_str();
        let existing_idx = style_children.iter().position(|n| {
            n.as_element()
                .is_some_and(|e| e.is_wml("tblStylePr") && e.wml_attr("type") == Some(region_str))
        });

        if patch.remove_region {
            if let Some(idx) = existing_idx {
                style_children.remove(idx);
            }
        } else {
            let existing_cond =
                existing_idx.and_then(|idx| style_children[idx].as_element().cloned());
            let mut cond_children = existing_cond
                .as_ref()
                .map_or_else(Vec::new, |e| e.children.to_vec());
            apply_table_style_containers(&mut cond_children, &patch, &builder, &mut alloc)?;
            let sorted_cond = sort_property_children("tblStylePr", cond_children);
            match (existing_idx, existing_cond) {
                (Some(idx), Some(prev)) => {
                    if sorted_cond.is_empty() {
                        style_children.remove(idx);
                    } else {
                        style_children[idx] = OoxmlNode::Element(prev.with_children(sorted_cond));
                    }
                }
                (_, None) if !sorted_cond.is_empty() => {
                    let new_cond = builder.generic_wml(
                        alloc.alloc(),
                        "tblStylePr",
                        vec![builder.attr("type", region_str)],
                        sorted_cond,
                    );
                    style_children.push(OoxmlNode::Element(new_cond));
                }
                _ => {}
            }
        }
    } else {
        apply_table_style_containers(&mut style_children, &patch, &builder, &mut alloc)?;
    }

    let sorted = sort_property_children("style", style_children);
    let updated_style = style_elem.with_children(sorted);
    let dirty_id = updated_style.id;
    let updated_part = replace_style_in_part(&part, style_id, Some(updated_style));
    ensure_part(pkg, updated_part).map_err(map_store_err)?;

    Ok(StyleOpSummary {
        dirty_nodes: vec![dirty_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![styles_id],
    })
}

pub(super) fn collect_used_non_wml_prefixes(elem: &OoxmlElement, out: &mut HashSet<String>) {
    if elem.namespace != XmlNamespace::Wml
        && elem.namespace != XmlNamespace::None
        && let Some(p) = prefix_name(elem)
    {
        out.insert(p.to_owned());
    }
    for attr in &elem.attributes {
        if attr.namespace != XmlNamespace::Wml
            && attr.namespace != XmlNamespace::None
            && let Some(p) = attr.prefix.as_deref()
        {
            out.insert(p.to_owned());
        }
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_used_non_wml_prefixes(ce, out);
        }
    }
}

pub(super) fn prefix_name(elem: &OoxmlElement) -> Option<&str> {
    match elem.prefix_tag {
        PrefixTag::None => None,
        PrefixTag::Custom => elem
            .meta
            .as_deref()
            .and_then(|m| m.custom_prefix.as_deref()),
        tag => tag.as_str(),
    }
}

pub(super) fn merge_needed_root_bindings(
    target_root: &Arc<OoxmlElement>,
    source_root: &OoxmlElement,
    imported_subtrees: &[&Arc<OoxmlElement>],
) -> Arc<OoxmlElement> {
    let mut used_prefixes = HashSet::new();
    for sub in imported_subtrees {
        collect_used_non_wml_prefixes(sub, &mut used_prefixes);
    }
    if used_prefixes.is_empty() {
        return Arc::clone(target_root);
    }

    let mut bindings = target_root.namespace_bindings().to_vec();
    let mut added = false;
    for b in source_root.namespace_bindings() {
        if !b.prefix.is_empty()
            && used_prefixes.contains(&b.prefix)
            && !bindings.iter().any(|tb| tb.prefix == b.prefix)
        {
            bindings.push(b.clone());
            added = true;
        }
    }

    let source_ignorable: Vec<&str> = source_root
        .attributes
        .iter()
        .find(|a| a.namespace == XmlNamespace::Mc && a.local_name.as_ref() == "Ignorable")
        .map(|a| a.value.split_whitespace().collect())
        .unwrap_or_default();
    let needed_ignorable: Vec<&str> = source_ignorable
        .into_iter()
        .filter(|tok| used_prefixes.contains(*tok))
        .collect();
    let mut attrs = target_root.attributes.to_vec();
    let mut ignorable_changed = false;
    if !needed_ignorable.is_empty() {
        let prefixes = crate::ops::formatting::resolve_typography_prefixes(target_root);
        if !bindings
            .iter()
            .any(|b| b.prefix == prefixes.mc && b.namespace == XmlNamespace::Mc)
        {
            bindings.push(crate::xml::NamespaceBinding {
                prefix: prefixes.mc.clone(),
                namespace: XmlNamespace::Mc,
            });
            added = true;
        }
        let existing_idx = attrs
            .iter()
            .position(|a| a.namespace == XmlNamespace::Mc && a.local_name.as_ref() == "Ignorable");
        let mut tokens: Vec<String> = existing_idx
            .map(|idx| {
                attrs[idx]
                    .value
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        for tok in needed_ignorable {
            if !tokens.iter().any(|t| t == tok) {
                tokens.push(tok.to_owned());
                ignorable_changed = true;
            }
        }
        if ignorable_changed {
            let attr = crate::tree::OoxmlAttribute::new(
                XmlNamespace::Mc,
                "Ignorable",
                (!prefixes.mc.is_empty()).then(|| Arc::from(prefixes.mc.as_str())),
                tokens.join(" "),
            );
            match existing_idx {
                Some(idx) => attrs[idx] = attr,
                None => attrs.push(attr),
            }
        }
    }

    if !added && !ignorable_changed {
        return Arc::clone(target_root);
    }
    let custom_prefix = target_root
        .meta
        .as_deref()
        .and_then(|m| m.custom_prefix.clone());
    Arc::new(OoxmlElement {
        id: target_root.id,
        kind: target_root.kind,
        prefix_tag: target_root.prefix_tag,
        namespace: target_root.namespace.clone(),
        local_name: Arc::clone(&target_root.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: attrs.into_boxed_slice(),
        children: target_root.children.clone(),
    })
}

pub(super) fn style_kind_index(kind: StyleKind) -> usize {
    match kind {
        StyleKind::Paragraph => 0,
        StyleKind::Character => 1,
        StyleKind::Table => 2,
        StyleKind::Numbering => 3,
    }
}

pub(super) fn build_source_style_index(
    source_part: &OoxmlPart,
) -> (Vec<&str>, HashMap<&str, &Arc<OoxmlElement>>) {
    let mut ordered_ids = Vec::new();
    let mut by_id = HashMap::new();
    for child in &source_part.root.children {
        if let Some(elem) = child.as_element()
            && elem.is_wml("style")
            && let Some(sid) = elem.wml_attr("styleId")
            && let Entry::Vacant(slot) = by_id.entry(sid)
        {
            slot.insert(elem);
            ordered_ids.push(sid);
        }
    }
    (ordered_ids, by_id)
}

pub(super) fn topological_based_on_order(
    ordered_ids: &[&str],
    closure: &HashSet<&str>,
    by_id: &HashMap<&str, &Arc<OoxmlElement>>,
) -> Vec<String> {
    // Iterative post-order DFS over `basedOn` dependencies within `closure`, preserving source order.
    let mut result = Vec::with_capacity(closure.len());
    let mut emitted: HashSet<&str> = HashSet::with_capacity(closure.len());
    let mut visiting: HashSet<&str> = HashSet::new();
    let mut stack: Vec<(&str, bool)> = Vec::new();

    for &root_id in ordered_ids {
        if !closure.contains(root_id) || emitted.contains(root_id) {
            continue;
        }
        stack.push((root_id, false));
        while let Some((cur, expanded)) = stack.pop() {
            if expanded {
                visiting.remove(cur);
                if emitted.insert(cur) {
                    result.push(cur.to_owned());
                }
                continue;
            }
            if emitted.contains(cur) || !visiting.insert(cur) {
                continue;
            }
            stack.push((cur, true));
            if let Some(elem) = by_id.get(cur)
                && let Some(base) = find_wml_child(elem, "basedOn").and_then(|b| b.wml_attr("val"))
                && closure.contains(base)
                && !emitted.contains(base)
                && !visiting.contains(base)
            {
                stack.push((base, false));
            }
        }
    }
    result
}

pub(super) fn collect_import_closure(
    source_part: &OoxmlPart,
    requested_ids: Option<&[String]>,
) -> Result<Vec<String>, StoreRejection> {
    let (ordered_ids, by_id) = build_source_style_index(source_part);

    let mut queue: VecDeque<&str> = match requested_ids {
        Some(ids) => {
            let mut seeds = VecDeque::with_capacity(ids.len());
            for id in ids {
                validate_non_empty_xml("style_id", id)?;
                if !by_id.contains_key(id.as_str()) {
                    return Err(StoreRejection::NodeNotFound);
                }
                seeds.push_back(id.as_str());
            }
            seeds
        }
        None => ordered_ids.iter().copied().collect(),
    };

    let mut closure: HashSet<&str> = HashSet::new();
    while let Some(sid) = queue.pop_front() {
        if !closure.insert(sid) {
            continue;
        }
        let Some(elem) = by_id.get(sid) else {
            continue;
        };
        for tag in ["basedOn", "next", "link"] {
            if let Some(dep) = find_wml_child(elem, tag).and_then(|c| c.wml_attr("val"))
                && !dep.is_empty()
                && by_id.contains_key(dep)
                && !closure.contains(dep)
            {
                queue.push_back(dep);
            }
        }
    }

    Ok(topological_based_on_order(&ordered_ids, &closure, &by_id))
}

pub(super) fn apply_imported_styles(
    mut next_children: Vec<OoxmlNode>,
    to_write_ids: &[String],
    source_style_map: &HashMap<&str, &Arc<OoxmlElement>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (Vec<OoxmlNode>, Vec<String>) {
    let mut target_pos_by_id: HashMap<String, usize> = HashMap::with_capacity(next_children.len());
    for (idx, child) in next_children.iter().enumerate() {
        if let Some(elem) = child.as_element()
            && elem.is_wml("style")
            && let Some(sid) = elem.wml_attr("styleId")
        {
            target_pos_by_id.entry(sid.to_owned()).or_insert(idx);
        }
    }

    let mut defaults_cleared = [false; 4];
    let mut prev_default_pos: [Option<usize>; 4] = [None; 4];
    let mut imported_style_ids = Vec::with_capacity(to_write_ids.len());

    for id in to_write_ids {
        let Some(&src_elem) = source_style_map.get(id.as_str()) else {
            continue;
        };
        let adapted = adapt_wml_subtree(src_elem, builder, alloc, true, false);
        let is_default = adapted
            .wml_attr("default")
            .is_some_and(|v| !matches!(v, "0" | "false" | "off"));
        let kind = style_kind_of(&adapted);

        let pos = if let Some(&existing_pos) = target_pos_by_id.get(id.as_str()) {
            next_children[existing_pos] = OoxmlNode::Element(adapted);
            existing_pos
        } else {
            let new_pos = next_children.len();
            next_children.push(OoxmlNode::Element(adapted));
            target_pos_by_id.insert(id.clone(), new_pos);
            new_pos
        };

        if is_default {
            let k_idx = style_kind_index(kind);
            if !defaults_cleared[k_idx] {
                next_children = clear_default_for_kind(next_children, kind, Some(id.as_str()));
                defaults_cleared[k_idx] = true;
            } else if let Some(prev_pos) = prev_default_pos[k_idx]
                && prev_pos != pos
                && let Some(prev_elem) = next_children[prev_pos].as_element()
                && prev_elem.wml_attr("default").is_some()
            {
                let attrs = remove_wml_attr(&prev_elem.attributes, "default");
                next_children[prev_pos] = OoxmlNode::Element(prev_elem.with_attributes(attrs));
            }
            prev_default_pos[k_idx] = Some(pos);
        }
        imported_style_ids.push(id.clone());
    }

    (next_children, imported_style_ids)
}

pub(super) fn apply_set_style_shortcut(
    pkg: &mut OoxmlPackage,
    style_id: &str,
    kcm_primary: Option<u16>,
) -> Result<StyleOpSummary, StoreRejection> {
    validate_non_empty_xml("style_id", style_id)?;
    let has_style = styles_part(pkg).is_some_and(|p| find_style_elem(p, style_id).is_some());
    if !has_style {
        return Err(StoreRejection::NodeNotFound);
    }
    let touched_parts = upsert_style_shortcut(pkg, style_id, kcm_primary)?;
    Ok(StyleOpSummary {
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn apply_set_doc_defaults_language(
    pkg: &mut OoxmlPackage,
    lang: Option<Option<String>>,
    east_asia: Option<Option<String>>,
    bidi: Option<Option<String>>,
) -> Result<StyleOpSummary, StoreRejection> {
    for opt in [&lang, &east_asia, &bidi] {
        if let Some(Some(v)) = opt {
            validate_non_empty_xml("lang", v)?;
        }
    }
    let main_id = pkg.main_part_id().clone();
    let rels_id = rels_part_for(Some(&main_id)).map_err(map_store_err)?;
    let prev_rels_root = pkg.part(&rels_id).map(|p| Arc::clone(&p.root));
    let styles_id = ensure_styles_part(pkg).map_err(map_store_err)?;
    let part = pkg
        .part(&styles_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut alloc = NodeIdAllocator::from_part(&part);
    let builder = WmlBuilder::for_part(&part);

    let dd_existing = find_wml_child(&part.root, "docDefaults").cloned();
    let dd_children = dd_existing
        .as_ref()
        .map(|e| e.children.to_vec())
        .unwrap_or_default();
    let rpr_def_existing = dd_children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPrDefault"))
        .cloned();
    let rpr_def_children = rpr_def_existing
        .as_ref()
        .map(|e| e.children.to_vec())
        .unwrap_or_default();
    let rpr_existing = rpr_def_children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("rPr"))
        .cloned();
    let mut rpr_children = rpr_existing
        .as_ref()
        .map(|e| e.children.to_vec())
        .unwrap_or_default();

    let existing_lang = rpr_children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("lang"));
    let mut val_attr = existing_lang.and_then(|e| e.wml_attr("val").map(str::to_owned));
    let mut ea_attr = existing_lang.and_then(|e| e.wml_attr("eastAsia").map(str::to_owned));
    let mut bidi_attr = existing_lang.and_then(|e| e.wml_attr("bidi").map(str::to_owned));
    if let Some(v) = lang {
        val_attr = v;
    }
    if let Some(v) = east_asia {
        ea_attr = v;
    }
    if let Some(v) = bidi {
        bidi_attr = v;
    }
    rpr_children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("lang")));
    if val_attr.is_some() || ea_attr.is_some() || bidi_attr.is_some() {
        let mut attrs = Vec::new();
        if let Some(v) = val_attr {
            attrs.push(("val".to_owned(), v));
        }
        if let Some(v) = ea_attr {
            attrs.push(("eastAsia".to_owned(), v));
        }
        if let Some(v) = bidi_attr {
            attrs.push(("bidi".to_owned(), v));
        }
        let prop = OoxmlProperty::with_attrs("lang", attrs);
        rpr_children.push(OoxmlNode::Element(build_simple_prop_elem(
            &prop, &builder, &mut alloc,
        )));
    }
    let next_rpr = match rpr_existing {
        Some(el) => el.with_children(sort_property_children("rPr", rpr_children)),
        None => builder.elem(
            alloc.next_id(),
            NodeKind::Generic,
            "rPr",
            Vec::new(),
            sort_property_children("rPr", rpr_children),
        ),
    };
    let mut next_rpr_def_children: Vec<OoxmlNode> = rpr_def_children
        .into_iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("rPr")))
        .collect();
    next_rpr_def_children.push(OoxmlNode::Element(next_rpr));
    let next_rpr_def = match rpr_def_existing {
        Some(el) => el.with_children(next_rpr_def_children),
        None => builder.elem(
            alloc.next_id(),
            NodeKind::Generic,
            "rPrDefault",
            Vec::new(),
            next_rpr_def_children,
        ),
    };
    let mut next_dd_children: Vec<OoxmlNode> = dd_children
        .into_iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("rPrDefault")))
        .collect();
    next_dd_children.insert(0, OoxmlNode::Element(next_rpr_def));
    let next_dd = match dd_existing {
        Some(el) => el.with_children(sort_property_children("docDefaults", next_dd_children)),
        None => builder.elem(
            alloc.next_id(),
            NodeKind::Generic,
            "docDefaults",
            Vec::new(),
            sort_property_children("docDefaults", next_dd_children),
        ),
    };
    let mut root_children: Vec<OoxmlNode> = part
        .root
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("docDefaults")))
        .cloned()
        .collect();
    root_children.push(OoxmlNode::Element(next_dd));
    let updated_part = OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: part
            .root
            .with_children(sort_styles_root_children(root_children)),
    };
    let dirty_id = updated_part.root.id;
    ensure_part(pkg, updated_part).map_err(map_store_err)?;

    let mut touched_parts = vec![styles_id];
    let rels_changed = pkg.part(&rels_id).is_some_and(|p| {
        prev_rels_root
            .as_ref()
            .is_none_or(|pr| !Arc::ptr_eq(pr, &p.root))
    });
    if rels_changed {
        push_unique_part(&mut touched_parts, rels_id);
    }
    Ok(StyleOpSummary {
        dirty_nodes: vec![dirty_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(super) fn ensure_styles_part_for_list_link(
    pkg: &mut OoxmlPackage,
) -> Result<(PartId, Vec<PartId>), StoreRejection> {
    let main_id = pkg.main_part_id().clone();
    let rels_id = rels_part_for(Some(&main_id)).map_err(map_store_err)?;
    let prev_rels_root = pkg.part(&rels_id).map(|p| Arc::clone(&p.root));
    let styles_id = ensure_styles_part(pkg).map_err(map_store_err)?;
    let mut touched = vec![styles_id.clone()];
    let rels_changed = pkg.part(&rels_id).is_some_and(|p| {
        prev_rels_root
            .as_ref()
            .is_none_or(|pr| !Arc::ptr_eq(pr, &p.root))
    });
    if rels_changed {
        push_unique_part(&mut touched, rels_id);
    }
    Ok((styles_id, touched))
}

pub(super) fn upsert_ppr_num_pr_children(
    existing_ppr: Option<&Arc<OoxmlElement>>,
    ilvl: u8,
    num_id: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let prior: Vec<OoxmlNode> = existing_ppr
        .map(|p| {
            p.children
                .iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("numPr")))
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let mut next_ppr = prior;
    next_ppr.push(OoxmlNode::Element(build_num_pr(
        ilvl, num_id, builder, alloc,
    )));
    let sorted_ppr = sort_property_children("pPr", next_ppr);
    match existing_ppr {
        Some(prev) => prev.with_children(sorted_ppr),
        None => builder.elem(
            alloc.alloc(),
            NodeKind::ParagraphProperties,
            "pPr",
            Vec::new(),
            sorted_ppr,
        ),
    }
}

pub(super) fn update_style_element_num_pr(
    style_elem: &Arc<OoxmlElement>,
    ilvl: u8,
    num_id: &str,
    new_name: Option<&str>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let existing_ppr = find_wml_child(style_elem, "pPr");
    let next_ppr = upsert_ppr_num_pr_children(existing_ppr, ilvl, num_id, builder, alloc);
    let mut next_children: Vec<OoxmlNode> = style_elem
        .children
        .iter()
        .filter(|n| {
            n.as_element()
                .is_none_or(|e| !e.is_wml("pPr") && !(new_name.is_some() && e.is_wml("name")))
        })
        .cloned()
        .collect();
    if let Some(name) = new_name {
        next_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "name",
            vec![builder.attr("val", name)],
            Vec::new(),
        )));
    }
    next_children.push(OoxmlNode::Element(next_ppr));
    let sorted = sort_property_children("style", next_children);
    style_elem.with_children(sorted)
}

pub(super) fn build_new_linked_paragraph_style(
    style_id: &str,
    ilvl: u8,
    num_id: &str,
    has_normal: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let display_name = style_id
        .strip_prefix("Heading")
        .and_then(|s| s.parse::<u8>().ok())
        .filter(|&n| (1..=9).contains(&n))
        .map_or_else(|| style_id.to_owned(), |n| format!("heading {n}"));
    let mut style_children = vec![OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "name",
        vec![builder.attr("val", display_name)],
        Vec::new(),
    ))];
    if has_normal {
        style_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "basedOn",
            vec![builder.attr("val", "Normal")],
            Vec::new(),
        )));
        style_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "next",
            vec![builder.attr("val", "Normal")],
            Vec::new(),
        )));
    }
    style_children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "qFormat",
        Vec::new(),
        Vec::new(),
    )));
    let mut ppr_children = vec![OoxmlNode::Element(build_num_pr(
        ilvl, num_id, builder, alloc,
    ))];
    if style_id.starts_with("Heading") {
        ppr_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "outlineLvl",
            vec![builder.attr("val", ilvl.to_string())],
            Vec::new(),
        )));
    }
    let sorted_ppr = sort_property_children("pPr", ppr_children);
    style_children.push(OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        sorted_ppr,
    )));
    let sorted = sort_property_children("style", style_children);
    builder.generic_wml(
        alloc.alloc(),
        "style",
        vec![
            builder.attr("type", StyleKind::Paragraph.as_wml_str()),
            builder.attr("styleId", style_id),
        ],
        sorted,
    )
}

/// Creates or updates a named `<w:style w:type="numbering">` in `word/styles.xml` pointing to `num_id`.
pub(crate) fn upsert_numbering_style_link(
    pkg: &mut OoxmlPackage,
    style_id: &str,
    name: &str,
    num_id: &str,
) -> Result<Vec<PartId>, StoreRejection> {
    validate_ncname("style_id", style_id)?;
    validate_non_empty_xml("name", name)?;
    let (styles_id, touched) = ensure_styles_part_for_list_link(pkg)?;
    let part = pkg
        .part(&styles_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut alloc = NodeIdAllocator::from_part(&part);
    let builder = WmlBuilder::for_part(&part);

    let mut replaced = false;
    let mut next_children = Vec::with_capacity(part.root.children.len() + 1);
    for node in &part.root.children {
        if let Some(elem) = node.as_element()
            && elem.is_wml("style")
            && elem.wml_attr("styleId") == Some(style_id)
        {
            if style_kind_of(elem) != StyleKind::Numbering {
                return Err(StoreRejection::InvalidArgs(format!(
                    "style `{style_id}` already exists with non-numbering type"
                )));
            }
            let updated =
                update_style_element_num_pr(elem, 0, num_id, Some(name), &builder, &mut alloc);
            next_children.push(OoxmlNode::Element(updated));
            replaced = true;
        } else {
            next_children.push(node.clone());
        }
    }
    if !replaced {
        let num_pr = build_num_pr(0, num_id, &builder, &mut alloc);
        let ppr = builder.elem(
            alloc.alloc(),
            NodeKind::ParagraphProperties,
            "pPr",
            Vec::new(),
            vec![OoxmlNode::Element(num_pr)],
        );
        let style_children = sort_property_children(
            "style",
            vec![
                OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "name",
                    vec![builder.attr("val", name)],
                    Vec::new(),
                )),
                OoxmlNode::Element(builder.generic_wml(
                    alloc.alloc(),
                    "qFormat",
                    Vec::new(),
                    Vec::new(),
                )),
                OoxmlNode::Element(ppr),
            ],
        );
        let style_elem = builder.generic_wml(
            alloc.alloc(),
            "style",
            vec![
                builder.attr("type", StyleKind::Numbering.as_wml_str()),
                builder.attr("styleId", style_id),
            ],
            style_children,
        );
        next_children.push(OoxmlNode::Element(style_elem));
    }
    let sorted = sort_styles_root_children(next_children);
    let updated_part = OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: part.root.with_children(sorted),
    };
    ensure_part(pkg, updated_part).map_err(map_store_err)?;
    Ok(touched)
}

/// Links each `(style_id, ilvl)` paragraph style in `word/styles.xml` to `(num_id, ilvl)`.
pub(crate) fn upsert_paragraph_style_num_links(
    pkg: &mut OoxmlPackage,
    links: &[(String, u8)],
    num_id: &str,
) -> Result<Vec<PartId>, StoreRejection> {
    if links.is_empty() {
        return Ok(Vec::new());
    }
    let (styles_id, touched) = ensure_styles_part_for_list_link(pkg)?;
    let part = pkg
        .part(&styles_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut alloc = NodeIdAllocator::from_part(&part);
    let builder = WmlBuilder::for_part(&part);
    let has_normal = find_style_elem(&part, "Normal").is_some();

    let mut link_map: std::collections::BTreeMap<&str, u8> = std::collections::BTreeMap::new();
    for (style_id, ilvl) in links {
        if link_map.insert(style_id.as_str(), *ilvl).is_some() {
            return Err(StoreRejection::InvalidArgs(format!(
                "duplicate linked_style_id `{style_id}` in multilevel list"
            )));
        }
    }

    let mut seen = BTreeSet::new();
    let mut next_children = Vec::with_capacity(part.root.children.len() + links.len());
    for node in &part.root.children {
        if let Some(elem) = node.as_element()
            && elem.is_wml("style")
            && let Some(sid) = elem.wml_attr("styleId")
            && let Some(&ilvl) = link_map.get(sid)
        {
            if style_kind_of(elem) != StyleKind::Paragraph {
                return Err(StoreRejection::InvalidArgs(format!(
                    "linked style `{sid}` must be a paragraph style"
                )));
            }
            seen.insert(sid);
            let updated =
                update_style_element_num_pr(elem, ilvl, num_id, None, &builder, &mut alloc);
            next_children.push(OoxmlNode::Element(updated));
        } else {
            next_children.push(node.clone());
        }
    }
    for (style_id, ilvl) in links {
        if !seen.contains(style_id.as_str()) {
            next_children.push(OoxmlNode::Element(build_new_linked_paragraph_style(
                style_id, *ilvl, num_id, has_normal, &builder, &mut alloc,
            )));
        }
    }
    let sorted = sort_styles_root_children(next_children);
    let updated_part = OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: part.root.with_children(sorted),
    };
    ensure_part(pkg, updated_part).map_err(map_store_err)?;
    Ok(touched)
}

/// Resolves `(numId, ilvl)` inherited from a paragraph style's `basedOn` chain in `word/styles.xml`.
pub(crate) fn resolve_style_num_pr(pkg: &OoxmlPackage, style_id: &str) -> Option<(String, u8)> {
    let part = styles_part(pkg)?;
    let mut current = Some(style_id.to_owned());
    let mut visited = BTreeSet::new();
    let mut deepest_ilvl: Option<u8> = None;
    for _ in 0..MAX_CYCLE_CHECK_STEPS {
        let sid = current?;
        if !visited.insert(sid.clone()) {
            return None;
        }
        let elem = find_style_elem(part, &sid)?;
        if let Some(ppr) = find_wml_child(elem, "pPr")
            && let Some(num_pr) = find_wml_child(ppr, "numPr")
        {
            let ilvl = find_wml_child(num_pr, "ilvl")
                .and_then(|e| e.wml_attr("val"))
                .and_then(|v| v.parse::<u8>().ok())
                .filter(|&v| v <= 8);
            if deepest_ilvl.is_none() {
                deepest_ilvl = ilvl;
            }
            if let Some(num_id) = find_wml_child(num_pr, "numId").and_then(|e| e.wml_attr("val")) {
                if num_id == "0" {
                    return None;
                }
                return Some((num_id.to_owned(), deepest_ilvl.unwrap_or(0)));
            }
        }
        current = find_wml_child(elem, "basedOn")
            .and_then(|e| e.wml_attr("val"))
            .map(str::to_owned);
    }
    None
}
