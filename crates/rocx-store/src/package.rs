use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use rocx_contracts::{EngineError, ImportWarning, ImportWarningKind, PartId, ResourceLimits};
use serde::{Deserialize, Serialize};

use crate::errors::{PackageInvariantCode, StoreError, WarningCollector};
use crate::mce::{MceContext, validate_part_mce};
use crate::namespaces::{
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlConformance, WML_NS, XmlNamespace,
};
use crate::opc::{
    CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, ContentTypeIndex,
    ExternalTargetRecord, PackageKind, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
    REL_TYPE_STYLES, RawZipEntry, RelationshipSet, TargetMode, is_modeled_xml_part,
    is_payload_relationship_type, normalize_strict_relationship_types_detecting,
    parse_content_types, parse_package_relationships,
    parse_package_relationships_with_conformance, read_zip_bounded, write_zip_deterministic,
};
use crate::opc_names::{part_name_key, rels_owner_of};
use crate::package_edit::{
    remove_relationship, sync_content_types_bytes, validate_package_invariants,
};
use crate::serialize::serialize_ooxml_part_with_warnings;
use crate::tree::{OoxmlElement, OoxmlNode, OoxmlPart, build_ooxml_part};
use crate::xml::{read_xml_bounded, read_xml_bounded_with_strict_flag};

/// Maximum number of modeled XML parts allowed in a single opened OPC package.
///
/// Every ActiveX control, chart, or diagram contributes two or more modeled parts (the part and
/// its `.rels`); Word documents with several hundred form controls exceed 512. The cap stays
/// well below `max_package_entries` (10 000), and per-part XML budgets plus `max_package_bytes`
/// still bound total memory.
pub const MAX_XML_PARTS: usize = 4_096;

/// Canonical in-memory OOXML package holding modeled XML trees and untouched binary parts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OoxmlPackage {
    pub(crate) parts: Arc<BTreeMap<PartId, OoxmlPart>>,
    pub(crate) raw_parts: Arc<BTreeMap<PartId, Vec<u8>>>,
    pub(crate) relationships: Arc<RelationshipSet>,
    pub(crate) content_types: Arc<ContentTypeIndex>,
    pub(crate) content_types_xml: Arc<Vec<u8>>,
    pub(crate) main_part_id: PartId,
    pub(crate) package_kind: PackageKind,
    #[serde(default)]
    pub(crate) conformance: OoxmlConformance,
}

impl OoxmlPackage {
    /// Parses a `.docx` or `.dotx` archive into a validated [`OoxmlPackage`].
    pub fn from_bytes(
        bytes: &[u8],
        limits: &ResourceLimits,
    ) -> Result<(Self, Vec<ImportWarning>), StoreError> {
        let zip = read_zip_bounded(bytes, limits)?;
        let mut warnings = WarningCollector::new(limits.max_warnings);

        let ct_entry =
            zip.get("[Content_Types].xml")
                .ok_or_else(|| StoreError::PackageInvariant {
                    code: PackageInvariantCode::MissingContentTypes,
                    message: "package is missing `[Content_Types].xml`".to_owned(),
                })?;
        let content_types = parse_content_types(&ct_entry.bytes, limits, &mut warnings)?;
        let content_types_xml = ct_entry.bytes.clone();

        let mut rels_inputs: Vec<(&PartId, &[u8])> = Vec::new();
        let mut rels_part_ids: Vec<PartId> = Vec::new();
        for entry in &zip.entries {
            if rels_owner_of(&entry.part_id).is_some() {
                rels_inputs.push((&entry.part_id, entry.bytes.as_slice()));
                rels_part_ids.push(entry.part_id.clone());
            }
        }
        let (relationships, rels_conformance) =
            parse_package_relationships_with_conformance(rels_inputs, limits)?;

        let main_rel = relationships
            .find_by_type(None, REL_TYPE_OFFICE_DOCUMENT)
            .ok_or_else(|| StoreError::PackageInvariant {
                code: PackageInvariantCode::MissingMainDocument,
                message: "root `_rels/.rels` is missing `officeDocument` relationship".to_owned(),
            })?;
        if main_rel.target_mode != TargetMode::Internal {
            return Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::MissingMainDocument,
                message: "root `officeDocument` relationship cannot be External".to_owned(),
            });
        }
        let resolved_main =
            main_rel
                .resolved_target
                .as_ref()
                .ok_or_else(|| StoreError::PackageInvariant {
                    code: PackageInvariantCode::MissingMainDocument,
                    message: "unresolved `officeDocument` target".to_owned(),
                })?;
        let main_entry =
            zip.get_by_part_id(resolved_main)
                .ok_or_else(|| StoreError::PackageInvariant {
                    code: PackageInvariantCode::MissingMainDocument,
                    message: format!(
                        "main document part `{}` not found in archive",
                        resolved_main.as_str()
                    ),
                })?;
        let main_part_id = main_entry.part_id.clone();

        let non_payload_targets = collect_non_payload_targets(&zip, &relationships, &main_part_id);
        content_types.validate_required_parts(
            &main_part_id,
            &rels_part_ids,
            &non_payload_targets,
        )?;

        let main_ct = content_types
            .resolve(main_part_id.as_str())
            .ok_or_else(|| StoreError::PackageInvariant {
                code: PackageInvariantCode::InvalidContentType,
                message: format!(
                    "missing content type for main part `{}`",
                    main_part_id.as_str()
                ),
            })?;
        let package_kind = PackageKind::from_content_type(main_ct).ok_or_else(|| {
            StoreError::PackageInvariant {
                code: PackageInvariantCode::InvalidContentType,
                message: format!("unsupported main document content type `{main_ct}`"),
            }
        })?;

        let partitioned =
            partition_zip_entries(&zip, &content_types, &relationships, limits, &mut warnings)?;

        let doc_attr_strict = partitioned
            .parts
            .get(&main_part_id)
            .is_some_and(has_strict_document_conformance_attr);
        let conformance = if rels_conformance == OoxmlConformance::Strict
            || partitioned.saw_strict_xml
            || doc_attr_strict
        {
            OoxmlConformance::Strict
        } else {
            OoxmlConformance::Transitional
        };

        let mut pkg = Self {
            parts: Arc::new(partitioned.parts),
            raw_parts: Arc::new(partitioned.raw_parts),
            relationships: Arc::new(relationships),
            content_types: Arc::new(content_types),
            content_types_xml: Arc::new(content_types_xml),
            main_part_id,
            package_kind,
            conformance,
        };
        drop_orphaned_rels_parts(&mut pkg, &mut warnings);
        drop_dangling_relationships(&mut pkg, &mut warnings)?;
        pkg.validate_invariants()?;
        Ok((pkg, warnings.into_warnings()))
    }

    /// Serializes all modeled XML parts, raw parts, and `[Content_Types].xml` into deterministic
    /// ZIP bytes while preserving [`OoxmlPackage::conformance`].
    pub fn to_bytes(&self) -> Result<Vec<u8>, StoreError> {
        self.to_bytes_with_conformance(self.conformance, 0)
            .map(|(bytes, _)| bytes)
    }

    /// Serializes all modeled XML parts, raw parts, and `[Content_Types].xml` into deterministic
    /// ZIP bytes targeting `conformance`, returning bytes plus bounded diagnostic warnings.
    pub fn to_bytes_with_conformance(
        &self,
        conformance: OoxmlConformance,
        max_warnings: usize,
    ) -> Result<(Vec<u8>, Vec<ImportWarning>), StoreError> {
        self.validate_invariants()?;

        let mut warnings = WarningCollector::new(max_warnings);
        let mut serialized_parts: Vec<(String, Vec<u8>)> = Vec::with_capacity(self.parts.len() + 1);
        for (part_id, part) in self.parts.iter() {
            let xml_bytes =
                serialize_ooxml_part_with_warnings(part, conformance, Some(&mut warnings))?;
            serialized_parts.push((part_id.as_str().to_owned(), xml_bytes));
        }

        let ct_bytes = sync_content_types_bytes(&self.content_types_xml, &self.content_types)?;
        serialized_parts.push(("[Content_Types].xml".to_owned(), ct_bytes));

        let mut entries: Vec<(String, &[u8])> =
            Vec::with_capacity(serialized_parts.len() + self.raw_parts.len());
        for (name, bytes) in &serialized_parts {
            entries.push((name.clone(), bytes.as_slice()));
        }
        for (part_id, bytes) in self.raw_parts.iter() {
            entries.push((part_id.as_str().to_owned(), bytes.as_slice()));
        }

        let zip_bytes = write_zip_deterministic(&entries)?;
        Ok((zip_bytes, warnings.into_warnings()))
    }

    /// Creates a minimal valid blank `.docx` document package.
    #[must_use]
    pub fn new_blank() -> Self {
        build_minimal_blank_package(PackageKind::Document)
    }

    /// Creates a minimal valid blank `.dotx` template package.
    #[must_use]
    pub fn new_blank_template() -> Self {
        build_minimal_blank_package(PackageKind::Template)
    }

    /// Creates a minimal valid blank `.docm` macro-enabled document package.
    #[must_use]
    pub fn new_blank_macro_document() -> Self {
        build_minimal_blank_package(PackageKind::MacroDocument)
    }

    /// Creates a minimal valid blank `.dotm` macro-enabled template package.
    #[must_use]
    pub fn new_blank_macro_template() -> Self {
        build_minimal_blank_package(PackageKind::MacroTemplate)
    }

    /// Looks up a modeled XML part by [`PartId`] (case-insensitive OPC fallback).
    #[must_use]
    pub fn part(&self, part_id: &PartId) -> Option<&OoxmlPart> {
        if let Some(found) = self.parts.get(part_id) {
            return Some(found);
        }
        let target_key = part_name_key(part_id.as_str());
        self.parts
            .iter()
            .find(|(k, _)| part_name_key(k.as_str()) == target_key)
            .map(|(_, v)| v)
    }

    /// Looks up a raw binary part by [`PartId`] (case-insensitive OPC fallback).
    #[must_use]
    pub fn raw_part(&self, part_id: &PartId) -> Option<&[u8]> {
        if let Some(found) = self.raw_parts.get(part_id) {
            return Some(found.as_slice());
        }
        let target_key = part_name_key(part_id.as_str());
        self.raw_parts
            .iter()
            .find(|(k, _)| part_name_key(k.as_str()) == target_key)
            .map(|(_, v)| v.as_slice())
    }

    /// Returns all modeled XML parts keyed by [`PartId`].
    #[must_use]
    pub fn parts(&self) -> &BTreeMap<PartId, OoxmlPart> {
        &self.parts
    }

    /// Returns the main document part (`word/document.xml` or root `officeDocument` target).
    #[must_use]
    pub fn main_part(&self) -> &OoxmlPart {
        self.parts
            .get(&self.main_part_id)
            .expect("OoxmlPackage invariant: main part present")
    }

    /// Returns the canonical [`PartId`] of the main document part.
    #[must_use]
    pub fn main_part_id(&self) -> &PartId {
        &self.main_part_id
    }

    /// Returns whether this package is a `.docx`, `.dotx`, `.docm`, or `.dotm` package.
    #[must_use]
    pub const fn package_kind(&self) -> PackageKind {
        self.package_kind
    }

    /// Returns the detected or configured OOXML conformance (`Transitional` vs `Strict`).
    #[must_use]
    pub const fn conformance(&self) -> OoxmlConformance {
        self.conformance
    }

    /// Sets the OOXML conformance used by default when serializing via [`OoxmlPackage::to_bytes`].
    pub fn set_conformance(&mut self, conformance: OoxmlConformance) {
        self.conformance = conformance;
    }

    /// Returns all non-modeled binary/raw OPC parts keyed by [`PartId`].
    #[must_use]
    pub fn raw_parts(&self) -> &BTreeMap<PartId, Vec<u8>> {
        &self.raw_parts
    }

    /// Returns all parsed internal and external OPC relationships across the package.
    #[must_use]
    pub fn relationships(&self) -> &RelationshipSet {
        &self.relationships
    }

    /// Returns all external relationship targets recorded across the package.
    #[must_use]
    pub fn external_targets(&self) -> &[ExternalTargetRecord] {
        self.relationships.external_targets()
    }

    /// Returns the resolved `[Content_Types].xml` index.
    #[must_use]
    pub fn content_types(&self) -> &ContentTypeIndex {
        &self.content_types
    }

    /// Returns `true` when the package contains OPC digital signature parts (`_xmlsignatures/*`)
    /// or digital signature relationships (`digital-signature/origin`).
    #[must_use]
    pub fn has_digital_signatures(&self) -> bool {
        crate::package_edit::package_has_digital_signatures(self)
    }

    /// Lists all OPC digital signature parts (`_xmlsignatures/*` and digital signature
    /// relationship targets) in deterministic order.
    #[must_use]
    pub fn list_digital_signature_parts(&self) -> Vec<PartId> {
        crate::package_edit::collect_digital_signature_parts(self)
    }

    /// Strips `_xmlsignatures/*`, `origin.sigs.rels`, the `digital-signature/origin` relationship
    /// in `_rels/.rels`, and unused signature `<Override>`/`<Default>` entries.
    ///
    /// Returns `true` if any signature part, relationship, or content-type entry was removed.
    pub fn strip_digital_signatures(&mut self) -> bool {
        crate::package_edit::strip_digital_signatures_impl(self)
    }

    /// Verifies cross-part OPC invariants on the package.
    pub fn validate_invariants(&self) -> Result<(), StoreError> {
        validate_package_invariants(self)
    }

    /// Validates structural bounds and OPC invariants on a deserialized [`OoxmlPackage`].
    pub fn validate_deserialized_invariants(
        &self,
        limits: &ResourceLimits,
    ) -> Result<(), StoreError> {
        if self.parts.len() > MAX_XML_PARTS {
            return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                format!(
                    "modeled XML part count {} exceeds {MAX_XML_PARTS}",
                    self.parts.len()
                ),
            )));
        }
        let total_entries = self.parts.len().saturating_add(self.raw_parts.len());
        if total_entries > limits.max_package_entries {
            return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                format!(
                    "package entry count {total_entries} exceeds {}",
                    limits.max_package_entries
                ),
            )));
        }
        let mut raw_bytes_total = u64::try_from(self.content_types_xml.len()).unwrap_or(u64::MAX);
        for bytes in self.raw_parts.values() {
            raw_bytes_total =
                raw_bytes_total.saturating_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
        }
        let max_pkg_bytes = u64::try_from(limits.max_package_bytes).unwrap_or(u64::MAX);
        if raw_bytes_total > max_pkg_bytes {
            return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                format!(
                    "raw package bytes {raw_bytes_total} exceeds {}",
                    limits.max_package_bytes
                ),
            )));
        }
        if !self.parts.contains_key(&self.main_part_id) {
            return Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::MissingMainDocument,
                message: format!(
                    "deserialized package is missing main part `{}`",
                    self.main_part_id.as_str()
                ),
            });
        }
        for part in self.parts.values() {
            validate_part_tree_bounds(&part.root, limits)?;
        }
        self.validate_invariants()
    }
}

fn validate_part_tree_bounds(
    root: &crate::tree::OoxmlElement,
    limits: &ResourceLimits,
) -> Result<(), StoreError> {
    let mut stack = vec![(root, 1usize)];
    let mut node_count = 0usize;
    while let Some((elem, depth)) = stack.pop() {
        if depth > limits.max_xml_depth {
            return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                format!("XML tree depth {depth} exceeds {}", limits.max_xml_depth),
            )));
        }
        node_count = node_count.saturating_add(1);
        if node_count > limits.max_xml_nodes {
            return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                format!("XML node count exceeds {}", limits.max_xml_nodes),
            )));
        }
        for child in elem.children.iter() {
            match child {
                crate::tree::OoxmlNode::Element(child_elem) => {
                    stack.push((child_elem, depth.saturating_add(1)));
                }
                crate::tree::OoxmlNode::Text(_) => {
                    node_count = node_count.saturating_add(1);
                    if node_count > limits.max_xml_nodes {
                        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                            format!("XML node count exceeds {}", limits.max_xml_nodes),
                        )));
                    }
                }
            }
        }
    }
    Ok(())
}

fn collect_non_payload_targets(
    zip: &crate::opc::RawZipPackage,
    relationships: &RelationshipSet,
    main_part_id: &PartId,
) -> Vec<PartId> {
    let mut targets = Vec::new();
    for owner in [None, Some(main_part_id)] {
        for rel in relationships.for_owner(owner) {
            if rel.target_mode == TargetMode::Internal
                && !is_payload_relationship_type(&rel.rel_type)
                && let Some(resolved) = &rel.resolved_target
                && let Some(entry) = zip.get_by_part_id(resolved)
            {
                targets.push(entry.part_id.clone());
            }
        }
    }
    targets
}

struct PartitionedParts {
    parts: BTreeMap<PartId, OoxmlPart>,
    raw_parts: BTreeMap<PartId, Vec<u8>>,
    saw_strict_xml: bool,
}

fn has_strict_document_conformance_attr(main_part: &OoxmlPart) -> bool {
    main_part.root.is_wml("document")
        && main_part.root.attributes.iter().any(|attr| {
            (attr.namespace == XmlNamespace::Wml || attr.namespace == XmlNamespace::None)
                && attr.local_name.as_ref() == "conformance"
                && attr.value.eq_ignore_ascii_case("strict")
        })
}

/// Returns the lowercase OPC keys of every internal relationship target in the package.
fn referenced_part_keys(relationships: &RelationshipSet) -> HashSet<String> {
    relationships
        .all()
        .filter(|rel| rel.target_mode == TargetMode::Internal)
        .filter_map(|rel| rel.resolved_target.as_ref())
        .map(|target| part_name_key(target.as_str()))
        .collect()
}

/// Returns `true` for XML well-formedness failures (not security or resource-limit rejections).
fn is_malformed_xml_error(err: &StoreError) -> bool {
    matches!(
        err,
        StoreError::Xml(_) | StoreError::InvalidXmlText(_) | StoreError::Encoding(_)
    )
}

/// Parses one modeled XML ZIP entry into an [`OoxmlPart`], normalizing Strict `.rels` types
/// and reporting whether Strict OOXML namespace or relationship URIs were present.
fn parse_modeled_entry(
    entry: &RawZipEntry,
    content_type: &str,
    limits: &ResourceLimits,
    warnings: &mut WarningCollector,
) -> Result<(OoxmlPart, bool), StoreError> {
    let (mut raw_xml, mut saw_strict) = read_xml_bounded_with_strict_flag(&entry.bytes, limits)?;
    if rels_owner_of(&entry.part_id).is_some()
        && normalize_strict_relationship_types_detecting(&mut raw_xml)
    {
        saw_strict = true;
    }
    let part = build_ooxml_part(entry.part_id.clone(), content_type, &raw_xml, warnings)?;
    validate_part_mce(&part, &MceContext::standard(), limits)?;
    Ok((part, saw_strict))
}

fn partition_zip_entries(
    zip: &crate::opc::RawZipPackage,
    content_types: &ContentTypeIndex,
    relationships: &RelationshipSet,
    limits: &ResourceLimits,
    warnings: &mut WarningCollector,
) -> Result<PartitionedParts, StoreError> {
    let mut parts = BTreeMap::new();
    let mut raw_parts = BTreeMap::new();
    let mut saw_strict_xml = false;
    let referenced = referenced_part_keys(relationships);

    for entry in &zip.entries {
        if entry.key == "[content_types].xml" {
            continue;
        }
        let ct_opt = content_types.resolve(entry.part_id.as_str());
        if let Some(ct) = ct_opt
            && is_modeled_xml_part(entry.part_id.as_str(), ct)
        {
            if parts.len() >= MAX_XML_PARTS {
                return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                    format!("modeled XML part count exceeds {MAX_XML_PARTS}"),
                )));
            }
            match parse_modeled_entry(entry, ct, limits, warnings) {
                Ok((part, part_strict)) => {
                    if part_strict {
                        saw_strict_xml = true;
                    }
                    parts.insert(entry.part_id.clone(), part);
                }
                // Word ignores parts nothing points to, as well as empty/malformed optional
                // customXml payloads; keep their bytes verbatim as opaque parts.
                Err(err)
                    if is_malformed_xml_error(&err)
                        && rels_owner_of(&entry.part_id).is_none()
                        && (!referenced.contains(&entry.key)
                            || entry.key.starts_with("customxml/")) =>
                {
                    let label = if entry.key.starts_with("customxml/")
                        && referenced.contains(&entry.key)
                    {
                        "optional customXml part"
                    } else {
                        "unreferenced part"
                    };
                    warnings.push(ImportWarning {
                        kind: ImportWarningKind::UnreadablePart,
                        part: Some(entry.part_id.as_str().to_owned()),
                        message: format!(
                            "{label} `{}` is not well-formed XML ({err}); kept as opaque bytes",
                            entry.part_id.as_str()
                        ),
                    });
                    raw_parts.insert(entry.part_id.clone(), entry.bytes.clone());
                }
                Err(err) => return Err(err),
            }
        } else {
            raw_parts.insert(entry.part_id.clone(), entry.bytes.clone());
        }
    }

    Ok(PartitionedParts {
        parts,
        raw_parts,
        saw_strict_xml,
    })
}

fn is_required_rel_element(elem: &OoxmlElement) -> bool {
    elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "headerReference"
                | "footerReference"
                | "altChunk"
                | "subDoc"
                | "attachedTemplate"
                | "embedRegular"
                | "embedBold"
                | "embedItalic"
                | "embedBoldItalic"
        )
}

fn has_dropped_rel_attr(elem: &OoxmlElement, dropped_ids: &HashSet<String>) -> bool {
    elem.attributes
        .iter()
        .any(|a| a.namespace == XmlNamespace::Rels && dropped_ids.contains(a.value.as_ref()))
}

fn scrub_dropped_rel_refs(
    elem: &Arc<OoxmlElement>,
    dropped_ids: &HashSet<String>,
) -> Option<Arc<OoxmlElement>> {
    let mut children_changed = false;
    let mut next_children: Vec<OoxmlNode> = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        if let Some(child_el) = child.as_element() {
            if is_required_rel_element(child_el) && has_dropped_rel_attr(child_el, dropped_ids) {
                children_changed = true;
                continue;
            }
            if let Some(updated) = scrub_dropped_rel_refs(child_el, dropped_ids) {
                children_changed = true;
                next_children.push(OoxmlNode::Element(updated));
                continue;
            }
        }
        next_children.push(child.clone());
    }

    let attrs_changed = has_dropped_rel_attr(elem, dropped_ids);
    if !attrs_changed && !children_changed {
        return None;
    }

    let mut updated = Arc::clone(elem);
    if attrs_changed {
        let filtered_attrs = updated
            .attributes
            .iter()
            .filter(|a| !(a.namespace == XmlNamespace::Rels && dropped_ids.contains(a.value.as_ref())))
            .cloned()
            .collect();
        updated = updated.with_attributes(filtered_attrs);
    }
    if children_changed {
        updated = updated.with_children(next_children);
    }
    Some(crate::tree::classify::revalidate_repaired_picture(updated))
}

/// Drops non-root `.rels` parts whose owning part is missing from the package, along with any
/// relationships parsed from them.
///
/// Word and WPS routinely leave behind empty or stale `.rels` files (for example
/// `word/_rels/comments.xml.rels` after all comments are deleted). Dropping them during import
/// keeps the in-memory package valid without weakening post-load mutation invariants.
fn drop_orphaned_rels_parts(pkg: &mut OoxmlPackage, warnings: &mut WarningCollector) {
    let present: HashSet<String> = pkg
        .parts
        .keys()
        .chain(pkg.raw_parts.keys())
        .map(|id| part_name_key(id.as_str()))
        .collect();

    let orphaned_rels_parts: Vec<(PartId, PartId)> = pkg
        .parts
        .keys()
        .filter_map(|part_id| match rels_owner_of(part_id) {
            Some(Some(owner)) if !present.contains(&part_name_key(owner.as_str())) => {
                Some((part_id.clone(), owner))
            }
            _ => None,
        })
        .collect();

    let orphaned_rel_entries: Vec<(PartId, String)> = pkg
        .relationships
        .all()
        .filter_map(|rel| {
            let owner = rel.owner.as_ref()?;
            (!present.contains(&part_name_key(owner.as_str())))
                .then(|| (owner.clone(), rel.id.clone()))
        })
        .collect();

    if !orphaned_rel_entries.is_empty() {
        let next_rels = Arc::make_mut(&mut pkg.relationships);
        for (owner, id) in orphaned_rel_entries {
            next_rels.remove(Some(&owner), &id);
        }
    }

    if !orphaned_rels_parts.is_empty() {
        let parts = Arc::make_mut(&mut pkg.parts);
        for (rels_part_id, owner_id) in orphaned_rels_parts {
            parts.remove(&rels_part_id);
            warnings.push(ImportWarning {
                kind: ImportWarningKind::Repair,
                part: Some(rels_part_id.as_str().to_owned()),
                message: format!(
                    "relationships part `{}` references missing owner `{}`; orphaned relationships part removed",
                    rels_part_id.as_str(),
                    owner_id.as_str()
                ),
            });
        }
    }
}

/// Removes internal relationships whose target part is absent from the package and scrubs
/// references to those removed IDs from owning XML parts.
///
/// Word tolerates a missing binary file when its relationship ID remains present in `.rels`,
/// but rejects a `.docx` as corrupted when an element's `r:id` names a relationship ID that was
/// removed from `.rels`. Scrubbing the stale `r:id` (or required relationship reference element)
/// keeps the saved OPC package valid and readable by Word.
fn drop_dangling_relationships(
    pkg: &mut OoxmlPackage,
    warnings: &mut WarningCollector,
) -> Result<(), StoreError> {
    let present: HashSet<String> = pkg
        .parts
        .keys()
        .chain(pkg.raw_parts.keys())
        .map(|id| part_name_key(id.as_str()))
        .collect();
    let dangling: Vec<(Option<PartId>, String, PartId)> = pkg
        .relationships
        .all()
        .filter(|rel| rel.target_mode == TargetMode::Internal)
        .filter_map(|rel| {
            let target = rel.resolved_target.as_ref()?;
            (!present.contains(&part_name_key(target.as_str())))
                .then(|| (rel.owner.clone(), rel.id.clone(), target.clone()))
        })
        .collect();

    let mut dropped_by_owner: BTreeMap<PartId, HashSet<String>> = BTreeMap::new();
    for (owner, id, target) in dangling {
        remove_relationship(pkg, owner.as_ref(), &id)?;
        if let Some(owner_part) = &owner {
            dropped_by_owner
                .entry(owner_part.clone())
                .or_default()
                .insert(id.clone());
        }
        let owner_label = owner.as_ref().map_or("_rels/.rels", PartId::as_str);
        warnings.push(ImportWarning {
            kind: ImportWarningKind::Repair,
            part: owner.as_ref().map(|id| id.as_str().to_owned()),
            message: format!(
                "relationship `{id}` of `{owner_label}` points to missing part `{}`; relationship removed",
                target.as_str()
            ),
        });
    }

    if !dropped_by_owner.is_empty() {
        let parts = Arc::make_mut(&mut pkg.parts);
        for (owner, dropped_ids) in dropped_by_owner {
            if let Some(part) = parts.get_mut(&owner)
                && let Some(updated_root) = scrub_dropped_rel_refs(&part.root, &dropped_ids)
            {
                part.root = updated_root;
            }
        }
    }
    Ok(())
}

fn build_minimal_blank_package(kind: PackageKind) -> OoxmlPackage {
    let main_ct = kind.main_content_type();
    let ct_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{main_ct}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let document_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p/><w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" w:header="720" w:footer="720" w:gutter="0"/></w:sectPr></w:body></w:document>"#
    );
    let styles_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"><w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/><w:szCs w:val="22"/></w:rPr></w:rPrDefault><w:pPrDefault/></w:docDefaults><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style></w:styles>"#
    );
    let settings_xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="720"/></w:settings>"#
    );

    let limits = ResourceLimits::DEFAULT;
    let mut warnings = WarningCollector::new(limits.max_warnings);
    let content_types = parse_content_types(ct_xml.as_bytes(), &limits, &mut warnings)
        .expect("static blank content types valid");

    let root_rels_id = PartId::new("_rels/.rels").expect("valid root rels id");
    let doc_rels_id = PartId::new("word/_rels/document.xml.rels").expect("valid doc rels id");
    let doc_id = PartId::new("word/document.xml").expect("valid doc id");
    let styles_id = PartId::new("word/styles.xml").expect("valid styles id");
    let settings_id = PartId::new("word/settings.xml").expect("valid settings id");

    let relationships = parse_package_relationships(
        [
            (&root_rels_id, root_rels_xml.as_bytes()),
            (&doc_rels_id, doc_rels_xml.as_bytes()),
        ],
        &limits,
    )
    .expect("static blank rels valid");

    let mut parts = BTreeMap::new();
    for (part_id, ct, xml) in [
        (root_rels_id, CONTENT_TYPE_RELS, root_rels_xml.as_bytes()),
        (doc_rels_id, CONTENT_TYPE_RELS, doc_rels_xml.as_bytes()),
        (doc_id.clone(), main_ct, document_xml.as_bytes()),
        (styles_id, CONTENT_TYPE_STYLES, styles_xml.as_bytes()),
        (settings_id, CONTENT_TYPE_SETTINGS, settings_xml.as_bytes()),
    ] {
        let raw = read_xml_bounded(xml, &limits).expect("static blank xml valid");
        let part = build_ooxml_part(part_id.clone(), ct, &raw, &mut warnings)
            .expect("static blank part valid");
        parts.insert(part_id, part);
    }
    debug_assert!(warnings.is_empty());

    OoxmlPackage {
        parts: Arc::new(parts),
        raw_parts: Arc::new(BTreeMap::new()),
        relationships: Arc::new(relationships),
        content_types: Arc::new(content_types),
        content_types_xml: Arc::new(ct_xml.into_bytes()),
        main_part_id: doc_id,
        package_kind: kind,
        conformance: OoxmlConformance::Transitional,
    }
}

const MAX_COLLECTED_DOCUMENT_FONTS: usize = 128;
const MAX_FONT_SCAN_NODES: usize = 50_000;

fn push_unique_doc_font(raw: &str, seen: &mut HashSet<String>, out: &mut Vec<String>) {
    if out.len() >= MAX_COLLECTED_DOCUMENT_FONTS {
        return;
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('+') {
        return;
    }
    if seen.insert(trimmed.to_ascii_lowercase()) {
        out.push(trimmed.to_owned());
    }
}

fn scan_element_for_fonts(
    el: &OoxmlElement,
    seen: &mut HashSet<String>,
    out: &mut Vec<String>,
    remaining_nodes: &mut usize,
) {
    if *remaining_nodes == 0 || out.len() >= MAX_COLLECTED_DOCUMENT_FONTS {
        return;
    }
    *remaining_nodes -= 1;

    if el.is_wml("font") {
        if let Some(name) = el.wml_attr("name") {
            push_unique_doc_font(name, seen, out);
        }
    } else if el.is_wml("rFonts") {
        for key in ["ascii", "hAnsi", "cs", "eastAsia"] {
            if let Some(name) = el.wml_attr(key) {
                push_unique_doc_font(name, seen, out);
            }
        }
    } else if matches!(el.local_name.as_ref(), "latin" | "ea" | "cs")
        && let Some(attr) = el
            .attributes
            .iter()
            .find(|a| a.local_name.as_ref() == "typeface")
    {
        push_unique_doc_font(&attr.value, seen, out);
    }

    for child in &el.children {
        if let OoxmlNode::Element(sub) = child {
            scan_element_for_fonts(sub, seen, out, remaining_nodes);
            if *remaining_nodes == 0 || out.len() >= MAX_COLLECTED_DOCUMENT_FONTS {
                break;
            }
        }
    }
}

/// Scans an opened package for font family names declared in `fontTable`, styles, theme, and body.
#[must_use]
pub fn collect_document_font_families(pkg: &OoxmlPackage) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut budget = MAX_FONT_SCAN_NODES;

    for rel_part in [
        "word/fontTable.xml",
        "word/styles.xml",
        "word/theme/theme1.xml",
    ] {
        if let Ok(part_id) = PartId::new(rel_part)
            && let Some(part) = pkg.part(&part_id)
        {
            scan_element_for_fonts(&part.root, &mut seen, &mut out, &mut budget);
        }
    }

    scan_element_for_fonts(&pkg.main_part().root, &mut seen, &mut out, &mut budget);
    out
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{EngineError, ImportWarningKind, PartId, ResourceLimits};

    use super::{MAX_XML_PARTS, OoxmlPackage};
    use crate::errors::StoreError;
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS, XmlNamespace};
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, PackageKind, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_STYLES, write_zip_deterministic,
    };
    use crate::oracle::{canonical_ooxml_hash, diff_semantic_digests, semantic_digest};

    #[test]
    fn blank_package_round_trips_through_both_d9_oracles() {
        let pkg = OoxmlPackage::new_blank();
        assert_eq!(pkg.package_kind(), PackageKind::Document);
        let before_fp = canonical_ooxml_hash(pkg.main_part());
        let before_digest = semantic_digest(&pkg);
        let bytes = pkg.to_bytes().expect("serialize zip");
        let (reopened, warnings) =
            OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reopen");
        assert!(warnings.is_empty());
        assert_eq!(before_fp, canonical_ooxml_hash(reopened.main_part()));
        assert!(diff_semantic_digests(&before_digest, &semantic_digest(&reopened)).is_empty());

        let tpl = OoxmlPackage::new_blank_template();
        assert_eq!(tpl.package_kind(), PackageKind::Template);
        let tpl_bytes = tpl.to_bytes().expect("serialize template");
        let (tpl_reopened, tpl_warnings) =
            OoxmlPackage::from_bytes(&tpl_bytes, &ResourceLimits::DEFAULT)
                .expect("reopen template");
        assert!(tpl_warnings.is_empty());
        assert_eq!(tpl_reopened.package_kind(), PackageKind::Template);
    }

    #[test]
    fn enforces_max_xml_parts_and_repairs_dangling_relationships() {
        // 1) Dangling relationship is dropped with a Repair warning; the package stays valid.
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="missing-styles.xml"/></Relationships>"#
        );
        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let dangling_zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
        ])
        .unwrap();
        let (repaired, warnings) =
            OoxmlPackage::from_bytes(&dangling_zip, &ResourceLimits::DEFAULT)
                .expect("dangling relationship is repaired, not rejected");
        let doc_id = PartId::new("word/document.xml").unwrap();
        assert!(repaired.relationships().for_owner(Some(&doc_id)).is_empty());
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].kind, ImportWarningKind::Repair);
        assert!(warnings[0].message.contains("word/missing-styles.xml"));
        let rels_part = repaired
            .part(&PartId::new("word/_rels/document.xml.rels").unwrap())
            .expect("rels part kept");
        assert!(
            rels_part
                .root
                .children
                .iter()
                .all(|c| c.as_element().is_none())
        );
        let resaved = repaired.to_bytes().expect("repaired package saves");
        let (reopened, reopen_warnings) =
            OoxmlPackage::from_bytes(&resaved, &ResourceLimits::DEFAULT).expect("reopen");
        assert!(reopen_warnings.is_empty());
        assert!(
            diff_semantic_digests(&semantic_digest(&repaired), &semantic_digest(&reopened))
                .is_empty()
        );

        // 2) Exceeding MAX_XML_PARTS fails with ResourceLimitExceeded.
        let mut owned_entries: Vec<(String, Vec<u8>)> = vec![
            ("[Content_Types].xml".to_owned(), ct.into_bytes()),
            ("_rels/.rels".to_owned(), root_rels.into_bytes()),
            ("word/document.xml".to_owned(), doc.into_bytes()),
        ];
        for i in 0..MAX_XML_PARTS {
            owned_entries.push((format!("word/extra{i}.xml"), b"<root/>".to_vec()));
        }
        let borrowed: Vec<(String, &[u8])> = owned_entries
            .iter()
            .map(|(k, v)| (k.clone(), v.as_slice()))
            .collect();
        let too_many_zip = write_zip_deterministic(&borrowed).unwrap();
        assert!(matches!(
            OoxmlPackage::from_bytes(&too_many_zip, &ResourceLimits::DEFAULT),
            Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
        ));

        // Ensure PartId is referenced cleanly.
        assert!(
            OoxmlPackage::new_blank()
                .part(&PartId::new("word/styles.xml").unwrap())
                .is_some()
        );
    }

    /// Builds a minimal document package with `extra` entries and a document `.rels` payload.
    fn minimal_zip(doc_rels: &str, extra: &[(&str, &[u8])]) -> Vec<u8> {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let mut entries: Vec<(String, &[u8])> = vec![
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
        ];
        entries.extend(
            extra
                .iter()
                .map(|(name, bytes)| ((*name).to_owned(), *bytes)),
        );
        write_zip_deterministic(&entries).unwrap()
    }

    #[test]
    fn malformed_orphan_xml_part_is_kept_raw_but_referenced_one_still_fails() {
        let empty_rels = format!(r#"<Relationships xmlns="{OPC_RELS_NS}"/>"#);
        let junk: &[u8] =
            b"======= ./word/fontTable.xml =======\n<?xml version=\"1.0\"?><w:fonts/>";
        let orphan_zip = minimal_zip(&empty_rels, &[("21401.xml", junk)]);
        let (pkg, warnings) = OoxmlPackage::from_bytes(&orphan_zip, &ResourceLimits::DEFAULT)
            .expect("unreferenced malformed part must not reject the package");
        let junk_id = PartId::new("21401.xml").unwrap();
        assert_eq!(pkg.raw_part(&junk_id), Some(junk));
        assert!(pkg.part(&junk_id).is_none());
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].kind, ImportWarningKind::UnreadablePart);
        assert_eq!(warnings[0].part.as_deref(), Some("21401.xml"));
        // Opaque bytes survive save and reload unchanged.
        let (reopened, _) =
            OoxmlPackage::from_bytes(&pkg.to_bytes().unwrap(), &ResourceLimits::DEFAULT).unwrap();
        assert_eq!(reopened.raw_part(&junk_id), Some(junk));

        // The same malformed bytes in a referenced part are still a hard error.
        let styles_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/></Relationships>"#
        );
        let referenced_zip = minimal_zip(&styles_rels, &[("word/styles.xml", junk)]);
        assert!(matches!(
            OoxmlPackage::from_bytes(&referenced_zip, &ResourceLimits::DEFAULT),
            Err(StoreError::Xml(_))
        ));

        // Security rejections in orphan parts are never downgraded.
        let dtd: &[u8] = b"<!DOCTYPE x [<!ELEMENT x ANY>]><x/>";
        let dtd_zip = minimal_zip(&empty_rels, &[("orphan.xml", dtd)]);
        assert!(matches!(
            OoxmlPackage::from_bytes(&dtd_zip, &ResourceLimits::DEFAULT),
            Err(StoreError::DtdForbidden)
        ));
    }

    #[test]
    fn strict_ooxml_package_opens_as_transitional_and_preserves_or_downgrades() {
        use crate::namespaces::OoxmlConformance;
        use crate::opc::read_zip_bounded;

        let strict_ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
        );
        let strict_root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#
        );
        let strict_doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="http://purl.oclc.org/ooxml/officeDocument/relationships/styles" Target="styles.xml"/></Relationships>"#
        );
        let strict_doc = r#"<w:document xmlns:w="http://purl.oclc.org/ooxml/wordprocessingml/main" w:conformance="strict"><w:body><w:p><w:r><w:t>Strict</w:t></w:r></w:p></w:body></w:document>"#;
        let strict_styles =
            r#"<w:styles xmlns:w="http://purl.oclc.org/ooxml/wordprocessingml/main"/>"#;
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), strict_ct.as_bytes()),
            ("_rels/.rels".to_owned(), strict_root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                strict_doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), strict_doc.as_bytes()),
            ("word/styles.xml".to_owned(), strict_styles.as_bytes()),
        ])
        .unwrap();

        let (pkg, warnings) =
            OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("Strict package opens");
        assert!(warnings.is_empty());
        assert_eq!(pkg.conformance(), OoxmlConformance::Strict);
        assert_eq!(pkg.main_part().root.namespace, XmlNamespace::Wml);
        let doc_id = PartId::new("word/document.xml").unwrap();
        assert!(
            pkg.relationships()
                .find_by_type(Some(&doc_id), REL_TYPE_STYLES)
                .is_some()
        );

        // `to_bytes()` preserves Strict conformance (`purl.oclc.org` URIs & `w:conformance="strict"`).
        let saved_strict = pkg.to_bytes().expect("save strict");
        let strict_zip = read_zip_bounded(&saved_strict, &ResourceLimits::DEFAULT).unwrap();
        let raw_root_rels = std::str::from_utf8(&strict_zip.get("_rels/.rels").unwrap().bytes).unwrap();
        assert!(raw_root_rels.contains("http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument"));
        let raw_doc = std::str::from_utf8(&strict_zip.get("word/document.xml").unwrap().bytes).unwrap();
        assert!(raw_doc.contains("http://purl.oclc.org/ooxml/wordprocessingml/main"));
        assert!(raw_doc.contains(r#"w:conformance="strict""#));
        let (reopened_strict, reopen_strict_warnings) =
            OoxmlPackage::from_bytes(&saved_strict, &ResourceLimits::DEFAULT).unwrap();
        assert!(reopen_strict_warnings.is_empty());
        assert_eq!(reopened_strict.conformance(), OoxmlConformance::Strict);
        assert!(
            diff_semantic_digests(&semantic_digest(&pkg), &semantic_digest(&reopened_strict))
                .is_empty()
        );

        // Explicit Transitional export downgrades Strict URIs and strips `w:conformance="strict"`.
        let (saved_trans, trans_warnings) = pkg
            .to_bytes_with_conformance(OoxmlConformance::Transitional, 32)
            .expect("downgrade to transitional");
        assert!(trans_warnings.is_empty());
        let trans_zip = read_zip_bounded(&saved_trans, &ResourceLimits::DEFAULT).unwrap();
        let trans_rels = std::str::from_utf8(&trans_zip.get("_rels/.rels").unwrap().bytes).unwrap();
        assert!(trans_rels.contains(REL_TYPE_OFFICE_DOCUMENT));
        assert!(!trans_rels.contains("purl.oclc.org"));
        let trans_doc = std::str::from_utf8(&trans_zip.get("word/document.xml").unwrap().bytes).unwrap();
        assert!(trans_doc.contains(WML_NS));
        assert!(!trans_doc.contains("purl.oclc.org"));
        assert!(!trans_doc.contains("conformance=\"strict\""));

        let (reopened_trans, _) =
            OoxmlPackage::from_bytes(&saved_trans, &ResourceLimits::DEFAULT).unwrap();
        assert_eq!(reopened_trans.conformance(), OoxmlConformance::Transitional);
        assert!(
            diff_semantic_digests(&semantic_digest(&pkg), &semantic_digest(&reopened_trans))
                .is_empty()
        );
    }

    #[test]
    fn detects_strict_conformance_from_each_signal_independently() {
        use crate::namespaces::OoxmlConformance;

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
        );
        let trans_root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let strict_root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#
        );
        let trans_doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let strict_ns_doc = r#"<w:document xmlns:w="http://purl.oclc.org/ooxml/wordprocessingml/main"><w:body><w:p/></w:body></w:document>"#;
        let attr_only_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" w:conformance="strict"><w:body><w:p/></w:body></w:document>"#
        );

        // 1. Strict namespace URI only
        let zip_ns = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), trans_root_rels.as_bytes()),
            ("word/document.xml".to_owned(), strict_ns_doc.as_bytes()),
        ])
        .unwrap();
        assert_eq!(
            OoxmlPackage::from_bytes(&zip_ns, &ResourceLimits::DEFAULT)
                .unwrap()
                .0
                .conformance(),
            OoxmlConformance::Strict
        );

        // 2. Strict relationship URI only
        let zip_rel = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), strict_root_rels.as_bytes()),
            ("word/document.xml".to_owned(), trans_doc.as_bytes()),
        ])
        .unwrap();
        assert_eq!(
            OoxmlPackage::from_bytes(&zip_rel, &ResourceLimits::DEFAULT)
                .unwrap()
                .0
                .conformance(),
            OoxmlConformance::Strict
        );

        // 3. `w:document/@conformance="strict"` only
        let zip_attr = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), trans_root_rels.as_bytes()),
            ("word/document.xml".to_owned(), attr_only_doc.as_bytes()),
        ])
        .unwrap();
        assert_eq!(
            OoxmlPackage::from_bytes(&zip_attr, &ResourceLimits::DEFAULT)
                .unwrap()
                .0
                .conformance(),
            OoxmlConformance::Strict
        );

        // 4. Pure Transitional stays Transitional
        let zip_trans = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), trans_root_rels.as_bytes()),
            ("word/document.xml".to_owned(), trans_doc.as_bytes()),
        ])
        .unwrap();
        assert_eq!(
            OoxmlPackage::from_bytes(&zip_trans, &ResourceLimits::DEFAULT)
                .unwrap()
                .0
                .conformance(),
            OoxmlConformance::Transitional
        );
    }

    #[test]
    fn deserialized_package_round_trips_and_validates_invariants() {
        let pkg = OoxmlPackage::new_blank();
        let encoded = postcard::to_allocvec(&pkg).expect("serialize OoxmlPackage");
        let decoded: OoxmlPackage =
            postcard::from_bytes(&encoded).expect("deserialize OoxmlPackage");
        assert_eq!(pkg, decoded);
        assert_eq!(
            canonical_ooxml_hash(pkg.main_part()),
            canonical_ooxml_hash(decoded.main_part())
        );
        decoded
            .validate_deserialized_invariants(&ResourceLimits::DEFAULT)
            .expect("valid deserialized invariants");

        let mut broken = decoded.clone();
        broken.main_part_id = PartId::new("word/missing.xml").unwrap();
        assert!(
            broken
                .validate_deserialized_invariants(&ResourceLimits::DEFAULT)
                .is_err()
        );

        let tight = ResourceLimits {
            max_xml_nodes: 1,
            ..ResourceLimits::DEFAULT
        };
        assert!(matches!(
            decoded.validate_deserialized_invariants(&tight),
            Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
        ));
    }

    #[test]
    fn collect_document_font_families_gathers_and_deduplicates_declared_fonts() {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/></Relationships>"#
        );
        let font_table = format!(
            r#"<w:fonts xmlns:w="{WML_NS}"><w:font w:name="Calibri"/><w:font w:name="Georgia"/></w:fonts>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="calibri" w:eastAsia="MS Mincho"/></w:rPr></w:rPrDefault></w:docDefaults></w:styles>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:rPr><w:rFonts w:ascii="+mj-lt" w:hAnsi="Consolas"/></w:rPr><w:t>Hello</w:t></w:r></w:p></w:body></w:document>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/fontTable.xml".to_owned(), font_table.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
        ])
        .unwrap();

        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        let fonts = super::collect_document_font_families(&pkg);
        assert_eq!(fonts, vec!["Calibri", "Georgia", "MS Mincho", "Consolas"]);
    }

    #[test]
    fn internal_fragment_hyperlink_relationship_survives_roundtrip() {
        use crate::{TargetMode, validate_package_invariants};

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r##"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="#bookmark"/></Relationships>"##
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Link</w:t></w:r></w:p></w:body></w:document>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
        ])
        .unwrap();

        let (pkg, warnings) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        assert!(warnings.is_empty(), "unexpected repair warning: {warnings:?}");
        validate_package_invariants(&pkg).expect("invariants ok");
        let saved = pkg.to_bytes().expect("roundtrip save");
        let (reloaded, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
        let rel = reloaded
            .relationships()
            .find_by_id(Some(reloaded.main_part_id()), "rId4")
            .expect("rId4 preserved");
        assert_eq!(rel.raw_target, "#bookmark");
        assert_eq!(rel.target_mode, TargetMode::Internal);
    }

    #[test]
    fn repaired_picture_keeps_its_classification_across_reloads() {
        use crate::namespaces::{DRAWINGML_NS, PIC_NS, RELS_NS, WP_NS};
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="gone" Type="{RELS_NS}/image" Target="media/missing.png"/><Relationship Id="valid" Type="{RELS_NS}/image" Target="https://example.org/image.png" TargetMode="External"/></Relationships>"#
        );
        for link in ["", r#"r:link="valid""#] {
            let doc = format!(
                r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:wp="{WP_NS}" xmlns:pic="{PIC_NS}">
                <w:body><w:p><w:r><w:t>Caption</w:t><w:drawing><wp:inline>
                <wp:extent cx="1000" cy="1000"/><wp:docPr id="1" name="Photo"/>
                <a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic>
                <pic:nvPicPr><pic:cNvPr id="1" name="p"/><pic:cNvPicPr/></pic:nvPicPr>
                <pic:blipFill><a:blip r:embed="gone" {link}/><a:stretch/></pic:blipFill><pic:spPr/>
                </pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p><w:sectPr/></w:body></w:document>"#
            );
            let bytes = write_zip_deterministic(&[
                ("[Content_Types].xml".to_owned(), ct.as_bytes()),
                ("_rels/.rels".to_owned(), root_rels.as_bytes()),
                ("word/_rels/document.xml.rels".to_owned(), rels.as_bytes()),
                ("word/document.xml".to_owned(), doc.as_bytes()),
            ])
            .unwrap();
            let (mut pkg, warnings) =
                OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
            assert!(!warnings.is_empty());
            let expected = semantic_digest(&pkg);
            for _ in 0..2 {
                pkg.validate_invariants().unwrap();
                let xml = String::from_utf8(
                    crate::serialize::serialize_ooxml_part(pkg.main_part()).unwrap(),
                )
                .unwrap();
                assert!(xml.contains("Caption") && !xml.contains("gone"));
                assert_eq!(xml.contains("valid"), !link.is_empty());
                (pkg, _) =
                    OoxmlPackage::from_bytes(&pkg.to_bytes().unwrap(), &ResourceLimits::DEFAULT)
                        .unwrap();
                assert!(diff_semantic_digests(&expected, &semantic_digest(&pkg)).is_empty());
            }
        }
    }

    #[test]
    fn dangling_relationship_scrubs_stale_rid_and_required_reference_elements() {
        use crate::namespaces::{RELS_NS, VML_NS};
        use crate::opc::{CONTENT_TYPE_HEADER, REL_TYPE_HEADER};
        use crate::serialize::serialize_ooxml_part;

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rId2" Type="{REL_TYPE_HEADER}" Target="header99.xml"/></Relationships>"#
        );
        let hdr_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image1.png"/></Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p/><w:sectPr><w:headerReference w:type="default" r:id="rId1"/><w:headerReference w:type="first" r:id="rId2"/></w:sectPr></w:body></w:document>"#
        );
        let hdr = format!(
            r#"<w:hdr xmlns:w="{WML_NS}" xmlns:v="{VML_NS}" xmlns:r="{RELS_NS}" xmlns:o="urn:schemas-microsoft-com:office:office"><w:p><w:r><w:pict><v:shape id="S1"><v:imagedata r:id="rId1" o:title="logo"/></v:shape></w:pict></w:r></w:p></w:hdr>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/_rels/header1.xml.rels".to_owned(), hdr_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/header1.xml".to_owned(), hdr.as_bytes()),
        ])
        .unwrap();

        let (pkg, warnings) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        assert_eq!(warnings.len(), 2);

        let hdr_id = PartId::new("word/header1.xml").unwrap();
        assert!(pkg.relationships().for_owner(Some(&hdr_id)).is_empty());
        let hdr_part = pkg.part(&hdr_id).unwrap();
        let hdr_xml = String::from_utf8(serialize_ooxml_part(hdr_part).unwrap()).unwrap();
        assert!(!hdr_xml.contains("rId1"), "stale r:id must be stripped: {hdr_xml}");
        assert!(hdr_xml.contains("o:title=\"logo\""), "non-rel attributes preserved: {hdr_xml}");

        let doc_id = PartId::new("word/document.xml").unwrap();
        let doc_part = pkg.part(&doc_id).unwrap();
        let doc_xml = String::from_utf8(serialize_ooxml_part(doc_part).unwrap()).unwrap();
        assert!(doc_xml.contains("rId1"), "valid headerReference kept: {doc_xml}");
        assert!(!doc_xml.contains("rId2"), "dangling headerReference removed: {doc_xml}");

        let saved = pkg.to_bytes().expect("save");
        let (_, reopen_warnings) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
        assert!(reopen_warnings.is_empty(), "expected clean reopen: {reopen_warnings:?}");
    }

    #[test]
    fn empty_referenced_custom_xml_part_loads_as_raw_and_round_trips() {
        use crate::opc::REL_TYPE_CUSTOM_XML;
        use crate::validate_package_invariants;

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_CUSTOM_XML}" Target="../customXml/item1.xml"/></Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p></w:body></w:document>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("customXml/item1.xml".to_owned(), b""),
        ])
        .unwrap();

        let (pkg, warnings) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        assert!(
            warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::UnreadablePart),
            "expected UnreadablePart warning: {warnings:?}"
        );
        validate_package_invariants(&pkg).expect("invariants valid");

        let cx_id = PartId::new("customXml/item1.xml").unwrap();
        assert_eq!(pkg.raw_part(&cx_id), Some(&b""[..]));

        let saved = pkg.to_bytes().expect("roundtrip save");
        let (reloaded, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
        assert_eq!(reloaded.raw_part(&cx_id), Some(&b""[..]));
    }

    #[test]
    fn empty_orphaned_comments_rels_part_is_dropped_and_round_trips() {
        use crate::validate_package_invariants;

        let empty_rels = format!(r#"<Relationships xmlns="{OPC_RELS_NS}"/>"#);
        let orphaned_rels_id = PartId::new("word/_rels/comments.xml.rels").unwrap();
        let zip = minimal_zip(
            &empty_rels,
            &[(orphaned_rels_id.as_str(), empty_rels.as_bytes())],
        );

        let (pkg, warnings) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("empty orphaned .rels is repaired on load");
        assert!(pkg.part(&orphaned_rels_id).is_none());
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].kind, ImportWarningKind::Repair);
        assert_eq!(
            warnings[0].part.as_deref(),
            Some("word/_rels/comments.xml.rels")
        );
        validate_package_invariants(&pkg).expect("invariants valid");

        let saved = pkg.to_bytes().expect("roundtrip save");
        let (reopened, reopen_warnings) =
            OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
        assert!(reopen_warnings.is_empty());
        assert!(reopened.part(&orphaned_rels_id).is_none());
    }

    #[test]
    fn nonempty_orphaned_comments_rels_part_drops_part_and_relationships() {
        use crate::validate_package_invariants;

        let empty_rels = format!(r#"<Relationships xmlns="{OPC_RELS_NS}"/>"#);
        let orphan_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/missing.png"/></Relationships>"#
        );
        let orphaned_rels_id = PartId::new("word/_rels/comments.xml.rels").unwrap();
        let missing_owner = PartId::new("word/comments.xml").unwrap();
        let zip = minimal_zip(
            &empty_rels,
            &[(orphaned_rels_id.as_str(), orphan_rels.as_bytes())],
        );

        let (pkg, warnings) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("non-empty orphaned .rels is repaired on load");
        assert!(pkg.part(&orphaned_rels_id).is_none());
        assert!(
            pkg.relationships()
                .for_owner(Some(&missing_owner))
                .is_empty()
        );
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].kind, ImportWarningKind::Repair);
        validate_package_invariants(&pkg).expect("invariants valid");
    }

    #[test]
    fn internal_backslash_rel_target_resolves_and_roundtrips() {
        use crate::opc::REL_TYPE_IMAGE;
        use crate::validate_package_invariants;

        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="media\image1.png"/></Relationships>"#
        );
        let zip = minimal_zip(&doc_rels, &[("word/media/image1.png", b"png-bytes")]);
        let (pkg, warnings) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("internal backslash rel target loads");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        validate_package_invariants(&pkg).expect("invariants valid");

        let doc_id = PartId::new("word/document.xml").unwrap();
        let rel = pkg.relationships().find_by_id(Some(&doc_id), "rId1").unwrap();
        assert_eq!(rel.raw_target, "media/image1.png");
        assert_eq!(
            rel.resolved_target.as_ref().map(PartId::as_str),
            Some("word/media/image1.png")
        );

        let saved = pkg.to_bytes().expect("roundtrip save");
        let (reloaded, reopen_warnings) =
            OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
        assert!(reopen_warnings.is_empty());
        let rel2 = reloaded
            .relationships()
            .find_by_id(Some(&doc_id), "rId1")
            .unwrap();
        assert_eq!(rel2.raw_target, "media/image1.png");
    }

    fn package_zip_with_doc(doc_xml: &str) -> Vec<u8> {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(r#"<Relationships xmlns="{OPC_RELS_NS}"/>"#);
        let entries: Vec<(String, &[u8])> = vec![
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ];
        write_zip_deterministic(&entries).unwrap()
    }

    #[test]
    fn from_bytes_enforces_must_understand_and_preserves_ignorable_losslessly() {
        use crate::namespaces::{MC_NS, W14_NS, W16CID_NS, WPS_NS};

        // Unknown MustUnderstand returns StoreError::UnsupportedMustUnderstandNamespace.
        let unknown_zip = package_zip_with_doc(&format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:ext="urn:example:unsupported" mc:MustUnderstand="ext"><w:body><w:p/></w:body></w:document>"#
        ));
        let err = OoxmlPackage::from_bytes(&unknown_zip, &ResourceLimits::DEFAULT)
            .expect_err("unknown MustUnderstand must reject package");
        assert!(matches!(
            err,
            StoreError::UnsupportedMustUnderstandNamespace {
                ref prefix,
                ref namespace,
                ..
            } if prefix == "ext" && namespace == "urn:example:unsupported"
        ));

        // Undeclared MustUnderstand returns StoreError::Xml.
        let undeclared_zip = package_zip_with_doc(&format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" mc:MustUnderstand="ext"><w:body><w:p/></w:body></w:document>"#
        ));
        let err_undeclared = OoxmlPackage::from_bytes(&undeclared_zip, &ResourceLimits::DEFAULT)
            .expect_err("undeclared MustUnderstand must fail");
        assert!(matches!(err_undeclared, StoreError::Xml(_)));

        // Standard Word extension MustUnderstand + Ignorable unknown namespace passthrough loads & round-trips losslessly.
        let valid_zip = package_zip_with_doc(&format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:w14="{W14_NS}" xmlns:w16cid="{W16CID_NS}" xmlns:wps="{WPS_NS}" xmlns:ext="urn:example:ignorable" mc:Ignorable="w14 w16cid ext" mc:MustUnderstand="w14 w16cid wps">
              <w:body>
                <ext:customMeta ext:flag="1"/>
                <w:p>
                  <mc:AlternateContent>
                    <mc:Choice Requires="wps"><w:r><w:t>ChoiceTxt</w:t></w:r></mc:Choice>
                    <mc:Fallback><w:r><w:t>FallbackTxt</w:t></w:r></mc:Fallback>
                  </mc:AlternateContent>
                </w:p>
              </w:body>
            </w:document>"#
        ));
        let (pkg, warnings) = OoxmlPackage::from_bytes(&valid_zip, &ResourceLimits::DEFAULT)
            .expect("valid MCE package loads");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");

        let saved = pkg.to_bytes().expect("save");
        let (reloaded, _) =
            OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reload");
        let saved_xml = String::from_utf8(
            crate::serialize_ooxml_part(reloaded.main_part()).expect("serialize main"),
        )
        .unwrap();
        assert!(saved_xml.contains("customMeta"));
        assert!(saved_xml.contains("ChoiceTxt"));
        assert!(saved_xml.contains("FallbackTxt"));
    }
}
