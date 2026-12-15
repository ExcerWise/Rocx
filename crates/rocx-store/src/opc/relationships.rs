use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use rocx_contracts::{
    EngineError, PartId, ResourceLimits, TemplateTargetPolicy, classify_attached_template_target,
    sanitize_hyperlink_url,
};
use serde::{Deserialize, Serialize};

use crate::errors::{PackageInvariantCode, StoreError};
use crate::namespaces::{OoxmlConformance, XmlNamespace};
use crate::opc_names::{part_name_key, rels_owner_of, resolve_internal_target};
use crate::xml::{RawXmlElement, RawXmlNode, read_xml_bounded};

/// Package root relationship type for the main WordprocessingML document.
pub const REL_TYPE_OFFICE_DOCUMENT: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";
/// Settings relationship type for `<w:attachedTemplate>`.
pub const REL_TYPE_ATTACHED_TEMPLATE: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/attachedTemplate";
/// Document relationship type for `word/styles.xml`.
pub const REL_TYPE_STYLES: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles";
/// Document relationship type for `word/numbering.xml`.
pub const REL_TYPE_NUMBERING: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering";
/// Document relationship type for `word/settings.xml`.
pub const REL_TYPE_SETTINGS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings";
/// Document relationship type for `word/webSettings.xml`.
pub const REL_TYPE_WEB_SETTINGS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/webSettings";
/// Document relationship type for `word/fontTable.xml`.
pub const REL_TYPE_FONT_TABLE: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/fontTable";
/// Font table relationship type for embedded font parts (`word/fonts/*.odttf`).
pub const REL_TYPE_FONT: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/font";
/// Document relationship type for `word/glossary/document.xml`.
pub const REL_TYPE_GLOSSARY_DOCUMENT: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/glossaryDocument";
/// Document relationship type for `word/customizations.xml` (`[MS-OE376]`).
pub const REL_TYPE_KEYMAP_CUSTOMIZATIONS: &str =
    "http://schemas.microsoft.com/office/2006/relationships/keyMapCustomizations";
/// Document relationship type for theme parts.
pub const REL_TYPE_THEME: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/theme";
/// Document relationship type for header parts.
pub const REL_TYPE_HEADER: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/header";
/// Document relationship type for footer parts.
pub const REL_TYPE_FOOTER: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footer";
/// Document relationship type for `word/footnotes.xml`.
pub const REL_TYPE_FOOTNOTES: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/footnotes";
/// Document relationship type for `word/endnotes.xml`.
pub const REL_TYPE_ENDNOTES: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/endnotes";
/// Document relationship type for `word/comments.xml`.
pub const REL_TYPE_COMMENTS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments";
/// Document relationship type for `word/commentsExtended.xml`.
pub const REL_TYPE_COMMENTS_EXTENDED: &str =
    "http://schemas.microsoft.com/office/2011/relationships/commentsExtended";
/// Document relationship type for `word/commentsIds.xml`.
pub const REL_TYPE_COMMENTS_IDS: &str =
    "http://schemas.microsoft.com/office/2016/09/relationships/commentsIds";
/// Document relationship type for `word/commentsExtensible.xml`.
pub const REL_TYPE_COMMENTS_EXTENSIBLE: &str =
    "http://schemas.microsoft.com/office/2018/08/relationships/commentsExtensible";
/// Document relationship type for `word/people.xml`.
pub const REL_TYPE_PEOPLE: &str =
    "http://schemas.microsoft.com/office/2011/relationships/people";
/// Relationship type for hyperlinks.
pub const REL_TYPE_HYPERLINK: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink";
/// Relationship type for embedded or linked images.
pub const REL_TYPE_IMAGE: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/image";
/// Package root relationship type for `docProps/core.xml`.
pub const REL_TYPE_CORE_PROPERTIES: &str =
    "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties";
/// Package root relationship type for `docProps/app.xml`.
pub const REL_TYPE_EXTENDED_PROPERTIES: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties";
/// Package root relationship type for `docProps/custom.xml`.
pub const REL_TYPE_CUSTOM_PROPERTIES: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/custom-properties";
/// Document relationship type for `word/printerSettings/*.bin`.
pub const REL_TYPE_PRINTER_SETTINGS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/printerSettings";
/// Document relationship type for custom XML data parts (such as bibliography sources).
pub const REL_TYPE_CUSTOM_XML: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml";
/// Custom XML part relationship type for custom XML properties (`ds:datastoreItem`).
pub const REL_TYPE_CUSTOM_XML_PROPS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXmlProps";
/// Master document relationship type for linked subdocuments (`<w:subDoc>`).
pub const REL_TYPE_SUBDOCUMENT: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/subDocument";
/// Relationship type for DrawingML SmartArt diagram data parts (`word/diagrams/data*.xml`).
pub const REL_TYPE_DIAGRAM_DATA: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramData";
/// Relationship type for DrawingML SmartArt diagram layout parts (`word/diagrams/layout*.xml`).
pub const REL_TYPE_DIAGRAM_LAYOUT: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramLayout";
/// Relationship type for DrawingML SmartArt diagram color transform parts (`word/diagrams/colors*.xml`).
pub const REL_TYPE_DIAGRAM_COLORS: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramColors";
/// Relationship type for DrawingML SmartArt diagram quick style parts (`word/diagrams/quickStyle*.xml`).
pub const REL_TYPE_DIAGRAM_QUICK_STYLE: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/diagramQuickStyle";
/// Relationship type for DrawingML SmartArt diagram drawing parts (`word/diagrams/drawing*.xml`).
pub const REL_TYPE_DIAGRAM_DRAWING: &str =
    "http://schemas.microsoft.com/office/2007/relationships/diagramDrawing";
/// Relationship type for DrawingML chart parts (`word/charts/chart*.xml`).
pub const REL_TYPE_CHART: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart";
/// Relationship type for Office 2014+ ChartEx parts (`word/charts/chartEx*.xml`).
pub const REL_TYPE_CHART_EX: &str =
    "http://schemas.microsoft.com/office/2014/relationships/chartEx";
/// Relationship type for embedded OLE binary objects (`word/embeddings/*.bin`).
pub const REL_TYPE_OLE_OBJECT: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/oleObject";
/// Relationship type for embedded OPC/arbitrary package attachments (`word/embeddings/*`).
pub const REL_TYPE_PACKAGE: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/package";
/// Relationship type for embedded audio media payloads (`word/media/*`).
pub const REL_TYPE_AUDIO: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/audio";
/// Relationship type for embedded video media payloads (`word/media/*`).
pub const REL_TYPE_VIDEO: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/video";
/// Microsoft Office 2007 relationship type for embedded media payloads (`word/media/*`).
pub const REL_TYPE_MEDIA: &str = "http://schemas.microsoft.com/office/2007/relationships/media";
/// Document relationship type for `word/vbaProject.bin`.
pub const REL_TYPE_VBA_PROJECT: &str =
    "http://schemas.microsoft.com/office/2006/relationships/vbaProject";
/// VBA project relationship type for `word/vbaData.xml`.
pub const REL_TYPE_VBA_DATA: &str =
    "http://schemas.microsoft.com/office/2006/relationships/wordVbaData";
/// VBA project relationship type for `word/vbaProjectSignature.bin`.
pub const REL_TYPE_VBA_PROJECT_SIGNATURE: &str =
    "http://schemas.microsoft.com/office/2006/relationships/vbaProjectSignature";
/// Relationship type for ActiveX control parts (`word/activeX/activeX*.xml`).
pub const REL_TYPE_CONTROL: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/control";
/// ActiveX XML relationship type for binary persistence (`word/activeX/activeX*.bin`).
pub const REL_TYPE_ACTIVEX_CONTROL_BINARY: &str =
    "http://schemas.microsoft.com/office/2006/relationships/activeXControlBinary";
/// Package root relationship type for OPC digital signature origin (`_xmlsignatures/origin.sigs`).
pub const REL_TYPE_DIGITAL_SIGNATURE_ORIGIN: &str =
    "http://schemas.openxmlformats.org/package/2006/relationships/digital-signature/origin";
/// Digital signature origin relationship type for XML signature parts (`_xmlsignatures/sig*.xml`).
pub const REL_TYPE_DIGITAL_SIGNATURE: &str =
    "http://schemas.openxmlformats.org/package/2006/relationships/digital-signature/signature";
/// Digital signature relationship type for X.509 certificate parts.
pub const REL_TYPE_DIGITAL_SIGNATURE_CERTIFICATE: &str =
    "http://schemas.openxmlformats.org/package/2006/relationships/digital-signature/certificate";

/// Maximum aggregate relationships allowed across an OPC package.
pub const MAX_PACKAGE_RELATIONSHIPS: usize = 10_000;

const PAYLOAD_RELATIONSHIP_TYPES: &[&str] = &[
    REL_TYPE_IMAGE,
    REL_TYPE_OLE_OBJECT,
    REL_TYPE_PACKAGE,
    REL_TYPE_AUDIO,
    REL_TYPE_VIDEO,
    REL_TYPE_MEDIA,
    "http://schemas.microsoft.com/office/2007/relationships/hdphoto",
    "http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail",
];

/// Whether a relationship targets a package part or an external resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TargetMode {
    /// Target resolves relative to the owning part inside the package.
    Internal,
    /// Target points outside the package; retained verbatim and never auto-fetched.
    External,
}

/// Authored OPC `<Relationship>` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relationship {
    /// Owning part (`None` for `_rels/.rels`).
    pub owner: Option<PartId>,
    /// Authored relationship `Id` (unique per owner).
    pub id: String,
    /// Relationship `Type` URI.
    pub rel_type: String,
    /// Verbatim authored `Target` string.
    pub raw_target: String,
    /// Internal vs external mode.
    pub target_mode: TargetMode,
    /// Resolved internal target part (`Some` when `Internal`, `None` when `External`).
    pub resolved_target: Option<PartId>,
    /// Significant document order within the `.rels` part.
    pub order: usize,
}

/// Security-classified record of an `External` OPC relationship.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalTargetRecord {
    /// Owning part (`None` for `_rels/.rels`).
    pub owner: Option<PartId>,
    /// Authored relationship `Id`.
    pub id: String,
    /// Relationship `Type` URI.
    pub rel_type: String,
    /// Verbatim authored `Target` string (preserved for lossless round-trip and template checks).
    pub raw_target: String,
    /// Sanitized hyperlink URL (`None` when rejected by hyperlink allowlist).
    pub sanitized_hyperlink: Option<String>,
}

impl ExternalTargetRecord {
    /// Classifies an `attachedTemplate` relationship target against `trusted_templates_dir`.
    #[must_use]
    pub fn attached_template_policy(
        &self,
        trusted_templates_dir: &Path,
    ) -> Option<TemplateTargetPolicy> {
        if self.rel_type == REL_TYPE_ATTACHED_TEMPLATE {
            Some(classify_attached_template_target(
                &self.raw_target,
                trusted_templates_dir,
            ))
        } else {
            None
        }
    }
}

/// Indexed collection of relationships across an OPC package.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RelationshipSet {
    by_owner: BTreeMap<Option<String>, Vec<Relationship>>,
    ids_by_owner: BTreeMap<Option<String>, HashSet<String>>,
    external_targets: Vec<ExternalTargetRecord>,
    total_count: usize,
}

impl RelationshipSet {
    /// Creates an empty relationship set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn owner_key(owner: Option<&PartId>) -> Option<String> {
        owner.map(|p| part_name_key(p.as_str()))
    }

    /// Returns relationships owned by `owner` (`None` for `_rels/.rels`).
    #[must_use]
    pub fn for_owner(&self, owner: Option<&PartId>) -> &[Relationship] {
        self.by_owner
            .get(&Self::owner_key(owner))
            .map_or(&[], Vec::as_slice)
    }

    /// Iterates over all relationships across all owners.
    pub fn all(&self) -> impl Iterator<Item = &Relationship> {
        self.by_owner.values().flat_map(|list| list.iter())
    }

    /// Returns all recorded external targets.
    #[must_use]
    pub fn external_targets(&self) -> &[ExternalTargetRecord] {
        &self.external_targets
    }

    /// Total number of relationships across the package.
    #[must_use]
    pub fn len(&self) -> usize {
        self.total_count
    }

    /// Returns `true` when there are no relationships.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.total_count == 0
    }

    /// Looks up a relationship under `owner` by authored `Id`.
    #[must_use]
    pub fn find_by_id(&self, owner: Option<&PartId>, id: &str) -> Option<&Relationship> {
        self.for_owner(owner).iter().find(|rel| rel.id == id)
    }

    /// Looks up the first relationship under `owner` with `rel_type`.
    #[must_use]
    pub fn find_by_type(&self, owner: Option<&PartId>, rel_type: &str) -> Option<&Relationship> {
        self.for_owner(owner)
            .iter()
            .find(|rel| rel.rel_type == rel_type)
    }

    /// Inserts a relationship while enforcing per-owner unique `Id` and `max_relationships`.
    pub fn add(&mut self, rel: Relationship, max_relationships: usize) -> Result<(), StoreError> {
        if self.total_count >= max_relationships {
            return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                format!("OPC relationship count exceeds maximum {max_relationships}"),
            )));
        }

        let key = Self::owner_key(rel.owner.as_ref());
        let ids = self.ids_by_owner.entry(key.clone()).or_default();
        if !ids.insert(rel.id.clone()) {
            let owner_label = rel.owner.as_ref().map_or("_rels/.rels", PartId::as_str);
            return Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::DuplicateRelationshipId,
                message: format!(
                    "duplicate relationship Id `{}` under `{owner_label}`",
                    rel.id
                ),
            });
        }

        if rel.target_mode == TargetMode::External {
            self.external_targets.push(ExternalTargetRecord {
                owner: rel.owner.clone(),
                id: rel.id.clone(),
                rel_type: rel.rel_type.clone(),
                raw_target: rel.raw_target.clone(),
                sanitized_hyperlink: sanitize_hyperlink_url(&rel.raw_target),
            });
        }

        self.by_owner.entry(key).or_default().push(rel);
        self.total_count += 1;
        Ok(())
    }

    /// Removes a relationship by `owner` and `id`, returning it if found.
    pub fn remove(&mut self, owner: Option<&PartId>, id: &str) -> Option<Relationship> {
        let key = Self::owner_key(owner);
        let list = self.by_owner.get_mut(&key)?;
        let idx = list.iter().position(|r| r.id == id)?;
        let removed = list.remove(idx);
        if list.is_empty() {
            self.by_owner.remove(&key);
        }
        if let Some(ids) = self.ids_by_owner.get_mut(&key) {
            ids.remove(id);
            if ids.is_empty() {
                self.ids_by_owner.remove(&key);
            }
        }
        if removed.target_mode == TargetMode::External {
            self.external_targets
                .retain(|ext| !(Self::owner_key(ext.owner.as_ref()) == key && ext.id == id));
        }
        self.total_count = self.total_count.saturating_sub(1);
        Some(removed)
    }
}

/// Returns `true` when `rel_type` names a binary payload relationship (image, OLE, media, etc.).
#[must_use]
pub fn is_payload_relationship_type(rel_type: &str) -> bool {
    PAYLOAD_RELATIONSHIP_TYPES.contains(&rel_type)
}

/// Strict OOXML relationship type prefix (ISO/IEC 29500 Strict).
const STRICT_REL_TYPE_PREFIX: &str = "http://purl.oclc.org/ooxml/officeDocument/relationships/";
/// Transitional relationship type prefix matching [`STRICT_REL_TYPE_PREFIX`].
const TRANSITIONAL_REL_TYPE_PREFIX: &str =
    "http://schemas.openxmlformats.org/officeDocument/2006/relationships/";

/// Transitional-to-Strict relationship overrides where the local name or namespace differs.
pub const TRANSITIONAL_TO_STRICT_REL: &[(&str, &str)] = &[
    (
        REL_TYPE_EXTENDED_PROPERTIES,
        "http://purl.oclc.org/ooxml/officeDocument/relationships/extendedProperties",
    ),
    (
        REL_TYPE_CUSTOM_PROPERTIES,
        "http://purl.oclc.org/ooxml/officeDocument/relationships/customProperties",
    ),
    (
        "http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail",
        "http://purl.oclc.org/ooxml/officeDocument/relationships/metadata/thumbnail",
    ),
];

/// Returns `true` when `rel_type` is a Strict OOXML relationship URI (`http://purl.oclc.org/ooxml/...`).
#[must_use]
pub fn is_strict_relationship_type(rel_type: &str) -> bool {
    rel_type.starts_with(STRICT_REL_TYPE_PREFIX)
        || rel_type.starts_with("http://purl.oclc.org/ooxml/")
}

/// Returns the Transitional relationship type for a Strict OOXML relationship type, if it is one.
///
/// Strict types share the Transitional local names except for the property and thumbnail
/// relationships, which Transitional spells differently or places in the package namespace.
#[must_use]
pub fn transitional_relationship_type(rel_type: &str) -> Option<String> {
    let local = rel_type.strip_prefix(STRICT_REL_TYPE_PREFIX)?;
    Some(match local {
        "extendedProperties" => REL_TYPE_EXTENDED_PROPERTIES.to_owned(),
        "customProperties" => REL_TYPE_CUSTOM_PROPERTIES.to_owned(),
        "metadata/thumbnail" => {
            "http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail"
                .to_owned()
        }
        other => format!("{TRANSITIONAL_REL_TYPE_PREFIX}{other}"),
    })
}

/// Returns the Strict OOXML relationship type for a Transitional relationship type, if it maps to one.
#[must_use]
pub fn strict_relationship_type(rel_type: &str) -> Option<String> {
    if let Some((_, strict)) = TRANSITIONAL_TO_STRICT_REL
        .iter()
        .find(|(transitional, _)| *transitional == rel_type)
    {
        return Some((*strict).to_owned());
    }
    let local = rel_type.strip_prefix(TRANSITIONAL_REL_TYPE_PREFIX)?;
    Some(format!("{STRICT_REL_TYPE_PREFIX}{local}"))
}

/// Rewrites Strict OOXML `Relationship/@Type` values to Transitional and normalizes Windows
/// path backslashes in internal `Relationship/@Target` values under a parsed `.rels` root.
pub fn normalize_strict_relationship_types(elem: &mut RawXmlElement) {
    let _ = normalize_strict_relationship_types_detecting(elem);
}

/// Rewrites Strict OOXML `Relationship/@Type` values to Transitional and normalizes Windows
/// path backslashes in internal `Relationship/@Target` values, returning `true` if any Strict
/// relationship URI was observed.
pub fn normalize_strict_relationship_types_detecting(elem: &mut RawXmlElement) -> bool {
    let mut saw_strict = false;
    if elem.namespace == XmlNamespace::OpcRels && elem.local_name.as_ref() == "Relationship" {
        let is_external = unqualified_attr(elem, "TargetMode") == Some("External");
        for attr in &mut elem.attributes {
            if attr.namespace != XmlNamespace::None {
                continue;
            }
            if attr.local_name.as_ref() == "Type" {
                if is_strict_relationship_type(&attr.value) {
                    saw_strict = true;
                }
                if let Some(mapped) = transitional_relationship_type(&attr.value) {
                    attr.value = mapped.into_boxed_str();
                }
            } else if attr.local_name.as_ref() == "Target"
                && !is_external
                && !attr.value.starts_with('#')
                && attr.value.contains('\\')
            {
                attr.value = attr.value.replace('\\', "/").into_boxed_str();
            }
        }
    }
    for child in &mut elem.children {
        if let RawXmlNode::Element(child_elem) = child
            && normalize_strict_relationship_types_detecting(child_elem)
        {
            saw_strict = true;
        }
    }
    saw_strict
}

fn unqualified_attr<'a>(elem: &'a RawXmlElement, local: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|attr| attr.namespace == XmlNamespace::None && attr.local_name.as_ref() == local)
        .map(|attr| attr.value.as_ref())
}

fn collect_relationship_elements<'a>(elem: &'a RawXmlElement, out: &mut Vec<&'a RawXmlElement>) {
    if elem.namespace == XmlNamespace::OpcRels && elem.local_name.as_ref() == "Relationship" {
        out.push(elem);
    }
    for child in &elem.children {
        if let RawXmlNode::Element(child_elem) = child {
            collect_relationship_elements(child_elem, out);
        }
    }
}

fn build_relationship(
    owner: Option<&PartId>,
    elem: &RawXmlElement,
    order: usize,
) -> Result<Relationship, StoreError> {
    let id = unqualified_attr(elem, "Id")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| StoreError::PackageInvariant {
            code: PackageInvariantCode::InvalidRelationship,
            message: "missing or empty Relationship @Id".to_owned(),
        })?;
    let rel_type = unqualified_attr(elem, "Type")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| StoreError::PackageInvariant {
            code: PackageInvariantCode::InvalidRelationship,
            message: format!("missing or empty Relationship @Type on `{id}`"),
        })?;
    let raw_target =
        unqualified_attr(elem, "Target").ok_or_else(|| StoreError::PackageInvariant {
            code: PackageInvariantCode::InvalidRelationship,
            message: format!("missing Relationship @Target on `{id}`"),
        })?;

    let target_mode = match unqualified_attr(elem, "TargetMode") {
        None | Some("Internal") => TargetMode::Internal,
        Some("External") => TargetMode::External,
        Some(other) => {
            return Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::InvalidRelationship,
                message: format!("invalid Relationship @TargetMode `{other}` on `{id}`"),
            });
        }
    };

    let resolved_target = match target_mode {
        TargetMode::Internal if raw_target.starts_with('#') => None,
        TargetMode::Internal => Some(resolve_internal_target(owner, raw_target)?),
        TargetMode::External => None,
    };

    Ok(Relationship {
        owner: owner.cloned(),
        id: id.to_owned(),
        rel_type: rel_type.to_owned(),
        raw_target: raw_target.to_owned(),
        target_mode,
        resolved_target,
        order,
    })
}

/// Parses a single `.rels` XML payload for `owner` into a [`RelationshipSet`].
pub fn parse_relationships(
    owner: Option<&PartId>,
    bytes: &[u8],
    limits: &ResourceLimits,
) -> Result<RelationshipSet, StoreError> {
    let mut set = RelationshipSet::new();
    parse_relationships_into(&mut set, owner, bytes, limits)?;
    Ok(set)
}

/// Parses a single `.rels` XML payload and merges its entries into `set`.
pub fn parse_relationships_into(
    set: &mut RelationshipSet,
    owner: Option<&PartId>,
    bytes: &[u8],
    limits: &ResourceLimits,
) -> Result<(), StoreError> {
    let _ = parse_relationships_into_detecting(set, owner, bytes, limits)?;
    Ok(())
}

fn parse_relationships_into_detecting(
    set: &mut RelationshipSet,
    owner: Option<&PartId>,
    bytes: &[u8],
    limits: &ResourceLimits,
) -> Result<bool, StoreError> {
    let mut root = read_xml_bounded(bytes, limits)?;
    if root.local_name.as_ref() != "Relationships" || root.namespace != XmlNamespace::OpcRels {
        return Err(StoreError::PackageInvariant {
            code: PackageInvariantCode::InvalidRelationship,
            message: ".rels root element must be <Relationships> in OPC relationships namespace"
                .to_owned(),
        });
    }
    let saw_strict = normalize_strict_relationship_types_detecting(&mut root);

    let mut elems = Vec::new();
    collect_relationship_elements(&root, &mut elems);

    for (order, elem) in elems.into_iter().enumerate() {
        let rel = build_relationship(owner, elem, order)?;
        set.add(rel, MAX_PACKAGE_RELATIONSHIPS)?;
    }
    Ok(saw_strict)
}

/// Parses all `.rels` parts in a package, enforcing [`MAX_PACKAGE_RELATIONSHIPS`].
pub fn parse_package_relationships<'a, I>(
    rels_parts: I,
    limits: &ResourceLimits,
) -> Result<RelationshipSet, StoreError>
where
    I: IntoIterator<Item = (&'a PartId, &'a [u8])>,
{
    parse_package_relationships_with_conformance(rels_parts, limits).map(|(set, _)| set)
}

/// Parses all `.rels` parts in a package, enforcing [`MAX_PACKAGE_RELATIONSHIPS`], and reports
/// whether any Strict OOXML relationship type URI was encountered.
pub fn parse_package_relationships_with_conformance<'a, I>(
    rels_parts: I,
    limits: &ResourceLimits,
) -> Result<(RelationshipSet, OoxmlConformance), StoreError>
where
    I: IntoIterator<Item = (&'a PartId, &'a [u8])>,
{
    let mut set = RelationshipSet::new();
    let mut saw_strict = false;
    for (part_id, bytes) in rels_parts {
        let Some(owner) = rels_owner_of(part_id) else {
            return Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::InvalidRelationship,
                message: format!("`{}` is not a valid OPC `.rels` path", part_id.as_str()),
            });
        };
        if parse_relationships_into_detecting(&mut set, owner.as_ref(), bytes, limits)? {
            saw_strict = true;
        }
    }
    let conformance = if saw_strict {
        OoxmlConformance::Strict
    } else {
        OoxmlConformance::Transitional
    };
    Ok((set, conformance))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rocx_contracts::{EngineError, PartId, ResourceLimits, TemplateTargetPolicy};

    use super::{
        MAX_PACKAGE_RELATIONSHIPS, REL_TYPE_ATTACHED_TEMPLATE, REL_TYPE_CHART,
        REL_TYPE_DIAGRAM_DRAWING, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_STYLES, TargetMode, is_payload_relationship_type, parse_package_relationships,
        parse_relationships,
    };
    use crate::errors::{PackageInvariantCode, StoreError};

    #[test]
    fn exempts_attached_template_from_hyperlink_stripping_and_rejects_duplicate_ids() {
        let dup_xml = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
            <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/>
        </Relationships>"#;
        let doc = PartId::new("word/document.xml").unwrap();
        assert!(matches!(
            parse_relationships(Some(&doc), dup_xml, &ResourceLimits::DEFAULT),
            Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::DuplicateRelationshipId,
                ..
            })
        ));

        let settings = PartId::new("word/settings.xml").unwrap();
        let ext_xml = format!(
            "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
             <Relationship Id=\"rId1\" Type=\"{REL_TYPE_ATTACHED_TEMPLATE}\" Target=\"file:///C:/Templates/Corp.dotx\" TargetMode=\"External\"/>\
             <Relationship Id=\"rId2\" Type=\"{REL_TYPE_HYPERLINK}\" Target=\"java&#x9;script:alert(1)\" TargetMode=\"External\"/>\
             <Relationship Id=\"rId3\" Type=\"{REL_TYPE_HYPERLINK}\" Target=\"https://example.com/a&#x9;b\" TargetMode=\"External\"/>\
             </Relationships>"
        );
        let set = parse_relationships(
            Some(&settings),
            ext_xml.as_bytes(),
            &ResourceLimits::DEFAULT,
        )
        .expect("parse external rels");
        assert_eq!(set.external_targets().len(), 3);
        assert_eq!(
            set.external_targets()[0].raw_target,
            "file:///C:/Templates/Corp.dotx"
        );
        assert_eq!(
            set.external_targets()[0].attached_template_policy(Path::new(r"C:\Templates")),
            Some(TemplateTargetPolicy::AllowAutoUpdate)
        );
        assert_eq!(set.external_targets()[1].sanitized_hyperlink, None);
        assert_eq!(
            set.external_targets()[2].sanitized_hyperlink.as_deref(),
            Some("https://example.com/ab")
        );
    }

    #[test]
    fn resolves_internal_targets_handles_uppercase_rels_and_enforces_cap() {
        let root_rels_id = PartId::new("_rels/.RELS").unwrap();
        let root_xml = format!(
            "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
             <Relationship Id=\"rId1\" Type=\"{REL_TYPE_OFFICE_DOCUMENT}\" Target=\"word/document.xml\"/>\
             </Relationships>"
        );
        let doc_rels_id = PartId::new("word/_rels/document.xml.RELS").unwrap();
        let doc_xml = format!(
            "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
             <Relationship Id=\"rId1\" Type=\"{REL_TYPE_STYLES}\" Target=\"styles.xml\"/>\
             <Relationship Id=\"rId2\" Type=\"{REL_TYPE_IMAGE}\" Target=\"media/pic.png\"/>\
             </Relationships>"
        );
        let set = parse_package_relationships(
            [
                (&root_rels_id, root_xml.as_bytes()),
                (&doc_rels_id, doc_xml.as_bytes()),
            ],
            &ResourceLimits::DEFAULT,
        )
        .expect("parse package rels");
        assert_eq!(set.len(), 3);

        let main_rel = set.find_by_type(None, REL_TYPE_OFFICE_DOCUMENT).unwrap();
        assert_eq!(main_rel.target_mode, TargetMode::Internal);
        assert_eq!(
            main_rel.resolved_target.as_ref().map(PartId::as_str),
            Some("word/document.xml")
        );
        let doc = PartId::new("word/document.xml").unwrap();
        assert_eq!(
            set.find_by_id(Some(&doc), "rId1")
                .and_then(|r| r.resolved_target.as_ref())
                .map(PartId::as_str),
            Some("word/styles.xml")
        );
        assert!(is_payload_relationship_type(REL_TYPE_IMAGE));
        assert!(!is_payload_relationship_type(REL_TYPE_STYLES));

        let doc = PartId::new("word/document.xml").unwrap();
        let escaping = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="../../secret.xml"/>
        </Relationships>"#;
        assert!(matches!(
            parse_relationships(Some(&doc), escaping, &ResourceLimits::DEFAULT),
            Err(StoreError::BadPartName(_))
        ));

        let mut many = String::from(
            "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
        );
        for i in 0..=MAX_PACKAGE_RELATIONSHIPS {
            many.push_str(&format!(
                "<Relationship Id=\"rId{i}\" Type=\"{REL_TYPE_STYLES}\" Target=\"styles.xml\"/>"
            ));
        }
        many.push_str("</Relationships>");
        assert!(matches!(
            parse_relationships(Some(&doc), many.as_bytes(), &ResourceLimits::DEFAULT),
            Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
        ));
    }

    #[test]
    fn normalizes_strict_ooxml_relationship_types() {
        use super::{
            REL_TYPE_CUSTOM_PROPERTIES, REL_TYPE_EXTENDED_PROPERTIES,
            transitional_relationship_type,
        };

        assert_eq!(
            transitional_relationship_type(
                "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument"
            )
            .as_deref(),
            Some(REL_TYPE_OFFICE_DOCUMENT)
        );
        assert_eq!(
            transitional_relationship_type(
                "http://purl.oclc.org/ooxml/officeDocument/relationships/extendedProperties"
            )
            .as_deref(),
            Some(REL_TYPE_EXTENDED_PROPERTIES)
        );
        assert_eq!(
            transitional_relationship_type(
                "http://purl.oclc.org/ooxml/officeDocument/relationships/customProperties"
            )
            .as_deref(),
            Some(REL_TYPE_CUSTOM_PROPERTIES)
        );
        assert_eq!(
            transitional_relationship_type(
                "http://purl.oclc.org/ooxml/officeDocument/relationships/metadata/thumbnail"
            )
            .as_deref(),
            Some("http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail")
        );
        assert_eq!(transitional_relationship_type(REL_TYPE_STYLES), None);

        let strict_rels = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="rId1" Type="http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument" Target="word/document.xml"/>
            <Relationship Id="rId2" Type="http://purl.oclc.org/ooxml/officeDocument/relationships/extendedProperties" Target="docProps/app.xml"/>
        </Relationships>"#;
        let parsed = parse_relationships(None, strict_rels, &ResourceLimits::DEFAULT)
            .expect("strict rels parse");
        assert_eq!(
            parsed.find_by_id(None, "rId1").unwrap().rel_type,
            REL_TYPE_OFFICE_DOCUMENT
        );
        assert_eq!(
            parsed.find_by_id(None, "rId2").unwrap().rel_type,
            REL_TYPE_EXTENDED_PROPERTIES
        );
    }

    #[test]
    fn chart_and_diagram_drawing_relationship_constants_match_ooxml_uris() {
        assert_eq!(
            REL_TYPE_CHART,
            "http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart"
        );
        assert_eq!(
            REL_TYPE_DIAGRAM_DRAWING,
            "http://schemas.microsoft.com/office/2007/relationships/diagramDrawing"
        );
    }

    #[test]
    fn maps_transitional_relationship_types_to_strict_and_detects_conformance() {
        use super::{
            REL_TYPE_COMMENTS_EXTENDED, REL_TYPE_CORE_PROPERTIES, REL_TYPE_CUSTOM_PROPERTIES,
            REL_TYPE_EXTENDED_PROPERTIES, REL_TYPE_HEADER, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE,
            REL_TYPE_SETTINGS, is_strict_relationship_type,
            parse_package_relationships_with_conformance, strict_relationship_type,
            transitional_relationship_type,
        };
        use crate::namespaces::OoxmlConformance;

        for (transitional, strict) in [
            (
                REL_TYPE_OFFICE_DOCUMENT,
                "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument",
            ),
            (
                REL_TYPE_STYLES,
                "http://purl.oclc.org/ooxml/officeDocument/relationships/styles",
            ),
            (
                REL_TYPE_SETTINGS,
                "http://purl.oclc.org/ooxml/officeDocument/relationships/settings",
            ),
            (
                REL_TYPE_HEADER,
                "http://purl.oclc.org/ooxml/officeDocument/relationships/header",
            ),
            (
                REL_TYPE_HYPERLINK,
                "http://purl.oclc.org/ooxml/officeDocument/relationships/hyperlink",
            ),
            (
                REL_TYPE_IMAGE,
                "http://purl.oclc.org/ooxml/officeDocument/relationships/image",
            ),
            (
                REL_TYPE_EXTENDED_PROPERTIES,
                "http://purl.oclc.org/ooxml/officeDocument/relationships/extendedProperties",
            ),
            (
                REL_TYPE_CUSTOM_PROPERTIES,
                "http://purl.oclc.org/ooxml/officeDocument/relationships/customProperties",
            ),
            (
                "http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail",
                "http://purl.oclc.org/ooxml/officeDocument/relationships/metadata/thumbnail",
            ),
        ] {
            assert_eq!(strict_relationship_type(transitional).as_deref(), Some(strict));
            assert_eq!(transitional_relationship_type(strict).as_deref(), Some(transitional));
            assert!(is_strict_relationship_type(strict));
            assert!(!is_strict_relationship_type(transitional));
        }

        // OPC core-properties and MS extension rels remain unchanged across Strict/Transitional.
        assert_eq!(strict_relationship_type(REL_TYPE_CORE_PROPERTIES), None);
        assert_eq!(strict_relationship_type(REL_TYPE_COMMENTS_EXTENDED), None);

        let root_id = PartId::new("_rels/.rels").unwrap();
        let trans_xml = format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let (_, trans_conf) =
            parse_package_relationships_with_conformance([(&root_id, trans_xml.as_bytes())], &ResourceLimits::DEFAULT)
                .unwrap();
        assert_eq!(trans_conf, OoxmlConformance::Transitional);

        let strict_xml = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
        let (_, strict_conf) =
            parse_package_relationships_with_conformance([(&root_id, strict_xml.as_slice())], &ResourceLimits::DEFAULT)
                .unwrap();
        assert_eq!(strict_conf, OoxmlConformance::Strict);
    }

    #[test]
    fn normalizes_backslashes_in_internal_targets_only_and_keeps_hostile_rejections() {
        let doc = PartId::new("word/document.xml").unwrap();
        let rels_xml = br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
            <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media\image1.png"/>
            <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="\\fileserver\share\doc.pdf" TargetMode="External"/>
        </Relationships>"#;
        let set = parse_relationships(Some(&doc), rels_xml, &ResourceLimits::DEFAULT)
            .expect("internal backslash media target opens cleanly");
        let img = set.find_by_id(Some(&doc), "rId1").unwrap();
        assert_eq!(img.raw_target, "media/image1.png");
        assert_eq!(
            img.resolved_target.as_ref().map(PartId::as_str),
            Some("word/media/image1.png")
        );
        let ext = set.find_by_id(Some(&doc), "rId2").unwrap();
        assert_eq!(ext.target_mode, TargetMode::External);
        assert_eq!(ext.raw_target, r"\\fileserver\share\doc.pdf");

        for hostile in [r"..\..\secret.xml", r"\\srv\share\a.xml", r"C:\win.ini"] {
            let xml = format!(
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="{hostile}"/></Relationships>"#
            );
            assert!(
                matches!(
                    parse_relationships(Some(&doc), xml.as_bytes(), &ResourceLimits::DEFAULT),
                    Err(StoreError::BadPartName(_))
                ),
                "expected reject for hostile target `{hostile}`"
            );
        }
    }
}
