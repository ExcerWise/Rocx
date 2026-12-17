use super::{
    ALIGN_H_VALUES, ALIGN_V_VALUES, AnchorSeqTag, Arc, DRAWING_WRAP_POLYGON_MAX_POINTS,
    DrawingParentContext, HashSet, NamespaceBinding, NamespaceScope, NodeKind, OoxmlAttribute,
    OoxmlAttributeKind, OoxmlElement, OoxmlNode, PIC_NS, REL_FROM_H_VALUES, REL_FROM_V_VALUES,
    ST_COORDINATE_MAX, ST_COORDINATE_MIN, ST_POSITION_OFFSET_MAX, ST_POSITION_OFFSET_MIN,
    ST_POSITIVE_COORDINATE_MAX, StoreError, WP14_NS, WRAP_TEXT_VALUES, XmlNamespace,
    is_valid_xml_text, is_xml_ncname, parse_i32_bytes, parse_i64_bytes,
};

pub(super) fn validate_binding<'a>(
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

pub(super) fn split_name_token(
    token: &str,
    allow_wildcard: bool,
) -> Result<(Option<&str>, &str), StoreError> {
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

pub(super) fn wml_or_none_attr<'a>(attrs: &'a [OoxmlAttribute], local: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|a| {
            a.local_name.as_ref() == local
                && matches!(a.namespace, XmlNamespace::Wml | XmlNamespace::None)
        })
        .map(|a| a.value.as_ref())
}

pub(super) fn parse_strict_i32_decimal(raw: &str) -> Option<i32> {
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

pub(super) fn schema_attribute_value<'a>(
    attrs: &'a [OoxmlAttribute],
    local: &str,
) -> Option<&'a str> {
    attrs
        .iter()
        .find(|a| a.namespace == XmlNamespace::None && a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

pub(super) fn relationship_attribute_value<'a>(
    attrs: &'a [OoxmlAttribute],
    local: &str,
) -> Option<&'a str> {
    attrs
        .iter()
        .find(|a| a.namespace == XmlNamespace::Rels && a.local_name.as_ref() == local)
        .map(|a| a.value.as_ref())
}

pub(super) fn parse_schema_boolean(raw: Option<&str>) -> Option<bool> {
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

pub(super) fn parse_signed_integer(raw: Option<&str>) -> Option<i64> {
    let val = raw?;
    let digits = val.strip_prefix('-').unwrap_or(val);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    parse_i64_bytes(val.as_bytes())
}

pub(super) fn signed_coordinate_valid(attrs: &[OoxmlAttribute], local: &str) -> bool {
    parse_signed_integer(schema_attribute_value(attrs, local))
        .is_some_and(|n| (ST_COORDINATE_MIN..=ST_COORDINATE_MAX).contains(&n))
}

pub(super) fn non_negative_emu_valid(attrs: &[OoxmlAttribute], local: &str) -> bool {
    let Some(raw) = schema_attribute_value(attrs, local) else {
        return false;
    };
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    parse_i64_bytes(raw.as_bytes()).is_some_and(|n| (0..=ST_POSITIVE_COORDINATE_MAX).contains(&n))
}

pub(super) fn unsigned_int_attr_valid(attrs: &[OoxmlAttribute], local: &str) -> bool {
    let Some(raw) = schema_attribute_value(attrs, local) else {
        return false;
    };
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    parse_i64_bytes(raw.as_bytes()).is_some_and(|n| (0..=0xffff_ffff).contains(&n))
}

pub(super) fn anchor_attributes_valid(attrs: &[OoxmlAttribute]) -> bool {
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

pub(super) fn effect_extent_attributes_valid(attrs: &[OoxmlAttribute]) -> bool {
    ["l", "t", "r", "b"]
        .iter()
        .all(|name| signed_coordinate_valid(attrs, name))
}

pub(super) fn is_wp_effect_extent(child: &OoxmlNode) -> bool {
    let Some(elem) = child.as_element() else {
        return false;
    };
    elem.kind == NodeKind::DrawingEffectExtent
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wp
            && elem.local_name.as_ref() == "effectExtent")
}

pub(super) fn wrap_effect_extent_children_valid(children: &[OoxmlNode]) -> bool {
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

pub(super) fn count_kind(children: &[OoxmlNode], kind: NodeKind) -> usize {
    children.iter().filter(|c| c.kind() == Some(kind)).count()
}

pub(super) fn is_drawing_wrap_kind(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::DrawingWrapNone
            | NodeKind::DrawingWrapSquare
            | NodeKind::DrawingWrapTight
            | NodeKind::DrawingWrapThrough
            | NodeKind::DrawingWrapTopBottom
    )
}

pub(super) fn is_inline_anchor_child_kind(kind: NodeKind) -> bool {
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

pub(super) fn is_anchor_only_child_kind(kind: NodeKind) -> bool {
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

pub(super) fn anchor_child_tag(child: &OoxmlNode) -> Option<AnchorSeqTag> {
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

pub(super) fn anchored_drawing_children_valid(children: &[OoxmlNode]) -> bool {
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

pub(super) fn inline_drawing_children_valid(children: &[OoxmlNode]) -> bool {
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

pub(super) fn wrap_polygon_structure_valid(children: &[OoxmlNode]) -> bool {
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

pub(super) fn wrap_text_attributes_valid(attrs: &[OoxmlAttribute]) -> bool {
    schema_attribute_value(attrs, "wrapText").is_some_and(|v| WRAP_TEXT_VALUES.contains(&v))
}

pub(super) fn drawing_position_valid(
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

pub(super) fn drawing_kind_legal_parent(
    kind: NodeKind,
    parent: Option<&DrawingParentContext>,
) -> bool {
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

pub(super) fn valid_drawing_child_structure(kind: NodeKind, children: &[OoxmlNode]) -> bool {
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
