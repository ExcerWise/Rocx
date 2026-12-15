use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use rocx_contracts::{PartId, ResourceLimits};

use crate::errors::{PackageInvariantCode, StoreError, WarningCollector};
use crate::namespaces::{CT_SETTINGS_SEQUENCE, PrefixTag, XmlNamespace};
use crate::opc::{
    CONTENT_TYPE_ACTIVEX_BIN, CONTENT_TYPE_ACTIVEX_XML, CONTENT_TYPE_DIGITAL_SIGNATURE_CERTIFICATE,
    CONTENT_TYPE_DIGITAL_SIGNATURE_ORIGIN, CONTENT_TYPE_DIGITAL_SIGNATURE_XML,
    CONTENT_TYPE_FONT_TABLE, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_ODTTF, CONTENT_TYPE_RELS,
    CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, CONTENT_TYPE_TTF, CONTENT_TYPE_VBA_DATA,
    CONTENT_TYPE_VBA_PROJECT, ContentTypeIndex, MAX_PACKAGE_RELATIONSHIPS, PackageKind,
    REL_TYPE_ACTIVEX_CONTROL_BINARY, REL_TYPE_CONTROL, REL_TYPE_DIGITAL_SIGNATURE,
    REL_TYPE_DIGITAL_SIGNATURE_CERTIFICATE, REL_TYPE_DIGITAL_SIGNATURE_ORIGIN, REL_TYPE_FONT,
    REL_TYPE_FONT_TABLE, REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
    REL_TYPE_STYLES, REL_TYPE_VBA_DATA, REL_TYPE_VBA_PROJECT, REL_TYPE_VBA_PROJECT_SIGNATURE,
    Relationship, RelationshipSet, TargetMode, is_conventional_mime, is_modeled_xml_part,
    is_payload_relationship_type, is_valid_mime,
};
use crate::opc_names::{
    normalize_part_name, part_name_key, rels_owner_of, rels_part_for, resolve_internal_target,
};
use crate::ops::WmlBuilder;
use crate::package::OoxmlPackage;
use crate::serialize::serialize_ooxml_part;
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart,
    OoxmlText, build_ooxml_part, validate_part,
};
use crate::xml::{NamespaceBinding, read_xml_bounded};
use crate::xml_util::{is_valid_xml_text, is_xml_ncname};

const CONTENT_TYPES_KEY: &str = "[content_types].xml";

fn pkg_err(code: PackageInvariantCode, message: impl Into<String>) -> StoreError {
    StoreError::PackageInvariant {
        code,
        message: message.into(),
    }
}

fn is_content_types_key(part_id: &PartId) -> bool {
    part_name_key(part_id.as_str()) == CONTENT_TYPES_KEY
}

fn is_rels_part_id(part_id: &PartId) -> bool {
    let s = part_id.as_str();
    let tail = s.rsplit_once('/').map_or(s, |(_, f)| f);
    let suffix = b".rels";
    let bytes = tail.as_bytes();
    (bytes.len() >= suffix.len()
        && bytes[bytes.len() - suffix.len()..].eq_ignore_ascii_case(suffix))
        || s.split('/').any(|seg| seg.eq_ignore_ascii_case("_rels"))
}

fn validate_writable_part_id(part_id: &PartId) -> Result<(), StoreError> {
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

fn validate_part_entries(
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

fn collect_required_validation_targets(pkg: &OoxmlPackage) -> (Vec<PartId>, Vec<PartId>) {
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

fn find_part_key_case_insensitive(
    parts: &BTreeMap<PartId, OoxmlPart>,
    key: &str,
) -> Option<PartId> {
    parts
        .keys()
        .find(|id| part_name_key(id.as_str()) == key)
        .cloned()
}

fn find_raw_key_case_insensitive(parts: &BTreeMap<PartId, Vec<u8>>, key: &str) -> Option<PartId> {
    parts
        .keys()
        .find(|id| part_name_key(id.as_str()) == key)
        .cloned()
}

fn unprefixed_attr<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    elem.attr(&XmlNamespace::None, local)
}

fn make_generic_elem(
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

fn sync_default_children(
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

fn sync_override_children(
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

fn empty_rels_part(rels_id: PartId) -> OoxmlPart {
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

fn allocate_relationship_id(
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

fn append_relationship_node(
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

fn remove_relationship_nodes(rels_part: &OoxmlPart, doomed_ids: &HashSet<String>) -> OoxmlPart {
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

fn add_relationship_inner(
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

fn is_vba_rel_type(rel_type: &str) -> bool {
    rel_type == REL_TYPE_VBA_PROJECT
        || rel_type == REL_TYPE_VBA_DATA
        || rel_type == REL_TYPE_VBA_PROJECT_SIGNATURE
}

fn is_vba_part_candidate(pkg: &OoxmlPackage, part_id: &PartId) -> bool {
    let key = part_name_key(part_id.as_str());
    if matches!(
        key.as_str(),
        "word/vbaproject.bin" | "word/vbadata.xml" | "word/vbaprojectsignature.bin"
    ) {
        return true;
    }
    pkg.content_types().resolve(part_id.as_str()).is_some_and(|ct| {
        ct.eq_ignore_ascii_case(CONTENT_TYPE_VBA_PROJECT)
            || ct.eq_ignore_ascii_case(CONTENT_TYPE_VBA_DATA)
    })
}

fn collect_vba_part_ids(pkg: &OoxmlPackage) -> Vec<PartId> {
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
        let matches_ct = pkg.content_types().resolve(part_id.as_str()).is_some_and(|ct| {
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

fn cleanup_unused_vba_default_types(pkg: &mut OoxmlPackage) -> Result<bool, StoreError> {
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

fn is_digital_signature_rel_type(rel_type: &str) -> bool {
    rel_type == REL_TYPE_DIGITAL_SIGNATURE_ORIGIN
        || rel_type == REL_TYPE_DIGITAL_SIGNATURE
        || rel_type == REL_TYPE_DIGITAL_SIGNATURE_CERTIFICATE
}

fn is_digital_signature_content_type(ct: &str) -> bool {
    ct.eq_ignore_ascii_case(CONTENT_TYPE_DIGITAL_SIGNATURE_ORIGIN)
        || ct.eq_ignore_ascii_case(CONTENT_TYPE_DIGITAL_SIGNATURE_XML)
        || ct.eq_ignore_ascii_case(CONTENT_TYPE_DIGITAL_SIGNATURE_CERTIFICATE)
}

fn is_digital_signature_part_candidate(pkg: &OoxmlPackage, part_id: &PartId) -> bool {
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

fn remove_orphan_signature_parts(pkg: &mut OoxmlPackage) -> bool {
    let orphan_ids: Vec<PartId> = collect_digital_signature_parts(pkg)
        .into_iter()
        .filter(|id| is_rels_part_id(id) || part_name_key(id.as_str()).starts_with("_xmlsignatures/"))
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

fn cleanup_signature_content_types(pkg: &mut OoxmlPackage) -> bool {
    let sig_overrides: Vec<String> = pkg
        .content_types()
        .resolved_overrides()
        .iter()
        .filter(|(key, ct)| key.starts_with("_xmlsignatures/") || is_digital_signature_content_type(ct))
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

/// Result of a schema-ordered `word/settings.xml` child update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsEditOutcome {
    /// Updated `word/settings.xml` part identifier, or `None` when no change occurred.
    pub settings_part_id: Option<PartId>,
    /// Main-document `.rels` part if a `settings` relationship was created or updated.
    pub rels_part_id: Option<PartId>,
}

fn find_main_rel_part_id(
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

fn relative_target_from(owner: &PartId, target: &PartId) -> String {
    match owner.as_str().rsplit_once('/') {
        Some((owner_dir, _)) => {
            let prefix = format!("{owner_dir}/");
            if let Some(rest) = target.as_str().strip_prefix(&prefix) {
                rest.to_owned()
            } else {
                format!("/{}", target.as_str())
            }
        }
        None => target.as_str().to_owned(),
    }
}

fn empty_wml_root_part(part_id: PartId, root_local: &str, content_type: &str) -> OoxmlPart {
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

fn ensure_main_wml_part(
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

fn settings_schema_insert_index(children: &[OoxmlNode], target_local: &str) -> usize {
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

fn subtree_uses_rels_ns(elem: &OoxmlElement) -> bool {
    if elem.namespace == XmlNamespace::Rels
        || elem
            .attributes
            .iter()
            .any(|a| a.namespace == XmlNamespace::Rels)
    {
        return true;
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|c| subtree_uses_rels_ns(c))
}

pub(crate) fn adapt_wml_subtree(
    elem: &OoxmlElement,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    bind_wml_here: bool,
    bind_rels_here: bool,
) -> Arc<OoxmlElement> {
    let children: Vec<OoxmlNode> = elem
        .children
        .iter()
        .map(|c| match c {
            OoxmlNode::Element(ce) => {
                OoxmlNode::Element(adapt_wml_subtree(ce, builder, alloc, false, false))
            }
            OoxmlNode::Text(t) => OoxmlNode::Text(Arc::new(OoxmlText {
                id: alloc.alloc(),
                value: t.value.clone(),
            })),
        })
        .collect();

    let (prefix_tag, custom_prefix) = if elem.namespace == XmlNamespace::Wml {
        (builder.prefix_tag, builder.custom_prefix.clone())
    } else {
        let own_custom = elem.meta.as_deref().and_then(|m| m.custom_prefix.clone());
        (elem.prefix_tag, own_custom)
    };

    let attributes: Vec<OoxmlAttribute> = elem
        .attributes
        .iter()
        .map(|a| {
            if a.namespace == XmlNamespace::Wml {
                builder.attr(&a.local_name, a.value.as_ref())
            } else {
                a.clone()
            }
        })
        .collect();

    let mut bindings = elem.namespace_bindings().to_vec();
    if bind_wml_here
        && builder.needs_wml_binding
        && !bindings
            .iter()
            .any(|b| b.prefix == "w" && b.namespace == XmlNamespace::Wml)
    {
        bindings.push(NamespaceBinding {
            prefix: "w".to_owned(),
            namespace: XmlNamespace::Wml,
        });
    }
    if bind_rels_here
        && !bindings
            .iter()
            .any(|b| b.prefix == "r" && b.namespace == XmlNamespace::Rels)
    {
        bindings.push(NamespaceBinding {
            prefix: "r".to_owned(),
            namespace: XmlNamespace::Rels,
        });
    }

    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: elem.kind,
        prefix_tag,
        namespace: elem.namespace.clone(),
        local_name: Arc::clone(&elem.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: attributes.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(crate) fn update_settings_element_with<F>(
    pkg: &mut OoxmlPackage,
    local_name: &str,
    mut build: F,
) -> Result<SettingsEditOutcome, StoreError>
where
    F: FnMut(
        &WmlBuilder,
        &mut NodeIdAllocator,
        Option<&Arc<OoxmlElement>>,
    ) -> Option<Arc<OoxmlElement>>,
{
    let main_id = pkg.main_part_id().clone();
    let rels_id = rels_part_for(Some(&main_id))?;
    let prev_rels_root = pkg.part(&rels_id).map(|p| Arc::clone(&p.root));

    let existing_part_id = settings_part_id(pkg);
    if existing_part_id.is_none() {
        let mut temp_alloc = NodeIdAllocator::new();
        let temp_builder = WmlBuilder::for_bindings(&[NamespaceBinding {
            prefix: "w".to_owned(),
            namespace: XmlNamespace::Wml,
        }]);
        let preview = build(&temp_builder, &mut temp_alloc, None);
        if preview.is_none() {
            return Ok(SettingsEditOutcome {
                settings_part_id: None,
                rels_part_id: None,
            });
        }
    }

    let part_id = ensure_settings_part(pkg)?;
    let part = pkg
        .part(&part_id)
        .ok_or_else(|| StoreError::MissingPart(part_id.clone()))?
        .clone();

    let existing_elem = part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local_name));
    let builder = WmlBuilder::for_part(&part);
    let mut alloc = NodeIdAllocator::from_part(&part);
    let next_elem = build(&builder, &mut alloc, existing_elem);

    let had_existing = existing_elem.is_some();
    if next_elem.is_none() && !had_existing {
        let rels_changed = pkg.part(&rels_id).is_some_and(|p| {
            prev_rels_root
                .as_ref()
                .is_none_or(|pr| !Arc::ptr_eq(pr, &p.root))
        });
        return Ok(SettingsEditOutcome {
            settings_part_id: None,
            rels_part_id: rels_changed.then_some(rels_id),
        });
    }

    let mut next_root_bindings: Option<Vec<NamespaceBinding>> = None;
    let mut next_children: Vec<OoxmlNode> = part
        .root
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml(local_name)))
        .cloned()
        .collect();

    if let Some(elem) = next_elem {
        let root_bindings = part.root.namespace_bindings();
        let has_r_rels = root_bindings
            .iter()
            .any(|b| b.prefix == "r" && b.namespace == XmlNamespace::Rels);
        let has_r_conflict = !has_r_rels && root_bindings.iter().any(|b| b.prefix == "r");
        let uses_rels = subtree_uses_rels_ns(&elem);
        let bind_rels_on_child = uses_rels && has_r_conflict;
        if uses_rels && !has_r_rels && !has_r_conflict {
            let mut bindings = root_bindings.to_vec();
            bindings.push(NamespaceBinding {
                prefix: "r".to_owned(),
                namespace: XmlNamespace::Rels,
            });
            next_root_bindings = Some(bindings);
        }
        let adapted = adapt_wml_subtree(&elem, &builder, &mut alloc, true, bind_rels_on_child);
        let pos = settings_schema_insert_index(&next_children, local_name);
        next_children.insert(pos, OoxmlNode::Element(adapted));
    }

    let next_root = if let Some(bindings) = next_root_bindings {
        let custom_prefix = part
            .root
            .meta
            .as_deref()
            .and_then(|m| m.custom_prefix.clone());
        Arc::new(OoxmlElement {
            id: part.root.id,
            kind: part.root.kind,
            prefix_tag: part.root.prefix_tag,
            namespace: part.root.namespace.clone(),
            local_name: Arc::clone(&part.root.local_name),
            meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
            attributes: part.root.attributes.clone(),
            children: next_children.into_boxed_slice(),
        })
    } else {
        part.root.with_children(next_children)
    };

    let updated = OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: next_root,
    };
    ensure_part(pkg, updated)?;

    let rels_changed = pkg.part(&rels_id).is_some_and(|p| {
        prev_rels_root
            .as_ref()
            .is_none_or(|pr| !Arc::ptr_eq(pr, &p.root))
    });
    Ok(SettingsEditOutcome {
        settings_part_id: Some(part_id),
        rels_part_id: rels_changed.then_some(rels_id),
    })
}

/// Inserts, replaces, or removes a `<w:{local_name}>` child in `word/settings.xml` in `CT_Settings` order.
///
/// Passing `element = None` removes `<w:{local_name}>` if present and is a no-op when
/// `word/settings.xml` does not exist.
pub fn upsert_settings_element(
    pkg: &mut OoxmlPackage,
    local_name: &str,
    element: Option<OoxmlElement>,
) -> Result<SettingsEditOutcome, StoreError> {
    let elem = element.map(Arc::new);
    update_settings_element_with(pkg, local_name, move |_, _, _| elem.clone())
}

/// Style slot of an embedded font entry inside `<w:font>` in `word/fontTable.xml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EmbeddedFontSlot {
    /// Regular face (`<w:embedRegular>`).
    Regular,
    /// Bold face (`<w:embedBold>`).
    Bold,
    /// Italic face (`<w:embedItalic>`).
    Italic,
    /// Bold-italic face (`<w:embedBoldItalic>`).
    BoldItalic,
}

impl EmbeddedFontSlot {
    /// Returns the OOXML `CT_Font` child local name for this face slot.
    #[must_use]
    pub const fn as_wml_local(self) -> &'static str {
        match self {
            Self::Regular => "embedRegular",
            Self::Bold => "embedBold",
            Self::Italic => "embedItalic",
            Self::BoldItalic => "embedBoldItalic",
        }
    }
}

/// Embedded ODTTF/TTF font payload ready to write into `word/fonts/*` and `word/fontTable.xml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbeddedFontAsset {
    /// Font family name (`<w:font w:name="...">`).
    pub family: String,
    /// Regular/Bold/Italic/BoldItalic face slot.
    pub slot: EmbeddedFontSlot,
    /// Braced GUID (`{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}`) when obfuscated as `.odttf`, or `None` for plain `.ttf`.
    pub font_key_guid: Option<String>,
    /// True when the embedded SFNT was subsetted to document glyphs.
    pub subsetted: bool,
    /// Raw `.odttf` (obfuscated) or `.ttf` bytes (`<= 32 MiB`).
    pub bytes: Vec<u8>,
}

const CT_FONT_CHILD_SEQUENCE: &[&str] = &[
    "altName",
    "panose1",
    "charset",
    "family",
    "notTrueType",
    "pitch",
    "sig",
    "embedRegular",
    "embedBold",
    "embedItalic",
    "embedBoldItalic",
];

fn font_child_rank(elem: &OoxmlElement) -> usize {
    if elem.namespace == XmlNamespace::Wml
        && let Some(pos) = CT_FONT_CHILD_SEQUENCE
            .iter()
            .position(|&name| name == elem.local_name.as_ref())
    {
        return pos;
    }
    CT_FONT_CHILD_SEQUENCE.len()
}

fn ensure_font_table_part(pkg: &mut OoxmlPackage) -> Result<PartId, StoreError> {
    let main_id = pkg.main_part_id().clone();
    if let Some(rel) = pkg
        .relationships()
        .find_by_type(Some(&main_id), REL_TYPE_FONT_TABLE)
        && rel.target_mode == TargetMode::Internal
        && let Some(target) = &rel.resolved_target
        && pkg.part(target).is_some()
    {
        return Ok(target.clone());
    }
    let font_table_id = PartId::new("word/fontTable.xml").map_err(|err| {
        pkg_err(
            PackageInvariantCode::InvalidPartName,
            format!("invalid fontTable part id: {err}"),
        )
    })?;
    if pkg.part(&font_table_id).is_none() {
        let mut alloc = NodeIdAllocator::new();
        let root = Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from("fonts"),
            meta: ElementMeta::from_parts(
                None,
                Arc::from([
                    NamespaceBinding {
                        prefix: "w".to_owned(),
                        namespace: XmlNamespace::Wml,
                    },
                    NamespaceBinding {
                        prefix: "r".to_owned(),
                        namespace: XmlNamespace::Rels,
                    },
                ]),
            ),
            attributes: Box::new([]),
            children: Box::new([]),
        });
        ensure_part(
            pkg,
            OoxmlPart {
                part_id: font_table_id.clone(),
                content_type: CONTENT_TYPE_FONT_TABLE.to_owned(),
                root,
            },
        )?;
    }
    let has_rel = pkg
        .relationships()
        .find_by_type(Some(&main_id), REL_TYPE_FONT_TABLE)
        .is_some();
    if !has_rel {
        add_relationship(
            pkg,
            Some(&main_id),
            REL_TYPE_FONT_TABLE,
            "fontTable.xml",
            TargetMode::Internal,
        )?;
    }
    Ok(font_table_id)
}

fn allocate_font_part_id(pkg: &OoxmlPackage, ext: &str) -> Result<PartId, StoreError> {
    for idx in 1..=10_000usize {
        let candidate = format!("word/fonts/font{idx}.{ext}");
        let key = part_name_key(&candidate);
        let used = pkg.parts.keys().any(|k| part_name_key(k.as_str()) == key)
            || pkg
                .raw_parts
                .keys()
                .any(|k| part_name_key(k.as_str()) == key);
        if !used {
            return PartId::new(candidate).map_err(|err| {
                pkg_err(
                    PackageInvariantCode::InvalidPartName,
                    format!("invalid font part name: {err}"),
                )
            });
        }
    }
    Err(pkg_err(
        PackageInvariantCode::InvalidPartName,
        "exhausted embedded font part slots".to_owned(),
    ))
}

fn upsert_font_embed_entry(
    font_table: &OoxmlPart,
    asset: &EmbeddedFontAsset,
    rel_id: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (OoxmlPart, Vec<String>) {
    let slot_local = asset.slot.as_wml_local();
    let mut embed_attrs = vec![OoxmlAttribute::new(
        XmlNamespace::Rels,
        "id",
        Some(Arc::from("r")),
        rel_id.to_owned(),
    )];
    if let Some(key) = asset.font_key_guid.as_deref() {
        embed_attrs.push(builder.attr("fontKey", key));
    }
    if asset.subsetted {
        embed_attrs.push(builder.attr("subsetted", "1"));
    }
    let embed_elem = builder.generic_wml(alloc.alloc(), slot_local, embed_attrs, Vec::new());

    let mut replaced_rids = Vec::new();
    let mut found_family = false;
    let mut next_fonts: Vec<OoxmlNode> = font_table
        .root
        .children
        .iter()
        .map(|node| {
            let Some(font_el) = node.as_element() else {
                return node.clone();
            };
            if !font_el.is_wml("font")
                || !font_el
                    .wml_attr("name")
                    .is_some_and(|n| n.eq_ignore_ascii_case(&asset.family))
            {
                return node.clone();
            }
            found_family = true;
            let mut ch: Vec<OoxmlNode> = Vec::with_capacity(font_el.children.len() + 1);
            for child in &font_el.children {
                if let Some(el) = child.as_element()
                    && el.is_wml(slot_local)
                {
                    if let Some(old_rid) = el.attr(&XmlNamespace::Rels, "id") {
                        replaced_rids.push(old_rid.to_owned());
                    }
                    continue;
                }
                ch.push(child.clone());
            }
            let rank = font_child_rank(&embed_elem);
            let pos = ch
                .iter()
                .position(|c| c.as_element().is_none_or(|e| font_child_rank(e) > rank))
                .unwrap_or(ch.len());
            ch.insert(pos, OoxmlNode::Element(Arc::clone(&embed_elem)));
            OoxmlNode::Element(font_el.with_children(ch))
        })
        .collect();

    if !found_family {
        let new_font = builder.generic_wml(
            alloc.alloc(),
            "font",
            vec![builder.attr("name", asset.family.as_str())],
            vec![OoxmlNode::Element(embed_elem)],
        );
        next_fonts.push(OoxmlNode::Element(new_font));
    }

    let mut bindings = font_table.root.namespace_bindings().to_vec();
    if !bindings.iter().any(|b| b.prefix == "r") {
        bindings.push(NamespaceBinding {
            prefix: "r".to_owned(),
            namespace: XmlNamespace::Rels,
        });
    }
    let custom_prefix = font_table
        .root
        .meta
        .as_deref()
        .and_then(|m| m.custom_prefix.clone());
    let next_root = Arc::new(OoxmlElement {
        id: font_table.root.id,
        kind: font_table.root.kind,
        prefix_tag: font_table.root.prefix_tag,
        namespace: font_table.root.namespace.clone(),
        local_name: Arc::clone(&font_table.root.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: font_table.root.attributes.clone(),
        children: next_fonts.into_boxed_slice(),
    });
    (
        OoxmlPart {
            part_id: font_table.part_id.clone(),
            content_type: font_table.content_type.clone(),
            root: next_root,
        },
        replaced_rids,
    )
}

fn cleanup_replaced_font_rids(
    pkg: &mut OoxmlPackage,
    font_table_id: &PartId,
    replaced_rids: &[String],
    keep_part_id: &PartId,
) -> Result<(), StoreError> {
    let keep_key = part_name_key(keep_part_id.as_str());
    for old_rid in replaced_rids {
        let old_target = pkg
            .relationships()
            .for_owner(Some(font_table_id))
            .iter()
            .find(|r| r.id == *old_rid)
            .and_then(|r| r.resolved_target.clone());
        let _ = remove_relationship(pkg, Some(font_table_id), old_rid)?;
        if let Some(old_part) = old_target {
            let old_key = part_name_key(old_part.as_str());
            if old_key != keep_key
                && !pkg.relationships().all().any(|r| {
                    r.resolved_target
                        .as_ref()
                        .is_some_and(|t| part_name_key(t.as_str()) == old_key)
                })
            {
                let _ = remove_part(pkg, &old_part)?;
            }
        }
    }
    Ok(())
}

/// Writes embedded font payloads (`word/fonts/fontN.odttf`) into `pkg`, updating `word/fontTable.xml`,
/// `word/_rels/fontTable.xml.rels`, `[Content_Types].xml`, and `word/settings.xml` (`embedTrueTypeFonts`).
pub fn write_embedded_fonts_to_package(
    pkg: &mut OoxmlPackage,
    assets: &[EmbeddedFontAsset],
) -> Result<Vec<PartId>, StoreError> {
    if assets.is_empty() {
        return Ok(Vec::new());
    }
    let font_table_id = ensure_font_table_part(pkg)?;
    let mut touched = vec![font_table_id.clone()];
    let mut any_subsetted = false;

    for asset in assets {
        let is_odttf = asset.font_key_guid.is_some();
        let (ext, ct) = if is_odttf {
            ("odttf", CONTENT_TYPE_ODTTF)
        } else {
            ("ttf", CONTENT_TYPE_TTF)
        };
        let font_part_id = allocate_font_part_id(pkg, ext)?;
        ensure_raw_part(pkg, font_part_id.clone(), ct, asset.bytes.clone())?;
        let rel_target = font_part_id
            .as_str()
            .strip_prefix("word/")
            .unwrap_or(font_part_id.as_str());
        let rid = add_relationship(
            pkg,
            Some(&font_table_id),
            REL_TYPE_FONT,
            rel_target,
            TargetMode::Internal,
        )?;
        let cur_ft = pkg
            .part(&font_table_id)
            .ok_or_else(|| {
                pkg_err(
                    PackageInvariantCode::InvalidPartName,
                    "missing fontTable part".to_owned(),
                )
            })?
            .clone();
        let builder = WmlBuilder::for_part(&cur_ft);
        let mut alloc = NodeIdAllocator::from_part(&cur_ft);
        let (updated_ft, replaced_rids) =
            upsert_font_embed_entry(&cur_ft, asset, &rid, &builder, &mut alloc);
        ensure_part(pkg, updated_ft)?;
        cleanup_replaced_font_rids(pkg, &font_table_id, &replaced_rids, &font_part_id)?;
        if !touched.contains(&font_part_id) {
            touched.push(font_part_id);
        }
        any_subsetted |= asset.subsetted;
    }

    let settings_outcome =
        update_settings_element_with(pkg, "embedTrueTypeFonts", |builder, alloc, _| {
            Some(builder.generic_wml(alloc.alloc(), "embedTrueTypeFonts", Vec::new(), Vec::new()))
        })?;
    if let Some(sp) = settings_outcome.settings_part_id
        && !touched.contains(&sp)
    {
        touched.push(sp);
    }
    if any_subsetted {
        let sub_outcome =
            update_settings_element_with(pkg, "saveSubsetFonts", |builder, alloc, _| {
                Some(builder.generic_wml(alloc.alloc(), "saveSubsetFonts", Vec::new(), Vec::new()))
            })?;
        if let Some(sp) = sub_outcome.settings_part_id
            && !touched.contains(&sp)
        {
            touched.push(sp);
        }
    }
    if let Ok(ft_rels) = rels_part_for(Some(&font_table_id))
        && pkg.part(&ft_rels).is_some()
        && !touched.contains(&ft_rels)
    {
        touched.push(ft_rels);
    }
    validate_package_invariants(pkg)?;
    Ok(touched)
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{PartId, ResourceLimits};

    use super::{
        add_relationship, ensure_part, ensure_raw_part, has_vba_macros, list_activex_parts,
        remove_part, remove_relationship, set_main_document_content_type, strip_vba_macros,
        validate_package_invariants,
    };
    use crate::errors::{PackageInvariantCode, StoreError, WarningCollector};
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
    use crate::opc::{
        CONTENT_TYPE_ACTIVEX_BIN, CONTENT_TYPE_DIGITAL_SIGNATURE_CERTIFICATE,
        CONTENT_TYPE_DIGITAL_SIGNATURE_ORIGIN, CONTENT_TYPE_DIGITAL_SIGNATURE_XML,
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS,
        CONTENT_TYPE_TEMPLATE_MAIN, CONTENT_TYPE_VBA_DATA, CONTENT_TYPE_VBA_PROJECT,
        CONTENT_TYPE_XML, PackageKind, REL_TYPE_DIGITAL_SIGNATURE,
        REL_TYPE_DIGITAL_SIGNATURE_CERTIFICATE, REL_TYPE_DIGITAL_SIGNATURE_ORIGIN, REL_TYPE_IMAGE,
        REL_TYPE_NUMBERING, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_VBA_DATA, REL_TYPE_VBA_PROJECT,
        TargetMode, write_zip_deterministic,
    };
    use crate::package::OoxmlPackage;
    use crate::tree::build_ooxml_part;
    use crate::xml::read_xml_bounded;

    #[test]
    fn preserves_ignored_mime_non_required_raw_part_across_content_type_edits() {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/customXml/item1.bin" ContentType="notamime"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let raw_custom = b"custom-raw-payload";
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("customXml/item1.bin".to_owned(), raw_custom),
        ])
        .unwrap();

        let (mut pkg, warnings) =
            OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        assert!(!warnings.is_empty());
        validate_package_invariants(&pkg).expect("ignored MIME on unreferenced raw part valid");

        let custom_id = PartId::new("customXml/item1.bin").unwrap();
        assert_eq!(pkg.raw_part(&custom_id), Some(raw_custom.as_slice()));

        let png_id = PartId::new("word/media/image1.png").unwrap();
        ensure_raw_part(&mut pkg, png_id.clone(), "image/png", vec![1, 2, 3, 4]).unwrap();

        let saved = pkg.to_bytes().unwrap();
        let (reopened, reopened_warnings) =
            OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
        assert_eq!(reopened.raw_part(&custom_id), Some(raw_custom.as_slice()));
        assert_eq!(reopened.raw_part(&png_id), Some([1u8, 2, 3, 4].as_slice()));
        assert!(
            reopened_warnings
                .iter()
                .any(|w| w.message.contains("notamime")),
            "expected ignored invalid MIME override to be preserved in [Content_Types].xml"
        );
    }

    #[test]
    fn package_edit_keeps_parts_rels_and_content_types_synchronized() {
        let mut pkg = OoxmlPackage::new_blank();

        // Add modeled part word/numbering.xml + relationship from word/document.xml.
        let num_id = PartId::new("word/numbering.xml").unwrap();
        let num_xml = format!(r#"<w:numbering xmlns:w="{WML_NS}"/>"#);
        let raw_num = read_xml_bounded(num_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
        let mut warnings = WarningCollector::new(16);
        let num_part = build_ooxml_part(
            num_id.clone(),
            CONTENT_TYPE_NUMBERING,
            &raw_num,
            &mut warnings,
        )
        .unwrap();
        ensure_part(&mut pkg, num_part).expect("ensure numbering part");
        let main_id = pkg.main_part_id().clone();
        let num_rid = add_relationship(
            &mut pkg,
            Some(&main_id),
            REL_TYPE_NUMBERING,
            "numbering.xml",
            TargetMode::Internal,
        )
        .expect("add numbering rel");

        // Add raw PNG part + image relationship.
        let img_id = PartId::new("word/media/image1.png").unwrap();
        let png = b"\x89PNG\r\n\x1a\nDATA".to_vec();
        ensure_raw_part(&mut pkg, img_id.clone(), "image/png", png.clone()).expect("ensure png");
        let img_rid = add_relationship(
            &mut pkg,
            Some(&main_id),
            REL_TYPE_IMAGE,
            "media/image1.png",
            TargetMode::Internal,
        )
        .expect("add img rel");
        validate_package_invariants(&pkg).expect("invariants valid after adds");

        // Save, reopen, and verify everything survived.
        let saved = pkg.to_bytes().unwrap();
        let (mut reopened, rw) =
            OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
        assert!(rw.is_empty());
        assert!(reopened.part(&num_id).is_some());
        assert_eq!(reopened.raw_part(&img_id), Some(png.as_slice()));
        assert!(
            reopened
                .relationships()
                .find_by_id(Some(&main_id), &num_rid)
                .is_some()
        );
        assert!(
            reopened
                .relationships()
                .find_by_id(Some(&main_id), &img_rid)
                .is_some()
        );

        // Remove raw image part -> incoming rel and raw bytes both disappear cleanly.
        assert!(remove_part(&mut reopened, &img_id).expect("remove png"));
        assert!(reopened.raw_part(&img_id).is_none());
        assert!(
            reopened
                .relationships()
                .find_by_id(Some(&main_id), &img_rid)
                .is_none()
        );
        validate_package_invariants(&reopened).expect("invariants valid after remove_part");

        // Switch document -> template -> round trip.
        set_main_document_content_type(&mut reopened, PackageKind::Template)
            .expect("switch to template");
        assert_eq!(reopened.package_kind(), PackageKind::Template);
        let tpl_bytes = reopened.to_bytes().unwrap();
        let (tpl_reopened, _) =
            OoxmlPackage::from_bytes(&tpl_bytes, &ResourceLimits::DEFAULT).unwrap();
        assert_eq!(tpl_reopened.package_kind(), PackageKind::Template);

        // Remove relationship directly.
        assert!(
            remove_relationship(&mut reopened, Some(&main_id), &num_rid)
                .unwrap()
                .is_some()
        );
        assert!(
            reopened
                .relationships()
                .find_by_id(Some(&main_id), &num_rid)
                .is_none()
        );

        // Reserved part names must fail closed.
        let bad_id = PartId::new("[Content_Types].xml").unwrap();
        assert!(matches!(
            ensure_raw_part(&mut reopened, bad_id, "application/octet-stream", vec![]),
            Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::InvalidPartName,
                ..
            })
        ));
    }

    #[test]
    fn remove_part_clears_stale_rels_override_when_part_uses_default_extension() {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="txt" ContentType="text/plain"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/customXml/_rels/item1.txt.rels" ContentType="{CONTENT_TYPE_RELS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let item_rels = format!(r#"<Relationships xmlns="{OPC_RELS_NS}"/>"#);
        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("customXml/item1.txt".to_owned(), b"hello"),
            (
                "customXml/_rels/item1.txt.rels".to_owned(),
                item_rels.as_bytes(),
            ),
        ])
        .unwrap();

        let (mut pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let item_id = PartId::new("customXml/item1.txt").unwrap();
        let item_rels_id = PartId::new("customXml/_rels/item1.txt.rels").unwrap();
        assert!(pkg.raw_part(&item_id).is_some());
        assert!(pkg.part(&item_rels_id).is_some());

        assert!(remove_part(&mut pkg, &item_id).unwrap());
        assert!(pkg.raw_part(&item_id).is_none());
        assert!(pkg.part(&item_rels_id).is_none());
        assert!(!pkg.content_types().overrides().iter().any(|o| {
            o.part_name
                .eq_ignore_ascii_case("/customXml/_rels/item1.txt.rels")
        }));

        let saved = pkg.to_bytes().unwrap();
        let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
        assert!(
            !reopened.content_types().overrides().iter().any(|o| o
                .part_name
                .eq_ignore_ascii_case("/customXml/_rels/item1.txt.rels")),
            "stale .rels Override must not persist in [Content_Types].xml"
        );
    }

    #[test]
    fn ensure_raw_part_and_remove_part_drop_replaced_or_removed_ignored_mime_records() {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="bin" ContentType="badmime"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/customXml/item1.bin" ContentType="notamime"/><Override PartName="/customXml/item2.bin" ContentType="badoverride"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("customXml/item1.bin".to_owned(), b"one"),
            ("customXml/item2.bin".to_owned(), b"two"),
        ])
        .unwrap();

        let (mut pkg, initial_warnings) =
            OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        assert!(initial_warnings.len() >= 3);

        let item1_id = PartId::new("customXml/item1.bin").unwrap();
        let item2_id = PartId::new("customXml/item2.bin").unwrap();
        let item3_id = PartId::new("customXml/item3.bin").unwrap();

        // Removing item1.bin clears its ignored invalid-MIME Override from [Content_Types].xml.
        assert!(remove_part(&mut pkg, &item1_id).unwrap());
        let after_remove_bytes = pkg.to_bytes().unwrap();
        let (mut after_remove, after_remove_warnings) =
            OoxmlPackage::from_bytes(&after_remove_bytes, &ResourceLimits::DEFAULT).unwrap();
        assert!(
            !after_remove_warnings
                .iter()
                .any(|w| w.message.contains("notamime")),
            "removed ignored-MIME Override must not persist in [Content_Types].xml"
        );

        // Replacing item2.bin and adding item3.bin clears ignored Override + Default for .bin.
        ensure_raw_part(
            &mut after_remove,
            item2_id.clone(),
            "application/octet-stream",
            b"fixed2".to_vec(),
        )
        .unwrap();
        ensure_raw_part(
            &mut after_remove,
            item3_id.clone(),
            "application/octet-stream",
            b"fixed3".to_vec(),
        )
        .unwrap();

        let final_bytes = after_remove.to_bytes().unwrap();
        let (reopened, reopened_warnings) =
            OoxmlPackage::from_bytes(&final_bytes, &ResourceLimits::DEFAULT).unwrap();
        assert!(
            reopened_warnings.is_empty(),
            "replaced ignored-MIME records must not leak: {reopened_warnings:?}"
        );
        assert_eq!(
            reopened.content_types().resolve(item2_id.as_str()),
            Some("application/octet-stream")
        );
        assert_eq!(
            reopened.content_types().resolve(item3_id.as_str()),
            Some("application/octet-stream")
        );
        assert_eq!(
            reopened
                .content_types()
                .defaults()
                .iter()
                .filter(|d| d.extension.eq_ignore_ascii_case("bin"))
                .count(),
            1
        );
        assert!(
            reopened
                .content_types()
                .overrides()
                .iter()
                .filter(|o| o.part_name.eq_ignore_ascii_case("/customXml/item2.bin"))
                .count()
                <= 1
        );
    }

    #[test]
    fn ensure_part_rejects_mismatched_package_kind_on_main_part() {
        let mut doc_pkg = OoxmlPackage::new_blank();
        let main_id = doc_pkg.main_part_id().clone();
        let mut warnings = WarningCollector::new(16);
        let doc_xml =
            format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let raw_doc = read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();

        let tpl_part = build_ooxml_part(
            main_id.clone(),
            CONTENT_TYPE_TEMPLATE_MAIN,
            &raw_doc,
            &mut warnings,
        )
        .unwrap();
        assert!(matches!(
            ensure_part(&mut doc_pkg, tpl_part),
            Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::InvalidContentType,
                ..
            })
        ));

        let generic_xml_part =
            build_ooxml_part(main_id.clone(), CONTENT_TYPE_XML, &raw_doc, &mut warnings).unwrap();
        assert!(matches!(
            ensure_part(&mut doc_pkg, generic_xml_part),
            Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::InvalidContentType,
                ..
            })
        ));
        validate_package_invariants(&doc_pkg).expect("rejected ensure_part leaves package valid");

        // Matching PackageKind succeeds on both Document and Template packages.
        let matching_doc =
            build_ooxml_part(main_id, CONTENT_TYPE_DOCUMENT_MAIN, &raw_doc, &mut warnings).unwrap();
        ensure_part(&mut doc_pkg, matching_doc).expect("matching Document main part succeeds");

        let mut tpl_pkg = OoxmlPackage::new_blank_template();
        let tpl_main_id = tpl_pkg.main_part_id().clone();
        let mismatched_doc = build_ooxml_part(
            tpl_main_id,
            CONTENT_TYPE_DOCUMENT_MAIN,
            &raw_doc,
            &mut warnings,
        )
        .unwrap();
        assert!(matches!(
            ensure_part(&mut tpl_pkg, mismatched_doc),
            Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::InvalidContentType,
                ..
            })
        ));
    }

    #[test]
    fn strip_vba_macros_removes_vba_parts_rels_and_content_types_cleanly() {
        let mut pkg = OoxmlPackage::new_blank_macro_document();
        assert_eq!(pkg.package_kind(), PackageKind::MacroDocument);

        let vba_id = PartId::new("word/vbaProject.bin").unwrap();
        let vba_data_id = PartId::new("word/vbaData.xml").unwrap();
        let activex_id = PartId::new("word/activeX/activeX1.bin").unwrap();
        let main_id = pkg.main_part_id().clone();

        ensure_raw_part(
            &mut pkg,
            vba_id.clone(),
            CONTENT_TYPE_VBA_PROJECT,
            b"\xD0\xCF\x11\xE0FAKE_VBA".to_vec(),
        )
        .unwrap();
        let mut warnings = WarningCollector::new(16);
        let vba_data_xml = read_xml_bounded(
            br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><wne:vbaSuppData xmlns:wne="http://schemas.microsoft.com/office/word/2006/wordml"/>"#,
            &ResourceLimits::DEFAULT,
        )
        .unwrap();
        let vba_data_part = build_ooxml_part(
            vba_data_id.clone(),
            CONTENT_TYPE_VBA_DATA,
            &vba_data_xml,
            &mut warnings,
        )
        .unwrap();
        ensure_part(&mut pkg, vba_data_part).unwrap();
        ensure_raw_part(
            &mut pkg,
            activex_id.clone(),
            CONTENT_TYPE_ACTIVEX_BIN,
            b"ACTIVEX_BIN".to_vec(),
        )
        .unwrap();

        let _ = add_relationship(
            &mut pkg,
            Some(&main_id),
            REL_TYPE_VBA_PROJECT,
            "vbaProject.bin",
            TargetMode::Internal,
        )
        .unwrap();
        let _ = add_relationship(
            &mut pkg,
            Some(&vba_id),
            REL_TYPE_VBA_DATA,
            "vbaData.xml",
            TargetMode::Internal,
        )
        .unwrap();

        assert!(has_vba_macros(&pkg));
        assert_eq!(list_activex_parts(&pkg), vec![activex_id.clone()]);

        let stripped = strip_vba_macros(&mut pkg).unwrap();
        assert!(stripped);
        assert!(!has_vba_macros(&pkg));
        assert!(pkg.raw_part(&vba_id).is_none());
        assert!(pkg.part(&vba_data_id).is_none());
        assert!(pkg.raw_part(&activex_id).is_some());
        assert!(
            pkg.content_types()
                .resolve("word/vbaProject.bin")
                .is_none()
        );
        assert_ne!(
            pkg.content_types().resolve("word/vbaData.xml"),
            Some(CONTENT_TYPE_VBA_DATA)
        );
        assert!(!pkg.content_types().resolved_overrides().contains_key("word/vbadata.xml"));

        set_main_document_content_type(&mut pkg, PackageKind::Document).unwrap();
        let bytes = pkg.to_bytes().unwrap();
        let (reopened, rw) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        assert!(rw.is_empty());
        assert_eq!(reopened.package_kind(), PackageKind::Document);
        assert!(!has_vba_macros(&reopened));
        assert!(reopened.raw_part(&activex_id).is_some());
    }

    #[test]
    fn digital_signature_detection_listing_and_stripping_roundtrips_cleanly() {
        let mut pkg = OoxmlPackage::new_blank();
        assert!(!pkg.has_digital_signatures());
        assert!(pkg.list_digital_signature_parts().is_empty());
        assert!(!pkg.strip_digital_signatures());

        let origin_id = PartId::new("_xmlsignatures/origin.sigs").unwrap();
        let sig1_id = PartId::new("_xmlsignatures/sig1.xml").unwrap();
        let cert_id = PartId::new("_xmlsignatures/cert.cer").unwrap();

        ensure_raw_part(
            &mut pkg,
            origin_id.clone(),
            CONTENT_TYPE_DIGITAL_SIGNATURE_ORIGIN,
            Vec::new(),
        )
        .unwrap();
        ensure_raw_part(
            &mut pkg,
            cert_id.clone(),
            CONTENT_TYPE_DIGITAL_SIGNATURE_CERTIFICATE,
            b"CERT".to_vec(),
        )
        .unwrap();

        let mut warnings = WarningCollector::new(16);
        let sig_xml = read_xml_bounded(
            br#"<?xml version="1.0" encoding="UTF-8"?><Signature xmlns="http://www.w3.org/2000/09/xmldsig#"/>"#,
            &ResourceLimits::DEFAULT,
        )
        .unwrap();
        let sig_part = build_ooxml_part(
            sig1_id.clone(),
            CONTENT_TYPE_DIGITAL_SIGNATURE_XML,
            &sig_xml,
            &mut warnings,
        )
        .unwrap();
        ensure_part(&mut pkg, sig_part).unwrap();

        let _ = add_relationship(
            &mut pkg,
            None,
            REL_TYPE_DIGITAL_SIGNATURE_ORIGIN,
            "_xmlsignatures/origin.sigs",
            TargetMode::Internal,
        )
        .unwrap();
        let _ = add_relationship(
            &mut pkg,
            Some(&origin_id),
            REL_TYPE_DIGITAL_SIGNATURE,
            "sig1.xml",
            TargetMode::Internal,
        )
        .unwrap();
        let _ = add_relationship(
            &mut pkg,
            Some(&origin_id),
            REL_TYPE_DIGITAL_SIGNATURE_CERTIFICATE,
            "cert.cer",
            TargetMode::Internal,
        )
        .unwrap();

        assert!(pkg.has_digital_signatures());
        let listed = pkg.list_digital_signature_parts();
        assert_eq!(listed.len(), 4);
        assert!(listed.iter().any(|p| p == &origin_id));
        assert!(listed.iter().any(|p| p == &sig1_id));
        assert!(listed.iter().any(|p| p == &cert_id));
        assert!(
            listed
                .iter()
                .any(|p| p.as_str() == "_xmlsignatures/_rels/origin.sigs.rels")
        );

        assert!(pkg.strip_digital_signatures());
        assert!(!pkg.has_digital_signatures());
        assert!(pkg.list_digital_signature_parts().is_empty());
        assert!(!pkg.strip_digital_signatures());
        assert!(pkg.part(&sig1_id).is_none());
        assert!(pkg.raw_part(&origin_id).is_none());
        assert!(pkg.raw_part(&cert_id).is_none());
        assert!(
            pkg.part(&PartId::new("_xmlsignatures/_rels/origin.sigs.rels").unwrap())
                .is_none()
        );
        assert!(
            pkg.relationships()
                .find_by_type(None, REL_TYPE_DIGITAL_SIGNATURE_ORIGIN)
                .is_none()
        );
        assert!(pkg.content_types().resolve("_xmlsignatures/origin.sigs").is_none());
        assert!(pkg.content_types().resolve("_xmlsignatures/cert.cer").is_none());
        assert_ne!(
            pkg.content_types().resolve("_xmlsignatures/sig1.xml"),
            Some(CONTENT_TYPE_DIGITAL_SIGNATURE_XML)
        );
        assert!(
            !pkg.content_types()
                .resolved_overrides()
                .contains_key("_xmlsignatures/sig1.xml")
        );
        pkg.validate_invariants().unwrap();

        let bytes = pkg.to_bytes().unwrap();
        let (reopened, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        assert!(!reopened.has_digital_signatures());
    }

    #[test]
    fn write_embedded_fonts_double_save_removes_orphaned_odttf_parts_and_rels() {
        use super::{EmbeddedFontAsset, EmbeddedFontSlot, write_embedded_fonts_to_package};

        let mut pkg = OoxmlPackage::new_blank();
        let asset_v1 = EmbeddedFontAsset {
            family: "Calibri".to_owned(),
            slot: EmbeddedFontSlot::Regular,
            font_key_guid: Some("{11111111-2222-3333-4444-555555555555}".to_owned()),
            subsetted: true,
            bytes: vec![0x42; 64],
        };
        write_embedded_fonts_to_package(&mut pkg, &[asset_v1]).expect("first embed save");
        let font1 = PartId::new("word/fonts/font1.odttf").unwrap();
        assert!(pkg.raw_part(&font1).is_some());

        let asset_v2 = EmbeddedFontAsset {
            family: "Calibri".to_owned(),
            slot: EmbeddedFontSlot::Regular,
            font_key_guid: Some("{AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE}".to_owned()),
            subsetted: true,
            bytes: vec![0x99; 48],
        };
        write_embedded_fonts_to_package(&mut pkg, &[asset_v2]).expect("second embed save");
        let font2 = PartId::new("word/fonts/font2.odttf").unwrap();
        assert!(
            pkg.raw_part(&font1).is_none(),
            "replaced font1.odttf must be pruned"
        );
        assert!(pkg.raw_part(&font2).is_some());
        let ft_id = PartId::new("word/fontTable.xml").unwrap();
        assert_eq!(
            pkg.relationships().for_owner(Some(&ft_id)).len(),
            1,
            "replaced relationship must be removed"
        );
    }
}
