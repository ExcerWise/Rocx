use super::{
    Arc, ElementMeta, HashSet, LifecycleSummary, MAX_INLINE_DEPTH, NamespaceBinding, NodeId,
    NodeIdAllocator, NodeKind, NoteKind, NotePosition, NotePropsArgs, OoxmlElement, OoxmlNode,
    OoxmlPackage, OoxmlPart, PartId, PartIndex, PrefixTag, StoreRejection, StoryScope, TargetMode,
    WmlBuilder, XmlNamespace, add_relationship, ancestor_sdt_lock, clone_subtree_fresh_ids,
    default_sect_pr, elem_utf16_len, ensure_part, find_body, find_element_indexed, is_ppr, is_rpr,
    is_skipped_inline, is_transparent_inline_wrapper, map_store_err, note_element_names,
    note_part_meta, parse_i32_bytes, push_unique_part, rels_part_for, replace_element_in_part,
    require_paragraph_editable, sdt_content_index, sect_child, split_paragraph_runs_at,
    subtree_has_revision_markup, update_section_at, update_settings_element_with,
    upsert_sect_child, validate_inline_plain_text,
};

pub(crate) fn resolve_notes_part_id(pkg: &OoxmlPackage, note_kind: NoteKind) -> Option<PartId> {
    let main_id = pkg.main_part_id();
    let (default_path, _, rel_type, _) = note_part_meta(note_kind);
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == rel_type
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && pkg.part(target).is_some()
        {
            return Some(target.clone());
        }
    }
    PartId::new(default_path)
        .ok()
        .filter(|id| pkg.part(id).is_some())
}

pub(super) fn build_separator_note(
    note_kind: NoteKind,
    id_val: &str,
    sep_type: &str,
    sep_kind: NodeKind,
    sep_local: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let (_, note_local, _, _) = note_element_names(note_kind);
    let sep_elem = builder.elem(alloc.alloc(), sep_kind, sep_local, Vec::new(), Vec::new());
    let run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(sep_elem)],
    );
    let para = builder.elem(
        alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        vec![OoxmlNode::Element(run)],
    );
    builder.elem(
        alloc.alloc(),
        NodeKind::Note,
        note_local,
        vec![builder.attr("type", sep_type), builder.attr("id", id_val)],
        vec![OoxmlNode::Element(para)],
    )
}

pub(crate) fn ensure_notes_part_with_separators(
    pkg: &mut OoxmlPackage,
    note_kind: NoteKind,
    touched_parts: &mut Vec<PartId>,
) -> Result<OoxmlPart, StoreRejection> {
    let main_id = pkg.main_part_id().clone();
    let (default_path, content_type, rel_type, rel_target) = note_part_meta(note_kind);
    let (root_local, _, _, _) = note_element_names(note_kind);
    let root_kind = match note_kind {
        NoteKind::Footnote => NodeKind::Footnotes,
        NoteKind::Endnote => NodeKind::Endnotes,
    };

    let (part_id, mut part) = if let Some(existing_id) = resolve_notes_part_id(pkg, note_kind) {
        let existing = pkg
            .part(&existing_id)
            .ok_or(StoreRejection::NodeNotFound)?
            .clone();
        (existing_id, existing)
    } else {
        let pid = PartId::new(default_path)
            .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
        let mut alloc = NodeIdAllocator::new();
        let root = Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: root_kind,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from(root_local),
            meta: ElementMeta::from_parts(
                None,
                Arc::from(vec![NamespaceBinding {
                    prefix: "w".to_owned(),
                    namespace: XmlNamespace::Wml,
                }]),
            ),
            attributes: Box::new([]),
            children: Box::new([]),
        });
        let created = OoxmlPart {
            part_id: pid.clone(),
            content_type: content_type.to_owned(),
            root,
        };
        (pid, created)
    };

    let builder = WmlBuilder::for_part(&part);
    let mut alloc = NodeIdAllocator::from_part(&part);
    let has_sep = part.root.children.iter().any(|c| {
        c.as_element()
            .is_some_and(|e| e.kind == NodeKind::Note && e.wml_attr("id") == Some("-1"))
    });
    let has_cont_sep = part.root.children.iter().any(|c| {
        c.as_element()
            .is_some_and(|e| e.kind == NodeKind::Note && e.wml_attr("id") == Some("0"))
    });

    if !has_sep || !has_cont_sep {
        let mut prefix_notes = Vec::new();
        if !has_sep {
            prefix_notes.push(OoxmlNode::Element(build_separator_note(
                note_kind,
                "-1",
                "separator",
                NodeKind::Separator,
                "separator",
                &builder,
                &mut alloc,
            )));
        }
        if !has_cont_sep {
            prefix_notes.push(OoxmlNode::Element(build_separator_note(
                note_kind,
                "0",
                "continuationSeparator",
                NodeKind::ContinuationSeparator,
                "continuationSeparator",
                &builder,
                &mut alloc,
            )));
        }
        prefix_notes.extend(part.root.children.iter().cloned());
        part.root = part.root.with_children(prefix_notes);
    }

    ensure_part(pkg, part.clone()).map_err(map_store_err)?;
    let has_rel = pkg
        .relationships()
        .find_by_type(Some(&main_id), rel_type)
        .is_some();
    if !has_rel {
        add_relationship(
            pkg,
            Some(&main_id),
            rel_type,
            rel_target,
            TargetMode::Internal,
        )
        .map_err(map_store_err)?;
        if let Ok(doc_rels) = rels_part_for(Some(&main_id)) {
            push_unique_part(touched_parts, doc_rels);
        }
    }
    push_unique_part(touched_parts, part_id);
    Ok(part)
}

pub(crate) fn allocate_positive_note_id(notes_part: &OoxmlPart) -> i32 {
    let mut used = HashSet::new();
    let mut max_id = 0i32;
    for child in &notes_part.root.children {
        if let Some(ce) = child.as_element()
            && ce.kind == NodeKind::Note
            && let Some(raw) = ce.wml_attr("id")
            && let Some(id) = parse_i32_bytes(raw.as_bytes())
        {
            used.insert(id);
            if id > max_id {
                max_id = id;
            }
        }
    }
    let mut next = max_id.saturating_add(1).max(1);
    while used.contains(&next) {
        next = next.saturating_add(1);
    }
    next
}

pub(super) fn insert_run_at_offset(
    children: &[OoxmlNode],
    offset: usize,
    run: Arc<OoxmlElement>,
    depth: usize,
) -> (Vec<OoxmlNode>, bool) {
    if depth > MAX_INLINE_DEPTH {
        return (children.to_vec(), false);
    }
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(children.len() + 1);
    let mut inserted = false;

    for child in children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        if inserted || is_ppr(ce) || is_skipped_inline(ce) {
            out.push(child.clone());
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;

        if offset == c_start {
            out.push(OoxmlNode::Element(Arc::clone(&run)));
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
                let (nested, did) = insert_run_at_offset(
                    &ce.children,
                    offset - c_start,
                    Arc::clone(&run),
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
                let (nested, did) = insert_run_at_offset(
                    &content.children,
                    offset - c_start,
                    Arc::clone(&run),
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
        if cursor == offset && len > 0 {
            out.push(OoxmlNode::Element(Arc::clone(&run)));
            inserted = true;
        }
    }

    if !inserted && depth == 0 {
        out.push(OoxmlNode::Element(run));
        inserted = true;
    }
    (out, inserted)
}

pub(super) fn apply_insert_note(
    pkg: &mut OoxmlPackage,
    note_kind: NoteKind,
    paragraph_id: NodeId,
    offset: usize,
    text: &str,
) -> Result<LifecycleSummary, StoreRejection> {
    validate_inline_plain_text("note text", text)?;
    let main_id = pkg.main_part_id().clone();
    let main_part = pkg.main_part().clone();
    let main_index = PartIndex::build(&main_part);
    let body = find_body(&main_part)?;
    let loc = main_index
        .location(paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    if loc.story_root != body.id {
        return Err(StoreRejection::InvalidOperation(
            "footnotes and endnotes can only be anchored inside the main body story".to_owned(),
        ));
    }
    let para =
        require_paragraph_editable(&main_part, &main_index, paragraph_id, offset, offset, true)?;

    let mut touched = vec![main_id];
    let notes_part = ensure_notes_part_with_separators(pkg, note_kind, &mut touched)?;
    if subtree_has_revision_markup(&notes_part.root) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }

    let note_num_id = allocate_positive_note_id(&notes_part);
    let note_id_str = note_num_id.to_string();
    let (_, note_local, ref_local, note_ref_local) = note_element_names(note_kind);

    let notes_builder = WmlBuilder::for_part(&notes_part);
    let mut notes_alloc = NodeIdAllocator::from_part(&notes_part);
    let vert_align = notes_builder.generic_wml(
        notes_alloc.alloc(),
        "vertAlign",
        vec![notes_builder.attr("val", "superscript")],
        Vec::new(),
    );
    let note_rpr = notes_builder.elem(
        notes_alloc.alloc(),
        NodeKind::RunProperties,
        "rPr",
        Vec::new(),
        vec![OoxmlNode::Element(vert_align)],
    );
    let note_ref_mark = notes_builder.elem(
        notes_alloc.alloc(),
        NodeKind::NoteRef,
        note_ref_local,
        Vec::new(),
        Vec::new(),
    );
    let mut note_p_children = vec![OoxmlNode::Element(notes_builder.elem(
        notes_alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![
            OoxmlNode::Element(note_rpr),
            OoxmlNode::Element(note_ref_mark),
        ],
    ))];
    if !text.is_empty() {
        let t_elem = notes_builder.text_elem(&mut notes_alloc, text);
        note_p_children.push(OoxmlNode::Element(notes_builder.elem(
            notes_alloc.alloc(),
            NodeKind::Run,
            "r",
            Vec::new(),
            vec![OoxmlNode::Element(t_elem)],
        )));
    }
    let note_para = notes_builder.elem(
        notes_alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        note_p_children,
    );
    let note_elem_id = notes_alloc.alloc();
    let note_elem = notes_builder.elem(
        note_elem_id,
        NodeKind::Note,
        note_local,
        vec![notes_builder.attr("id", note_id_str.as_str())],
        vec![OoxmlNode::Element(note_para)],
    );
    let mut next_notes_children = notes_part.root.children.to_vec();
    next_notes_children.push(OoxmlNode::Element(note_elem));
    let updated_notes = OoxmlPart {
        part_id: notes_part.part_id,
        content_type: notes_part.content_type,
        root: notes_part.root.with_children(next_notes_children),
    };
    ensure_part(pkg, updated_notes).map_err(map_store_err)?;

    let body_builder = WmlBuilder::for_part(&main_part);
    let mut body_alloc = NodeIdAllocator::from_part(&main_part);
    let split_para = split_paragraph_runs_at(para, offset, &body_builder, &mut body_alloc)?;
    let ref_vert = body_builder.generic_wml(
        body_alloc.alloc(),
        "vertAlign",
        vec![body_builder.attr("val", "superscript")],
        Vec::new(),
    );
    let ref_rpr = body_builder.elem(
        body_alloc.alloc(),
        NodeKind::RunProperties,
        "rPr",
        Vec::new(),
        vec![OoxmlNode::Element(ref_vert)],
    );
    let ref_elem_id = body_alloc.alloc();
    let ref_elem = body_builder.elem(
        ref_elem_id,
        NodeKind::NoteReference,
        ref_local,
        vec![body_builder.attr("id", note_id_str)],
        Vec::new(),
    );
    let ref_run = body_builder.elem(
        body_alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(ref_rpr), OoxmlNode::Element(ref_elem)],
    );
    let (next_para_children, _) = insert_run_at_offset(&split_para.children, offset, ref_run, 0);
    let updated_para = split_para.with_children(next_para_children);
    let updated_main =
        replace_element_in_part(&main_part, &main_index, paragraph_id, updated_para)?;
    ensure_part(pkg, updated_main).map_err(map_store_err)?;

    Ok(LifecycleSummary {
        story: StoryScope::NotesPart { note_kind },
        dirty_nodes: vec![paragraph_id],
        created_nodes: vec![note_elem_id, ref_elem_id],
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

pub(super) fn collect_note_ref_ids(
    elem: &OoxmlElement,
    ref_local: &str,
    note_id_str: &str,
    out: &mut Vec<NodeId>,
) {
    if elem.kind == NodeKind::NoteReference
        && elem.local_name.as_ref() == ref_local
        && elem.wml_attr("id") == Some(note_id_str)
    {
        out.push(elem.id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_note_ref_ids(ce, ref_local, note_id_str, out);
        }
    }
}

pub(super) fn has_revision_ancestor(part: &OoxmlPart, index: &PartIndex, node_id: NodeId) -> bool {
    let mut cur = index.parent_of(node_id);
    let mut steps = 0usize;
    while let Some(pid) = cur {
        steps += 1;
        if steps > 1024 {
            break;
        }
        if let Some(elem) = find_element_indexed(part, index, pid)
            && (elem.kind.is_content_revision_kind()
                || (elem.namespace == XmlNamespace::Wml
                    && matches!(
                        elem.local_name.as_ref(),
                        "ins" | "del" | "moveFrom" | "moveTo"
                    )))
        {
            return true;
        }
        cur = index.parent_of(pid);
    }
    false
}

pub(super) fn strip_note_references_in_node(
    elem: &Arc<OoxmlElement>,
    doomed: &HashSet<NodeId>,
) -> Option<Arc<OoxmlElement>> {
    if elem.kind == NodeKind::Run {
        let mut changed = false;
        let mut kept = Vec::with_capacity(elem.children.len());
        for child in &elem.children {
            if let Some(ce) = child.as_element()
                && doomed.contains(&ce.id)
            {
                changed = true;
                continue;
            }
            kept.push(child.clone());
        }
        if !changed {
            return Some(Arc::clone(elem));
        }
        let has_content = kept
            .iter()
            .any(|c| c.as_element().is_none_or(|e| !is_rpr(e)));
        return has_content.then(|| elem.with_children(kept));
    }

    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        match child {
            OoxmlNode::Text(_) => next_children.push(child.clone()),
            OoxmlNode::Element(ce) => match strip_note_references_in_node(ce, doomed) {
                Some(updated) => {
                    if !Arc::ptr_eq(&updated, ce) {
                        changed = true;
                    }
                    next_children.push(OoxmlNode::Element(updated));
                }
                None => {
                    changed = true;
                }
            },
        }
    }
    if changed {
        Some(elem.with_children(next_children))
    } else {
        Some(Arc::clone(elem))
    }
}

pub(super) fn apply_delete_note(
    pkg: &mut OoxmlPackage,
    note_kind: NoteKind,
    note_id: i32,
) -> Result<LifecycleSummary, StoreRejection> {
    if note_id <= 0 {
        return Err(StoreRejection::InvalidArgs(
            "DeleteNote requires a positive note_id (cannot delete separator notes)".to_owned(),
        ));
    }
    let notes_part_id =
        resolve_notes_part_id(pkg, note_kind).ok_or(StoreRejection::NodeNotFound)?;
    let notes_part = pkg
        .part(&notes_part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let note_id_str = note_id.to_string();
    let target_note = notes_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Note && e.wml_attr("id") == Some(note_id_str.as_str()))
        .ok_or(StoreRejection::NodeNotFound)?;
    if subtree_has_revision_markup(target_note) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let doomed_note_node_id = target_note.id;

    let main_id = pkg.main_part_id().clone();
    let main_part = pkg.main_part().clone();
    let main_index = PartIndex::build(&main_part);
    let (_, _, ref_local, _) = note_element_names(note_kind);

    let mut doomed_refs = Vec::new();
    collect_note_ref_ids(&main_part.root, ref_local, &note_id_str, &mut doomed_refs);
    for &rid in &doomed_refs {
        if has_revision_ancestor(&main_part, &main_index, rid) {
            return Err(StoreRejection::TrackedChangesUnsupported);
        }
        let lock = ancestor_sdt_lock(&main_part, &main_index, rid);
        if lock.content_locked || lock.data_bound {
            return Err(StoreRejection::ContentControlLocked);
        }
    }

    let next_notes_children: Vec<OoxmlNode> = notes_part
        .root
        .children
        .iter()
        .filter(|c| c.as_element().is_none_or(|e| e.id != doomed_note_node_id))
        .cloned()
        .collect();
    let updated_notes = OoxmlPart {
        part_id: notes_part.part_id,
        content_type: notes_part.content_type,
        root: notes_part.root.with_children(next_notes_children),
    };
    ensure_part(pkg, updated_notes).map_err(map_store_err)?;

    let mut touched = vec![notes_part_id];
    if !doomed_refs.is_empty() {
        let doomed_set: HashSet<NodeId> = doomed_refs.iter().copied().collect();
        let next_main_root = strip_note_references_in_node(&main_part.root, &doomed_set)
            .unwrap_or_else(|| Arc::clone(&main_part.root));
        let updated_main = OoxmlPart {
            part_id: main_part.part_id,
            content_type: main_part.content_type,
            root: next_main_root,
        };
        ensure_part(pkg, updated_main).map_err(map_store_err)?;
        push_unique_part(&mut touched, main_id);
    }

    let mut deleted = vec![doomed_note_node_id];
    deleted.extend(doomed_refs);
    Ok(LifecycleSummary {
        story: StoryScope::NotesPart { note_kind },
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: deleted,
        touched_parts: touched,
    })
}

pub(super) fn build_note_pr_element(
    existing: Option<&Arc<OoxmlElement>>,
    pr_local: &str,
    args: &NotePropsArgs,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let trailing: Vec<OoxmlNode> = existing
        .map(|e| {
            e.children
                .iter()
                .filter(|c| {
                    c.as_element().is_none_or(|ce| {
                        !matches!(
                            ce.local_name.as_ref(),
                            "pos" | "numFmt" | "numStart" | "numRestart"
                        )
                    })
                })
                .map(|c| match c {
                    OoxmlNode::Element(ce) => {
                        OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc))
                    }
                    OoxmlNode::Text(_t) => c.clone(),
                })
                .collect()
        })
        .unwrap_or_default();

    let mut existing_vals: [Option<Arc<OoxmlElement>>; 4] = [None, None, None, None];
    if let Some(ex) = existing {
        for (slot, name) in ["pos", "numFmt", "numStart", "numRestart"]
            .iter()
            .enumerate()
        {
            existing_vals[slot] = ex
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.is_wml(name))
                .map(|c| clone_subtree_fresh_ids(c, alloc));
        }
    }

    if let Some(pos) = args.position {
        existing_vals[0] = Some(builder.generic_wml(
            alloc.alloc(),
            "pos",
            vec![builder.attr("val", pos.as_wml_str())],
            Vec::new(),
        ));
    }
    if let Some(fmt) = args.number_format {
        existing_vals[1] = Some(builder.generic_wml(
            alloc.alloc(),
            "numFmt",
            vec![builder.attr("val", fmt.as_wml_str())],
            Vec::new(),
        ));
    }
    if let Some(start) = args.start_at {
        existing_vals[2] = Some(builder.generic_wml(
            alloc.alloc(),
            "numStart",
            vec![builder.attr("val", start.to_string())],
            Vec::new(),
        ));
    }
    if let Some(restart) = args.restart {
        existing_vals[3] = Some(builder.generic_wml(
            alloc.alloc(),
            "numRestart",
            vec![builder.attr("val", restart.as_wml_str())],
            Vec::new(),
        ));
    }

    let mut children = Vec::with_capacity(4 + trailing.len());
    for item in existing_vals.into_iter().flatten() {
        children.push(OoxmlNode::Element(item));
    }
    children.extend(trailing);
    builder.generic_wml(alloc.alloc(), pr_local, Vec::new(), children)
}

pub(super) fn apply_set_note_properties(
    pkg: &mut OoxmlPackage,
    args: NotePropsArgs,
) -> Result<LifecycleSummary, StoreRejection> {
    if args.start_at == Some(0) {
        return Err(StoreRejection::InvalidArgs(
            "note start_at must be >= 1".to_owned(),
        ));
    }
    if let Some(pos) = args.position {
        let valid = match args.note_kind {
            NoteKind::Footnote => {
                matches!(pos, NotePosition::PageBottom | NotePosition::BeneathText)
            }
            NoteKind::Endnote => matches!(pos, NotePosition::SectEnd | NotePosition::DocEnd),
        };
        if !valid {
            return Err(StoreRejection::InvalidArgs(format!(
                "note position {:?} is incompatible with {:?}",
                pos, args.note_kind
            )));
        }
    }

    let pr_local = match args.note_kind {
        NoteKind::Footnote => "footnotePr",
        NoteKind::Endnote => "endnotePr",
    };

    let mut touched = Vec::new();
    let mut dirty = Vec::new();

    match args.section_index {
        None => {
            let outcome =
                update_settings_element_with(pkg, pr_local, |builder, alloc, existing| {
                    Some(build_note_pr_element(
                        existing, pr_local, &args, builder, alloc,
                    ))
                })
                .map_err(map_store_err)?;
            if let Some(sp) = outcome.settings_part_id {
                push_unique_part(&mut touched, sp);
            }
            if let Some(rp) = outcome.rels_part_id {
                push_unique_part(&mut touched, rp);
            }
        }
        Some(idx) => {
            let main_snapshot = pkg.main_part().clone();
            let (updated_main, sect_id) =
                update_section_at(&main_snapshot, idx, |sect, builder, alloc| {
                    let base = match sect {
                        Some(s) => Arc::clone(s),
                        None => default_sect_pr(builder, alloc),
                    };
                    let existing_pr = sect_child(&base, pr_local);
                    let next_pr =
                        build_note_pr_element(existing_pr, pr_local, &args, builder, alloc);
                    let mut children = base.children.to_vec();
                    upsert_sect_child(&mut children, pr_local, next_pr);
                    Ok(base.with_children(children))
                })?;
            ensure_part(pkg, updated_main).map_err(map_store_err)?;
            push_unique_part(&mut touched, pkg.main_part_id().clone());
            dirty.push(sect_id);
        }
    }

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: dirty,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}
