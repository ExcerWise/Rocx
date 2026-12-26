use super::{
    Arc, BTreeMap, CONTENT_TYPE_ACTIVEX_BIN, CONTENT_TYPE_ACTIVEX_XML,
    CONTENT_TYPE_DIGITAL_SIGNATURE_CERTIFICATE, CONTENT_TYPE_DIGITAL_SIGNATURE_ORIGIN,
    CONTENT_TYPE_DIGITAL_SIGNATURE_XML, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS,
    CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, CONTENT_TYPE_VBA_DATA, CONTENT_TYPE_VBA_PROJECT,
    CT_SETTINGS_SEQUENCE, ContentTypeIndex, ElementMeta, HashSet, MAX_PACKAGE_RELATIONSHIPS,
    NamespaceBinding, NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart,
    PackageInvariantCode, PackageKind, PartId, PrefixTag, REL_TYPE_ACTIVEX_CONTROL_BINARY,
    REL_TYPE_CONTROL, REL_TYPE_DIGITAL_SIGNATURE, REL_TYPE_DIGITAL_SIGNATURE_CERTIFICATE,
    REL_TYPE_DIGITAL_SIGNATURE_ORIGIN, REL_TYPE_NUMBERING, REL_TYPE_SETTINGS, REL_TYPE_STYLES,
    REL_TYPE_VBA_DATA, REL_TYPE_VBA_PROJECT, REL_TYPE_VBA_PROJECT_SIGNATURE, Relationship,
    StoreError, TargetMode, XmlNamespace, allocate_relationship_id, append_relationship_node,
    empty_rels_part, ensure_part, find_part_key_case_insensitive, find_raw_key_case_insensitive,
    is_rels_part_id, is_valid_xml_text, is_xml_ncname, part_name_key, pkg_err, rels_part_for,
    remove_part, remove_relationship_nodes, resolve_internal_target, sync_content_types_bytes,
};

/// Appends a new OPC relationship under `owner` (or `_rels/.rels`) and returns the minted `rId`.
pub fn add_relationship(
    pkg: &mut OoxmlPackage,
    owner: Option<&PartId>,
    rel_type: &str,
    target: &str,
    target_mode: TargetMode,
) -> Result<String, StoreError> {
    add_relationship_inner(pkg, owner, None, rel_type, target, target_mode)
}

/// Appends an OPC relationship under `owner` while preserving an explicit relationship `Id`.
pub(crate) fn add_relationship_preserving_id(
    pkg: &mut OoxmlPackage,
    owner: Option<&PartId>,
    explicit_id: &str,
    rel_type: &str,
    target: &str,
    target_mode: TargetMode,
) -> Result<String, StoreError> {
    add_relationship_inner(pkg, owner, Some(explicit_id), rel_type, target, target_mode)
}

pub(super) fn add_relationship_inner(
    pkg: &mut OoxmlPackage,
    owner: Option<&PartId>,
    explicit_id: Option<&str>,
    rel_type: &str,
    target: &str,
    target_mode: TargetMode,
) -> Result<String, StoreError> {
    if rel_type.is_empty() || !is_valid_xml_text(rel_type) || !is_valid_xml_text(target) {
        return Err(pkg_err(
            PackageInvariantCode::InvalidRelationship,
            "invalid relationship Type or Target".to_owned(),
        ));
    }
    if let Some(id) = explicit_id
        && (id.is_empty() || !is_valid_xml_text(id) || !is_xml_ncname(id))
    {
        return Err(pkg_err(
            PackageInvariantCode::InvalidRelationship,
            format!("invalid explicit relationship Id `{id}`"),
        ));
    }
    if let Some(o) = owner {
        let key = part_name_key(o.as_str());
        let exists = find_part_key_case_insensitive(&pkg.parts, &key).is_some()
            || find_raw_key_case_insensitive(&pkg.raw_parts, &key).is_some();
        if !exists {
            return Err(pkg_err(
                PackageInvariantCode::MissingRelsOwner,
                format!("relationship owner `{}` does not exist", o.as_str()),
            ));
        }
    }

    let resolved_target = match target_mode {
        TargetMode::Internal => Some(resolve_internal_target(owner, target)?),
        TargetMode::External => None,
    };

    let rels_id = rels_part_for(owner)?;
    let rels_key = part_name_key(rels_id.as_str());
    if find_raw_key_case_insensitive(&pkg.raw_parts, &rels_key).is_some() {
        return Err(pkg_err(
            PackageInvariantCode::InvalidContentType,
            format!(
                "relationships part `{}` is held as raw bytes",
                rels_id.as_str()
            ),
        ));
    }

    let mut next_ct = (*pkg.content_types).clone();
    let changed_ct = if next_ct.resolve(rels_id.as_str()) == Some(CONTENT_TYPE_RELS) {
        false
    } else if !next_ct.resolved_defaults().contains_key("rels") {
        next_ct.upsert_default("rels", CONTENT_TYPE_RELS)?
    } else {
        next_ct.upsert_override(&rels_id, CONTENT_TYPE_RELS)?
    };
    let next_ct_xml = if changed_ct {
        sync_content_types_bytes(&pkg.content_types_xml, &next_ct)?
    } else {
        (*pkg.content_types_xml).clone()
    };

    let (actual_rels_id, existing_rels_part) =
        if let Some(id) = find_part_key_case_insensitive(&pkg.parts, &rels_key) {
            let p = pkg.parts.get(&id).expect("located key exists").clone();
            (id, p)
        } else {
            let created = empty_rels_part(rels_id.clone());
            (rels_id, created)
        };

    let rel_id = match explicit_id {
        Some(id) => id.to_owned(),
        None => allocate_relationship_id(&pkg.relationships, &existing_rels_part, owner),
    };
    let order = pkg.relationships.for_owner(owner).len();
    let record = Relationship {
        owner: owner.cloned(),
        id: rel_id.clone(),
        rel_type: rel_type.to_owned(),
        raw_target: target.to_owned(),
        target_mode,
        resolved_target,
        order,
    };

    let mut next_rels = (*pkg.relationships).clone();
    next_rels.add(record, MAX_PACKAGE_RELATIONSHIPS)?;

    let updated_rels_part =
        append_relationship_node(&existing_rels_part, &rel_id, rel_type, target, target_mode);

    Arc::make_mut(&mut pkg.parts).insert(actual_rels_id, updated_rels_part);
    pkg.relationships = Arc::new(next_rels);
    if changed_ct {
        pkg.content_types = Arc::new(next_ct);
        pkg.content_types_xml = Arc::new(next_ct_xml);
    }
    Ok(rel_id)
}

/// Removes an OPC relationship by `owner` and `rel_id`.
pub fn remove_relationship(
    pkg: &mut OoxmlPackage,
    owner: Option<&PartId>,
    rel_id: &str,
) -> Result<Option<Relationship>, StoreError> {
    if pkg.relationships.find_by_id(owner, rel_id).is_none() {
        return Ok(None);
    }

    let mut next_rels = (*pkg.relationships).clone();
    let removed = next_rels.remove(owner, rel_id);
    let rels_id = rels_part_for(owner)?;
    let rels_key = part_name_key(rels_id.as_str());
    if let Some(actual_id) = find_part_key_case_insensitive(&pkg.parts, &rels_key)
        && let Some(rels_part) = pkg.parts.get(&actual_id)
    {
        let mut doomed = HashSet::with_capacity(1);
        doomed.insert(rel_id.to_owned());
        let updated = remove_relationship_nodes(rels_part, &doomed);
        Arc::make_mut(&mut pkg.parts).insert(actual_id, updated);
    }
    pkg.relationships = Arc::new(next_rels);
    Ok(removed)
}

pub(crate) fn remove_empty_rels_part(
    pkg: &mut OoxmlPackage,
    owner: Option<&PartId>,
) -> Result<Option<PartId>, StoreError> {
    if !pkg.relationships.for_owner(owner).is_empty() {
        return Ok(None);
    }
    let rels_id = rels_part_for(owner)?;
    let rels_key = part_name_key(rels_id.as_str());
    let Some(actual_id) = find_part_key_case_insensitive(&pkg.parts, &rels_key) else {
        return Ok(None);
    };
    let mut next_parts = (*pkg.parts).clone();
    next_parts.remove(&actual_id);
    let mut next_ct = (*pkg.content_types).clone();
    if next_ct.remove_override(actual_id.as_str()) {
        let next_ct_xml = sync_content_types_bytes(&pkg.content_types_xml, &next_ct)?;
        pkg.content_types = Arc::new(next_ct);
        pkg.content_types_xml = Arc::from(next_ct_xml);
    }
    pkg.parts = Arc::new(next_parts);
    Ok(Some(actual_id))
}

/// Switches the main document content type across `.docx`, `.dotx`, `.docm`, and `.dotm`.
pub fn set_main_document_content_type(
    pkg: &mut OoxmlPackage,
    kind: PackageKind,
) -> Result<(), StoreError> {
    let main_ct = kind.main_content_type();
    let mut next_ct = (*pkg.content_types).clone();
    let changed_ct = next_ct.upsert_override(&pkg.main_part_id, main_ct)?;
    let next_ct_xml = if changed_ct {
        sync_content_types_bytes(&pkg.content_types_xml, &next_ct)?
    } else {
        (*pkg.content_types_xml).clone()
    };

    let mut main_part = pkg.main_part().clone();
    main_part.content_type = main_ct.to_owned();
    Arc::make_mut(&mut pkg.parts).insert(pkg.main_part_id.clone(), main_part);
    if changed_ct {
        pkg.content_types = Arc::new(next_ct);
        pkg.content_types_xml = Arc::new(next_ct_xml);
    }
    pkg.package_kind = kind;

    Ok(())
}

pub(super) fn is_vba_rel_type(rel_type: &str) -> bool {
    rel_type == REL_TYPE_VBA_PROJECT
        || rel_type == REL_TYPE_VBA_DATA
        || rel_type == REL_TYPE_VBA_PROJECT_SIGNATURE
}

pub(super) fn is_vba_part_candidate(pkg: &OoxmlPackage, part_id: &PartId) -> bool {
    let key = part_name_key(part_id.as_str());
    if matches!(
        key.as_str(),
        "word/vbaproject.bin" | "word/vbadata.xml" | "word/vbaprojectsignature.bin"
    ) {
        return true;
    }
    pkg.content_types()
        .resolve(part_id.as_str())
        .is_some_and(|ct| {
            ct.eq_ignore_ascii_case(CONTENT_TYPE_VBA_PROJECT)
                || ct.eq_ignore_ascii_case(CONTENT_TYPE_VBA_DATA)
        })
}

pub(super) fn collect_vba_part_ids(pkg: &OoxmlPackage) -> Vec<PartId> {
    let main_key = part_name_key(pkg.main_part_id().as_str());
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    for part_id in pkg.parts().keys().chain(pkg.raw_parts().keys()) {
        let key = part_name_key(part_id.as_str());
        if key != main_key && is_vba_part_candidate(pkg, part_id) && seen.insert(key) {
            out.push(part_id.clone());
        }
    }

    for rel in pkg.relationships().all() {
        if is_vba_rel_type(&rel.rel_type)
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
        {
            let key = part_name_key(target.as_str());
            if key != main_key
                && (pkg.part(target).is_some() || pkg.raw_part(target).is_some())
                && seen.insert(key)
            {
                out.push(target.clone());
            }
        }
    }

    out
}

/// Returns `true` when `pkg` contains VBA macro parts (`word/vbaProject.bin`, `word/vbaData.xml`)
/// or VBA relationships.
#[must_use]
pub fn has_vba_macros(pkg: &OoxmlPackage) -> bool {
    !collect_vba_part_ids(pkg).is_empty()
        || pkg
            .relationships()
            .all()
            .any(|rel| is_vba_rel_type(&rel.rel_type))
}

/// Lists ActiveX control parts (`word/activeX/*` or ActiveX relationship/content-type targets) in
/// deterministic order.
#[must_use]
pub fn list_activex_parts(pkg: &OoxmlPackage) -> Vec<PartId> {
    let mut by_key: BTreeMap<String, PartId> = BTreeMap::new();
    for part_id in pkg.parts().keys().chain(pkg.raw_parts().keys()) {
        let key = part_name_key(part_id.as_str());
        if key.ends_with(".rels") {
            continue;
        }
        let matches_path = key.starts_with("word/activex/");
        let matches_ct = pkg
            .content_types()
            .resolve(part_id.as_str())
            .is_some_and(|ct| {
                ct.eq_ignore_ascii_case(CONTENT_TYPE_ACTIVEX_XML)
                    || ct.eq_ignore_ascii_case(CONTENT_TYPE_ACTIVEX_BIN)
            });
        if matches_path || matches_ct {
            by_key.entry(key).or_insert_with(|| part_id.clone());
        }
    }
    for rel in pkg.relationships().all() {
        if (rel.rel_type == REL_TYPE_CONTROL || rel.rel_type == REL_TYPE_ACTIVEX_CONTROL_BINARY)
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && (pkg.part(target).is_some() || pkg.raw_part(target).is_some())
        {
            by_key
                .entry(part_name_key(target.as_str()))
                .or_insert_with(|| target.clone());
        }
    }
    by_key.into_values().collect()
}

pub(super) fn cleanup_unused_vba_default_types(pkg: &mut OoxmlPackage) -> Result<bool, StoreError> {
    let vba_exts: Vec<String> = pkg
        .content_types()
        .resolved_defaults()
        .iter()
        .filter(|(_, ct)| {
            ct.eq_ignore_ascii_case(CONTENT_TYPE_VBA_PROJECT)
                || ct.eq_ignore_ascii_case(CONTENT_TYPE_VBA_DATA)
        })
        .map(|(ext, _)| ext.clone())
        .collect();
    if vba_exts.is_empty() {
        return Ok(false);
    }

    let mut exts_needing_default = HashSet::new();
    for id in pkg.parts().keys().chain(pkg.raw_parts().keys()) {
        if let Some(ext) = ContentTypeIndex::extension_of(id.as_str()) {
            let key = part_name_key(id.as_str());
            if !pkg.content_types().resolved_overrides().contains_key(&key) {
                exts_needing_default.insert(ext);
            }
        }
    }

    let mut next_ct = (*pkg.content_types).clone();
    let mut changed = false;
    for ext in vba_exts {
        if !exts_needing_default.contains(&ext) {
            changed |= next_ct.remove_default(&ext);
        }
    }
    if changed {
        let next_xml = sync_content_types_bytes(&pkg.content_types_xml, &next_ct)?;
        pkg.content_types = Arc::new(next_ct);
        pkg.content_types_xml = Arc::new(next_xml);
    }
    Ok(changed)
}

/// Strips `word/vbaProject.bin`, `word/vbaData.xml`, `word/vbaProjectSignature.bin`, and any
/// associated VBA relationships and content-type entries from `pkg`. Returns `Ok(true)` if any
/// VBA part, relationship, or content-type entry was removed.
pub fn strip_vba_macros(pkg: &mut OoxmlPackage) -> Result<bool, StoreError> {
    let mut changed = false;
    for part_id in collect_vba_part_ids(pkg) {
        changed |= remove_part(pkg, &part_id)?;
    }

    let remaining_vba_rels: Vec<(Option<PartId>, String)> = pkg
        .relationships()
        .all()
        .filter(|rel| is_vba_rel_type(&rel.rel_type))
        .map(|rel| (rel.owner.clone(), rel.id.clone()))
        .collect();
    for (owner, rid) in remaining_vba_rels {
        changed |= remove_relationship(pkg, owner.as_ref(), &rid)?.is_some();
    }

    changed |= cleanup_unused_vba_default_types(pkg)?;
    Ok(changed)
}

pub(super) fn is_digital_signature_rel_type(rel_type: &str) -> bool {
    rel_type == REL_TYPE_DIGITAL_SIGNATURE_ORIGIN
        || rel_type == REL_TYPE_DIGITAL_SIGNATURE
        || rel_type == REL_TYPE_DIGITAL_SIGNATURE_CERTIFICATE
}

pub(super) fn is_digital_signature_content_type(ct: &str) -> bool {
    ct.eq_ignore_ascii_case(CONTENT_TYPE_DIGITAL_SIGNATURE_ORIGIN)
        || ct.eq_ignore_ascii_case(CONTENT_TYPE_DIGITAL_SIGNATURE_XML)
        || ct.eq_ignore_ascii_case(CONTENT_TYPE_DIGITAL_SIGNATURE_CERTIFICATE)
}

pub(super) fn is_digital_signature_part_candidate(pkg: &OoxmlPackage, part_id: &PartId) -> bool {
    let key = part_name_key(part_id.as_str());
    if key.starts_with("_xmlsignatures/") {
        return true;
    }
    pkg.content_types()
        .resolve(part_id.as_str())
        .is_some_and(is_digital_signature_content_type)
}

pub(crate) fn collect_digital_signature_parts(pkg: &OoxmlPackage) -> Vec<PartId> {
    let main_key = part_name_key(pkg.main_part_id().as_str());
    let mut by_key: BTreeMap<String, PartId> = BTreeMap::new();

    for part_id in pkg.parts().keys().chain(pkg.raw_parts().keys()) {
        let key = part_name_key(part_id.as_str());
        if key != main_key && is_digital_signature_part_candidate(pkg, part_id) {
            by_key.entry(key).or_insert_with(|| part_id.clone());
        }
    }

    for rel in pkg.relationships().all() {
        if is_digital_signature_rel_type(&rel.rel_type)
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
        {
            let key = part_name_key(target.as_str());
            if key != main_key && (pkg.part(target).is_some() || pkg.raw_part(target).is_some()) {
                by_key.entry(key).or_insert_with(|| target.clone());
            }
        }
    }

    by_key.into_values().collect()
}

pub(crate) fn package_has_digital_signatures(pkg: &OoxmlPackage) -> bool {
    !collect_digital_signature_parts(pkg).is_empty()
        || pkg
            .relationships()
            .all()
            .any(|rel| is_digital_signature_rel_type(&rel.rel_type))
}

pub(super) fn remove_orphan_signature_parts(pkg: &mut OoxmlPackage) -> bool {
    let orphan_ids: Vec<PartId> = collect_digital_signature_parts(pkg)
        .into_iter()
        .filter(|id| {
            is_rels_part_id(id) || part_name_key(id.as_str()).starts_with("_xmlsignatures/")
        })
        .collect();
    if orphan_ids.is_empty() {
        return false;
    }

    let mut next_parts = (*pkg.parts).clone();
    let mut next_raw = (*pkg.raw_parts).clone();
    let mut next_rels = (*pkg.relationships).clone();
    let mut next_ct = (*pkg.content_types).clone();
    let mut changed = false;

    for id in orphan_ids {
        let key = part_name_key(id.as_str());
        if let Some(found) = find_part_key_case_insensitive(&next_parts, &key) {
            next_parts.remove(&found);
            changed = true;
        }
        if let Some(found) = find_raw_key_case_insensitive(&next_raw, &key) {
            next_raw.remove(&found);
            changed = true;
        }
        let owned_ids: Vec<String> = next_rels
            .for_owner(Some(&id))
            .iter()
            .map(|r| r.id.clone())
            .collect();
        for rid in owned_ids {
            changed |= next_rels.remove(Some(&id), &rid).is_some();
        }
        changed |= next_ct.remove_override(id.as_str());
    }

    if changed {
        pkg.parts = Arc::new(next_parts);
        pkg.raw_parts = Arc::new(next_raw);
        pkg.relationships = Arc::new(next_rels);
        if let Ok(next_xml) = sync_content_types_bytes(&pkg.content_types_xml, &next_ct) {
            pkg.content_types = Arc::new(next_ct);
            pkg.content_types_xml = Arc::new(next_xml);
        } else {
            pkg.content_types = Arc::new(next_ct);
        }
    }
    changed
}

pub(super) fn cleanup_signature_content_types(pkg: &mut OoxmlPackage) -> bool {
    let sig_overrides: Vec<String> = pkg
        .content_types()
        .resolved_overrides()
        .iter()
        .filter(|(key, ct)| {
            key.starts_with("_xmlsignatures/") || is_digital_signature_content_type(ct)
        })
        .map(|(key, _)| key.clone())
        .collect();
    let sig_defaults: Vec<String> = pkg
        .content_types()
        .resolved_defaults()
        .iter()
        .filter(|(_, ct)| is_digital_signature_content_type(ct))
        .map(|(ext, _)| ext.clone())
        .collect();

    if sig_overrides.is_empty() && sig_defaults.is_empty() {
        return false;
    }

    let mut exts_needing_default = HashSet::new();
    for id in pkg.parts().keys().chain(pkg.raw_parts().keys()) {
        if let Some(ext) = ContentTypeIndex::extension_of(id.as_str()) {
            let key = part_name_key(id.as_str());
            if !pkg.content_types().resolved_overrides().contains_key(&key) {
                exts_needing_default.insert(ext);
            }
        }
    }

    let mut next_ct = (*pkg.content_types).clone();
    let mut changed = false;
    for key in sig_overrides {
        changed |= next_ct.remove_override(&key);
    }
    for ext in sig_defaults {
        if !exts_needing_default.contains(&ext) {
            changed |= next_ct.remove_default(&ext);
        }
    }
    if changed {
        if let Ok(next_xml) = sync_content_types_bytes(&pkg.content_types_xml, &next_ct) {
            pkg.content_types = Arc::new(next_ct);
            pkg.content_types_xml = Arc::new(next_xml);
        } else {
            pkg.content_types = Arc::new(next_ct);
        }
    }
    changed
}

pub(crate) fn strip_digital_signatures_impl(pkg: &mut OoxmlPackage) -> bool {
    if !package_has_digital_signatures(pkg) {
        return false;
    }

    let mut changed = false;
    for part_id in collect_digital_signature_parts(pkg) {
        if !is_rels_part_id(&part_id) && remove_part(pkg, &part_id).unwrap_or(false) {
            changed = true;
        }
    }

    let remaining_sig_rels: Vec<(Option<PartId>, String)> = pkg
        .relationships()
        .all()
        .filter(|rel| is_digital_signature_rel_type(&rel.rel_type))
        .map(|rel| (rel.owner.clone(), rel.id.clone()))
        .collect();
    for (owner, rid) in remaining_sig_rels {
        if let Ok(Some(_)) = remove_relationship(pkg, owner.as_ref(), &rid) {
            changed = true;
        }
    }

    changed |= remove_orphan_signature_parts(pkg);
    changed |= cleanup_signature_content_types(pkg);
    changed
}

pub(crate) fn find_main_rel_part_id(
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

/// Resolves the active `word/settings.xml` [`PartId`] from relationships or canonical fallback.
#[must_use]
pub fn settings_part_id(pkg: &OoxmlPackage) -> Option<PartId> {
    find_main_rel_part_id(pkg, REL_TYPE_SETTINGS, "word/settings.xml")
}

/// Resolves the active `word/styles.xml` [`PartId`] from relationships or canonical fallback.
#[must_use]
pub fn styles_part_id(pkg: &OoxmlPackage) -> Option<PartId> {
    find_main_rel_part_id(pkg, REL_TYPE_STYLES, "word/styles.xml")
}

pub(crate) fn relative_target_from(owner: &PartId, target: &PartId) -> String {
    match owner.as_str().rsplit_once('/') {
        Some((owner_dir, _)) => {
            if let Some(rest) = target
                .as_str()
                .strip_prefix(owner_dir)
                .and_then(|s| s.strip_prefix('/'))
            {
                rest.to_owned()
            } else {
                format!("/{}", target.as_str())
            }
        }
        None => target.as_str().to_owned(),
    }
}

pub(super) fn empty_wml_root_part(
    part_id: PartId,
    root_local: &str,
    content_type: &str,
) -> OoxmlPart {
    let mut alloc = NodeIdAllocator::new();
    let root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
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
    OoxmlPart {
        part_id,
        content_type: content_type.to_owned(),
        root,
    }
}

pub(super) fn ensure_main_wml_part(
    pkg: &mut OoxmlPackage,
    default_path: &str,
    root_local: &str,
    content_type: &str,
    rel_type: &str,
) -> Result<PartId, StoreError> {
    let main_id = pkg.main_part_id().clone();
    if let Some(existing_id) = find_main_rel_part_id(pkg, rel_type, default_path) {
        let has_rel = pkg
            .relationships()
            .for_owner(Some(&main_id))
            .iter()
            .any(|r| {
                r.rel_type == rel_type
                    && r.target_mode == TargetMode::Internal
                    && r.resolved_target.as_ref().is_some_and(|t| {
                        part_name_key(t.as_str()) == part_name_key(existing_id.as_str())
                    })
            });
        if !has_rel {
            let rel_target = relative_target_from(&main_id, &existing_id);
            add_relationship(
                pkg,
                Some(&main_id),
                rel_type,
                &rel_target,
                TargetMode::Internal,
            )?;
        }
        return Ok(existing_id);
    }

    let part_id = PartId::new(default_path)
        .map_err(|e| pkg_err(PackageInvariantCode::InvalidPartName, e.to_string()))?;
    let part = empty_wml_root_part(part_id.clone(), root_local, content_type);
    ensure_part(pkg, part)?;
    let rel_target = relative_target_from(&main_id, &part_id);
    add_relationship(
        pkg,
        Some(&main_id),
        rel_type,
        &rel_target,
        TargetMode::Internal,
    )?;
    Ok(part_id)
}

/// Ensures `word/settings.xml` and its main-document `settings` relationship exist.
pub fn ensure_settings_part(pkg: &mut OoxmlPackage) -> Result<PartId, StoreError> {
    ensure_main_wml_part(
        pkg,
        "word/settings.xml",
        "settings",
        CONTENT_TYPE_SETTINGS,
        REL_TYPE_SETTINGS,
    )
}

/// Ensures `word/styles.xml` and its main-document `styles` relationship exist.
pub fn ensure_styles_part(pkg: &mut OoxmlPackage) -> Result<PartId, StoreError> {
    ensure_main_wml_part(
        pkg,
        "word/styles.xml",
        "styles",
        CONTENT_TYPE_STYLES,
        REL_TYPE_STYLES,
    )
}

/// Ensures `word/numbering.xml` and its main-document `numbering` relationship exist.
pub fn ensure_numbering_part(pkg: &mut OoxmlPackage) -> Result<PartId, StoreError> {
    ensure_main_wml_part(
        pkg,
        "word/numbering.xml",
        "numbering",
        CONTENT_TYPE_NUMBERING,
        REL_TYPE_NUMBERING,
    )
}

pub(super) fn settings_schema_insert_index(children: &[OoxmlNode], target_local: &str) -> usize {
    let target_rank = CT_SETTINGS_SEQUENCE
        .iter()
        .position(|&name| name == target_local)
        .unwrap_or(CT_SETTINGS_SEQUENCE.len());
    for (idx, child) in children.iter().enumerate() {
        if let Some(ce) = child.as_element()
            && ce.namespace == XmlNamespace::Wml
            && let Some(rank) = CT_SETTINGS_SEQUENCE
                .iter()
                .position(|&name| name == ce.local_name.as_ref())
            && rank > target_rank
        {
            return idx;
        }
    }
    children.len()
}
