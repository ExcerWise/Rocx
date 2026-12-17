use super::{
    Arc, CT_SECTPR_SEQUENCE, ElementMeta, HashSet, HeaderFooterKind, HeaderFooterType,
    LifecycleSummary, NamespaceBinding, NodeId, NodeIdAllocator, NodeKind, OoxmlAttribute,
    OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId, PartIndex, PrefixTag, REL_TYPE_IMAGE,
    SectionLocation, StoreError, StoreRejection, StoryScope, TargetMode, WmlBuilder, XmlNamespace,
    add_relationship, add_relationship_preserving_id, ancestor_sdt_lock, body_sect_pr,
    clone_subtree_fresh_ids, collect_mid_body_section_owners, ensure_part, find_body,
    find_element_indexed, find_ppr, part_name_key, rels_part_for, remove_part, remove_relationship,
    replace_element_in_part, subtree_has_revision_markup, update_paragraph_with_ppr_children,
    upsert_sect_child, upsert_settings_element,
};

pub(super) fn dotted_placeholder_pattern(ilvl: u8) -> String {
    let mut out = String::new();
    for i in 0..=ilvl {
        if i > 0 {
            out.push('.');
        }
        out.push('%');
        out.push(char::from(b'1' + i));
    }
    out
}

pub(super) fn map_store_err(err: StoreError) -> StoreRejection {
    match err {
        StoreError::TreeInvariant { code, .. } => StoreRejection::TreeInvariant(code),
        StoreError::PackageInvariant { code, .. } => StoreRejection::PackageInvariant(code),
        other => StoreRejection::InvalidOperation(other.to_string()),
    }
}

pub(crate) fn push_unique_part(list: &mut Vec<PartId>, part_id: PartId) {
    if !list.contains(&part_id) {
        list.push(part_id);
    }
}

pub(super) fn collect_sections(
    main_part: &OoxmlPart,
) -> Result<Vec<SectionLocation>, StoreRejection> {
    let body = find_body(main_part)?;
    let mut sections: Vec<SectionLocation> = collect_mid_body_section_owners(main_part)
        .into_iter()
        .map(|(paragraph_id, sect)| SectionLocation::MidBodyParagraph { paragraph_id, sect })
        .collect();
    sections.push(SectionLocation::BodyTrailing {
        sect: body_sect_pr(body).cloned(),
    });
    Ok(sections)
}

pub(super) fn default_sect_pr(
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let pg_sz = builder.generic_wml(
        alloc.alloc(),
        "pgSz",
        vec![builder.attr("w", "12240"), builder.attr("h", "15840")],
        Vec::new(),
    );
    let pg_mar = builder.generic_wml(
        alloc.alloc(),
        "pgMar",
        vec![
            builder.attr("top", "1440"),
            builder.attr("right", "1440"),
            builder.attr("bottom", "1440"),
            builder.attr("left", "1440"),
            builder.attr("header", "720"),
            builder.attr("footer", "720"),
            builder.attr("gutter", "0"),
        ],
        Vec::new(),
    );
    builder.generic_wml(
        alloc.alloc(),
        "sectPr",
        Vec::new(),
        vec![OoxmlNode::Element(pg_sz), OoxmlNode::Element(pg_mar)],
    )
}

pub(super) fn sect_schema_rank(elem: &OoxmlElement) -> usize {
    if elem.namespace != XmlNamespace::Wml {
        return CT_SECTPR_SEQUENCE.len();
    }
    CT_SECTPR_SEQUENCE
        .iter()
        .position(|&name| name == elem.local_name.as_ref())
        .unwrap_or(CT_SECTPR_SEQUENCE.len())
}

pub(super) fn insert_sect_child_ordered(
    sect_children: &mut Vec<OoxmlNode>,
    new_elem: Arc<OoxmlElement>,
) {
    let target_rank = sect_schema_rank(&new_elem);
    let pos = sect_children
        .iter()
        .position(|c| {
            c.as_element()
                .is_some_and(|ce| sect_schema_rank(ce) > target_rank)
        })
        .unwrap_or(sect_children.len());
    sect_children.insert(pos, OoxmlNode::Element(new_elem));
}

pub(super) fn update_section_at(
    main_part: &OoxmlPart,
    section_index: usize,
    mutate: impl FnOnce(
        Option<&Arc<OoxmlElement>>,
        &WmlBuilder,
        &mut NodeIdAllocator,
    ) -> Result<Arc<OoxmlElement>, StoreRejection>,
) -> Result<(OoxmlPart, NodeId), StoreRejection> {
    let sections = collect_sections(main_part)?;
    let loc = sections
        .get(section_index)
        .ok_or(StoreRejection::OutOfBounds)?
        .clone();
    if let Some(sect) = loc.sect()
        && subtree_has_revision_markup(sect)
    {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }

    let index = PartIndex::build(main_part);
    let builder = WmlBuilder::for_part(main_part);
    let mut alloc = NodeIdAllocator::from_part(main_part);

    if let SectionLocation::MidBodyParagraph { paragraph_id, .. } = &loc
        && ancestor_sdt_lock(main_part, &index, *paragraph_id).content_locked
    {
        return Err(StoreRejection::ContentControlLocked);
    }

    let next_sect = mutate(loc.sect(), &builder, &mut alloc)?;
    let sect_id = next_sect.id;

    let updated_part = match loc {
        SectionLocation::MidBodyParagraph { paragraph_id, .. } => {
            let para = find_element_indexed(main_part, &index, paragraph_id)
                .ok_or(StoreRejection::NodeNotFound)?
                .clone();
            let mut next_ppr: Vec<OoxmlNode> = find_ppr(&para)
                .map_or(&[][..], |(_, p)| &p.children)
                .iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("sectPr")))
                .cloned()
                .collect();
            next_ppr.push(OoxmlNode::Element(next_sect));
            let updated_para =
                update_paragraph_with_ppr_children(&para, next_ppr, &builder, &mut alloc);
            replace_element_in_part(main_part, &index, paragraph_id, updated_para)?
        }
        SectionLocation::BodyTrailing { .. } => {
            let body = find_body(main_part)?.clone();
            let mut next_body_children: Vec<OoxmlNode> = body
                .children
                .iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("sectPr")))
                .cloned()
                .collect();
            next_body_children.push(OoxmlNode::Element(next_sect));
            let updated_body = body.with_children(next_body_children);
            replace_element_in_part(main_part, &index, body.id, updated_body)?
        }
    };

    Ok((updated_part, sect_id))
}

pub(super) fn find_hf_ref(
    sect: &OoxmlElement,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
) -> Option<&Arc<OoxmlElement>> {
    let ref_local = kind.ref_local();
    let expected_type = hf_type.as_wml_str();
    sect.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(ref_local) && e.wml_attr("type").unwrap_or("default") == expected_type)
}

pub(super) fn collect_all_hf_rel_ids(main_part: &OoxmlPart) -> HashSet<String> {
    let mut ids = HashSet::new();
    if let Ok(sections) = collect_sections(main_part) {
        for loc in sections {
            if let Some(sect) = loc.sect() {
                for child in &sect.children {
                    if let Some(ce) = child.as_element()
                        && (ce.is_wml("headerReference") || ce.is_wml("footerReference"))
                        && let Some(rid) = ce.attr(&XmlNamespace::Rels, "id")
                    {
                        ids.insert(rid.to_owned());
                    }
                }
            }
        }
    }
    ids
}

pub(crate) fn part_exists_case_insensitive(pkg: &OoxmlPackage, candidate: &str) -> bool {
    let key = part_name_key(candidate);
    pkg.parts().keys().any(|k| part_name_key(k.as_str()) == key)
        || pkg
            .raw_parts()
            .keys()
            .any(|k| part_name_key(k.as_str()) == key)
}

pub(super) fn allocate_hf_part_id(
    pkg: &OoxmlPackage,
    kind: HeaderFooterKind,
) -> Result<PartId, StoreRejection> {
    let stem = kind.part_stem();
    for idx in 1u32..10_000 {
        let name = format!("word/{stem}{idx}.xml");
        if !part_exists_case_insensitive(pkg, &name) {
            return PartId::new(name).map_err(|e| StoreRejection::InvalidOperation(e.to_string()));
        }
    }
    Err(StoreRejection::InvalidOperation(
        "exhausted header/footer part names".to_owned(),
    ))
}

pub(super) fn build_empty_hf_part(part_id: PartId, kind: HeaderFooterKind) -> OoxmlPart {
    let mut alloc = NodeIdAllocator::new();
    let p_id = alloc.alloc();
    let root_id = alloc.alloc();
    let p = Arc::new(OoxmlElement {
        id: p_id,
        kind: NodeKind::Paragraph,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("p"),
        meta: None,
        attributes: Box::new([]),
        children: Box::new([]),
    });
    let root = Arc::new(OoxmlElement {
        id: root_id,
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from(kind.root_local()),
        meta: ElementMeta::from_parts(
            None,
            Arc::from(vec![NamespaceBinding {
                prefix: "w".to_owned(),
                namespace: XmlNamespace::Wml,
            }]),
        ),
        attributes: Box::new([]),
        children: Box::new([OoxmlNode::Element(p)]),
    });
    OoxmlPart {
        part_id,
        content_type: kind.content_type().to_owned(),
        root,
    }
}

pub(super) fn build_hf_reference_elem(
    main_part: &OoxmlPart,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
    rel_id: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let has_r = main_part
        .root
        .namespace_bindings()
        .iter()
        .any(|b| b.prefix == "r" && b.namespace == XmlNamespace::Rels);
    let r_prefix: Arc<str> = main_part
        .root
        .namespace_bindings()
        .iter()
        .find(|b| !b.prefix.is_empty() && b.namespace == XmlNamespace::Rels)
        .map_or_else(|| Arc::from("r"), |b| Arc::from(b.prefix.as_str()));

    let mut bindings = Vec::new();
    if builder.needs_wml_binding {
        bindings.push(NamespaceBinding {
            prefix: "w".to_owned(),
            namespace: XmlNamespace::Wml,
        });
    }
    if !has_r && r_prefix.as_ref() == "r" {
        bindings.push(NamespaceBinding {
            prefix: "r".to_owned(),
            namespace: XmlNamespace::Rels,
        });
    }
    let attrs = vec![
        builder.attr("type", hf_type.as_wml_str()),
        OoxmlAttribute::new(XmlNamespace::Rels, "id", Some(r_prefix), rel_id),
    ];
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: builder.prefix_tag,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from(kind.ref_local()),
        meta: ElementMeta::from_parts(builder.custom_prefix.clone(), Arc::from(bindings)),
        attributes: attrs.into_boxed_slice(),
        children: Box::new([]),
    })
}

pub(super) fn relative_from_word_dir(part_id: &PartId) -> String {
    part_id
        .as_str()
        .strip_prefix("word/")
        .map_or_else(|| format!("/{}", part_id.as_str()), str::to_owned)
}

pub(crate) fn is_part_targeted_by_any_rel(pkg: &OoxmlPackage, target: &PartId) -> bool {
    let target_key = part_name_key(target.as_str());
    pkg.relationships().all().any(|rel| {
        rel.target_mode == TargetMode::Internal
            && rel
                .resolved_target
                .as_ref()
                .is_some_and(|t| part_name_key(t.as_str()) == target_key)
    })
}

pub(super) fn gc_unreferenced_hf_part(
    pkg: &mut OoxmlPackage,
    removed_rid: &str,
    touched_parts: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    let main_id = pkg.main_part_id().clone();
    let still_referenced = collect_all_hf_rel_ids(pkg.main_part()).contains(removed_rid);
    if still_referenced {
        return Ok(());
    }

    let target_part = pkg
        .relationships()
        .find_by_id(Some(&main_id), removed_rid)
        .and_then(|r| (r.target_mode == TargetMode::Internal).then(|| r.resolved_target.clone()))
        .flatten();

    if remove_relationship(pkg, Some(&main_id), removed_rid)
        .map_err(map_store_err)?
        .is_some()
        && let Ok(doc_rels) = rels_part_for(Some(&main_id))
    {
        push_unique_part(touched_parts, doc_rels);
    }

    if let Some(hf_part_id) = target_part
        && !is_part_targeted_by_any_rel(pkg, &hf_part_id)
    {
        let child_targets: Vec<PartId> = pkg
            .relationships()
            .for_owner(Some(&hf_part_id))
            .iter()
            .filter_map(|r| {
                (r.target_mode == TargetMode::Internal && r.rel_type == REL_TYPE_IMAGE)
                    .then(|| r.resolved_target.clone())
                    .flatten()
            })
            .collect();

        if let Ok(hf_rels_id) = rels_part_for(Some(&hf_part_id))
            && pkg.part(&hf_rels_id).is_some()
        {
            push_unique_part(touched_parts, hf_rels_id);
        }
        if remove_part(pkg, &hf_part_id).map_err(map_store_err)? {
            push_unique_part(touched_parts, hf_part_id);
        }
        for media_id in child_targets {
            if !is_part_targeted_by_any_rel(pkg, &media_id)
                && remove_part(pkg, &media_id).map_err(map_store_err)?
            {
                push_unique_part(touched_parts, media_id);
            }
        }
    }
    Ok(())
}

pub(super) fn apply_create_hf(
    pkg: &mut OoxmlPackage,
    section_index: usize,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
) -> Result<LifecycleSummary, StoreRejection> {
    let main_id = pkg.main_part_id().clone();
    let sections = collect_sections(pkg.main_part())?;
    let loc = sections
        .get(section_index)
        .ok_or(StoreRejection::OutOfBounds)?;
    if let Some(sect) = loc.sect()
        && find_hf_ref(sect, kind, hf_type).is_some()
    {
        return Err(StoreRejection::InvalidOperation(format!(
            "{:?} ({}) already exists on section {section_index}",
            kind,
            hf_type.as_wml_str()
        )));
    }

    let hf_part_id = allocate_hf_part_id(pkg, kind)?;
    let hf_part = build_empty_hf_part(hf_part_id.clone(), kind);
    ensure_part(pkg, hf_part).map_err(map_store_err)?;

    let rel_target = relative_from_word_dir(&hf_part_id);
    let rel_id = add_relationship(
        pkg,
        Some(&main_id),
        kind.rel_type(),
        &rel_target,
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;

    let main_snapshot = pkg.main_part().clone();
    let (updated_main, sect_id) =
        update_section_at(&main_snapshot, section_index, |sect, builder, alloc| {
            let base = match sect {
                Some(s) => Arc::clone(s),
                None => default_sect_pr(builder, alloc),
            };
            let mut children = base.children.to_vec();
            let ref_elem =
                build_hf_reference_elem(&main_snapshot, kind, hf_type, &rel_id, builder, alloc);
            insert_sect_child_ordered(&mut children, ref_elem);
            Ok(base.with_children(children))
        })?;
    ensure_part(pkg, updated_main).map_err(map_store_err)?;

    let mut touched = vec![main_id.clone(), hf_part_id];
    if let Ok(doc_rels) = rels_part_for(Some(&main_id)) {
        push_unique_part(&mut touched, doc_rels);
    }

    Ok(LifecycleSummary {
        story: StoryScope::HeaderFooter { rel_id },
        dirty_nodes: vec![sect_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

pub(super) fn apply_delete_hf(
    pkg: &mut OoxmlPackage,
    section_index: usize,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
) -> Result<LifecycleSummary, StoreRejection> {
    let main_id = pkg.main_part_id().clone();
    let main_snapshot = pkg.main_part().clone();
    let mut removed_rid: Option<String> = None;

    let (updated_main, sect_id) =
        update_section_at(&main_snapshot, section_index, |sect, _, _| {
            let existing = sect.ok_or(StoreRejection::NodeNotFound)?;
            let target_ref =
                find_hf_ref(existing, kind, hf_type).ok_or(StoreRejection::NodeNotFound)?;
            removed_rid = target_ref
                .attr(&XmlNamespace::Rels, "id")
                .map(str::to_owned);
            let next_children: Vec<OoxmlNode> = existing
                .children
                .iter()
                .filter(|c| c.as_element().is_none_or(|e| e.id != target_ref.id))
                .cloned()
                .collect();
            Ok(existing.with_children(next_children))
        })?;
    ensure_part(pkg, updated_main).map_err(map_store_err)?;

    let mut touched = vec![main_id];
    if let Some(ref rid) = removed_rid {
        gc_unreferenced_hf_part(pkg, rid, &mut touched)?;
    }

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: vec![sect_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

pub(super) fn apply_link_to_previous(
    pkg: &mut OoxmlPackage,
    section_index: usize,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
) -> Result<LifecycleSummary, StoreRejection> {
    if section_index == 0 {
        return Err(StoreRejection::InvalidOperation(
            "section 0 has no previous section".to_owned(),
        ));
    }
    let sections = collect_sections(pkg.main_part())?;
    let loc = sections
        .get(section_index)
        .ok_or(StoreRejection::OutOfBounds)?;
    let has_own_ref = loc
        .sect()
        .is_some_and(|s| find_hf_ref(s, kind, hf_type).is_some());
    if !has_own_ref {
        return Ok(LifecycleSummary {
            story: StoryScope::Body,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }
    apply_delete_hf(pkg, section_index, kind, hf_type)
}

pub(super) fn clone_hf_part_for_unlink(
    pkg: &mut OoxmlPackage,
    source_part_id: &PartId,
    new_part_id: PartId,
    touched_parts: &mut Vec<PartId>,
) -> Result<(), StoreRejection> {
    let source = pkg
        .part(source_part_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut alloc = NodeIdAllocator::new();
    let new_root = clone_subtree_fresh_ids(&source.root, &mut alloc);
    let cloned_part = OoxmlPart {
        part_id: new_part_id.clone(),
        content_type: source.content_type,
        root: new_root,
    };
    ensure_part(pkg, cloned_part).map_err(map_store_err)?;

    let source_rels = pkg.relationships().for_owner(Some(source_part_id)).to_vec();
    if !source_rels.is_empty() {
        for rel in source_rels {
            let _ = add_relationship_preserving_id(
                pkg,
                Some(&new_part_id),
                &rel.id,
                &rel.rel_type,
                &rel.raw_target,
                rel.target_mode,
            )
            .map_err(map_store_err)?;
        }
        if let Ok(new_rels_id) = rels_part_for(Some(&new_part_id)) {
            push_unique_part(touched_parts, new_rels_id);
        }
    }
    Ok(())
}

pub(super) fn apply_unlink_from_previous(
    pkg: &mut OoxmlPackage,
    section_index: usize,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
) -> Result<LifecycleSummary, StoreRejection> {
    if section_index == 0 {
        return Err(StoreRejection::InvalidOperation(
            "section 0 has no previous section".to_owned(),
        ));
    }
    let main_id = pkg.main_part_id().clone();
    let sections = collect_sections(pkg.main_part())?;
    let cur_loc = sections
        .get(section_index)
        .ok_or(StoreRejection::OutOfBounds)?;

    let own_ref_rid = cur_loc
        .sect()
        .and_then(|s| find_hf_ref(s, kind, hf_type))
        .and_then(|r| r.attr(&XmlNamespace::Rels, "id"))
        .map(str::to_owned);

    let shared_with_other = own_ref_rid.as_ref().is_some_and(|rid| {
        sections.iter().enumerate().any(|(idx, s)| {
            idx != section_index
                && s.sect().is_some_and(|e| {
                    find_hf_ref(e, kind, hf_type).and_then(|r| r.attr(&XmlNamespace::Rels, "id"))
                        == Some(rid.as_str())
                })
        })
    });
    if own_ref_rid.is_some() && !shared_with_other {
        return Ok(LifecycleSummary {
            story: StoryScope::HeaderFooter {
                rel_id: own_ref_rid.unwrap_or_default(),
            },
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }

    let source_rid = own_ref_rid.clone().or_else(|| {
        (0..section_index).rev().find_map(|idx| {
            sections[idx]
                .sect()
                .and_then(|s| find_hf_ref(s, kind, hf_type))
                .and_then(|r| r.attr(&XmlNamespace::Rels, "id"))
                .map(str::to_owned)
        })
    });

    let source_part_id = source_rid
        .as_deref()
        .and_then(|rid| pkg.relationships().find_by_id(Some(&main_id), rid))
        .and_then(|r| (r.target_mode == TargetMode::Internal).then(|| r.resolved_target.clone()))
        .flatten();

    let new_part_id = allocate_hf_part_id(pkg, kind)?;
    let mut touched = vec![main_id.clone(), new_part_id.clone()];
    match source_part_id {
        Some(ref src_id) => {
            clone_hf_part_for_unlink(pkg, src_id, new_part_id.clone(), &mut touched)?
        }
        None => {
            let empty = build_empty_hf_part(new_part_id.clone(), kind);
            ensure_part(pkg, empty).map_err(map_store_err)?;
        }
    }

    let rel_target = relative_from_word_dir(&new_part_id);
    let new_rid = add_relationship(
        pkg,
        Some(&main_id),
        kind.rel_type(),
        &rel_target,
        TargetMode::Internal,
    )
    .map_err(map_store_err)?;

    let main_snapshot = pkg.main_part().clone();
    let expected_type = hf_type.as_wml_str();
    let (updated_main, sect_id) =
        update_section_at(&main_snapshot, section_index, |sect, builder, alloc| {
            let base = match sect {
                Some(s) => Arc::clone(s),
                None => default_sect_pr(builder, alloc),
            };
            let mut children: Vec<OoxmlNode> = base
                .children
                .iter()
                .filter(|c| {
                    c.as_element().is_none_or(|e| {
                        !(e.is_wml(kind.ref_local())
                            && e.wml_attr("type").unwrap_or("default") == expected_type)
                    })
                })
                .cloned()
                .collect();
            let ref_elem =
                build_hf_reference_elem(&main_snapshot, kind, hf_type, &new_rid, builder, alloc);
            insert_sect_child_ordered(&mut children, ref_elem);
            Ok(base.with_children(children))
        })?;
    ensure_part(pkg, updated_main).map_err(map_store_err)?;

    if let Ok(doc_rels) = rels_part_for(Some(&main_id)) {
        push_unique_part(&mut touched, doc_rels);
    }

    Ok(LifecycleSummary {
        story: StoryScope::HeaderFooter { rel_id: new_rid },
        dirty_nodes: vec![sect_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

pub(super) fn wml_flag_element(local_name: &str) -> OoxmlElement {
    OoxmlElement {
        id: NodeId(1),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from(local_name),
        meta: None,
        attributes: Box::new([]),
        children: Box::new([]),
    }
}

pub(super) fn apply_set_section_furniture_options(
    pkg: &mut OoxmlPackage,
    even_and_odd_headers: Option<bool>,
    different_first_page: Option<bool>,
    section_index: Option<usize>,
) -> Result<LifecycleSummary, StoreRejection> {
    let mut touched = Vec::new();
    let mut dirty = Vec::new();

    if let Some(first_pg) = different_first_page {
        let total = collect_sections(pkg.main_part())?.len();
        let targets: Vec<usize> = match section_index {
            Some(idx) => {
                if idx >= total {
                    return Err(StoreRejection::OutOfBounds);
                }
                vec![idx]
            }
            None => (0..total).collect(),
        };

        for idx in targets {
            let main_snapshot = pkg.main_part().clone();
            let (updated_main, sect_id) =
                update_section_at(&main_snapshot, idx, |sect, builder, alloc| {
                    let base = match sect {
                        Some(s) => Arc::clone(s),
                        None => default_sect_pr(builder, alloc),
                    };
                    let mut children: Vec<OoxmlNode> = base
                        .children
                        .iter()
                        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("titlePg")))
                        .cloned()
                        .collect();
                    if first_pg {
                        let tp =
                            builder.generic_wml(alloc.alloc(), "titlePg", Vec::new(), Vec::new());
                        upsert_sect_child(&mut children, "titlePg", tp);
                    }
                    Ok(base.with_children(children))
                })?;
            ensure_part(pkg, updated_main).map_err(map_store_err)?;
            dirty.push(sect_id);
        }
        push_unique_part(&mut touched, pkg.main_part_id().clone());
    } else if let Some(idx) = section_index {
        let total = collect_sections(pkg.main_part())?.len();
        if idx >= total {
            return Err(StoreRejection::OutOfBounds);
        }
    }

    if let Some(even_odd) = even_and_odd_headers {
        let elem = even_odd.then(|| wml_flag_element("evenAndOddHeaders"));
        let outcome =
            upsert_settings_element(pkg, "evenAndOddHeaders", elem).map_err(map_store_err)?;
        if let Some(sp) = outcome.settings_part_id {
            push_unique_part(&mut touched, sp);
        }
        if let Some(rp) = outcome.rels_part_id {
            push_unique_part(&mut touched, rp);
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
