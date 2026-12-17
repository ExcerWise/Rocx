use super::{
    Arc, BuildCtx, CONTENT_CONTROL_INVALID_PARENTS, ConvertedAttrs, DrawingParentContext,
    ElementMeta, HashSet, ImportWarning, ImportWarningKind, NamespaceScope, NodeId,
    NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlAttributeKind, OoxmlElement, OoxmlNode,
    OoxmlPart, OoxmlText, PIC_NS, PROPERTY_REVISION_PARENTS, PartId, PrefixTag, RawXmlAttr,
    RawXmlElement, RawXmlNode, RetainedChild, StoreError, WarningCollector, XmlNamespace,
    fld_char_attributes_valid, is_valid_xml_text, is_xml_ncname, note_kind_compatible,
    repaired_children, schema_attribute_value, stays_generic_under, valid_known_kind,
    validate_drawing_node, validate_qname_attribute_values,
};

pub(super) fn resolve_drawing_candidate(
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

pub(super) fn resolve_wp_drawing_candidate(
    local: &str,
    parent: &DrawingParentContext,
) -> Option<NodeKind> {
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

pub(super) fn resolve_dml_drawing_candidate(
    local: &str,
    parent: &DrawingParentContext,
) -> Option<NodeKind> {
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

pub(super) fn resolve_pic_drawing_candidate(
    local: &str,
    parent: &DrawingParentContext,
) -> Option<NodeKind> {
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

pub(super) fn candidate_sdt_kind(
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

pub(super) fn wml_kind_for(local: &str, parent_wml_local: Option<&str>) -> NodeKind {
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

pub(super) fn revision_or_generic(kind: NodeKind, parent_wml_local: Option<&str>) -> NodeKind {
    if parent_wml_local.is_some_and(|p| PROPERTY_REVISION_PARENTS.contains(&p)) {
        NodeKind::Generic
    } else {
        kind
    }
}

pub(super) fn resolve_candidate_kind(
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

pub(super) fn opens_hosted_wml_story(
    elem: &OoxmlElement,
    parent_ns: &XmlNamespace,
    parent_local: &str,
) -> bool {
    elem.namespace == XmlNamespace::Wml
        && elem.local_name.as_ref() == "txbxContent"
        && *parent_ns == XmlNamespace::Wps
        && parent_local == "txbx"
}

pub(super) fn demote_drawing_kinds_in_subtree(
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

pub(super) fn preserve_all_text_children(kind: NodeKind) -> bool {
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

pub(super) fn retained_raw_children(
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

pub(super) fn resolve_raw_attributes(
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

/// Removes prefixes that are not declared in scope from `mc:Ignorable`.
///
/// An undeclared prefix cannot qualify any element or attribute, so listing it as ignorable has
/// no effect. Some third-party generators emit such lists (for example `mc:Ignorable="w14"`
/// without `xmlns:w14`) and Word and LibreOffice open them; the dead tokens are dropped with a
/// repair warning, and the attribute is removed when no token remains. Malformed tokens are
/// kept so [`validate_qname_attribute_values`] still rejects them.
pub(super) fn without_undeclared_ignorable_prefixes(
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
pub(super) fn push_undeclared_ignorable_warning(ctx: &mut BuildCtx<'_>, original: &str) {
    ctx.warnings.push(ImportWarning {
        kind: ImportWarningKind::Repair,
        part: Some(ctx.part_id.as_str().to_owned()),
        message: format!("dropped undeclared prefixes from mc:Ignorable `{original}`"),
    });
}

pub(super) fn convert_raw_element(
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
pub(super) fn normalize_text_xml_space(elem: &mut OoxmlElement) {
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

pub(super) fn assign_node_ids_elem(elem: &mut Arc<OoxmlElement>, alloc: &mut NodeIdAllocator) {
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
