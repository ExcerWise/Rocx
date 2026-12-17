use super::{
    ACCEPTED_RUN_PROPERTIES, ADDITIVE_RUN_PROPERTIES, Arc, BTreeMap, ElementMeta,
    FontVariationCoord, HashSet, MAX_VARIATION_AXES, NodeIdAllocator, NodeKind, OoxmlAttribute,
    OoxmlElement, OoxmlNode, OoxmlProperty, OpenTypeFeatureSettings, OpenTypeLigatures,
    OpenTypeNumForm, OpenTypeNumSpacing, PrefixTag, ROCX_EXT_NS, RunLanguageSpec, StoreRejection,
    TypographyPrefixes, WmlBuilder, XmlNamespace, find_rpr, is_rpr, is_valid_xml_text,
    property_order_rank, remove_wml_attr, subtree_has_revision_markup, upsert_wml_attr,
    validate_ncname, validate_non_empty_xml,
};

pub(crate) fn validate_properties(
    properties: &[OoxmlProperty],
    accepted: &[&str],
    additive: &[&str],
) -> Result<(), StoreRejection> {
    let mut seen = HashSet::with_capacity(properties.len());
    for prop in properties {
        validate_ncname("property", &prop.local_name)?;
        if !accepted.contains(&prop.local_name.as_str())
            && !additive.contains(&prop.local_name.as_str())
        {
            return Err(StoreRejection::InvalidArgs(format!(
                "property `{}` is outside the accepted D8 vocabulary",
                prop.local_name
            )));
        }
        if !seen.insert(prop.local_name.as_str()) {
            return Err(StoreRejection::InvalidArgs(format!(
                "duplicate property `{}` in property write",
                prop.local_name
            )));
        }
        for (k, v) in &prop.attributes {
            validate_ncname("property attribute", k)?;
            if !is_valid_xml_text(v) {
                return Err(StoreRejection::InvalidArgs(format!(
                    "property attribute `{k}` has invalid XML text"
                )));
            }
        }
    }
    Ok(())
}

pub(super) fn build_property_elem(
    prop: &OoxmlProperty,
    prior: Option<&Arc<OoxmlElement>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let attrs: Vec<OoxmlAttribute> = prop
        .attributes
        .iter()
        .map(|(k, v)| builder.attr(k, v.as_str()))
        .collect();
    if let Some(prev) = prior {
        let same_attrs = prev.attributes.len() == attrs.len()
            && attrs.iter().all(|a| {
                prev.attributes.iter().any(|p| {
                    p.namespace == a.namespace && p.local_name == a.local_name && p.value == a.value
                })
            });
        if same_attrs {
            return Arc::clone(prev);
        }
        return builder.with_updated_attrs(prev, attrs, Some(alloc.alloc()));
    }
    builder.generic_wml(alloc.alloc(), &prop.local_name, attrs, Vec::new())
}

pub(crate) fn sort_property_children(
    container_local: &str,
    children: Vec<OoxmlNode>,
) -> Vec<OoxmlNode> {
    if container_local == "pPr" {
        let rpr_rank =
            property_order_rank("pPr", &XmlNamespace::Wml, "rPr").unwrap_or(usize::MAX - 2);
        let mut before_rpr_ranked: Vec<(usize, usize, OoxmlNode)> = Vec::new();
        let mut unranked_ext: Vec<OoxmlNode> = Vec::new();
        let mut rpr_nodes: Vec<OoxmlNode> = Vec::new();
        let mut trailing_nodes: Vec<(usize, usize, OoxmlNode)> = Vec::new();

        for (seq, node) in children.into_iter().enumerate() {
            let Some(ce) = node.as_element() else {
                unranked_ext.push(node);
                continue;
            };
            if is_rpr(ce) {
                rpr_nodes.push(node);
            } else if let Some(rank) = property_order_rank("pPr", &ce.namespace, &ce.local_name) {
                if rank < rpr_rank {
                    before_rpr_ranked.push((rank, seq, node));
                } else {
                    trailing_nodes.push((rank, seq, node));
                }
            } else {
                unranked_ext.push(node);
            }
        }
        before_rpr_ranked.sort_by_key(|(rank, seq, _)| (*rank, *seq));
        trailing_nodes.sort_by_key(|(rank, seq, _)| (*rank, *seq));

        let mut out: Vec<OoxmlNode> = before_rpr_ranked.into_iter().map(|(_, _, n)| n).collect();
        out.extend(unranked_ext);
        out.extend(rpr_nodes);
        out.extend(trailing_nodes.into_iter().map(|(_, _, n)| n));
        return out;
    }

    let change_local = match container_local {
        "tblPr" => "tblPrChange",
        "tblPrEx" => "tblPrExChange",
        "trPr" => "trPrChange",
        "tcPr" => "tcPrChange",
        "tblGrid" => "tblGridChange",
        "numPr" => "ins",
        _ => "rPrChange",
    };
    let change_rank = property_order_rank(container_local, &XmlNamespace::Wml, change_local)
        .unwrap_or(usize::MAX);
    let mut ranked: Vec<(usize, usize, OoxmlNode)> = Vec::new();
    let mut unranked: Vec<OoxmlNode> = Vec::new();
    let mut trailing_change: Vec<(usize, OoxmlNode)> = Vec::new();

    for (seq, node) in children.into_iter().enumerate() {
        let Some(ce) = node.as_element() else {
            unranked.push(node);
            continue;
        };
        if let Some(rank) = property_order_rank(container_local, &ce.namespace, &ce.local_name) {
            if rank >= change_rank {
                trailing_change.push((seq, node));
            } else {
                ranked.push((rank, seq, node));
            }
        } else {
            unranked.push(node);
        }
    }
    ranked.sort_by_key(|(rank, seq, _)| (*rank, *seq));
    trailing_change.sort_by_key(|(seq, _)| *seq);

    let mut out: Vec<OoxmlNode> = ranked.into_iter().map(|(_, _, n)| n).collect();
    out.extend(unranked);
    out.extend(trailing_change.into_iter().map(|(_, n)| n));
    out
}

pub(crate) fn merged_property_children(
    container_local: &str,
    prior: &[OoxmlNode],
    desired: &[OoxmlProperty],
    accepted: &[&str],
    additive: &[&str],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let mut wanted: BTreeMap<&str, Vec<&OoxmlProperty>> = BTreeMap::new();
    for prop in desired {
        wanted
            .entry(prop.local_name.as_str())
            .or_default()
            .push(prop);
    }

    let mut consumed: BTreeMap<String, usize> = BTreeMap::new();
    let mut out = Vec::with_capacity(prior.len() + desired.len());

    for child in prior {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        if ce.namespace != XmlNamespace::Wml {
            out.push(child.clone());
            continue;
        }
        let name = ce.local_name.as_ref();
        if additive.contains(&name) {
            if let Some(bucket) = wanted.get(name) {
                let idx = consumed.entry(name.to_owned()).or_insert(0);
                if let Some(prop) = bucket.get(*idx) {
                    *idx += 1;
                    out.push(OoxmlNode::Element(build_property_elem(
                        prop,
                        Some(ce),
                        builder,
                        alloc,
                    )));
                }
            } else {
                out.push(child.clone());
            }
            continue;
        }
        if !accepted.contains(&name) {
            out.push(child.clone());
            continue;
        }
        if let Some(bucket) = wanted.get(name) {
            let idx = consumed.entry(name.to_owned()).or_insert(0);
            if let Some(prop) = bucket.get(*idx) {
                *idx += 1;
                out.push(OoxmlNode::Element(build_property_elem(
                    prop,
                    Some(ce),
                    builder,
                    alloc,
                )));
            }
        }
    }

    for (name, bucket) in wanted {
        if !accepted.contains(&name) && !additive.contains(&name) {
            continue;
        }
        let start_idx = consumed.get(name).copied().unwrap_or(0);
        for prop in &bucket[start_idx..] {
            out.push(OoxmlNode::Element(build_property_elem(
                prop, None, builder, alloc,
            )));
        }
    }

    sort_property_children(container_local, out)
}

pub(super) fn wrap_run_rpr(
    run: &Arc<OoxmlElement>,
    existing_rpr: Option<&Arc<OoxmlElement>>,
    next_rpr_children: Vec<OoxmlNode>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut next_run_children = Vec::with_capacity(run.children.len() + 1);
    if !next_rpr_children.is_empty() {
        let new_rpr = match existing_rpr {
            Some(prev) => prev.with_children(next_rpr_children),
            None => builder.elem(
                alloc.alloc(),
                NodeKind::RunProperties,
                "rPr",
                Vec::new(),
                next_rpr_children,
            ),
        };
        next_run_children.push(OoxmlNode::Element(new_rpr));
    }
    for child in &run.children {
        if child.as_element().is_some_and(|e| is_rpr(e)) {
            continue;
        }
        next_run_children.push(child.clone());
    }
    run.with_children(next_run_children)
}

pub(super) fn rewrite_run_rpr(
    run: &Arc<OoxmlElement>,
    properties: &[OoxmlProperty],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let existing_rpr = find_rpr(run).map(|(_, e)| e);
    if existing_rpr.is_some_and(|r| subtree_has_revision_markup(r)) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let prior_children = existing_rpr.map_or(&[][..], |r| &r.children);
    let next_rpr_children = merged_property_children(
        "rPr",
        prior_children,
        properties,
        &ACCEPTED_RUN_PROPERTIES,
        &ADDITIVE_RUN_PROPERTIES,
        builder,
        alloc,
    );
    Ok(wrap_run_rpr(
        run,
        existing_rpr,
        next_rpr_children,
        builder,
        alloc,
    ))
}

pub(super) fn validate_optional_lang_tag(
    label: &str,
    tag: Option<Option<&str>>,
) -> Result<(), StoreRejection> {
    if let Some(Some(val)) = tag {
        validate_non_empty_xml(label, val)?;
        if val.chars().any(char::is_control) {
            return Err(StoreRejection::InvalidArgs(format!(
                "{label} cannot contain control characters"
            )));
        }
    }
    Ok(())
}

pub(super) fn build_updated_lang_elem(
    existing_lang: Option<&Arc<OoxmlElement>>,
    spec: &RunLanguageSpec<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    if spec.lang.is_none() && spec.east_asia.is_none() && spec.bidi.is_none() {
        return existing_lang.cloned();
    }
    let mut attrs = existing_lang.map_or_else(Vec::new, |e| e.attributes.to_vec());
    for (attr_name, opt) in [
        ("val", spec.lang),
        ("eastAsia", spec.east_asia),
        ("bidi", spec.bidi),
    ] {
        match opt {
            None => {}
            Some(None) => {
                attrs = remove_wml_attr(&attrs, attr_name);
            }
            Some(Some(val)) => {
                attrs = upsert_wml_attr(&attrs, attr_name, val.to_owned(), builder);
            }
        }
    }
    let has_lang_attrs = attrs.iter().any(|a| {
        a.namespace == XmlNamespace::Wml
            && matches!(a.local_name.as_ref(), "val" | "eastAsia" | "bidi")
    });
    if !has_lang_attrs {
        return None;
    }
    Some(match existing_lang {
        Some(prev) => builder.with_updated_attrs(prev, attrs, Some(alloc.alloc())),
        None => builder.generic_wml(alloc.alloc(), "lang", attrs, Vec::new()),
    })
}

pub(super) fn rewrite_run_language(
    run: &Arc<OoxmlElement>,
    spec: &RunLanguageSpec<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let existing_rpr = find_rpr(run).map(|(_, e)| e);
    if existing_rpr.is_some_and(|r| subtree_has_revision_markup(r)) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let prior_children = existing_rpr.map_or(&[][..], |r| &r.children);
    let existing_lang = prior_children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("lang"));

    let mut next_rpr_children = Vec::with_capacity(prior_children.len() + 2);
    for child in prior_children {
        let Some(ce) = child.as_element() else {
            next_rpr_children.push(child.clone());
            continue;
        };
        if ce.is_wml("lang") {
            continue;
        }
        if spec.no_proof.is_some() && ce.is_wml("noProof") {
            continue;
        }
        next_rpr_children.push(child.clone());
    }

    if let Some(true) = spec.no_proof {
        next_rpr_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "noProof",
            Vec::new(),
            Vec::new(),
        )));
    }
    if let Some(lang_elem) = build_updated_lang_elem(existing_lang, spec, builder, alloc) {
        next_rpr_children.push(OoxmlNode::Element(lang_elem));
    }

    let sorted = sort_property_children("rPr", next_rpr_children);
    Ok(wrap_run_rpr(run, existing_rpr, sorted, builder, alloc))
}

pub(super) fn w14_or_unprefixed_attr<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    elem.attr(&XmlNamespace::W14, local)
        .or_else(|| elem.attr(&XmlNamespace::None, local))
}

pub(super) fn rocx_or_unprefixed_attr<'a>(
    elem: &'a OoxmlElement,
    rocx_ns: &XmlNamespace,
    local: &str,
) -> Option<&'a str> {
    elem.attr(&XmlNamespace::None, local)
        .or_else(|| elem.attr(rocx_ns, local))
}

pub(super) fn parse_w14_on_off(raw: Option<&str>) -> bool {
    raw.is_none_or(|v| !matches!(v.trim(), "0" | "false" | "off"))
}

pub(super) fn parse_w14_stylistic_sets(elem: &OoxmlElement) -> u32 {
    let mut mask = 0u32;
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if !ce.is_w14("styleSet") {
            continue;
        }
        let Some(id_num) =
            w14_or_unprefixed_attr(ce, "id").and_then(|s| s.trim().parse::<u32>().ok())
        else {
            continue;
        };
        if !(1..=20).contains(&id_num) {
            continue;
        }
        let bit = 1u32 << (id_num - 1);
        if parse_w14_on_off(w14_or_unprefixed_attr(ce, "val")) {
            mask |= bit;
        } else {
            mask &= !bit;
        }
    }
    mask
}

/// Reads `[MS-DOCX]` `w14:` OpenType typography settings from a `w:rPr` element.
#[must_use]
pub fn read_rpr_opentype(rpr: &OoxmlElement) -> OpenTypeFeatureSettings {
    let mut settings = OpenTypeFeatureSettings::default();
    for child in &rpr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != XmlNamespace::W14 {
            continue;
        }
        match ce.local_name.as_ref() {
            "ligatures" => {
                if let Some(val) = w14_or_unprefixed_attr(ce, "val")
                    && let Some(lig) = OpenTypeLigatures::from_w14_str(val.trim())
                {
                    settings.ligatures = Some(lig);
                }
            }
            "numForm" => {
                if let Some(val) = w14_or_unprefixed_attr(ce, "val")
                    && let Some(nf) = OpenTypeNumForm::from_w14_str(val.trim())
                {
                    settings.num_form = nf;
                }
            }
            "numSpacing" => {
                if let Some(val) = w14_or_unprefixed_attr(ce, "val")
                    && let Some(ns) = OpenTypeNumSpacing::from_w14_str(val.trim())
                {
                    settings.num_spacing = ns;
                }
            }
            "cntxtAlts" => {
                settings.contextual_alternates =
                    Some(parse_w14_on_off(w14_or_unprefixed_attr(ce, "val")));
            }
            "stylisticSets" => {
                settings.stylistic_sets = parse_w14_stylistic_sets(ce);
            }
            _ => {}
        }
    }
    settings.sanitized()
}

/// Reads `<rocx:fontVars><rocx:axis tag="..." val="..."/></rocx:fontVars>` from a `w:rPr` element.
#[must_use]
pub fn read_rpr_variations(rpr: &OoxmlElement) -> Vec<FontVariationCoord> {
    let rocx_ns = XmlNamespace::from_uri(ROCX_EXT_NS);
    let Some(vars_elem) = rpr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.namespace == rocx_ns && e.local_name.as_ref() == "fontVars")
    else {
        return Vec::new();
    };
    let mut coords: Vec<FontVariationCoord> = Vec::new();
    for child in &vars_elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.namespace != rocx_ns || ce.local_name.as_ref() != "axis" {
            continue;
        }
        let Some(tag_raw) = rocx_or_unprefixed_attr(ce, &rocx_ns, "tag") else {
            continue;
        };
        let Some(val_num) =
            rocx_or_unprefixed_attr(ce, &rocx_ns, "val").and_then(|s| s.trim().parse::<f32>().ok())
        else {
            continue;
        };
        let Ok(coord) = FontVariationCoord::from_tag_str(tag_raw, val_num) else {
            continue;
        };
        if let Some(existing) = coords.iter_mut().find(|c| c.tag == coord.tag) {
            existing.value = coord.value;
        } else if coords.len() < MAX_VARIATION_AXES {
            coords.push(coord);
        }
    }
    coords
}

pub(super) fn find_nonempty_prefix(
    root: &OoxmlElement,
    ns: &XmlNamespace,
    fallback: &str,
) -> String {
    root.namespace_bindings()
        .iter()
        .find(|b| &b.namespace == ns && !b.prefix.is_empty())
        .map_or_else(|| fallback.to_owned(), |b| b.prefix.clone())
}

pub(super) fn resolve_typography_prefixes(root: &OoxmlElement) -> TypographyPrefixes {
    TypographyPrefixes {
        w14: find_nonempty_prefix(root, &XmlNamespace::W14, "w14"),
        rocx: find_nonempty_prefix(root, &XmlNamespace::from_uri(ROCX_EXT_NS), "rocx"),
        mc: find_nonempty_prefix(root, &XmlNamespace::Mc, "mc"),
    }
}

pub(super) fn build_prefixed_elem(
    alloc: &mut NodeIdAllocator,
    prefix: &str,
    ns: XmlNamespace,
    local_name: &str,
    attributes: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    let (prefix_tag, custom_prefix) =
        PrefixTag::from_prefix((!prefix.is_empty()).then_some(prefix));
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag,
        namespace: ns,
        local_name: Arc::from(local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from([])),
        attributes: attributes.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(super) fn build_w14_attr(prefix: &str, local: &str, val: &str) -> OoxmlAttribute {
    OoxmlAttribute::new(
        XmlNamespace::W14,
        local,
        (!prefix.is_empty()).then(|| Arc::from(prefix)),
        val,
    )
}

pub(super) fn build_w14_typography_elems(
    ot: OpenTypeFeatureSettings,
    w14_prefix: &str,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let ot = ot.sanitized();
    let mut out = Vec::new();
    if let Some(lig) = ot.ligatures {
        out.push(OoxmlNode::Element(build_prefixed_elem(
            alloc,
            w14_prefix,
            XmlNamespace::W14,
            "ligatures",
            vec![build_w14_attr(w14_prefix, "val", lig.as_w14_str())],
            Vec::new(),
        )));
    }
    if ot.num_form != OpenTypeNumForm::Default {
        out.push(OoxmlNode::Element(build_prefixed_elem(
            alloc,
            w14_prefix,
            XmlNamespace::W14,
            "numForm",
            vec![build_w14_attr(w14_prefix, "val", ot.num_form.as_w14_str())],
            Vec::new(),
        )));
    }
    if ot.num_spacing != OpenTypeNumSpacing::Default {
        out.push(OoxmlNode::Element(build_prefixed_elem(
            alloc,
            w14_prefix,
            XmlNamespace::W14,
            "numSpacing",
            vec![build_w14_attr(
                w14_prefix,
                "val",
                ot.num_spacing.as_w14_str(),
            )],
            Vec::new(),
        )));
    }
    if ot.stylistic_sets != 0 {
        let mut set_nodes = Vec::new();
        for idx in 0..20u32 {
            if (ot.stylistic_sets & (1u32 << idx)) != 0 {
                let id_str = (idx + 1).to_string();
                set_nodes.push(OoxmlNode::Element(build_prefixed_elem(
                    alloc,
                    w14_prefix,
                    XmlNamespace::W14,
                    "styleSet",
                    vec![
                        build_w14_attr(w14_prefix, "id", &id_str),
                        build_w14_attr(w14_prefix, "val", "on"),
                    ],
                    Vec::new(),
                )));
            }
        }
        out.push(OoxmlNode::Element(build_prefixed_elem(
            alloc,
            w14_prefix,
            XmlNamespace::W14,
            "stylisticSets",
            Vec::new(),
            set_nodes,
        )));
    }
    if let Some(calt) = ot.contextual_alternates {
        out.push(OoxmlNode::Element(build_prefixed_elem(
            alloc,
            w14_prefix,
            XmlNamespace::W14,
            "cntxtAlts",
            vec![build_w14_attr(
                w14_prefix,
                "val",
                if calt { "1" } else { "0" },
            )],
            Vec::new(),
        )));
    }
    out
}

pub(super) fn format_variation_coord_val(value: f32) -> String {
    let clean = if value == 0.0 { 0.0 } else { value };
    clean.to_string()
}

pub(super) fn build_rocx_font_vars_elem(
    coords: &[FontVariationCoord],
    rocx_prefix: &str,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let rocx_ns = XmlNamespace::from_uri(ROCX_EXT_NS);
    let children: Vec<OoxmlNode> = coords
        .iter()
        .map(|coord| {
            let tag = coord.tag_str();
            let val = format_variation_coord_val(coord.value);
            OoxmlNode::Element(build_prefixed_elem(
                alloc,
                rocx_prefix,
                rocx_ns.clone(),
                "axis",
                vec![
                    OoxmlAttribute::unprefixed("tag", tag),
                    OoxmlAttribute::unprefixed("val", val),
                ],
                Vec::new(),
            ))
        })
        .collect();
    build_prefixed_elem(
        alloc,
        rocx_prefix,
        rocx_ns,
        "fontVars",
        Vec::new(),
        children,
    )
}
