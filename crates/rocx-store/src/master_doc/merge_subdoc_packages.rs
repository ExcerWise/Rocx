use super::{
    Arc, BIB_NS, BTreeMap, BTreeSet, BookmarkAllocator, CONTENT_TYPE_FOOTER, CONTENT_TYPE_HEADER,
    ChapterRemapCtx, EngineError, ExtractedRefs, MAX_MASTER_AGGREGATE_BYTES, MAX_MASTER_SUBDOCS,
    MAX_WALK_DEPTH, NodeIdAllocator, NodeKind, NoteKind, OoxmlElement, OoxmlNode, OoxmlPackage,
    OoxmlPart, PartId, REL_TYPE_COMMENTS, REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_COMMENTS_EXTENSIBLE,
    REL_TYPE_COMMENTS_IDS, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER,
    REL_TYPE_HYPERLINK, REL_TYPE_NUMBERING, REL_TYPE_SUBDOCUMENT, REL_TYPE_THEME, StoreError,
    TargetMode, WmlBuilder, XmlNamespace, add_relationship, attach_missing_bindings, body_sect_pr,
    build_body_trailing_sect, build_next_page_sect_paragraph, collect_elem_text,
    copy_nested_part_graph, copy_payload_relationship, ensure_notes_part_with_separators,
    ensure_part, ensure_part_rels_binding, field_switch_takes_arg, find_body,
    gc_unreferenced_main_hf_parts, is_diagram_or_chart_rel_type, is_non_empty_body_block,
    is_part_targeted, is_payload_relationship_type, map_rej_to_store_err, merge_root_bindings,
    merge_single_subdoc, next_field_token, node_ends_with_sect_pr, package_expanded_bytes,
    package_has_subdocs, part_name_exists, part_name_key, rel_target_from_owner,
    remap_cloned_element, remove_part, remove_relationship, replace_element_in_part,
    resolve_notes_part_id, styles_part, validate_package_invariants,
};

/// Merges `others` sequentially into `base`, remapping conflicting IDs/parts and optionally
/// inserting next-page section breaks between merged chapters.
pub fn merge_subdoc_packages(
    base: &OoxmlPackage,
    others: &[&OoxmlPackage],
    insert_section_breaks: bool,
) -> Result<OoxmlPackage, StoreError> {
    if others.len() > MAX_MASTER_SUBDOCS {
        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
            format!("merge chapter count exceeds limit of {MAX_MASTER_SUBDOCS}"),
        )));
    }
    if package_has_subdocs(base) {
        return Err(StoreError::InvalidArgs(
            "nested subdocument recursion is forbidden".to_owned(),
        ));
    }
    let mut total_bytes = package_expanded_bytes(base)?;
    for other in others {
        if package_has_subdocs(other) {
            return Err(StoreError::InvalidArgs(
                "nested subdocument recursion is forbidden".to_owned(),
            ));
        }
        total_bytes = total_bytes.saturating_add(package_expanded_bytes(other)?);
        if total_bytes > MAX_MASTER_AGGREGATE_BYTES {
            return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                format!("merged subdocuments exceed {MAX_MASTER_AGGREGATE_BYTES} bytes"),
            )));
        }
    }

    let mut out_pkg = base.clone();
    if others.is_empty() {
        validate_package_invariants(&out_pkg)?;
        return Ok(out_pkg);
    }

    let mut bookmarks = BookmarkAllocator::from_package(&out_pkg);
    let mut alloc = NodeIdAllocator::from_part(out_pkg.main_part());
    let mut main_part = out_pkg.main_part().clone();
    ensure_part_rels_binding(&mut main_part);
    ensure_part(&mut out_pkg, main_part)?;

    let init_main = out_pkg.main_part().clone();
    let init_body = find_body(&init_main).map_err(map_rej_to_store_err)?.clone();
    let mut current_trailing_sect = body_sect_pr(&init_body).cloned();
    let mut next_children: Vec<OoxmlNode> = init_body
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("sectPr")))
        .cloned()
        .collect();

    for (idx, other_pkg) in others.iter().enumerate() {
        let merged =
            merge_single_subdoc(&mut out_pkg, other_pkg, idx + 1, &mut bookmarks, &mut alloc)?;
        let cur_main = out_pkg.main_part();
        let builder = WmlBuilder::for_part(cur_main);
        let has_preceding = next_children.iter().any(is_non_empty_body_block);
        let prev_has_sect = next_children.last().is_some_and(node_ends_with_sect_pr);

        if insert_section_breaks && has_preceding && !prev_has_sect {
            let brk = build_next_page_sect_paragraph(
                current_trailing_sect.as_deref(),
                &builder,
                &mut alloc,
            );
            next_children.push(OoxmlNode::Element(brk));
        }
        for blk in merged.blocks {
            next_children.push(OoxmlNode::Element(blk));
        }
        if insert_section_breaks && let Some(ch_sect) = merged.trailing_sect.as_deref() {
            current_trailing_sect = Some(build_body_trailing_sect(
                ch_sect,
                has_preceding,
                &builder,
                &mut alloc,
            ));
        }
    }

    if let Some(final_sect) = current_trailing_sect {
        next_children.push(OoxmlNode::Element(final_sect));
    }

    let final_main = out_pkg.main_part().clone();
    let final_body = find_body(&final_main)
        .map_err(map_rej_to_store_err)?
        .clone();
    let updated_body = final_body.with_children(next_children);
    let index = crate::tree::PartIndex::build(&final_main);
    let updated_main = replace_element_in_part(&final_main, &index, final_body.id, updated_body)
        .map_err(map_rej_to_store_err)?;
    ensure_part(&mut out_pkg, updated_main)?;
    gc_unreferenced_main_hf_parts(&mut out_pkg)?;

    if package_expanded_bytes(&out_pkg)? > MAX_MASTER_AGGREGATE_BYTES {
        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
            format!("merged subdocuments exceed {MAX_MASTER_AGGREGATE_BYTES} bytes"),
        )));
    }
    validate_package_invariants(&out_pkg)?;
    Ok(out_pkg)
}

pub(super) fn collect_citation_tag_from_instr(instr: &str, out: &mut BTreeSet<String>) {
    let mut cursor = 0usize;
    let Some(kw) = next_field_token(instr, &mut cursor) else {
        return;
    };
    if !kw.value.eq_ignore_ascii_case("CITATION") {
        return;
    }
    while let Some(tok) = next_field_token(instr, &mut cursor) {
        if !tok.quoted && tok.value.starts_with('\\') {
            if field_switch_takes_arg(&kw.value, &tok.value)
                && next_field_token(instr, &mut cursor).is_none()
            {
                break;
            }
            continue;
        }
        if !tok.value.is_empty() {
            out.insert(tok.value);
        }
        break;
    }
}

pub(super) fn scan_para_citations(
    elem: &OoxmlElement,
    stack: &mut Vec<(bool, String)>,
    out: &mut BTreeSet<String>,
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
                Some("begin") => stack.push((false, String::new())),
                Some("separate") => {
                    if let Some(top) = stack.last_mut() {
                        top.0 = true;
                    }
                }
                Some("end") => {
                    if let Some((_, buf)) = stack.pop() {
                        collect_citation_tag_from_instr(&buf, out);
                    }
                }
                _ => {}
            }
        } else if ce.kind == NodeKind::InstrText || ce.is_wml("instrText") {
            let txt = collect_elem_text(ce);
            if let Some((in_result, buf)) = stack.last_mut() {
                if !*in_result {
                    buf.push_str(&txt);
                }
            } else {
                collect_citation_tag_from_instr(&txt, out);
            }
        } else {
            scan_para_citations(ce, stack, out, depth + 1);
        }
    }
}

pub(super) fn collect_extracted_refs_from_elem(
    elem: &OoxmlElement,
    refs: &mut ExtractedRefs,
    depth: usize,
) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    if elem.is_wml("headerReference") || elem.is_wml("footerReference") {
        if let Some(rid) = elem.attr(&XmlNamespace::Rels, "id") {
            refs.hf_rids.insert(rid.to_owned());
        }
    } else {
        for attr in &elem.attributes {
            if attr.namespace == XmlNamespace::Rels
                || (attr.namespace == XmlNamespace::None
                    && attr.local_name.as_ref() == "relId"
                    && elem.local_name.as_ref() == "dataModelExt")
            {
                refs.body_rids.insert(attr.value.as_ref().to_owned());
            }
        }
    }

    if elem.is_wml("footnoteReference")
        && let Some(id) = elem.wml_attr("id")
    {
        refs.fn_ids.insert(id.to_owned());
    }
    if elem.is_wml("endnoteReference")
        && let Some(id) = elem.wml_attr("id")
    {
        refs.en_ids.insert(id.to_owned());
    }
    if (elem.kind == NodeKind::CommentRangeStart
        || elem.kind == NodeKind::CommentRangeEnd
        || elem.kind == NodeKind::CommentReference
        || elem.is_wml("commentRangeStart")
        || elem.is_wml("commentRangeEnd")
        || elem.is_wml("commentReference"))
        && let Some(id) = elem.wml_attr("id")
    {
        refs.comment_ids.insert(id.to_owned());
    }
    if elem.is_wml("numId")
        && let Some(val) = elem.wml_attr("val")
        && val != "0"
    {
        refs.num_ids.insert(val.to_owned());
    }
    if (elem.is_wml("pStyle") || elem.is_wml("rStyle") || elem.is_wml("tblStyle"))
        && let Some(val) = elem.wml_attr("val")
    {
        refs.style_ids.insert(val.to_owned());
    }
    if (elem.kind == NodeKind::FldSimple || elem.is_wml("fldSimple"))
        && let Some(instr) = elem.wml_attr("instr")
    {
        collect_citation_tag_from_instr(instr, &mut refs.bib_tags);
    }
    if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
        let mut stack = Vec::new();
        scan_para_citations(elem, &mut stack, &mut refs.bib_tags, 0);
    }

    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_extracted_refs_from_elem(ce, refs, depth + 1);
        }
    }
}

pub(super) fn collect_style_num_ids(
    master: &OoxmlPackage,
    style_ids: &BTreeSet<String>,
    num_ids: &mut BTreeSet<String>,
) {
    let Some(styles) = styles_part(master) else {
        return;
    };
    let mut by_id: BTreeMap<&str, &OoxmlElement> = BTreeMap::new();
    for child in &styles.root.children {
        if let Some(ce) = child.as_element()
            && ce.is_wml("style")
            && let Some(sid) = ce.wml_attr("styleId")
        {
            by_id.insert(sid, ce.as_ref());
        }
    }
    let mut visited = BTreeSet::new();
    let mut queue: Vec<String> = style_ids.iter().cloned().collect();
    while let Some(sid) = queue.pop() {
        if !visited.insert(sid.clone()) {
            continue;
        }
        let Some(style_elem) = by_id.get(sid.as_str()) else {
            continue;
        };
        let mut style_refs = ExtractedRefs::default();
        collect_extracted_refs_from_elem(style_elem, &mut style_refs, 0);
        num_ids.extend(style_refs.num_ids);
        for child in &style_elem.children {
            if let Some(ce) = child.as_element()
                && (ce.is_wml("basedOn") || ce.is_wml("next") || ce.is_wml("link"))
                && let Some(next_id) = ce.wml_attr("val")
            {
                queue.push(next_id.to_owned());
            }
        }
    }
}

pub(super) fn is_extract_stripped_rel_type(rel_type: &str) -> bool {
    is_payload_relationship_type(rel_type)
        || is_diagram_or_chart_rel_type(rel_type)
        || matches!(
            rel_type,
            REL_TYPE_HYPERLINK
                | REL_TYPE_HEADER
                | REL_TYPE_FOOTER
                | REL_TYPE_FOOTNOTES
                | REL_TYPE_ENDNOTES
                | REL_TYPE_COMMENTS
                | REL_TYPE_COMMENTS_EXTENDED
                | REL_TYPE_COMMENTS_IDS
                | REL_TYPE_COMMENTS_EXTENSIBLE
                | REL_TYPE_NUMBERING
                | REL_TYPE_SUBDOCUMENT
        )
}

pub(super) fn clean_cloned_base_subdoc(pkg: &mut OoxmlPackage) -> Result<bool, StoreError> {
    let main_id = pkg.main_part_id().clone();
    let mut had_bib = false;

    let bib_ns = XmlNamespace::from_uri(BIB_NS);
    let mut bib_custom_xml_parts = Vec::new();
    for (pid, part) in pkg.parts() {
        if part.root.namespace == bib_ns && part.root.local_name.as_ref() == "Sources" {
            had_bib = true;
            bib_custom_xml_parts.push(pid.clone());
        }
    }

    let stale_rels: Vec<(String, Option<PartId>)> = pkg
        .relationships()
        .for_owner(Some(&main_id))
        .iter()
        .filter(|r| is_extract_stripped_rel_type(&r.rel_type))
        .map(|r| {
            let target = (r.target_mode == TargetMode::Internal)
                .then(|| r.resolved_target.clone())
                .flatten();
            (r.id.clone(), target)
        })
        .collect();

    for (rid, _) in &stale_rels {
        remove_relationship(pkg, Some(&main_id), rid)?;
    }

    // Also drop sub-relationships and parts from previously linked content parts so stale
    // images, headers/footers, notes, comments, diagrams, charts, or numbering don't linger.
    let mut queue: Vec<PartId> = stale_rels
        .into_iter()
        .filter_map(|(_, target)| target)
        .collect();
    while let Some(part_id) = queue.pop() {
        if is_part_targeted(pkg, &part_id) {
            continue;
        }
        let child_rels: Vec<(String, Option<PartId>)> = pkg
            .relationships()
            .for_owner(Some(&part_id))
            .iter()
            .map(|r| {
                let target = (r.target_mode == TargetMode::Internal)
                    .then(|| r.resolved_target.clone())
                    .flatten();
                (r.id.clone(), target)
            })
            .collect();
        for (crid, ctarget) in child_rels {
            remove_relationship(pkg, Some(&part_id), &crid)?;
            if let Some(t) = ctarget {
                queue.push(t);
            }
        }
        let _ = remove_part(pkg, &part_id)?;
    }

    // Keep base customXml bibliography slot intact for overwrite/clear, or drop non-bib leftovers?
    // Non-bib customXml stays untouched because REL_TYPE_CUSTOM_XML wasn't stripped.
    let _ = bib_custom_xml_parts;
    Ok(had_bib)
}

pub(super) fn copy_theme_from_master(
    master: &OoxmlPackage,
    out_pkg: &mut OoxmlPackage,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<(), StoreError> {
    let master_main = master.main_part_id();
    let out_main = out_pkg.main_part_id().clone();
    let mut bookmarks = BookmarkAllocator::from_package(out_pkg);
    let empty_ctx = ChapterRemapCtx::default();
    for rel in master.relationships().for_owner(Some(master_main)) {
        if rel.rel_type == REL_TYPE_THEME && rel.target_mode == TargetMode::Internal {
            let _ = copy_nested_part_graph(
                out_pkg,
                master,
                &out_main,
                rel,
                0,
                &empty_ctx,
                &mut bookmarks,
                copied_parts,
                0,
            )?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn copy_selected_owner_relationships(
    out_pkg: &mut OoxmlPackage,
    src_pkg: &OoxmlPackage,
    src_owner: &PartId,
    out_owner: &PartId,
    selected_rids: &BTreeSet<String>,
    base_ctx: &ChapterRemapCtx,
    bookmarks: &mut BookmarkAllocator,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<BTreeMap<String, String>, StoreError> {
    let mut rid_map = BTreeMap::new();
    for rel in src_pkg.relationships().for_owner(Some(src_owner)) {
        if !selected_rids.contains(&rel.id) {
            continue;
        }
        if is_payload_relationship_type(&rel.rel_type) {
            if let Some(new_id) =
                copy_payload_relationship(out_pkg, src_pkg, out_owner, rel, 0, copied_parts)?
            {
                rid_map.insert(rel.id.clone(), new_id);
            }
        } else if rel.rel_type == REL_TYPE_HYPERLINK {
            if rel.target_mode == TargetMode::External {
                let new_id = add_relationship(
                    out_pkg,
                    Some(out_owner),
                    REL_TYPE_HYPERLINK,
                    &rel.raw_target,
                    TargetMode::External,
                )?;
                rid_map.insert(rel.id.clone(), new_id);
            }
        } else if is_diagram_or_chart_rel_type(&rel.rel_type)
            && let Some(new_id) = copy_nested_part_graph(
                out_pkg,
                src_pkg,
                out_owner,
                rel,
                0,
                base_ctx,
                bookmarks,
                copied_parts,
                0,
            )?
        {
            rid_map.insert(rel.id.clone(), new_id);
        }
    }
    Ok(rid_map)
}

pub(super) fn allocate_clean_hf_part_id(
    pkg: &OoxmlPackage,
    is_header: bool,
) -> Result<PartId, StoreError> {
    let stem = if is_header { "header" } else { "footer" };
    let mut seq = 1usize;
    loop {
        let cand = PartId::new(format!("word/{stem}{seq}.xml"))?;
        if !part_name_exists(pkg, &cand) {
            return Ok(cand);
        }
        seq = seq.saturating_add(1);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn extract_hf_parts_from_master(
    master: &OoxmlPackage,
    out_pkg: &mut OoxmlPackage,
    hf_rids: &BTreeSet<String>,
    global_refs: &mut ExtractedRefs,
    bookmarks: &mut BookmarkAllocator,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<BTreeMap<String, String>, StoreError> {
    let mut rid_map = BTreeMap::new();
    let master_main = master.main_part_id();
    let out_main = out_pkg.main_part_id().clone();
    let mut copied_hf_by_src: BTreeMap<String, PartId> = BTreeMap::new();

    for rel in master.relationships().for_owner(Some(master_main)) {
        if !hf_rids.contains(&rel.id)
            || (rel.rel_type != REL_TYPE_HEADER && rel.rel_type != REL_TYPE_FOOTER)
            || rel.target_mode != TargetMode::Internal
        {
            continue;
        }
        let Some(src_part_id) = &rel.resolved_target else {
            continue;
        };
        let Some(src_part) = master.part(src_part_id) else {
            continue;
        };
        let src_key = part_name_key(src_part_id.as_str());
        let dest_id = if let Some(existing) = copied_hf_by_src.get(&src_key) {
            existing.clone()
        } else {
            let is_header = rel.rel_type == REL_TYPE_HEADER;
            let allocated = allocate_clean_hf_part_id(out_pkg, is_header)?;
            copied_hf_by_src.insert(src_key, allocated.clone());

            let expected_ct = if is_header {
                CONTENT_TYPE_HEADER
            } else {
                CONTENT_TYPE_FOOTER
            };
            let mut dest_part = OoxmlPart {
                part_id: allocated.clone(),
                content_type: expected_ct.to_owned(),
                root: Arc::clone(&src_part.root),
            };
            ensure_part(out_pkg, dest_part.clone())?;

            let mut hf_refs = ExtractedRefs::default();
            collect_extracted_refs_from_elem(&src_part.root, &mut hf_refs, 0);
            global_refs.num_ids.extend(hf_refs.num_ids);
            global_refs.style_ids.extend(hf_refs.style_ids);
            global_refs.comment_ids.extend(hf_refs.comment_ids);
            global_refs.bib_tags.extend(hf_refs.bib_tags);

            let empty_ctx = ChapterRemapCtx::default();
            let hf_rid_map = copy_selected_owner_relationships(
                out_pkg,
                master,
                src_part_id,
                &allocated,
                &hf_refs.body_rids,
                &empty_ctx,
                bookmarks,
                copied_parts,
            )?;
            if !hf_rid_map.is_empty() {
                let hf_ctx = ChapterRemapCtx {
                    rid_map: hf_rid_map,
                    ..ChapterRemapCtx::default()
                };
                let builder = WmlBuilder::for_part(&dest_part);
                let mut alloc = NodeIdAllocator::from_part(&dest_part);
                dest_part.root =
                    remap_cloned_element(&dest_part.root, &hf_ctx, &builder, &mut alloc, 0);
                ensure_part(out_pkg, dest_part)?;
            }
            allocated
        };

        let rel_target = rel_target_from_owner(&out_main, &dest_id);
        let new_id = add_relationship(
            out_pkg,
            Some(&out_main),
            &rel.rel_type,
            &rel_target,
            TargetMode::Internal,
        )?;
        rid_map.insert(rel.id.clone(), new_id);
    }
    Ok(rid_map)
}

pub(super) fn extract_notes_from_master(
    master: &OoxmlPackage,
    out_pkg: &mut OoxmlPackage,
    note_kind: NoteKind,
    note_ids: &BTreeSet<String>,
    global_refs: &mut ExtractedRefs,
    bookmarks: &mut BookmarkAllocator,
    copied_parts: &mut BTreeMap<String, PartId>,
) -> Result<(), StoreError> {
    if note_ids.is_empty() {
        return Ok(());
    }
    let Some(src_notes_id) = resolve_notes_part_id(master, note_kind) else {
        return Ok(());
    };
    let Some(src_notes_part) = master.part(&src_notes_id) else {
        return Ok(());
    };
    let selected_notes: Vec<&Arc<OoxmlElement>> = src_notes_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| {
            e.kind == NodeKind::Note && e.wml_attr("id").is_some_and(|id| note_ids.contains(id))
        })
        .collect();
    if selected_notes.is_empty() {
        return Ok(());
    }

    let mut note_refs = ExtractedRefs::default();
    for note in &selected_notes {
        collect_extracted_refs_from_elem(note, &mut note_refs, 0);
    }
    global_refs.num_ids.extend(note_refs.num_ids);
    global_refs.style_ids.extend(note_refs.style_ids);
    global_refs.comment_ids.extend(note_refs.comment_ids);
    global_refs.bib_tags.extend(note_refs.bib_tags);

    let mut touched = Vec::new();
    let mut out_notes_part = ensure_notes_part_with_separators(out_pkg, note_kind, &mut touched)
        .map_err(map_rej_to_store_err)?;
    let (_, extra_bindings) = merge_root_bindings(
        &mut out_notes_part,
        src_notes_part.root.namespace_bindings(),
    );
    let empty_ctx = ChapterRemapCtx::default();
    let note_rid_map = copy_selected_owner_relationships(
        out_pkg,
        master,
        &src_notes_id,
        &out_notes_part.part_id,
        &note_refs.body_rids,
        &empty_ctx,
        bookmarks,
        copied_parts,
    )?;
    let note_ctx = ChapterRemapCtx {
        rid_map: note_rid_map,
        ..ChapterRemapCtx::default()
    };
    let builder = WmlBuilder::for_part(&out_notes_part);
    let mut alloc = NodeIdAllocator::from_part(&out_notes_part);
    let mut next_children = out_notes_part.root.children.to_vec();
    for note in selected_notes {
        let remapped = remap_cloned_element(note, &note_ctx, &builder, &mut alloc, 0);
        let with_bindings = attach_missing_bindings(remapped, &extra_bindings);
        next_children.push(OoxmlNode::Element(with_bindings));
    }
    out_notes_part.root = out_notes_part.root.with_children(next_children);
    ensure_part(out_pkg, out_notes_part)?;
    Ok(())
}

pub(super) fn collect_elem_para_ids(elem: &OoxmlElement, out: &mut BTreeSet<String>, depth: usize) {
    if depth > MAX_WALK_DEPTH {
        return;
    }
    for attr in &elem.attributes {
        if attr.local_name.as_ref() == "paraId" {
            out.insert(attr.value.to_ascii_uppercase());
        }
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_elem_para_ids(ce, out, depth + 1);
        }
    }
}

pub(super) fn attr_upper_by_local(elem: &OoxmlElement, local: &str) -> Option<String> {
    elem.attributes
        .iter()
        .find(|a| a.local_name.as_ref() == local && !a.value.is_empty())
        .map(|a| a.value.to_ascii_uppercase())
}
