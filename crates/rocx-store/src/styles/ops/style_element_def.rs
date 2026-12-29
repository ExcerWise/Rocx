use super::{
    Arc, HashSet, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage,
    OoxmlPart, OoxmlProperty, PartId, StoreError, StoreRejection, StyleDefinition, StyleKind,
    StyleOpSummary, TableBorderEdge, TableStyleConditional, WmlBuilder, XmlNamespace,
    build_borders_container, build_num_pr, build_paragraph_borders_container, build_tabs_container,
    ensure_part, ensure_styles_part, is_valid_xml_text, rels_part_for, remove_wml_attr,
    sort_property_children, styles_part, upsert_wml_attr, validate_frame_pr_property,
    validate_ncname, validate_non_empty_xml, validate_paragraph_borders, validate_style_num_pr,
    validate_tab_stops, validate_table_borders,
};

pub(super) fn map_store_err(err: StoreError) -> StoreRejection {
    match err {
        StoreError::TreeInvariant { code, .. } => StoreRejection::TreeInvariant(code),
        StoreError::PackageInvariant { code, .. } => StoreRejection::PackageInvariant(code),
        other => StoreRejection::InvalidOperation(other.to_string()),
    }
}

pub(super) fn push_unique_part(list: &mut Vec<PartId>, part_id: PartId) {
    if !list.contains(&part_id) {
        list.push(part_id);
    }
}

pub(super) fn validate_simple_properties(
    props: &[OoxmlProperty],
    label: &str,
) -> Result<(), StoreRejection> {
    let mut seen = HashSet::with_capacity(props.len());
    for prop in props {
        validate_ncname(label, &prop.local_name)?;
        if !seen.insert(prop.local_name.as_str()) {
            return Err(StoreRejection::InvalidArgs(format!(
                "duplicate property `{}` in {label}",
                prop.local_name
            )));
        }
        for (k, v) in &prop.attributes {
            validate_ncname("property attribute", k)?;
            if !is_valid_xml_text(v) {
                return Err(StoreRejection::InvalidArgs(format!(
                    "property attribute `{k}` contains invalid XML text"
                )));
            }
        }
    }
    Ok(())
}

pub(super) fn validate_conditional_spec(
    cond: &TableStyleConditional,
) -> Result<(), StoreRejection> {
    validate_simple_properties(&cond.p_pr, "tblStylePr.pPr")?;
    validate_simple_properties(&cond.r_pr, "tblStylePr.rPr")?;
    validate_simple_properties(&cond.tbl_pr, "tblStylePr.tblPr")?;
    validate_simple_properties(&cond.tr_pr, "tblStylePr.trPr")?;
    validate_simple_properties(&cond.tc_pr, "tblStylePr.tcPr")?;
    validate_table_borders(&cond.tbl_borders, false)?;
    validate_table_borders(&cond.tc_borders, true)?;
    Ok(())
}

pub(super) fn validate_style_definition(def: &StyleDefinition) -> Result<(), StoreRejection> {
    validate_non_empty_xml("style_id", &def.style_id)?;
    validate_non_empty_xml("style name", &def.name)?;
    if let Some(base) = &def.based_on {
        validate_non_empty_xml("based_on", base)?;
        if base == &def.style_id {
            return Err(StoreRejection::CircularStyleBase);
        }
    }
    if let Some(next) = &def.next {
        validate_non_empty_xml("next", next)?;
    }
    if let Some(link) = &def.link {
        validate_non_empty_xml("link", link)?;
    }
    validate_simple_properties(&def.p_pr, "pPr")?;
    for prop in &def.p_pr {
        validate_frame_pr_property(prop)?;
    }
    validate_simple_properties(&def.r_pr, "rPr")?;
    validate_paragraph_borders(&def.p_borders)?;
    validate_tab_stops(&def.p_tabs)?;
    if let Some(ref num_pr) = def.p_num_pr {
        validate_style_num_pr(num_pr)?;
    }
    if def.redact.is_some() && def.kind != StyleKind::Paragraph {
        return Err(StoreRejection::InvalidArgs(
            "style `redact` flag is only supported on paragraph styles".to_owned(),
        ));
    }
    validate_simple_properties(&def.tbl_pr, "tblPr")?;
    validate_table_borders(&def.tbl_borders, false)?;
    validate_simple_properties(&def.tr_pr, "trPr")?;
    validate_simple_properties(&def.tc_pr, "tcPr")?;
    validate_table_borders(&def.tc_borders, true)?;
    for cond in &def.tbl_style_pr {
        validate_conditional_spec(cond)?;
    }
    Ok(())
}

pub(super) fn build_simple_prop_elem(
    prop: &OoxmlProperty,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let attrs: Vec<OoxmlAttribute> = prop
        .attributes
        .iter()
        .map(|(k, v)| builder.attr(k, v.as_str()))
        .collect();
    builder.generic_wml(alloc.alloc(), &prop.local_name, attrs, Vec::new())
}

pub(super) fn container_node_kind(container_local: &str) -> NodeKind {
    match container_local {
        "pPr" => NodeKind::ParagraphProperties,
        "rPr" => NodeKind::RunProperties,
        "tblPr" => NodeKind::TableProperties,
        _ => NodeKind::Generic,
    }
}

pub(super) fn is_preserved_complex_child(elem: &OoxmlElement, managed_complex: &[&str]) -> bool {
    if elem.namespace != XmlNamespace::Wml {
        return true;
    }
    if managed_complex.contains(&elem.local_name.as_ref()) {
        return false;
    }
    !elem.children.is_empty()
        || matches!(
            elem.local_name.as_ref(),
            "pPrChange" | "rPrChange" | "tblPrChange" | "trPrChange" | "tcPrChange" | "sectPr"
        )
}

pub(super) fn update_simple_container(
    container_local: &str,
    prior: Option<&Arc<OoxmlElement>>,
    desired: Option<&[OoxmlProperty]>,
    managed_complex: &[&str],
    extra_complex: Vec<OoxmlNode>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let mut children = Vec::new();
    if let Some(prev) = prior {
        for child in &prev.children {
            let Some(ce) = child.as_element() else {
                children.push(child.clone());
                continue;
            };
            if desired.is_none() {
                if ce.namespace != XmlNamespace::Wml
                    || !managed_complex.contains(&ce.local_name.as_ref())
                {
                    children.push(child.clone());
                }
            } else if is_preserved_complex_child(ce, managed_complex) {
                children.push(child.clone());
            }
        }
    }
    if let Some(props) = desired {
        for prop in props {
            children.push(OoxmlNode::Element(build_simple_prop_elem(
                prop, builder, alloc,
            )));
        }
    }
    children.extend(extra_complex);
    if children.is_empty() {
        return None;
    }
    let sorted = sort_property_children(container_local, children);
    Some(match prior {
        Some(prev) => prev.with_children(sorted),
        None => builder.elem(
            alloc.alloc(),
            container_node_kind(container_local),
            container_local,
            Vec::new(),
            sorted,
        ),
    })
}

pub(super) fn set_or_clear_wml_val_child(
    children: &mut Vec<OoxmlNode>,
    local: &str,
    value: Option<&str>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml(local)));
    if let Some(v) = value {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            local,
            vec![builder.attr("val", v)],
            Vec::new(),
        )));
    }
}

pub(super) fn set_or_clear_wml_flag_child(
    children: &mut Vec<OoxmlNode>,
    local: &str,
    enabled: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml(local)));
    if enabled {
        children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            local,
            Vec::new(),
            Vec::new(),
        )));
    }
}

pub(super) fn set_or_clear_shd_child(
    children: &mut Vec<OoxmlNode>,
    existing_shd: Option<&Arc<OoxmlElement>>,
    fill_hex: &Option<String>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml("shd")));
    let Some(fill) = fill_hex else {
        return;
    };
    let shd = match existing_shd {
        Some(prev) => {
            let mut attrs = upsert_wml_attr(&prev.attributes, "fill", fill.clone(), builder);
            if prev.wml_attr("val").is_none() {
                attrs = upsert_wml_attr(&attrs, "val", "clear".to_owned(), builder);
            }
            if prev.wml_attr("color").is_none() {
                attrs = upsert_wml_attr(&attrs, "color", "auto".to_owned(), builder);
            }
            builder.with_updated_attrs(prev, attrs, Some(alloc.alloc()))
        }
        None => builder.generic_wml(
            alloc.alloc(),
            "shd",
            vec![
                builder.attr("val", "clear"),
                builder.attr("color", "auto"),
                builder.attr("fill", fill.as_str()),
            ],
            Vec::new(),
        ),
    };
    children.push(OoxmlNode::Element(shd));
}

pub(super) fn build_style_element_from_def(
    def: &StyleDefinition,
    rocx_prefix: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut attrs = vec![
        builder.attr("type", def.kind.as_wml_str()),
        builder.attr("styleId", def.style_id.as_str()),
    ];
    if def.is_default {
        attrs.push(builder.attr("default", "1"));
    }
    if def.is_custom {
        attrs.push(builder.attr("customStyle", "1"));
    }

    let mut children = Vec::new();
    set_or_clear_wml_val_child(
        &mut children,
        "name",
        Some(def.name.as_str()),
        builder,
        alloc,
    );
    if let Some(base) = &def.based_on {
        set_or_clear_wml_val_child(
            &mut children,
            "basedOn",
            Some(base.as_str()),
            builder,
            alloc,
        );
    }
    if let Some(next) = &def.next {
        set_or_clear_wml_val_child(&mut children, "next", Some(next.as_str()), builder, alloc);
    }
    if let Some(link) = &def.link {
        set_or_clear_wml_val_child(&mut children, "link", Some(link.as_str()), builder, alloc);
    }
    if let Some(prio) = def.ui_priority {
        let s = prio.to_string();
        set_or_clear_wml_val_child(&mut children, "uiPriority", Some(&s), builder, alloc);
    }
    set_or_clear_wml_flag_child(&mut children, "semiHidden", def.semi_hidden, builder, alloc);
    set_or_clear_wml_flag_child(
        &mut children,
        "unhideWhenUsed",
        def.unhide_when_used,
        builder,
        alloc,
    );
    set_or_clear_wml_flag_child(&mut children, "qFormat", def.quick_style, builder, alloc);

    let mut p_extra = Vec::new();
    let mut managed_complex = vec!["pBdr", "tabs", "numPr"];
    if !def.p_borders.is_empty() {
        p_extra.push(OoxmlNode::Element(build_paragraph_borders_container(
            &def.p_borders,
            builder,
            alloc,
        )));
    }
    if let Some(tabs_elem) = build_tabs_container(&def.p_tabs, &[], builder, alloc) {
        p_extra.push(OoxmlNode::Element(tabs_elem));
    }
    if let Some(ref num_pr) = def.p_num_pr {
        p_extra.push(OoxmlNode::Element(build_num_pr(
            num_pr.ilvl,
            &num_pr.num_id,
            builder,
            alloc,
        )));
    }
    if let Some(redact_val) = def.redact {
        p_extra.push(OoxmlNode::Element(build_rocx_redact_elem(
            redact_val,
            rocx_prefix,
            alloc,
        )));
    }
    if let Some(ppr) = update_simple_container(
        "pPr",
        None,
        Some(&def.p_pr),
        &managed_complex,
        p_extra,
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(ppr));
    }
    let _ = &mut managed_complex;
    if let Some(rpr) = update_simple_container(
        "rPr",
        None,
        Some(&def.r_pr),
        &[],
        Vec::new(),
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(rpr));
    }

    let tbl_extra = if def.tbl_borders.is_empty() {
        Vec::new()
    } else {
        vec![OoxmlNode::Element(build_borders_container(
            "tblBorders",
            &def.tbl_borders,
            &TableBorderEdge::TBL_ORDER,
            builder,
            alloc,
        ))]
    };
    if let Some(tbl_pr) = update_simple_container(
        "tblPr",
        None,
        Some(&def.tbl_pr),
        &["tblBorders"],
        tbl_extra,
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(tbl_pr));
    }
    if let Some(tr_pr) = update_simple_container(
        "trPr",
        None,
        Some(&def.tr_pr),
        &[],
        Vec::new(),
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(tr_pr));
    }
    let tc_extra = if def.tc_borders.is_empty() {
        Vec::new()
    } else {
        vec![OoxmlNode::Element(build_borders_container(
            "tcBorders",
            &def.tc_borders,
            &TableBorderEdge::TC_ORDER,
            builder,
            alloc,
        ))]
    };
    if let Some(tc_pr) = update_simple_container(
        "tcPr",
        None,
        Some(&def.tc_pr),
        &["tcBorders"],
        tc_extra,
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(tc_pr));
    }

    for cond in &def.tbl_style_pr {
        if let Some(cond_elem) = build_tbl_style_pr_from_spec(cond, builder, alloc) {
            children.push(OoxmlNode::Element(cond_elem));
        }
    }

    let sorted = sort_property_children("style", children);
    builder.generic_wml(alloc.alloc(), "style", attrs, sorted)
}

pub(super) fn build_tbl_style_pr_from_spec(
    cond: &TableStyleConditional,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let mut children = Vec::new();
    if let Some(ppr) = update_simple_container(
        "pPr",
        None,
        Some(&cond.p_pr),
        &[],
        Vec::new(),
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(ppr));
    }
    if let Some(rpr) = update_simple_container(
        "rPr",
        None,
        Some(&cond.r_pr),
        &[],
        Vec::new(),
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(rpr));
    }
    let tbl_extra = if cond.tbl_borders.is_empty() {
        Vec::new()
    } else {
        vec![OoxmlNode::Element(build_borders_container(
            "tblBorders",
            &cond.tbl_borders,
            &TableBorderEdge::TBL_ORDER,
            builder,
            alloc,
        ))]
    };
    if let Some(tbl_pr) = update_simple_container(
        "tblPr",
        None,
        Some(&cond.tbl_pr),
        &["tblBorders"],
        tbl_extra,
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(tbl_pr));
    }
    if let Some(tr_pr) = update_simple_container(
        "trPr",
        None,
        Some(&cond.tr_pr),
        &[],
        Vec::new(),
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(tr_pr));
    }
    let tc_extra = if cond.tc_borders.is_empty() {
        Vec::new()
    } else {
        vec![OoxmlNode::Element(build_borders_container(
            "tcBorders",
            &cond.tc_borders,
            &TableBorderEdge::TC_ORDER,
            builder,
            alloc,
        ))]
    };
    if let Some(tc_pr) = update_simple_container(
        "tcPr",
        None,
        Some(&cond.tc_pr),
        &["tcBorders"],
        tc_extra,
        builder,
        alloc,
    ) {
        children.push(OoxmlNode::Element(tc_pr));
    }
    if children.is_empty() {
        return None;
    }
    let sorted = sort_property_children("tblStylePr", children);
    Some(builder.generic_wml(
        alloc.alloc(),
        "tblStylePr",
        vec![builder.attr("type", cond.region.as_wml_str())],
        sorted,
    ))
}

pub(super) fn build_rocx_redact_elem(
    redact: bool,
    rocx_prefix: &str,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let rocx_ns = XmlNamespace::from_uri(crate::namespaces::ROCX_EXT_NS);
    let attrs = if redact {
        Vec::new()
    } else {
        vec![OoxmlAttribute::new(
            rocx_ns.clone(),
            "val",
            (!rocx_prefix.is_empty()).then(|| Arc::from(rocx_prefix)),
            "0",
        )]
    };
    crate::ops::formatting::build_prefixed_elem(
        alloc,
        rocx_prefix,
        rocx_ns,
        "redact",
        attrs,
        Vec::new(),
    )
}

pub(super) fn find_style_elem<'a>(
    part: &'a OoxmlPart,
    style_id: &str,
) -> Option<&'a Arc<OoxmlElement>> {
    part.root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("style") && e.wml_attr("styleId") == Some(style_id))
}

pub(super) fn style_kind_of(elem: &OoxmlElement) -> StyleKind {
    elem.wml_attr("type")
        .and_then(StyleKind::from_wml_str)
        .unwrap_or(StyleKind::Paragraph)
}

pub(super) fn clear_default_for_kind(
    children: Vec<OoxmlNode>,
    kind: StyleKind,
    keep_style_id: Option<&str>,
) -> Vec<OoxmlNode> {
    children
        .into_iter()
        .map(|node| {
            let Some(elem) = node.as_element() else {
                return node;
            };
            if elem.is_wml("style")
                && style_kind_of(elem) == kind
                && elem.wml_attr("styleId") != keep_style_id
                && elem.wml_attr("default").is_some()
            {
                let attrs = remove_wml_attr(&elem.attributes, "default");
                OoxmlNode::Element(elem.with_attributes(attrs))
            } else {
                node
            }
        })
        .collect()
}

pub(super) fn sort_styles_root_children(children: Vec<OoxmlNode>) -> Vec<OoxmlNode> {
    sort_property_children("styles", children)
}

pub(super) fn apply_create_style(
    pkg: &mut OoxmlPackage,
    def: StyleDefinition,
) -> Result<StyleOpSummary, StoreRejection> {
    validate_style_definition(&def)?;

    if let Some(existing_part) = styles_part(pkg) {
        if find_style_elem(existing_part, &def.style_id).is_some() {
            return Err(StoreRejection::InvalidArgs(format!(
                "style `{}` already exists",
                def.style_id
            )));
        }
        if let Some(base_id) = &def.based_on {
            let base = find_style_elem(existing_part, base_id).ok_or_else(|| {
                StoreRejection::InvalidArgs(format!("based_on style `{base_id}` does not exist"))
            })?;
            if style_kind_of(base) != def.kind {
                return Err(StoreRejection::InvalidArgs(format!(
                    "based_on style `{base_id}` kind does not match `{}`",
                    def.style_id
                )));
            }
        }
    } else if let Some(base_id) = &def.based_on {
        return Err(StoreRejection::InvalidArgs(format!(
            "based_on style `{base_id}` does not exist"
        )));
    }

    let main_id = pkg.main_part_id().clone();
    let rels_id = rels_part_for(Some(&main_id)).map_err(map_store_err)?;
    let prev_rels_root = pkg.part(&rels_id).map(|p| Arc::clone(&p.root));

    let styles_id = ensure_styles_part(pkg).map_err(map_store_err)?;
    let part = pkg
        .part(&styles_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut alloc = NodeIdAllocator::from_part(&part);
    let builder = WmlBuilder::for_part(&part);
    let prefixes = crate::ops::formatting::resolve_typography_prefixes(&part.root);

    let new_style = build_style_element_from_def(&def, &prefixes.rocx, &builder, &mut alloc);
    let created_id = new_style.id;

    let mut next_children = if def.is_default {
        clear_default_for_kind(part.root.children.to_vec(), def.kind, Some(&def.style_id))
    } else {
        part.root.children.to_vec()
    };
    next_children.push(OoxmlNode::Element(new_style));
    let sorted = sort_styles_root_children(next_children);
    let updated_part = OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: part.root.with_children(sorted),
    };
    let updated_part = if def.redact.is_some() {
        crate::ops::formatting::ensure_root_typography_namespaces(
            updated_part,
            &prefixes,
            false,
            true,
        )
    } else {
        updated_part
    };
    let updated_part = if def.typography == Default::default() {
        updated_part
    } else {
        crate::ops::formatting::apply_style_typography(
            updated_part,
            &def.style_id,
            &def.typography,
            &mut alloc,
        )?
    };
    ensure_part(pkg, updated_part).map_err(map_store_err)?;

    let mut touched_parts = vec![styles_id];
    let rels_changed = pkg.part(&rels_id).is_some_and(|p| {
        prev_rels_root
            .as_ref()
            .is_none_or(|pr| !Arc::ptr_eq(pr, &p.root))
    });
    if rels_changed {
        push_unique_part(&mut touched_parts, rels_id);
    }

    Ok(StyleOpSummary {
        dirty_nodes: Vec::new(),
        created_nodes: vec![created_id],
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}
