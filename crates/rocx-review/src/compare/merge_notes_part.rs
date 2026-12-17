use super::{
    Arc, BTreeMap, BTreeSet, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_NUMBERING,
    ElementMeta, EmitParaRunCtx, MAX_RECURSION_DEPTH, NodeIdAllocator, NodeKind, NoteSyncInput,
    NotesSyncSpec, NumberingMergeState, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage,
    OoxmlPart, PackageSyncCtx, PartId, PrefixTag, REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES,
    REL_TYPE_NUMBERING, ReviewError, SideCompareCtx, SideSyncState, TargetMode, WmlCtx,
    XmlNamespace, add_relationship, align_block_slices, clone_fresh_ids, clone_revised_subtree,
    elem_fingerprint_with_ctx, ensure_part, find_notes_part_id, import_styles_from_template,
    is_rsid_attr, is_transient_wml_meta, merge_root_bindings, relative_target_from,
};

pub(crate) fn is_separator_note(note: &OoxmlElement) -> bool {
    if let Some(t) = note.wml_attr("type")
        && matches!(t, "separator" | "continuationSeparator")
    {
        return true;
    }
    note.wml_attr("id")
        .and_then(|s| s.parse::<i64>().ok())
        .is_some_and(|n| n <= 0)
}

pub(super) fn compare_matched_notes(ctx: &mut SideCompareCtx<'_>) -> Result<(), ReviewError> {
    compare_notes_kind(REL_TYPE_FOOTNOTES, "word/footnotes.xml", ctx)?;
    compare_notes_kind(REL_TYPE_ENDNOTES, "word/endnotes.xml", ctx)?;
    Ok(())
}

pub(crate) fn index_notes_by_id(
    part: &OoxmlPart,
) -> (BTreeMap<String, Arc<OoxmlElement>>, Vec<Arc<OoxmlElement>>) {
    let mut by_id = BTreeMap::new();
    let mut separators = Vec::new();
    for child in &part.root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind != NodeKind::Note {
            continue;
        }
        if is_separator_note(ce) {
            separators.push(Arc::clone(ce));
        } else if let Some(id) = ce.wml_attr("id") {
            by_id.insert(id.to_owned(), Arc::clone(ce));
        }
    }
    (by_id, separators)
}

pub(crate) fn match_non_separator_note<'a>(
    elem: &OoxmlElement,
    by_id: &'a BTreeMap<String, Arc<OoxmlElement>>,
) -> Option<&'a Arc<OoxmlElement>> {
    if elem.kind != NodeKind::Note || is_separator_note(elem) {
        return None;
    }
    elem.wml_attr("id").and_then(|id| by_id.get(id))
}

pub(super) fn diff_single_note(
    orig_note: &OoxmlElement,
    rev_note: &OoxmlElement,
    emit_ctx: &EmitParaRunCtx<'_>,
    ctx: &mut SideCompareCtx<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, ReviewError> {
    let orig_blocks: Vec<Arc<OoxmlElement>> = orig_note
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .cloned()
        .collect();
    let rev_blocks: Vec<Arc<OoxmlElement>> = rev_note
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .cloned()
        .collect();
    let diffed = align_block_slices(&orig_blocks, &rev_blocks, emit_ctx, ctx, alloc)?;
    let attrs: Vec<OoxmlAttribute> = orig_note
        .attributes
        .iter()
        .filter(|a| !is_rsid_attr(a))
        .cloned()
        .collect();
    Ok(emit_ctx.builder.elem(
        alloc.alloc(),
        NodeKind::Note,
        &orig_note.local_name,
        attrs,
        diffed,
    ))
}

pub(super) fn compare_notes_kind(
    rel_type: &str,
    default_path: &str,
    ctx: &mut SideCompareCtx<'_>,
) -> Result<(), ReviewError> {
    let Some(orig_pid) = find_notes_part_id(ctx.out_pkg, rel_type, default_path) else {
        return Ok(());
    };
    let Some(rev_pid) = find_notes_part_id(&ctx.side.rev_flat, rel_type, default_path) else {
        return Ok(());
    };
    let Some(orig_part) = ctx.out_pkg.part(&orig_pid).cloned() else {
        return Ok(());
    };
    let Some(rev_part) = ctx.side.rev_flat.part(&rev_pid).cloned() else {
        return Ok(());
    };

    let (rev_by_id, _) = index_notes_by_id(&rev_part);
    let builder = WmlCtx::for_part(&orig_part);
    let mut alloc = NodeIdAllocator::new();
    let emit_ctx = EmitParaRunCtx {
        builder: &builder,
        orig_part: &orig_pid,
        rev_part: &rev_pid,
    };

    let mut out_notes = Vec::with_capacity(orig_part.root.children.len());
    for child in &orig_part.root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if let Some(rev_note) = match_non_separator_note(ce, &rev_by_id) {
            out_notes.push(OoxmlNode::Element(diff_single_note(
                ce, rev_note, &emit_ctx, ctx, &mut alloc,
            )?));
        } else {
            out_notes.push(OoxmlNode::Element(clone_fresh_ids(ce, &mut alloc)));
        }
    }

    let merged_root = merge_root_bindings(&orig_part.root, &rev_part.root);
    let updated_root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        children: out_notes.into_boxed_slice(),
        ..merged_root
    });
    ensure_part(
        ctx.out_pkg,
        OoxmlPart {
            part_id: orig_part.part_id,
            content_type: orig_part.content_type,
            root: updated_root,
        },
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Style, numbering, and note dependency syncing
// ---------------------------------------------------------------------------

pub(crate) fn sync_styles_from_revised(sync: &mut PackageSyncCtx<'_>) -> Result<(), ReviewError> {
    if sync.side.used_styles.is_empty() {
        return Ok(());
    }
    let rev_styles_id = match rocx_store::styles_part_id(&sync.side.rev_flat) {
        Some(id) => id,
        None => return Ok(()),
    };
    let Some(rev_styles) = sync.side.rev_flat.part(&rev_styles_id) else {
        return Ok(());
    };
    let defined_in_rev: BTreeSet<String> = rev_styles
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("style"))
        .filter_map(|e| e.wml_attr("styleId").map(str::to_owned))
        .collect();
    let existing_in_out: BTreeSet<String> = rocx_store::styles_part_id(sync.out_pkg)
        .and_then(|id| sync.out_pkg.part(&id))
        .map(|p| {
            p.root
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.is_wml("style"))
                .filter_map(|e| e.wml_attr("styleId").map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();

    let needed: Vec<String> = sync
        .side
        .used_styles
        .iter()
        .filter(|id| defined_in_rev.contains(*id) && !existing_in_out.contains(*id))
        .cloned()
        .collect();
    if needed.is_empty() {
        return Ok(());
    }
    let report = import_styles_from_template(
        sync.out_pkg,
        &sync.side.rev_flat,
        Some(&needed),
        false,
        false,
    )?;
    if !report.imported_style_ids.is_empty() {
        remap_imported_style_num_ids(sync, &report.imported_style_ids)?;
    }
    Ok(())
}

pub(super) fn rewrite_imported_style_num_ids(
    elem: &OoxmlElement,
    builder: &WmlCtx,
    side: &mut SideSyncState,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let mut changed = false;
    let mut children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        match child {
            OoxmlNode::Text(_) => children.push(child.clone()),
            OoxmlNode::Element(ce) => {
                if let Some(next_ce) = rewrite_imported_style_num_ids(ce, builder, side, alloc) {
                    changed = true;
                    children.push(OoxmlNode::Element(next_ce));
                } else {
                    children.push(child.clone());
                }
            }
        }
    }

    let mut next_attrs = None;
    if elem.namespace == XmlNamespace::Wml
        && elem.local_name.as_ref() == "numId"
        && let Some(val) = elem.wml_attr("val")
        && !val.is_empty()
    {
        side.used_num_ids.insert(val.to_owned());
        if let Some(mapped) = side.rev_num_id_remap.get(val).cloned()
            && mapped != val
        {
            let attrs: Vec<OoxmlAttribute> = elem
                .attributes
                .iter()
                .map(|a| {
                    if a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == "val" {
                        builder.attr("val", mapped.as_str())
                    } else {
                        a.clone()
                    }
                })
                .collect();
            next_attrs = Some(attrs);
            changed = true;
        }
    }

    if !changed {
        return None;
    }
    Some(Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag: elem.prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: elem.meta.clone(),
        attributes: next_attrs
            .map(Vec::into_boxed_slice)
            .unwrap_or_else(|| elem.attributes.clone()),
        children: children.into_boxed_slice(),
    }))
}

pub(super) fn remap_imported_style_num_ids(
    sync: &mut PackageSyncCtx<'_>,
    imported_ids: &[String],
) -> Result<(), ReviewError> {
    let Some(styles_id) = rocx_store::styles_part_id(sync.out_pkg) else {
        return Ok(());
    };
    let Some(styles_part) = sync.out_pkg.part(&styles_id).cloned() else {
        return Ok(());
    };
    let imported_set: BTreeSet<&str> = imported_ids.iter().map(String::as_str).collect();
    let builder = WmlCtx::for_part(&styles_part);
    let mut alloc = NodeIdAllocator::from_part(&styles_part);
    let mut any_changed = false;
    let mut next_children = Vec::with_capacity(styles_part.root.children.len());

    for child in &styles_part.root.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        if ce.is_wml("style")
            && ce
                .wml_attr("styleId")
                .is_some_and(|sid| imported_set.contains(sid))
            && let Some(rewritten) =
                rewrite_imported_style_num_ids(ce, &builder, sync.side, &mut alloc)
        {
            any_changed = true;
            next_children.push(OoxmlNode::Element(rewritten));
            continue;
        }
        next_children.push(child.clone());
    }

    if any_changed {
        ensure_part(
            sync.out_pkg,
            OoxmlPart {
                part_id: styles_part.part_id.clone(),
                content_type: styles_part.content_type.clone(),
                root: styles_part.root.with_children(next_children),
            },
        )?;
    }
    Ok(())
}

pub(crate) fn find_numbering_part_id(pkg: &OoxmlPackage) -> Option<PartId> {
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

pub(super) fn abstract_num_semantic_sig(abs_el: &OoxmlElement) -> String {
    let mut attrs: Vec<String> = abs_el
        .attributes
        .iter()
        .filter(|a| !is_rsid_attr(a))
        .filter(|a| !(a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == "abstractNumId"))
        .map(|a| format!("{}|{}={}", a.namespace.as_str(), a.local_name, a.value))
        .collect();
    attrs.sort();
    let mut children: Vec<String> = abs_el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|c| !is_transient_wml_meta(c, false))
        .filter(|c| {
            !(c.namespace == XmlNamespace::Wml && matches!(c.local_name.as_ref(), "nsid" | "tmpl"))
        })
        .map(|c| elem_fingerprint_with_ctx(c, 0, None))
        .collect();
    children.sort();
    format!(
        "attrs:[{}]|children:[{}]",
        attrs.join(","),
        children.join("|")
    )
}

pub(crate) fn semantic_numbering_def_sig(
    num_el: &OoxmlElement,
    abstracts: &BTreeMap<String, Arc<OoxmlElement>>,
) -> String {
    let abs_ref = num_el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("abstractNumId"))
        .and_then(|c| c.wml_attr("val"));
    let abs_sig = match abs_ref.and_then(|aid| abstracts.get(aid)) {
        Some(abs_el) => abstract_num_semantic_sig(abs_el),
        None => format!("missing:{abs_ref:?}"),
    };
    let mut overrides: Vec<String> = num_el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|c| !c.is_wml("abstractNumId") && !is_transient_wml_meta(c, false))
        .map(|c| elem_fingerprint_with_ctx(c, 0, None))
        .collect();
    overrides.sort();
    format!("abs:({abs_sig})|ov:[{}]", overrides.join(","))
}

pub(crate) fn alloc_free_num_id(used: &BTreeSet<String>) -> String {
    let mut next = used
        .iter()
        .filter_map(|s| s.parse::<i64>().ok())
        .max()
        .unwrap_or(0)
        .max(0)
        .saturating_add(1);
    while used.contains(&next.to_string()) {
        next = next.saturating_add(1);
    }
    next.to_string()
}

pub(super) fn build_rev_num_id_remap(
    orig_pkg: &OoxmlPackage,
    rev_flat: &OoxmlPackage,
) -> BTreeMap<String, String> {
    let mut remap = BTreeMap::new();
    let Some(orig_pid) = find_numbering_part_id(orig_pkg) else {
        return remap;
    };
    let Some(orig_part) = orig_pkg.part(&orig_pid) else {
        return remap;
    };
    let Some(rev_pid) = find_numbering_part_id(rev_flat) else {
        return remap;
    };
    let Some(rev_part) = rev_flat.part(&rev_pid) else {
        return remap;
    };

    let (orig_nums, orig_abstracts) = index_numbering_defs(orig_part);
    let (rev_nums, rev_abstracts) = index_numbering_defs(rev_part);
    let mut reserved: BTreeSet<String> = orig_nums.keys().cloned().collect();
    reserved.extend(rev_nums.keys().cloned());

    for (rev_nid, rev_num_el) in &rev_nums {
        if let Some(orig_num_el) = orig_nums.get(rev_nid)
            && semantic_numbering_def_sig(orig_num_el, &orig_abstracts)
                != semantic_numbering_def_sig(rev_num_el, &rev_abstracts)
        {
            let fresh = alloc_free_num_id(&reserved);
            reserved.insert(fresh.clone());
            remap.insert(rev_nid.clone(), fresh);
        }
    }
    remap
}

pub(super) fn collect_numbering_style_refs(
    elem: &OoxmlElement,
    out: &mut BTreeSet<String>,
    depth: usize,
) {
    if depth > MAX_RECURSION_DEPTH {
        return;
    }
    if elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "pStyle" | "numStyleLink" | "styleLink"
        )
        && let Some(val) = elem.wml_attr("val")
        && !val.is_empty()
    {
        out.insert(val.to_owned());
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_numbering_style_refs(ce, out, depth + 1);
        }
    }
}

pub(crate) fn sync_numbering_from_revised(
    sync: &mut PackageSyncCtx<'_>,
) -> Result<(), ReviewError> {
    if sync.side.used_num_ids.is_empty() {
        return Ok(());
    }
    let Some(rev_num_id) = find_numbering_part_id(&sync.side.rev_flat) else {
        return Ok(());
    };
    let Some(rev_num_part) = sync.side.rev_flat.part(&rev_num_id).cloned() else {
        return Ok(());
    };
    let (rev_nums, rev_abstracts) = index_numbering_defs(&rev_num_part);
    let needed_rev_ids: Vec<String> = sync
        .side
        .used_num_ids
        .iter()
        .filter(|id| rev_nums.contains_key(*id))
        .cloned()
        .collect();
    if needed_rev_ids.is_empty() {
        return Ok(());
    }

    let out_num_id = ensure_out_numbering_part(sync.out_pkg)?;
    let Some(out_num_part) = sync.out_pkg.part(&out_num_id).cloned() else {
        return Ok(());
    };
    if let Some((updated, referenced_styles)) = merge_missing_numbering_defs(
        &out_num_part,
        &needed_rev_ids,
        &sync.side.rev_num_id_remap,
        &rev_nums,
        &rev_abstracts,
    ) {
        sync.side.used_styles.extend(referenced_styles);
        ensure_part(sync.out_pkg, updated)?;
    }
    Ok(())
}

pub(crate) fn index_numbering_defs(
    part: &OoxmlPart,
) -> (
    BTreeMap<String, Arc<OoxmlElement>>,
    BTreeMap<String, Arc<OoxmlElement>>,
) {
    let mut nums = BTreeMap::new();
    let mut abstracts = BTreeMap::new();
    for child in &part.root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("num")
            && let Some(nid) = ce.wml_attr("numId")
        {
            nums.insert(nid.to_owned(), Arc::clone(ce));
        } else if ce.is_wml("abstractNum")
            && let Some(aid) = ce.wml_attr("abstractNumId")
        {
            abstracts.insert(aid.to_owned(), Arc::clone(ce));
        }
    }
    (nums, abstracts)
}

pub(super) fn ensure_out_numbering_part(pkg: &mut OoxmlPackage) -> Result<PartId, ReviewError> {
    if let Some(id) = find_numbering_part_id(pkg) {
        return Ok(id);
    }
    let pid = PartId::new("word/numbering.xml")?;
    let root = Arc::new(OoxmlElement {
        id: rocx_contracts::NodeId(1),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("numbering"),
        meta: ElementMeta::from_parts(
            None,
            Arc::from(vec![rocx_store::NamespaceBinding {
                prefix: "w".to_owned(),
                namespace: XmlNamespace::Wml,
            }]),
        ),
        attributes: Box::new([]),
        children: Box::new([]),
    });
    ensure_part(
        pkg,
        OoxmlPart {
            part_id: pid.clone(),
            content_type: CONTENT_TYPE_NUMBERING.to_owned(),
            root,
        },
    )?;
    let main_id = pkg.main_part_id().clone();
    let target = relative_target_from(&main_id, &pid);
    add_relationship(
        pkg,
        Some(&main_id),
        REL_TYPE_NUMBERING,
        &target,
        TargetMode::Internal,
    )?;
    Ok(pid)
}

pub(super) fn alloc_free_abstract_id(used: &BTreeSet<String>) -> String {
    let mut next = used
        .iter()
        .filter_map(|s| s.parse::<i64>().ok())
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    while used.contains(&next.to_string()) {
        next = next.saturating_add(1);
    }
    next.to_string()
}

pub(crate) fn clone_with_rebound_attr(
    elem: &OoxmlElement,
    target_child_local: Option<&str>,
    attr_local: &str,
    new_val: &str,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let base = clone_fresh_ids(elem, alloc);
    match target_child_local {
        None => {
            let attrs: Vec<OoxmlAttribute> = base
                .attributes
                .iter()
                .map(|a| {
                    if a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == attr_local {
                        OoxmlAttribute::wml(attr_local, new_val)
                    } else {
                        a.clone()
                    }
                })
                .collect();
            base.with_attributes(attrs)
        }
        Some(child_local) => {
            let children: Vec<OoxmlNode> = base
                .children
                .iter()
                .map(|c| match c.as_element() {
                    Some(ce) if ce.is_wml(child_local) => {
                        let attrs: Vec<OoxmlAttribute> = ce
                            .attributes
                            .iter()
                            .map(|a| {
                                if a.namespace == XmlNamespace::Wml
                                    && a.local_name.as_ref() == attr_local
                                {
                                    OoxmlAttribute::wml(attr_local, new_val)
                                } else {
                                    a.clone()
                                }
                            })
                            .collect();
                        OoxmlNode::Element(ce.with_attributes(attrs))
                    }
                    _ => c.clone(),
                })
                .collect();
            base.with_children(children)
        }
    }
}

pub(super) fn insert_single_numbering_def(
    target_nid: &str,
    num_el: &OoxmlElement,
    state: &mut NumberingMergeState<'_>,
) {
    collect_numbering_style_refs(num_el, &mut state.referenced_styles, 0);
    let abs_ref = num_el
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.is_wml("abstractNumId"))
        .and_then(|c| c.wml_attr("val"));

    let mut rebound_abs_id = None;
    if let Some(aref) = abs_ref {
        if let Some(already) = state.imported_abstracts.get(aref) {
            if already != aref {
                rebound_abs_id = Some(already.clone());
            }
        } else if let Some(abs_el) = state.rev_abstracts.get(aref) {
            collect_numbering_style_refs(abs_el, &mut state.referenced_styles, 0);
            let target_abs = if state.existing_abstracts.contains(aref) {
                alloc_free_abstract_id(&state.existing_abstracts)
            } else {
                aref.to_owned()
            };
            let cloned_abs = clone_with_rebound_attr(
                abs_el,
                None,
                "abstractNumId",
                &target_abs,
                &mut state.alloc,
            );
            state.existing_abstracts.insert(target_abs.clone());
            state
                .imported_abstracts
                .insert(aref.to_owned(), target_abs.clone());
            state.abstracts_vec.push(OoxmlNode::Element(cloned_abs));
            if target_abs != aref {
                rebound_abs_id = Some(target_abs);
            }
        }
    }

    let num_with_id = if num_el.wml_attr("numId") == Some(target_nid) {
        Arc::new(num_el.clone())
    } else {
        clone_with_rebound_attr(num_el, None, "numId", target_nid, &mut state.alloc)
    };
    let cloned_num = match rebound_abs_id {
        Some(ref new_abs) => clone_with_rebound_attr(
            &num_with_id,
            Some("abstractNumId"),
            "val",
            new_abs,
            &mut state.alloc,
        ),
        None => clone_fresh_ids(&num_with_id, &mut state.alloc),
    };
    state.existing_nums.insert(target_nid.to_owned());
    state.nums_vec.push(OoxmlNode::Element(cloned_num));
    state.changed = true;
}

pub(super) fn merge_missing_numbering_defs(
    out_num_part: &OoxmlPart,
    needed_rev_ids: &[String],
    rev_num_id_remap: &BTreeMap<String, String>,
    rev_nums: &BTreeMap<String, Arc<OoxmlElement>>,
    rev_abstracts: &BTreeMap<String, Arc<OoxmlElement>>,
) -> Option<(OoxmlPart, BTreeSet<String>)> {
    let (existing_nums_map, existing_abstracts_map) = index_numbering_defs(out_num_part);
    let mut state = NumberingMergeState {
        existing_nums: existing_nums_map.keys().cloned().collect(),
        existing_abstracts: existing_abstracts_map.keys().cloned().collect(),
        imported_abstracts: BTreeMap::new(),
        referenced_styles: BTreeSet::new(),
        abstracts_vec: Vec::new(),
        nums_vec: Vec::new(),
        tail_vec: Vec::new(),
        rev_abstracts,
        alloc: NodeIdAllocator::from_part(out_num_part),
        changed: false,
    };

    for child in &out_num_part.root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("abstractNum") {
            state.abstracts_vec.push(child.clone());
        } else if ce.is_wml("num") {
            state.nums_vec.push(child.clone());
        } else {
            state.tail_vec.push(child.clone());
        }
    }

    for rev_nid in needed_rev_ids {
        let target_nid = rev_num_id_remap
            .get(rev_nid)
            .map_or(rev_nid.as_str(), String::as_str);
        if !state.existing_nums.contains(target_nid)
            && let Some(num_el) = rev_nums.get(rev_nid)
        {
            insert_single_numbering_def(target_nid, num_el, &mut state);
        }
    }

    if !state.changed {
        return None;
    }
    let mut all_children =
        Vec::with_capacity(state.abstracts_vec.len() + state.nums_vec.len() + state.tail_vec.len());
    all_children.extend(state.abstracts_vec);
    all_children.extend(state.nums_vec);
    all_children.extend(state.tail_vec);
    Some((
        OoxmlPart {
            part_id: out_num_part.part_id.clone(),
            content_type: out_num_part.content_type.clone(),
            root: out_num_part.root.with_children(all_children),
        },
        state.referenced_styles,
    ))
}

pub(super) fn ensure_notes_part_for_sync(
    pkg: &mut OoxmlPackage,
    spec: &NotesSyncSpec<'_>,
) -> Result<(PartId, bool), ReviewError> {
    if let Some(pid) = find_notes_part_id(pkg, spec.rel_type, spec.default_path) {
        return Ok((pid, false));
    }
    let pid = PartId::new(spec.default_path)?;
    let root_kind = if spec.root_local == "footnotes" {
        NodeKind::Footnotes
    } else {
        NodeKind::Endnotes
    };
    let root = Arc::new(OoxmlElement {
        id: rocx_contracts::NodeId(1),
        kind: root_kind,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from(spec.root_local),
        meta: ElementMeta::from_parts(
            None,
            Arc::from(vec![rocx_store::NamespaceBinding {
                prefix: "w".to_owned(),
                namespace: XmlNamespace::Wml,
            }]),
        ),
        attributes: Box::new([]),
        children: Box::new([]),
    });
    ensure_part(
        pkg,
        OoxmlPart {
            part_id: pid.clone(),
            content_type: spec.content_type.to_owned(),
            root,
        },
    )?;
    let main_id = pkg.main_part_id().clone();
    let target = relative_target_from(&main_id, &pid);
    add_relationship(
        pkg,
        Some(&main_id),
        spec.rel_type,
        &target,
        TargetMode::Internal,
    )?;
    Ok((pid, true))
}

pub(super) fn sync_notes_kind(
    sync: &mut PackageSyncCtx<'_>,
    spec: &NotesSyncSpec<'_>,
) -> Result<(), ReviewError> {
    let Some(needed_ids) = sync.side.used_note_refs.get(spec.ref_local).cloned() else {
        return Ok(());
    };
    let Some(rev_pid) = find_notes_part_id(&sync.side.rev_flat, spec.rel_type, spec.default_path)
    else {
        return Ok(());
    };
    let Some(rev_part) = sync.side.rev_flat.part(&rev_pid).cloned() else {
        return Ok(());
    };
    let (rev_notes, rev_separators) = index_notes_by_id(&rev_part);
    if needed_ids.iter().all(|id| !rev_notes.contains_key(id)) {
        return Ok(());
    }

    let (out_pid, created) = ensure_notes_part_for_sync(sync.out_pkg, spec)?;
    let Some(out_part) = sync.out_pkg.part(&out_pid).cloned() else {
        return Ok(());
    };
    let input = NoteSyncInput {
        ref_local: spec.ref_local,
        rev_pid: &rev_pid,
        rev_part: &rev_part,
        created,
        needed_ids: &needed_ids,
        rev_notes: &rev_notes,
        rev_separators: &rev_separators,
    };
    if let Some(updated) = merge_notes_into_part(sync, &out_part, &input)? {
        ensure_part(sync.out_pkg, updated)?;
    }
    Ok(())
}

pub(super) fn merge_notes_into_part(
    sync: &mut PackageSyncCtx<'_>,
    out_part: &OoxmlPart,
    input: &NoteSyncInput<'_>,
) -> Result<Option<OoxmlPart>, ReviewError> {
    let existing_ids: BTreeSet<String> = out_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter_map(|e| e.wml_attr("id").map(str::to_owned))
        .collect();
    let builder = WmlCtx::for_part(out_part);
    let mut alloc = NodeIdAllocator::from_part(out_part);
    let mut next_children = out_part.root.children.to_vec();
    let mut changed = false;

    if input.created {
        for sep in input.rev_separators {
            let cloned = clone_revised_subtree(
                sep,
                &builder,
                sync,
                input.rev_pid,
                &out_part.part_id,
                &mut alloc,
            )?;
            next_children.push(OoxmlNode::Element(cloned));
            changed = true;
        }
    }
    for id in input.needed_ids {
        let target_id = sync
            .side
            .note_id_remap
            .get(&(input.ref_local.to_owned(), id.clone()))
            .cloned()
            .unwrap_or_else(|| id.clone());
        if !existing_ids.contains(&target_id)
            && let Some(note_el) = input.rev_notes.get(id)
        {
            let mut cloned = clone_revised_subtree(
                note_el,
                &builder,
                sync,
                input.rev_pid,
                &out_part.part_id,
                &mut alloc,
            )?;
            if target_id != *id {
                cloned = clone_with_rebound_attr(&cloned, None, "id", &target_id, &mut alloc);
            }
            next_children.push(OoxmlNode::Element(cloned));
            changed = true;
        }
    }
    if !changed {
        return Ok(None);
    }
    let merged_root = merge_root_bindings(&out_part.root, &input.rev_part.root);
    let updated_root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        children: next_children.into_boxed_slice(),
        ..merged_root
    });
    Ok(Some(OoxmlPart {
        part_id: out_part.part_id.clone(),
        content_type: out_part.content_type.clone(),
        root: updated_root,
    }))
}

pub(crate) fn sync_referenced_notes(sync: &mut PackageSyncCtx<'_>) -> Result<(), ReviewError> {
    for spec in [
        NotesSyncSpec {
            ref_local: "footnoteReference",
            rel_type: REL_TYPE_FOOTNOTES,
            default_path: "word/footnotes.xml",
            content_type: CONTENT_TYPE_FOOTNOTES,
            root_local: "footnotes",
        },
        NotesSyncSpec {
            ref_local: "endnoteReference",
            rel_type: REL_TYPE_ENDNOTES,
            default_path: "word/endnotes.xml",
            content_type: CONTENT_TYPE_ENDNOTES,
            root_local: "endnotes",
        },
    ] {
        sync_notes_kind(sync, &spec)?;
    }
    Ok(())
}
