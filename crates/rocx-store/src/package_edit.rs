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

mod validate_package_invariants;
pub(crate) use self::validate_package_invariants::sync_content_types_bytes;
use self::validate_package_invariants::{
    allocate_relationship_id, append_relationship_node, empty_rels_part,
    find_part_key_case_insensitive, find_raw_key_case_insensitive, is_rels_part_id, pkg_err,
    remove_relationship_nodes,
};
pub use self::validate_package_invariants::{
    ensure_part, ensure_raw_part, remove_part, validate_package_invariants,
};

mod relationship;
use self::relationship::settings_schema_insert_index;
pub use self::relationship::{
    add_relationship, ensure_numbering_part, ensure_settings_part, ensure_styles_part,
    has_vba_macros, list_activex_parts, remove_relationship, set_main_document_content_type,
    settings_part_id, strip_vba_macros, styles_part_id,
};
pub(crate) use self::relationship::{
    add_relationship_preserving_id, collect_digital_signature_parts, find_main_rel_part_id,
    package_has_digital_signatures, relative_target_from, remove_empty_rels_part,
    strip_digital_signatures_impl,
};

mod font;
pub(crate) use self::font::{adapt_wml_subtree, update_settings_element_with};

pub use self::font::{upsert_settings_element, write_embedded_fonts_to_package};

/// Result of a schema-ordered `word/settings.xml` child update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingsEditOutcome {
    /// Updated `word/settings.xml` part identifier, or `None` when no change occurred.
    pub settings_part_id: Option<PartId>,
    /// Main-document `.rels` part if a `settings` relationship was created or updated.
    pub rels_part_id: Option<PartId>,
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

#[cfg(test)]
mod tests;
