use super::{
    Arc, BTreeMap, CONTENT_TYPE_RELS, CONTENT_TYPES_KEY, ContentTypeIndex, ElementMeta, HashSet,
    NamespaceBinding, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode,
    OoxmlPackage, OoxmlPart, PackageInvariantCode, PackageKind, PartId, PrefixTag,
    REL_TYPE_OFFICE_DOCUMENT, RelationshipSet, ResourceLimits, StoreError, TargetMode,
    WarningCollector, XmlNamespace, build_ooxml_part, is_conventional_mime, is_modeled_xml_part,
    is_payload_relationship_type, is_valid_mime, normalize_part_name, part_name_key,
    read_xml_bounded, rels_owner_of, rels_part_for, resolve_internal_target, serialize_ooxml_part,
    validate_part,
};

pub(super) fn pkg_err(code: PackageInvariantCode, message: impl Into<String>) -> StoreError {
    StoreError::PackageInvariant {
        code,
        message: message.into(),
    }
}

pub(super) fn is_content_types_key(part_id: &PartId) -> bool {
    part_name_key(part_id.as_str()) == CONTENT_TYPES_KEY
}

pub(super) fn is_rels_part_id(part_id: &PartId) -> bool {
    let s = part_id.as_str();
    let tail = s.rsplit_once('/').map_or(s, |(_, f)| f);
    let suffix = b".rels";
    let bytes = tail.as_bytes();
    (bytes.len() >= suffix.len()
        && bytes[bytes.len() - suffix.len()..].eq_ignore_ascii_case(suffix))
        || s.split('/').any(|seg| seg.eq_ignore_ascii_case("_rels"))
}

pub(super) fn validate_writable_part_id(part_id: &PartId) -> Result<(), StoreError> {
    let normalized = normalize_part_name(part_id.as_str())?;
    if normalized != *part_id {
        return Err(pkg_err(
            PackageInvariantCode::InvalidPartName,
            format!("part name `{}` is not normalized", part_id.as_str()),
        ));
    }
    if is_content_types_key(part_id) || is_rels_part_id(part_id) {
        return Err(pkg_err(
            PackageInvariantCode::InvalidPartName,
            format!(
                "part name `{}` is reserved OPC infrastructure",
                part_id.as_str()
            ),
        ));
    }

    Ok(())
}

pub(super) fn validate_part_entries(
    pkg: &OoxmlPackage,
    seen_keys: &mut HashSet<String>,
) -> Result<(), StoreError> {
    for (map_id, part) in pkg.parts.iter() {
        if *map_id != part.part_id || normalize_part_name(map_id.as_str())? != *map_id {
            return Err(pkg_err(
                PackageInvariantCode::InvalidPartName,
                format!("invalid modeled part id `{}`", map_id.as_str()),
            ));
        }
        if is_content_types_key(map_id) {
            return Err(pkg_err(
                PackageInvariantCode::InvalidPartName,
                "`[Content_Types].xml` cannot be stored as a modeled tree".to_owned(),
            ));
        }
        let key = part_name_key(map_id.as_str());
        if !seen_keys.insert(key) {
            return Err(pkg_err(
                PackageInvariantCode::DuplicatePartName,
                format!("duplicate OPC part `{}`", map_id.as_str()),
            ));
        }
        let ct = pkg.content_types.resolve(map_id.as_str()).ok_or_else(|| {
            pkg_err(
                PackageInvariantCode::InvalidContentType,
                format!("missing content type for part `{}`", map_id.as_str()),
            )
        })?;
        if pkg.content_types.is_governed_by_ignored(map_id.as_str())
            || !is_modeled_xml_part(map_id.as_str(), ct)
            || ct != part.content_type
        {
            return Err(pkg_err(
                PackageInvariantCode::InvalidContentType,
                format!("invalid content type `{ct}` for `{}`", map_id.as_str()),
            ));
        }
    }

    for raw_id in pkg.raw_parts.keys() {
        if normalize_part_name(raw_id.as_str())? != *raw_id || is_content_types_key(raw_id) {
            return Err(pkg_err(
                PackageInvariantCode::InvalidPartName,
                format!("invalid raw part name `{}`", raw_id.as_str()),
            ));
        }
        let key = part_name_key(raw_id.as_str());
        if !seen_keys.insert(key) {
            return Err(pkg_err(
                PackageInvariantCode::DuplicatePartName,
                format!("duplicate OPC part `{}`", raw_id.as_str()),
            ));
        }
    }

    Ok(())
}

pub(super) fn collect_required_validation_targets(
    pkg: &OoxmlPackage,
) -> (Vec<PartId>, Vec<PartId>) {
    let rels_parts: Vec<PartId> = pkg
        .parts
        .keys()
        .filter(|id| rels_owner_of(id).is_some())
        .cloned()
        .collect();
    let mut non_payload_targets = Vec::new();
    for owner in [None, Some(&pkg.main_part_id)] {
        for rel in pkg.relationships.for_owner(owner) {
            if rel.target_mode == TargetMode::Internal
                && !is_payload_relationship_type(&rel.rel_type)
                && let Some(resolved) = &rel.resolved_target
            {
                non_payload_targets.push(resolved.clone());
            }
        }
    }
    (rels_parts, non_payload_targets)
}

/// Validates cross-part OPC invariants on `pkg`.
pub fn validate_package_invariants(pkg: &OoxmlPackage) -> Result<(), StoreError> {
    let mut seen_keys = HashSet::with_capacity(pkg.parts.len() + pkg.raw_parts.len());
    validate_part_entries(pkg, &mut seen_keys)?;

    for part_id in pkg.parts.keys() {
        if let Some(Some(owner)) = rels_owner_of(part_id)
            && !seen_keys.contains(&part_name_key(owner.as_str()))
        {
            return Err(pkg_err(
                PackageInvariantCode::MissingRelsOwner,
                format!(
                    "relationships part `{}` references missing owner `{}`",
                    part_id.as_str(),
                    owner.as_str()
                ),
            ));
        }
    }

    let main_part = pkg.parts.get(&pkg.main_part_id).ok_or_else(|| {
        pkg_err(
            PackageInvariantCode::MissingMainDocument,
            format!("missing main document `{}`", pkg.main_part_id.as_str()),
        )
    })?;
    if PackageKind::from_content_type(&main_part.content_type) != Some(pkg.package_kind) {
        return Err(pkg_err(
            PackageInvariantCode::InvalidContentType,
            format!(
                "main part content type `{}` does not match {:?}",
                main_part.content_type, pkg.package_kind
            ),
        ));
    }

    let main_rel = pkg
        .relationships
        .find_by_type(None, REL_TYPE_OFFICE_DOCUMENT)
        .ok_or_else(|| {
            pkg_err(
                PackageInvariantCode::MissingMainDocument,
                "missing root officeDocument relationship".to_owned(),
            )
        })?;
    let main_rel_target = main_rel.resolved_target.as_ref().ok_or_else(|| {
        pkg_err(
            PackageInvariantCode::MissingMainDocument,
            "root officeDocument relationship must be internal".to_owned(),
        )
    })?;
    if part_name_key(main_rel_target.as_str()) != part_name_key(pkg.main_part_id.as_str()) {
        return Err(pkg_err(
            PackageInvariantCode::MissingMainDocument,
            "root officeDocument target does not match main_part_id".to_owned(),
        ));
    }

    for rel in pkg.relationships.all() {
        if let Some(owner) = &rel.owner
            && !seen_keys.contains(&part_name_key(owner.as_str()))
        {
            return Err(pkg_err(
                PackageInvariantCode::MissingRelsOwner,
                format!("relationship `{}` has missing owner `{owner}`", rel.id),
            ));
        }
        let rels_id = rels_part_for(rel.owner.as_ref())?;
        if pkg.part(&rels_id).is_none() {
            return Err(pkg_err(
                PackageInvariantCode::InvalidRelationship,
                format!("missing .rels tree `{}`", rels_id.as_str()),
            ));
        }
        if rel.target_mode == TargetMode::Internal && !rel.raw_target.starts_with('#') {
            let resolved = resolve_internal_target(rel.owner.as_ref(), &rel.raw_target)?;
            if !seen_keys.contains(&part_name_key(resolved.as_str())) {
                return Err(pkg_err(
                    PackageInvariantCode::DanglingRelationshipTarget,
                    format!(
                        "relationship `{}` points to missing target `{}`",
                        rel.id,
                        resolved.as_str()
                    ),
                ));
            }
        }
    }

    let (rels_parts, non_payload_targets) = collect_required_validation_targets(pkg);
    pkg.content_types.validate_required_parts(
        &pkg.main_part_id,
        &rels_parts,
        &non_payload_targets,
    )?;

    Ok(())
}

pub(super) fn find_part_key_case_insensitive(
    parts: &BTreeMap<PartId, OoxmlPart>,
    key: &str,
) -> Option<PartId> {
    parts
        .keys()
        .find(|id| part_name_key(id.as_str()) == key)
        .cloned()
}

pub(super) fn find_raw_key_case_insensitive(
    parts: &BTreeMap<PartId, Vec<u8>>,
    key: &str,
) -> Option<PartId> {
    parts
        .keys()
        .find(|id| part_name_key(id.as_str()) == key)
        .cloned()
}

pub(super) fn unprefixed_attr<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    elem.attr(&XmlNamespace::None, local)
}

pub(super) fn make_generic_elem(
    id: rocx_contracts::NodeId,
    ns: XmlNamespace,
    local_name: &str,
    attrs: Vec<OoxmlAttribute>,
    bindings: Vec<NamespaceBinding>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id,
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::None,
        namespace: ns,
        local_name: Arc::from(local_name),
        meta: ElementMeta::from_parts(None, Arc::from(bindings)),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(super) fn sync_default_children(
    existing: Vec<OoxmlNode>,
    index: &ContentTypeIndex,
    alloc: &mut NodeIdAllocator,
) -> (Vec<OoxmlNode>, bool) {
    let wanted_defaults = index.resolved_defaults();
    let mut changed = false;
    let mut seen_exts = HashSet::new();
    let mut out = Vec::with_capacity(existing.len());

    for node in existing {
        let Some(elem) = node.as_element() else {
            out.push(node);
            continue;
        };
        if elem.namespace != XmlNamespace::OpcContentTypes || elem.local_name.as_ref() != "Default"
        {
            out.push(node);
            continue;
        }
        let Some(ext) = unprefixed_attr(elem, "Extension") else {
            out.push(node);
            continue;
        };
        let ext_key = ext.strip_prefix('.').unwrap_or(ext).to_ascii_lowercase();
        if unprefixed_attr(elem, "ContentType").is_some_and(|ct| !is_valid_mime(ct)) {
            if !wanted_defaults.contains_key(&ext_key) && index.has_ignored_extension(&ext_key) {
                out.push(node);
            } else {
                changed = true;
            }
            continue;
        }
        let Some(wanted_ct) = wanted_defaults.get(&ext_key) else {
            changed = true;
            continue;
        };
        if !seen_exts.insert(ext_key) {
            changed = true;
            continue;
        }
        if unprefixed_attr(elem, "ContentType") == Some(wanted_ct.as_str()) {
            out.push(node);
        } else {
            changed = true;
            let new_attrs: Vec<OoxmlAttribute> = elem
                .attributes
                .iter()
                .map(|a| {
                    if a.namespace == XmlNamespace::None && a.local_name.as_ref() == "ContentType" {
                        OoxmlAttribute::unprefixed("ContentType", wanted_ct.as_str())
                    } else {
                        a.clone()
                    }
                })
                .collect();
            out.push(OoxmlNode::Element(elem.with_attributes(new_attrs)));
        }
    }

    for (ext, ct) in wanted_defaults {
        if !seen_exts.contains(ext) {
            changed = true;
            let elem = make_generic_elem(
                alloc.alloc(),
                XmlNamespace::OpcContentTypes,
                "Default",
                vec![
                    OoxmlAttribute::unprefixed("Extension", ext.as_str()),
                    OoxmlAttribute::unprefixed("ContentType", ct.as_str()),
                ],
                Vec::new(),
                Vec::new(),
            );
            out.push(OoxmlNode::Element(elem));
        }
    }

    (out, changed)
}

pub(super) fn sync_override_children(
    existing: Vec<OoxmlNode>,
    index: &ContentTypeIndex,
    authored_names: &BTreeMap<String, String>,
    alloc: &mut NodeIdAllocator,
) -> (Vec<OoxmlNode>, bool) {
    let wanted_overrides = index.resolved_overrides();
    let mut changed = false;
    let mut seen_keys = HashSet::new();
    let mut out = Vec::with_capacity(existing.len());

    for node in existing {
        let Some(elem) = node.as_element() else {
            out.push(node);
            continue;
        };
        if elem.namespace != XmlNamespace::OpcContentTypes || elem.local_name.as_ref() != "Override"
        {
            out.push(node);
            continue;
        }
        let Some(part_name) = unprefixed_attr(elem, "PartName") else {
            out.push(node);
            continue;
        };
        let Ok(norm) = normalize_part_name(part_name) else {
            out.push(node);
            continue;
        };
        let key = part_name_key(norm.as_str());
        if unprefixed_attr(elem, "ContentType").is_some_and(|ct| !is_valid_mime(ct)) {
            if !wanted_overrides.contains_key(&key) && index.has_ignored_override(&key) {
                out.push(node);
            } else {
                changed = true;
            }
            continue;
        }
        let Some(wanted_ct) = wanted_overrides.get(&key) else {
            changed = true;
            continue;
        };
        if !seen_keys.insert(key) {
            changed = true;
            continue;
        }
        if unprefixed_attr(elem, "ContentType") == Some(wanted_ct.as_str()) {
            out.push(node);
        } else {
            changed = true;
            let new_attrs: Vec<OoxmlAttribute> = elem
                .attributes
                .iter()
                .map(|a| {
                    if a.namespace == XmlNamespace::None && a.local_name.as_ref() == "ContentType" {
                        OoxmlAttribute::unprefixed("ContentType", wanted_ct.as_str())
                    } else {
                        a.clone()
                    }
                })
                .collect();
            out.push(OoxmlNode::Element(elem.with_attributes(new_attrs)));
        }
    }

    for (key, ct) in wanted_overrides {
        if !seen_keys.contains(key) {
            changed = true;
            let part_name = authored_names
                .get(key)
                .cloned()
                .unwrap_or_else(|| format!("/{key}"));
            let elem = make_generic_elem(
                alloc.alloc(),
                XmlNamespace::OpcContentTypes,
                "Override",
                vec![
                    OoxmlAttribute::unprefixed("PartName", part_name),
                    OoxmlAttribute::unprefixed("ContentType", ct.as_str()),
                ],
                Vec::new(),
                Vec::new(),
            );
            out.push(OoxmlNode::Element(elem));
        }
    }

    (out, changed)
}

pub(crate) fn sync_content_types_bytes(
    current_xml: &[u8],
    index: &ContentTypeIndex,
) -> Result<Vec<u8>, StoreError> {
    let limits = ResourceLimits::DEFAULT;
    let mut warnings = WarningCollector::new(limits.max_warnings);
    let raw = read_xml_bounded(current_xml, &limits)?;
    let part = build_ooxml_part(
        PartId::new("content_types.xml").expect("valid temp id"),
        "application/xml",
        &raw,
        &mut warnings,
    )?;

    let mut alloc = NodeIdAllocator::from_part(&part);
    let mut authored_names = BTreeMap::new();
    for rec in index.overrides() {
        if let Ok(norm) = normalize_part_name(&rec.part_name) {
            authored_names.insert(part_name_key(norm.as_str()), format!("/{}", norm.as_str()));
        }
    }

    let (after_defaults, changed_d) =
        sync_default_children(part.root.children.to_vec(), index, &mut alloc);
    let (after_overrides, changed_o) =
        sync_override_children(after_defaults, index, &authored_names, &mut alloc);

    if !changed_d && !changed_o {
        return Ok(current_xml.to_vec());
    }

    let updated = OoxmlPart {
        part_id: part.part_id,
        content_type: part.content_type,
        root: part.root.with_children(after_overrides),
    };
    serialize_ooxml_part(&updated)
}

pub(super) fn empty_rels_part(rels_id: PartId) -> OoxmlPart {
    let root = make_generic_elem(
        rocx_contracts::NodeId(1),
        XmlNamespace::OpcRels,
        "Relationships",
        Vec::new(),
        vec![NamespaceBinding {
            prefix: String::new(),
            namespace: XmlNamespace::OpcRels,
        }],
        Vec::new(),
    );
    OoxmlPart {
        part_id: rels_id,
        content_type: CONTENT_TYPE_RELS.to_owned(),
        root,
    }
}

pub(super) fn allocate_relationship_id(
    set: &RelationshipSet,
    rels_part: &OoxmlPart,
    owner: Option<&PartId>,
) -> String {
    let mut used: HashSet<String> = set.for_owner(owner).iter().map(|r| r.id.clone()).collect();
    for child in &rels_part.root.children {
        if let Some(elem) = child.as_element()
            && elem.local_name.as_ref() == "Relationship"
            && let Some(id) = unprefixed_attr(elem, "Id")
            && !id.is_empty()
        {
            used.insert(id.to_owned());
        }
    }
    let mut max_num = 0u64;
    for id in &used {
        if let Some(rest) = id.strip_prefix("rId")
            && let Ok(n) = rest.parse::<u64>()
        {
            max_num = max_num.max(n);
        }
    }
    let mut next = max_num.saturating_add(1);
    while used.contains(&format!("rId{next}")) {
        next = next.saturating_add(1);
    }
    format!("rId{next}")
}

pub(super) fn append_relationship_node(
    rels_part: &OoxmlPart,
    rel_id: &str,
    rel_type: &str,
    target: &str,
    target_mode: TargetMode,
) -> OoxmlPart {
    let mut alloc = NodeIdAllocator::from_part(rels_part);
    let mut attrs = vec![
        OoxmlAttribute::unprefixed("Id", rel_id),
        OoxmlAttribute::unprefixed("Type", rel_type),
        OoxmlAttribute::unprefixed("Target", target),
    ];
    if target_mode == TargetMode::External {
        attrs.push(OoxmlAttribute::unprefixed("TargetMode", "External"));
    }
    let rel_elem = make_generic_elem(
        alloc.alloc(),
        XmlNamespace::OpcRels,
        "Relationship",
        attrs,
        Vec::new(),
        Vec::new(),
    );
    let mut children = rels_part.root.children.to_vec();
    children.push(OoxmlNode::Element(rel_elem));
    OoxmlPart {
        part_id: rels_part.part_id.clone(),
        content_type: rels_part.content_type.clone(),
        root: rels_part.root.with_children(children),
    }
}

pub(super) fn remove_relationship_nodes(
    rels_part: &OoxmlPart,
    doomed_ids: &HashSet<String>,
) -> OoxmlPart {
    let children: Vec<OoxmlNode> = rels_part
        .root
        .children
        .iter()
        .filter(|child| {
            let Some(elem) = child.as_element() else {
                return true;
            };
            if elem.local_name.as_ref() != "Relationship" {
                return true;
            }
            unprefixed_attr(elem, "Id").is_none_or(|id| !doomed_ids.contains(id))
        })
        .cloned()
        .collect();
    OoxmlPart {
        part_id: rels_part.part_id.clone(),
        content_type: rels_part.content_type.clone(),
        root: rels_part.root.with_children(children),
    }
}

/// Inserts or replaces a modeled XML part and synchronizes `[Content_Types].xml`.
pub fn ensure_part(pkg: &mut OoxmlPackage, part: OoxmlPart) -> Result<(), StoreError> {
    validate_writable_part_id(&part.part_id)?;
    if !is_modeled_xml_part(part.part_id.as_str(), &part.content_type) {
        return Err(pkg_err(
            PackageInvariantCode::InvalidContentType,
            format!(
                "content type `{}` is not a modeled XML type",
                part.content_type
            ),
        ));
    }
    validate_part(&part)?;

    let key = part_name_key(part.part_id.as_str());
    if key == part_name_key(pkg.main_part_id.as_str())
        && PackageKind::from_content_type(&part.content_type) != Some(pkg.package_kind)
    {
        return Err(pkg_err(
            PackageInvariantCode::InvalidContentType,
            format!(
                "main part `{}` content type `{}` does not match {:?}; use set_main_document_content_type",
                part.part_id.as_str(),
                part.content_type,
                pkg.package_kind
            ),
        ));
    }
    if find_raw_key_case_insensitive(&pkg.raw_parts, &key).is_some() {
        return Err(pkg_err(
            PackageInvariantCode::DuplicatePartName,
            format!("part `{}` collides with existing raw part", part.part_id),
        ));
    }
    if let Some(existing) = find_part_key_case_insensitive(&pkg.parts, &key)
        && existing != part.part_id
    {
        return Err(pkg_err(
            PackageInvariantCode::DuplicatePartName,
            format!(
                "part `{}` collides with `{}`",
                part.part_id.as_str(),
                existing.as_str()
            ),
        ));
    }

    let mut next_ct = (*pkg.content_types).clone();
    let changed_ct = if next_ct.resolve(part.part_id.as_str()) == Some(part.content_type.as_str()) {
        false
    } else {
        next_ct.upsert_override(&part.part_id, &part.content_type)?
    };
    let next_ct_xml = if changed_ct {
        sync_content_types_bytes(&pkg.content_types_xml, &next_ct)?
    } else {
        (*pkg.content_types_xml).clone()
    };

    Arc::make_mut(&mut pkg.parts).insert(part.part_id.clone(), part);
    if changed_ct {
        pkg.content_types = Arc::new(next_ct);
        pkg.content_types_xml = Arc::new(next_ct_xml);
    }

    Ok(())
}

/// Inserts or replaces a non-modeled raw OPC part and synchronizes `[Content_Types].xml`.
pub fn ensure_raw_part(
    pkg: &mut OoxmlPackage,
    part_id: PartId,
    content_type: &str,
    bytes: Vec<u8>,
) -> Result<(), StoreError> {
    validate_writable_part_id(&part_id)?;
    if !is_conventional_mime(content_type) || is_modeled_xml_part(part_id.as_str(), content_type) {
        return Err(pkg_err(
            PackageInvariantCode::InvalidContentType,
            format!("invalid raw part content type `{content_type}`"),
        ));
    }

    let key = part_name_key(part_id.as_str());
    if find_part_key_case_insensitive(&pkg.parts, &key).is_some() {
        return Err(pkg_err(
            PackageInvariantCode::DuplicatePartName,
            format!("raw part `{part_id}` collides with existing modeled part"),
        ));
    }
    if let Some(existing) = find_raw_key_case_insensitive(&pkg.raw_parts, &key)
        && existing != part_id
    {
        return Err(pkg_err(
            PackageInvariantCode::DuplicatePartName,
            format!(
                "raw part `{}` collides with `{}`",
                part_id.as_str(),
                existing.as_str()
            ),
        ));
    }

    let mut next_ct = (*pkg.content_types).clone();
    let changed_ct = if next_ct.resolve(part_id.as_str()) == Some(content_type) {
        false
    } else if !next_ct.resolved_overrides().contains_key(&key)
        && !next_ct.has_ignored_override(&key)
        && let Some(ext) = ContentTypeIndex::extension_of(part_id.as_str())
        && !next_ct.resolved_defaults().contains_key(&ext)
    {
        next_ct.upsert_default(&ext, content_type)?
    } else {
        next_ct.upsert_override(&part_id, content_type)?
    };
    let next_ct_xml = if changed_ct {
        sync_content_types_bytes(&pkg.content_types_xml, &next_ct)?
    } else {
        (*pkg.content_types_xml).clone()
    };

    Arc::make_mut(&mut pkg.raw_parts).insert(part_id, bytes);
    if changed_ct {
        pkg.content_types = Arc::new(next_ct);
        pkg.content_types_xml = Arc::new(next_ct_xml);
    }

    Ok(())
}

/// Removes a part, its own `.rels` part, incoming internal relationships, and content-type override.
pub fn remove_part(pkg: &mut OoxmlPackage, part_id: &PartId) -> Result<bool, StoreError> {
    validate_writable_part_id(part_id)?;
    let key = part_name_key(part_id.as_str());
    if key == part_name_key(pkg.main_part_id.as_str()) {
        return Err(pkg_err(
            PackageInvariantCode::MissingMainDocument,
            "cannot remove the main document part".to_owned(),
        ));
    }

    let found_modeled = find_part_key_case_insensitive(&pkg.parts, &key);
    let found_raw = find_raw_key_case_insensitive(&pkg.raw_parts, &key);
    let Some(actual_id) = found_modeled.clone().or_else(|| found_raw.clone()) else {
        return Ok(false);
    };

    let mut next_parts = (*pkg.parts).clone();
    let mut next_raw = (*pkg.raw_parts).clone();
    let mut next_rels = (*pkg.relationships).clone();
    let mut next_ct = (*pkg.content_types).clone();

    if let Some(id) = found_modeled {
        next_parts.remove(&id);
    }
    if let Some(id) = found_raw {
        next_raw.remove(&id);
    }

    // Remove the part's own .rels file and relationships owned by it.
    let own_rels_ids: Vec<String> = next_rels
        .for_owner(Some(&actual_id))
        .iter()
        .map(|r| r.id.clone())
        .collect();
    for rid in own_rels_ids {
        next_rels.remove(Some(&actual_id), &rid);
    }
    let mut ct_removed = false;
    if let Ok(own_rels_part) = rels_part_for(Some(&actual_id)) {
        let rels_key = part_name_key(own_rels_part.as_str());
        if let Some(id) = find_part_key_case_insensitive(&next_parts, &rels_key) {
            next_parts.remove(&id);
        }
        if let Some(id) = find_raw_key_case_insensitive(&next_raw, &rels_key) {
            next_raw.remove(&id);
        }
        ct_removed |= next_ct.remove_override(own_rels_part.as_str());
    }

    // Remove incoming internal relationships pointing to `actual_id`.
    let mut incoming_by_owner: BTreeMap<Option<PartId>, HashSet<String>> = BTreeMap::new();
    for rel in next_rels.all() {
        if rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && part_name_key(target.as_str()) == key
        {
            incoming_by_owner
                .entry(rel.owner.clone())
                .or_default()
                .insert(rel.id.clone());
        }
    }
    for (owner, ids) in incoming_by_owner {
        for rid in &ids {
            next_rels.remove(owner.as_ref(), rid);
        }
        let owner_rels_id = rels_part_for(owner.as_ref())?;
        let owner_rels_key = part_name_key(owner_rels_id.as_str());
        if let Some(actual_rels_id) = find_part_key_case_insensitive(&next_parts, &owner_rels_key)
            && let Some(rels_part) = next_parts.get(&actual_rels_id)
        {
            let updated_rels = remove_relationship_nodes(rels_part, &ids);
            next_parts.insert(actual_rels_id, updated_rels);
        }
        if let Some(owner_part_id) = owner.as_ref() {
            let owner_key = part_name_key(owner_part_id.as_str());
            if let Some(actual_owner_id) = find_part_key_case_insensitive(&next_parts, &owner_key)
                && let Some(owner_part) = next_parts.get_mut(&actual_owner_id)
                && let Some(updated_root) =
                    crate::package::scrub_dropped_rel_refs(&owner_part.root, &ids)
            {
                owner_part.root = updated_root;
            }
        }
    }

    ct_removed |= next_ct.remove_override(actual_id.as_str());
    let next_ct_xml = if ct_removed {
        sync_content_types_bytes(&pkg.content_types_xml, &next_ct)?
    } else {
        (*pkg.content_types_xml).clone()
    };

    pkg.parts = Arc::new(next_parts);
    pkg.raw_parts = Arc::new(next_raw);
    pkg.relationships = Arc::new(next_rels);
    if ct_removed {
        pkg.content_types = Arc::new(next_ct);
        pkg.content_types_xml = Arc::new(next_ct_xml);
    }
    Ok(true)
}
