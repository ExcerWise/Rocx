use super::{
    Arc, ContentControlKind, ElementMeta, EngineError, FormValidationRule, MAX_INLINE_DEPTH,
    MAX_LIST_ITEMS, NamespaceBinding, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement,
    OoxmlNode, OoxmlPart, OoxmlSignatureProvider, PrefixTag, ROCX_EXT_NS, SdtPrBuildArgs,
    StoreRejection, WmlBuilder, XmlNamespace, allocate_unique_sdt_id, check_sdt_non_overlapping,
    find_sdt_pr, sdt_content_index, unprefixed_attr, validate_inline_plain_text,
    validate_non_empty_xml,
};

pub(super) fn is_signature_control_kind_str(raw_kind: &str) -> bool {
    let norm = raw_kind.trim().to_ascii_lowercase();
    matches!(
        norm.as_str(),
        "signature"
            | "signatureline"
            | "signature_line"
            | "digitalsignature"
            | "digital_signature"
            | "sig"
    )
}

/// Checks whether Signature Line SDT authoring/modification is authorized by `signature_provider`.
///
/// Fails closed with `"digital signature content controls are not supported"` when
/// `signature_provider` is `None` or returns [`EngineError::DigitalSignatureUnsupported`].
pub fn authorize_signature_sdt_provider(
    signature_provider: Option<&dyn OoxmlSignatureProvider>,
) -> Result<(), StoreRejection> {
    let Some(provider) = signature_provider else {
        return Err(StoreRejection::InvalidOperation(
            "digital signature content controls are not supported".to_owned(),
        ));
    };
    match provider.authorize_signature_line_sdt() {
        Ok(()) => Ok(()),
        Err(EngineError::DigitalSignatureUnsupported) => Err(StoreRejection::InvalidOperation(
            "digital signature content controls are not supported".to_owned(),
        )),
        Err(err) => Err(StoreRejection::InvalidOperation(err.to_string())),
    }
}

/// Authorizes an explicit SDT control kind string against an optional [`OoxmlSignatureProvider`].
///
/// Non-signature kinds always succeed; signature kinds fail closed unless authorized.
pub fn authorize_signature_control_kind(
    raw_kind: &str,
    signature_provider: Option<&dyn OoxmlSignatureProvider>,
) -> Result<(), StoreRejection> {
    if is_signature_control_kind_str(raw_kind) {
        return authorize_signature_sdt_provider(signature_provider);
    }
    Ok(())
}

/// Rejects explicit requests to create or treat an SDT as a digital signature field.
pub fn reject_if_signature_control_kind(raw_kind: &str) -> Result<(), StoreRejection> {
    authorize_signature_control_kind(raw_kind, None)
}

pub(super) fn elem_is_signature_marker(elem: &OoxmlElement) -> bool {
    let local = elem.local_name.as_ref();
    if local.eq_ignore_ascii_case("signatureline")
        || local.eq_ignore_ascii_case("signature")
        || local.eq_ignore_ascii_case("signaturesetup")
    {
        return true;
    }
    if elem.is_wml("docPartObj") {
        return elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|g| {
                g.is_wml("docPartGallery")
                    && g.wml_attr("val").is_some_and(|v| {
                        v.eq_ignore_ascii_case("Signature Line")
                            || v.eq_ignore_ascii_case("Signatures")
                    })
            });
    }
    false
}

/// Returns `true` when `sdt` represents a digital signature line or signature SDT.
#[must_use]
pub fn is_signature_sdt(sdt: &OoxmlElement) -> bool {
    fn walk(elem: &OoxmlElement, depth: usize) -> bool {
        if depth > 24 {
            return false;
        }
        if elem_is_signature_marker(elem) {
            return true;
        }
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|ce| walk(ce, depth + 1))
    }
    if let Some((_, pr)) = find_sdt_pr(sdt)
        && walk(pr, 0)
    {
        return true;
    }
    sdt_content_index(sdt)
        .and_then(|idx| sdt.children[idx].as_element())
        .is_some_and(|c| walk(c, 0))
}

pub(super) fn w14_elem(
    alloc: &mut NodeIdAllocator,
    kind: NodeKind,
    local_name: &str,
    attributes: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind,
        prefix_tag: PrefixTag::W14,
        namespace: XmlNamespace::W14,
        local_name: Arc::from(local_name),
        meta: None,
        attributes: attributes.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(super) fn w14_attr(local_name: &str, value: impl Into<Box<str>>) -> OoxmlAttribute {
    OoxmlAttribute::new(XmlNamespace::W14, local_name, Some(Arc::from("w14")), value)
}

pub(super) fn w15_elem(
    alloc: &mut NodeIdAllocator,
    local_name: &str,
    attributes: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W15,
        namespace: XmlNamespace::W15,
        local_name: Arc::from(local_name),
        meta: None,
        attributes: attributes.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(super) fn w15_attr(local_name: &str, value: impl Into<Box<str>>) -> OoxmlAttribute {
    OoxmlAttribute::new(XmlNamespace::W15, local_name, Some(Arc::from("w15")), value)
}

pub(super) fn validate_doc_part_fields(
    gallery: Option<&str>,
    category: Option<&str>,
) -> Result<(), StoreRejection> {
    if let Some(g) = gallery {
        validate_non_empty_xml("docPartGallery", g)?;
        validate_inline_plain_text("docPartGallery", g)?;
    }
    if let Some(c) = category {
        validate_non_empty_xml("docPartCategory", c)?;
        validate_inline_plain_text("docPartCategory", c)?;
    }
    Ok(())
}

pub(super) fn validate_sdt_kind_inputs(kind: &ContentControlKind) -> Result<(), StoreRejection> {
    match kind {
        ContentControlKind::PlainText
        | ContentControlKind::RichText
        | ContentControlKind::Checkbox { .. }
        | ContentControlKind::Picture
        | ContentControlKind::SignatureLine
        | ContentControlKind::Group
        | ContentControlKind::Equation
        | ContentControlKind::Citation
        | ContentControlKind::Bibliography
        | ContentControlKind::RepeatingSectionItem => Ok(()),
        ContentControlKind::DocPartObj {
            gallery, category, ..
        }
        | ContentControlKind::DocPartList {
            gallery, category, ..
        } => validate_doc_part_fields(gallery.as_deref(), category.as_deref()),
        ContentControlKind::RepeatingSection { section_title, .. } => {
            if let Some(t) = section_title {
                validate_non_empty_xml("repeatingSection title", t)?;
                validate_inline_plain_text("repeatingSection title", t)?;
            }
            Ok(())
        }
        ContentControlKind::Dropdown { items, .. } => {
            if items.len() > MAX_LIST_ITEMS {
                return Err(StoreRejection::InvalidArgs(format!(
                    "dropdown list item count exceeds {MAX_LIST_ITEMS}"
                )));
            }
            for item in items {
                validate_non_empty_xml("list item display_text", &item.display_text)?;
                validate_inline_plain_text("list item display_text", &item.display_text)?;
                validate_inline_plain_text("list item value", &item.value)?;
            }
            Ok(())
        }
        ContentControlKind::Date { format, locale } => {
            if let Some(f) = format {
                validate_non_empty_xml("date format", f)?;
                validate_inline_plain_text("date format", f)?;
            }
            if let Some(l) = locale {
                validate_non_empty_xml("date locale", l)?;
                validate_inline_plain_text("date locale", l)?;
            }
            Ok(())
        }
    }
}

pub(super) fn build_doc_part_elem(
    local_name: &str,
    gallery: Option<&str>,
    category: Option<&str>,
    unique: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut ch = Vec::new();
    if let Some(g) = gallery {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "docPartGallery",
            vec![builder.attr("val", g)],
            Vec::new(),
        )));
    }
    if let Some(c) = category {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "docPartCategory",
            vec![builder.attr("val", c)],
            Vec::new(),
        )));
    }
    if unique {
        ch.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "docPartUnique",
            Vec::new(),
            Vec::new(),
        )));
    }
    builder.generic_wml(alloc.alloc(), local_name, Vec::new(), ch)
}

pub(super) fn build_kind_pr_elem(
    kind: &ContentControlKind,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    match kind {
        ContentControlKind::PlainText => builder.elem(
            alloc.alloc(),
            NodeKind::ContentControlText,
            "text",
            Vec::new(),
            Vec::new(),
        ),
        ContentControlKind::RichText => {
            builder.generic_wml(alloc.alloc(), "richText", Vec::new(), Vec::new())
        }
        ContentControlKind::Checkbox { checked } => {
            let chk = w14_elem(
                alloc,
                NodeKind::ContentControlChecked,
                "checked",
                vec![w14_attr("val", if *checked { "1" } else { "0" })],
                Vec::new(),
            );
            let checked_state = w14_elem(
                alloc,
                NodeKind::ContentControlCheckedState,
                "checkedState",
                vec![w14_attr("val", "2612"), w14_attr("font", "MS Gothic")],
                Vec::new(),
            );
            let unchecked_state = w14_elem(
                alloc,
                NodeKind::ContentControlUncheckedState,
                "uncheckedState",
                vec![w14_attr("val", "2610"), w14_attr("font", "MS Gothic")],
                Vec::new(),
            );
            w14_elem(
                alloc,
                NodeKind::ContentControlCheckbox,
                "checkbox",
                Vec::new(),
                vec![
                    OoxmlNode::Element(chk),
                    OoxmlNode::Element(checked_state),
                    OoxmlNode::Element(unchecked_state),
                ],
            )
        }
        ContentControlKind::Dropdown { items, combo_box } => {
            let list_nodes: Vec<OoxmlNode> = items
                .iter()
                .map(|item| {
                    OoxmlNode::Element(builder.elem(
                        alloc.alloc(),
                        NodeKind::ContentControlListItem,
                        "listItem",
                        vec![
                            builder.attr("displayText", item.display_text.as_str()),
                            builder.attr("value", item.value.as_str()),
                        ],
                        Vec::new(),
                    ))
                })
                .collect();
            let (nk, local) = if *combo_box {
                (NodeKind::ContentControlComboBox, "comboBox")
            } else {
                (NodeKind::ContentControlDropDownList, "dropDownList")
            };
            builder.elem(alloc.alloc(), nk, local, Vec::new(), list_nodes)
        }
        ContentControlKind::Date { format, locale } => {
            let mut ch = Vec::new();
            if let Some(fmt) = format {
                ch.push(OoxmlNode::Element(builder.elem(
                    alloc.alloc(),
                    NodeKind::ContentControlDateFormat,
                    "dateFormat",
                    vec![builder.attr("val", fmt.as_str())],
                    Vec::new(),
                )));
            }
            if let Some(lid) = locale {
                ch.push(OoxmlNode::Element(builder.elem(
                    alloc.alloc(),
                    NodeKind::ContentControlLid,
                    "lid",
                    vec![builder.attr("val", lid.as_str())],
                    Vec::new(),
                )));
            }
            builder.elem(
                alloc.alloc(),
                NodeKind::ContentControlDate,
                "date",
                Vec::new(),
                ch,
            )
        }
        ContentControlKind::Picture => builder.elem(
            alloc.alloc(),
            NodeKind::ContentControlPicture,
            "picture",
            Vec::new(),
            Vec::new(),
        ),
        ContentControlKind::SignatureLine => {
            let gallery = builder.generic_wml(
                alloc.alloc(),
                "docPartGallery",
                vec![builder.attr("val", "Signature Line")],
                Vec::new(),
            );
            builder.generic_wml(
                alloc.alloc(),
                "docPartObj",
                Vec::new(),
                vec![OoxmlNode::Element(gallery)],
            )
        }
        ContentControlKind::Group => {
            builder.generic_wml(alloc.alloc(), "group", Vec::new(), Vec::new())
        }
        ContentControlKind::Equation => {
            builder.generic_wml(alloc.alloc(), "equation", Vec::new(), Vec::new())
        }
        ContentControlKind::Citation => {
            builder.generic_wml(alloc.alloc(), "citation", Vec::new(), Vec::new())
        }
        ContentControlKind::Bibliography => {
            builder.generic_wml(alloc.alloc(), "bibliography", Vec::new(), Vec::new())
        }
        ContentControlKind::DocPartObj {
            gallery,
            category,
            unique,
        } => build_doc_part_elem(
            "docPartObj",
            gallery.as_deref(),
            category.as_deref(),
            *unique,
            builder,
            alloc,
        ),
        ContentControlKind::DocPartList {
            gallery,
            category,
            unique,
        } => build_doc_part_elem(
            "docPartList",
            gallery.as_deref(),
            category.as_deref(),
            *unique,
            builder,
            alloc,
        ),
        ContentControlKind::RepeatingSection {
            section_title,
            allow_insert_delete,
        } => {
            let mut ch = Vec::new();
            if let Some(title) = section_title {
                ch.push(OoxmlNode::Element(w15_elem(
                    alloc,
                    "sectionTitle",
                    vec![w15_attr("val", title.as_str())],
                    Vec::new(),
                )));
            }
            if !allow_insert_delete {
                ch.push(OoxmlNode::Element(w15_elem(
                    alloc,
                    "doNotAllowInsertDeleteSection",
                    Vec::new(),
                    Vec::new(),
                )));
            }
            w15_elem(alloc, "repeatingSection", Vec::new(), ch)
        }
        ContentControlKind::RepeatingSectionItem => {
            w15_elem(alloc, "repeatingSectionItem", Vec::new(), Vec::new())
        }
    }
}

pub(super) fn build_placeholder_elem(
    text: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let doc_part = builder.generic_wml(
        alloc.alloc(),
        "docPart",
        vec![builder.attr("val", text)],
        Vec::new(),
    );
    builder.generic_wml(
        alloc.alloc(),
        "placeholder",
        Vec::new(),
        vec![OoxmlNode::Element(doc_part)],
    )
}

pub(super) fn build_form_validation_elem(
    required: bool,
    validation: Option<&FormValidationRule>,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let rule = validation.unwrap_or(&FormValidationRule::None);
    if !required && matches!(rule, FormValidationRule::None) {
        return None;
    }
    let mut attrs = Vec::new();
    if required {
        attrs.push(unprefixed_attr("required", "1"));
    }
    match rule {
        FormValidationRule::None => attrs.push(unprefixed_attr("rule", "none")),
        FormValidationRule::Email => attrs.push(unprefixed_attr("rule", "email")),
        FormValidationRule::Phone => attrs.push(unprefixed_attr("rule", "phone")),
        FormValidationRule::PostalCode(c) => {
            attrs.push(unprefixed_attr("rule", "zipCode"));
            attrs.push(unprefixed_attr("country", c.details().0));
        }
        FormValidationRule::ZipCode => attrs.push(unprefixed_attr("rule", "zipCode")),
        FormValidationRule::NumberRange { min, max } => {
            attrs.push(unprefixed_attr("rule", "numberRange"));
            if let Some(lo) = min {
                attrs.push(unprefixed_attr("min", lo.to_string()));
            }
            if let Some(hi) = max {
                attrs.push(unprefixed_attr("max", hi.to_string()));
            }
        }
        FormValidationRule::Regex { pattern, message } => {
            attrs.push(unprefixed_attr("rule", "regex"));
            attrs.push(unprefixed_attr("pattern", pattern.as_str()));
            if let Some(msg) = message {
                attrs.push(unprefixed_attr("message", msg.as_str()));
            }
        }
    }
    Some(Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::Custom,
        namespace: XmlNamespace::from_uri(ROCX_EXT_NS),
        local_name: Arc::from("formValidation"),
        meta: ElementMeta::from_parts(
            Some(Arc::from("rocx")),
            Arc::from([NamespaceBinding {
                prefix: "rocx".to_owned(),
                namespace: XmlNamespace::from_uri(ROCX_EXT_NS),
            }]),
        ),
        attributes: attrs.into_boxed_slice(),
        children: Box::new([]),
    }))
}

pub(super) fn build_sdt_pr(
    part: &OoxmlPart,
    args: &SdtPrBuildArgs<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut children = Vec::new();
    if let Some(a) = args.alias {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "alias",
            vec![builder.attr("val", a)],
            Vec::new(),
        )));
    }
    if let Some(t) = args.tag {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "tag",
            vec![builder.attr("val", t)],
            Vec::new(),
        )));
    }
    let sdt_num_id = allocate_unique_sdt_id(part);
    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "id",
        vec![builder.attr("val", sdt_num_id.to_string())],
        Vec::new(),
    )));
    if let Some(l) = args.lock
        && let Some(val) = l.as_wml_str()
    {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "lock",
            vec![builder.attr("val", val)],
            Vec::new(),
        )));
    }
    if let Some(ph) = args.placeholder {
        children.push(OoxmlNode::Element(build_placeholder_elem(
            ph, builder, alloc,
        )));
    }
    if args.showing_placeholder {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "showingPlcHdr",
            Vec::new(),
            Vec::new(),
        )));
    }
    if let Some(tab) = args.tab_index {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "tabIndex",
            vec![builder.attr("val", tab.to_string())],
            Vec::new(),
        )));
    }
    children.push(OoxmlNode::Element(build_kind_pr_elem(
        args.kind, builder, alloc,
    )));
    if let Some(val_elem) = build_form_validation_elem(args.required, args.validation, alloc) {
        children.push(OoxmlNode::Element(val_elem));
    }
    builder.elem(
        alloc.alloc(),
        NodeKind::ContentControlProperties,
        "sdtPr",
        Vec::new(),
        children,
    )
}

pub(super) fn kind_accepts_initial_placeholder(kind: &ContentControlKind) -> bool {
    match kind {
        ContentControlKind::PlainText
        | ContentControlKind::RichText
        | ContentControlKind::Date { .. }
        | ContentControlKind::Picture
        | ContentControlKind::SignatureLine
        | ContentControlKind::Citation
        | ContentControlKind::Bibliography
        | ContentControlKind::DocPartObj { .. }
        | ContentControlKind::DocPartList { .. } => true,
        ContentControlKind::Dropdown { items, .. } => items.is_empty(),
        ContentControlKind::Checkbox { .. }
        | ContentControlKind::Group
        | ContentControlKind::Equation
        | ContentControlKind::RepeatingSection { .. }
        | ContentControlKind::RepeatingSectionItem => false,
    }
}

pub(super) fn default_inline_nodes_for_kind(
    kind: &ContentControlKind,
    placeholder: Option<&str>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let text = match kind {
        ContentControlKind::Checkbox { checked } => {
            if *checked {
                "\u{2612}"
            } else {
                "\u{2610}"
            }
        }
        ContentControlKind::Dropdown { items, .. } => items
            .first()
            .map(|i| i.display_text.as_str())
            .or(placeholder)
            .unwrap_or(""),
        _ => placeholder.unwrap_or(""),
    };
    let run_children = if text.is_empty() {
        vec![OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Text,
            "t",
            Vec::new(),
            Vec::new(),
        ))]
    } else {
        vec![OoxmlNode::Element(builder.text_elem(alloc, text))]
    };
    vec![OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        run_children,
    ))]
}

pub(super) fn subtree_has_hyperlink(elem: &OoxmlElement) -> bool {
    fn walk(elem: &OoxmlElement, depth: usize) -> bool {
        if depth > MAX_INLINE_DEPTH {
            return false;
        }
        if elem.kind == NodeKind::Hyperlink || elem.is_wml("hyperlink") {
            return true;
        }
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|ce| walk(ce, depth + 1))
    }
    walk(elem, 0)
}

pub(super) fn check_nested_sdt_elem(
    ce: &OoxmlElement,
    q_start: usize,
    q_end: usize,
    c_start: usize,
    c_end: usize,
    depth: usize,
) -> Result<(), StoreRejection> {
    if q_start < c_end && q_end > c_start && !(q_start >= c_start && q_end <= c_end) {
        return Err(StoreRejection::InvalidOperation(
            "cannot partially overlap an existing content control".to_owned(),
        ));
    }
    let len = c_end - c_start;
    if len > 0
        && q_start >= c_start
        && q_end <= c_end
        && !(q_start == c_start && q_end == c_end)
        && let Some(idx) = sdt_content_index(ce)
        && let Some(content) = ce.children[idx].as_element()
    {
        let mut inner_cursor = 0usize;
        check_sdt_non_overlapping(
            &content.children,
            q_start - c_start,
            q_end - c_start,
            &mut inner_cursor,
            depth + 1,
        )?;
    }
    Ok(())
}

pub(super) fn check_transparent_wrapper_elem(
    ce: &OoxmlElement,
    q_start: usize,
    q_end: usize,
    c_start: usize,
    c_end: usize,
    depth: usize,
) -> Result<(), StoreRejection> {
    let partially_crossed = q_start < c_end
        && q_end > c_start
        && !((q_start >= c_start && q_end <= c_end) || (q_start <= c_start && q_end >= c_end));
    if partially_crossed {
        return Err(StoreRejection::InvalidOperation(
            "cannot partially overlap an existing inline wrapper".to_owned(),
        ));
    }
    let len = c_end - c_start;
    if len > 0 && q_start >= c_start && q_end <= c_end && !(q_start == c_start && q_end == c_end) {
        let mut inner_cursor = 0usize;
        check_sdt_non_overlapping(
            &ce.children,
            q_start - c_start,
            q_end - c_start,
            &mut inner_cursor,
            depth + 1,
        )?;
    } else if q_start < c_end && q_end > c_start && subtree_has_hyperlink(ce) {
        return Err(StoreRejection::InvalidOperation(
            "cannot wrap a range inside or crossing a hyperlink in an inline SDT".to_owned(),
        ));
    }
    Ok(())
}
