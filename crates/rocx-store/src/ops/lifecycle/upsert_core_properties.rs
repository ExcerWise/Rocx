use super::{
    APP_PROPS_NS, AppPropertiesSummary, Arc, CONTENT_TYPE_CORE_PROPERTIES,
    CONTENT_TYPE_CUSTOM_PROPERTIES, CORE_PROP_SPECS, CP_NS, CUSTOM_PROP_FMTID, CUSTOM_PROPS_NS,
    CustomPropertyType, DC_NS, DCMITYPE_NS, DCTERMS_NS, DocumentCoreProperties,
    DocumentCustomProperty, ElementMeta, LifecycleSummary, MAX_TWIPS_SIGNED, NamespaceBinding,
    NodeId, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage,
    OoxmlPart, OoxmlText, ParagraphComposerMode, PartId, PrefixTag, REL_TYPE_CORE_PROPERTIES,
    REL_TYPE_CUSTOM_PROPERTIES, REL_TYPE_EXTENDED_PROPERTIES, ROCX_EXT_NS,
    ROCX_PARAGRAPH_COMPOSER_NAME, StoreRejection, StoryScope, TargetMode, VT_NS, XSI_NS,
    XmlNamespace, add_relationship, collect_elem_text, core_prop_field_index, core_prop_values,
    ensure_part, map_store_err, push_settings_outcome_parts, push_unique_part, rels_part_for,
    resolve_root_metadata_part, update_settings_element_with, upsert_settings_element,
    validate_custom_properties_list,
};

/// Reads Dublin Core & package core properties from `docProps/core.xml` if present.
#[must_use]
pub fn read_core_properties(pkg: &OoxmlPackage) -> DocumentCoreProperties {
    let Some((part_id, _)) =
        resolve_root_metadata_part(pkg, REL_TYPE_CORE_PROPERTIES, "docProps/core.xml")
    else {
        return DocumentCoreProperties::default();
    };
    let Some(part) = pkg.part(&part_id) else {
        return DocumentCoreProperties::default();
    };
    let mut out = DocumentCoreProperties::default();
    for child in &part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        let Some(idx) = core_prop_field_index(elem) else {
            continue;
        };
        let text = collect_elem_text(elem);
        match idx {
            0 => out.title = text,
            1 => out.subject = text,
            2 => out.creator = text,
            3 => out.keywords = text,
            4 => out.description = text,
            5 => out.category = text,
            6 => out.last_modified_by = text,
            7 => out.created = text,
            8 => out.modified = text,
            _ => {}
        }
    }
    out
}

/// Reads Dublin Core `dc:language` from `docProps/core.xml` if present and non-empty.
#[must_use]
pub fn read_core_language(pkg: &OoxmlPackage) -> Option<String> {
    let (part_id, _) =
        resolve_root_metadata_part(pkg, REL_TYPE_CORE_PROPERTIES, "docProps/core.xml")?;
    let part = pkg.part(&part_id)?;
    for child in &part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        if elem.namespace.as_str() == DC_NS && elem.local_name.as_ref() == "language" {
            return collect_elem_text(elem)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
        }
    }
    None
}

/// Reads read-only extended application properties summary from `docProps/app.xml` if present.
#[must_use]
pub fn read_app_properties_summary(pkg: &OoxmlPackage) -> AppPropertiesSummary {
    let Some((part_id, _)) =
        resolve_root_metadata_part(pkg, REL_TYPE_EXTENDED_PROPERTIES, "docProps/app.xml")
    else {
        return AppPropertiesSummary::default();
    };
    let Some(part) = pkg.part(&part_id) else {
        return AppPropertiesSummary::default();
    };
    let mut out = AppPropertiesSummary::default();
    for child in &part.root.children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        let ns = elem.namespace.as_str();
        if ns != APP_PROPS_NS && elem.namespace != XmlNamespace::None {
            continue;
        }
        let Some(text) = collect_elem_text(elem) else {
            continue;
        };
        match elem.local_name.as_ref() {
            "Application" => out.application = Some(text),
            "AppVersion" => out.app_version = Some(text),
            "Template" => out.template = Some(text),
            "Company" => out.company = Some(text),
            "Pages" => out.pages = text.trim().parse::<u32>().ok(),
            "Words" => out.words = text.trim().parse::<u32>().ok(),
            "Characters" => out.characters = text.trim().parse::<u32>().ok(),
            "CharactersWithSpaces" => out.characters_with_spaces = text.trim().parse::<u32>().ok(),
            "Paragraphs" => out.paragraphs = text.trim().parse::<u32>().ok(),
            "Lines" => out.lines = text.trim().parse::<u32>().ok(),
            _ => {}
        }
    }
    out
}

pub(super) fn ensure_core_ns_bindings(existing: &[NamespaceBinding]) -> Vec<NamespaceBinding> {
    let mut bindings = existing.to_vec();
    for (prefix, uri) in [
        ("cp", CP_NS),
        ("dc", DC_NS),
        ("dcterms", DCTERMS_NS),
        ("dcmitype", DCMITYPE_NS),
        ("xsi", XSI_NS),
    ] {
        if !bindings.iter().any(|b| b.prefix == prefix) {
            bindings.push(NamespaceBinding {
                prefix: prefix.to_owned(),
                namespace: XmlNamespace::from_uri(uri),
            });
        }
    }
    bindings
}

pub(super) fn build_core_prop_element(
    alloc: &mut NodeIdAllocator,
    spec_idx: usize,
    value: &str,
) -> Arc<OoxmlElement> {
    let (ns_uri, prefix, local, needs_w3cdtf) = CORE_PROP_SPECS[spec_idx];
    let attributes = if needs_w3cdtf {
        Box::from([OoxmlAttribute::new(
            XmlNamespace::Xsi,
            "type",
            Some(Arc::from("xsi")),
            "dcterms:W3CDTF".to_owned(),
        )])
    } else {
        Box::from([])
    };
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::Custom,
        namespace: XmlNamespace::from_uri(ns_uri),
        local_name: Arc::from(local),
        meta: ElementMeta::from_parts(Some(Arc::from(prefix)), Arc::from([])),
        attributes,
        children: Box::from([OoxmlNode::Text(Arc::new(OoxmlText {
            id: alloc.alloc(),
            value: Box::from(value),
        }))]),
    })
}

pub(super) fn upsert_core_properties_part(
    existing: Option<&OoxmlPart>,
    part_id: PartId,
    props: &DocumentCoreProperties,
) -> OoxmlPart {
    let values = core_prop_values(props);
    let mut written = [false; 9];
    let mut alloc = existing.map_or_else(NodeIdAllocator::new, NodeIdAllocator::from_part);

    let (root_base, existing_children) = if let Some(part) = existing {
        (Arc::clone(&part.root), part.root.children.to_vec())
    } else {
        let root = Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::Custom,
            namespace: XmlNamespace::from_uri(CP_NS),
            local_name: Arc::from("coreProperties"),
            meta: ElementMeta::from_parts(
                Some(Arc::from("cp")),
                Arc::from(ensure_core_ns_bindings(&[])),
            ),
            attributes: Box::new([]),
            children: Box::new([]),
        });
        (root, Vec::new())
    };

    let mut next_children = Vec::with_capacity(existing_children.len() + 9);
    for node in existing_children {
        let Some(elem) = node.as_element() else {
            next_children.push(node);
            continue;
        };
        let Some(idx) = core_prop_field_index(elem) else {
            next_children.push(node);
            continue;
        };
        if written[idx] {
            continue;
        }
        written[idx] = true;
        if let Some(val) = values[idx].filter(|v| !v.is_empty()) {
            next_children.push(OoxmlNode::Element(build_core_prop_element(
                &mut alloc, idx, val,
            )));
        }
    }
    for (idx, val_opt) in values.iter().enumerate() {
        if !written[idx]
            && let Some(val) = val_opt.filter(|v| !v.is_empty())
        {
            next_children.push(OoxmlNode::Element(build_core_prop_element(
                &mut alloc, idx, val,
            )));
        }
    }

    let bindings = ensure_core_ns_bindings(root_base.namespace_bindings());
    let custom_prefix = root_base
        .meta
        .as_ref()
        .and_then(|m| m.custom_prefix.clone());
    let next_root = Arc::new(OoxmlElement {
        id: root_base.id,
        kind: root_base.kind,
        prefix_tag: root_base.prefix_tag,
        namespace: root_base.namespace.clone(),
        local_name: Arc::clone(&root_base.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: root_base.attributes.clone(),
        children: next_children.into_boxed_slice(),
    });
    OoxmlPart {
        part_id,
        content_type: CONTENT_TYPE_CORE_PROPERTIES.to_owned(),
        root: next_root,
    }
}

pub(super) fn custom_prop_type_from_vt(local_name: &str) -> CustomPropertyType {
    match local_name {
        "i1" | "i2" | "i4" | "i8" | "ui1" | "ui2" | "ui4" | "ui8" | "r4" | "r8" | "decimal"
        | "int" | "uint" => CustomPropertyType::Number,
        "filetime" | "date" => CustomPropertyType::Date,
        "bool" => CustomPropertyType::Boolean,
        _ => CustomPropertyType::Text,
    }
}

pub(super) fn custom_prop_vt_elem_name(prop: &DocumentCustomProperty) -> &'static str {
    match prop.prop_type {
        CustomPropertyType::Text => "lpwstr",
        CustomPropertyType::Number => {
            if prop.value.trim().parse::<i32>().is_ok() {
                "i4"
            } else {
                "r8"
            }
        }
        CustomPropertyType::Date => "filetime",
        CustomPropertyType::Boolean => "bool",
    }
}

pub(super) fn normalize_custom_prop_text(prop: &DocumentCustomProperty) -> String {
    match prop.prop_type {
        CustomPropertyType::Boolean => match prop.value.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => "true".to_owned(),
            _ => "false".to_owned(),
        },
        _ => prop.value.clone(),
    }
}

/// Reads typed custom properties from `docProps/custom.xml` if present.
#[must_use]
pub fn read_custom_properties(pkg: &OoxmlPackage) -> Vec<DocumentCustomProperty> {
    let Some((part_id, _)) =
        resolve_root_metadata_part(pkg, REL_TYPE_CUSTOM_PROPERTIES, "docProps/custom.xml")
    else {
        return Vec::new();
    };
    let Some(part) = pkg.part(&part_id) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for child in &part.root.children {
        let Some(prop_el) = child.as_element() else {
            continue;
        };
        if prop_el.local_name.as_ref() != "property" {
            continue;
        }
        let Some(name) = prop_el
            .attributes
            .iter()
            .find(|a| a.local_name.as_ref() == "name" && a.namespace == XmlNamespace::None)
            .map(|a| a.value.trim().to_owned())
            .filter(|n| !n.is_empty())
        else {
            continue;
        };
        let vt_el = prop_el.children.iter().find_map(OoxmlNode::as_element);
        let prop_type = vt_el.map_or(CustomPropertyType::Text, |e| {
            custom_prop_type_from_vt(&e.local_name)
        });
        let value = vt_el.and_then(|e| collect_elem_text(e)).unwrap_or_default();
        out.push(DocumentCustomProperty {
            name,
            prop_type,
            value,
        });
    }
    out
}

pub(super) fn ensure_custom_ns_bindings(existing: &[NamespaceBinding]) -> Vec<NamespaceBinding> {
    let mut bindings = existing.to_vec();
    if !bindings.iter().any(|b| b.prefix.is_empty()) {
        bindings.push(NamespaceBinding {
            prefix: String::new(),
            namespace: XmlNamespace::from_uri(CUSTOM_PROPS_NS),
        });
    }
    if !bindings.iter().any(|b| b.prefix == "vt") {
        bindings.push(NamespaceBinding {
            prefix: "vt".to_owned(),
            namespace: XmlNamespace::from_uri(VT_NS),
        });
    }
    bindings
}

pub(super) fn build_custom_prop_element(
    alloc: &mut NodeIdAllocator,
    pid: usize,
    prop: &DocumentCustomProperty,
) -> Arc<OoxmlElement> {
    let vt_local = custom_prop_vt_elem_name(prop);
    let normalized = normalize_custom_prop_text(prop);
    let vt_elem = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::Custom,
        namespace: XmlNamespace::from_uri(VT_NS),
        local_name: Arc::from(vt_local),
        meta: ElementMeta::from_parts(Some(Arc::from("vt")), Arc::from([])),
        attributes: Box::from([]),
        children: Box::from([OoxmlNode::Text(Arc::new(OoxmlText {
            id: alloc.alloc(),
            value: Box::from(normalized),
        }))]),
    });
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::None,
        namespace: XmlNamespace::from_uri(CUSTOM_PROPS_NS),
        local_name: Arc::from("property"),
        meta: None,
        attributes: Box::from([
            OoxmlAttribute::new(
                XmlNamespace::None,
                "fmtid",
                None,
                CUSTOM_PROP_FMTID.to_owned(),
            ),
            OoxmlAttribute::new(XmlNamespace::None, "pid", None, pid.to_string()),
            OoxmlAttribute::new(
                XmlNamespace::None,
                "name",
                None,
                prop.name.trim().to_owned(),
            ),
        ]),
        children: Box::from([OoxmlNode::Element(vt_elem)]),
    })
}

pub(super) fn upsert_custom_properties_part(
    existing: Option<&OoxmlPart>,
    part_id: PartId,
    props: &[DocumentCustomProperty],
) -> OoxmlPart {
    let mut alloc = existing.map_or_else(NodeIdAllocator::new, NodeIdAllocator::from_part);
    let root_base = if let Some(part) = existing {
        Arc::clone(&part.root)
    } else {
        Arc::new(OoxmlElement {
            id: alloc.alloc(),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::None,
            namespace: XmlNamespace::from_uri(CUSTOM_PROPS_NS),
            local_name: Arc::from("Properties"),
            meta: ElementMeta::from_parts(None, Arc::from(ensure_custom_ns_bindings(&[]))),
            attributes: Box::new([]),
            children: Box::new([]),
        })
    };
    let children: Vec<OoxmlNode> = props
        .iter()
        .enumerate()
        .map(|(idx, prop)| OoxmlNode::Element(build_custom_prop_element(&mut alloc, idx + 2, prop)))
        .collect();
    let bindings = ensure_custom_ns_bindings(root_base.namespace_bindings());
    let custom_prefix = root_base
        .meta
        .as_ref()
        .and_then(|m| m.custom_prefix.clone());
    let next_root = Arc::new(OoxmlElement {
        id: root_base.id,
        kind: root_base.kind,
        prefix_tag: root_base.prefix_tag,
        namespace: root_base.namespace.clone(),
        local_name: Arc::clone(&root_base.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: root_base.attributes.clone(),
        children: children.into_boxed_slice(),
    });
    OoxmlPart {
        part_id,
        content_type: CONTENT_TYPE_CUSTOM_PROPERTIES.to_owned(),
        root: next_root,
    }
}

pub(super) fn apply_set_custom_properties(
    pkg: &mut OoxmlPackage,
    props: &[DocumentCustomProperty],
) -> Result<LifecycleSummary, StoreRejection> {
    validate_custom_properties_list(props)
        .map_err(|err| StoreRejection::InvalidArgs(err.to_string()))?;

    let (custom_part_id, has_rel) =
        resolve_root_metadata_part(pkg, REL_TYPE_CUSTOM_PROPERTIES, "docProps/custom.xml")
            .ok_or_else(|| {
                StoreRejection::InvalidArgs("invalid custom properties part path".to_owned())
            })?;
    let existing = pkg.part(&custom_part_id).cloned();
    let updated = upsert_custom_properties_part(existing.as_ref(), custom_part_id.clone(), props);
    ensure_part(pkg, updated).map_err(map_store_err)?;

    let mut touched = vec![custom_part_id.clone()];
    if !has_rel {
        add_relationship(
            pkg,
            None,
            REL_TYPE_CUSTOM_PROPERTIES,
            custom_part_id.as_str(),
            TargetMode::Internal,
        )
        .map_err(map_store_err)?;
        if let Ok(root_rels) = rels_part_for(None) {
            push_unique_part(&mut touched, root_rels);
        }
    }

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

pub(super) fn apply_set_core_properties(
    pkg: &mut OoxmlPackage,
    props: &DocumentCoreProperties,
) -> Result<LifecycleSummary, StoreRejection> {
    props
        .validate()
        .map_err(|err| StoreRejection::InvalidArgs(err.to_string()))?;

    let (core_part_id, has_rel) =
        resolve_root_metadata_part(pkg, REL_TYPE_CORE_PROPERTIES, "docProps/core.xml").ok_or_else(
            || StoreRejection::InvalidArgs("invalid core properties part path".to_owned()),
        )?;
    let existing = pkg.part(&core_part_id).cloned();
    let updated = upsert_core_properties_part(existing.as_ref(), core_part_id.clone(), props);
    ensure_part(pkg, updated).map_err(map_store_err)?;

    let mut touched = vec![core_part_id.clone()];
    if !has_rel {
        add_relationship(
            pkg,
            None,
            REL_TYPE_CORE_PROPERTIES,
            core_part_id.as_str(),
            TargetMode::Internal,
        )
        .map_err(map_store_err)?;
        if let Ok(root_rels) = rels_part_for(None) {
            push_unique_part(&mut touched, root_rels);
        }
    }

    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

pub(super) const fn paragraph_composer_wml_val(mode: ParagraphComposerMode) -> &'static str {
    match mode {
        ParagraphComposerMode::Greedy => "greedy",
        ParagraphComposerMode::MultiLine => "multiLine",
    }
}

pub(super) fn is_rocx_composer_setting(node: &OoxmlNode) -> bool {
    node.as_element().is_some_and(|e| {
        e.is_wml("compatSetting")
            && e.wml_attr("name") == Some(ROCX_PARAGRAPH_COMPOSER_NAME)
            && e.wml_attr("uri") == Some(ROCX_EXT_NS)
    })
}

pub(super) fn collect_composer_vals_from_part(part: &OoxmlPart) -> Vec<Option<&str>> {
    part.root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.is_wml("compat"))
        .flat_map(|compat| compat.children.iter())
        .filter(|node| is_rocx_composer_setting(node))
        .map(|node| node.as_element().and_then(|e| e.wml_attr("val")))
        .collect()
}

/// Reads the `rocxParagraphComposer` setting from `word/settings.xml` (`Greedy` default).
#[must_use]
pub fn read_paragraph_composer(pkg: &OoxmlPackage) -> ParagraphComposerMode {
    let Some(settings_id) = crate::package_edit::settings_part_id(pkg) else {
        return ParagraphComposerMode::Greedy;
    };
    let Some(part) = pkg.part(&settings_id) else {
        return ParagraphComposerMode::Greedy;
    };
    let mut mode = ParagraphComposerMode::Greedy;
    for val in collect_composer_vals_from_part(part) {
        mode = match val {
            Some("multiLine") => ParagraphComposerMode::MultiLine,
            _ => ParagraphComposerMode::Greedy,
        };
    }
    mode
}

/// Reads `<w:defaultTabStop w:val="..."/>` from `word/settings.xml`, if present and valid.
#[must_use]
pub fn read_default_tab_stop_twips(pkg: &OoxmlPackage) -> Option<i32> {
    let settings_id = crate::package_edit::settings_part_id(pkg)?;
    let part = pkg.part(&settings_id)?;
    part.root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .rfind(|e| e.is_wml("defaultTabStop"))
        .and_then(|e| e.wml_attr("val"))
        .and_then(|v| v.trim().parse::<i32>().ok())
        .filter(|&twips| (1..=MAX_TWIPS_SIGNED).contains(&twips))
}

pub(super) fn apply_set_default_tab_stop(
    pkg: &mut OoxmlPackage,
    twips: i32,
) -> Result<LifecycleSummary, StoreRejection> {
    if !(1..=MAX_TWIPS_SIGNED).contains(&twips) {
        return Err(StoreRejection::InvalidArgs(format!(
            "defaultTabStop twips `{twips}` out of bounds (expected 1..={MAX_TWIPS_SIGNED})"
        )));
    }
    let elem = wml_val_element("defaultTabStop", twips.to_string());
    let outcome =
        upsert_settings_element(pkg, "defaultTabStop", Some(elem)).map_err(map_store_err)?;
    let mut touched = Vec::new();
    push_settings_outcome_parts(&mut touched, outcome);
    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

pub(super) fn apply_set_paragraph_composer(
    pkg: &mut OoxmlPackage,
    mode: ParagraphComposerMode,
) -> Result<LifecycleSummary, StoreRejection> {
    let target_val = paragraph_composer_wml_val(mode);
    if let Some(settings_id) = crate::package_edit::settings_part_id(pkg)
        && let Some(part) = pkg.part(&settings_id)
    {
        let vals = collect_composer_vals_from_part(part);
        if vals.len() == 1 && vals[0] == Some(target_val) {
            return Ok(LifecycleSummary {
                story: StoryScope::Body,
                dirty_nodes: Vec::new(),
                created_nodes: Vec::new(),
                deleted_nodes: Vec::new(),
                touched_parts: Vec::new(),
            });
        }
    }

    let outcome = update_settings_element_with(pkg, "compat", |builder, alloc, existing| {
        let mut children: Vec<OoxmlNode> = existing
            .map(|e| {
                e.children
                    .iter()
                    .filter(|n| !is_rocx_composer_setting(n))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let setting = builder.generic_wml(
            alloc.alloc(),
            "compatSetting",
            vec![
                builder.attr("name", ROCX_PARAGRAPH_COMPOSER_NAME),
                builder.attr("uri", ROCX_EXT_NS),
                builder.attr("val", target_val),
            ],
            Vec::new(),
        );
        children.push(OoxmlNode::Element(setting));
        let id = existing.map_or_else(|| alloc.alloc(), |e| e.id);
        Some(builder.generic_wml(id, "compat", Vec::new(), children))
    })
    .map_err(map_store_err)?;

    let mut touched = Vec::new();
    push_settings_outcome_parts(&mut touched, outcome);
    Ok(LifecycleSummary {
        story: StoryScope::Body,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: touched,
    })
}

pub(super) fn wml_val_element(local_name: &str, val: impl Into<Box<str>>) -> OoxmlElement {
    OoxmlElement {
        id: NodeId(1),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from(local_name),
        meta: None,
        attributes: Box::new([OoxmlAttribute::new(
            XmlNamespace::Wml,
            "val",
            Some(Arc::from("w")),
            val,
        )]),
        children: Box::new([]),
    }
}
