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

fn validate_binding<'a>(
    binding: &'a NamespaceBinding,
    seen: &mut HashSet<&'a str>,
) -> Result<(), StoreError> {
    if !seen.insert(binding.prefix.as_str()) {
        return Err(StoreError::Xml(format!(
            "duplicate namespace declaration for prefix `{}`",
            binding.prefix
        )));
    }
    if (!binding.prefix.is_empty() && !is_xml_ncname(&binding.prefix)) || binding.prefix == "xmlns"
    {
        return Err(StoreError::Xml(format!(
            "invalid namespace declaration prefix `{}`",
            binding.prefix
        )));
    }
    if !is_valid_xml_text(binding.namespace.as_str()) {
        return Err(StoreError::InvalidXmlText(
            "namespace URI contains invalid XML 1.0 characters".to_owned(),
        ));
    }
    if binding.namespace == XmlNamespace::Xmlns {
        return Err(StoreError::Xml(
            "cannot bind prefix to reserved XMLNS URI".to_owned(),
        ));
    }
    if (binding.prefix == "xml" && binding.namespace != XmlNamespace::Xml)
        || (binding.prefix != "xml" && binding.namespace == XmlNamespace::Xml)
    {
        return Err(StoreError::Xml(
            "invalid `xml` namespace prefix binding".to_owned(),
        ));
    }
    if !binding.prefix.is_empty() && binding.namespace == XmlNamespace::None {
        return Err(StoreError::Xml(format!(
            "prefixed namespace `xmlns:{}` cannot bind to empty URI",
            binding.prefix
        )));
    }
    Ok(())
}

pub(crate) fn is_wml_named(node: &OoxmlNode, local: &str) -> bool {
    node.as_element().is_some_and(|e| e.is_wml(local))
}

pub(crate) fn generic_subtree(node: &OoxmlNode) -> OoxmlNode {
    match node {
        OoxmlNode::Text(_) => node.clone(),
        OoxmlNode::Element(elem) => {
            let children: Vec<OoxmlNode> = elem.children.iter().map(generic_subtree).collect();
            OoxmlNode::Element(elem.with_kind_and_children(NodeKind::Generic, children))
        }
    }
}

pub(crate) fn attributes_fit_kind(kind: NodeKind, attributes: &[OoxmlAttribute]) -> bool {
    known_attributes_are_valid(kind, attributes)
}

pub(crate) fn known_attributes_are_valid(kind: NodeKind, attributes: &[OoxmlAttribute]) -> bool {
    attributes.iter().all(|attr| match attr.kind() {
        OoxmlAttributeKind::WmlVal => kind.allows_wml_val(),
        OoxmlAttributeKind::XmlSpace => {
            attr.namespace == XmlNamespace::Xml
                && attr.local_name.as_ref() == "space"
                && attr.prefix.as_deref() == Some("xml")
                && matches!(attr.value.as_ref(), "default" | "preserve")
        }
        OoxmlAttributeKind::Generic => {
            !(attr.namespace == XmlNamespace::Xml && attr.local_name.as_ref() == "space")
                && !(attr.namespace == XmlNamespace::Wml && attr.local_name.as_ref() == "val")
        }
    })
}

pub(crate) fn split_qname_token(token: &str) -> Result<(Option<&str>, &str), StoreError> {
    split_name_token(token, false)
}

pub(crate) fn split_mc_name_match_token(token: &str) -> Result<(Option<&str>, &str), StoreError> {
    split_name_token(token, true)
}

fn split_name_token(token: &str, allow_wildcard: bool) -> Result<(Option<&str>, &str), StoreError> {
    if let Some((prefix, local)) = token.split_once(':') {
        let local_valid = is_xml_ncname(local) || (allow_wildcard && local == "*");
        if local.contains(':') || !is_xml_ncname(prefix) || !local_valid {
            return Err(StoreError::Xml(format!("invalid QName token `{token}`")));
        }
        return Ok((Some(prefix), local));
    }
    if !(is_xml_ncname(token) || (allow_wildcard && token == "*")) {
        return Err(StoreError::Xml(format!("invalid QName token `{token}`")));
    }
    Ok((None, token))
}

pub(crate) fn is_mc_prefix_list_attr(
    attr: &OoxmlAttribute,
    owner_ns: &XmlNamespace,
    owner_local: &str,
) -> bool {
    (attr.namespace == XmlNamespace::Mc
        && matches!(attr.local_name.as_ref(), "Ignorable" | "MustUnderstand"))
        || (*owner_ns == XmlNamespace::Mc
            && owner_local == "Choice"
            && attr.namespace == XmlNamespace::None
            && attr.local_name.as_ref() == "Requires")
}

pub(crate) fn is_mc_qname_list_attr(attr: &OoxmlAttribute) -> bool {
    attr.namespace == XmlNamespace::Mc
        && matches!(
            attr.local_name.as_ref(),
            "ProcessContent" | "PreserveElements" | "PreserveAttributes"
        )
}

pub(crate) fn is_qname_valued_attr(attr: &OoxmlAttribute) -> bool {
    is_mc_qname_list_attr(attr)
        || (attr.namespace == XmlNamespace::Xsi && attr.local_name.as_ref() == "type")
}

pub(crate) fn validate_qname_attribute_values(
    attrs: &[OoxmlAttribute],
    scope: &NamespaceScope,
    owner_ns: &XmlNamespace,
    owner_local: &str,
) -> Result<(), StoreError> {
    for attr in attrs {
        if is_mc_prefix_list_attr(attr, owner_ns, owner_local) {
            for prefix in attr.value.split_whitespace() {
                if !is_xml_ncname(prefix) || scope.resolve_qname_prefix(Some(prefix)).is_none() {
                    return Err(StoreError::Xml(format!(
                        "undeclared or invalid prefix `{prefix}` in {}",
                        attr.local_name
                    )));
                }
            }
        } else if is_mc_qname_list_attr(attr) {
            for token in attr.value.split_whitespace() {
                let (prefix, _) = split_mc_name_match_token(token)?;
                if scope.resolve_qname_prefix(prefix).is_none() {
                    return Err(StoreError::Xml(format!(
                        "undeclared QName prefix in `{token}`"
                    )));
                }
            }
        } else if attr.namespace == XmlNamespace::Xsi && attr.local_name.as_ref() == "type" {
            let trimmed = attr.value.trim();
            let (prefix, _) = split_qname_token(trimmed)?;
            if scope.resolve_qname_prefix(prefix).is_none() {
                return Err(StoreError::Xml(format!(
                    "undeclared xsi:type prefix in `{trimmed}`"
                )));
            }
        }
    }
    Ok(())
}

fn wml_or_none_attr<'a>(attrs: &'a [OoxmlAttribute], local: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|a| {
            a.local_name.as_ref() == local
                && matches!(a.namespace, XmlNamespace::Wml | XmlNamespace::None)
        })
        .map(|a| a.value.as_ref())
}

fn parse_strict_i32_decimal(raw: &str) -> Option<i32> {
    let digits = raw.strip_prefix('-').unwrap_or(raw);
    if digits.is_empty() || digits.len() > 10 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    parse_i32_bytes(raw.as_bytes())
}

pub(crate) fn note_kind_compatible(
    kind: NodeKind,
    local_name: &str,
    attrs: &[OoxmlAttribute],
) -> bool {
    match kind {
        NodeKind::Note => {
            if !matches!(local_name, "footnote" | "endnote") {
                return false;
            }
            let Some(id_val) = wml_or_none_attr(attrs, "id") else {
                return false;
            };
            if parse_strict_i32_decimal(id_val).is_none() {
                return false;
            }
            match wml_or_none_attr(attrs, "type") {
                None => true,
                Some("normal" | "separator" | "continuationSeparator" | "continuationNotice") => {
                    true
                }
                Some(_) => false,
            }
        }
        NodeKind::NoteReference => {
            matches!(local_name, "footnoteReference" | "endnoteReference")
                && wml_or_none_attr(attrs, "id")
                    .and_then(parse_strict_i32_decimal)
                    .is_some()
        }
        NodeKind::NoteRef => matches!(local_name, "footnoteRef" | "endnoteRef"),
        NodeKind::Separator => local_name == "separator",
        NodeKind::ContinuationSeparator => local_name == "continuationSeparator",
        NodeKind::Footnotes => local_name == "footnotes",
        NodeKind::Endnotes => local_name == "endnotes",
        _ => true,
    }
}

pub(crate) fn fld_char_attributes_valid(attrs: &[OoxmlAttribute]) -> bool {
    matches!(
        wml_or_none_attr(attrs, "fldCharType"),
        Some("begin" | "separate" | "end")
    )
}

fn schema_attribute_value<'a>(attrs: &'a [OoxmlAttribute], local: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|a| a.namespace == XmlNamespace::None && a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

fn relationship_attribute_value<'a>(attrs: &'a [OoxmlAttribute], local: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|a| a.namespace == XmlNamespace::Rels && a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

fn parse_schema_boolean(raw: Option<&str>) -> Option<bool> {
    let collapsed: String = raw?
        .split([' ', '\t', '\r', '\n'])
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    match collapsed.as_str() {
        "1" | "true" => Some(true),
        "0" | "false" => Some(false),
        _ => None,
    }
}

fn parse_signed_integer(raw: Option<&str>) -> Option<i64> {
    let val = raw?;
    let digits = val.strip_prefix('-').unwrap_or(val);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    parse_i64_bytes(val.as_bytes())
}

fn signed_coordinate_valid(attrs: &[OoxmlAttribute], local: &str) -> bool {
    parse_signed_integer(schema_attribute_value(attrs, local))
        .is_some_and(|n| (ST_COORDINATE_MIN..=ST_COORDINATE_MAX).contains(&n))
}

fn non_negative_emu_valid(attrs: &[OoxmlAttribute], local: &str) -> bool {
    let Some(raw) = schema_attribute_value(attrs, local) else {
        return false;
    };
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    parse_i64_bytes(raw.as_bytes()).is_some_and(|n| (0..=ST_POSITIVE_COORDINATE_MAX).contains(&n))
}

fn unsigned_int_attr_valid(attrs: &[OoxmlAttribute], local: &str) -> bool {
    let Some(raw) = schema_attribute_value(attrs, local) else {
        return false;
    };
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    parse_i64_bytes(raw.as_bytes()).is_some_and(|n| (0..=0xffff_ffff).contains(&n))
}

fn anchor_attributes_valid(attrs: &[OoxmlAttribute]) -> bool {
    for name in ["distT", "distB", "distL", "distR"] {
        if schema_attribute_value(attrs, name).is_some() && !unsigned_int_attr_valid(attrs, name) {
            return false;
        }
    }
    if !unsigned_int_attr_valid(attrs, "relativeHeight") {
        return false;
    }
    for name in ["simplePos", "hidden"] {
        if let Some(val) = schema_attribute_value(attrs, name)
            && parse_schema_boolean(Some(val)).is_none()
        {
            return false;
        }
    }
    for name in ["behindDoc", "locked", "layoutInCell", "allowOverlap"] {
        if parse_schema_boolean(schema_attribute_value(attrs, name)).is_none() {
            return false;
        }
    }
    true
}

fn effect_extent_attributes_valid(attrs: &[OoxmlAttribute]) -> bool {
    ["l", "t", "r", "b"]
        .iter()
        .all(|name| signed_coordinate_valid(attrs, name))
}

fn is_wp_effect_extent(child: &OoxmlNode) -> bool {
    let Some(elem) = child.as_element() else {
        return false;
    };
    elem.kind == NodeKind::DrawingEffectExtent
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wp
            && elem.local_name.as_ref() == "effectExtent")
}

fn wrap_effect_extent_children_valid(children: &[OoxmlNode]) -> bool {
    let extents: Vec<&Arc<OoxmlElement>> = children
        .iter()
        .filter(|c| is_wp_effect_extent(c))
        .filter_map(OoxmlNode::as_element)
        .collect();
    extents.len() <= 1
        && extents
            .iter()
            .all(|e| effect_extent_attributes_valid(&e.attributes))
}

fn count_kind(children: &[OoxmlNode], kind: NodeKind) -> usize {
    children.iter().filter(|c| c.kind() == Some(kind)).count()
}

fn is_drawing_wrap_kind(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::DrawingWrapNone
            | NodeKind::DrawingWrapSquare
            | NodeKind::DrawingWrapTight
            | NodeKind::DrawingWrapThrough
            | NodeKind::DrawingWrapTopBottom
    )
}

fn is_inline_anchor_child_kind(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::DrawingExtent
            | NodeKind::DrawingEffectExtent
            | NodeKind::DrawingDocPr
            | NodeKind::DrawingGraphicFramePr
            | NodeKind::DrawingGraphic
            | NodeKind::DrawingSimplePos
            | NodeKind::DrawingPositionH
            | NodeKind::DrawingPositionV
            | NodeKind::DrawingWrapNone
            | NodeKind::DrawingWrapSquare
            | NodeKind::DrawingWrapTight
            | NodeKind::DrawingWrapThrough
            | NodeKind::DrawingWrapTopBottom
            | NodeKind::Generic
    )
}

fn is_anchor_only_child_kind(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::DrawingSimplePos
            | NodeKind::DrawingPositionH
            | NodeKind::DrawingPositionV
            | NodeKind::DrawingWrapNone
            | NodeKind::DrawingWrapSquare
            | NodeKind::DrawingWrapTight
            | NodeKind::DrawingWrapThrough
            | NodeKind::DrawingWrapTopBottom
    )
}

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

fn anchor_child_tag(child: &OoxmlNode) -> Option<AnchorSeqTag> {
    let elem = child.as_element()?;
    match elem.kind {
        NodeKind::DrawingSimplePos => Some(AnchorSeqTag::SimplePos),
        NodeKind::DrawingPositionH => Some(AnchorSeqTag::PositionH),
        NodeKind::DrawingPositionV => Some(AnchorSeqTag::PositionV),
        NodeKind::DrawingExtent => Some(AnchorSeqTag::Extent),
        NodeKind::DrawingEffectExtent => Some(AnchorSeqTag::EffectExtent),
        k if is_drawing_wrap_kind(k) => Some(AnchorSeqTag::Wrap),
        NodeKind::DrawingDocPr => Some(AnchorSeqTag::DocPr),
        NodeKind::DrawingGraphicFramePr => Some(AnchorSeqTag::GraphicFramePr),
        NodeKind::DrawingGraphic => Some(AnchorSeqTag::Graphic),
        NodeKind::Generic if elem.namespace.as_str() == WP14_NS => match elem.local_name.as_ref() {
            "sizeRelH" => Some(AnchorSeqTag::SizeRelH),
            "sizeRelV" => Some(AnchorSeqTag::SizeRelV),
            _ => None,
        },
        NodeKind::Generic if elem.namespace == XmlNamespace::Wp => match elem.local_name.as_ref() {
            "simplePos" => Some(AnchorSeqTag::SimplePos),
            "positionH" => Some(AnchorSeqTag::PositionH),
            "positionV" => Some(AnchorSeqTag::PositionV),
            "extent" => Some(AnchorSeqTag::Extent),
            "effectExtent" => Some(AnchorSeqTag::EffectExtent),
            "wrapNone" | "wrapSquare" | "wrapTight" | "wrapThrough" | "wrapTopAndBottom" => {
                Some(AnchorSeqTag::Wrap)
            }
            "docPr" => Some(AnchorSeqTag::DocPr),
            "cNvGraphicFramePr" => Some(AnchorSeqTag::GraphicFramePr),
            _ => None,
        },
        NodeKind::Generic if elem.namespace == XmlNamespace::DrawingMl => {
            (elem.local_name.as_ref() == "graphic").then_some(AnchorSeqTag::Graphic)
        }
        _ => None,
    }
}

fn anchored_drawing_children_valid(children: &[OoxmlNode]) -> bool {
    if count_kind(children, NodeKind::DrawingExtent) != 1
        || count_kind(children, NodeKind::DrawingGraphic) != 1
        || !wrap_effect_extent_children_valid(children)
        || count_kind(children, NodeKind::DrawingDocPr) != 1
        || count_kind(children, NodeKind::DrawingGraphicFramePr) > 1
        || count_kind(children, NodeKind::DrawingSimplePos) != 1
        || count_kind(children, NodeKind::DrawingPositionH) != 1
        || count_kind(children, NodeKind::DrawingPositionV) != 1
    {
        return false;
    }

    let wrap_count = children
        .iter()
        .filter(|c| c.kind().is_some_and(is_drawing_wrap_kind))
        .count();
    if wrap_count != 1 {
        return false;
    }

    let extent_ok = children
        .iter()
        .find(|c| c.kind() == Some(NodeKind::DrawingExtent))
        .and_then(OoxmlNode::as_element)
        .is_some_and(|e| {
            non_negative_emu_valid(&e.attributes, "cx")
                && non_negative_emu_valid(&e.attributes, "cy")
        });
    if !extent_ok {
        return false;
    }

    let mut seq = Vec::with_capacity(children.len());
    for child in children {
        let Some(tag) = anchor_child_tag(child) else {
            return false;
        };
        if !child.kind().is_some_and(is_inline_anchor_child_kind)
            && !matches!(tag, AnchorSeqTag::SizeRelH | AnchorSeqTag::SizeRelV)
        {
            return false;
        }
        seq.push(tag);
    }

    let mut idx = 0usize;
    for req in [
        AnchorSeqTag::SimplePos,
        AnchorSeqTag::PositionH,
        AnchorSeqTag::PositionV,
        AnchorSeqTag::Extent,
    ] {
        if seq.get(idx) != Some(&req) {
            return false;
        }
        idx += 1;
    }
    if seq.get(idx) == Some(&AnchorSeqTag::EffectExtent) {
        idx += 1;
    }
    if seq.get(idx) != Some(&AnchorSeqTag::Wrap) {
        return false;
    }
    idx += 1;
    if seq.get(idx) != Some(&AnchorSeqTag::DocPr) {
        return false;
    }
    idx += 1;
    if seq.get(idx) == Some(&AnchorSeqTag::GraphicFramePr) {
        idx += 1;
    }
    if seq.get(idx) != Some(&AnchorSeqTag::Graphic) {
        return false;
    }
    idx += 1;
    if seq.get(idx) == Some(&AnchorSeqTag::SizeRelH) {
        idx += 1;
    }
    if seq.get(idx) == Some(&AnchorSeqTag::SizeRelV) {
        idx += 1;
    }
    idx == seq.len()
}

fn inline_drawing_children_valid(children: &[OoxmlNode]) -> bool {
    if count_kind(children, NodeKind::DrawingExtent) != 1
        || count_kind(children, NodeKind::DrawingGraphic) != 1
        || !wrap_effect_extent_children_valid(children)
        || count_kind(children, NodeKind::DrawingDocPr) > 1
        || count_kind(children, NodeKind::DrawingGraphicFramePr) > 1
    {
        return false;
    }
    for child in children {
        let Some(k) = child.kind() else {
            return false;
        };
        if !is_inline_anchor_child_kind(k) || is_anchor_only_child_kind(k) {
            return false;
        }
    }
    children
        .iter()
        .find(|c| c.kind() == Some(NodeKind::DrawingExtent))
        .and_then(OoxmlNode::as_element)
        .is_some_and(|e| {
            non_negative_emu_valid(&e.attributes, "cx")
                && non_negative_emu_valid(&e.attributes, "cy")
        })
}

fn wrap_polygon_structure_valid(children: &[OoxmlNode]) -> bool {
    if count_kind(children, NodeKind::DrawingWrapPolygonStart) != 1 {
        return false;
    }
    let mut point_count = 0usize;
    let mut seen_line_to = false;
    for child in children {
        match child.kind() {
            Some(NodeKind::Generic) => {}
            Some(NodeKind::DrawingWrapPolygonStart) => {
                if seen_line_to || point_count > 0 {
                    return false;
                }
                point_count += 1;
            }
            Some(NodeKind::DrawingWrapPolygonLineTo) => {
                if point_count == 0 {
                    return false;
                }
                seen_line_to = true;
                point_count += 1;
            }
            _ => return false,
        }
    }
    if !(3..=DRAWING_WRAP_POLYGON_MAX_POINTS).contains(&point_count) {
        return false;
    }
    children
        .iter()
        .find(|c| {
            matches!(
                c.kind(),
                Some(NodeKind::DrawingWrapPolygonStart | NodeKind::DrawingWrapPolygonLineTo)
            )
        })
        .is_some_and(|c| c.kind() == Some(NodeKind::DrawingWrapPolygonStart))
}

fn wrap_text_attributes_valid(attrs: &[OoxmlAttribute]) -> bool {
    schema_attribute_value(attrs, "wrapText").is_some_and(|v| WRAP_TEXT_VALUES.contains(&v))
}

fn drawing_position_valid(
    kind: NodeKind,
    local_name: &str,
    attrs: &[OoxmlAttribute],
    children: &[OoxmlNode],
) -> bool {
    let (expected_local, allowed_rel, allowed_align) = match kind {
        NodeKind::DrawingPositionH => ("positionH", REL_FROM_H_VALUES, ALIGN_H_VALUES),
        NodeKind::DrawingPositionV => ("positionV", REL_FROM_V_VALUES, ALIGN_V_VALUES),
        _ => return false,
    };
    if local_name != expected_local {
        return false;
    }
    let Some(rel_from) = schema_attribute_value(attrs, "relativeFrom") else {
        return false;
    };
    if !allowed_rel.contains(&rel_from) {
        return false;
    }
    let align_count = count_kind(children, NodeKind::DrawingPositionAlign);
    let offset_count = count_kind(children, NodeKind::DrawingPositionOffset);
    if align_count + offset_count != 1 {
        return false;
    }
    if !children.iter().all(|c| {
        c.is_text()
            || matches!(
                c.kind(),
                Some(
                    NodeKind::DrawingPositionAlign
                        | NodeKind::DrawingPositionOffset
                        | NodeKind::Generic
                )
            )
    }) {
        return false;
    }
    if let Some(align_elem) = children
        .iter()
        .find(|c| c.kind() == Some(NodeKind::DrawingPositionAlign))
        .and_then(OoxmlNode::as_element)
    {
        let ok = align_elem
            .children
            .iter()
            .find_map(OoxmlNode::as_text)
            .is_some_and(|t| allowed_align.contains(&t.value.trim()));
        if !ok {
            return false;
        }
    }
    if let Some(offset_elem) = children
        .iter()
        .find(|c| c.kind() == Some(NodeKind::DrawingPositionOffset))
        .and_then(OoxmlNode::as_element)
    {
        let ok = offset_elem
            .children
            .iter()
            .find_map(OoxmlNode::as_text)
            .and_then(|t| parse_signed_integer(Some(t.value.as_ref())))
            .is_some_and(|n| (ST_POSITION_OFFSET_MIN..=ST_POSITION_OFFSET_MAX).contains(&n));
        if !ok {
            return false;
        }
    }
    true
}

fn drawing_kind_legal_parent(kind: NodeKind, parent: Option<&DrawingParentContext>) -> bool {
    if !kind.is_drawing_kind() {
        return true;
    }
    let Some(parent) = parent else {
        return false;
    };
    if parent.kind == NodeKind::Generic {
        return false;
    }
    match kind {
        NodeKind::Drawing => parent.wml_local_name.as_deref() == Some("r"),
        NodeKind::InlineDrawing | NodeKind::AnchoredDrawing => parent.kind == NodeKind::Drawing,
        NodeKind::DrawingExtent
        | NodeKind::DrawingDocPr
        | NodeKind::DrawingGraphicFramePr
        | NodeKind::DrawingGraphic => {
            matches!(
                parent.kind,
                NodeKind::InlineDrawing | NodeKind::AnchoredDrawing
            )
        }
        NodeKind::DrawingEffectExtent => matches!(
            parent.kind,
            NodeKind::InlineDrawing
                | NodeKind::AnchoredDrawing
                | NodeKind::DrawingWrapSquare
                | NodeKind::DrawingWrapTopBottom
        ),
        NodeKind::DrawingSimplePos
        | NodeKind::DrawingPositionH
        | NodeKind::DrawingPositionV
        | NodeKind::DrawingWrapNone
        | NodeKind::DrawingWrapSquare
        | NodeKind::DrawingWrapTight
        | NodeKind::DrawingWrapThrough
        | NodeKind::DrawingWrapTopBottom => parent.kind == NodeKind::AnchoredDrawing,
        NodeKind::DrawingPositionAlign | NodeKind::DrawingPositionOffset => {
            matches!(
                parent.kind,
                NodeKind::DrawingPositionH | NodeKind::DrawingPositionV
            )
        }
        NodeKind::DrawingWrapPolygon => {
            matches!(
                parent.kind,
                NodeKind::DrawingWrapTight | NodeKind::DrawingWrapThrough
            )
        }
        NodeKind::DrawingWrapPolygonStart | NodeKind::DrawingWrapPolygonLineTo => {
            parent.kind == NodeKind::DrawingWrapPolygon
        }
        NodeKind::DrawingGraphicData => parent.kind == NodeKind::DrawingGraphic,
        NodeKind::Picture => {
            parent.kind == NodeKind::DrawingGraphicData
                && schema_attribute_value(&parent.attributes, "uri") == Some(PIC_NS)
        }
        NodeKind::PictureNvPicPr | NodeKind::PictureBlipFill | NodeKind::PictureShapeProperties => {
            parent.kind == NodeKind::Picture
        }
        NodeKind::PictureBlip
        | NodeKind::PictureSrcRect
        | NodeKind::PictureStretch
        | NodeKind::PictureTile => parent.kind == NodeKind::PictureBlipFill,
        NodeKind::PictureTransform | NodeKind::PicturePresetGeometry => {
            parent.kind == NodeKind::PictureShapeProperties
        }
        NodeKind::PictureTransformOffset | NodeKind::PictureTransformExtent => {
            parent.kind == NodeKind::PictureTransform
        }
        _ => false,
    }
}

fn valid_drawing_child_structure(kind: NodeKind, children: &[OoxmlNode]) -> bool {
    match kind {
        NodeKind::Drawing => {
            count_kind(children, NodeKind::InlineDrawing)
                + count_kind(children, NodeKind::AnchoredDrawing)
                == 1
                && children.iter().all(|c| {
                    matches!(
                        c.kind(),
                        Some(
                            NodeKind::InlineDrawing | NodeKind::AnchoredDrawing | NodeKind::Generic
                        )
                    )
                })
        }
        NodeKind::InlineDrawing => inline_drawing_children_valid(children),
        NodeKind::AnchoredDrawing => anchored_drawing_children_valid(children),
        NodeKind::DrawingGraphic => {
            let count = children
                .iter()
                .filter(|c| {
                    c.kind() == Some(NodeKind::DrawingGraphicData)
                        || c.as_element().is_some_and(|e| {
                            e.kind == NodeKind::Generic
                                && e.namespace == XmlNamespace::DrawingMl
                                && e.local_name.as_ref() == "graphicData"
                        })
                })
                .count();
            count == 1
        }
        NodeKind::PictureBlipFill => count_kind(children, NodeKind::PictureBlip) == 1,
        _ => true,
    }
}

// Scrubbing a dropped relationship happens after parsing. Recheck the
// blip and its typed parents bottom-up with the same rules as a reload.
pub(crate) fn revalidate_repaired_picture(elem: Arc<OoxmlElement>) -> Arc<OoxmlElement> {
    if matches!(
        elem.kind,
        NodeKind::PictureBlip | NodeKind::PictureBlipFill | NodeKind::Picture
    ) && !validate_picture_subnode(
        elem.kind,
        &elem.local_name,
        &elem.attributes,
        &elem.children,
    ) {
        let children = demote_drawing_kinds_in_subtree(
            elem.children.to_vec(),
            &elem.namespace,
            &elem.local_name,
        );
        return elem.with_kind_and_children(NodeKind::Generic, children);
    }
    elem
}

fn validate_picture_subnode(
    kind: NodeKind,
    local_name: &str,
    attrs: &[OoxmlAttribute],
    children: &[OoxmlNode],
) -> bool {
    match kind {
        NodeKind::Picture => {
            let typed: Vec<NodeKind> = children
                .iter()
                .filter_map(OoxmlNode::kind)
                .filter(|&k| k != NodeKind::Generic)
                .collect();
            local_name == "pic"
                && children.iter().all(|c| {
                    matches!(
                        c.kind(),
                        Some(
                            NodeKind::PictureNvPicPr
                                | NodeKind::PictureBlipFill
                                | NodeKind::PictureShapeProperties
                                | NodeKind::Generic
                        )
                    )
                })
                && typed
                    == [
                        NodeKind::PictureNvPicPr,
                        NodeKind::PictureBlipFill,
                        NodeKind::PictureShapeProperties,
                    ]
        }
        NodeKind::PictureNvPicPr => {
            local_name == "nvPicPr"
                && children.len() == 2
                && children[0].as_element().is_some_and(|e| {
                    e.kind == NodeKind::Generic
                        && e.namespace == XmlNamespace::Pic
                        && e.local_name.as_ref() == "cNvPr"
                        && unsigned_int_attr_valid(&e.attributes, "id")
                        && schema_attribute_value(&e.attributes, "name").is_some()
                })
                && children[1].as_element().is_some_and(|e| {
                    e.kind == NodeKind::Generic
                        && e.namespace == XmlNamespace::Pic
                        && e.local_name.as_ref() == "cNvPicPr"
                })
        }
        NodeKind::PictureBlipFill => {
            local_name == "blipFill"
                && children.iter().all(|c| {
                    matches!(
                        c.kind(),
                        Some(
                            NodeKind::PictureBlip
                                | NodeKind::PictureSrcRect
                                | NodeKind::PictureStretch
                                | NodeKind::PictureTile
                                | NodeKind::Generic
                        )
                    )
                })
                && count_kind(children, NodeKind::PictureBlip) == 1
                && count_kind(children, NodeKind::PictureSrcRect) <= 1
                && count_kind(children, NodeKind::PictureStretch)
                    + count_kind(children, NodeKind::PictureTile)
                    <= 1
        }
        NodeKind::PictureBlip => {
            local_name == "blip"
                && (relationship_attribute_value(attrs, "embed").is_some()
                    || relationship_attribute_value(attrs, "link").is_some())
                && children.iter().all(|c| c.kind() == Some(NodeKind::Generic))
        }
        NodeKind::PictureSrcRect => local_name == "srcRect" && children.is_empty(),
        NodeKind::PictureStretch | NodeKind::PictureTile => {
            let expected = if kind == NodeKind::PictureStretch {
                "stretch"
            } else {
                "tile"
            };
            local_name == expected && children.iter().all(|c| c.kind() == Some(NodeKind::Generic))
        }
        NodeKind::PictureShapeProperties => {
            local_name == "spPr"
                && children.iter().all(|c| {
                    matches!(
                        c.kind(),
                        Some(
                            NodeKind::PictureTransform
                                | NodeKind::PicturePresetGeometry
                                | NodeKind::Generic
                        )
                    )
                })
                && count_kind(children, NodeKind::PictureTransform) <= 1
                && count_kind(children, NodeKind::PicturePresetGeometry) <= 1
        }
        NodeKind::PictureTransform => {
            local_name == "xfrm"
                && children.iter().all(|c| {
                    matches!(
                        c.kind(),
                        Some(
                            NodeKind::PictureTransformOffset
                                | NodeKind::PictureTransformExtent
                                | NodeKind::Generic
                        )
                    )
                })
                && count_kind(children, NodeKind::PictureTransformOffset) <= 1
                && count_kind(children, NodeKind::PictureTransformExtent) <= 1
        }
        NodeKind::PictureTransformOffset => {
            local_name == "off"
                && signed_coordinate_valid(attrs, "x")
                && signed_coordinate_valid(attrs, "y")
                && children.is_empty()
        }
        NodeKind::PictureTransformExtent => {
            local_name == "ext"
                && non_negative_emu_valid(attrs, "cx")
                && non_negative_emu_valid(attrs, "cy")
                && children.is_empty()
        }
        NodeKind::PicturePresetGeometry => {
            local_name == "prstGeom" && children.iter().all(|c| c.kind() == Some(NodeKind::Generic))
        }
        _ => false,
    }
}

fn validate_wrap_subnode(
    kind: NodeKind,
    local_name: &str,
    attrs: &[OoxmlAttribute],
    children: &[OoxmlNode],
) -> bool {
    match kind {
        NodeKind::DrawingWrapNone => {
            local_name == "wrapNone"
                && count_kind(children, NodeKind::DrawingWrapPolygon) == 0
                && !children.iter().any(is_wp_effect_extent)
        }
        NodeKind::DrawingWrapSquare => {
            local_name == "wrapSquare"
                && count_kind(children, NodeKind::DrawingWrapPolygon) == 0
                && wrap_effect_extent_children_valid(children)
                && children.iter().all(|c| {
                    matches!(
                        c.kind(),
                        Some(NodeKind::DrawingEffectExtent | NodeKind::Generic)
                    )
                })
                && wrap_text_attributes_valid(attrs)
        }
        NodeKind::DrawingWrapTopBottom => {
            local_name == "wrapTopAndBottom"
                && count_kind(children, NodeKind::DrawingWrapPolygon) == 0
                && wrap_effect_extent_children_valid(children)
                && children.iter().all(|c| {
                    matches!(
                        c.kind(),
                        Some(NodeKind::DrawingEffectExtent | NodeKind::Generic)
                    )
                })
        }
        NodeKind::DrawingWrapTight | NodeKind::DrawingWrapThrough => {
            let expected = if kind == NodeKind::DrawingWrapTight {
                "wrapTight"
            } else {
                "wrapThrough"
            };
            local_name == expected
                && count_kind(children, NodeKind::DrawingWrapPolygon) == 1
                && wrap_text_attributes_valid(attrs)
                && !children.iter().any(is_wp_effect_extent)
                && children.iter().all(|c| {
                    matches!(
                        c.kind(),
                        Some(NodeKind::DrawingWrapPolygon | NodeKind::Generic)
                    )
                })
                && children
                    .iter()
                    .find(|c| c.kind() == Some(NodeKind::DrawingWrapPolygon))
                    .and_then(OoxmlNode::as_element)
                    .is_some_and(|p| wrap_polygon_structure_valid(&p.children))
        }
        NodeKind::DrawingWrapPolygon => {
            local_name == "wrapPolygon" && wrap_polygon_structure_valid(children)
        }
        NodeKind::DrawingWrapPolygonStart | NodeKind::DrawingWrapPolygonLineTo => {
            let expected = if kind == NodeKind::DrawingWrapPolygonStart {
                "start"
            } else {
                "lineTo"
            };
            local_name == expected
                && signed_coordinate_valid(attrs, "x")
                && signed_coordinate_valid(attrs, "y")
                && children.is_empty()
        }
        _ => false,
    }
}

pub(crate) fn validate_drawing_node(
    kind: NodeKind,
    local_name: &str,
    attrs: &[OoxmlAttribute],
    children: &[OoxmlNode],
    parent: Option<&DrawingParentContext>,
) -> bool {
    if !kind.is_drawing_kind() {
        return true;
    }
    if !drawing_kind_legal_parent(kind, parent) || !valid_drawing_child_structure(kind, children) {
        return false;
    }
    match kind {
        NodeKind::Drawing => {
            let anchor_elements = children
                .iter()
                .filter(|c| {
                    matches!(
                        c.kind(),
                        Some(NodeKind::InlineDrawing | NodeKind::AnchoredDrawing)
                    ) || c.as_element().is_some_and(|e| {
                        e.kind == NodeKind::Generic
                            && e.namespace == XmlNamespace::Wp
                            && matches!(e.local_name.as_ref(), "inline" | "anchor")
                    })
                })
                .count();
            local_name == "drawing" && anchor_elements == 1
        }
        NodeKind::InlineDrawing => local_name == "inline",
        NodeKind::AnchoredDrawing => local_name == "anchor" && anchor_attributes_valid(attrs),
        NodeKind::DrawingExtent => {
            local_name == "extent"
                && non_negative_emu_valid(attrs, "cx")
                && non_negative_emu_valid(attrs, "cy")
                && children.is_empty()
        }
        NodeKind::DrawingEffectExtent => {
            local_name == "effectExtent"
                && effect_extent_attributes_valid(attrs)
                && children.is_empty()
        }
        NodeKind::DrawingGraphicFramePr => {
            if local_name != "cNvGraphicFramePr" {
                return false;
            }
            let mut lock_count = 0usize;
            for child in children {
                let Some(elem) = child.as_element() else {
                    return false;
                };
                if elem.kind != NodeKind::Generic || elem.namespace != XmlNamespace::DrawingMl {
                    return false;
                }
                match elem.local_name.as_ref() {
                    "graphicFrameLocks" => lock_count += 1,
                    "extLst" => {}
                    _ => return false,
                }
            }
            lock_count <= 1
        }
        NodeKind::DrawingDocPr => {
            local_name == "docPr"
                && children.iter().all(|c| {
                    c.as_element().is_some_and(|e| {
                        e.kind == NodeKind::Generic
                            && e.namespace == XmlNamespace::DrawingMl
                            && matches!(
                                e.local_name.as_ref(),
                                "hlinkClick" | "hlinkHover" | "extLst"
                            )
                    })
                })
        }
        NodeKind::DrawingGraphic => {
            local_name == "graphic"
                && count_kind(children, NodeKind::DrawingGraphicData) <= 1
                && children.iter().all(|c| {
                    matches!(
                        c.kind(),
                        Some(NodeKind::DrawingGraphicData | NodeKind::Generic)
                    )
                })
        }
        NodeKind::DrawingGraphicData => {
            local_name == "graphicData"
                && schema_attribute_value(attrs, "uri") == Some(PIC_NS)
                && count_kind(children, NodeKind::Picture) <= 1
                && children
                    .iter()
                    .all(|c| matches!(c.kind(), Some(NodeKind::Picture | NodeKind::Generic)))
        }
        NodeKind::DrawingSimplePos => {
            local_name == "simplePos"
                && signed_coordinate_valid(attrs, "x")
                && signed_coordinate_valid(attrs, "y")
                && children.is_empty()
        }
        NodeKind::DrawingPositionH | NodeKind::DrawingPositionV => {
            drawing_position_valid(kind, local_name, attrs, children)
        }
        NodeKind::DrawingPositionAlign | NodeKind::DrawingPositionOffset => {
            let expected = if kind == NodeKind::DrawingPositionAlign {
                "align"
            } else {
                "posOffset"
            };
            local_name == expected
                && children
                    .iter()
                    .all(|c| c.is_text() || c.kind() == Some(NodeKind::Generic))
        }
        NodeKind::DrawingWrapNone
        | NodeKind::DrawingWrapSquare
        | NodeKind::DrawingWrapTight
        | NodeKind::DrawingWrapThrough
        | NodeKind::DrawingWrapTopBottom
        | NodeKind::DrawingWrapPolygon
        | NodeKind::DrawingWrapPolygonStart
        | NodeKind::DrawingWrapPolygonLineTo => {
            validate_wrap_subnode(kind, local_name, attrs, children)
        }
        _ => validate_picture_subnode(kind, local_name, attrs, children),
    }
}

fn valid_sdt_children(children: &[OoxmlNode]) -> bool {
    let mut stage = 0u8;
    let mut seen_pr = false;
    let mut seen_end = false;
    let mut seen_content = false;
    for child in children {
        match child.kind() {
            Some(NodeKind::ContentControlProperties) => {
                if stage > 0 || seen_pr {
                    return false;
                }
                seen_pr = true;
                stage = 1;
            }
            Some(NodeKind::ContentControlEndProperties) => {
                if stage > 1 || seen_end {
                    return false;
                }
                seen_end = true;
                stage = 2;
            }
            Some(NodeKind::ContentControlContent) => {
                if stage > 2 || seen_content {
                    return false;
                }
                seen_content = true;
                stage = 3;
            }
            None => return false,
            Some(NodeKind::Generic | NodeKind::BookmarkStart | NodeKind::BookmarkEnd) => {}
            _ => return false,
        }
    }
    true
}

fn valid_sdt_properties_children(children: &[OoxmlNode]) -> bool {
    let mut last_seq: Option<usize> = None;
    let mut seen_type = false;
    let mut seen_seq = [false; 11];
    for child in children {
        let Some(elem) = child.as_element() else {
            return false;
        };
        match elem.kind {
            NodeKind::RunProperties => {
                if seen_seq[0] || seen_type || last_seq.is_some_and(|prev| prev > 0) {
                    return false;
                }
                seen_seq[0] = true;
                last_seq = Some(0);
            }
            NodeKind::ContentControlDropDownList
            | NodeKind::ContentControlComboBox
            | NodeKind::ContentControlDate
            | NodeKind::ContentControlText
            | NodeKind::ContentControlPicture => {
                if seen_type {
                    return false;
                }
                seen_type = true;
            }
            NodeKind::ContentControlDataBinding => {
                let idx = 8usize;
                if seen_seq[idx] || seen_type || last_seq.is_some_and(|prev| prev > idx) {
                    return false;
                }
                seen_seq[idx] = true;
                last_seq = Some(idx);
            }
            NodeKind::ContentControlCheckbox => {}
            NodeKind::Generic => {
                if elem.namespace != XmlNamespace::Wml {
                    continue;
                }
                if let Some(idx) = SDT_PR_SEQUENCE
                    .iter()
                    .position(|&name| name == elem.local_name.as_ref())
                {
                    if seen_seq[idx] || seen_type || last_seq.is_some_and(|prev| prev > idx) {
                        return false;
                    }
                    seen_seq[idx] = true;
                    last_seq = Some(idx);
                } else if SDT_PR_TYPE_LOCAL_NAMES.contains(&elem.local_name.as_ref()) {
                    if seen_type {
                        return false;
                    }
                    seen_type = true;
                }
            }
            _ => return false,
        }
    }
    true
}

fn valid_sdt_kind(kind: NodeKind, children: &[OoxmlNode]) -> bool {
    match kind {
        NodeKind::ContentControl => valid_sdt_children(children),
        NodeKind::ContentControlProperties => valid_sdt_properties_children(children),
        NodeKind::ContentControlEndProperties => {
            children
                .iter()
                .all(|c| matches!(c.kind(), Some(NodeKind::RunProperties | NodeKind::Generic)))
                && count_kind(children, NodeKind::RunProperties) <= 1
        }
        NodeKind::ContentControlContent => children.iter().all(|c| {
            matches!(
                c.kind(),
                Some(
                    NodeKind::Paragraph
                        | NodeKind::Table
                        | NodeKind::Run
                        | NodeKind::TableRow
                        | NodeKind::TableCell
                        | NodeKind::ContentControl
                        | NodeKind::Hyperlink
                        | NodeKind::BookmarkStart
                        | NodeKind::BookmarkEnd
                        | NodeKind::CommentRangeStart
                        | NodeKind::CommentRangeEnd
                        | NodeKind::RevisionInsert
                        | NodeKind::RevisionDelete
                        | NodeKind::RevisionMoveFrom
                        | NodeKind::RevisionMoveTo
                        | NodeKind::Generic
                )
            )
        }),
        NodeKind::ContentControlDropDownList | NodeKind::ContentControlComboBox => {
            children.iter().all(|c| {
                matches!(
                    c.kind(),
                    Some(NodeKind::ContentControlListItem | NodeKind::Generic)
                )
            })
        }
        NodeKind::ContentControlDate => {
            children.iter().all(|c| {
                matches!(
                    c.kind(),
                    Some(
                        NodeKind::ContentControlDateFormat
                            | NodeKind::ContentControlLid
                            | NodeKind::ContentControlStoreMappedDataAs
                            | NodeKind::ContentControlCalendar
                            | NodeKind::Generic
                    )
                )
            }) && count_kind(children, NodeKind::ContentControlDateFormat) <= 1
                && count_kind(children, NodeKind::ContentControlLid) <= 1
                && count_kind(children, NodeKind::ContentControlStoreMappedDataAs) <= 1
                && count_kind(children, NodeKind::ContentControlCalendar) <= 1
        }
        NodeKind::ContentControlCheckbox => {
            children.iter().all(|c| {
                matches!(
                    c.kind(),
                    Some(
                        NodeKind::ContentControlChecked
                            | NodeKind::ContentControlCheckedState
                            | NodeKind::ContentControlUncheckedState
                            | NodeKind::Generic
                    )
                )
            }) && count_kind(children, NodeKind::ContentControlChecked) <= 1
                && count_kind(children, NodeKind::ContentControlCheckedState) <= 1
                && count_kind(children, NodeKind::ContentControlUncheckedState) <= 1
        }
        NodeKind::ContentControlListItem
        | NodeKind::ContentControlDateFormat
        | NodeKind::ContentControlLid
        | NodeKind::ContentControlStoreMappedDataAs
        | NodeKind::ContentControlCalendar
        | NodeKind::ContentControlText
        | NodeKind::ContentControlPicture
        | NodeKind::ContentControlDataBinding
        | NodeKind::ContentControlChecked
        | NodeKind::ContentControlCheckedState
        | NodeKind::ContentControlUncheckedState => children.is_empty(),
        _ => false,
    }
}

fn valid_ruby_children(children: &[OoxmlNode]) -> bool {
    let mut seen_pr = false;
    let mut seen_rt = false;
    let mut seen_base = false;
    for child in children {
        match child.kind() {
            Some(NodeKind::RubyProperties) => {
                if seen_pr || seen_rt || seen_base {
                    return false;
                }
                seen_pr = true;
            }
            Some(NodeKind::RubyText) => {
                if seen_rt || seen_base {
                    return false;
                }
                seen_rt = true;
            }
            Some(NodeKind::RubyBase) => {
                if seen_base {
                    return false;
                }
                seen_base = true;
            }
            Some(NodeKind::Generic) => {}
            _ => return false,
        }
    }
    true
}

pub(crate) fn valid_known_kind(kind: NodeKind, children: &[OoxmlNode]) -> bool {
    if kind.is_drawing_kind() {
        return valid_drawing_child_structure(kind, children);
    }
    match kind {
        NodeKind::Document => {
            children.iter().all(|c| {
                c.kind() == Some(NodeKind::Body)
                    || c.kind().is_some_and(NodeKind::is_preserved_child)
            }) && count_kind(children, NodeKind::Body) == 1
        }
        NodeKind::Body => children.iter().all(|c| {
            c.kind().is_some_and(|k| {
                matches!(k, NodeKind::Paragraph | NodeKind::Table | NodeKind::SubDoc)
                    || k.is_preserved_child()
            })
        }),
        NodeKind::Comment | NodeKind::Note | NodeKind::TableCell => children.iter().all(|c| {
            c.kind().is_some_and(|k| {
                matches!(k, NodeKind::Paragraph | NodeKind::Table) || k.is_preserved_child()
            })
        }),
        NodeKind::Paragraph => {
            let p_pr_idx = children
                .iter()
                .position(|c| c.kind() == Some(NodeKind::ParagraphProperties));
            children.iter().all(|c| {
                c.kind().is_some_and(|k| {
                    matches!(
                        k,
                        NodeKind::ParagraphProperties
                            | NodeKind::Run
                            | NodeKind::FldSimple
                            | NodeKind::SubDoc
                    ) || k.is_content_revision_kind()
                        || k.is_preserved_child()
                })
            }) && p_pr_idx.is_none_or(|i| i == 0)
                && count_kind(children, NodeKind::ParagraphProperties) <= 1
        }
        NodeKind::Hyperlink
        | NodeKind::RevisionInsert
        | NodeKind::RevisionDelete
        | NodeKind::RevisionMoveFrom
        | NodeKind::RevisionMoveTo => children.iter().all(|c| {
            c.kind().is_some_and(|k| {
                matches!(k, NodeKind::Run | NodeKind::Drawing | NodeKind::FldSimple)
                    || k.is_content_revision_kind()
                    || k.is_preserved_child()
            })
        }),
        NodeKind::Run => {
            let r_pr_idx = children
                .iter()
                .position(|c| c.kind() == Some(NodeKind::RunProperties));
            children.iter().all(|c| {
                matches!(
                    c.kind(),
                    Some(
                        NodeKind::RunProperties
                            | NodeKind::Text
                            | NodeKind::DeletedText
                            | NodeKind::Tab
                            | NodeKind::HardBreak
                            | NodeKind::BookmarkStart
                            | NodeKind::BookmarkEnd
                            | NodeKind::CommentReference
                            | NodeKind::FldChar
                            | NodeKind::InstrText
                            | NodeKind::NoteReference
                            | NodeKind::NoteRef
                            | NodeKind::Separator
                            | NodeKind::ContinuationSeparator
                            | NodeKind::Drawing
                            | NodeKind::EmbeddedObject
                            | NodeKind::Ruby
                            | NodeKind::Generic
                    )
                )
            }) && r_pr_idx.is_none_or(|i| i == 0)
                && count_kind(children, NodeKind::RunProperties) <= 1
        }
        NodeKind::Ruby => valid_ruby_children(children),
        NodeKind::RubyText | NodeKind::RubyBase => children.iter().all(|c| {
            c.kind().is_some_and(|k| {
                matches!(k, NodeKind::Run | NodeKind::FldSimple)
                    || k.is_content_revision_kind()
                    || k.is_preserved_child()
            })
        }),
        NodeKind::RunProperties
        | NodeKind::RubyProperties
        | NodeKind::FldChar
        | NodeKind::TableGrid
        | NodeKind::TableProperties
        | NodeKind::EmbeddedObject => children.iter().all(|c| c.kind() == Some(NodeKind::Generic)),
        NodeKind::ParagraphProperties => {
            let r_pr_idx = children
                .iter()
                .position(|c| c.kind() == Some(NodeKind::RunProperties));
            children
                .iter()
                .all(|c| matches!(c.kind(), Some(NodeKind::RunProperties | NodeKind::Generic)))
                && count_kind(children, NodeKind::RunProperties) <= 1
                && r_pr_idx.is_none_or(|idx| {
                    children[idx + 1..].iter().all(|after| {
                        after.as_element().is_some_and(|e| {
                            e.kind == NodeKind::Generic
                                && e.namespace == XmlNamespace::Wml
                                && matches!(e.local_name.as_ref(), "sectPr" | "pPrChange")
                        })
                    })
                })
        }
        NodeKind::Text | NodeKind::DeletedText | NodeKind::InstrText => {
            children.iter().all(OoxmlNode::is_text)
        }
        NodeKind::Tab
        | NodeKind::HardBreak
        | NodeKind::BookmarkStart
        | NodeKind::BookmarkEnd
        | NodeKind::MoveFromRangeStart
        | NodeKind::MoveFromRangeEnd
        | NodeKind::MoveToRangeStart
        | NodeKind::MoveToRangeEnd
        | NodeKind::CommentRangeStart
        | NodeKind::CommentRangeEnd
        | NodeKind::CommentReference
        | NodeKind::NoteReference
        | NodeKind::NoteRef
        | NodeKind::Separator
        | NodeKind::ContinuationSeparator
        | NodeKind::SubDoc => children.is_empty(),
        NodeKind::FldSimple => children.iter().all(|c| {
            c.kind().is_some_and(|k| {
                k == NodeKind::Run || k.is_content_revision_kind() || k.is_preserved_child()
            })
        }),
        NodeKind::Comments => children.iter().all(|c| {
            c.kind()
                .is_some_and(|k| k == NodeKind::Comment || k.is_preserved_child())
        }),
        NodeKind::Footnotes | NodeKind::Endnotes => children
            .iter()
            .all(|c| matches!(c.kind(), Some(NodeKind::Note | NodeKind::Generic))),
        NodeKind::Table => {
            children.iter().all(|c| {
                c.kind().is_some_and(|k| {
                    matches!(
                        k,
                        NodeKind::TableRow | NodeKind::TableProperties | NodeKind::TableGrid
                    ) || k.is_preserved_child()
                })
            }) && count_kind(children, NodeKind::TableProperties) <= 1
                && count_kind(children, NodeKind::TableGrid) <= 1
        }
        NodeKind::TableRow => children.iter().all(|c| {
            c.kind()
                .is_some_and(|k| k == NodeKind::TableCell || k.is_preserved_child())
        }),
        NodeKind::Generic => false,
        _ => valid_sdt_kind(kind, children),
    }
}

fn resolve_drawing_candidate(
    ns: &XmlNamespace,
    local: &str,
    parent: Option<&DrawingParentContext>,
) -> Option<NodeKind> {
    if *ns == XmlNamespace::Wml && local == "drawing" {
        let is_run = parent.and_then(|p| p.wml_local_name.as_deref()) == Some("r");
        return Some(if is_run {
            NodeKind::Drawing
        } else {
            NodeKind::Generic
        });
    }
    let parent = parent?;
    match ns {
        XmlNamespace::Wp => resolve_wp_drawing_candidate(local, parent),
        XmlNamespace::DrawingMl => resolve_dml_drawing_candidate(local, parent),
        XmlNamespace::Pic => resolve_pic_drawing_candidate(local, parent),
        _ => None,
    }
}

fn resolve_wp_drawing_candidate(local: &str, parent: &DrawingParentContext) -> Option<NodeKind> {
    match parent.kind {
        NodeKind::Drawing => match local {
            "inline" => Some(NodeKind::InlineDrawing),
            "anchor" => Some(NodeKind::AnchoredDrawing),
            _ => None,
        },
        NodeKind::InlineDrawing | NodeKind::AnchoredDrawing => match local {
            "extent" => Some(NodeKind::DrawingExtent),
            "effectExtent" => Some(NodeKind::DrawingEffectExtent),
            "docPr" => Some(NodeKind::DrawingDocPr),
            "cNvGraphicFramePr" => Some(NodeKind::DrawingGraphicFramePr),
            "simplePos" if parent.kind == NodeKind::AnchoredDrawing => {
                Some(NodeKind::DrawingSimplePos)
            }
            "positionH" if parent.kind == NodeKind::AnchoredDrawing => {
                Some(NodeKind::DrawingPositionH)
            }
            "positionV" if parent.kind == NodeKind::AnchoredDrawing => {
                Some(NodeKind::DrawingPositionV)
            }
            "wrapNone" if parent.kind == NodeKind::AnchoredDrawing => {
                Some(NodeKind::DrawingWrapNone)
            }
            "wrapSquare" if parent.kind == NodeKind::AnchoredDrawing => {
                Some(NodeKind::DrawingWrapSquare)
            }
            "wrapTight" if parent.kind == NodeKind::AnchoredDrawing => {
                Some(NodeKind::DrawingWrapTight)
            }
            "wrapThrough" if parent.kind == NodeKind::AnchoredDrawing => {
                Some(NodeKind::DrawingWrapThrough)
            }
            "wrapTopAndBottom" if parent.kind == NodeKind::AnchoredDrawing => {
                Some(NodeKind::DrawingWrapTopBottom)
            }
            _ => None,
        },
        NodeKind::DrawingPositionH | NodeKind::DrawingPositionV => match local {
            "align" => Some(NodeKind::DrawingPositionAlign),
            "posOffset" => Some(NodeKind::DrawingPositionOffset),
            _ => None,
        },
        NodeKind::DrawingWrapTight | NodeKind::DrawingWrapThrough if local == "wrapPolygon" => {
            Some(NodeKind::DrawingWrapPolygon)
        }
        NodeKind::DrawingWrapSquare | NodeKind::DrawingWrapTopBottom if local == "effectExtent" => {
            Some(NodeKind::DrawingEffectExtent)
        }
        NodeKind::DrawingWrapPolygon => match local {
            "start" => Some(NodeKind::DrawingWrapPolygonStart),
            "lineTo" => Some(NodeKind::DrawingWrapPolygonLineTo),
            _ => None,
        },
        _ => None,
    }
}

fn resolve_dml_drawing_candidate(local: &str, parent: &DrawingParentContext) -> Option<NodeKind> {
    match parent.kind {
        NodeKind::InlineDrawing | NodeKind::AnchoredDrawing if local == "graphic" => {
            Some(NodeKind::DrawingGraphic)
        }
        NodeKind::DrawingGraphic if local == "graphicData" => Some(NodeKind::DrawingGraphicData),
        NodeKind::PictureBlipFill => match local {
            "blip" => Some(NodeKind::PictureBlip),
            "srcRect" => Some(NodeKind::PictureSrcRect),
            "stretch" => Some(NodeKind::PictureStretch),
            "tile" => Some(NodeKind::PictureTile),
            _ => None,
        },
        NodeKind::PictureTransform => match local {
            "off" => Some(NodeKind::PictureTransformOffset),
            "ext" => Some(NodeKind::PictureTransformExtent),
            _ => None,
        },
        NodeKind::PictureShapeProperties => match local {
            "xfrm" => Some(NodeKind::PictureTransform),
            "prstGeom" => Some(NodeKind::PicturePresetGeometry),
            _ => None,
        },
        _ => None,
    }
}

fn resolve_pic_drawing_candidate(local: &str, parent: &DrawingParentContext) -> Option<NodeKind> {
    match parent.kind {
        NodeKind::DrawingGraphicData if local == "pic" => {
            if schema_attribute_value(&parent.attributes, "uri") == Some(PIC_NS) {
                Some(NodeKind::Picture)
            } else {
                Some(NodeKind::Generic)
            }
        }
        NodeKind::Picture => match local {
            "nvPicPr" => Some(NodeKind::PictureNvPicPr),
            "blipFill" => Some(NodeKind::PictureBlipFill),
            "spPr" => Some(NodeKind::PictureShapeProperties),
            _ => None,
        },
        _ => None,
    }
}

fn candidate_sdt_kind(
    ns: &XmlNamespace,
    local: &str,
    parent_candidate: Option<NodeKind>,
) -> Option<NodeKind> {
    if *ns == XmlNamespace::W14 {
        if parent_candidate == Some(NodeKind::ContentControlCheckbox) {
            return match local {
                "checked" => Some(NodeKind::ContentControlChecked),
                "checkedState" => Some(NodeKind::ContentControlCheckedState),
                "uncheckedState" => Some(NodeKind::ContentControlUncheckedState),
                _ => None,
            };
        }
        return (local == "checkbox").then_some(NodeKind::ContentControlCheckbox);
    }
    if *ns != XmlNamespace::Wml {
        return None;
    }
    if local == "sdt" && parent_candidate == Some(NodeKind::Run) {
        return None;
    }
    if parent_candidate == Some(NodeKind::ContentControlProperties) && local == "picture" {
        return Some(NodeKind::ContentControlPicture);
    }
    if parent_candidate == Some(NodeKind::ContentControlDate) {
        match local {
            "dateFormat" => return Some(NodeKind::ContentControlDateFormat),
            "lid" => return Some(NodeKind::ContentControlLid),
            "storeMappedDataAs" => return Some(NodeKind::ContentControlStoreMappedDataAs),
            "calendar" => return Some(NodeKind::ContentControlCalendar),
            _ => {}
        }
    }
    match local {
        "sdt" => Some(NodeKind::ContentControl),
        "sdtPr" => Some(NodeKind::ContentControlProperties),
        "sdtEndPr" => Some(NodeKind::ContentControlEndProperties),
        "sdtContent" => Some(NodeKind::ContentControlContent),
        "dropDownList" => Some(NodeKind::ContentControlDropDownList),
        "comboBox" => Some(NodeKind::ContentControlComboBox),
        "listItem" => Some(NodeKind::ContentControlListItem),
        "date" => Some(NodeKind::ContentControlDate),
        "text" => Some(NodeKind::ContentControlText),
        "dataBinding" => Some(NodeKind::ContentControlDataBinding),
        _ => None,
    }
}

fn wml_kind_for(local: &str, parent_wml_local: Option<&str>) -> NodeKind {
    match local {
        "ins" => return revision_or_generic(NodeKind::RevisionInsert, parent_wml_local),
        "del" => return revision_or_generic(NodeKind::RevisionDelete, parent_wml_local),
        "moveFrom" => return revision_or_generic(NodeKind::RevisionMoveFrom, parent_wml_local),
        "moveTo" => return revision_or_generic(NodeKind::RevisionMoveTo, parent_wml_local),
        "sdtPr" => {
            return if parent_wml_local == Some("sdt") {
                NodeKind::ContentControlProperties
            } else {
                NodeKind::Generic
            };
        }
        "sdtEndPr" => {
            return if parent_wml_local == Some("sdt") {
                NodeKind::ContentControlEndProperties
            } else {
                NodeKind::Generic
            };
        }
        "sdtContent" => {
            return if parent_wml_local == Some("sdt") {
                NodeKind::ContentControlContent
            } else {
                NodeKind::Generic
            };
        }
        "sdt" => {
            return if parent_wml_local.is_some_and(|p| CONTENT_CONTROL_INVALID_PARENTS.contains(&p))
            {
                NodeKind::Generic
            } else {
                NodeKind::ContentControl
            };
        }
        "br" | "cr" => {
            return if parent_wml_local == Some("r") {
                NodeKind::HardBreak
            } else {
                NodeKind::Generic
            };
        }
        "object" => {
            return if parent_wml_local == Some("r") {
                NodeKind::EmbeddedObject
            } else {
                NodeKind::Generic
            };
        }
        "ruby" => {
            return if parent_wml_local == Some("r") {
                NodeKind::Ruby
            } else {
                NodeKind::Generic
            };
        }
        "rubyPr" => {
            return if parent_wml_local == Some("ruby") {
                NodeKind::RubyProperties
            } else {
                NodeKind::Generic
            };
        }
        "rt" => {
            return if parent_wml_local == Some("ruby") {
                NodeKind::RubyText
            } else {
                NodeKind::Generic
            };
        }
        "rubyBase" => {
            return if parent_wml_local == Some("ruby") {
                NodeKind::RubyBase
            } else {
                NodeKind::Generic
            };
        }
        _ => {}
    }

    if let Some(parent_local) = parent_wml_local
        && stays_generic_under(local, parent_local)
    {
        return NodeKind::Generic;
    }

    match local {
        "document" => NodeKind::Document,
        "body" => NodeKind::Body,
        "p" => NodeKind::Paragraph,
        "r" => NodeKind::Run,
        "rPr" => NodeKind::RunProperties,
        "t" => NodeKind::Text,
        "delText" => NodeKind::DeletedText,
        "pPr" => NodeKind::ParagraphProperties,
        "tab" => NodeKind::Tab,
        "fldChar" => NodeKind::FldChar,
        "instrText" => NodeKind::InstrText,
        "fldSimple" => NodeKind::FldSimple,
        "footnotes" => NodeKind::Footnotes,
        "endnotes" => NodeKind::Endnotes,
        "footnote" | "endnote" => NodeKind::Note,
        "footnoteReference" | "endnoteReference" => NodeKind::NoteReference,
        "footnoteRef" | "endnoteRef" => NodeKind::NoteRef,
        "separator" => NodeKind::Separator,
        "continuationSeparator" => NodeKind::ContinuationSeparator,
        "tbl" => NodeKind::Table,
        "tr" => NodeKind::TableRow,
        "tc" => NodeKind::TableCell,
        "tblGrid" => NodeKind::TableGrid,
        "tblPr" => NodeKind::TableProperties,
        "hyperlink" => NodeKind::Hyperlink,
        "bookmarkStart" => NodeKind::BookmarkStart,
        "bookmarkEnd" => NodeKind::BookmarkEnd,
        "moveFromRangeStart" => NodeKind::MoveFromRangeStart,
        "moveFromRangeEnd" => NodeKind::MoveFromRangeEnd,
        "moveToRangeStart" => NodeKind::MoveToRangeStart,
        "moveToRangeEnd" => NodeKind::MoveToRangeEnd,
        "commentRangeStart" => NodeKind::CommentRangeStart,
        "commentRangeEnd" => NodeKind::CommentRangeEnd,
        "commentReference" => NodeKind::CommentReference,
        "comments" => NodeKind::Comments,
        "comment" => NodeKind::Comment,
        "subDoc" => NodeKind::SubDoc,
        _ => NodeKind::Generic,
    }
}

fn revision_or_generic(kind: NodeKind, parent_wml_local: Option<&str>) -> NodeKind {
    if parent_wml_local.is_some_and(|p| PROPERTY_REVISION_PARENTS.contains(&p)) {
        NodeKind::Generic
    } else {
        kind
    }
}

fn resolve_candidate_kind(
    ns: &XmlNamespace,
    local: &str,
    parent: Option<&DrawingParentContext>,
) -> NodeKind {
    if let Some(drawing_kind) = resolve_drawing_candidate(ns, local, parent) {
        return drawing_kind;
    }
    let parent_wml_local = parent.and_then(|p| p.wml_local_name.as_deref());
    let parent_candidate = parent.and_then(|p| (p.kind != NodeKind::Generic).then_some(p.kind));
    let is_contextual_sdt =
        *ns == XmlNamespace::Wml && matches!(local, "sdtPr" | "sdtEndPr" | "sdtContent");
    if !(is_contextual_sdt && parent_candidate != Some(NodeKind::ContentControl))
        && let Some(sdt_kind) = candidate_sdt_kind(ns, local, parent_candidate)
    {
        if local == "sdt"
            && parent_wml_local.is_some_and(|p| CONTENT_CONTROL_INVALID_PARENTS.contains(&p))
        {
            return NodeKind::Generic;
        }
        return sdt_kind;
    }
    if *ns == XmlNamespace::Wml {
        wml_kind_for(local, parent_wml_local)
    } else {
        NodeKind::Generic
    }
}

fn opens_hosted_wml_story(
    elem: &OoxmlElement,
    parent_ns: &XmlNamespace,
    parent_local: &str,
) -> bool {
    elem.namespace == XmlNamespace::Wml
        && elem.local_name.as_ref() == "txbxContent"
        && *parent_ns == XmlNamespace::Wps
        && parent_local == "txbx"
}

fn demote_drawing_kinds_in_subtree(
    children: Vec<OoxmlNode>,
    parent_ns: &XmlNamespace,
    parent_local: &str,
) -> Vec<OoxmlNode> {
    children
        .into_iter()
        .map(|child| {
            let Some(elem) = child.as_element() else {
                return child;
            };
            if opens_hosted_wml_story(elem, parent_ns, parent_local) {
                return child;
            }
            let next_kind = if elem.kind.is_drawing_kind() {
                NodeKind::Generic
            } else {
                elem.kind
            };
            let demoted_children = demote_drawing_kinds_in_subtree(
                elem.children.to_vec(),
                &elem.namespace,
                &elem.local_name,
            );
            OoxmlNode::Element(elem.with_kind_and_children(next_kind, demoted_children))
        })
        .collect()
}

pub(crate) fn is_xml_indentation(s: &str) -> bool {
    s.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
}

fn preserve_all_text_children(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Generic
            | NodeKind::Text
            | NodeKind::DeletedText
            | NodeKind::InstrText
            | NodeKind::DrawingPositionAlign
            | NodeKind::DrawingPositionOffset
    )
}

enum RetainedChild<'a> {
    Element(&'a RawXmlElement),
    Text(String),
}

fn retained_raw_children(
    children: &[RawXmlNode],
    candidate_kind: NodeKind,
) -> Vec<RetainedChild<'_>> {
    let keep_all_text = preserve_all_text_children(candidate_kind);
    let has_element = children.iter().any(|c| matches!(c, RawXmlNode::Element(_)));
    let has_non_blank_text = children
        .iter()
        .any(|c| matches!(c, RawXmlNode::Text(t) if !is_xml_indentation(t)));

    let mut out: Vec<RetainedChild<'_>> = Vec::with_capacity(children.len());
    for child in children {
        match child {
            RawXmlNode::Element(elem) => out.push(RetainedChild::Element(elem)),
            RawXmlNode::Text(t) => {
                let keep =
                    keep_all_text || !has_element || has_non_blank_text || !is_xml_indentation(t);
                if !keep {
                    continue;
                }
                if let Some(RetainedChild::Text(prev)) = out.last_mut() {
                    prev.push_str(t);
                } else {
                    out.push(RetainedChild::Text(t.as_ref().to_owned()));
                }
            }
        }
    }
    out
}

struct ConvertedAttrs {
    attributes: Box<[OoxmlAttribute]>,
    compatible_with_known_node: bool,
    has_wml_val: bool,
}

fn resolve_raw_attributes(
    raw_attrs: &[RawXmlAttr],
    scope: &NamespaceScope,
) -> Result<ConvertedAttrs, StoreError> {
    let mut attributes = Vec::with_capacity(raw_attrs.len());
    let mut seen: HashSet<(&XmlNamespace, &str)> = HashSet::with_capacity(raw_attrs.len());
    let mut compatible = true;
    let mut has_wml_val = false;

    for raw in raw_attrs {
        if !is_xml_ncname(&raw.local_name) {
            return Err(StoreError::Xml(format!(
                "invalid XML attribute name `{}`",
                raw.local_name
            )));
        }
        if raw.namespace == XmlNamespace::Xmlns || !is_valid_xml_text(&raw.value) {
            return Err(StoreError::Xml(format!(
                "invalid XML attribute namespace or value on `{}`",
                raw.local_name
            )));
        }
        let resolved_ns = scope
            .resolve_attr_prefix(raw.prefix.as_deref())
            .ok_or_else(|| {
                StoreError::Xml(format!(
                    "undeclared attribute prefix `{}`",
                    raw.prefix.as_deref().unwrap_or("")
                ))
            })?;
        if *resolved_ns != raw.namespace {
            return Err(StoreError::Xml(format!(
                "attribute `{}` namespace mismatch",
                raw.local_name
            )));
        }
        if !seen.insert((&raw.namespace, raw.local_name.as_ref())) {
            return Err(StoreError::Xml(format!(
                "duplicate expanded XML attribute `{}`",
                raw.local_name
            )));
        }
        let attr = OoxmlAttribute {
            namespace: raw.namespace.clone(),
            local_name: Arc::clone(&raw.local_name),
            prefix: raw.prefix.clone(),
            value: raw.value.clone(),
        };
        if attr.namespace == XmlNamespace::Xml
            && attr.local_name.as_ref() == "space"
            && attr.kind() != OoxmlAttributeKind::XmlSpace
        {
            compatible = false;
        }
        if attr.kind() == OoxmlAttributeKind::WmlVal {
            has_wml_val = true;
        }
        attributes.push(attr);
    }

    Ok(ConvertedAttrs {
        attributes: attributes.into_boxed_slice(),
        compatible_with_known_node: compatible,
        has_wml_val,
    })
}

struct BuildCtx<'a> {
    part_id: &'a PartId,
    root_preserve: bool,
    warnings: &'a mut WarningCollector,
}

/// Removes prefixes that are not declared in scope from `mc:Ignorable`.
///
/// An undeclared prefix cannot qualify any element or attribute, so listing it as ignorable has
/// no effect. Some third-party generators emit such lists (for example `mc:Ignorable="w14"`
/// without `xmlns:w14`) and Word and LibreOffice open them; the dead tokens are dropped with a
/// repair warning, and the attribute is removed when no token remains. Malformed tokens are
/// kept so [`validate_qname_attribute_values`] still rejects them.
fn without_undeclared_ignorable_prefixes(
    attributes: Box<[OoxmlAttribute]>,
    scope: &NamespaceScope,
    ctx: &mut BuildCtx<'_>,
) -> Box<[OoxmlAttribute]> {
    let is_ignorable = |a: &OoxmlAttribute| {
        a.namespace == XmlNamespace::Mc && a.local_name.as_ref() == "Ignorable"
    };
    let is_dead = |p: &str| is_xml_ncname(p) && scope.resolve_qname_prefix(Some(p)).is_none();
    if !attributes
        .iter()
        .any(|a| is_ignorable(a) && a.value.split_whitespace().any(is_dead))
    {
        return attributes;
    }

    let mut out = Vec::with_capacity(attributes.len());
    for mut attr in attributes.into_vec() {
        if is_ignorable(&attr) {
            let kept: Vec<&str> = attr
                .value
                .split_whitespace()
                .filter(|p| !is_dead(p))
                .collect();
            push_undeclared_ignorable_warning(ctx, &attr.value);
            if kept.is_empty() {
                continue;
            }
            attr.value = kept.join(" ").into_boxed_str();
        }
        out.push(attr);
    }
    out.into_boxed_slice()
}

/// Records the `mc:Ignorable` undeclared-prefix repair for the current part.
fn push_undeclared_ignorable_warning(ctx: &mut BuildCtx<'_>, original: &str) {
    ctx.warnings.push(ImportWarning {
        kind: ImportWarningKind::Repair,
        part: Some(ctx.part_id.as_str().to_owned()),
        message: format!("dropped undeclared prefixes from mc:Ignorable `{original}`"),
    });
}

fn convert_raw_element(
    raw: &RawXmlElement,
    scope: &NamespaceScope,
    parent: Option<&DrawingParentContext>,
    ctx: &mut BuildCtx<'_>,
) -> Result<Arc<OoxmlElement>, StoreError> {
    if !is_xml_ncname(&raw.local_name) {
        return Err(StoreError::Xml(format!(
            "invalid XML element name `{}`",
            raw.local_name
        )));
    }
    if raw.namespace == XmlNamespace::Xmlns {
        return Err(StoreError::Xml(
            "element cannot belong to reserved XMLNS namespace".to_owned(),
        ));
    }

    let next_scope = scope.push_bindings(&raw.namespace_bindings)?;
    let expected_ns = next_scope
        .resolve_element_prefix(raw.prefix.as_deref())
        .ok_or_else(|| {
            StoreError::Xml(format!(
                "undeclared element prefix `{}`",
                raw.prefix.as_deref().unwrap_or("")
            ))
        })?;
    if *expected_ns != raw.namespace {
        return Err(StoreError::Xml(format!(
            "element `{}` namespace mismatch",
            raw.local_name
        )));
    }

    let (prefix_tag, custom_prefix) = PrefixTag::from_prefix(raw.prefix.as_deref());
    let mut attrs = resolve_raw_attributes(&raw.attributes, &next_scope)?;
    attrs.attributes = without_undeclared_ignorable_prefixes(attrs.attributes, &next_scope, ctx);
    validate_qname_attribute_values(
        &attrs.attributes,
        &next_scope,
        &raw.namespace,
        &raw.local_name,
    )?;

    if parent.is_none() {
        ctx.root_preserve = crate::tree::repair::own_xml_space(&attrs.attributes).unwrap_or(false);
    }

    let candidate_kind = resolve_candidate_kind(&raw.namespace, &raw.local_name, parent);
    let retained = retained_raw_children(&raw.children, candidate_kind);
    let child_parent = DrawingParentContext {
        wml_local_name: (raw.namespace == XmlNamespace::Wml).then(|| Arc::clone(&raw.local_name)),
        kind: candidate_kind,
        attributes: attrs.attributes.clone(),
    };

    let mut converted_children = Vec::with_capacity(retained.len());
    for item in retained {
        match item {
            RetainedChild::Text(value) => {
                if !is_valid_xml_text(&value) {
                    return Err(StoreError::InvalidXmlText(
                        "XML text node contains forbidden characters".to_owned(),
                    ));
                }
                converted_children.push(OoxmlNode::Text(Arc::new(OoxmlText {
                    id: NodeId(0),
                    value: value.into_boxed_str(),
                })));
            }
            RetainedChild::Element(child_raw) => {
                let child_elem =
                    convert_raw_element(child_raw, &next_scope, Some(&child_parent), ctx)?;
                converted_children.push(OoxmlNode::Element(child_elem));
            }
        }
    }

    let meta = ElementMeta::from_parts(custom_prefix, Arc::from(raw.namespace_bindings.as_slice()));
    let pre_close = OoxmlElement {
        id: NodeId(0),
        kind: candidate_kind,
        prefix_tag,
        namespace: raw.namespace.clone(),
        local_name: Arc::clone(&raw.local_name),
        meta,
        attributes: attrs.attributes,
        children: Box::new([]),
    };

    let repaired = repaired_children(
        &pre_close,
        candidate_kind,
        ctx.root_preserve,
        converted_children,
        ctx.warnings,
        ctx.part_id,
    );

    let attrs_ok =
        attrs.compatible_with_known_node && (!attrs.has_wml_val || candidate_kind.allows_wml_val());
    let kind_checks_pass = candidate_kind != NodeKind::Generic
        && if candidate_kind.is_drawing_kind() {
            validate_drawing_node(
                candidate_kind,
                &raw.local_name,
                &pre_close.attributes,
                &repaired,
                parent,
            )
        } else {
            valid_known_kind(candidate_kind, &repaired)
                && note_kind_compatible(candidate_kind, &raw.local_name, &pre_close.attributes)
                && (candidate_kind != NodeKind::FldChar
                    || fld_char_attributes_valid(&pre_close.attributes))
        };

    let final_kind = if candidate_kind != NodeKind::Generic && attrs_ok && kind_checks_pass {
        candidate_kind
    } else {
        NodeKind::Generic
    };
    let final_children = if final_kind == NodeKind::Generic && candidate_kind.is_drawing_kind() {
        demote_drawing_kinds_in_subtree(repaired, &raw.namespace, &raw.local_name)
    } else {
        repaired
    };

    let mut elem = OoxmlElement {
        id: NodeId(0),
        kind: final_kind,
        prefix_tag: pre_close.prefix_tag,
        namespace: pre_close.namespace,
        local_name: pre_close.local_name,
        meta: pre_close.meta,
        attributes: pre_close.attributes,
        children: final_children.into_boxed_slice(),
    };
    normalize_text_xml_space(&mut elem);
    Ok(Arc::new(elem))
}

/// Applies the canonical `xml:space` rule to `w:t`/`w:delText`/`w:instrText` elements.
///
/// The serializer writes `xml:space="preserve"` exactly when the text needs it (leading or
/// trailing whitespace, tabs), so an authored redundant or missing attribute would otherwise make
/// the loaded tree differ from its own save/reload. Meaning is unchanged: text without edge
/// whitespace or tabs reads identically with or without the attribute.
fn normalize_text_xml_space(elem: &mut OoxmlElement) {
    if !matches!(
        elem.kind,
        NodeKind::Text | NodeKind::DeletedText | NodeKind::InstrText
    ) {
        return;
    }
    let normalized = crate::serialize::normalized_element_attributes(elem);
    if normalized.as_ref() != elem.attributes.as_ref() {
        elem.attributes = normalized.into_owned().into_boxed_slice();
    }
}

fn assign_node_ids_elem(elem: &mut Arc<OoxmlElement>, alloc: &mut NodeIdAllocator) {
    let mut_elem = Arc::make_mut(elem);
    mut_elem.id = alloc.alloc();
    for child in &mut mut_elem.children {
        match child {
            OoxmlNode::Element(child_elem) => assign_node_ids_elem(child_elem, alloc),
            OoxmlNode::Text(text) => {
                Arc::make_mut(text).id = alloc.alloc();
            }
        }
    }
}

/// Builds a classified, structurally repaired canonical [`OoxmlPart`] from a [`RawXmlElement`] root.
pub fn build_ooxml_part(
    part_id: PartId,
    content_type: impl Into<String>,
    raw_root: &RawXmlElement,
    warnings: &mut WarningCollector,
) -> Result<OoxmlPart, StoreError> {
    let root_scope = NamespaceScope::root();
    let mut ctx = BuildCtx {
        part_id: &part_id,
        root_preserve: false,
        warnings,
    };
    let mut root = convert_raw_element(raw_root, &root_scope, None, &mut ctx)?;
    let mut allocator = NodeIdAllocator::new();
    assign_node_ids_elem(&mut root, &mut allocator);

    Ok(OoxmlPart {
        part_id,
        content_type: content_type.into(),
        root,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use rocx_contracts::{PartId, ResourceLimits};

    use super::build_ooxml_part;
    use crate::errors::WarningCollector;
    use crate::namespaces::WML_NS;
    use crate::tree::node::NodeKind;
    use crate::xml::read_xml_bounded;

    const DOC_CT: &str =
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";

    fn build_doc(
        xml: &str,
    ) -> (
        Result<crate::tree::OoxmlPart, crate::errors::StoreError>,
        usize,
    ) {
        let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
        let mut warnings = WarningCollector::new(100);
        let part = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            DOC_CT,
            &raw,
            &mut warnings,
        );
        (part, warnings.len())
    }

    fn ignorable_value(part: &crate::tree::OoxmlPart) -> Option<String> {
        part.root
            .attributes
            .iter()
            .find(|a| a.local_name.as_ref() == "Ignorable")
            .map(|a| a.value.to_string())
    }

    #[test]
    fn text_elements_carry_canonical_xml_space() {
        let (part, _) = build_doc(&format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t xml:space="preserve">A</w:t><w:t xml:space="preserve"> B</w:t></w:r><w:r><w:delText xml:space="preserve">C</w:delText></w:r></w:p></w:body></w:document>"#
        ));
        let part = part.expect("build");
        let body = part.root.children[0].as_element().unwrap();
        let para = body.children[0].as_element().unwrap();
        let run = para.children[0].as_element().unwrap();
        let redundant = run.children[0].as_element().unwrap();
        let needed = run.children[1].as_element().unwrap();
        assert_eq!(redundant.kind, NodeKind::Text);
        assert!(
            redundant.attributes.is_empty(),
            "redundant preserve dropped"
        );
        assert_eq!(needed.attributes.len(), 1, "edge whitespace keeps preserve");
        assert_eq!(needed.attributes[0].value.as_ref(), "preserve");
        let del_run = para.children[1].as_element();
        if let Some(del_text) = del_run
            .and_then(|r| r.children.first())
            .and_then(|c| c.as_element())
            .filter(|e| e.kind == NodeKind::DeletedText)
        {
            assert!(del_text.attributes.is_empty());
        }
    }

    #[test]
    fn drops_undeclared_ignorable_prefixes_and_keeps_declared_ones() {
        use crate::namespaces::{MC_NS, W14_NS};

        // Undeclared-only list: attribute removed, one repair warning.
        let (part, warns) = build_doc(&format!(
            r#"<w:document xmlns:ns1="{MC_NS}" xmlns:w="{WML_NS}" ns1:Ignorable="w14 wp14 w15"><w:body/></w:document>"#
        ));
        let part = part.expect("undeclared Ignorable prefixes are repaired");
        assert_eq!(ignorable_value(&part), None);
        assert_eq!(warns, 1);

        // Mixed list: declared prefix kept, undeclared ones dropped.
        let (part, warns) = build_doc(&format!(
            r#"<w:document xmlns:mc="{MC_NS}" xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" mc:Ignorable="w14 w15"><w:body/></w:document>"#
        ));
        assert_eq!(ignorable_value(&part.unwrap()).as_deref(), Some("w14"));
        assert_eq!(warns, 1);

        // Fully declared list: untouched, no warning.
        let (part, warns) = build_doc(&format!(
            r#"<w:document xmlns:mc="{MC_NS}" xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" mc:Ignorable="w14"><w:body/></w:document>"#
        ));
        assert_eq!(ignorable_value(&part.unwrap()).as_deref(), Some("w14"));
        assert_eq!(warns, 0);

        // Malformed tokens are still rejected; MustUnderstand is never repaired.
        let (bad, _) = build_doc(&format!(
            r#"<w:document xmlns:mc="{MC_NS}" xmlns:w="{WML_NS}" mc:Ignorable="1bad"><w:body/></w:document>"#
        ));
        assert!(bad.is_err());
        let (must, _) = build_doc(&format!(
            r#"<w:document xmlns:mc="{MC_NS}" xmlns:w="{WML_NS}" mc:MustUnderstand="w14"><w:body/></w:document>"#
        ));
        assert!(must.is_err());
    }

    // Review Focus #5 (classify.rs):
    #[test]
    fn keeps_property_revisions_generic_under_property_parents() {
        let xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:del w:id="2" w:author="B"/><w:rPr><w:ins w:id="1" w:author="A"/></w:rPr></w:pPr>
                    <w:ins w:id="3" w:author="C"><w:r><w:t>x</w:t></w:r></w:ins>
                </w:p>
            </w:body></w:document>"#
        );
        let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
        let mut warnings = WarningCollector::new(100);
        let part = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
            &raw,
            &mut warnings,
        )
        .expect("build part");

        let body = part.root.children[0].as_element().expect("body");
        let para = body.children[0].as_element().expect("p");
        let p_pr = para.children[0].as_element().expect("pPr");
        let p_del = p_pr.children[0].as_element().expect("pPr/del");
        assert_eq!(p_del.kind, NodeKind::Generic);
        let r_pr = p_pr.children[1].as_element().expect("pPr/rPr");
        let r_ins = r_pr.children[0].as_element().expect("rPr/ins");
        assert_eq!(r_ins.kind, NodeKind::Generic);
        let content_ins = para.children[1].as_element().expect("p/ins");
        assert_eq!(content_ins.kind, NodeKind::RevisionInsert);
    }

    fn collect_kinds(
        node: &crate::tree::node::OoxmlNode,
        out: &mut std::collections::HashSet<NodeKind>,
    ) {
        if let crate::tree::node::OoxmlNode::Element(elem) = node {
            out.insert(elem.kind);
            for child in &elem.children {
                collect_kinds(child, out);
            }
        }
    }

    #[test]
    fn promotes_all_96_typed_node_kinds_and_enforces_parent_and_attribute_gates() {
        use crate::namespaces::{DRAWINGML_NS, MC_NS, PIC_NS, RELS_NS, W14_NS, WP_NS, WPS_NS};
        use crate::tree::node::OoxmlNode;
        use crate::tree::validate::validate_part;

        let main_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}" xmlns:r="{RELS_NS}" xmlns:wps="{WPS_NS}" xmlns:mc="{MC_NS}" mc:Ignorable="w14">
              <w:body>
                <w:bookmarkStart w:id="1" w:name="bm"/>
                <w:p>
                  <w:pPr><w:pStyle w:val="Normal"/><w:rPr><w:b/></w:rPr><w:sectPr/></w:pPr>
                  <w:hyperlink w:anchor="bm">
                    <w:r><w:rPr><w:i/></w:rPr><w:t xml:space="preserve">  hello  </w:t><w:tab/><w:br/><w:cr/></w:r>
                  </w:hyperlink>
                  <w:ins w:id="1" w:author="A"><w:r><w:t>new</w:t></w:r></w:ins>
                  <w:del w:id="2" w:author="A"><w:r><w:delText>old</w:delText></w:r></w:del>
                  <w:moveFromRangeStart w:id="3" w:name="mv" w:author="A" w:date="2026-01-01T00:00:00Z"/>
                  <w:moveFrom w:id="4" w:author="A"><w:r><w:t>moved</w:t></w:r></w:moveFrom>
                  <w:moveFromRangeEnd w:id="3"/>
                  <w:moveToRangeStart w:id="5" w:name="mv" w:author="A" w:date="2026-01-01T00:00:00Z"/>
                  <w:moveTo w:id="6" w:author="A"><w:r><w:t>moved</w:t></w:r></w:moveTo>
                  <w:moveToRangeEnd w:id="5"/>
                  <w:commentRangeStart w:id="7"/>
                  <w:r><w:fldChar w:fldCharType="begin"><w:ffData/></w:fldChar><w:instrText> PAGE </w:instrText><w:fldChar w:fldCharType="separate"/><w:t>1</w:t><w:fldChar w:fldCharType="end"/></w:r>
                  <w:fldSimple w:instr="NUMPAGES"><w:r><w:t>1</w:t></w:r></w:fldSimple>
                  <w:r><w:footnoteReference w:id="1"/><w:footnoteRef/><w:separator/><w:continuationSeparator/><w:commentReference w:id="7"/></w:r>
                  <w:commentRangeEnd w:id="7"/>
                  <w:r>
                    <w:drawing>
                      <wp:inline>
                        <wp:extent cx="1000" cy="1000"/>
                        <wp:effectExtent l="0" t="0" r="0" b="0"/>
                        <wp:docPr id="1" name="InlinePic"/>
                        <wp:cNvGraphicFramePr/>
                        <a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="p1"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId1"/><a:srcRect/><a:stretch/></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1000" cy="1000"/></a:xfrm><a:prstGeom prst="rect"/></pic:spPr></pic:pic></a:graphicData></a:graphic>
                      </wp:inline>
                    </w:drawing>
                    <w:drawing>
                      <wp:anchor relativeHeight="1" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:align>left</wp:align></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>100</wp:posOffset></wp:positionV>
                        <wp:extent cx="1000" cy="1000"/>
                        <wp:wrapTight wrapText="bothSides"><wp:wrapPolygon><wp:start x="0" y="0"/><wp:lineTo x="100" y="0"/><wp:lineTo x="100" y="100"/></wp:wrapPolygon></wp:wrapTight>
                        <wp:docPr id="2" name="TightPic"/>
                        <a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="2" name="p2"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:link="rId2"/><a:tile/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic>
                      </wp:anchor>
                    </w:drawing>
                    <w:drawing>
                      <wp:anchor relativeHeight="2" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="500" cy="500"/>
                        <wp:wrapNone/>
                        <wp:docPr id="3" name="NonePic"/>
                        <a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="3" name="p3"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId3"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic>
                      </wp:anchor>
                    </w:drawing>
                    <w:drawing>
                      <wp:anchor relativeHeight="3" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="500" cy="500"/>
                        <wp:wrapSquare wrapText="largest"/>
                        <wp:docPr id="4" name="SquarePic"/>
                        <a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="4" name="p4"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId4"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic>
                      </wp:anchor>
                    </w:drawing>
                    <w:drawing>
                      <wp:anchor relativeHeight="4" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="500" cy="500"/>
                        <wp:wrapThrough wrapText="bothSides"><wp:wrapPolygon><wp:start x="0" y="0"/><wp:lineTo x="10" y="0"/><wp:lineTo x="10" y="10"/></wp:wrapPolygon></wp:wrapThrough>
                        <wp:docPr id="5" name="ThroughPic"/>
                        <a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="5" name="p5"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId5"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic>
                      </wp:anchor>
                    </w:drawing>
                    <w:drawing>
                      <wp:anchor relativeHeight="5" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1">
                        <wp:simplePos x="0" y="0"/>
                        <wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH>
                        <wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV>
                        <wp:extent cx="500" cy="500"/>
                        <wp:wrapTopAndBottom/>
                        <wp:docPr id="6" name="TopBotPic"/>
                        <a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="6" name="p6"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId6"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic>
                      </wp:anchor>
                    </w:drawing>
                  </w:r>
                  <w:r><w:object/></w:r>
                  <w:r><w:ruby><w:rubyPr><w:rubyAlign w:val="center"/><w:hps w:val="10"/><w:hpsRaise w:val="18"/><w:hpsBaseText w:val="20"/><w:lid w:val="ja-JP"/></w:rubyPr><w:rt><w:r><w:t>かん</w:t></w:r></w:rt><w:rubyBase><w:r><w:t>漢</w:t></w:r></w:rubyBase></w:ruby></w:r>
                </w:p>
                <w:sdt><w:sdtPr><w:dataBinding w:xpath="/x"/><w:dropDownList><w:listItem w:displayText="A" w:value="A"/></w:dropDownList></w:sdtPr><w:sdtEndPr><w:rPr/></w:sdtEndPr><w:sdtContent><w:p/></w:sdtContent></w:sdt>
                <w:sdt><w:sdtPr><w:comboBox><w:listItem w:displayText="B" w:value="B"/></w:comboBox></w:sdtPr><w:sdtContent><w:p/></w:sdtContent></w:sdt>
                <w:sdt><w:sdtPr><w:date w:fullDate="2026-01-01T00:00:00Z"><w:dateFormat w:val="yyyy-MM-dd"/><w:lid w:val="en-US"/><w:storeMappedDataAs w:val="date"/><w:calendar w:val="gregorian"/></w:date></w:sdtPr><w:sdtContent><w:p/></w:sdtContent></w:sdt>
                <w:sdt><w:sdtPr><w:text/></w:sdtPr><w:sdtContent><w:p/></w:sdtContent></w:sdt>
                <w:sdt><w:sdtPr><w:picture/></w:sdtPr><w:sdtContent><w:p/></w:sdtContent></w:sdt>
                <w:sdt><w:sdtPr><w14:checkbox><w14:checked w14:val="1"/><w14:checkedState w14:val="2612"/><w14:uncheckedState w14:val="2610"/></w14:checkbox></w:sdtPr><w:sdtContent><w:p/></w:sdtContent></w:sdt>
                <w:tbl><w:tblPr/><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl>
                <w:subDoc r:id="rIdSub1"/>
                <w:p/>
                <w:bookmarkEnd w:id="1"/>
              </w:body>
            </w:document>"#
        );
        let footnotes_xml = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p/></w:footnote></w:footnotes>"#
        );
        let endnotes_xml = format!(
            r#"<w:endnotes xmlns:w="{WML_NS}"><w:endnote w:id="1"><w:p/></w:endnote></w:endnotes>"#
        );
        let comments_xml = format!(
            r#"<w:comments xmlns:w="{WML_NS}"><w:comment w:id="7" w:author="A"><w:p/></w:comment></w:comments>"#
        );

        let mut seen = HashSet::new();
        for (part_path, xml) in [
            ("word/document.xml", main_xml),
            ("word/footnotes.xml", footnotes_xml),
            ("word/endnotes.xml", endnotes_xml),
            ("word/comments.xml", comments_xml),
        ] {
            let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
            let mut w = WarningCollector::new(100);
            let part = build_ooxml_part(
                PartId::new(part_path).unwrap(),
                "application/xml",
                &raw,
                &mut w,
            )
            .expect("build part");
            validate_part(&part).expect("part valid");
            collect_kinds(&OoxmlNode::Element(part.root), &mut seen);
        }

        let missing: Vec<NodeKind> = NodeKind::ALL_TYPED
            .iter()
            .copied()
            .filter(|k| !seen.contains(k))
            .collect();
        assert!(missing.is_empty(), "unpromoted typed kinds: {missing:?}");
    }

    #[test]
    fn enforces_whitespace_stripping_nbsp_preservation_and_wml_val_and_note_gates() {
        use crate::namespaces::{DRAWINGML_NS, PIC_NS, RELS_NS, WP_NS, WPS_NS};
        use crate::tree::node::OoxmlNode;

        // 1) Pretty-printed whitespace between <w:body> children is stripped cleanly;
        //    NBSP (\u{00A0}) between <w:body> children is preserved (demoting body to Generic);
        //    w:t preserves boundary spaces only with xml:space="preserve".
        let pretty_xml = format!(
            "<w:document xmlns:w=\"{WML_NS}\">\n  <w:body>\n    <w:p>\n      <w:r>\n        <w:t xml:space=\"preserve\">  hi  </w:t>\n      </w:r>\n    </w:p>\n  </w:body>\n</w:document>"
        );
        let raw_pretty =
            read_xml_bounded(pretty_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
        let mut w = WarningCollector::new(100);
        let part_pretty = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            "application/xml",
            &raw_pretty,
            &mut w,
        )
        .expect("build");
        let body = part_pretty.root.children[0].as_element().unwrap();
        assert_eq!(body.kind, NodeKind::Body);
        assert_eq!(body.children.len(), 1);
        let t_elem = body.children[0].as_element().unwrap().children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap();
        assert_eq!(
            t_elem.children[0].as_text().unwrap().value.as_ref(),
            "  hi  "
        );

        let nbsp_xml = format!(
            "<w:document xmlns:w=\"{WML_NS}\"><w:body>\u{00A0}<w:p/></w:body></w:document>"
        );
        let raw_nbsp =
            read_xml_bounded(nbsp_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
        let part_nbsp = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            "application/xml",
            &raw_nbsp,
            &mut w,
        )
        .expect("build");
        let nbsp_body = part_nbsp.root.children[0].as_element().unwrap();
        assert_eq!(nbsp_body.kind, NodeKind::Generic);
        assert_eq!(
            nbsp_body.children[0].as_text().unwrap().value.as_ref(),
            "\u{00A0}"
        );

        // 2) Note id gate & stray w:val gate & drawing textbox carve-out.
        let gate_xml = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:id="not-an-int"><w:p/></w:footnote>
                <w:footnote w:id="999999999999"><w:p/></w:footnote>
                <w:footnote w:id="-1" w:type="separator"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
                <w:footnote w:id="1" w:type="bogus"><w:p/></w:footnote>
            </w:footnotes>"#
        );
        let raw_notes =
            read_xml_bounded(gate_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
        let part_notes = build_ooxml_part(
            PartId::new("word/footnotes.xml").unwrap(),
            "application/xml",
            &raw_notes,
            &mut w,
        )
        .expect("build");
        assert_eq!(part_notes.root.children[0].kind(), Some(NodeKind::Generic));
        assert_eq!(part_notes.root.children[1].kind(), Some(NodeKind::Generic));
        assert_eq!(part_notes.root.children[2].kind(), Some(NodeKind::Note));
        assert_eq!(part_notes.root.children[3].kind(), Some(NodeKind::Generic));

        // 3) Hosted wps:txbx/w:txbxContent keeps inner drawing typed when outer graphicData is non-picture.
        let txbx_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="{DRAWINGML_NS}" xmlns:pic="{PIC_NS}" xmlns:r="{RELS_NS}" xmlns:wps="{WPS_NS}">
              <w:body><w:p><w:r><w:drawing><wp:inline><wp:extent cx="100" cy="100"/><a:graphic><a:graphicData uri="urn:shape">
                <wps:wsp><wps:txbx><w:txbxContent><w:p><w:r><w:drawing><wp:inline><wp:extent cx="50" cy="50"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="inner"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p></w:txbxContent></wps:txbx></wps:wsp>
              </a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p></w:body>
            </w:document>"#
        );
        let raw_txbx =
            read_xml_bounded(txbx_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
        let part_txbx = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            "application/xml",
            &raw_txbx,
            &mut w,
        )
        .expect("build");
        let mut kinds = HashSet::new();
        collect_kinds(&OoxmlNode::Element(part_txbx.root), &mut kinds);
        assert!(kinds.contains(&NodeKind::Picture));
    }

    #[test]
    fn ruby_classification_enforces_parent_and_children() {
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
              <w:p>
                <w:r>
                  <w:ruby>
                    <w:rubyPr><w:rubyAlign w:val="center"/><w:hps w:val="10"/><w:hpsRaise w:val="18"/><w:hpsBaseText w:val="20"/><w:lid w:val="ja-JP"/></w:rubyPr>
                    <w:rt><w:r><w:t>かん</w:t></w:r></w:rt>
                    <w:rubyBase><w:r><w:t>漢</w:t></w:r></w:rubyBase>
                  </w:ruby>
                </w:r>
                <w:ruby><w:rt><w:r><w:t>stray</w:t></w:r></w:rt></w:ruby>
              </w:p>
            </w:body></w:document>"#
        );
        let raw = read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
        let mut w = WarningCollector::new(100);
        let part = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            "application/xml",
            &raw,
            &mut w,
        )
        .expect("build");
        let body = part.root.children[0].as_element().unwrap();
        let para = body.children[0].as_element().unwrap();
        let run = para.children[0].as_element().unwrap();
        let ruby = run.children[0].as_element().unwrap();
        assert_eq!(ruby.kind, NodeKind::Ruby);
        assert_eq!(ruby.children[0].kind(), Some(NodeKind::RubyProperties));
        assert_eq!(ruby.children[1].kind(), Some(NodeKind::RubyText));
        assert_eq!(ruby.children[2].kind(), Some(NodeKind::RubyBase));
        // Direct `<w:ruby>` under `<w:p>` (not inside `<w:r>`) stays Generic.
        let stray = para.children[1].as_element().unwrap();
        assert_eq!(stray.kind, NodeKind::Generic);
    }
}
