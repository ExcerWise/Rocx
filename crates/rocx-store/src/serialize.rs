use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

use rocx_contracts::{ImportWarning, ImportWarningKind, ResourceLimits};

use crate::errors::{StoreError, WarningCollector};
pub use crate::namespaces::TRANSITIONAL_TO_STRICT_NS;
use crate::namespaces::{
    ADEC_NS, CP_NS, DC_NS, DCMITYPE_NS, DCTERMS_NS, DRAWINGML_NS, MC_NS, OLE_OFFICE_NS, OMML_NS,
    OoxmlConformance, PIC_NS, RELS_NS, ROCX_EXT_NS, VML_NS, VT_NS, W14_NS, W15_NS, W16_NS,
    W16CEX_NS, W16CID_NS, W16SE_NS, WML_NS, WP_NS, WP14_NS, WPS_NS, XML_NS, XMLNS_NS, XSI_NS,
    XmlNamespace, namespace_uri_for_conformance,
};
use crate::opc::relationships::{strict_relationship_type, transitional_relationship_type};
use crate::tree::classify::{
    is_mc_prefix_list_attr, is_mc_qname_list_attr, is_qname_valued_attr, is_xml_indentation,
    split_mc_name_match_token, split_qname_token,
};
use crate::tree::repair::{own_xml_space, serialized_property_order};
use crate::tree::{NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart};
use crate::xml::NamespaceBinding;
use crate::xml_util::{escape_xml, escape_xml_attr, is_valid_xml_text, is_xml_ncname};

const XML_DECLARATION: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>";

const STANDARD_PREFIXES: &[(&str, &str)] = &[
    (WML_NS, "w"),
    (MC_NS, "mc"),
    (XSI_NS, "xsi"),
    (RELS_NS, "r"),
    (DRAWINGML_NS, "a"),
    (WP_NS, "wp"),
    (PIC_NS, "pic"),
    (W14_NS, "w14"),
    (W15_NS, "w15"),
    (W16_NS, "w16"),
    (W16CID_NS, "w16cid"),
    (W16CEX_NS, "w16cex"),
    (W16SE_NS, "w16se"),
    (OMML_NS, "m"),
    (VML_NS, "v"),
    (OLE_OFFICE_NS, "o"),
    (WPS_NS, "wps"),
    (WP14_NS, "wp14"),
    (ADEC_NS, "adec"),
    (ROCX_EXT_NS, "rocx"),
    (CP_NS, "cp"),
    (DC_NS, "dc"),
    (DCTERMS_NS, "dcterms"),
    (DCMITYPE_NS, "dcmitype"),
];

pub(crate) struct ControlledPrefixes {
    by_uri: BTreeMap<String, String>,
    attribute_aliases: BTreeMap<String, String>,
}

mod controlled_prefix;
use self::controlled_prefix::{
    collect_element_declarations, controlled_attribute_qname, controlled_attribute_value,
    controlled_element_qname, controlled_prefix_map, days_in_month, ordered_unique_attributes,
    parse_ascii_digits, root_scope_and_declarations,
};
pub(crate) use self::controlled_prefix::{
    default_namespace_bindings, extended_bindings, inherited_preserve_of,
    normalized_element_attributes, resolved_mc_name_match_token, resolved_prefix_namespace_set,
    resolved_qname_token, significant_children, wml_text_value_of,
};

mod serialize_element;
pub(crate) use self::serialize_element::serialize_ooxml_part_with_warnings;
pub use self::serialize_element::{
    normalize_iso8601_datetime, serialize_ooxml_element, serialize_ooxml_element_with_conformance,
    serialize_ooxml_part, serialize_ooxml_part_with_conformance,
};

const LEGACY_PROTECTION_ATTRS: &[&str] = &[
    "cryptProviderType",
    "cryptAlgorithmClass",
    "cryptAlgorithmType",
    "cryptAlgorithmSid",
    "cryptSpinCount",
    "cryptProvider",
    "algIdExt",
    "algIdExtSource",
    "cryptProviderTypeExt",
    "cryptProviderTypeExtSource",
    "hash",
    "salt",
];

const TBL_LOOK_BITS: &[(u16, &str)] = &[
    (0x0020, "firstRow"),
    (0x0040, "lastRow"),
    (0x0080, "firstColumn"),
    (0x0100, "lastColumn"),
    (0x0200, "noHBand"),
    (0x0400, "noVBand"),
];

const CNF_STYLE_BITS: &[&str; 12] = &[
    "firstRow",
    "lastRow",
    "firstColumn",
    "lastColumn",
    "oddVBand",
    "evenVBand",
    "oddHBand",
    "evenHBand",
    "firstRowLastColumn",
    "firstRowFirstColumn",
    "lastRowLastColumn",
    "lastRowFirstColumn",
];

struct SerializeCtx<'a> {
    prefixes: &'a ControlledPrefixes,
    conformance: OoxmlConformance,
    part_name: Option<&'a str>,
    warnings: Option<&'a mut WarningCollector>,
}

impl SerializeCtx<'_> {
    fn push_loss_warning(&mut self, message: String) {
        if let Some(warnings) = self.warnings.as_deref_mut() {
            warnings.push(ImportWarning {
                kind: ImportWarningKind::Loss,
                part: self.part_name.map(str::to_owned),
                message,
            });
        }
    }
}

#[cfg(test)]
mod tests;
