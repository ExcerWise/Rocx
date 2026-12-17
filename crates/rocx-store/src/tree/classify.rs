use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rocx_contracts::{ImportWarning, ImportWarningKind, NodeId, PartId};

use crate::errors::{StoreError, WarningCollector};
use crate::namespaces::{PIC_NS, PrefixTag, WP14_NS, XmlNamespace};
use crate::tree::node::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlAttributeKind, OoxmlElement,
    OoxmlNode, OoxmlPart, OoxmlText,
};
use crate::tree::repair::{repaired_children, stays_generic_under};
use crate::xml::{NamespaceBinding, RawXmlAttr, RawXmlElement, RawXmlNode};
use crate::xml_util::{is_valid_xml_text, is_xml_ncname, parse_i32_bytes, parse_i64_bytes};

const ST_POSITION_OFFSET_MIN: i64 = -2_147_483_648;
const ST_POSITION_OFFSET_MAX: i64 = 2_147_483_647;
const ST_COORDINATE_MIN: i64 = -27_273_042_329_600;
const ST_COORDINATE_MAX: i64 = 27_273_042_316_900;
const ST_POSITIVE_COORDINATE_MAX: i64 = 27_273_042_316_900;
/// Maximum polygon vertices (`wp:start` + `wp:lineTo`) allowed in `wp:wrapPolygon`.
pub const DRAWING_WRAP_POLYGON_MAX_POINTS: usize = 512;

const PROPERTY_REVISION_PARENTS: &[&str] = &[
    "rPr",
    "pPr",
    "trPr",
    "tcPr",
    "tblPr",
    "tblPrEx",
    "numPr",
    "sectPr",
    "rPrChange",
    "pPrChange",
    "trPrChange",
    "tcPrChange",
    "tblPrChange",
    "tblPrExChange",
    "sectPrChange",
];

const CONTENT_CONTROL_INVALID_PARENTS: &[&str] = &[
    "r", "rPr", "pPr", "trPr", "tcPr", "tblPr", "tblPrEx", "numPr", "sectPr", "sdtPr", "sdtEndPr",
];

const SDT_PR_SEQUENCE: &[&str] = &[
    "rPr",
    "alias",
    "tag",
    "id",
    "lock",
    "placeholder",
    "temporary",
    "showingPlcHdr",
    "dataBinding",
    "label",
    "tabIndex",
];

const SDT_PR_TYPE_LOCAL_NAMES: &[&str] = &[
    "equation",
    "comboBox",
    "date",
    "docPartObj",
    "docPartList",
    "dropDownList",
    "picture",
    "richText",
    "text",
    "citation",
    "group",
    "bibliography",
];

const REL_FROM_H_VALUES: &[&str] = &[
    "character",
    "column",
    "insideMargin",
    "leftMargin",
    "margin",
    "outsideMargin",
    "page",
    "rightMargin",
];

const REL_FROM_V_VALUES: &[&str] = &[
    "bottomMargin",
    "insideMargin",
    "line",
    "margin",
    "outsideMargin",
    "page",
    "paragraph",
    "topMargin",
];

const WRAP_TEXT_VALUES: &[&str] = &["bothSides", "left", "right", "largest"];
const ALIGN_H_VALUES: &[&str] = &["center", "inside", "left", "outside", "right"];
const ALIGN_V_VALUES: &[&str] = &["bottom", "center", "inside", "outside", "top"];

/// Parent context passed downward during classification and validation.
#[derive(Debug, Clone)]
pub(crate) struct DrawingParentContext {
    pub wml_local_name: Option<Arc<str>>,
    pub kind: NodeKind,
    pub attributes: Box<[OoxmlAttribute]>,
}

/// Active XML namespace prefix scope propagated down the tree.
#[derive(Debug, Clone)]
pub(crate) struct NamespaceScope {
    bindings: HashMap<String, XmlNamespace>,
}

impl NamespaceScope {
    pub fn root() -> Self {
        let mut bindings = HashMap::with_capacity(4);
        bindings.insert("xml".to_owned(), XmlNamespace::Xml);
        bindings.insert("xmlns".to_owned(), XmlNamespace::Xmlns);
        Self { bindings }
    }

    pub fn push_bindings(&self, declared: &[NamespaceBinding]) -> Result<Self, StoreError> {
        if declared.is_empty() {
            return Ok(self.clone());
        }
        let mut next = self.bindings.clone();
        let mut seen = HashSet::with_capacity(declared.len());
        for binding in declared {
            validate_binding(binding, &mut seen)?;
            next.insert(binding.prefix.clone(), binding.namespace.clone());
        }
        Ok(Self { bindings: next })
    }

    pub fn resolve_element_prefix(&self, prefix: Option<&str>) -> Option<&XmlNamespace> {
        match prefix {
            None => Some(self.bindings.get("").unwrap_or(&XmlNamespace::None)),
            Some("xmlns") => None,
            Some(p) => self.bindings.get(p),
        }
    }

    pub fn resolve_attr_prefix(&self, prefix: Option<&str>) -> Option<&XmlNamespace> {
        match prefix {
            None => Some(&XmlNamespace::None),
            Some("xmlns") => None,
            Some(p) => self.bindings.get(p),
        }
    }

    pub fn resolve_qname_prefix(&self, prefix: Option<&str>) -> Option<&XmlNamespace> {
        match prefix {
            None => Some(self.bindings.get("").unwrap_or(&XmlNamespace::None)),
            Some("xmlns") => None,
            Some(p) => self.bindings.get(p),
        }
    }
}

mod anchored_drawing_children;
use self::anchored_drawing_children::{
    anchor_attributes_valid, count_kind, drawing_kind_legal_parent, drawing_position_valid,
    effect_extent_attributes_valid, is_wp_effect_extent, non_negative_emu_valid,
    relationship_attribute_value, schema_attribute_value, signed_coordinate_valid,
    unsigned_int_attr_valid, valid_drawing_child_structure, validate_binding,
    wrap_effect_extent_children_valid, wrap_polygon_structure_valid, wrap_text_attributes_valid,
};
pub(crate) use self::anchored_drawing_children::{
    attributes_fit_kind, fld_char_attributes_valid, generic_subtree, is_mc_prefix_list_attr,
    is_mc_qname_list_attr, is_qname_valued_attr, is_wml_named, known_attributes_are_valid,
    note_kind_compatible, split_mc_name_match_token, split_qname_token,
    validate_qname_attribute_values,
};

mod valid;
pub(crate) use self::valid::{
    revalidate_repaired_picture, valid_known_kind, validate_drawing_node,
};

mod convert_raw_element;
pub use self::convert_raw_element::build_ooxml_part;
use self::convert_raw_element::demote_drawing_kinds_in_subtree;
pub(crate) use self::convert_raw_element::is_xml_indentation;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnchorSeqTag {
    SimplePos,
    PositionH,
    PositionV,
    Extent,
    EffectExtent,
    Wrap,
    DocPr,
    GraphicFramePr,
    Graphic,
    SizeRelH,
    SizeRelV,
}

enum RetainedChild<'a> {
    Element(&'a RawXmlElement),
    Text(String),
}

struct ConvertedAttrs {
    attributes: Box<[OoxmlAttribute]>,
    compatible_with_known_node: bool,
    has_wml_val: bool,
}

struct BuildCtx<'a> {
    part_id: &'a PartId,
    root_preserve: bool,
    warnings: &'a mut WarningCollector,
}

#[cfg(test)]
mod tests;
