//! Direct run formatting, paragraph formatting, borders, tabs, and numbering operations.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use rocx_contracts::{
    DropCapMode, DropCapSpec, EmphasisMark, FontVariationCoord, MAX_VARIATION_AXES, NodeId,
    OpenTypeFeatureSettings, OpenTypeLigatures, OpenTypeNumForm, OpenTypeNumSpacing, PartId,
    RubySpec,
};

use crate::errors::StoreRejection;
use crate::namespaces::{PrefixTag, ROCX_EXT_NS, XmlNamespace, property_order_rank};
use crate::opc::{CONTENT_TYPE_NUMBERING, REL_TYPE_NUMBERING, TargetMode};
use crate::ops::section::{remove_wml_attr, upsert_wml_attr};
use crate::ops::text::{
    InlineInsertOptions, check_inline_range_not_locked, contains_section_mark,
    delete_range_from_children, elem_utf16_len, insert_inline_nodes_at_offset, is_run_like,
    is_skipped_inline, is_transparent_inline_wrapper, paragraph_utf16_len,
    require_paragraph_editable, sdt_content_index, split_paragraph_runs_at,
    validate_inline_plain_text,
};
use crate::ops::{
    ACCEPTED_PARAGRAPH_PROPERTIES, ACCEPTED_RUN_PROPERTIES, ADDITIVE_RUN_PROPERTIES,
    AppliedOpSummary, BorderEdgeName, BorderEdgeWrite, ImpactClass, ListKind, MAX_TWIPS_SIGNED,
    OoxmlProperty, TabStopWrite, TreeDocOp, WmlBuilder, ancestor_sdt_lock, clone_subtree_fresh_ids,
    collect_subtree_ids, commit_part_to_package, find_element_indexed, find_ppr, find_rpr,
    has_revision_ancestor,
    is_ppr, is_rpr, ppr_has_revision_markup, push_unique_part, replace_element_in_part,
    sdt_own_lock_state,
    subtree_has_locked_sdt, subtree_has_revision_markup, validate_ncname, validate_non_empty_xml,
};
use crate::package::OoxmlPackage;
use crate::package_edit::{add_relationship, ensure_part};
use crate::revision_view::{paragraph_touches_revision_span, project_final_paragraph_text};
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart,
    PartIndex,
};
use crate::xml::NamespaceBinding;
use crate::xml_util::is_valid_xml_text;

const LEVEL_COUNT: u8 = 9;
const BULLET_SPECS: [(&str, &str); 3] = [
    ("\u{F0B7}", "Symbol"),
    ("o", "Courier New"),
    ("\u{F0A7}", "Wingdings"),
];
const ORDERED_FORMATS: [&str; 3] = ["decimal", "lowerLetter", "lowerRoman"];
const LEVEL_INDENT_ATTRS: [&str; 8] = [
    "left",
    "start",
    "leftChars",
    "startChars",
    "firstLine",
    "hanging",
    "firstLineChars",
    "hangingChars",
];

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

fn build_property_elem(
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

fn wrap_run_rpr(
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

fn rewrite_run_rpr(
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

struct RunLanguageSpec<'a> {
    lang: Option<Option<&'a str>>,
    east_asia: Option<Option<&'a str>>,
    bidi: Option<Option<&'a str>>,
    no_proof: Option<bool>,
}

fn validate_optional_lang_tag(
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

fn build_updated_lang_elem(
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

fn rewrite_run_language(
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

const MAX_KERNING_HALF_PT: u32 = 3276;
const W14_TYPO_LOCALS: [&str; 5] = [
    "ligatures",
    "numForm",
    "numSpacing",
    "stylisticSets",
    "cntxtAlts",
];

fn w14_or_unprefixed_attr<'a>(elem: &'a OoxmlElement, local: &str) -> Option<&'a str> {
    elem.attr(&XmlNamespace::W14, local)
        .or_else(|| elem.attr(&XmlNamespace::None, local))
}

fn rocx_or_unprefixed_attr<'a>(
    elem: &'a OoxmlElement,
    rocx_ns: &XmlNamespace,
    local: &str,
) -> Option<&'a str> {
    elem.attr(&XmlNamespace::None, local)
        .or_else(|| elem.attr(rocx_ns, local))
}

fn parse_w14_on_off(raw: Option<&str>) -> bool {
    raw.is_none_or(|v| !matches!(v.trim(), "0" | "false" | "off"))
}

fn parse_w14_stylistic_sets(elem: &OoxmlElement) -> u32 {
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

struct TypographyPrefixes {
    w14: String,
    rocx: String,
    mc: String,
}

fn find_nonempty_prefix(root: &OoxmlElement, ns: &XmlNamespace, fallback: &str) -> String {
    root.namespace_bindings()
        .iter()
        .find(|b| &b.namespace == ns && !b.prefix.is_empty())
        .map_or_else(|| fallback.to_owned(), |b| b.prefix.clone())
}

fn resolve_typography_prefixes(root: &OoxmlElement) -> TypographyPrefixes {
    TypographyPrefixes {
        w14: find_nonempty_prefix(root, &XmlNamespace::W14, "w14"),
        rocx: find_nonempty_prefix(root, &XmlNamespace::from_uri(ROCX_EXT_NS), "rocx"),
        mc: find_nonempty_prefix(root, &XmlNamespace::Mc, "mc"),
    }
}

fn build_prefixed_elem(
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

fn build_w14_attr(prefix: &str, local: &str, val: &str) -> OoxmlAttribute {
    OoxmlAttribute::new(
        XmlNamespace::W14,
        local,
        (!prefix.is_empty()).then(|| Arc::from(prefix)),
        val,
    )
}

fn build_w14_typography_elems(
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

fn format_variation_coord_val(value: f32) -> String {
    let clean = if value == 0.0 { 0.0 } else { value };
    clean.to_string()
}

fn build_rocx_font_vars_elem(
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

fn ensure_root_typography_namespaces(
    part: OoxmlPart,
    prefixes: &TypographyPrefixes,
    needs_w14: bool,
    needs_rocx: bool,
) -> OoxmlPart {
    if !needs_w14 && !needs_rocx {
        return part;
    }
    let root = &part.root;
    let mut bindings = root.namespace_bindings().to_vec();
    let mut bindings_changed = false;
    let mut ensure_binding = |prefix: &str, ns: XmlNamespace| {
        if !bindings
            .iter()
            .any(|b| b.prefix == prefix && b.namespace == ns)
        {
            bindings.push(NamespaceBinding {
                prefix: prefix.to_owned(),
                namespace: ns,
            });
            bindings_changed = true;
        }
    };
    ensure_binding(&prefixes.mc, XmlNamespace::Mc);
    if needs_w14 {
        ensure_binding(&prefixes.w14, XmlNamespace::W14);
    }
    if needs_rocx {
        ensure_binding(&prefixes.rocx, XmlNamespace::from_uri(ROCX_EXT_NS));
    }

    let mut attrs = root.attributes.to_vec();
    let existing_ignorable = attrs
        .iter()
        .position(|a| a.namespace == XmlNamespace::Mc && a.local_name.as_ref() == "Ignorable");
    let mut tokens: Vec<String> = existing_ignorable
        .map(|idx| {
            attrs[idx]
                .value
                .split_whitespace()
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let mut ignorable_changed = existing_ignorable.is_none();
    for (needed, tok) in [
        (needs_w14, prefixes.w14.as_str()),
        (needs_rocx, prefixes.rocx.as_str()),
    ] {
        if needed && !tokens.iter().any(|t| t == tok) {
            tokens.push(tok.to_owned());
            ignorable_changed = true;
        }
    }
    if !bindings_changed && !ignorable_changed {
        return part;
    }
    if ignorable_changed {
        let joined = tokens.join(" ");
        let mc_attr = OoxmlAttribute::new(
            XmlNamespace::Mc,
            "Ignorable",
            (!prefixes.mc.is_empty()).then(|| Arc::from(prefixes.mc.as_str())),
            joined,
        );
        match existing_ignorable {
            Some(idx) => attrs[idx] = mc_attr,
            None => attrs.push(mc_attr),
        }
    }
    let custom_prefix = root.meta.as_deref().and_then(|m| m.custom_prefix.clone());
    let next_root = Arc::new(OoxmlElement {
        id: root.id,
        kind: root.kind,
        prefix_tag: root.prefix_tag,
        namespace: root.namespace.clone(),
        local_name: Arc::clone(&root.local_name),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: attrs.into_boxed_slice(),
        children: root.children.clone(),
    });
    OoxmlPart {
        part_id: part.part_id,
        content_type: part.content_type,
        root: next_root,
    }
}

struct RunTypographySpec<'a> {
    opentype: Option<OpenTypeFeatureSettings>,
    variations: Option<&'a [FontVariationCoord]>,
    char_scale_pct: Option<Option<u16>>,
    kerning_min_half_pt: Option<Option<u32>>,
    prefixes: &'a TypographyPrefixes,
}

fn filter_rpr_typography_children(
    prior_children: &[OoxmlNode],
    clear_ot: bool,
    clear_vars: bool,
    clear_scale: bool,
    clear_kern: bool,
    extra_capacity: usize,
) -> Vec<OoxmlNode> {
    let rocx_ns = XmlNamespace::from_uri(ROCX_EXT_NS);
    let mut out = Vec::with_capacity(prior_children.len() + extra_capacity);
    for child in prior_children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        let drop_w14 = clear_ot
            && ce.namespace == XmlNamespace::W14
            && W14_TYPO_LOCALS.contains(&ce.local_name.as_ref());
        let drop_rocx =
            clear_vars && ce.namespace == rocx_ns && ce.local_name.as_ref() == "fontVars";
        let drop_w = clear_scale && ce.is_wml("w");
        let drop_kern = clear_kern && ce.is_wml("kern");
        if drop_w14 || drop_rocx || drop_w || drop_kern {
            continue;
        }
        out.push(child.clone());
    }
    out
}

fn rewrite_run_typography(
    run: &Arc<OoxmlElement>,
    spec: &RunTypographySpec<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let existing_rpr = find_rpr(run).map(|(_, e)| e);
    if existing_rpr.is_some_and(|r| subtree_has_revision_markup(r)) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let prior_children = existing_rpr.map_or(&[][..], |r| &r.children);
    let mut next_rpr_children = filter_rpr_typography_children(
        prior_children,
        spec.opentype.is_some(),
        spec.variations.is_some(),
        spec.char_scale_pct.is_some(),
        spec.kerning_min_half_pt.is_some(),
        8,
    );
    if let Some(Some(pct)) = spec.char_scale_pct {
        next_rpr_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "w",
            vec![builder.attr("val", pct.to_string())],
            Vec::new(),
        )));
    }
    if let Some(Some(hp)) = spec.kerning_min_half_pt {
        next_rpr_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "kern",
            vec![builder.attr("val", hp.to_string())],
            Vec::new(),
        )));
    }
    if let Some(ot) = spec.opentype {
        next_rpr_children.extend(build_w14_typography_elems(ot, &spec.prefixes.w14, alloc));
    }
    if let Some(vars) = spec.variations
        && !vars.is_empty()
    {
        next_rpr_children.push(OoxmlNode::Element(build_rocx_font_vars_elem(
            vars,
            &spec.prefixes.rocx,
            alloc,
        )));
    }
    let sorted = sort_property_children("rPr", next_rpr_children);
    Ok(wrap_run_rpr(run, existing_rpr, sorted, builder, alloc))
}

fn rewrite_runs_in_range<F>(
    children: &[OoxmlNode],
    range_start: usize,
    range_end: usize,
    rewrite_run: &mut F,
) -> Result<Vec<OoxmlNode>, StoreRejection>
where
    F: FnMut(&Arc<OoxmlElement>) -> Result<Arc<OoxmlElement>, StoreRejection>,
{
    let mut cursor = 0usize;
    let mut out = Vec::with_capacity(children.len());

    for child in children {
        let Some(ce) = child.as_element() else {
            out.push(child.clone());
            continue;
        };
        if is_ppr(ce) {
            out.push(child.clone());
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;
        cursor = c_end;

        let overlaps = len > 0 && c_start >= range_start && c_end <= range_end;
        if is_run_like(ce) && overlaps {
            out.push(OoxmlNode::Element(rewrite_run(ce)?));
        } else if (ce.kind == NodeKind::Hyperlink
            || ce.kind == NodeKind::FldSimple
            || is_transparent_inline_wrapper(ce))
            && c_start < range_end
            && c_end > range_start
        {
            let nested = rewrite_runs_in_range(
                &ce.children,
                range_start.saturating_sub(c_start),
                (range_end - c_start).min(len),
                rewrite_run,
            )?;
            out.push(OoxmlNode::Element(ce.with_children(nested)));
        } else if (ce.kind == NodeKind::ContentControl || ce.is_wml("sdt"))
            && c_start < range_end
            && c_end > range_start
            && let Some(content_idx) = sdt_content_index(ce)
            && let Some(content) = ce.children[content_idx].as_element()
        {
            let nested = rewrite_runs_in_range(
                &content.children,
                range_start.saturating_sub(c_start),
                (range_end - c_start).min(len),
                rewrite_run,
            )?;
            let mut next_sdt_children = ce.children.to_vec();
            next_sdt_children[content_idx] = OoxmlNode::Element(content.with_children(nested));
            out.push(OoxmlNode::Element(ce.with_children(next_sdt_children)));
        } else {
            out.push(child.clone());
        }
    }
    Ok(out)
}

fn apply_set_run_properties(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op_data: (NodeId, usize, usize, &[OoxmlProperty]),
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let (paragraph_id, start, end, properties) = op_data;
    if start >= end {
        return Err(StoreRejection::InvalidArgs(
            "SetRunProperties requires start < end".to_owned(),
        ));
    }
    validate_properties(
        properties,
        &ACCEPTED_RUN_PROPERTIES,
        &ADDITIVE_RUN_PROPERTIES,
    )?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(&part, index, paragraph_id, start, end, true)?;
    let builder = WmlBuilder::for_part(&part);

    let split_start = split_paragraph_runs_at(para, start, &builder, alloc)?;
    let split_both = split_paragraph_runs_at(&split_start, end, &builder, alloc)?;
    let updated_children = rewrite_runs_in_range(&split_both.children, start, end, &mut |run| {
        rewrite_run_rpr(run, properties, &builder, alloc)
    })?;
    let updated_para = split_both.with_children(updated_children);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

struct SetRunLanguageInput<'a> {
    paragraph_id: NodeId,
    start: usize,
    end: usize,
    lang: Option<&'a Option<String>>,
    east_asia: Option<&'a Option<String>>,
    bidi: Option<&'a Option<String>>,
    no_proof: Option<bool>,
}

fn apply_set_run_language(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    input: &SetRunLanguageInput<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if input.start >= input.end {
        return Err(StoreRejection::InvalidArgs(
            "SetRunLanguage requires start < end".to_owned(),
        ));
    }
    validate_optional_lang_tag("lang", input.lang.map(|o| o.as_deref()))?;
    validate_optional_lang_tag("east_asia", input.east_asia.map(|o| o.as_deref()))?;
    validate_optional_lang_tag("bidi", input.bidi.map(|o| o.as_deref()))?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(
        &part,
        index,
        input.paragraph_id,
        input.start,
        input.end,
        true,
    )?;
    let builder = WmlBuilder::for_part(&part);

    let split_start = split_paragraph_runs_at(para, input.start, &builder, alloc)?;
    let split_both = split_paragraph_runs_at(&split_start, input.end, &builder, alloc)?;
    let spec = RunLanguageSpec {
        lang: input.lang.map(|o| o.as_deref()),
        east_asia: input.east_asia.map(|o| o.as_deref()),
        bidi: input.bidi.map(|o| o.as_deref()),
        no_proof: input.no_proof,
    };
    let updated_children =
        rewrite_runs_in_range(&split_both.children, input.start, input.end, &mut |run| {
            rewrite_run_language(run, &spec, &builder, alloc)
        })?;
    let updated_para = split_both.with_children(updated_children);
    let updated_part = replace_element_in_part(&part, index, input.paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![input.paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

struct DocLanguageRewriteCtx<'a> {
    spec: RunLanguageSpec<'a>,
    builder: &'a WmlBuilder,
    alloc: &'a mut NodeIdAllocator,
    dirty_nodes: Vec<NodeId>,
}

fn is_elem_content_or_data_locked(elem: &OoxmlElement) -> bool {
    if elem.kind != NodeKind::ContentControl && !elem.is_wml("sdt") {
        return false;
    }
    let lock = sdt_own_lock_state(elem);
    lock.content_locked || lock.data_bound
}

fn rewrite_container_children_language(
    elem: &Arc<OoxmlElement>,
    in_locked_sdt: bool,
    ctx: &mut DocLanguageRewriteCtx<'_>,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    if matches!(
        elem.kind,
        NodeKind::RunProperties | NodeKind::ParagraphProperties | NodeKind::Text
    ) {
        return Ok(Arc::clone(elem));
    }
    let mut changed = false;
    let mut next_children: Vec<OoxmlNode> = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let OoxmlNode::Element(ce) = child else {
            next_children.push(child.clone());
            continue;
        };
        let next_ce = rewrite_document_language_subtree(ce, in_locked_sdt, ctx)?;
        if !Arc::ptr_eq(&next_ce, ce) {
            changed = true;
        }
        next_children.push(OoxmlNode::Element(next_ce));
    }
    if changed {
        Ok(elem.with_children(next_children))
    } else {
        Ok(Arc::clone(elem))
    }
}

fn rewrite_paragraph_language(
    para: &Arc<OoxmlElement>,
    in_locked_sdt: bool,
    ctx: &mut DocLanguageRewriteCtx<'_>,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let len = paragraph_utf16_len(para);
    let updated_para = if len > 0 {
        if paragraph_touches_revision_span(para, 0, len) {
            return Err(StoreRejection::TrackedChangesUnsupported);
        }
        if in_locked_sdt {
            return Err(StoreRejection::ContentControlLocked);
        }
        check_inline_range_not_locked(para, 0, len)?;
        let updated_children = rewrite_runs_in_range(&para.children, 0, len, &mut |run| {
            rewrite_run_language(run, &ctx.spec, ctx.builder, ctx.alloc)
        })?;
        ctx.dirty_nodes.push(para.id);
        para.with_children(updated_children)
    } else {
        Arc::clone(para)
    };
    rewrite_container_children_language(&updated_para, in_locked_sdt, ctx)
}

fn rewrite_document_language_subtree(
    elem: &Arc<OoxmlElement>,
    in_locked_sdt: bool,
    ctx: &mut DocLanguageRewriteCtx<'_>,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let locked = in_locked_sdt || is_elem_content_or_data_locked(elem);
    if elem.kind == NodeKind::Paragraph {
        return rewrite_paragraph_language(elem, locked, ctx);
    }
    rewrite_container_children_language(elem, locked, ctx)
}

fn apply_set_document_language(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    spec: RunLanguageSpec<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_optional_lang_tag("lang", spec.lang)?;
    validate_optional_lang_tag("east_asia", spec.east_asia)?;
    validate_optional_lang_tag("bidi", spec.bidi)?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let builder = WmlBuilder::for_part(&part);
    let mut ctx = DocLanguageRewriteCtx {
        spec,
        builder: &builder,
        alloc,
        dirty_nodes: Vec::new(),
    };
    let next_root = rewrite_document_language_subtree(&part.root, false, &mut ctx)?;
    if ctx.dirty_nodes.is_empty() {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::ParagraphLocal,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }
    let updated_part = OoxmlPart {
        part_id: part.part_id.clone(),
        content_type: part.content_type.clone(),
        root: next_root,
    };
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::Global,
        dirty_nodes: ctx.dirty_nodes,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

struct SetRunTypographyInput<'a> {
    paragraph_id: NodeId,
    start: usize,
    end: usize,
    opentype: Option<OpenTypeFeatureSettings>,
    variations: Option<&'a [FontVariationCoord]>,
    char_scale_pct: Option<Option<u16>>,
    kerning_min_half_pt: Option<Option<u32>>,
}

fn validate_set_run_typography(input: &SetRunTypographyInput<'_>) -> Result<(), StoreRejection> {
    if input.start >= input.end {
        return Err(StoreRejection::InvalidArgs(
            "SetRunTypography requires start < end".to_owned(),
        ));
    }
    if let Some(Some(pct)) = input.char_scale_pct
        && !(1..=600).contains(&pct)
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "character scale {pct}% must be in 1..=600"
        )));
    }
    if let Some(Some(hp)) = input.kerning_min_half_pt
        && hp > MAX_KERNING_HALF_PT
    {
        return Err(StoreRejection::InvalidArgs(format!(
            "kerning threshold {hp} half-points must be in 0..={MAX_KERNING_HALF_PT}"
        )));
    }
    if let Some(vars) = input.variations {
        if vars.len() > MAX_VARIATION_AXES {
            return Err(StoreRejection::InvalidArgs(format!(
                "variable font axis count {} exceeds MAX_VARIATION_AXES ({MAX_VARIATION_AXES})",
                vars.len()
            )));
        }
        let mut seen = BTreeSet::new();
        for coord in vars {
            FontVariationCoord::new(coord.tag, coord.value)
                .map_err(|err| StoreRejection::InvalidArgs(err.to_string()))?;
            if !seen.insert(coord.tag) {
                return Err(StoreRejection::InvalidArgs(format!(
                    "duplicate variation axis tag `{}`",
                    coord.tag_str()
                )));
            }
        }
    }
    Ok(())
}

fn apply_set_run_typography(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    input: &SetRunTypographyInput<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_set_run_typography(input)?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(
        &part,
        index,
        input.paragraph_id,
        input.start,
        input.end,
        true,
    )?;
    let builder = WmlBuilder::for_part(&part);
    let prefixes = resolve_typography_prefixes(&part.root);

    let split_start = split_paragraph_runs_at(para, input.start, &builder, alloc)?;
    let split_both = split_paragraph_runs_at(&split_start, input.end, &builder, alloc)?;
    let spec = RunTypographySpec {
        opentype: input.opentype.map(OpenTypeFeatureSettings::sanitized),
        variations: input.variations,
        char_scale_pct: input.char_scale_pct,
        kerning_min_half_pt: input.kerning_min_half_pt,
        prefixes: &prefixes,
    };
    let updated_children =
        rewrite_runs_in_range(&split_both.children, input.start, input.end, &mut |run| {
            rewrite_run_typography(run, &spec, &builder, alloc)
        })?;
    let updated_para = split_both.with_children(updated_children);
    let updated_part = replace_element_in_part(&part, index, input.paragraph_id, updated_para)?;
    let needs_w14 = spec.opentype.is_some_and(|ot| !ot.is_default());
    let needs_rocx = spec.variations.is_some_and(|v| !v.is_empty());
    let final_part =
        ensure_root_typography_namespaces(updated_part, &prefixes, needs_w14, needs_rocx);
    commit_part_to_package(pkg, index, final_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![input.paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn rewrite_run_emphasis_mark(
    run: &Arc<OoxmlElement>,
    mark: EmphasisMark,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let existing_rpr = find_rpr(run).map(|(_, e)| e);
    if existing_rpr.is_some_and(|r| subtree_has_revision_markup(r)) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let prior_children = existing_rpr.map_or(&[][..], |r| &r.children);
    let mut next: Vec<OoxmlNode> = prior_children
        .iter()
        .filter(|c| !c.as_element().is_some_and(|e| e.is_wml("em")))
        .cloned()
        .collect();
    if mark != EmphasisMark::None {
        next.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "em",
            vec![builder.attr("val", mark.as_wml())],
            Vec::new(),
        )));
    }
    let sorted = sort_property_children("rPr", next);
    Ok(wrap_run_rpr(run, existing_rpr, sorted, builder, alloc))
}

fn apply_set_emphasis_mark(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    (paragraph_id, start, end, mark): (NodeId, usize, usize, EmphasisMark),
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if start >= end {
        return Err(StoreRejection::InvalidArgs(
            "SetEmphasisMark requires start < end".to_owned(),
        ));
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(&part, index, paragraph_id, start, end, true)?;
    let builder = WmlBuilder::for_part(&part);
    let split_start = split_paragraph_runs_at(para, start, &builder, alloc)?;
    let split_both = split_paragraph_runs_at(&split_start, end, &builder, alloc)?;
    let updated_children = rewrite_runs_in_range(&split_both.children, start, end, &mut |run| {
        rewrite_run_emphasis_mark(run, mark, &builder, alloc)
    })?;
    let updated_para = split_both.with_children(updated_children);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn validate_ruby_spec(spec: &RubySpec) -> Result<(), StoreRejection> {
    validate_inline_plain_text("ruby rt_text", &spec.rt_text)?;
    if spec.rt_text.is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "ruby rt_text cannot be empty".to_owned(),
        ));
    }
    if let Some(ref base) = spec.base_text {
        validate_inline_plain_text("ruby base_text", base)?;
        if base.is_empty() {
            return Err(StoreRejection::InvalidArgs(
                "ruby base_text cannot be empty when provided".to_owned(),
            ));
        }
    }
    if spec.hps == 0 || spec.hps > 3276 || spec.hps_base_text == 0 || spec.hps_base_text > 3276 {
        return Err(StoreRejection::InvalidArgs(
            "ruby hps/hps_base_text must be in 1..=3276 half-points".to_owned(),
        ));
    }
    if spec.hps_raise > 3276 {
        return Err(StoreRejection::InvalidArgs(
            "ruby hps_raise must be in 0..=3276 half-points".to_owned(),
        ));
    }
    validate_non_empty_xml("ruby lid", &spec.lid)?;
    Ok(())
}

fn build_ruby_pr_elem(
    spec: &RubySpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mk = |name: &str, val: &str, alloc: &mut NodeIdAllocator| {
        OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            name,
            vec![builder.attr("val", val)],
            Vec::new(),
        ))
    };
    let hps_s = spec.hps.to_string();
    let raise_s = spec.hps_raise.to_string();
    let base_s = spec.hps_base_text.to_string();
    let children = vec![
        mk("rubyAlign", spec.align.as_wml(), alloc),
        mk("hps", &hps_s, alloc),
        mk("hpsRaise", &raise_s, alloc),
        mk("hpsBaseText", &base_s, alloc),
        mk("lid", &spec.lid, alloc),
    ];
    builder.elem(
        alloc.alloc(),
        NodeKind::RubyProperties,
        "rubyPr",
        Vec::new(),
        children,
    )
}

fn build_ruby_content_run(
    text: &str,
    size_hp: u16,
    template_rpr: Option<&Arc<OoxmlElement>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut rpr_children: Vec<OoxmlNode> = template_rpr
        .map(|r| {
            r.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| !e.is_wml("sz") && !e.is_wml("szCs"))
                .map(|e| OoxmlNode::Element(clone_subtree_fresh_ids(e, alloc)))
                .collect()
        })
        .unwrap_or_default();
    let hp_str = size_hp.to_string();
    rpr_children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "sz",
        vec![builder.attr("val", hp_str.as_str())],
        Vec::new(),
    )));
    rpr_children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "szCs",
        vec![builder.attr("val", hp_str.as_str())],
        Vec::new(),
    )));
    let sorted_rpr = sort_property_children("rPr", rpr_children);
    let rpr = builder.elem(
        alloc.alloc(),
        NodeKind::RunProperties,
        "rPr",
        Vec::new(),
        sorted_rpr,
    );
    let t_elem = builder.text_elem(alloc, text);
    builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(rpr), OoxmlNode::Element(t_elem)],
    )
}

fn build_ruby_elem(
    spec: &RubySpec,
    base_text: &str,
    template_rpr: Option<&Arc<OoxmlElement>>,
    existing_base: Option<Arc<OoxmlElement>>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let ruby_pr = build_ruby_pr_elem(spec, builder, alloc);
    let rt_run = build_ruby_content_run(&spec.rt_text, spec.hps, template_rpr, builder, alloc);
    let rt = builder.elem(
        alloc.alloc(),
        NodeKind::RubyText,
        "rt",
        Vec::new(),
        vec![OoxmlNode::Element(rt_run)],
    );
    let ruby_base = existing_base.unwrap_or_else(|| {
        let base_run =
            build_ruby_content_run(base_text, spec.hps_base_text, template_rpr, builder, alloc);
        builder.elem(
            alloc.alloc(),
            NodeKind::RubyBase,
            "rubyBase",
            Vec::new(),
            vec![OoxmlNode::Element(base_run)],
        )
    });
    builder.elem(
        alloc.alloc(),
        NodeKind::Ruby,
        "ruby",
        Vec::new(),
        vec![
            OoxmlNode::Element(ruby_pr),
            OoxmlNode::Element(rt),
            OoxmlNode::Element(ruby_base),
        ],
    )
}

fn find_first_rpr_in_range(
    children: &[OoxmlNode],
    start: usize,
    end: usize,
) -> Option<Arc<OoxmlElement>> {
    let mut cursor = 0usize;
    for child in children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if is_skipped_inline(ce) {
            continue;
        }
        let len = elem_utf16_len(ce);
        let c_start = cursor;
        let c_end = cursor + len;
        cursor = c_end;
        if c_end <= start || c_start >= end {
            continue;
        }
        if is_run_like(ce) {
            return find_rpr(ce).map(|(_, r)| Arc::clone(r));
        }
        if let Some(found) =
            find_first_rpr_in_range(&ce.children, start.saturating_sub(c_start), end - c_start)
        {
            return Some(found);
        }
    }
    None
}

fn slice_utf16_plain_text(full: &str, start: usize, end: usize) -> Result<String, StoreRejection> {
    if start == end {
        return Ok(String::new());
    }
    let mut cur = 0usize;
    let mut b_start = None;
    let mut b_end = None;
    for (idx, ch) in full.char_indices() {
        if cur == start {
            b_start = Some(idx);
        }
        cur += ch.len_utf16();
        if cur == end {
            b_end = Some(idx + ch.len_utf8());
            break;
        }
    }
    match (b_start, b_end) {
        (Some(s), Some(e)) => Ok(full[s..e].to_owned()),
        _ => Err(StoreRejection::OutOfBounds),
    }
}

fn apply_insert_ruby(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    (paragraph_id, start, end, spec): (NodeId, usize, usize, &RubySpec),
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if start > end {
        return Err(StoreRejection::InvalidArgs(
            "InsertRuby requires start <= end".to_owned(),
        ));
    }
    validate_ruby_spec(spec)?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_editable(&part, index, paragraph_id, start, end, true)?;
    let builder = WmlBuilder::for_part(&part);

    let base_text = match &spec.base_text {
        Some(explicit) => explicit.clone(),
        None => {
            if start == end {
                return Err(StoreRejection::InvalidArgs(
                    "InsertRuby at collapsed caret requires base_text".to_owned(),
                ));
            }
            let full = project_final_paragraph_text(para);
            let sliced = slice_utf16_plain_text(&full, start, end)?;
            if sliced.is_empty() || sliced.contains('\u{FFFC}') {
                return Err(StoreRejection::InvalidArgs(
                    "InsertRuby selected range must contain plain text".to_owned(),
                ));
            }
            sliced
        }
    };

    let template_rpr = if start < end {
        find_first_rpr_in_range(&para.children, start, end)
    } else {
        None
    };
    let ruby_elem = build_ruby_elem(spec, &base_text, template_rpr.as_ref(), None, &builder, alloc);
    let ruby_id = ruby_elem.id;
    let wrapper_run = builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(ruby_elem)],
    );

    let base_children = if start < end {
        delete_range_from_children(&para.children, start, end, &builder, alloc)?
    } else {
        para.children.to_vec()
    };
    let temp_para = para.with_children(base_children);
    let updated_para = insert_inline_nodes_at_offset(
        &temp_para,
        start,
        vec![OoxmlNode::Element(wrapper_run)],
        InlineInsertOptions {
            allow_inside_hyperlink: true,
            allow_inside_sdt: true,
        },
        &builder,
        alloc,
    )?;
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: vec![ruby_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn rebuild_matched_ruby(
    elem: &OoxmlElement,
    spec: &RubySpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let existing_base = elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::RubyBase || c.is_wml("rubyBase"))
        .cloned();
    let template_rpr = existing_base
        .as_ref()
        .and_then(|b| {
            b.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| is_run_like(c))
        })
        .and_then(|r| find_rpr(r).map(|(_, rp)| Arc::clone(rp)));
    if let Some(ref new_base) = spec.base_text {
        let built = build_ruby_elem(
            spec,
            new_base,
            template_rpr.as_ref(),
            None,
            builder,
            alloc,
        );
        return Ok(elem.with_children(built.children.to_vec()));
    }
    let keep_base = existing_base.ok_or(StoreRejection::InvalidOperation(
        "existing w:ruby missing w:rubyBase".to_owned(),
    ))?;
    let built = build_ruby_elem(
        spec,
        "",
        template_rpr.as_ref(),
        Some(keep_base),
        builder,
        alloc,
    );
    Ok(elem.with_children(built.children.to_vec()))
}

fn update_ruby_in_nodes(
    nodes: &[OoxmlNode],
    ruby_node_id: NodeId,
    spec: &RubySpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(Vec<OoxmlNode>, bool), StoreRejection> {
    let mut out = Vec::with_capacity(nodes.len());
    let mut found = false;
    for node in nodes {
        let Some(elem) = node.as_element() else {
            out.push(node.clone());
            continue;
        };
        if elem.id == ruby_node_id && (elem.kind == NodeKind::Ruby || elem.is_wml("ruby")) {
            let updated = rebuild_matched_ruby(elem, spec, builder, alloc)?;
            out.push(OoxmlNode::Element(updated));
            found = true;
        } else if !found && !elem.children.is_empty() {
            let (next_ch, child_found) =
                update_ruby_in_nodes(&elem.children, ruby_node_id, spec, builder, alloc)?;
            found = child_found;
            out.push(OoxmlNode::Element(if child_found {
                elem.with_children(next_ch)
            } else {
                Arc::clone(elem)
            }));
        } else {
            out.push(node.clone());
        }
    }
    Ok((out, found))
}

fn apply_update_ruby(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    ruby_node_id: NodeId,
    spec: &RubySpec,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_ruby_spec(spec)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para_len = {
        let p = find_element_indexed(&part, index, paragraph_id)
            .ok_or(StoreRejection::NodeNotFound)?;
        paragraph_utf16_len(p)
    };
    let para = require_paragraph_editable(&part, index, paragraph_id, 0, para_len, true)?;
    let builder = WmlBuilder::for_part(&part);
    let (next_children, found) =
        update_ruby_in_nodes(&para.children, ruby_node_id, spec, &builder, alloc)?;
    if !found {
        return Err(StoreRejection::NodeNotFound);
    }
    let updated_para = para.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn unwrap_ruby_in_run(
    run: &Arc<OoxmlElement>,
    ruby_idx: usize,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Vec<OoxmlNode> {
    let ruby_elem = run.children[ruby_idx].as_element().expect("ruby");
    let base_nodes: Vec<OoxmlNode> = ruby_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::RubyBase || c.is_wml("rubyBase"))
        .map(|b| b.children.to_vec())
        .unwrap_or_default();
    let left: Vec<OoxmlNode> = run.children[..ruby_idx].to_vec();
    let has_left = left.iter().any(|c| c.as_element().is_some_and(|e| !is_rpr(e)));
    let right = &run.children[ruby_idx + 1..];
    let has_right = right
        .iter()
        .any(|c| c.as_element().is_some_and(|e| !is_rpr(e)));
    if !has_left && !has_right {
        return base_nodes;
    }
    let mut unwrapped = Vec::new();
    if has_left {
        unwrapped.push(OoxmlNode::Element(run.with_children(left)));
    }
    unwrapped.extend(base_nodes);
    if has_right {
        let mut r_ch = Vec::new();
        if let Some((_, rp)) = find_rpr(run) {
            if has_left {
                let cloned_rp = clone_subtree_fresh_ids(rp, alloc);
                collect_subtree_ids(&cloned_rp, created);
                r_ch.push(OoxmlNode::Element(cloned_rp));
            } else {
                r_ch.push(OoxmlNode::Element(Arc::clone(rp)));
            }
        }
        r_ch.extend(
            right
                .iter()
                .filter(|c| !c.as_element().is_some_and(|e| is_rpr(e)))
                .cloned(),
        );
        let right_run = if has_left {
            let new_id = alloc.alloc();
            created.push(new_id);
            Arc::new(OoxmlElement {
                id: new_id,
                kind: run.kind,
                prefix_tag: run.prefix_tag,
                namespace: run.namespace.clone(),
                local_name: Arc::clone(&run.local_name),
                meta: run.meta.clone(),
                attributes: run.attributes.clone(),
                children: r_ch.into_boxed_slice(),
            })
        } else {
            run.with_children(r_ch)
        };
        unwrapped.push(OoxmlNode::Element(right_run));
    }
    unwrapped
}

fn remove_ruby_from_nodes(
    nodes: &[OoxmlNode],
    ruby_node_id: NodeId,
    alloc: &mut NodeIdAllocator,
    created: &mut Vec<NodeId>,
) -> Result<(Vec<OoxmlNode>, bool), StoreRejection> {
    let mut out = Vec::with_capacity(nodes.len());
    let mut found = false;
    for node in nodes {
        let Some(elem) = node.as_element() else {
            out.push(node.clone());
            continue;
        };
        if !found
            && is_run_like(elem)
            && let Some(ruby_idx) = elem.children.iter().position(|c| {
                c.as_element()
                    .is_some_and(|e| e.id == ruby_node_id && (e.kind == NodeKind::Ruby || e.is_wml("ruby")))
            })
        {
            out.extend(unwrap_ruby_in_run(elem, ruby_idx, alloc, created));
            found = true;
            continue;
        }
        if !found && !elem.children.is_empty() {
            let (next_ch, child_found) =
                remove_ruby_from_nodes(&elem.children, ruby_node_id, alloc, created)?;
            found = child_found;
            out.push(OoxmlNode::Element(if child_found {
                elem.with_children(next_ch)
            } else {
                Arc::clone(elem)
            }));
        } else {
            out.push(node.clone());
        }
    }
    Ok((out, found))
}

fn apply_remove_ruby(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    ruby_node_id: NodeId,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para_len = {
        let p = find_element_indexed(&part, index, paragraph_id)
            .ok_or(StoreRejection::NodeNotFound)?;
        paragraph_utf16_len(p)
    };
    let para = require_paragraph_editable(&part, index, paragraph_id, 0, para_len, true)?;
    let mut created = Vec::new();
    let (next_children, found) =
        remove_ruby_from_nodes(&para.children, ruby_node_id, alloc, &mut created)?;
    if !found {
        return Err(StoreRejection::NodeNotFound);
    }
    let updated_para = para.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: created,
        deleted_nodes: vec![ruby_node_id],
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn update_paragraph_with_ppr_children(
    para: &Arc<OoxmlElement>,
    next_ppr_children: Vec<OoxmlNode>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let existing_ppr = find_ppr(para).map(|(_, e)| e);
    let mut next_para_children = Vec::with_capacity(para.children.len() + 1);
    if !next_ppr_children.is_empty() {
        let sorted = sort_property_children("pPr", next_ppr_children);
        let new_ppr = match existing_ppr {
            Some(prev) => prev.with_children(sorted),
            None => builder.elem(
                alloc.alloc(),
                NodeKind::ParagraphProperties,
                "pPr",
                Vec::new(),
                sorted,
            ),
        };
        next_para_children.push(OoxmlNode::Element(new_ppr));
    }
    for child in &para.children {
        if child.as_element().is_some_and(|e| is_ppr(e)) {
            continue;
        }
        next_para_children.push(child.clone());
    }
    para.with_children(next_para_children)
}

fn require_paragraph_for_ppr<'a>(
    part: &'a OoxmlPart,
    index: &PartIndex,
    paragraph_id: NodeId,
) -> Result<&'a Arc<OoxmlElement>, StoreRejection> {
    let para =
        find_element_indexed(part, index, paragraph_id).ok_or(StoreRejection::NodeNotFound)?;
    if para.kind != NodeKind::Paragraph {
        return Err(StoreRejection::InvalidOperation(
            "target node is not a paragraph".to_owned(),
        ));
    }
    if ppr_has_revision_markup(para) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(part, index, paragraph_id);
    if lock.content_locked {
        return Err(StoreRejection::ContentControlLocked);
    }
    Ok(para)
}

fn apply_ppr_boolean_override(
    pkg: &OoxmlPackage,
    next_ppr_children: &mut Vec<OoxmlNode>,
    local_name: &str,
    override_val: Option<bool>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    let Some(suppress) = override_val else {
        return;
    };
    next_ppr_children.retain(|n| n.as_element().is_none_or(|e| !e.is_wml(local_name)));
    if suppress {
        next_ppr_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            local_name,
            Vec::new(),
            Vec::new(),
        )));
        return;
    }
    let p_style_id = next_ppr_children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pStyle"))
        .and_then(|e| e.wml_attr("val"));
    if crate::styles::model::style_inherited_ppr_flag(pkg, p_style_id, local_name) {
        next_ppr_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            local_name,
            vec![builder.attr("val", "0")],
            Vec::new(),
        )));
    }
}

pub(crate) fn apply_suppress_line_numbers_override(
    pkg: &OoxmlPackage,
    next_ppr_children: &mut Vec<OoxmlNode>,
    suppress_line_numbers: Option<bool>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    apply_ppr_boolean_override(
        pkg,
        next_ppr_children,
        "suppressLineNumbers",
        suppress_line_numbers,
        builder,
        alloc,
    );
}

pub(crate) fn apply_suppress_auto_hyphens_override(
    pkg: &OoxmlPackage,
    next_ppr_children: &mut Vec<OoxmlNode>,
    suppress_auto_hyphens: Option<bool>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) {
    apply_ppr_boolean_override(
        pkg,
        next_ppr_children,
        "suppressAutoHyphens",
        suppress_auto_hyphens,
        builder,
        alloc,
    );
}

struct SetParagraphPropsInput<'a> {
    paragraph_id: NodeId,
    properties: &'a [OoxmlProperty],
    suppress_line_numbers: Option<bool>,
    suppress_auto_hyphens: Option<bool>,
}

fn apply_set_paragraph_properties(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    input: &SetParagraphPropsInput<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_properties(input.properties, &ACCEPTED_PARAGRAPH_PROPERTIES, &[])?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_for_ppr(&part, index, input.paragraph_id)?;
    let builder = WmlBuilder::for_part(&part);

    let prior = find_ppr(para).map_or(&[][..], |(_, p)| &p.children);
    let mut next_ppr_children = merged_property_children(
        "pPr",
        prior,
        input.properties,
        &ACCEPTED_PARAGRAPH_PROPERTIES,
        &[],
        &builder,
        alloc,
    );
    apply_suppress_line_numbers_override(
        pkg,
        &mut next_ppr_children,
        input.suppress_line_numbers,
        &builder,
        alloc,
    );
    apply_suppress_auto_hyphens_override(
        pkg,
        &mut next_ppr_children,
        input.suppress_auto_hyphens,
        &builder,
        alloc,
    );
    let updated_para = update_paragraph_with_ppr_children(para, next_ppr_children, &builder, alloc);
    let updated_part = replace_element_in_part(&part, index, input.paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![input.paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn apply_set_paragraph_mark_properties(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    properties: &[OoxmlProperty],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_properties(
        properties,
        &ACCEPTED_RUN_PROPERTIES,
        &ADDITIVE_RUN_PROPERTIES,
    )?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_for_ppr(&part, index, paragraph_id)?;
    let builder = WmlBuilder::for_part(&part);

    let ppr_children = find_ppr(para).map_or(&[][..], |(_, p)| &p.children);
    let existing_mark_rpr = ppr_children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| is_rpr(e));
    let prior_rpr = existing_mark_rpr.map_or(&[][..], |r| &r.children);
    let next_rpr_children = merged_property_children(
        "rPr",
        prior_rpr,
        properties,
        &ACCEPTED_RUN_PROPERTIES,
        &ADDITIVE_RUN_PROPERTIES,
        &builder,
        alloc,
    );

    let mut next_ppr_children: Vec<OoxmlNode> = ppr_children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !is_rpr(e)))
        .cloned()
        .collect();
    if !next_rpr_children.is_empty() {
        let new_rpr = match existing_mark_rpr {
            Some(prev) => prev.with_children(next_rpr_children),
            None => builder.elem(
                alloc.alloc(),
                NodeKind::RunProperties,
                "rPr",
                Vec::new(),
                next_rpr_children,
            ),
        };
        next_ppr_children.push(OoxmlNode::Element(new_rpr));
    }

    let updated_para = update_paragraph_with_ppr_children(para, next_ppr_children, &builder, alloc);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn apply_clear_paragraph_mark_typography(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_for_ppr(&part, index, paragraph_id)?;
    let builder = WmlBuilder::for_part(&part);

    let ppr_children = find_ppr(para).map_or(&[][..], |(_, p)| &p.children);
    let Some(existing_mark_rpr) = ppr_children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| is_rpr(e))
    else {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::ParagraphLocal,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    };
    let next_rpr_children =
        filter_rpr_typography_children(&existing_mark_rpr.children, true, true, true, true, 0);
    if next_rpr_children.len() == existing_mark_rpr.children.len() {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::ParagraphLocal,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }

    let mut next_ppr_children: Vec<OoxmlNode> = ppr_children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !is_rpr(e)))
        .cloned()
        .collect();
    if !next_rpr_children.is_empty() {
        let sorted = sort_property_children("rPr", next_rpr_children);
        next_ppr_children.push(OoxmlNode::Element(existing_mark_rpr.with_children(sorted)));
    }
    let updated_para = update_paragraph_with_ppr_children(para, next_ppr_children, &builder, alloc);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn validate_tab_stops(stops: &[TabStopWrite]) -> Result<(), StoreRejection> {
    for stop in stops {
        if !(-MAX_TWIPS_SIGNED..=MAX_TWIPS_SIGNED).contains(&stop.position_twips) {
            return Err(StoreRejection::InvalidArgs(format!(
                "tab stop position {} out of bounds",
                stop.position_twips
            )));
        }
    }
    Ok(())
}

pub(crate) fn build_tabs_container(
    stops: &[TabStopWrite],
    in_force_positions: &[i32],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let mut tab_children = Vec::with_capacity(stops.len() + in_force_positions.len());
    let mut authored_positions = HashSet::with_capacity(stops.len());

    for &pos in in_force_positions {
        if !stops.iter().any(|s| s.position_twips == pos) && authored_positions.insert(pos) {
            tab_children.push(OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "tab",
                vec![
                    builder.attr("val", "clear"),
                    builder.attr("pos", pos.to_string()),
                ],
                Vec::new(),
            )));
        }
    }
    for stop in stops {
        let mut attrs = vec![builder.attr("val", stop.alignment.as_wml_str())];
        if stop.leader != crate::ops::TabLeader::None {
            attrs.push(builder.attr("leader", stop.leader.as_wml_str()));
        }
        attrs.push(builder.attr("pos", stop.position_twips.to_string()));
        tab_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "tab",
            attrs,
            Vec::new(),
        )));
    }
    (!tab_children.is_empty())
        .then(|| builder.generic_wml(alloc.alloc(), "tabs", Vec::new(), tab_children))
}

fn apply_set_paragraph_tab_stops(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    stops: &[TabStopWrite],
    in_force_positions: &[i32],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_tab_stops(stops)?;
    for &pos in in_force_positions {
        if !(-MAX_TWIPS_SIGNED..=MAX_TWIPS_SIGNED).contains(&pos) {
            return Err(StoreRejection::InvalidArgs(format!(
                "in-force tab position {pos} out of bounds"
            )));
        }
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_for_ppr(&part, index, paragraph_id)?;
    let builder = WmlBuilder::for_part(&part);

    let ppr_children = find_ppr(para).map_or(&[][..], |(_, p)| &p.children);
    let mut next_ppr_children: Vec<OoxmlNode> = ppr_children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("tabs")))
        .cloned()
        .collect();
    if let Some(tabs_elem) = build_tabs_container(stops, in_force_positions, &builder, alloc) {
        next_ppr_children.push(OoxmlNode::Element(tabs_elem));
    }

    let updated_para = update_paragraph_with_ppr_children(para, next_ppr_children, &builder, alloc);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) struct BorderAttrsInput<'a> {
    pub local_name: &'a str,
    pub val: &'a str,
    pub size_eighths_pt: Option<u32>,
    pub space_pt: Option<u32>,
    pub color: Option<&'a str>,
    pub theme_color: Option<&'a str>,
    pub theme_tint: Option<&'a str>,
    pub theme_shade: Option<&'a str>,
    pub shadow: Option<bool>,
    pub frame: Option<bool>,
}

pub(crate) fn validate_border_attrs(input: &BorderAttrsInput<'_>) -> Result<(), StoreRejection> {
    validate_non_empty_xml("border val", input.val)?;
    if input.size_eighths_pt.is_some_and(|sz| sz > 255) {
        return Err(StoreRejection::InvalidArgs(
            "border size_eighths_pt cannot exceed 255".to_owned(),
        ));
    }
    if input.space_pt.is_some_and(|sp| sp > 31) {
        return Err(StoreRejection::InvalidArgs(
            "border space_pt cannot exceed 31".to_owned(),
        ));
    }
    for opt in [
        input.color,
        input.theme_color,
        input.theme_tint,
        input.theme_shade,
    ]
    .into_iter()
    .flatten()
    {
        validate_non_empty_xml("border attribute", opt)?;
    }
    Ok(())
}

pub(crate) fn build_border_elem(
    input: &BorderAttrsInput<'_>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut attrs = vec![builder.attr("val", input.val)];
    if let Some(sz) = input.size_eighths_pt {
        attrs.push(builder.attr("sz", sz.to_string()));
    }
    if let Some(space) = input.space_pt {
        attrs.push(builder.attr("space", space.to_string()));
    }
    if let Some(color) = input.color {
        attrs.push(builder.attr("color", color));
    }
    if let Some(tc) = input.theme_color {
        attrs.push(builder.attr("themeColor", tc));
    }
    if let Some(tt) = input.theme_tint {
        attrs.push(builder.attr("themeTint", tt));
    }
    if let Some(ts) = input.theme_shade {
        attrs.push(builder.attr("themeShade", ts));
    }
    if let Some(shadow) = input.shadow {
        attrs.push(builder.attr("shadow", if shadow { "1" } else { "0" }));
    }
    if let Some(frame) = input.frame {
        attrs.push(builder.attr("frame", if frame { "1" } else { "0" }));
    }
    builder.generic_wml(alloc.alloc(), input.local_name, attrs, Vec::new())
}

pub(crate) fn border_write_as_input(edge: &BorderEdgeWrite) -> BorderAttrsInput<'_> {
    BorderAttrsInput {
        local_name: edge.edge.as_wml_local(),
        val: edge.val.as_str(),
        size_eighths_pt: edge.size_eighths_pt,
        space_pt: edge.space_pt,
        color: edge.color.as_deref(),
        theme_color: edge.theme_color.as_deref(),
        theme_tint: edge.theme_tint.as_deref(),
        theme_shade: edge.theme_shade.as_deref(),
        shadow: edge.shadow,
        frame: edge.frame,
    }
}

fn validate_border_edge(edge: &BorderEdgeWrite) -> Result<(), StoreRejection> {
    validate_border_attrs(&border_write_as_input(edge))
}

fn build_border_edge_elem(
    edge: &BorderEdgeWrite,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    build_border_elem(&border_write_as_input(edge), builder, alloc)
}

pub(crate) fn validate_paragraph_borders(edges: &[BorderEdgeWrite]) -> Result<(), StoreRejection> {
    let mut seen = HashSet::with_capacity(edges.len());
    for edge in edges {
        if !seen.insert(edge.edge) {
            return Err(StoreRejection::InvalidArgs(format!(
                "duplicate border edge {:?}",
                edge.edge
            )));
        }
        validate_border_edge(edge)?;
    }
    Ok(())
}

pub(crate) fn build_paragraph_borders_container(
    edges: &[BorderEdgeWrite],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut border_children = Vec::with_capacity(edges.len());
    for edge_name in BorderEdgeName::ALL {
        if let Some(spec) = edges.iter().find(|e| e.edge == edge_name) {
            border_children.push(OoxmlNode::Element(build_border_edge_elem(
                spec, builder, alloc,
            )));
        }
    }
    builder.generic_wml(alloc.alloc(), "pBdr", Vec::new(), border_children)
}

fn apply_set_paragraph_borders(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    edges: &[BorderEdgeWrite],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_paragraph_borders(edges)?;

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_for_ppr(&part, index, paragraph_id)?;
    let builder = WmlBuilder::for_part(&part);

    let ppr_children = find_ppr(para).map_or(&[][..], |(_, p)| &p.children);
    let mut next_ppr_children: Vec<OoxmlNode> = ppr_children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("pBdr")))
        .cloned()
        .collect();

    if !edges.is_empty() {
        let pbdr = build_paragraph_borders_container(edges, &builder, alloc);
        next_ppr_children.push(OoxmlNode::Element(pbdr));
    }

    let updated_para = update_paragraph_with_ppr_children(para, next_ppr_children, &builder, alloc);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn build_num_pr(
    ilvl: u8,
    num_id: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let ilvl_elem = builder.generic_wml(
        alloc.alloc(),
        "ilvl",
        vec![builder.attr("val", ilvl.to_string())],
        Vec::new(),
    );
    let num_id_elem = builder.generic_wml(
        alloc.alloc(),
        "numId",
        vec![builder.attr("val", num_id)],
        Vec::new(),
    );
    builder.generic_wml(
        alloc.alloc(),
        "numPr",
        Vec::new(),
        vec![
            OoxmlNode::Element(ilvl_elem),
            OoxmlNode::Element(num_id_elem),
        ],
    )
}

fn strip_level_indent_attrs(
    ind: &OoxmlElement,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    let kept: Vec<OoxmlAttribute> = ind
        .attributes
        .iter()
        .filter(|a| {
            !(a.namespace == XmlNamespace::Wml
                && LEVEL_INDENT_ATTRS.contains(&a.local_name.as_ref()))
        })
        .cloned()
        .collect();
    if kept.is_empty() && ind.children.is_empty() {
        return None;
    }
    Some(Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: ind.kind,
        prefix_tag: ind.prefix_tag,
        namespace: ind.namespace.clone(),
        local_name: Arc::clone(&ind.local_name),
        meta: ind.meta.clone(),
        attributes: kept.into_boxed_slice(),
        children: ind.children.clone(),
    }))
}

fn apply_set_list_level(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    level: u8,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if level >= LEVEL_COUNT {
        return Err(StoreRejection::InvalidArgs(format!(
            "list level {level} must be 0..=8"
        )));
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_for_ppr(&part, index, paragraph_id)?;
    let ppr_children = find_ppr(para).map_or(&[][..], |(_, p)| &p.children);
    let existing_num_pr = ppr_children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("numPr"))
        .ok_or_else(|| {
            StoreRejection::InvalidOperation("paragraph does not carry w:numPr".to_owned())
        })?;
    let existing_num_id = existing_num_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("numId"))
        .and_then(|e| e.wml_attr("val"))
        .ok_or_else(|| StoreRejection::InvalidOperation("w:numPr is missing w:numId".to_owned()))?;
    let prev_ilvl = existing_num_pr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("ilvl"))
        .and_then(|e| e.wml_attr("val"));
    let level_changed = prev_ilvl != Some(level.to_string().as_str());

    let builder = WmlBuilder::for_part(&part);
    let mut num_pr_children = vec![
        OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "ilvl",
            vec![builder.attr("val", level.to_string())],
            Vec::new(),
        )),
        OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "numId",
            vec![builder.attr("val", existing_num_id)],
            Vec::new(),
        )),
    ];
    for child in &existing_num_pr.children {
        if let Some(ce) = child.as_element()
            && !ce.is_wml("ilvl")
            && !ce.is_wml("numId")
        {
            num_pr_children.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)));
        }
    }
    let next_num_pr = builder.generic_wml(alloc.alloc(), "numPr", Vec::new(), num_pr_children);

    let mut next_ppr_children = Vec::with_capacity(ppr_children.len());
    for child in ppr_children {
        let Some(ce) = child.as_element() else {
            next_ppr_children.push(child.clone());
            continue;
        };
        if ce.is_wml("numPr") {
            next_ppr_children.push(OoxmlNode::Element(Arc::clone(&next_num_pr)));
        } else if level_changed && ce.is_wml("ind") {
            if let Some(stripped) = strip_level_indent_attrs(ce, alloc) {
                next_ppr_children.push(OoxmlNode::Element(stripped));
            }
        } else {
            next_ppr_children.push(child.clone());
        }
    }

    let updated_para = update_paragraph_with_ppr_children(para, next_ppr_children, &builder, alloc);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::ParagraphLocal,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

fn empty_numbering_part() -> OoxmlPart {
    let mut alloc = NodeIdAllocator::new();
    let root = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("numbering"),
        meta: ElementMeta::from_parts(
            None,
            Arc::from(vec![NamespaceBinding {
                prefix: "w".to_owned(),
                namespace: XmlNamespace::Wml,
            }]),
        ),
        attributes: Box::new([]),
        children: Box::new([]),
    });
    OoxmlPart {
        part_id: PartId::new("word/numbering.xml").expect("valid numbering part id"),
        content_type: CONTENT_TYPE_NUMBERING.to_owned(),
        root,
    }
}

fn build_numbering_level(
    lvl: u8,
    kind: ListKind,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let left_twips = 720 * (i32::from(lvl) + 1);
    let mut children = Vec::with_capacity(6);

    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "start",
        vec![builder.attr("val", "1")],
        Vec::new(),
    )));

    let (num_fmt, lvl_text, bullet_font) = match kind {
        ListKind::Bullet => {
            let (glyph, font) = BULLET_SPECS[usize::from(lvl) % BULLET_SPECS.len()];
            ("bullet", glyph.to_owned(), Some(font))
        }
        ListKind::Ordered => {
            let fmt = ORDERED_FORMATS[usize::from(lvl) % ORDERED_FORMATS.len()];
            (fmt, format!("%{}.", lvl + 1), None)
        }
    };

    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "numFmt",
        vec![builder.attr("val", num_fmt)],
        Vec::new(),
    )));
    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "lvlText",
        vec![builder.attr("val", lvl_text)],
        Vec::new(),
    )));
    children.push(OoxmlNode::Element(builder.generic_wml(
        alloc.alloc(),
        "lvlJc",
        vec![builder.attr("val", "left")],
        Vec::new(),
    )));

    let ind = builder.generic_wml(
        alloc.alloc(),
        "ind",
        vec![
            builder.attr("left", left_twips.to_string()),
            builder.attr("hanging", "360"),
        ],
        Vec::new(),
    );
    children.push(OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        vec![OoxmlNode::Element(ind)],
    )));

    if let Some(font) = bullet_font {
        let rfonts = builder.generic_wml(
            alloc.alloc(),
            "rFonts",
            vec![
                builder.attr("ascii", font),
                builder.attr("hAnsi", font),
                builder.attr("hint", "default"),
            ],
            Vec::new(),
        );
        children.push(OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::RunProperties,
            "rPr",
            Vec::new(),
            vec![OoxmlNode::Element(rfonts)],
        )));
    }

    builder.generic_wml(
        alloc.alloc(),
        "lvl",
        vec![builder.attr("ilvl", lvl.to_string())],
        children,
    )
}

pub(crate) fn ensure_numbering_definition(
    pkg: &mut OoxmlPackage,
    num_id: &str,
    list_kind: ListKind,
) -> Result<Option<PartId>, StoreRejection> {
    let numbering_part_id = PartId::new("word/numbering.xml").expect("valid numbering part id");
    let main_id = pkg.main_part_id().clone();
    let has_rel = pkg
        .relationships()
        .find_by_type(Some(&main_id), REL_TYPE_NUMBERING)
        .is_some();

    let (part, existed_part) = match pkg.part(&numbering_part_id) {
        Some(existing) => (existing.clone(), true),
        None => (empty_numbering_part(), false),
    };

    let has_num_def = part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|e| e.is_wml("num") && e.wml_attr("numId") == Some(num_id));

    if existed_part && has_rel && has_num_def {
        return Ok(None);
    }

    let mut next_part = part;
    if !has_num_def {
        let mut alloc = NodeIdAllocator::from_part(&next_part);
        let builder = WmlBuilder::for_part(&next_part);

        let used_abs: HashSet<u32> = next_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("abstractNum"))
            .filter_map(|e| e.wml_attr("abstractNumId"))
            .filter_map(|v| v.parse::<u32>().ok())
            .collect();
        let abs_id = (0u32..).find(|id| !used_abs.contains(id)).unwrap_or(0);

        let mut abs_children = Vec::with_capacity(usize::from(LEVEL_COUNT) + 1);
        abs_children.push(OoxmlNode::Element(builder.generic_wml(
            alloc.alloc(),
            "multiLevelType",
            vec![builder.attr("val", "hybridMultilevel")],
            Vec::new(),
        )));
        for lvl in 0..LEVEL_COUNT {
            abs_children.push(OoxmlNode::Element(build_numbering_level(
                lvl, list_kind, &builder, &mut alloc,
            )));
        }
        let abstract_num = builder.generic_wml(
            alloc.alloc(),
            "abstractNum",
            vec![builder.attr("abstractNumId", abs_id.to_string())],
            abs_children,
        );
        let num_elem = builder.generic_wml(
            alloc.alloc(),
            "num",
            vec![builder.attr("numId", num_id)],
            vec![OoxmlNode::Element(builder.generic_wml(
                alloc.alloc(),
                "abstractNumId",
                vec![builder.attr("val", abs_id.to_string())],
                Vec::new(),
            ))],
        );

        let mut next_children = Vec::with_capacity(next_part.root.children.len() + 2);
        let mut inserted_abs = false;
        for child in &next_part.root.children {
            let is_num = child.as_element().is_some_and(|e| e.is_wml("num"));
            if is_num && !inserted_abs {
                next_children.push(OoxmlNode::Element(Arc::clone(&abstract_num)));
                inserted_abs = true;
            }
            next_children.push(child.clone());
        }
        if !inserted_abs {
            next_children.push(OoxmlNode::Element(abstract_num));
        }
        next_children.push(OoxmlNode::Element(num_elem));
        next_part.root = next_part.root.with_children(next_children);
    }

    ensure_part(pkg, next_part).map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
    if !has_rel {
        add_relationship(
            pkg,
            Some(&main_id),
            REL_TYPE_NUMBERING,
            "numbering.xml",
            TargetMode::Internal,
        )
        .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
    }
    Ok(Some(numbering_part_id))
}

fn find_matching_num_id(pkg: &OoxmlPackage, kind: ListKind) -> Option<String> {
    let part_id = PartId::new("word/numbering.xml").ok()?;
    let part = pkg.part(&part_id)?;
    let mut abs_matches = HashSet::new();
    for child in &part.root.children {
        let Some(abs) = child.as_element().filter(|e| e.is_wml("abstractNum")) else {
            continue;
        };
        let Some(abs_id) = abs.wml_attr("abstractNumId") else {
            continue;
        };
        let is_bullet = abs
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("lvl"))
            .and_then(|lvl| {
                lvl.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| e.is_wml("numFmt"))
            })
            .and_then(|nf| nf.wml_attr("val"))
            == Some("bullet");
        if (kind == ListKind::Bullet) == is_bullet {
            abs_matches.insert(abs_id.to_owned());
        }
    }
    for child in &part.root.children {
        let Some(num) = child.as_element().filter(|e| e.is_wml("num")) else {
            continue;
        };
        let Some(num_id) = num.wml_attr("numId") else {
            continue;
        };
        let abs_id = num
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("abstractNumId"))
            .and_then(|e| e.wml_attr("val"));
        if abs_id.is_some_and(|aid| abs_matches.contains(aid)) {
            return Some(num_id.to_owned());
        }
    }
    None
}

pub(crate) fn ensure_comment_list_num_id(
    pkg: &mut OoxmlPackage,
    kind: ListKind,
    requested: Option<&str>,
    touched: &mut Vec<PartId>,
) -> Result<String, StoreRejection> {
    let target_id = if let Some(req) = requested.filter(|s| !s.trim().is_empty()) {
        validate_non_empty_xml("num_id", req)?;
        if req.parse::<u32>().is_err() || req == "0" {
            return Err(StoreRejection::InvalidArgs(format!(
                "comment list num_id `{req}` must be a positive integer"
            )));
        }
        req.to_owned()
    } else if let Some(existing) = find_matching_num_id(pkg, kind) {
        existing
    } else {
        let used: HashSet<u32> = PartId::new("word/numbering.xml")
            .ok()
            .and_then(|pid| pkg.part(&pid))
            .map(|part| {
                part.root
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .filter(|e| e.is_wml("num"))
                    .filter_map(|e| e.wml_attr("numId"))
                    .filter_map(|v| v.parse::<u32>().ok())
                    .collect()
            })
            .unwrap_or_default();
        (1u32..)
            .find(|id| !used.contains(id))
            .unwrap_or(1)
            .to_string()
    };

    let main_id = pkg.main_part_id().clone();
    let had_rel = pkg
        .relationships()
        .find_by_type(Some(&main_id), REL_TYPE_NUMBERING)
        .is_some();
    if let Some(num_part_id) = ensure_numbering_definition(pkg, &target_id, kind)? {
        push_unique_part(touched, num_part_id);
        if !had_rel && let Ok(rels_id) = crate::opc_names::rels_part_for(Some(&main_id)) {
            push_unique_part(touched, rels_id);
        }
    }
    Ok(target_id)
}

fn apply_set_list_numbering(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op_data: (NodeId, Option<&str>, u8, ListKind),
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let (paragraph_id, num_id, level, list_kind) = op_data;
    if level >= LEVEL_COUNT {
        return Err(StoreRejection::InvalidArgs(format!(
            "list level {level} must be 0..=8"
        )));
    }
    if let Some(id) = num_id {
        validate_non_empty_xml("num_id", id)?;
        if id.parse::<u32>().is_err() {
            return Err(StoreRejection::InvalidArgs(format!(
                "num_id `{id}` must be a non-negative integer"
            )));
        }
    }

    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let para = require_paragraph_for_ppr(&part, index, paragraph_id)?;
    let builder = WmlBuilder::for_part(&part);

    let ppr_children = find_ppr(para).map_or(&[][..], |(_, p)| &p.children);
    let mut next_ppr_children: Vec<OoxmlNode> = ppr_children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("numPr")))
        .cloned()
        .collect();

    let mut touched_parts = vec![target_part.clone()];
    let mut impact = ImpactClass::ParagraphLocal;

    if let Some(id) = num_id {
        if id != "0"
            && let Some(num_part_id) = ensure_numbering_definition(pkg, id, list_kind)?
        {
            touched_parts.push(num_part_id);
            impact = ImpactClass::Global;
        }
        let num_pr = build_num_pr(level, id, &builder, alloc);
        next_ppr_children.push(OoxmlNode::Element(num_pr));
    }

    let updated_para = update_paragraph_with_ppr_children(para, next_ppr_children, &builder, alloc);
    let updated_part = replace_element_in_part(&part, index, paragraph_id, updated_para)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact,
        dirty_nodes: vec![paragraph_id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts,
    })
}

pub(crate) fn apply_formatting_op(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    op: &TreeDocOp,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    match op {
        TreeDocOp::SetRunProperties {
            paragraph_id,
            start,
            end,
            properties,
        } => apply_set_run_properties(
            pkg,
            index,
            target_part,
            (*paragraph_id, *start, *end, properties),
            alloc,
        ),
        TreeDocOp::SetRunLanguage {
            paragraph_id,
            start,
            end,
            lang,
            east_asia,
            bidi,
            no_proof,
        } => apply_set_run_language(
            pkg,
            index,
            target_part,
            &SetRunLanguageInput {
                paragraph_id: *paragraph_id,
                start: *start,
                end: *end,
                lang: lang.as_ref(),
                east_asia: east_asia.as_ref(),
                bidi: bidi.as_ref(),
                no_proof: *no_proof,
            },
            alloc,
        ),
        TreeDocOp::SetDocumentLanguage {
            lang,
            east_asia,
            bidi,
            no_proof,
        } => apply_set_document_language(
            pkg,
            index,
            target_part,
            RunLanguageSpec {
                lang: lang.as_ref().map(|o| o.as_deref()),
                east_asia: east_asia.as_ref().map(|o| o.as_deref()),
                bidi: bidi.as_ref().map(|o| o.as_deref()),
                no_proof: *no_proof,
            },
            alloc,
        ),
        TreeDocOp::SetRunTypography {
            paragraph_id,
            start,
            end,
            opentype,
            variations,
            char_scale_pct,
            kerning_min_half_pt,
        } => apply_set_run_typography(
            pkg,
            index,
            target_part,
            &SetRunTypographyInput {
                paragraph_id: *paragraph_id,
                start: *start,
                end: *end,
                opentype: *opentype,
                variations: variations.as_deref(),
                char_scale_pct: *char_scale_pct,
                kerning_min_half_pt: *kerning_min_half_pt,
            },
            alloc,
        ),
        TreeDocOp::SetEmphasisMark {
            paragraph_id,
            start,
            end,
            mark,
        } => apply_set_emphasis_mark(
            pkg,
            index,
            target_part,
            (*paragraph_id, *start, *end, *mark),
            alloc,
        ),
        TreeDocOp::InsertRuby {
            paragraph_id,
            start,
            end,
            spec,
        } => apply_insert_ruby(
            pkg,
            index,
            target_part,
            (*paragraph_id, *start, *end, spec),
            alloc,
        ),
        TreeDocOp::UpdateRuby {
            paragraph_id,
            ruby_node_id,
            spec,
        } => apply_update_ruby(
            pkg,
            index,
            target_part,
            *paragraph_id,
            *ruby_node_id,
            spec,
            alloc,
        ),
        TreeDocOp::RemoveRuby {
            paragraph_id,
            ruby_node_id,
        } => apply_remove_ruby(pkg, index, target_part, *paragraph_id, *ruby_node_id, alloc),
        TreeDocOp::SetParagraphProperties {
            paragraph_id,
            properties,
            suppress_line_numbers,
            suppress_auto_hyphens,
        } => apply_set_paragraph_properties(
            pkg,
            index,
            target_part,
            &SetParagraphPropsInput {
                paragraph_id: *paragraph_id,
                properties,
                suppress_line_numbers: *suppress_line_numbers,
                suppress_auto_hyphens: *suppress_auto_hyphens,
            },
            alloc,
        ),
        TreeDocOp::SetParagraphMarkProperties {
            paragraph_id,
            properties,
        } => apply_set_paragraph_mark_properties(
            pkg,
            index,
            target_part,
            *paragraph_id,
            properties,
            alloc,
        ),
        TreeDocOp::ClearParagraphMarkTypography { paragraph_id } => {
            apply_clear_paragraph_mark_typography(pkg, index, target_part, *paragraph_id, alloc)
        }
        TreeDocOp::SetParagraphTabStops {
            paragraph_id,
            stops,
            in_force_positions_twips,
        } => apply_set_paragraph_tab_stops(
            pkg,
            index,
            target_part,
            *paragraph_id,
            stops,
            in_force_positions_twips,
            alloc,
        ),
        TreeDocOp::SetParagraphBorders {
            paragraph_id,
            edges,
        } => apply_set_paragraph_borders(pkg, index, target_part, *paragraph_id, edges, alloc),
        TreeDocOp::SetDropCap { paragraph_id, spec } => {
            apply_set_drop_cap(pkg, index, target_part, *paragraph_id, spec, alloc)
        }
        TreeDocOp::SetListLevel {
            paragraph_id,
            level,
        } => apply_set_list_level(pkg, index, target_part, *paragraph_id, *level, alloc),
        TreeDocOp::SetListNumbering {
            paragraph_id,
            num_id,
            level,
            list_kind,
        } => apply_set_list_numbering(
            pkg,
            index,
            target_part,
            (
                *paragraph_id,
                num_id.as_deref(),
                level.unwrap_or(0),
                list_kind.unwrap_or_default(),
            ),
            alloc,
        ),
        _ => Err(StoreRejection::InvalidOperation(
            "unexpected non-formatting op in apply_formatting_op".to_owned(),
        )),
    }
}

/// Reads a `<w:framePr w:dropCap="..."/>` specification and run font override from `para`.
pub fn read_drop_cap_spec(para: &OoxmlElement) -> Option<DropCapSpec> {
    let (_, ppr) = find_ppr(para)?;
    let frame_pr = ppr
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("framePr"))?;
    let mode = match frame_pr.wml_attr("dropCap") {
        Some("drop") => DropCapMode::Dropped,
        Some("margin") => DropCapMode::InMargin,
        _ => return None,
    };
    let lines = frame_pr
        .wml_attr("lines")
        .and_then(|v| v.parse::<u8>().ok())
        .unwrap_or(DropCapSpec::DEFAULT_LINES)
        .clamp(DropCapSpec::MIN_LINES, DropCapSpec::MAX_LINES);
    let distance_twips = frame_pr
        .wml_attr("hSpace")
        .and_then(|v| v.parse::<i32>().ok())
        .unwrap_or(0)
        .clamp(0, DropCapSpec::MAX_DISTANCE_TWIPS);
    let text = project_final_paragraph_text(para);
    let char_count = count_graphemes(&text)
        .max(usize::from(DropCapSpec::MIN_CHARS))
        .min(usize::from(DropCapSpec::MAX_CHARS)) as u8;
    let font_family = para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find_map(extract_run_font_family);
    Some(DropCapSpec {
        mode,
        lines,
        distance_twips,
        char_count,
        font_family,
    })
}

fn extract_run_font_family(elem: &Arc<OoxmlElement>) -> Option<String> {
    if elem.is_wml("r") {
        let (_, rpr) = find_rpr(elem)?;
        let r_fonts = rpr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("rFonts"))?;
        return r_fonts
            .wml_attr("ascii")
            .or_else(|| r_fonts.wml_attr("hAnsi"))
            .or_else(|| r_fonts.wml_attr("cs"))
            .filter(|s| !s.trim().is_empty())
            .map(ToOwned::to_owned);
    }
    if is_transparent_inline_wrapper(elem) {
        return elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find_map(extract_run_font_family);
    }
    None
}

fn is_grapheme_control(ch: char) -> bool {
    ch == '\r' || ch == '\n' || ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}')
}

fn is_grapheme_extend(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x0300..=0x036F
            | 0x0483..=0x0489
            | 0x0591..=0x05BD
            | 0x05BF
            | 0x05C1..=0x05C2
            | 0x05C4..=0x05C5
            | 0x05C7
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06DC
            | 0x06DF..=0x06E4
            | 0x06E7..=0x06E8
            | 0x06EA..=0x06ED
            | 0x0711
            | 0x0730..=0x074A
            | 0x0900..=0x0903
            | 0x093A..=0x094F
            | 0x0951..=0x0957
            | 0x0962..=0x0963
            | 0x0981..=0x0983
            | 0x09BC
            | 0x09BE..=0x09C4
            | 0x09CD
            | 0x09D7
            | 0x09E2..=0x09E3
            | 0x0A01..=0x0A03
            | 0x0A3C
            | 0x0A3E..=0x0A4D
            | 0x0A70..=0x0A71
            | 0x0B82
            | 0x0BBE..=0x0BC2
            | 0x0BC6..=0x0BC8
            | 0x0BCA..=0x0BCD
            | 0x0BD7
            | 0x0E31
            | 0x0E34..=0x0E3A
            | 0x0E47..=0x0E4E
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200C
            | 0x20D0..=0x20FF
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0xFF9E..=0xFF9F
            | 0x1F3FB..=0x1F3FF
            | 0xE0020..=0xE007F
            | 0xE0100..=0xE01EF
    )
}

fn is_extended_pictographic(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x00A9
            | 0x00AE
            | 0x203C
            | 0x2049
            | 0x2122
            | 0x2139
            | 0x2194..=0x21AA
            | 0x2300..=0x23FF
            | 0x24C2
            | 0x25AA..=0x25FE
            | 0x2600..=0x27BF
            | 0x2934..=0x2935
            | 0x2B00..=0x2BFF
            | 0x3030
            | 0x303D
            | 0x3297
            | 0x3299
            | 0x1F000..=0x1FAFF
    )
}

fn hangul_jamo_continues(prev: char, cur: char) -> bool {
    let p = prev as u32;
    let c = cur as u32;
    let is_l = |x: u32| matches!(x, 0x1100..=0x115F | 0xA960..=0xA97C);
    let is_v = |x: u32| matches!(x, 0x1160..=0x11A7 | 0xD7B0..=0xD7C6);
    let is_t = |x: u32| matches!(x, 0x11A8..=0x11FF | 0xD7CB..=0xD7FB);
    let is_lv = |x: u32| (0xAC00..=0xD7A3).contains(&x) && (x - 0xAC00).is_multiple_of(28);
    let is_lvt = |x: u32| (0xAC00..=0xD7A3).contains(&x) && !(x - 0xAC00).is_multiple_of(28);
    (is_l(p) && (is_l(c) || is_v(c) || is_lv(c) || is_lvt(c)))
        || ((is_lv(p) || is_v(p)) && (is_v(c) || is_t(c)))
        || ((is_lvt(p) || is_t(p)) && is_t(c))
}

fn grapheme_bounds_utf16(text: &str) -> Vec<usize> {
    let mut bounds = vec![0usize];
    let mut prev_opt: Option<char> = None;
    let mut ri_odd = false;
    let mut ext_pic_chain = false;
    let mut ext_pic_zwj = false;
    let mut utf16_pos = 0usize;

    for ch in text.chars() {
        let is_ri = matches!(ch as u32, 0x1F1E6..=0x1F1FF);
        let is_zwj = ch == '\u{200D}';
        let is_ext = is_grapheme_extend(ch);
        let is_ep = is_extended_pictographic(ch);

        if let Some(prev) = prev_opt {
            let no_break = (prev == '\r' && ch == '\n')
                || (!is_grapheme_control(prev)
                    && !is_grapheme_control(ch)
                    && (is_ext
                        || is_zwj
                        || hangul_jamo_continues(prev, ch)
                        || (ext_pic_zwj && is_ep)
                        || (ri_odd && is_ri)));
            if !no_break {
                bounds.push(utf16_pos);
                ri_odd = false;
                ext_pic_chain = false;
                ext_pic_zwj = false;
            }
        }
        if is_ri {
            ri_odd = !ri_odd;
        } else {
            ri_odd = false;
        }
        if is_ep {
            ext_pic_chain = true;
            ext_pic_zwj = false;
        } else if is_zwj {
            ext_pic_zwj = ext_pic_chain;
        } else if !is_ext {
            ext_pic_chain = false;
            ext_pic_zwj = false;
        }
        prev_opt = Some(ch);
        utf16_pos += ch.len_utf16();
    }
    if utf16_pos > 0 {
        bounds.push(utf16_pos);
    }
    bounds
}

fn count_graphemes(text: &str) -> usize {
    grapheme_bounds_utf16(text).len().saturating_sub(1)
}

fn nth_grapheme_utf16_offset(text: &str, count: usize) -> usize {
    let bounds = grapheme_bounds_utf16(text);
    bounds
        .get(count)
        .copied()
        .unwrap_or_else(|| bounds.last().copied().unwrap_or(0))
}

fn check_drop_cap_para_editable(
    part: &OoxmlPart,
    index: &PartIndex,
    para_id: NodeId,
    para: &OoxmlElement,
) -> Result<(), StoreRejection> {
    if has_revision_ancestor(part, index, para_id)
        || subtree_has_revision_markup(para)
        || ppr_has_revision_markup(para)
    {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(part, index, para_id);
    if lock.content_locked || lock.wrapper_locked || lock.data_bound || subtree_has_locked_sdt(para)
    {
        return Err(StoreRejection::ContentControlLocked);
    }
    Ok(())
}

/// Returns `true` for non-content point/range/proof marker elements that may appear between sibling paragraphs.
#[must_use]
pub fn is_non_content_block_marker(elem: &OoxmlElement) -> bool {
    matches!(elem.kind, NodeKind::BookmarkStart | NodeKind::BookmarkEnd)
        || elem.kind.is_range_marker_kind()
        || (elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "bookmarkStart"
                    | "bookmarkEnd"
                    | "commentRangeStart"
                    | "commentRangeEnd"
                    | "moveFromRangeStart"
                    | "moveFromRangeEnd"
                    | "moveToRangeStart"
                    | "moveToRangeEnd"
                    | "proofErr"
                    | "permStart"
                    | "permEnd"
                    | "customXmlInsRangeStart"
                    | "customXmlInsRangeEnd"
                    | "customXmlDelRangeStart"
                    | "customXmlDelRangeEnd"
                    | "customXmlMoveFromRangeStart"
                    | "customXmlMoveFromRangeEnd"
                    | "customXmlMoveToRangeStart"
                    | "customXmlMoveToRangeEnd"
            ))
}

type SiblingPara<'a> = (usize, &'a Arc<OoxmlElement>);

fn resolve_drop_cap_pair<'a>(
    children: &'a [OoxmlNode],
    target_idx: usize,
    target: &'a Arc<OoxmlElement>,
) -> (Option<SiblingPara<'a>>, Option<SiblingPara<'a>>) {
    if read_drop_cap_spec(target).is_some() {
        let next_body = children
            .iter()
            .enumerate()
            .skip(target_idx + 1)
            .filter_map(|(i, n)| n.as_element().map(|e| (i, e)))
            .find(|(_, e)| !is_non_content_block_marker(e))
            .filter(|(_, e)| {
                (e.kind == NodeKind::Paragraph || e.is_wml("p")) && read_drop_cap_spec(e).is_none()
            });
        return (Some((target_idx, target)), next_body);
    }
    let prev_frame = children[..target_idx]
        .iter()
        .enumerate()
        .rev()
        .filter_map(|(i, n)| n.as_element().map(|e| (i, e)))
        .find(|(_, e)| !is_non_content_block_marker(e))
        .filter(|(_, e)| {
            (e.kind == NodeKind::Paragraph || e.is_wml("p")) && read_drop_cap_spec(e).is_some()
        });
    (prev_frame, Some((target_idx, target)))
}

fn build_or_update_frame_pr(
    existing: Option<&Arc<OoxmlElement>>,
    spec: &DropCapSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let drop_cap_val = match spec.mode {
        DropCapMode::Dropped => "drop",
        DropCapMode::InMargin => "margin",
        DropCapMode::None => "none",
    };
    let lines_val = spec.lines.to_string();
    let hspace_val = spec.distance_twips.to_string();
    let mut attrs = existing.map(|e| e.attributes.to_vec()).unwrap_or_default();
    attrs = upsert_wml_attr(&attrs, "dropCap", drop_cap_val.to_owned(), builder);
    attrs = upsert_wml_attr(&attrs, "lines", lines_val, builder);
    attrs = upsert_wml_attr(&attrs, "hSpace", hspace_val, builder);
    attrs = upsert_wml_attr(&attrs, "wrap", "around".to_owned(), builder);
    attrs = upsert_wml_attr(&attrs, "vAnchor", "text".to_owned(), builder);
    attrs = upsert_wml_attr(&attrs, "hAnchor", "text".to_owned(), builder);
    if let Some(prev) = existing {
        prev.with_attributes(attrs)
    } else {
        builder.elem(
            alloc.alloc(),
            NodeKind::Generic,
            "framePr",
            attrs,
            Vec::new(),
        )
    }
}

fn set_paragraph_frame_pr(
    para: &Arc<OoxmlElement>,
    spec: Option<&DropCapSpec>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut next_children = para.children.to_vec();
    match find_ppr(para) {
        Some((ppr_idx, ppr)) => {
            let existing_frame = ppr
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("framePr"));
            let mut ppr_children: Vec<OoxmlNode> = ppr
                .children
                .iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("framePr")))
                .cloned()
                .collect();
            if let Some(dc) = spec {
                let frame_pr = build_or_update_frame_pr(existing_frame, dc, builder, alloc);
                ppr_children.push(OoxmlNode::Element(frame_pr));
                ppr_children = sort_property_children("pPr", ppr_children);
            }
            if ppr_children.is_empty() {
                next_children.remove(ppr_idx);
            } else {
                next_children[ppr_idx] = OoxmlNode::Element(ppr.with_children(ppr_children));
            }
        }
        None => {
            if let Some(dc) = spec {
                let frame_pr = build_or_update_frame_pr(None, dc, builder, alloc);
                let ppr = builder.elem(
                    alloc.alloc(),
                    NodeKind::ParagraphProperties,
                    "pPr",
                    Vec::new(),
                    vec![OoxmlNode::Element(frame_pr)],
                );
                next_children.insert(0, OoxmlNode::Element(ppr));
            }
        }
    }
    para.with_children(next_children)
}

fn build_frame_ppr_from_body(
    body_ppr: Option<&Arc<OoxmlElement>>,
    spec: &DropCapSpec,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let mut ppr_children = Vec::new();
    if let Some(ppr) = body_ppr {
        for child in &ppr.children {
            if let Some(ce) = child.as_element()
                && (ce.is_wml("pStyle") || ce.is_wml("bidi") || is_rpr(ce))
            {
                ppr_children.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)));
            }
        }
    }
    let frame_pr = build_or_update_frame_pr(None, spec, builder, alloc);
    ppr_children.push(OoxmlNode::Element(frame_pr));
    ppr_children = sort_property_children("pPr", ppr_children);
    builder.elem(
        alloc.alloc(),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        ppr_children,
    )
}

fn apply_font_family_to_rpr_children(
    rpr: Option<&Arc<OoxmlElement>>,
    font_family: Option<&str>,
    strip_when_none: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Option<Arc<OoxmlElement>> {
    match (rpr, font_family) {
        (Some(existing), Some(fam)) => {
            let existing_rf = existing
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("rFonts"));
            let mut attrs = existing_rf
                .map(|e| e.attributes.to_vec())
                .unwrap_or_default();
            attrs = upsert_wml_attr(&attrs, "ascii", fam.to_owned(), builder);
            attrs = upsert_wml_attr(&attrs, "hAnsi", fam.to_owned(), builder);
            attrs = upsert_wml_attr(&attrs, "cs", fam.to_owned(), builder);
            let r_fonts = existing_rf
                .map(|e| e.with_attributes(attrs.clone()))
                .unwrap_or_else(|| {
                    builder.elem(
                        alloc.alloc(),
                        NodeKind::Generic,
                        "rFonts",
                        attrs,
                        Vec::new(),
                    )
                });
            let mut children: Vec<OoxmlNode> = existing
                .children
                .iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("rFonts")))
                .cloned()
                .collect();
            children.push(OoxmlNode::Element(r_fonts));
            let sorted = sort_property_children("rPr", children);
            Some(existing.with_children(sorted))
        }
        (None, Some(fam)) => {
            let r_fonts = builder.elem(
                alloc.alloc(),
                NodeKind::Generic,
                "rFonts",
                vec![
                    builder.attr("ascii", fam),
                    builder.attr("hAnsi", fam),
                    builder.attr("cs", fam),
                ],
                Vec::new(),
            );
            Some(builder.elem(
                alloc.alloc(),
                NodeKind::RunProperties,
                "rPr",
                Vec::new(),
                vec![OoxmlNode::Element(r_fonts)],
            ))
        }
        (Some(existing), None) if strip_when_none => {
            let children: Vec<OoxmlNode> = existing
                .children
                .iter()
                .filter(|n| n.as_element().is_none_or(|e| !e.is_wml("rFonts")))
                .cloned()
                .collect();
            if children.is_empty() {
                None
            } else {
                Some(existing.with_children(children))
            }
        }
        (existing, None) => existing.cloned(),
    }
}

fn apply_font_family_to_node(
    node: OoxmlNode,
    font_family: Option<&str>,
    strip_when_none: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let Some(elem) = node.as_element() else {
        return node;
    };
    if elem.is_wml("r") {
        let mut next_children = elem.children.to_vec();
        let rpr_hit = find_rpr(elem).map(|(i, r)| (i, Arc::clone(r)));
        match rpr_hit {
            Some((rpr_idx, rpr)) => {
                match apply_font_family_to_rpr_children(
                    Some(&rpr),
                    font_family,
                    strip_when_none,
                    builder,
                    alloc,
                ) {
                    Some(updated) => next_children[rpr_idx] = OoxmlNode::Element(updated),
                    None => {
                        next_children.remove(rpr_idx);
                    }
                }
            }
            None => {
                if let Some(updated) = apply_font_family_to_rpr_children(
                    None,
                    font_family,
                    strip_when_none,
                    builder,
                    alloc,
                ) {
                    next_children.insert(0, OoxmlNode::Element(updated));
                }
            }
        }
        return OoxmlNode::Element(elem.with_children(next_children));
    }
    if is_transparent_inline_wrapper(elem) {
        let next_children = elem
            .children
            .iter()
            .cloned()
            .map(|c| apply_font_family_to_node(c, font_family, strip_when_none, builder, alloc))
            .collect();
        return OoxmlNode::Element(elem.with_children(next_children));
    }
    node
}

fn apply_font_family_to_nodes(
    nodes: Vec<OoxmlNode>,
    font_family: Option<&str>,
    strip_when_none: bool,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    nodes
        .into_iter()
        .map(|n| apply_font_family_to_node(n, font_family, strip_when_none, builder, alloc))
        .collect()
}

fn partition_inline_children_at(
    children: &[OoxmlNode],
    split_utf16: usize,
) -> (Option<Arc<OoxmlElement>>, Vec<OoxmlNode>, Vec<OoxmlNode>) {
    let mut ppr = None;
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut consumed = 0usize;

    for child in children {
        if let Some(el) = child.as_element()
            && is_ppr(el)
        {
            ppr = Some(Arc::clone(el));
            continue;
        }
        let len = child.as_element().map_or(0, |e| elem_utf16_len(e));
        if len == 0 {
            right.push(child.clone());
        } else if consumed < split_utf16 {
            left.push(child.clone());
            consumed += len;
        } else {
            right.push(child.clone());
        }
    }
    (ppr, left, right)
}

fn rebuild_paragraph_children(
    ppr: Option<Arc<OoxmlElement>>,
    inline: Vec<OoxmlNode>,
) -> Vec<OoxmlNode> {
    let mut out = Vec::with_capacity(inline.len() + usize::from(ppr.is_some()));
    if let Some(p) = ppr {
        out.push(OoxmlNode::Element(p));
    }
    out.extend(inline);
    out
}

struct DropCapTxCtx<'a> {
    pkg: &'a mut OoxmlPackage,
    index: &'a mut PartIndex,
    target_part: &'a PartId,
    part: &'a OoxmlPart,
    parent: &'a Arc<OoxmlElement>,
    alloc: &'a mut NodeIdAllocator,
}

fn first_run_in_node(elem: &Arc<OoxmlElement>) -> Option<&Arc<OoxmlElement>> {
    if elem.is_wml("r") {
        return Some(elem);
    }
    if is_transparent_inline_wrapper(elem) {
        return elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find_map(first_run_in_node);
    }
    None
}

fn first_inline_font_family(nodes: &[OoxmlNode]) -> Option<String> {
    nodes
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find_map(first_run_in_node)
        .and_then(extract_run_font_family)
}

fn apply_remove_drop_cap(
    ctx: DropCapTxCtx<'_>,
    frame: (usize, &Arc<OoxmlElement>),
    body: Option<(usize, &Arc<OoxmlElement>)>,
) -> Result<AppliedOpSummary, StoreRejection> {
    let builder = WmlBuilder::for_part(ctx.part);
    let (frame_idx, frame_p) = frame;
    let Some((body_idx, body_p)) = body else {
        let (ppr, runs, _) = partition_inline_children_at(&frame_p.children, usize::MAX);
        let cleaned_runs = apply_font_family_to_nodes(runs, None, true, &builder, ctx.alloc);
        let rebuilt = frame_p.with_children(rebuild_paragraph_children(ppr, cleaned_runs));
        let updated_frame = set_paragraph_frame_pr(&rebuilt, None, &builder, ctx.alloc);
        let updated_part = replace_element_in_part(ctx.part, ctx.index, frame_p.id, updated_frame)?;
        commit_part_to_package(ctx.pkg, ctx.index, updated_part);
        return Ok(AppliedOpSummary {
            impact: ImpactClass::FlowStructural,
            dirty_nodes: vec![frame_p.id],
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: vec![ctx.target_part.clone()],
        });
    };
    if contains_section_mark(frame_p) {
        return Err(StoreRejection::InvalidOperation(
            "cannot merge drop cap paragraph containing section mark".to_owned(),
        ));
    }
    let frame_inline: Vec<OoxmlNode> = frame_p
        .children
        .iter()
        .filter(|n| n.as_element().is_none_or(|e| !is_ppr(e)))
        .cloned()
        .collect();
    let (body_ppr, body_inline, _) = partition_inline_children_at(&body_p.children, usize::MAX);
    let body_font = first_inline_font_family(&body_inline);
    let cleaned_frame_inline = apply_font_family_to_nodes(
        frame_inline,
        body_font.as_deref(),
        true,
        &builder,
        ctx.alloc,
    );
    let mut merged_inline = Vec::with_capacity(cleaned_frame_inline.len() + body_inline.len());
    merged_inline.extend(cleaned_frame_inline);
    merged_inline.extend(body_inline);
    let merged_body = body_p.with_children(rebuild_paragraph_children(body_ppr, merged_inline));

    let mut parent_children = ctx.parent.children.to_vec();
    parent_children[body_idx] = OoxmlNode::Element(merged_body);
    parent_children.remove(frame_idx);
    let updated_parent = ctx.parent.with_children(parent_children);
    let updated_part = replace_element_in_part(ctx.part, ctx.index, ctx.parent.id, updated_parent)?;
    commit_part_to_package(ctx.pkg, ctx.index, updated_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![ctx.parent.id],
        created_nodes: Vec::new(),
        deleted_nodes: vec![frame_p.id],
        touched_parts: vec![ctx.target_part.clone()],
    })
}

fn resplit_paired_drop_cap_runs(
    frame_p: &Arc<OoxmlElement>,
    body_p: &Arc<OoxmlElement>,
    split_u16: usize,
    u16_f: usize,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Result<(Vec<OoxmlNode>, Vec<OoxmlNode>), StoreRejection> {
    let (_, frame_orig, _) = partition_inline_children_at(&frame_p.children, usize::MAX);
    let (_, body_orig, _) = partition_inline_children_at(&body_p.children, usize::MAX);
    if split_u16 == u16_f {
        return Ok((frame_orig, body_orig));
    }
    if split_u16 > u16_f {
        let delta = split_u16 - u16_f;
        let split_b = split_paragraph_runs_at(body_p, delta, builder, alloc)?;
        let (_, moved_to_frame, remaining_body) =
            partition_inline_children_at(&split_b.children, delta);
        let mut new_frame = frame_orig;
        new_frame.extend(moved_to_frame);
        return Ok((new_frame, remaining_body));
    }
    let split_f = split_paragraph_runs_at(frame_p, split_u16, builder, alloc)?;
    let (_, kept_frame, moved_to_body) = partition_inline_children_at(&split_f.children, split_u16);
    let body_font = first_inline_font_family(&body_orig);
    let cleaned_moved_to_body =
        apply_font_family_to_nodes(moved_to_body, body_font.as_deref(), true, builder, alloc);
    let mut new_body = cleaned_moved_to_body;
    new_body.extend(body_orig);
    Ok((kept_frame, new_body))
}

fn apply_update_standalone_drop_cap(
    ctx: DropCapTxCtx<'_>,
    frame: (usize, &Arc<OoxmlElement>),
    spec: &DropCapSpec,
) -> Result<AppliedOpSummary, StoreRejection> {
    let builder = WmlBuilder::for_part(ctx.part);
    let (frame_idx, frame_p) = frame;
    let text = project_final_paragraph_text(frame_p);
    if count_graphemes(&text) == 0 {
        return Err(StoreRejection::InvalidOperation(
            "cannot apply drop cap to an empty paragraph".to_owned(),
        ));
    }
    let split_u16 = nth_grapheme_utf16_offset(&text, usize::from(spec.char_count));
    let total_u16 = text.encode_utf16().count();
    if split_u16 == 0 || split_u16 >= total_u16 {
        let (ppr, runs, _) = partition_inline_children_at(&frame_p.children, usize::MAX);
        let styled_runs = apply_font_family_to_nodes(
            runs,
            spec.font_family.as_deref(),
            true,
            &builder,
            ctx.alloc,
        );
        let rebuilt = frame_p.with_children(rebuild_paragraph_children(ppr, styled_runs));
        let updated = set_paragraph_frame_pr(&rebuilt, Some(spec), &builder, ctx.alloc);
        let updated_part = replace_element_in_part(ctx.part, ctx.index, frame_p.id, updated)?;
        commit_part_to_package(ctx.pkg, ctx.index, updated_part);
        return Ok(AppliedOpSummary {
            impact: ImpactClass::FlowStructural,
            dirty_nodes: vec![frame_p.id],
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: vec![ctx.target_part.clone()],
        });
    }
    let split_p = split_paragraph_runs_at(frame_p, split_u16, &builder, ctx.alloc)?;
    let (frame_ppr, frame_runs, body_runs) =
        partition_inline_children_at(&split_p.children, split_u16);
    let styled_frame = apply_font_family_to_nodes(
        frame_runs,
        spec.font_family.as_deref(),
        true,
        &builder,
        ctx.alloc,
    );
    let updated_frame = set_paragraph_frame_pr(
        &frame_p.with_children(rebuild_paragraph_children(frame_ppr, styled_frame)),
        Some(spec),
        &builder,
        ctx.alloc,
    );
    let body_id = ctx.alloc.alloc();
    let new_body = builder.elem(body_id, NodeKind::Paragraph, "p", Vec::new(), body_runs);
    let mut parent_children = ctx.parent.children.to_vec();
    parent_children[frame_idx] = OoxmlNode::Element(updated_frame);
    parent_children.insert(frame_idx + 1, OoxmlNode::Element(new_body));
    let updated_parent = ctx.parent.with_children(parent_children);
    let updated_part = replace_element_in_part(ctx.part, ctx.index, ctx.parent.id, updated_parent)?;
    commit_part_to_package(ctx.pkg, ctx.index, updated_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![ctx.parent.id],
        created_nodes: vec![body_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![ctx.target_part.clone()],
    })
}

fn apply_update_existing_drop_cap(
    ctx: DropCapTxCtx<'_>,
    frame: (usize, &Arc<OoxmlElement>),
    body: Option<(usize, &Arc<OoxmlElement>)>,
    spec: &DropCapSpec,
) -> Result<AppliedOpSummary, StoreRejection> {
    let Some((body_idx, body_p)) = body else {
        return apply_update_standalone_drop_cap(ctx, frame, spec);
    };
    let builder = WmlBuilder::for_part(ctx.part);
    let (frame_idx, frame_p) = frame;
    let text_f = project_final_paragraph_text(frame_p);
    let text_b = project_final_paragraph_text(body_p);
    let combined = format!("{text_f}{text_b}");
    if count_graphemes(&combined) == 0 {
        return Err(StoreRejection::InvalidOperation(
            "cannot apply drop cap to an empty paragraph".to_owned(),
        ));
    }
    let u16_f = text_f.encode_utf16().count();
    let u16_b = text_b.encode_utf16().count();
    let split_u16 = nth_grapheme_utf16_offset(&combined, usize::from(spec.char_count));
    if split_u16 == 0 || split_u16 >= u16_f + u16_b {
        return Err(StoreRejection::InvalidOperation(
            "drop cap char_count leaves no remaining body text".to_owned(),
        ));
    }
    let (new_frame_runs, new_body_runs) =
        resplit_paired_drop_cap_runs(frame_p, body_p, split_u16, u16_f, &builder, ctx.alloc)?;
    let styled_frame_runs = apply_font_family_to_nodes(
        new_frame_runs,
        spec.font_family.as_deref(),
        true,
        &builder,
        ctx.alloc,
    );
    let (frame_ppr, _, _) = partition_inline_children_at(&frame_p.children, 0);
    let (body_ppr, _, _) = partition_inline_children_at(&body_p.children, 0);
    let rebuilt_frame = set_paragraph_frame_pr(
        &frame_p.with_children(rebuild_paragraph_children(frame_ppr, styled_frame_runs)),
        Some(spec),
        &builder,
        ctx.alloc,
    );
    let rebuilt_body = body_p.with_children(rebuild_paragraph_children(body_ppr, new_body_runs));
    let mut parent_children = ctx.parent.children.to_vec();
    parent_children[frame_idx] = OoxmlNode::Element(rebuilt_frame);
    parent_children[body_idx] = OoxmlNode::Element(rebuilt_body);
    let updated_parent = ctx.parent.with_children(parent_children);
    let updated_part = replace_element_in_part(ctx.part, ctx.index, ctx.parent.id, updated_parent)?;
    commit_part_to_package(ctx.pkg, ctx.index, updated_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![ctx.parent.id],
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![ctx.target_part.clone()],
    })
}

fn apply_create_drop_cap(
    ctx: DropCapTxCtx<'_>,
    body: (usize, &Arc<OoxmlElement>),
    spec: &DropCapSpec,
) -> Result<AppliedOpSummary, StoreRejection> {
    let (body_idx, body_p) = body;
    let text = project_final_paragraph_text(body_p);
    if count_graphemes(&text) == 0 {
        return Err(StoreRejection::InvalidOperation(
            "cannot apply drop cap to an empty paragraph".to_owned(),
        ));
    }
    let builder = WmlBuilder::for_part(ctx.part);
    let total_u16 = text.encode_utf16().count();
    let split_u16 = nth_grapheme_utf16_offset(&text, usize::from(spec.char_count));
    if split_u16 >= total_u16 {
        let (ppr, runs, _) = partition_inline_children_at(&body_p.children, usize::MAX);
        let styled_runs = apply_font_family_to_nodes(
            runs,
            spec.font_family.as_deref(),
            false,
            &builder,
            ctx.alloc,
        );
        let rebuilt = body_p.with_children(rebuild_paragraph_children(ppr, styled_runs));
        let updated = set_paragraph_frame_pr(&rebuilt, Some(spec), &builder, ctx.alloc);
        let updated_part = replace_element_in_part(ctx.part, ctx.index, body_p.id, updated)?;
        commit_part_to_package(ctx.pkg, ctx.index, updated_part);
        return Ok(AppliedOpSummary {
            impact: ImpactClass::FlowStructural,
            dirty_nodes: vec![body_p.id],
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: vec![ctx.target_part.clone()],
        });
    }

    let split_p = split_paragraph_runs_at(body_p, split_u16, &builder, ctx.alloc)?;
    let (body_ppr, frame_runs, body_runs) =
        partition_inline_children_at(&split_p.children, split_u16);
    if frame_runs.is_empty() || body_runs.is_empty() {
        return Err(StoreRejection::InvalidOperation(
            "cannot split drop cap text across complex inline boundary".to_owned(),
        ));
    }
    let frame_ppr = build_frame_ppr_from_body(body_ppr.as_ref(), spec, &builder, ctx.alloc);
    let styled_frame_runs = apply_font_family_to_nodes(
        frame_runs,
        spec.font_family.as_deref(),
        false,
        &builder,
        ctx.alloc,
    );
    let frame_id = ctx.alloc.alloc();
    let frame_para = builder.elem(
        frame_id,
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        rebuild_paragraph_children(Some(frame_ppr), styled_frame_runs),
    );
    let updated_body = body_p.with_children(rebuild_paragraph_children(body_ppr, body_runs));

    let mut parent_children = ctx.parent.children.to_vec();
    parent_children[body_idx] = OoxmlNode::Element(updated_body);
    parent_children.insert(body_idx, OoxmlNode::Element(frame_para));
    let updated_parent = ctx.parent.with_children(parent_children);
    let updated_part = replace_element_in_part(ctx.part, ctx.index, ctx.parent.id, updated_parent)?;
    commit_part_to_package(ctx.pkg, ctx.index, updated_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![ctx.parent.id],
        created_nodes: vec![frame_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![ctx.target_part.clone()],
    })
}

fn apply_set_drop_cap(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    spec: &DropCapSpec,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    spec.validate()
        .map_err(|e| StoreRejection::InvalidArgs(e.to_string()))?;
    if let Some(ref fam) = spec.font_family {
        validate_non_empty_xml("font_family", fam)?;
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let loc = index
        .location(paragraph_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let target =
        find_element_indexed(&part, index, paragraph_id).ok_or(StoreRejection::NodeNotFound)?;
    if target.kind != NodeKind::Paragraph && !target.is_wml("p") {
        return Err(StoreRejection::InvalidOperation(
            "SetDropCap target must be a paragraph".to_owned(),
        ));
    }
    let parent_id = loc.parent.ok_or(StoreRejection::InvalidOperation(
        "cannot apply drop cap on part root".to_owned(),
    ))?;
    let parent =
        find_element_indexed(&part, index, parent_id).ok_or(StoreRejection::NodeNotFound)?;
    let (frame_pair, body_pair) = resolve_drop_cap_pair(&parent.children, loc.child_index, target);
    if let Some((_, fp)) = frame_pair {
        check_drop_cap_para_editable(&part, index, fp.id, fp)?;
    }
    if let Some((_, bp)) = body_pair {
        check_drop_cap_para_editable(&part, index, bp.id, bp)?;
    }
    let ctx = DropCapTxCtx {
        pkg,
        index,
        target_part,
        part: &part,
        parent,
        alloc,
    };

    match (spec.mode, frame_pair, body_pair) {
        (DropCapMode::None, None, _) => Ok(AppliedOpSummary {
            impact: ImpactClass::ParagraphLocal,
            dirty_nodes: vec![paragraph_id],
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: vec![target_part.clone()],
        }),
        (DropCapMode::None, Some(frame), body) => apply_remove_drop_cap(ctx, frame, body),
        (_, Some(frame), body) => apply_update_existing_drop_cap(ctx, frame, body, spec),
        (_, None, Some(body)) => apply_create_drop_cap(ctx, body, spec),
        (_, None, None) => Err(StoreRejection::NodeNotFound),
    }
}

#[cfg(test)]
mod tests {
    use rocx_contracts::ResourceLimits;

    use crate::errors::StoreRejection;
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
    };
    use crate::ops::{OoxmlProperty, TreeDocOp, find_element_in_part};
    use crate::package::OoxmlPackage;
    use crate::store::TreeDocumentStore;
    use crate::tree::OoxmlNode;

    fn make_pkg(doc_xml: &str) -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .expect("zip fixture");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("open fixture")
            .0
    }

    #[test]
    fn rejects_duplicate_property_names_and_coalesces_explicit_additive_rtl() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:rPr><w:rtl/></w:rPr><w:t>Shalom</w:t></w:r></w:p></w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(make_pkg(&doc));
        let p0 = store.index().paragraphs()[0];
        let rev0 = store.revision();

        // Duplicate local_name in SetRunProperties rejected cleanly with InvalidArgs.
        let dup_run = store.transact([TreeDocOp::SetRunProperties {
            paragraph_id: p0,
            start: 0,
            end: 6,
            properties: vec![OoxmlProperty::flag("b"), OoxmlProperty::val("b", "0")],
        }]);
        assert!(matches!(dup_run, Err(StoreRejection::InvalidArgs(_))));

        // Duplicate additive property name ("rtl") also rejected cleanly.
        let dup_rtl = store.transact([TreeDocOp::SetRunProperties {
            paragraph_id: p0,
            start: 0,
            end: 6,
            properties: vec![OoxmlProperty::flag("rtl"), OoxmlProperty::flag("rtl")],
        }]);
        assert!(matches!(dup_rtl, Err(StoreRejection::InvalidArgs(_))));

        // Duplicate local_name in SetParagraphProperties and SetParagraphMarkProperties rejected cleanly.
        let dup_ppr = store.transact([TreeDocOp::SetParagraphProperties {
            paragraph_id: p0,
            properties: vec![
                OoxmlProperty::val("jc", "left"),
                OoxmlProperty::val("jc", "right"),
            ],
            suppress_line_numbers: None,
            suppress_auto_hyphens: None,
        }]);
        assert!(matches!(dup_ppr, Err(StoreRejection::InvalidArgs(_))));

        let dup_mark = store.transact([TreeDocOp::SetParagraphMarkProperties {
            paragraph_id: p0,
            properties: vec![
                OoxmlProperty::val("sz", "20"),
                OoxmlProperty::val("sz", "24"),
            ],
        }]);
        assert!(matches!(dup_mark, Err(StoreRejection::InvalidArgs(_))));

        assert_eq!(store.revision(), rev0);
        assert!(!store.can_undo());

        // SetRunProperties with [flag("rtl")] on a run already carrying <w:rtl/> emits exactly one <w:rtl/>.
        store
            .transact([TreeDocOp::SetRunProperties {
                paragraph_id: p0,
                start: 0,
                end: 6,
                properties: vec![OoxmlProperty::flag("rtl")],
            }])
            .expect("explicit rtl on existing rtl succeeds");

        let p0_elem = find_element_in_part(store.package().main_part(), p0).unwrap();
        let run_elem = p0_elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("r"))
            .unwrap();
        let rpr_elem = run_elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("rPr"))
            .unwrap();
        let rtl_count = rpr_elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("rtl"))
            .count();
        assert_eq!(rtl_count, 1, "expected exactly one <w:rtl/> element");
    }

    #[test]
    fn formats_default_ns_properties_and_unlocked_inline_sdt_and_dir_wrappers() {
        // 1) Mutating an existing element in default-xmlns WML passes delta validation and D9.
        let default_ns_doc = format!(
            r#"<document xmlns="{WML_NS}"><body><p><pPr><jc val="left"/></pPr><r><rPr><sz val="20"/></rPr><t>Default</t></r></p></body></document>"#
        );
        let mut ns_store = TreeDocumentStore::new(make_pkg(&default_ns_doc));
        let p_ns = ns_store.index().paragraphs()[0];
        ns_store
            .transact([
                TreeDocOp::SetParagraphProperties {
                    paragraph_id: p_ns,
                    properties: vec![OoxmlProperty::val("jc", "center")],
                    suppress_line_numbers: None,
                    suppress_auto_hyphens: None,
                },
                TreeDocOp::SetRunProperties {
                    paragraph_id: p_ns,
                    start: 0,
                    end: 7,
                    properties: vec![OoxmlProperty::val("sz", "28"), OoxmlProperty::flag("b")],
                },
            ])
            .expect("default-ns property edits must succeed delta validation");

        // 2) SetRunProperties descends into unlocked inline w:sdt and w:dir wrappers.
        let wrapped_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
                <w:sdt><w:sdtPr><w:text/></w:sdtPr><w:sdtContent><w:r><w:t>Tag</w:t></w:r></w:sdtContent></w:sdt>
                <w:dir w:val="ltr"><w:r><w:t>Dir</w:t></w:r></w:dir>
            </w:p></w:body></w:document>"#
        );
        let mut wrap_store = TreeDocumentStore::new(make_pkg(&wrapped_doc));
        let p_wrap = wrap_store.index().paragraphs()[0];
        wrap_store
            .transact([TreeDocOp::SetRunProperties {
                paragraph_id: p_wrap,
                start: 1,
                end: 5,
                properties: vec![OoxmlProperty::flag("b")],
            }])
            .expect("SetRunProperties inside unlocked w:sdt + w:dir succeeds");
        let p_elem = find_element_in_part(wrap_store.package().main_part(), p_wrap).unwrap();
        let sdt = p_elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("sdt"))
            .unwrap();
        let sdt_content = sdt
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("sdtContent"))
            .unwrap();
        assert_eq!(
            sdt_content.children.len(),
            2,
            "w:sdtContent run must split at offset 1"
        );
    }

    #[test]
    fn set_run_language_updates_clears_sorts_schema_order_and_preserves_across_set_run_properties()
    {
        use crate::namespaces::property_order_rank;
        use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
        use crate::revision_view::project_final_paragraph_text;
        use crate::store::ImpactClass;

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Hello world</w:t></w:r></w:p></w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(make_pkg(&doc));
        let p0 = store.index().paragraphs()[0];

        // 1) Set w:lang (val, eastAsia, bidi) + w:noProof on [6, 11) ("world")
        let change = store
            .transact([TreeDocOp::SetRunLanguage {
                paragraph_id: p0,
                start: 6,
                end: 11,
                lang: Some(Some("de-DE".to_owned())),
                east_asia: Some(Some("ja-JP".to_owned())),
                bidi: Some(Some("ar-SA".to_owned())),
                no_proof: Some(true),
            }])
            .expect("set run language");
        assert_eq!(change.impact, ImpactClass::ParagraphLocal);

        let p_elem = find_element_in_part(store.package().main_part(), p0).unwrap();
        assert_eq!(project_final_paragraph_text(p_elem), "Hello world");
        let runs: Vec<_> = p_elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("r"))
            .collect();
        assert_eq!(runs.len(), 2);

        let rpr1 = runs[1]
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("rPr"))
            .unwrap();
        let names1: Vec<&str> = rpr1
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|e| e.local_name.as_ref())
            .collect();
        assert_eq!(names1, vec!["b", "noProof", "lang"]);
        // Verify CT_RPr ascending order
        let ranks: Vec<usize> = names1
            .iter()
            .map(|n| property_order_rank("rPr", &crate::namespaces::XmlNamespace::Wml, n).unwrap())
            .collect();
        assert!(ranks.windows(2).all(|w| w[0] < w[1]));

        let lang_elem = rpr1
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("lang"))
            .unwrap();
        assert_eq!(lang_elem.wml_attr("val"), Some("de-DE"));
        assert_eq!(lang_elem.wml_attr("eastAsia"), Some("ja-JP"));
        assert_eq!(lang_elem.wml_attr("bidi"), Some("ar-SA"));

        // 2) SetRunProperties on [6, 11) preserves both w:lang and w:noProof
        store
            .transact([TreeDocOp::SetRunProperties {
                paragraph_id: p0,
                start: 6,
                end: 11,
                properties: vec![OoxmlProperty::flag("i")],
            }])
            .expect("SetRunProperties preserves w:lang and w:noProof");
        let p_after_rpr = find_element_in_part(store.package().main_part(), p0).unwrap();
        let r1_after = p_after_rpr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("r"))
            .nth(1)
            .unwrap();
        let rpr1_after = r1_after
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("rPr"))
            .unwrap();
        let names_after: Vec<&str> = rpr1_after
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|e| e.local_name.as_ref())
            .collect();
        assert_eq!(names_after, vec!["i", "noProof", "lang"]);

        // 3) Partial clear keeps remaining attr, full clear removes <w:lang> and <w:noProof/> cleanly
        store
            .transact([TreeDocOp::SetRunLanguage {
                paragraph_id: p0,
                start: 6,
                end: 11,
                lang: Some(None),
                east_asia: None,
                bidi: Some(None),
                no_proof: Some(false),
            }])
            .expect("partial clear keeps eastAsia");
        let p_partial = find_element_in_part(store.package().main_part(), p0).unwrap();
        let r1_partial = p_partial
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("r"))
            .nth(1)
            .unwrap();
        let rpr_partial = r1_partial
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("rPr"))
            .unwrap();
        assert!(
            rpr_partial
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .all(|e| !e.is_wml("noProof"))
        );
        let lang_partial = rpr_partial
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("lang"))
            .unwrap();
        assert_eq!(lang_partial.wml_attr("val"), None);
        assert_eq!(lang_partial.wml_attr("eastAsia"), Some("ja-JP"));
        assert_eq!(lang_partial.wml_attr("bidi"), None);

        store
            .transact([TreeDocOp::SetRunLanguage {
                paragraph_id: p0,
                start: 6,
                end: 11,
                lang: None,
                east_asia: Some(None),
                bidi: None,
                no_proof: None,
            }])
            .expect("full clear removes <w:lang>");
        let p_cleared = find_element_in_part(store.package().main_part(), p0).unwrap();
        let r1_cleared = p_cleared
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("r"))
            .nth(1)
            .unwrap();
        let rpr_cleared = r1_cleared
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("rPr"))
            .unwrap();
        assert!(
            rpr_cleared
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .all(|e| !e.is_wml("lang"))
        );

        // 4) Validation & D9 roundtrip
        assert!(matches!(
            store.transact([TreeDocOp::SetRunLanguage {
                paragraph_id: p0,
                start: 3,
                end: 3,
                lang: Some(Some("en-US".to_owned())),
                east_asia: None,
                bidi: None,
                no_proof: None,
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
        assert!(matches!(
            store.transact([TreeDocOp::SetRunLanguage {
                paragraph_id: p0,
                start: 0,
                end: 5,
                lang: Some(Some("\0".to_owned())),
                east_asia: None,
                bidi: None,
                no_proof: None,
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));

        let saved = store.package().to_bytes().unwrap();
        let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            canonical_ooxml_fingerprint(reopened.main_part())
        );
        assert!(
            diff_semantic_digests(
                &semantic_digest(store.package()),
                &semantic_digest(&reopened)
            )
            .is_empty()
        );
    }

    #[test]
    fn r6_set_run_properties_accepts_and_preserves_rstyle_and_tab_alignment_num() {
        use crate::ops::{TabAlignment, TabLeader, TabStopWrite};

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Styled</w:t></w:r></w:p></w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(make_pkg(&doc));
        let p0 = store.index().paragraphs()[0];

        store
            .transact([
                TreeDocOp::SetRunProperties {
                    paragraph_id: p0,
                    start: 0,
                    end: 6,
                    properties: vec![OoxmlProperty::val("rStyle", "Emphasis")],
                },
                TreeDocOp::SetParagraphMarkProperties {
                    paragraph_id: p0,
                    properties: vec![OoxmlProperty::val("rStyle", "Emphasis")],
                },
                TreeDocOp::SetParagraphTabStops {
                    paragraph_id: p0,
                    stops: vec![TabStopWrite {
                        position_twips: 1440,
                        alignment: TabAlignment::Num,
                        leader: TabLeader::None,
                    }],
                    in_force_positions_twips: Vec::new(),
                },
            ])
            .expect("R6 rStyle and TabAlignment::Num must be accepted");

        // Omitting rStyle in a follow-up SetRunProperties must still preserve existing rStyle.
        store
            .transact([TreeDocOp::SetRunProperties {
                paragraph_id: p0,
                start: 0,
                end: 6,
                properties: vec![OoxmlProperty::flag("b")],
            }])
            .expect("follow-up bold preserves rStyle");

        let xml = String::from_utf8(
            crate::serialize::serialize_ooxml_part(store.package().main_part()).unwrap(),
        )
        .unwrap();
        assert!(xml.contains(r#"<w:rStyle w:val="Emphasis"/>"#));
        assert!(xml.contains(r#"<w:b/>"#));
        assert!(xml.contains(r#"<w:tab w:pos="1440" w:val="num"/>"#));
    }

    #[test]
    fn w14_rpr_children_sort_before_rpr_change_deterministically() {
        use crate::namespaces::{W14_NS, XmlNamespace};

        let doc = format!(
            concat!(
                r#"<w:document xmlns:w="{wml}" xmlns:w14="{w14}"><w:body><w:p><w:r><w:rPr>"#,
                r#"<w:rPrChange w:id="1" w:author="Ada"/>"#,
                r#"<w14:stylisticSets/>"#,
                r#"<w:sz w:val="24"/>"#,
                r#"<w14:numForm w14:val="oldStyle"/>"#,
                r#"<w:b/>"#,
                r#"<w14:ligatures w14:val="standardContextual"/>"#,
                r#"<w:rFonts w:ascii="Georgia"/>"#,
                r#"<w14:cntxtAlts w14:val="1"/>"#,
                r#"<w14:numSpacing w14:val="tabular"/>"#,
                r#"<w14:shadow/>"#,
                r#"<w14:unmodeled/>"#,
                r#"</w:rPr><w:t>Typo</w:t></w:r></w:p></w:body></w:document>"#
            ),
            wml = WML_NS,
            w14 = W14_NS,
        );
        let store = TreeDocumentStore::new(make_pkg(&doc));
        let p0 = store.index().paragraphs()[0];
        let p_elem = find_element_in_part(store.package().main_part(), p0).unwrap();
        let rpr = p_elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("r"))
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("rPr"))
            .unwrap();

        let sorted = super::sort_property_children("rPr", rpr.children.to_vec());
        let names: Vec<(&str, &str)> = sorted
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|e| {
                let ns = if e.namespace == XmlNamespace::Wml {
                    "w"
                } else if e.namespace == XmlNamespace::W14 {
                    "w14"
                } else {
                    "other"
                };
                (ns, e.local_name.as_ref())
            })
            .collect();

        assert_eq!(
            names,
            vec![
                ("w", "rFonts"),
                ("w", "b"),
                ("w", "sz"),
                ("w14", "shadow"),
                ("w14", "ligatures"),
                ("w14", "numForm"),
                ("w14", "numSpacing"),
                ("w14", "stylisticSets"),
                ("w14", "cntxtAlts"),
                ("w14", "unmodeled"),
                ("w", "rPrChange"),
            ]
        );
    }

    #[test]
    fn run_typography_w14_and_variable_axes_roundtrip_undo_and_validate() {
        use rocx_contracts::{
            FontVariationCoord, OpenTypeFeatureSettings, OpenTypeLigatures, OpenTypeNumForm,
            OpenTypeNumSpacing,
        };

        use crate::namespaces::{MC_NS, ROCX_EXT_NS, W14_NS, XmlNamespace};
        use crate::package_edit::validate_package_invariants;
        use crate::{read_rpr_opentype, read_rpr_variations};

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Typography sample</w:t></w:r></w:p></w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(make_pkg(&doc));
        let p0 = store.index().paragraphs()[0];

        let target_ot = OpenTypeFeatureSettings {
            ligatures: Some(OpenTypeLigatures::StandardContextual),
            num_form: OpenTypeNumForm::OldStyle,
            num_spacing: OpenTypeNumSpacing::Tabular,
            contextual_alternates: Some(true),
            stylistic_sets: (1 << 0) | (1 << 3) | (1 << 19),
        };
        let target_vars = vec![
            FontVariationCoord::new(*b"wght", 650.0).unwrap(),
            FontVariationCoord::new(*b"wdth", 92.5).unwrap(),
        ];

        store
            .transact([TreeDocOp::SetRunTypography {
                paragraph_id: p0,
                start: 0,
                end: 10,
                opentype: Some(target_ot),
                variations: Some(target_vars.clone()),
                char_scale_pct: Some(Some(125)),
                kerning_min_half_pt: Some(Some(24)),
            }])
            .expect("SetRunTypography succeeds");

        validate_package_invariants(store.package()).expect("valid package after SetRunTypography");
        let root = &store.package().main_part().root;
        assert!(
            root.namespace_bindings()
                .iter()
                .any(|b| b.namespace == XmlNamespace::W14)
        );
        assert!(
            root.namespace_bindings()
                .iter()
                .any(|b| b.namespace.as_str() == ROCX_EXT_NS)
        );
        assert!(root.attr(&XmlNamespace::Mc, "Ignorable").is_some());

        let xml = String::from_utf8(
            crate::serialize::serialize_ooxml_part(store.package().main_part()).unwrap(),
        )
        .unwrap();
        assert!(xml.contains(W14_NS), "{xml}");
        assert!(xml.contains(ROCX_EXT_NS), "{xml}");
        assert!(xml.contains(MC_NS), "{xml}");
        assert!(xml.contains(r#"<w:w w:val="125"/>"#), "{xml}");
        assert!(xml.contains(r#"<w:kern w:val="24"/>"#), "{xml}");
        assert!(
            xml.contains(r#"<w14:ligatures w14:val="standardContextual"/>"#),
            "{xml}"
        );
        assert!(
            xml.contains(r#"<w14:numForm w14:val="oldStyle"/>"#),
            "{xml}"
        );
        assert!(
            xml.contains(r#"<w14:numSpacing w14:val="tabular"/>"#),
            "{xml}"
        );
        assert!(xml.contains(r#"<w14:cntxtAlts w14:val="1"/>"#), "{xml}");
        assert!(
            xml.contains(r#"<w14:styleSet w14:id="1" w14:val="on"/>"#),
            "{xml}"
        );
        assert!(
            xml.contains(r#"<w14:styleSet w14:id="4" w14:val="on"/>"#),
            "{xml}"
        );
        assert!(
            xml.contains(r#"<w14:styleSet w14:id="20" w14:val="on"/>"#),
            "{xml}"
        );
        assert!(xml.contains(r#"<rocx:fontVars><rocx:axis tag="wght" val="650"/><rocx:axis tag="wdth" val="92.5"/></rocx:fontVars>"#), "{xml}");

        // Save/reopen round-trip and read helpers.
        let saved = store.package().to_bytes().unwrap();
        let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
        validate_package_invariants(&reopened).expect("reopened valid");
        let p_reopened = find_element_in_part(reopened.main_part(), p0).unwrap();
        let r0_rpr = p_reopened
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("r"))
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("rPr"))
            .unwrap();
        assert_eq!(read_rpr_opentype(r0_rpr), target_ot);
        assert_eq!(read_rpr_variations(r0_rpr), target_vars);

        // Undo & Redo atomically.
        assert!(store.undo().is_some());
        validate_package_invariants(store.package()).expect("valid after undo");
        let p_undone = find_element_in_part(store.package().main_part(), p0).unwrap();
        let has_rpr_undone = p_undone
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("r"))
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("rPr"));
        assert!(!has_rpr_undone);

        assert!(store.redo().is_some());
        validate_package_invariants(store.package()).expect("valid after redo");
        let p_redone = find_element_in_part(store.package().main_part(), p0).unwrap();
        let r0_rpr_redone = p_redone
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("r"))
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("rPr"))
            .unwrap();
        assert_eq!(read_rpr_opentype(r0_rpr_redone), target_ot);
        assert_eq!(read_rpr_variations(r0_rpr_redone), target_vars);

        // Clear back to defaults cleanly.
        store
            .transact([TreeDocOp::SetRunTypography {
                paragraph_id: p0,
                start: 0,
                end: 10,
                opentype: Some(OpenTypeFeatureSettings::default()),
                variations: Some(Vec::new()),
                char_scale_pct: Some(None),
                kerning_min_half_pt: Some(None),
            }])
            .expect("clear typography");
        let p_cleared = find_element_in_part(store.package().main_part(), p0).unwrap();
        let r0_cleared = p_cleared
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("r"))
            .unwrap();
        assert!(
            r0_cleared
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .all(|e| !e.is_wml("rPr"))
        );

        // Validation guards, SDT content locks, and revision markup rejection.
        verify_run_typography_guards(&mut store, p0);
    }

    fn verify_run_typography_guards(store: &mut TreeDocumentStore, p0: rocx_contracts::NodeId) {
        use rocx_contracts::{
            FontVariationCoord, MAX_VARIATION_AXES, OpenTypeFeatureSettings, OpenTypeLigatures,
        };
        assert!(matches!(
            store.transact([TreeDocOp::SetRunTypography {
                paragraph_id: p0,
                start: 0,
                end: 5,
                opentype: None,
                variations: None,
                char_scale_pct: Some(Some(601)),
                kerning_min_half_pt: None,
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));
        assert!(matches!(
            store.transact([TreeDocOp::SetRunTypography {
                paragraph_id: p0,
                start: 0,
                end: 5,
                opentype: None,
                variations: Some(vec![
                    FontVariationCoord::new(*b"wght", 500.0).unwrap();
                    MAX_VARIATION_AXES + 1
                ]),
                char_scale_pct: None,
                kerning_min_half_pt: None,
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));

        let guarded_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:sdt>
      <w:sdtPr><w:lock w:val="sdtContentLocked"/></w:sdtPr>
      <w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent>
    </w:sdt>
    <w:p><w:ins w:id="1" w:author="A"><w:r><w:t>Tracked</w:t></w:r></w:ins></w:p>
  </w:body>
</w:document>"#
        );
        let mut guarded = TreeDocumentStore::new(make_pkg(&guarded_xml));
        let locked_pid = guarded.index().paragraphs()[0];
        let rev_pid = guarded.index().paragraphs()[1];
        assert!(matches!(
            guarded.transact([TreeDocOp::SetRunTypography {
                paragraph_id: locked_pid,
                start: 0,
                end: 6,
                opentype: Some(OpenTypeFeatureSettings {
                    ligatures: Some(OpenTypeLigatures::All),
                    ..OpenTypeFeatureSettings::default()
                }),
                variations: None,
                char_scale_pct: None,
                kerning_min_half_pt: None,
            }]),
            Err(StoreRejection::ContentControlLocked)
        ));
        assert!(matches!(
            guarded.transact([TreeDocOp::SetRunTypography {
                paragraph_id: rev_pid,
                start: 0,
                end: 7,
                opentype: Some(OpenTypeFeatureSettings {
                    ligatures: Some(OpenTypeLigatures::Standard),
                    ..OpenTypeFeatureSettings::default()
                }),
                variations: None,
                char_scale_pct: None,
                kerning_min_half_pt: None,
            }]),
            Err(StoreRejection::TrackedChangesUnsupported)
        ));
    }

    #[test]
    fn drop_cap_split_update_and_remove_roundtrip_word_frame_pr_atomically() {
        use crate::{
            TreeDocumentStore, project_final_paragraph_text, read_drop_cap_spec,
            validate_package_invariants,
        };
        use rocx_contracts::{DropCapMode, DropCapSpec};

        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:r><w:t>Lorem ipsum dolor</w:t></w:r></w:p>
    <w:p><w:r><w:t>e&#x0301;clair</w:t></w:r></w:p>
    <w:p><w:r><w:t>&#x1F469;&#x200D;&#x1F52C;Science</w:t></w:r></w:p>
    <w:p/>
    <w:tbl>
      <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
      <w:tr><w:tc><w:p/></w:tc></w:tr>
    </w:tbl>
  </w:body>
</w:document>"#
        );
        let mut store = TreeDocumentStore::new(make_pkg(&xml));
        let orig_paras = store.index().paragraphs().to_vec();
        let p_plain = orig_paras[0];
        let p_accent = orig_paras[1];
        let p_emoji = orig_paras[2];
        let p_empty = orig_paras[3];
        let p_cell_empty = orig_paras[4];

        // 1. Apply Dropped drop cap onto plain paragraph.
        let spec_drop = DropCapSpec {
            mode: DropCapMode::Dropped,
            lines: 3,
            distance_twips: 144,
            char_count: 1,
            font_family: Some("Georgia".to_owned()),
        };
        let change = store
            .transact([TreeDocOp::SetDropCap {
                paragraph_id: p_plain,
                spec: spec_drop.clone(),
            }])
            .expect("apply drop cap on plain paragraph");
        assert_eq!(change.created_nodes.len(), 1);
        validate_package_invariants(store.package()).expect("valid package after apply");

        let frame_id = change.created_nodes[0];
        let paras_after = store.index().paragraphs().to_vec();
        assert_eq!(paras_after[0], frame_id);
        assert_eq!(paras_after[1], p_plain);

        let frame_el =
            find_element_in_part(store.package().main_part(), frame_id).expect("frame element");
        let body_el =
            find_element_in_part(store.package().main_part(), p_plain).expect("body element");
        assert_eq!(project_final_paragraph_text(frame_el), "L");
        assert_eq!(project_final_paragraph_text(body_el), "orem ipsum dolor");
        assert_eq!(read_drop_cap_spec(frame_el), Some(spec_drop.clone()));

        let xml_after =
            String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
                .unwrap();
        assert!(
            xml_after.contains(r#"w:dropCap="drop""#)
                && xml_after.contains(r#"w:lines="3""#)
                && xml_after.contains(r#"w:hSpace="144""#)
                && xml_after.contains(r#"w:wrap="around""#)
                && xml_after.contains(r#"w:vAnchor="text""#)
                && xml_after.contains(r#"w:hAnchor="text""#),
            "expected ECMA-376 framePr dropCap XML, got: {xml_after}"
        );

        // 2. Update char_count & mode on existing drop cap (targeting either frame or body).
        let spec_margin = DropCapSpec {
            mode: DropCapMode::InMargin,
            lines: 4,
            distance_twips: 72,
            char_count: 3,
            font_family: None,
        };
        store
            .transact([TreeDocOp::SetDropCap {
                paragraph_id: p_plain,
                spec: spec_margin.clone(),
            }])
            .expect("update drop cap to InMargin 3 chars");
        validate_package_invariants(store.package()).expect("valid package after update");

        let frame_updated =
            find_element_in_part(store.package().main_part(), frame_id).expect("updated frame");
        let body_updated =
            find_element_in_part(store.package().main_part(), p_plain).expect("updated body");
        assert_eq!(project_final_paragraph_text(frame_updated), "Lor");
        assert_eq!(project_final_paragraph_text(body_updated), "em ipsum dolor");
        assert_eq!(read_drop_cap_spec(frame_updated), Some(spec_margin.clone()));

        // 3. Remove drop cap atomically (merges runs back and deletes frame paragraph).
        let remove_change = store
            .transact([TreeDocOp::SetDropCap {
                paragraph_id: frame_id,
                spec: DropCapSpec::default(),
            }])
            .expect("remove drop cap");
        assert_eq!(remove_change.deleted_nodes, vec![frame_id]);
        validate_package_invariants(store.package()).expect("valid package after remove");
        assert_eq!(store.index().paragraphs().len(), orig_paras.len());
        let restored =
            find_element_in_part(store.package().main_part(), p_plain).expect("restored body");
        assert_eq!(project_final_paragraph_text(restored), "Lorem ipsum dolor");

        // Undo remove restores the 3-char InMargin drop cap; undo update restores 1-char Dropped;
        // undo apply restores original; redo re-applies cleanly.
        assert!(store.undo().is_some());
        assert_eq!(
            project_final_paragraph_text(
                find_element_in_part(store.package().main_part(), frame_id).unwrap()
            ),
            "Lor"
        );
        assert!(store.redo().is_some());
        assert_eq!(
            project_final_paragraph_text(
                find_element_in_part(store.package().main_part(), p_plain).unwrap()
            ),
            "Lorem ipsum dolor"
        );

        // 4. Multi-codepoint accented letter and ZWJ emoji grapheme cluster splitting.
        let ch_acc = store
            .transact([TreeDocOp::SetDropCap {
                paragraph_id: p_accent,
                spec: DropCapSpec {
                    mode: DropCapMode::Dropped,
                    lines: 2,
                    distance_twips: 0,
                    char_count: 1,
                    font_family: None,
                },
            }])
            .expect("accented grapheme drop cap");
        let f_acc =
            find_element_in_part(store.package().main_part(), ch_acc.created_nodes[0]).unwrap();
        let b_acc = find_element_in_part(store.package().main_part(), p_accent).unwrap();
        assert_eq!(project_final_paragraph_text(f_acc), "e\u{0301}");
        assert_eq!(project_final_paragraph_text(b_acc), "clair");

        let ch_em = store
            .transact([TreeDocOp::SetDropCap {
                paragraph_id: p_emoji,
                spec: DropCapSpec {
                    mode: DropCapMode::Dropped,
                    lines: 2,
                    distance_twips: 0,
                    char_count: 1,
                    font_family: None,
                },
            }])
            .expect("emoji grapheme drop cap");
        let f_em =
            find_element_in_part(store.package().main_part(), ch_em.created_nodes[0]).unwrap();
        let b_em = find_element_in_part(store.package().main_part(), p_emoji).unwrap();
        assert_eq!(
            project_final_paragraph_text(f_em),
            "\u{1F469}\u{200D}\u{1F52C}"
        );
        assert_eq!(project_final_paragraph_text(b_em), "Science");

        // 5. Reject empty body paragraph and empty table-cell paragraph cleanly.
        assert!(
            store
                .transact([TreeDocOp::SetDropCap {
                    paragraph_id: p_empty,
                    spec: spec_drop.clone(),
                }])
                .is_err()
        );
        assert!(
            store
                .transact([TreeDocOp::SetDropCap {
                    paragraph_id: p_cell_empty,
                    spec: spec_drop,
                }])
                .is_err()
        );
        validate_package_invariants(store.package()).expect("final package valid");
    }

    #[test]
    fn drop_cap_rejects_locked_sdt_revisions_and_handles_standalone() {
        use crate::{
            TreeDocumentStore, project_final_paragraph_text, read_drop_cap_spec,
            validate_package_invariants,
        };
        use rocx_contracts::{DropCapMode, DropCapSpec};

        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:r><w:t>Hello</w:t></w:r></w:p>
    <w:sdt><w:sdtPr><w:lock w:val="sdtContentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent></w:sdt>
    <w:p><w:ins w:id="1" w:author="A"><w:r><w:t>Tracked</w:t></w:r></w:ins></w:p>
  </w:body>
</w:document>"#
        );
        let mut store = TreeDocumentStore::new(make_pkg(&xml));
        let paras = store.index().paragraphs().to_vec();
        let p_short = paras[0];
        let p_locked = paras[1];
        let p_rev = paras[2];

        // Char count covering entire short paragraph converts in-place into standalone drop cap.
        let standalone_spec = DropCapSpec {
            mode: DropCapMode::Dropped,
            lines: 2,
            distance_twips: 72,
            char_count: 5,
            font_family: None,
        };
        store
            .transact([TreeDocOp::SetDropCap {
                paragraph_id: p_short,
                spec: standalone_spec.clone(),
            }])
            .expect("standalone drop cap");
        let p_short_el = find_element_in_part(store.package().main_part(), p_short).unwrap();
        assert_eq!(read_drop_cap_spec(p_short_el), Some(standalone_spec));

        // Reducing standalone char_count splits out a following body paragraph, then Mode::None clears.
        store
            .transact([TreeDocOp::SetDropCap {
                paragraph_id: p_short,
                spec: DropCapSpec {
                    mode: DropCapMode::InMargin,
                    lines: 3,
                    distance_twips: 0,
                    char_count: 1,
                    font_family: Some("Times New Roman".to_owned()),
                },
            }])
            .expect("split standalone drop cap");
        let split_paras = store.index().paragraphs().to_vec();
        assert_eq!(split_paras.len(), paras.len() + 1);
        store
            .transact([TreeDocOp::SetDropCap {
                paragraph_id: p_short,
                spec: DropCapSpec::default(),
            }])
            .expect("merge back standalone drop cap");
        assert_eq!(store.index().paragraphs().len(), paras.len());
        let restored = find_element_in_part(store.package().main_part(), split_paras[1]).unwrap();
        assert_eq!(project_final_paragraph_text(restored), "Hello");

        // Reject locked SDT and tracked changes.
        assert!(matches!(
            store.transact([TreeDocOp::SetDropCap {
                paragraph_id: p_locked,
                spec: DropCapSpec {
                    mode: DropCapMode::Dropped,
                    ..DropCapSpec::default()
                },
            }]),
            Err(StoreRejection::ContentControlLocked)
        ));
        assert!(matches!(
            store.transact([TreeDocOp::SetDropCap {
                paragraph_id: p_rev,
                spec: DropCapSpec {
                    mode: DropCapMode::Dropped,
                    ..DropCapSpec::default()
                },
            }]),
            Err(StoreRejection::TrackedChangesUnsupported)
        ));
        validate_package_invariants(store.package()).expect("final package valid");
    }

    #[test]
    fn drop_cap_pairing_skips_range_and_proof_markers_between_frame_and_body() {
        use crate::{
            TreeDocumentStore, project_final_paragraph_text, read_drop_cap_spec,
            validate_package_invariants,
        };
        use rocx_contracts::{DropCapMode, DropCapSpec};

        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p>
      <w:pPr><w:framePr w:dropCap="drop" w:lines="3" w:hSpace="0" w:wrap="around" w:vAnchor="text" w:hAnchor="text"/></w:pPr>
      <w:r><w:rPr><w:rFonts w:ascii="Georgia" w:hAnsi="Georgia" w:cs="Georgia"/></w:rPr><w:t>L</w:t></w:r>
    </w:p>
    <w:bookmarkStart w:id="0" w:name="_GoBack"/>
    <w:bookmarkEnd w:id="0"/>
    <w:proofErr w:type="spellStart"/>
    <w:p><w:r><w:t>orem ipsum</w:t></w:r></w:p>
    <w:proofErr w:type="spellEnd"/>
  </w:body>
</w:document>"#
        );
        let mut store = TreeDocumentStore::new(make_pkg(&xml));
        let paras = store.index().paragraphs().to_vec();
        assert_eq!(paras.len(), 2);
        let frame_id = paras[0];
        let body_id = paras[1];

        // Update targeting body_id must pair across intervening markers (not create a 3rd para).
        store
            .transact([TreeDocOp::SetDropCap {
                paragraph_id: body_id,
                spec: DropCapSpec {
                    mode: DropCapMode::InMargin,
                    lines: 4,
                    distance_twips: 72,
                    char_count: 3,
                    font_family: None,
                },
            }])
            .expect("update paired drop cap across markers");
        assert_eq!(store.index().paragraphs().len(), 2);
        let frame_el = find_element_in_part(store.package().main_part(), frame_id).unwrap();
        let body_el = find_element_in_part(store.package().main_part(), body_id).unwrap();
        assert_eq!(project_final_paragraph_text(frame_el), "Lor");
        assert_eq!(project_final_paragraph_text(body_el), "em ipsum");
        assert_eq!(
            read_drop_cap_spec(frame_el).map(|s| s.mode),
            Some(DropCapMode::InMargin)
        );

        // Removing targeting body_id must merge frame back into body and delete frame_id.
        let rm = store
            .transact([TreeDocOp::SetDropCap {
                paragraph_id: body_id,
                spec: DropCapSpec::default(),
            }])
            .expect("remove paired drop cap across markers");
        assert_eq!(rm.deleted_nodes, vec![frame_id]);
        assert_eq!(store.index().paragraphs().len(), 1);
        let merged = find_element_in_part(store.package().main_part(), body_id).unwrap();
        assert_eq!(project_final_paragraph_text(merged), "Lorem ipsum");
        validate_package_invariants(store.package()).expect("valid package");
    }

    #[test]
    fn drop_cap_shrink_and_remove_strip_frame_font_override_from_restored_body_chars() {
        use crate::{TreeDocumentStore, project_final_paragraph_text, validate_package_invariants};
        use rocx_contracts::{DropCapMode, DropCapSpec};

        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:r><w:t>Lorem ipsum</w:t></w:r></w:p>
    <w:p><w:r><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri" w:cs="Calibri"/></w:rPr><w:t>Calibri text</w:t></w:r></w:p>
  </w:body>
</w:document>"#
        );
        let mut store = TreeDocumentStore::new(make_pkg(&xml));
        let paras = store.index().paragraphs().to_vec();
        let p_plain = paras[0];
        let p_calibri = paras[1];

        let has_rfonts = |para: &crate::OoxmlElement, family: &str| -> bool {
            para.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.is_wml("r"))
                .any(|r| {
                    r.children
                        .iter()
                        .filter_map(OoxmlNode::as_element)
                        .filter(|e| e.is_wml("rPr"))
                        .any(|rpr| {
                            rpr.children
                                .iter()
                                .filter_map(OoxmlNode::as_element)
                                .any(|rf| {
                                    rf.is_wml("rFonts") && rf.wml_attr("ascii") == Some(family)
                                })
                        })
                })
        };

        // 1. 3-char Georgia drop cap on unstyled paragraph -> shrink to 1 char.
        store
            .transact([TreeDocOp::SetDropCap {
                paragraph_id: p_plain,
                spec: DropCapSpec {
                    mode: DropCapMode::Dropped,
                    lines: 3,
                    distance_twips: 0,
                    char_count: 3,
                    font_family: Some("Georgia".to_owned()),
                },
            }])
            .expect("apply 3-char Georgia drop cap");
        store
            .transact([TreeDocOp::SetDropCap {
                paragraph_id: p_plain,
                spec: DropCapSpec {
                    mode: DropCapMode::Dropped,
                    lines: 3,
                    distance_twips: 0,
                    char_count: 1,
                    font_family: Some("Georgia".to_owned()),
                },
            }])
            .expect("shrink drop cap to 1 char");
        let body_after_shrink = find_element_in_part(store.package().main_part(), p_plain).unwrap();
        assert_eq!(
            project_final_paragraph_text(body_after_shrink),
            "orem ipsum"
        );
        assert!(
            !has_rfonts(body_after_shrink, "Georgia"),
            "restored body characters 'or' must not retain Georgia rFonts after shrinking drop cap"
        );

        // Removing drop cap must also strip Georgia from restored 'L'.
        store
            .transact([TreeDocOp::SetDropCap {
                paragraph_id: p_plain,
                spec: DropCapSpec::default(),
            }])
            .expect("remove drop cap");
        let body_after_remove = find_element_in_part(store.package().main_part(), p_plain).unwrap();
        assert_eq!(
            project_final_paragraph_text(body_after_remove),
            "Lorem ipsum"
        );
        assert!(
            !has_rfonts(body_after_remove, "Georgia"),
            "restored 'L' must not retain Georgia rFonts after removing drop cap"
        );

        // 2. Paragraph whose normal body runs use Calibri -> Georgia drop cap -> shrink & remove restores Calibri.
        store
            .transact([TreeDocOp::SetDropCap {
                paragraph_id: p_calibri,
                spec: DropCapSpec {
                    mode: DropCapMode::Dropped,
                    lines: 3,
                    distance_twips: 0,
                    char_count: 3,
                    font_family: Some("Georgia".to_owned()),
                },
            }])
            .expect("apply 3-char Georgia drop cap on Calibri para");
        store
            .transact([TreeDocOp::SetDropCap {
                paragraph_id: p_calibri,
                spec: DropCapSpec {
                    mode: DropCapMode::Dropped,
                    lines: 3,
                    distance_twips: 0,
                    char_count: 1,
                    font_family: Some("Georgia".to_owned()),
                },
            }])
            .expect("shrink Calibri drop cap to 1 char");
        let calibri_shrunk = find_element_in_part(store.package().main_part(), p_calibri).unwrap();
        assert!(!has_rfonts(calibri_shrunk, "Georgia"));
        assert!(has_rfonts(calibri_shrunk, "Calibri"));
        validate_package_invariants(store.package()).expect("valid package");
    }

    #[test]
    fn clear_paragraph_mark_typography_strips_w14_and_font_vars_preserving_ppr() {
        use crate::namespaces::{MC_NS, ROCX_EXT_NS, W14_NS};
        use crate::{
            TreeDocumentStore, read_rpr_opentype, read_rpr_variations, validate_package_invariants,
        };
        use rocx_contracts::OpenTypeFeatureSettings;

        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:w14="{W14_NS}" xmlns:rocx="{ROCX_EXT_NS}" mc:Ignorable="w14 rocx">
  <w:body>
    <w:p>
      <w:pPr>
        <w:jc w:val="center"/>
        <w:rPr>
          <w:b/>
          <w:w w:val="120"/>
          <w14:ligatures w14:val="standard"/>
          <rocx:fontVars><rocx:axis tag="wght" val="650"/></rocx:fontVars>
        </w:rPr>
      </w:pPr>
    </w:p>
  </w:body>
</w:document>"#
        );
        let mut store = TreeDocumentStore::new(make_pkg(&xml));
        let p0 = store.index().paragraphs()[0];
        store
            .transact([
                TreeDocOp::SetParagraphMarkProperties {
                    paragraph_id: p0,
                    properties: Vec::new(),
                },
                TreeDocOp::ClearParagraphMarkTypography { paragraph_id: p0 },
            ])
            .expect("clear paragraph mark props and typography");
        let p0_el = find_element_in_part(store.package().main_part(), p0).unwrap();
        let ppr = p0_el
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("pPr"))
            .expect("pPr preserved for w:jc");
        assert!(
            ppr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.is_wml("jc"))
        );
        let mark_rpr = ppr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("rPr"));
        assert!(
            mark_rpr.is_none_or(|el| {
                read_rpr_opentype(el) == OpenTypeFeatureSettings::default()
                    && read_rpr_variations(el).is_empty()
                    && el.children.is_empty()
            }),
            "expected empty mark rPr stripped, got: {mark_rpr:?}"
        );
        validate_package_invariants(store.package()).expect("valid package");
    }

    #[test]
    fn set_document_language_matches_per_paragraph_and_enforces_locks_and_scales_linearly() {
        use crate::{TreeDocumentStore, validate_package_invariants};

        let doc_head = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">"#
        );
        let xml = format!(
            "{doc_head}<w:body>
    <w:p><w:r><w:t>Hello</w:t></w:r><w:hyperlink r:id=\"rId1\"><w:r><w:t>Link</w:t></w:r></w:hyperlink></w:p>
    <w:p/>
    <w:tbl><w:tr><w:tc><w:p><w:r><w:rPr><w:lang w:val=\"de-DE\" w:bidi=\"ar-SA\"/><w:noProof/></w:rPr><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
  </w:body></w:document>"
        );
        let mut store_doc = TreeDocumentStore::new(make_pkg(&xml));
        let mut store_ref = TreeDocumentStore::new(make_pkg(&xml));

        let per_para_ops: Vec<TreeDocOp> = store_ref
            .index()
            .paragraphs()
            .iter()
            .filter_map(|&pid| {
                let p = find_element_in_part(store_ref.package().main_part(), pid)?;
                let len = crate::ops::text::paragraph_utf16_len(p);
                (len > 0).then(|| TreeDocOp::SetRunLanguage {
                    paragraph_id: pid,
                    start: 0,
                    end: len,
                    lang: Some(Some("en-GB".to_owned())),
                    east_asia: None,
                    bidi: Some(None),
                    no_proof: Some(false),
                })
            })
            .collect();
        store_ref.transact(per_para_ops).expect("per-para ops");

        let change = store_doc
            .transact([TreeDocOp::SetDocumentLanguage {
                lang: Some(Some("en-GB".to_owned())),
                east_asia: None,
                bidi: Some(None),
                no_proof: Some(false),
            }])
            .expect("single-pass set document language");
        assert_eq!(change.dirty_nodes.len(), 2);
        assert_eq!(
            String::from_utf8(
                crate::serialize_ooxml_part(store_doc.package().main_part()).unwrap()
            )
            .unwrap(),
            String::from_utf8(
                crate::serialize_ooxml_part(store_ref.package().main_part()).unwrap()
            )
            .unwrap()
        );

        let locked_xml = format!(
            "{doc_head}<w:body>
    <w:sdt><w:sdtPr><w:lock w:val=\"sdtContentLocked\"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent></w:sdt>
  </w:body></w:document>"
        );
        let mut locked_store = TreeDocumentStore::new(make_pkg(&locked_xml));
        assert!(matches!(
            locked_store.transact([TreeDocOp::SetDocumentLanguage {
                lang: Some(Some("en-GB".to_owned())),
                east_asia: None,
                bidi: None,
                no_proof: None,
            }]),
            Err(crate::StoreRejection::ContentControlLocked)
        ));

        let mut many_body = String::new();
        for idx in 0..2000 {
            many_body.push_str(&format!("<w:p><w:r><w:t>Paragraph {idx}</w:t></w:r></w:p>"));
        }
        let many_xml = format!("{doc_head}<w:body>{many_body}</w:body></w:document>");
        let mut many_store = TreeDocumentStore::new(make_pkg(&many_xml));
        let start = std::time::Instant::now();
        let bulk_change = many_store
            .transact([TreeDocOp::SetDocumentLanguage {
                lang: Some(Some("en-GB".to_owned())),
                east_asia: None,
                bidi: None,
                no_proof: None,
            }])
            .expect("bulk 2000 para set document language");
        assert_eq!(bulk_change.dirty_nodes.len(), 2000);
        assert!(
            start.elapsed() < std::time::Duration::from_secs(2),
            "expected linear SetDocumentLanguage on 2000 paragraphs, took {:?}",
            start.elapsed()
        );
        validate_package_invariants(many_store.package()).expect("valid 2000-para package");
    }

    #[test]
    fn set_emphasis_mark_and_undo_preserve_schema_order() {
        use crate::validate_package_invariants;
        let doc_head = format!(r#"<w:document xmlns:w="{WML_NS}">"#);
        let xml = format!(
            "{doc_head}<w:body><w:p><w:r><w:rPr><w:b/><w:sz w:val=\"24\"/></w:rPr><w:t>漢字テスト</w:t></w:r></w:p></w:body></w:document>"
        );
        let mut store = TreeDocumentStore::new(make_pkg(&xml));
        let pid = store.index().paragraphs()[0];
        store
            .transact([TreeDocOp::SetEmphasisMark {
                paragraph_id: pid,
                start: 0,
                end: 2,
                mark: rocx_contracts::EmphasisMark::Dot,
            }])
            .expect("apply dot emphasis mark");
        let after_dot =
            String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
                .unwrap();
        assert!(after_dot.contains(r#"<w:em w:val="dot"/>"#));
        validate_package_invariants(store.package()).expect("valid after dot");

        store
            .transact([TreeDocOp::SetEmphasisMark {
                paragraph_id: pid,
                start: 0,
                end: 2,
                mark: rocx_contracts::EmphasisMark::UnderDot,
            }])
            .expect("replace with underDot");
        let after_under =
            String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
                .unwrap();
        assert!(after_under.contains(r#"<w:em w:val="underDot"/>"#));
        assert!(!after_under.contains(r#"w:val="dot""#));

        store
            .transact([TreeDocOp::SetEmphasisMark {
                paragraph_id: pid,
                start: 0,
                end: 2,
                mark: rocx_contracts::EmphasisMark::None,
            }])
            .expect("clear emphasis mark");
        let after_none =
            String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
                .unwrap();
        assert!(!after_none.contains("<w:em"));
        validate_package_invariants(store.package()).expect("valid after none");

        assert!(store.undo().is_some());
        let undone_xml =
            String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
                .unwrap();
        assert!(undone_xml.contains(r#"<w:em w:val="underDot"/>"#));
        assert!(store.redo().is_some());
        let redone_xml =
            String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
                .unwrap();
        assert!(!redone_xml.contains("<w:em"));
    }

    #[test]
    fn insert_update_remove_ruby_and_undo_roundtrip() {
        use crate::{NodeKind, validate_package_invariants};
        let doc_head = format!(r#"<w:document xmlns:w="{WML_NS}">"#);
        let xml = format!(
            "{doc_head}<w:body><w:p><w:r><w:t>東京タワー</w:t></w:r></w:p></w:body></w:document>"
        );
        let mut store = TreeDocumentStore::new(make_pkg(&xml));
        let pid = store.index().paragraphs()[0];

        let change = store
            .transact([TreeDocOp::InsertRuby {
                paragraph_id: pid,
                start: 0,
                end: 2,
                spec: rocx_contracts::RubySpec {
                    rt_text: "とうきょう".to_owned(),
                    base_text: None,
                    align: rocx_contracts::RubyAlign::DistributeSpace,
                    hps: 10,
                    hps_raise: 18,
                    hps_base_text: 20,
                    lid: "ja-JP".to_owned(),
                },
            }])
            .expect("insert ruby from selection");
        validate_package_invariants(store.package()).expect("valid after insert ruby");
        let inserted_xml =
            String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
                .unwrap();
        assert!(inserted_xml.contains("<w:ruby>"));
        assert!(inserted_xml.contains("とうきょう"));
        assert!(inserted_xml.contains("東京"));
        let ruby_node_id = *change
            .created_nodes
            .iter()
            .find(|nid| {
                find_element_in_part(store.package().main_part(), **nid)
                    .is_some_and(|e| e.kind == NodeKind::Ruby)
            })
            .expect("created ruby NodeId");

        store
            .transact([TreeDocOp::UpdateRuby {
                paragraph_id: pid,
                ruby_node_id,
                spec: rocx_contracts::RubySpec {
                    rt_text: "トウキョウ".to_owned(),
                    base_text: None,
                    align: rocx_contracts::RubyAlign::Center,
                    hps: 12,
                    hps_raise: 20,
                    hps_base_text: 22,
                    lid: "ja-JP".to_owned(),
                },
            }])
            .expect("update ruby");
        validate_package_invariants(store.package()).expect("valid after update ruby");
        let updated_xml =
            String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
                .unwrap();
        assert!(updated_xml.contains(r#"<w:rubyAlign w:val="center"/>"#));
        assert!(updated_xml.contains("トウキョウ"));
        assert!(updated_xml.contains("東京"));

        store
            .transact([TreeDocOp::RemoveRuby {
                paragraph_id: pid,
                ruby_node_id,
            }])
            .expect("remove ruby");
        validate_package_invariants(store.package()).expect("valid after remove ruby");
        let removed_xml =
            String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
                .unwrap();
        assert!(!removed_xml.contains("<w:ruby>"));
        assert!(removed_xml.contains("東京"));
        assert!(removed_xml.contains("タワー"));

        assert!(store.undo().is_some());
        let after_undo_remove =
            String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
                .unwrap();
        assert!(after_undo_remove.contains("<w:ruby>"));
        assert!(store.redo().is_some());
        let after_redo_remove =
            String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
                .unwrap();
        assert!(!after_redo_remove.contains("<w:ruby>"));
    }

    #[test]
    fn remove_ruby_with_surrounding_run_content_allocates_unique_node_ids() {
        use crate::{NodeKind, validate_package_invariants};
        let xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:rPr><w:b/></w:rPr><w:t>a</w:t><w:ruby><w:rubyPr><w:rubyAlign w:val="center"/><w:hps w:val="10"/><w:hpsRaise w:val="18"/><w:hpsBaseText w:val="20"/><w:lid w:val="ja-JP"/></w:rubyPr><w:rt><w:r><w:t>rt</w:t></w:r></w:rt><w:rubyBase><w:r><w:t>base</w:t></w:r></w:rubyBase></w:ruby><w:t>b</w:t></w:r></w:p></w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(make_pkg(&xml));
        let pid = store.index().paragraphs()[0];
        let para = find_element_in_part(store.package().main_part(), pid).unwrap();
        let run = para.children[0].as_element().unwrap();
        let ruby_node_id = run
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::Ruby)
            .expect("ruby element")
            .id;

        store
            .transact([TreeDocOp::RemoveRuby {
                paragraph_id: pid,
                ruby_node_id,
            }])
            .expect("remove ruby with surrounding run content must not duplicate NodeIds");
        validate_package_invariants(store.package()).expect("valid package after split unwrap");
        let after_xml =
            String::from_utf8(crate::serialize_ooxml_part(store.package().main_part()).unwrap())
                .unwrap();
        assert!(!after_xml.contains("<w:ruby>"));
        assert!(after_xml.contains(">a<"));
        assert!(after_xml.contains(">base<"));
        assert!(after_xml.contains(">b<"));
        assert_eq!(after_xml.matches("<w:b/>").count(), 2);

        assert!(store.undo().is_some());
        validate_package_invariants(store.package()).expect("valid after undo");
        assert!(store.redo().is_some());
        validate_package_invariants(store.package()).expect("valid after redo");
    }
}
