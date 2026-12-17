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

pub(crate) fn default_namespace_bindings() -> BTreeMap<String, XmlNamespace> {
    let mut map = BTreeMap::new();
    map.insert("xml".to_owned(), XmlNamespace::Xml);
    map.insert("xmlns".to_owned(), XmlNamespace::Xmlns);
    map
}

pub(crate) fn extended_bindings<'a>(
    inherited: &'a BTreeMap<String, XmlNamespace>,
    bindings: &[NamespaceBinding],
) -> Cow<'a, BTreeMap<String, XmlNamespace>> {
    if bindings.is_empty() {
        return Cow::Borrowed(inherited);
    }
    let mut next = inherited.clone();
    for binding in bindings {
        next.insert(binding.prefix.clone(), binding.namespace.clone());
    }
    Cow::Owned(next)
}

pub(crate) fn wml_text_needs_xml_space_preserve(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    let bytes = text.as_bytes();
    matches!(bytes.first(), Some(b' ' | b'\t' | b'\r' | b'\n'))
        || matches!(bytes.last(), Some(b' ' | b'\t' | b'\r' | b'\n'))
        || bytes.contains(&b'\t')
}

pub(crate) fn wml_text_value_of(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    for child in &elem.children {
        if let Some(text) = child.as_text() {
            out.push_str(&text.value);
        }
    }
    out
}

pub(crate) fn normalized_element_attributes(elem: &OoxmlElement) -> Cow<'_, [OoxmlAttribute]> {
    if !matches!(
        elem.kind,
        NodeKind::Text | NodeKind::DeletedText | NodeKind::InstrText
    ) {
        return Cow::Borrowed(&elem.attributes);
    }
    let text = wml_text_value_of(elem);
    let needs_preserve = wml_text_needs_xml_space_preserve(&text);
    let mut out: Vec<OoxmlAttribute> = elem
        .attributes
        .iter()
        .filter(|attr| {
            !(attr.namespace == XmlNamespace::Xml && attr.local_name.as_ref() == "space")
        })
        .cloned()
        .collect();
    if needs_preserve {
        out.push(OoxmlAttribute {
            namespace: XmlNamespace::Xml,
            local_name: Arc::from("space"),
            prefix: Some(Arc::from("xml")),
            value: Box::from("preserve"),
        });
    }
    Cow::Owned(out)
}

pub(crate) fn inherited_preserve_of(attrs: &[OoxmlAttribute], inherited: bool) -> bool {
    own_xml_space(attrs).unwrap_or(inherited)
}

pub(crate) fn keeps_all_text_for_emit(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Text
            | NodeKind::DeletedText
            | NodeKind::InstrText
            | NodeKind::DrawingPositionAlign
            | NodeKind::DrawingPositionOffset
    )
}

pub(crate) fn significant_children(elem: &OoxmlElement, preserve: bool) -> Cow<'_, [OoxmlNode]> {
    let has_text = elem.children.iter().any(OoxmlNode::is_text);
    if !has_text || preserve || keeps_all_text_for_emit(elem.kind) {
        return Cow::Borrowed(&elem.children);
    }
    let has_element = elem.children.iter().any(|child| !child.is_text());
    let has_non_blank_text = elem.children.iter().any(|child| {
        child
            .as_text()
            .is_some_and(|t| !is_xml_indentation(&t.value))
    });
    if !has_element || has_non_blank_text {
        return Cow::Borrowed(&elem.children);
    }
    let filtered: Vec<OoxmlNode> = elem
        .children
        .iter()
        .filter(|child| {
            child
                .as_text()
                .is_none_or(|t| !is_xml_indentation(&t.value))
        })
        .cloned()
        .collect();
    Cow::Owned(filtered)
}

pub(crate) fn resolved_qname_token(
    token: &str,
    bindings: &BTreeMap<String, XmlNamespace>,
) -> Result<(XmlNamespace, String), StoreError> {
    let (prefix, local) = split_qname_token(token)?;
    resolve_parsed_name_token(token, prefix, local, bindings)
}

pub(crate) fn resolved_mc_name_match_token(
    token: &str,
    bindings: &BTreeMap<String, XmlNamespace>,
) -> Result<(XmlNamespace, String), StoreError> {
    let (prefix, local) = split_mc_name_match_token(token)?;
    resolve_parsed_name_token(token, prefix, local, bindings)
}

fn resolve_parsed_name_token(
    token: &str,
    prefix: Option<&str>,
    local: &str,
    bindings: &BTreeMap<String, XmlNamespace>,
) -> Result<(XmlNamespace, String), StoreError> {
    let ns = match prefix {
        None => bindings.get("").cloned().unwrap_or(XmlNamespace::None),
        Some("xmlns") => {
            return Err(StoreError::Xml(
                "`xmlns` prefix cannot appear in QName value".to_owned(),
            ));
        }
        Some(p) => bindings.get(p).cloned().ok_or_else(|| {
            StoreError::Xml(format!("undeclared QName prefix `{p}` in `{token}`"))
        })?,
    };
    Ok((ns, local.to_owned()))
}

pub(crate) fn resolved_prefix_namespace_set(
    value: &str,
    bindings: &BTreeMap<String, XmlNamespace>,
) -> Result<Vec<String>, StoreError> {
    let mut uris = BTreeSet::new();
    for prefix in value.split_whitespace() {
        if !is_xml_ncname(prefix) {
            return Err(StoreError::Xml(format!(
                "invalid NCName prefix `{prefix}` in MC prefix list"
            )));
        }
        let ns = bindings
            .get(prefix)
            .ok_or_else(|| StoreError::Xml(format!("undeclared prefix `{prefix}` in MC list")))?;
        uris.insert(ns.as_str().to_owned());
    }
    Ok(uris.into_iter().collect())
}

fn collect_namespaces_and_aliases(
    elem: &OoxmlElement,
    namespace_uris: &mut BTreeSet<String>,
    alias_uris: &mut BTreeMap<String, BTreeSet<String>>,
) {
    if elem.namespace != XmlNamespace::None {
        namespace_uris.insert(elem.namespace.as_str().to_owned());
    }
    for attr in &elem.attributes {
        if attr.namespace != XmlNamespace::None {
            namespace_uris.insert(attr.namespace.as_str().to_owned());
        }
    }
    for binding in elem.namespace_bindings() {
        if binding.namespace != XmlNamespace::None {
            namespace_uris.insert(binding.namespace.as_str().to_owned());
        }
        alias_uris
            .entry(binding.prefix.clone())
            .or_default()
            .insert(binding.namespace.as_str().to_owned());
    }
    for child in &elem.children {
        if let Some(child_elem) = child.as_element() {
            collect_namespaces_and_aliases(child_elem, namespace_uris, alias_uris);
        }
    }
}

fn collect_non_empty_prefix_uris(
    elem: &OoxmlElement,
    inherited: &BTreeMap<String, XmlNamespace>,
    default_uri: Option<&str>,
    needs_non_empty: &mut BTreeSet<String>,
) {
    let bindings = extended_bindings(inherited, elem.namespace_bindings());
    if elem.namespace != XmlNamespace::None
        && default_uri == Some(elem.namespace.as_str())
        && bindings.get("").map(XmlNamespace::as_str) != Some(elem.namespace.as_str())
    {
        needs_non_empty.insert(elem.namespace.as_str().to_owned());
    }
    for attr in &elem.attributes {
        if attr.namespace != XmlNamespace::None {
            needs_non_empty.insert(attr.namespace.as_str().to_owned());
        }
        if is_mc_prefix_list_attr(attr, &elem.namespace, &elem.local_name) {
            if let Ok(uris) = resolved_prefix_namespace_set(&attr.value, bindings.as_ref()) {
                for uri in uris {
                    needs_non_empty.insert(uri);
                }
            }
        } else if is_qname_valued_attr(attr) {
            let is_mc_list = is_mc_qname_list_attr(attr);
            for token in attr.value.split_whitespace() {
                let resolved = if is_mc_list {
                    resolved_mc_name_match_token(token, bindings.as_ref())
                } else {
                    resolved_qname_token(token, bindings.as_ref())
                };
                if let Ok((ns, _)) = resolved
                    && ns != XmlNamespace::None
                {
                    needs_non_empty.insert(ns.as_str().to_owned());
                }
            }
        }
    }
    for child in &elem.children {
        if let Some(child_elem) = child.as_element() {
            collect_non_empty_prefix_uris(
                child_elem,
                bindings.as_ref(),
                default_uri,
                needs_non_empty,
            );
        }
    }
}

fn alias_conflicts(
    prefix: &str,
    target_uri: &str,
    alias_uris: &BTreeMap<String, BTreeSet<String>>,
) -> bool {
    alias_uris
        .get(prefix)
        .is_some_and(|uris| uris.iter().any(|u| u != target_uri))
}

fn preferred_authored_prefix(
    uri: &str,
    alias_uris: &BTreeMap<String, BTreeSet<String>>,
    used: &HashSet<String>,
) -> Option<String> {
    let mut candidates: Vec<&str> = alias_uris
        .iter()
        .filter_map(|(prefix, uris)| {
            if !prefix.is_empty()
                && is_xml_ncname(prefix)
                && !used.contains(prefix.as_str())
                && uris.len() == 1
                && uris.contains(uri)
            {
                Some(prefix.as_str())
            } else {
                None
            }
        })
        .collect();
    candidates.sort_unstable();
    candidates.first().map(|s| (*s).to_owned())
}

fn allocate_prefix(
    uri: &str,
    preferred: &str,
    alias_uris: &BTreeMap<String, BTreeSet<String>>,
    used: &mut HashSet<String>,
) -> String {
    let mut candidate = preferred.to_owned();
    let mut suffix = 0usize;
    while used.contains(&candidate) || alias_conflicts(&candidate, uri, alias_uris) {
        suffix += 1;
        candidate = if preferred.is_empty() {
            format!("ns{suffix}")
        } else {
            format!("{preferred}{suffix}")
        };
    }
    used.insert(candidate.clone());
    candidate
}

fn allocate_fallback_prefix(
    uri: &str,
    alias_uris: &BTreeMap<String, BTreeSet<String>>,
    used: &mut HashSet<String>,
    generated: &mut usize,
) -> String {
    if let Some(authored) = preferred_authored_prefix(uri, alias_uris, used) {
        used.insert(authored.clone());
        return authored;
    }
    loop {
        *generated += 1;
        let candidate = format!("ns{}", *generated);
        if !used.contains(&candidate) && !alias_conflicts(&candidate, uri, alias_uris) {
            used.insert(candidate.clone());
            return candidate;
        }
    }
}

fn controlled_prefix_map(
    root: &OoxmlElement,
    conformance: OoxmlConformance,
) -> ControlledPrefixes {
    let mut namespace_uris = BTreeSet::new();
    let mut alias_uris = BTreeMap::new();
    collect_namespaces_and_aliases(root, &mut namespace_uris, &mut alias_uris);
    namespace_uris.remove("");
    namespace_uris.remove(XML_NS);
    namespace_uris.remove(XMLNS_NS);

    let mut by_uri = BTreeMap::new();
    by_uri.insert(XML_NS.to_owned(), "xml".to_owned());
    let mut used: HashSet<String> = ["xml".to_owned(), "xmlns".to_owned()].into_iter().collect();

    let root_default = root.namespace != XmlNamespace::None
        && root
            .namespace_bindings()
            .iter()
            .any(|b| b.prefix.is_empty() && b.namespace == root.namespace);
    let default_uri = if root_default {
        let uri = root.namespace.as_str().to_owned();
        by_uri.insert(uri.clone(), String::new());
        used.insert(String::new());
        namespace_uris.remove(&uri);
        Some(uri)
    } else {
        None
    };

    for &(std_uri, std_prefix) in STANDARD_PREFIXES {
        if namespace_uris.remove(std_uri) {
            let prefix = allocate_prefix(std_uri, std_prefix, &alias_uris, &mut used);
            by_uri.insert(std_uri.to_owned(), prefix);
        }
    }

    let mut generated = 0usize;
    let remaining: Vec<String> = namespace_uris.into_iter().collect();
    for uri in remaining {
        let prefix = allocate_fallback_prefix(&uri, &alias_uris, &mut used, &mut generated);
        by_uri.insert(uri, prefix);
    }

    let mut needs_non_empty = BTreeSet::new();
    let base = default_namespace_bindings();
    collect_non_empty_prefix_uris(root, &base, default_uri.as_deref(), &mut needs_non_empty);
    if conformance == OoxmlConformance::Strict
        && default_uri.as_deref() == Some(WML_NS)
        && needs_synthesized_wml_prefix(root)
    {
        needs_non_empty.insert(WML_NS.to_owned());
    }
    needs_non_empty.remove("");
    needs_non_empty.remove(XML_NS);
    needs_non_empty.remove(XMLNS_NS);

    let mut attribute_aliases = BTreeMap::new();
    for uri in needs_non_empty {
        if by_uri.get(&uri).is_some_and(String::is_empty) {
            let preferred_std = STANDARD_PREFIXES
                .iter()
                .find(|&&(std_uri, _)| std_uri == uri)
                .map(|&(_, p)| p);
            let alias = if let Some(std_p) = preferred_std {
                allocate_prefix(&uri, std_p, &alias_uris, &mut used)
            } else {
                allocate_fallback_prefix(&uri, &alias_uris, &mut used, &mut generated)
            };
            attribute_aliases.insert(uri, alias);
        }
    }

    ControlledPrefixes {
        by_uri,
        attribute_aliases,
    }
}

fn needs_synthesized_wml_prefix(root: &OoxmlElement) -> bool {
    if root.is_wml("document") {
        return true;
    }
    let mut stack = vec![root];
    while let Some(elem) = stack.pop() {
        if (elem.is_wml("tblLook") || elem.is_wml("cnfStyle"))
            && elem.wml_attr("val").is_some()
        {
            return true;
        }
        for child in &elem.children {
            if let Some(child_elem) = child.as_element() {
                stack.push(child_elem);
            }
        }
    }
    false
}

fn assert_serializable_name(local_name: &str) -> Result<(), StoreError> {
    if !is_xml_ncname(local_name) {
        return Err(StoreError::Xml(format!(
            "invalid XML local name for serialization: `{local_name}`"
        )));
    }
    Ok(())
}

fn assert_serializable_namespace(ns: &XmlNamespace) -> Result<(), StoreError> {
    if *ns == XmlNamespace::Xmlns {
        return Err(StoreError::Xml(
            "the XMLNS namespace cannot name an OOXML element or attribute".to_owned(),
        ));
    }
    if !is_valid_xml_text(ns.as_str()) {
        return Err(StoreError::InvalidXmlText(
            "namespace URI contains invalid XML 1.0 characters".to_owned(),
        ));
    }
    Ok(())
}

fn prefix_for_attribute_or_qname<'a>(
    ns: &XmlNamespace,
    prefixes: &'a ControlledPrefixes,
) -> Result<&'a str, StoreError> {
    let uri = ns.as_str();
    if let Some(alias) = prefixes.attribute_aliases.get(uri) {
        return Ok(alias.as_str());
    }
    let prefix = prefixes
        .by_uri
        .get(uri)
        .ok_or_else(|| StoreError::Xml(format!("no controlled prefix for namespace `{uri}`")))?;
    if prefix.is_empty() {
        return Err(StoreError::Xml(format!(
            "namespace `{uri}` requires a non-empty controlled prefix"
        )));
    }
    Ok(prefix.as_str())
}

fn controlled_element_qname(
    ns: &XmlNamespace,
    local_name: &str,
    bindings: &BTreeMap<String, XmlNamespace>,
    prefixes: &ControlledPrefixes,
) -> Result<String, StoreError> {
    assert_serializable_name(local_name)?;
    assert_serializable_namespace(ns)?;
    if *ns == XmlNamespace::None {
        if bindings
            .get("")
            .is_some_and(|default_ns| *default_ns != XmlNamespace::None)
        {
            return Err(StoreError::Xml(format!(
                "unqualified element `{local_name}` under non-empty default namespace"
            )));
        }
        return Ok(local_name.to_owned());
    }
    let uri = ns.as_str();
    let prefix = prefixes
        .by_uri
        .get(uri)
        .ok_or_else(|| StoreError::Xml(format!("no controlled prefix for namespace `{uri}`")))?;
    if prefix.is_empty() {
        if bindings.get("") == Some(ns) {
            return Ok(local_name.to_owned());
        }
        let alias = prefix_for_attribute_or_qname(ns, prefixes)?;
        return Ok(format!("{alias}:{local_name}"));
    }
    Ok(format!("{prefix}:{local_name}"))
}

fn controlled_attribute_qname(
    ns: &XmlNamespace,
    local_name: &str,
    prefixes: &ControlledPrefixes,
) -> Result<String, StoreError> {
    assert_serializable_name(local_name)?;
    assert_serializable_namespace(ns)?;
    if *ns == XmlNamespace::None {
        return Ok(local_name.to_owned());
    }
    let prefix = prefix_for_attribute_or_qname(ns, prefixes)?;
    Ok(format!("{prefix}:{local_name}"))
}

fn ordered_unique_attributes<'a>(
    elem_ns: &XmlNamespace,
    attrs: &'a [OoxmlAttribute],
) -> Result<Vec<&'a OoxmlAttribute>, StoreError> {
    if attrs.is_empty() {
        return Ok(Vec::new());
    }
    let mut refs: Vec<&OoxmlAttribute> = attrs.iter().collect();
    for attr in &refs {
        assert_serializable_name(&attr.local_name)?;
        assert_serializable_namespace(&attr.namespace)?;
    }
    if refs.len() == 1 {
        return Ok(refs);
    }
    refs.sort_by(|a, b| {
        a.namespace
            .as_str()
            .cmp(b.namespace.as_str())
            .then_with(|| a.local_name.as_ref().cmp(b.local_name.as_ref()))
    });
    for pair in refs.windows(2) {
        if pair[0].namespace == pair[1].namespace && pair[0].local_name == pair[1].local_name {
            return Err(StoreError::Xml(format!(
                "duplicate expanded attribute `{}` in namespace `{}`",
                pair[0].local_name, pair[0].namespace
            )));
        }
    }
    // Word's VML parser processes attributes sequentially (`style` before `from`/`to`).
    if *elem_ns == XmlNamespace::Vml {
        return Ok(attrs.iter().collect());
    }
    Ok(refs)
}

fn controlled_attribute_value(
    attr: &OoxmlAttribute,
    owner: &OoxmlElement,
    bindings: &BTreeMap<String, XmlNamespace>,
    prefixes: &ControlledPrefixes,
    conformance: OoxmlConformance,
) -> Result<String, StoreError> {
    if owner.namespace == XmlNamespace::OpcRels
        && owner.local_name.as_ref() == "Relationship"
        && attr.namespace == XmlNamespace::None
        && attr.local_name.as_ref() == "Type"
    {
        let mapped = match conformance {
            OoxmlConformance::Strict => strict_relationship_type(&attr.value),
            OoxmlConformance::Transitional => transitional_relationship_type(&attr.value),
        };
        return Ok(mapped.unwrap_or_else(|| attr.value.as_ref().to_owned()));
    }
    if is_mc_prefix_list_attr(attr, &owner.namespace, &owner.local_name) {
        let uris = resolved_prefix_namespace_set(&attr.value, bindings)?;
        let mut rewritten: Vec<String> = Vec::with_capacity(uris.len());
        for uri in uris {
            let ns = XmlNamespace::from_uri(&uri);
            rewritten.push(prefix_for_attribute_or_qname(&ns, prefixes)?.to_owned());
        }
        rewritten.sort();
        return Ok(rewritten.join(" "));
    }
    if !is_qname_valued_attr(attr) {
        return Ok(attr.value.as_ref().to_owned());
    }
    let is_mc_list = is_mc_qname_list_attr(attr);
    let mut tokens = Vec::new();
    for token in attr.value.split_whitespace() {
        let (ns, local) = if is_mc_list {
            resolved_mc_name_match_token(token, bindings)?
        } else {
            resolved_qname_token(token, bindings)?
        };
        if !(is_mc_list && local == "*") {
            assert_serializable_name(&local)?;
        }
        assert_serializable_namespace(&ns)?;
        if ns == XmlNamespace::None {
            tokens.push(local);
        } else {
            let prefix = prefix_for_attribute_or_qname(&ns, prefixes)?;
            tokens.push(format!("{prefix}:{local}"));
        }
    }
    if is_mc_list {
        tokens.sort();
    }
    Ok(tokens.join(" "))
}

fn root_scope_and_declarations(
    prefixes: &ControlledPrefixes,
    conformance: OoxmlConformance,
) -> Result<(BTreeMap<String, XmlNamespace>, String), StoreError> {
    let mut root_bindings = default_namespace_bindings();
    let mut entries: Vec<(&str, &str)> = Vec::new();
    for (uri, prefix) in &prefixes.by_uri {
        if uri == XML_NS {
            continue;
        }
        entries.push((prefix.as_str(), uri.as_str()));
    }
    for (uri, prefix) in &prefixes.attribute_aliases {
        entries.push((prefix.as_str(), uri.as_str()));
    }
    entries.sort_by(|a, b| a.0.cmp(b.0).then_with(|| a.1.cmp(b.1)));

    let mut declarations = String::new();
    for (prefix, uri) in entries {
        root_bindings.insert(prefix.to_owned(), XmlNamespace::from_uri(uri));
        let emitted_uri = namespace_uri_for_conformance(uri, conformance);
        let escaped_uri = escape_xml_attr(emitted_uri)?;
        if prefix.is_empty() {
            let _ = write!(declarations, " xmlns=\"{escaped_uri}\"");
        } else {
            let _ = write!(declarations, " xmlns:{prefix}=\"{escaped_uri}\"");
        }
    }
    Ok((root_bindings, declarations))
}

fn controlled_root_declares(binding: &NamespaceBinding, prefixes: &ControlledPrefixes) -> bool {
    let uri = binding.namespace.as_str();
    prefixes.by_uri.contains_key(uri) || prefixes.attribute_aliases.contains_key(uri)
}

fn collect_element_declarations(
    elem: &OoxmlElement,
    is_root: bool,
    inherited: &BTreeMap<String, XmlNamespace>,
    prefixes: &ControlledPrefixes,
    conformance: OoxmlConformance,
    out: &mut String,
) -> Result<BTreeMap<String, XmlNamespace>, StoreError> {
    let mut own = inherited.clone();
    let mut sorted_bindings = elem.namespace_bindings().to_vec();
    sorted_bindings.sort_by(|a, b| {
        a.prefix
            .cmp(&b.prefix)
            .then_with(|| a.namespace.as_str().cmp(b.namespace.as_str()))
    });

    let mut seen_prefixes = HashSet::with_capacity(sorted_bindings.len());
    for binding in sorted_bindings {
        if (!binding.prefix.is_empty() && !is_xml_ncname(&binding.prefix))
            || binding.prefix == "xmlns"
            || !seen_prefixes.insert(binding.prefix.clone())
        {
            return Err(StoreError::Xml(format!(
                "invalid or duplicate namespace prefix `{}`",
                binding.prefix
            )));
        }
        assert_serializable_namespace(&binding.namespace)?;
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
        own.insert(binding.prefix.clone(), binding.namespace.clone());
        if is_root && controlled_root_declares(&binding, prefixes) {
            continue;
        }
        let emitted_uri = namespace_uri_for_conformance(binding.namespace.as_str(), conformance);
        let escaped_uri = escape_xml_attr(emitted_uri)?;
        if binding.prefix.is_empty() {
            let _ = write!(out, " xmlns=\"{escaped_uri}\"");
        } else {
            let _ = write!(out, " xmlns:{}=\"{escaped_uri}\"", binding.prefix);
        }
    }
    Ok(own)
}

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

fn parse_ascii_digits(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u32>().ok()
}

fn is_leap_year(year: u32) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

fn days_in_month(year: u32, month: u32) -> Option<u32> {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 => Some(if is_leap_year(year) { 29 } else { 28 }),
        _ => None,
    }
}

fn parse_tz_suffix(raw: &str) -> Option<String> {
    if !raw.is_ascii() {
        return None;
    }
    if raw.is_empty() || raw.eq_ignore_ascii_case("Z") {
        return Some("Z".to_owned());
    }
    let sign = raw.as_bytes().first().copied()?;
    if !matches!(sign, b'+' | b'-') {
        return None;
    }
    let rest = &raw[1..];
    let (hh_str, mm_str) = match rest.len() {
        2 => (rest, "00"),
        4 => (&rest[..2], &rest[2..]),
        5 if rest.as_bytes().get(2) == Some(&b':') => (&rest[..2], &rest[3..]),
        _ => return None,
    };
    let hh = parse_ascii_digits(hh_str)?;
    let mm = parse_ascii_digits(mm_str)?;
    if hh > 23 || mm > 59 {
        return None;
    }
    Some(format!("{}{hh:02}:{mm:02}", sign as char))
}

fn split_fraction_and_tz(rest: &str) -> Option<(&str, &str)> {
    let tz_start = rest.find(['Z', 'z', '+', '-']);
    let (frac_part, tz_part) = match tz_start {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if frac_part.is_empty() {
        return Some(("", tz_part));
    }
    let digits = frac_part.strip_prefix('.')?;
    if digits.is_empty() || digits.len() > 9 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((frac_part, tz_part))
}

fn parse_time_part(time: &str) -> Option<(u32, u32, u32, &str, &str)> {
    if !time.is_ascii() || time.len() < 5 || time.as_bytes().get(2) != Some(&b':') {
        return None;
    }
    let hour = parse_ascii_digits(&time[..2])?;
    let minute = parse_ascii_digits(&time[3..5])?;
    if hour > 23 || minute > 59 {
        return None;
    }
    let after_min = &time[5..];
    if let Some(after_colon) = after_min.strip_prefix(':') {
        if after_colon.len() < 2 {
            return None;
        }
        let second = parse_ascii_digits(&after_colon[..2])?;
        if second > 59 {
            return None;
        }
        let (frac, tz) = split_fraction_and_tz(&after_colon[2..])?;
        return Some((hour, minute, second, frac, tz));
    }
    if after_min.starts_with('.') {
        return None;
    }
    Some((hour, minute, 0, "", after_min))
}

/// Normalizes common OOXML date/time strings into strict ISO 8601 `YYYY-MM-DDTHH:MM:SS(.fff)?(Z|[+-]HH:MM)`.
#[must_use]
pub fn normalize_iso8601_datetime(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if !trimmed.is_ascii()
        || trimmed.len() < 10
        || trimmed.as_bytes().get(4) != Some(&b'-')
        || trimmed.as_bytes().get(7) != Some(&b'-')
    {
        return None;
    }
    let year = parse_ascii_digits(&trimmed[..4])?;
    let month = parse_ascii_digits(&trimmed[5..7])?;
    let day = parse_ascii_digits(&trimmed[8..10])?;
    let max_day = days_in_month(year, month)?;
    if day == 0 || day > max_day {
        return None;
    }
    if trimmed.len() == 10 {
        return Some(format!("{year:04}-{month:02}-{day:02}T00:00:00Z"));
    }
    let sep = trimmed.as_bytes()[10];
    if !matches!(sep, b'T' | b't' | b' ') {
        return None;
    }
    let (hour, minute, second, frac, tz_raw) = parse_time_part(&trimmed[11..])?;
    let tz = parse_tz_suffix(tz_raw)?;
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{frac}{tz}"
    ))
}

fn has_wml_attr(attrs: &[OoxmlAttribute], local: &str) -> bool {
    attrs
        .iter()
        .any(|a| a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == local)
}

fn make_wml_attr(local: &str, value: &str) -> OoxmlAttribute {
    OoxmlAttribute {
        namespace: XmlNamespace::Wml,
        local_name: Arc::from(local),
        prefix: Some(Arc::from("w")),
        value: Box::from(value),
    }
}

fn normalize_document_conformance_attr(
    attrs: &mut Vec<OoxmlAttribute>,
    conformance: OoxmlConformance,
) {
    match conformance {
        OoxmlConformance::Strict => {
            attrs.retain(|a| {
                !((a.namespace == XmlNamespace::Wml || a.namespace == XmlNamespace::None)
                    && a.local_name.as_ref() == "conformance")
            });
            attrs.push(make_wml_attr("conformance", "strict"));
        }
        OoxmlConformance::Transitional => {
            attrs.retain(|a| {
                !((a.namespace == XmlNamespace::Wml || a.namespace == XmlNamespace::None)
                    && a.local_name.as_ref() == "conformance"
                    && a.value.eq_ignore_ascii_case("strict"))
            });
        }
    }
}

fn normalize_tbl_look_attrs(attrs: &mut Vec<OoxmlAttribute>, ctx: &mut SerializeCtx<'_>) {
    let Some(val_pos) = attrs
        .iter()
        .position(|a| a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == "val")
    else {
        return;
    };
    let raw_val = attrs.remove(val_pos).value;
    if let Ok(mask) = u16::from_str_radix(raw_val.trim(), 16) {
        for &(bit, name) in TBL_LOOK_BITS {
            if !has_wml_attr(attrs, name) {
                let flag = if (mask & bit) != 0 { "1" } else { "0" };
                attrs.push(make_wml_attr(name, flag));
            }
        }
    }
    ctx.push_loss_warning(
        "dropped Transitional-only attribute w:tblLook/@w:val during Strict OOXML export"
            .to_owned(),
    );
}

fn normalize_cnf_style_attrs(attrs: &mut Vec<OoxmlAttribute>, ctx: &mut SerializeCtx<'_>) {
    let Some(val_pos) = attrs
        .iter()
        .position(|a| a.namespace == XmlNamespace::Wml && a.local_name.as_ref() == "val")
    else {
        return;
    };
    let raw_val = attrs.remove(val_pos).value;
    let trimmed = raw_val.trim();
    if trimmed.len() == 12 && trimmed.bytes().all(|b| b == b'0' || b == b'1') {
        for (bit_ch, name) in trimmed.bytes().zip(CNF_STYLE_BITS.iter()) {
            if !has_wml_attr(attrs, name) {
                let flag = if bit_ch == b'1' { "1" } else { "0" };
                attrs.push(make_wml_attr(name, flag));
            }
        }
    }
    ctx.push_loss_warning(
        "dropped Transitional-only attribute w:cnfStyle/@w:val during Strict OOXML export"
            .to_owned(),
    );
}

fn drop_legacy_protection_attrs(
    elem_local: &str,
    attrs: &mut Vec<OoxmlAttribute>,
    ctx: &mut SerializeCtx<'_>,
) {
    let mut dropped = Vec::new();
    attrs.retain(|a| {
        if a.namespace == XmlNamespace::Wml && LEGACY_PROTECTION_ATTRS.contains(&a.local_name.as_ref()) {
            dropped.push(a.local_name.as_ref().to_owned());
            false
        } else {
            true
        }
    });
    for name in dropped {
        ctx.push_loss_warning(format!(
            "dropped Transitional-only attribute w:{elem_local}/@w:{name} during Strict OOXML export"
        ));
    }
}

fn normalize_strict_date_attrs(
    elem: &OoxmlElement,
    attrs: &mut [OoxmlAttribute],
    ctx: &mut SerializeCtx<'_>,
) {
    for attr in attrs {
        let is_date_attr = (attr.namespace == XmlNamespace::Wml
            && matches!(attr.local_name.as_ref(), "date" | "fullDate"))
            || (elem.is_wml("date")
                && attr.namespace == XmlNamespace::None
                && attr.local_name.as_ref() == "fullDate");
        if !is_date_attr {
            continue;
        }
        match normalize_iso8601_datetime(&attr.value) {
            Some(normalized) => {
                if normalized != attr.value.as_ref() {
                    attr.value = normalized.into_boxed_str();
                }
            }
            None => {
                ctx.push_loss_warning(format!(
                    "attribute {} on w:{} is not a valid ISO 8601 date-time for Strict OOXML",
                    attr.local_name, elem.local_name
                ));
            }
        }
    }
}

fn conformance_normalized_attributes<'a>(
    elem: &'a OoxmlElement,
    is_root: bool,
    ctx: &mut SerializeCtx<'_>,
) -> Cow<'a, [OoxmlAttribute]> {
    let base = normalized_element_attributes(elem);
    if ctx.conformance == OoxmlConformance::Transitional {
        let needs_strip = is_root
            && elem.is_wml("document")
            && base.iter().any(|a| {
                (a.namespace == XmlNamespace::Wml || a.namespace == XmlNamespace::None)
                    && a.local_name.as_ref() == "conformance"
                    && a.value.eq_ignore_ascii_case("strict")
            });
        if !needs_strip {
            return base;
        }
        let mut owned = base.into_owned();
        normalize_document_conformance_attr(&mut owned, OoxmlConformance::Transitional);
        return Cow::Owned(owned);
    }

    let needs_doc_attr = is_root && elem.is_wml("document");
    let is_tbl_look = elem.is_wml("tblLook") && has_wml_attr(base.as_ref(), "val");
    let is_cnf_style = elem.is_wml("cnfStyle") && has_wml_attr(base.as_ref(), "val");
    let is_protection = elem.is_wml("documentProtection") || elem.is_wml("writeProtection");
    let has_date_attr = base.iter().any(|a| {
        (a.namespace == XmlNamespace::Wml && matches!(a.local_name.as_ref(), "date" | "fullDate"))
            || (elem.is_wml("date")
                && a.namespace == XmlNamespace::None
                && a.local_name.as_ref() == "fullDate")
    });
    if !needs_doc_attr && !is_tbl_look && !is_cnf_style && !is_protection && !has_date_attr {
        return base;
    }

    let mut owned = base.into_owned();
    if needs_doc_attr {
        normalize_document_conformance_attr(&mut owned, OoxmlConformance::Strict);
    }
    if is_tbl_look {
        normalize_tbl_look_attrs(&mut owned, ctx);
    }
    if is_cnf_style {
        normalize_cnf_style_attrs(&mut owned, ctx);
    }
    if is_protection {
        drop_legacy_protection_attrs(&elem.local_name, &mut owned, ctx);
    }
    if has_date_attr {
        normalize_strict_date_attrs(elem, &mut owned, ctx);
    }
    Cow::Owned(owned)
}

fn is_strict_datetime_text_element(elem: &OoxmlElement) -> bool {
    (elem.namespace.as_str() == DCTERMS_NS
        && matches!(elem.local_name.as_ref(), "created" | "modified"))
        || (elem.namespace.as_str() == VT_NS && elem.local_name.as_ref() == "filetime")
}

fn normalized_datetime_element_text(
    elem: &OoxmlElement,
    children: &[OoxmlNode],
    ctx: &mut SerializeCtx<'_>,
) -> Option<String> {
    if ctx.conformance != OoxmlConformance::Strict || !is_strict_datetime_text_element(elem) {
        return None;
    }
    if children.is_empty() || !children.iter().all(OoxmlNode::is_text) {
        return None;
    }
    let raw = wml_text_value_of(elem);
    match normalize_iso8601_datetime(&raw) {
        Some(norm) => Some(norm),
        None => {
            ctx.push_loss_warning(format!(
                "element `{}` text is not a valid ISO 8601 date-time for Strict OOXML",
                elem.local_name
            ));
            None
        }
    }
}

fn serialize_node(
    node: &OoxmlNode,
    ctx: &mut SerializeCtx<'_>,
    inherited_bindings: &BTreeMap<String, XmlNamespace>,
    inherited_preserve: bool,
    root_declarations: Option<&str>,
    out: &mut String,
) -> Result<(), StoreError> {
    match node {
        OoxmlNode::Text(text) => {
            out.push_str(&escape_xml(&text.value)?);
            Ok(())
        }
        OoxmlNode::Element(elem) => serialize_element(
            elem,
            ctx,
            inherited_bindings,
            inherited_preserve,
            root_declarations,
            out,
        ),
    }
}

fn serialize_element(
    elem: &OoxmlElement,
    ctx: &mut SerializeCtx<'_>,
    inherited_bindings: &BTreeMap<String, XmlNamespace>,
    inherited_preserve: bool,
    root_declarations: Option<&str>,
    out: &mut String,
) -> Result<(), StoreError> {
    let is_root = root_declarations.is_some();
    let mut declarations = String::new();
    let owned_bindings;
    let bindings = if elem.namespace_bindings().is_empty() {
        inherited_bindings
    } else {
        owned_bindings = collect_element_declarations(
            elem,
            is_root,
            inherited_bindings,
            ctx.prefixes,
            ctx.conformance,
            &mut declarations,
        )?;
        &owned_bindings
    };

    let elem_attrs = conformance_normalized_attributes(elem, is_root, ctx);
    let preserve = inherited_preserve_of(elem_attrs.as_ref(), inherited_preserve);
    let tag_name =
        controlled_element_qname(&elem.namespace, &elem.local_name, bindings, ctx.prefixes)?;

    out.push('<');
    out.push_str(&tag_name);
    if let Some(root_decls) = root_declarations {
        out.push_str(root_decls);
    }
    out.push_str(&declarations);

    for attr in ordered_unique_attributes(&elem.namespace, elem_attrs.as_ref())? {
        let attr_name =
            controlled_attribute_qname(&attr.namespace, &attr.local_name, ctx.prefixes)?;
        let raw_val =
            controlled_attribute_value(attr, elem, bindings, ctx.prefixes, ctx.conformance)?;
        let escaped_val = escape_xml_attr(&raw_val)?;
        let _ = write!(out, " {attr_name}=\"{escaped_val}\"");
    }

    let sig_children = significant_children(elem, preserve).into_owned();
    let ordered_children = serialized_property_order(elem, sig_children);
    if ordered_children.is_empty() {
        out.push_str("/>");
        return Ok(());
    }

    out.push('>');
    if let Some(norm_text) = normalized_datetime_element_text(elem, &ordered_children, ctx) {
        out.push_str(&escape_xml(&norm_text)?);
    } else {
        for child in &ordered_children {
            serialize_node(child, ctx, bindings, preserve, None, out)?;
        }
    }
    let _ = write!(out, "</{tag_name}>");
    Ok(())
}

/// Serializes a canonical [`OoxmlPart`] into normalized Transitional UTF-8 XML bytes.
pub fn serialize_ooxml_part(part: &OoxmlPart) -> Result<Vec<u8>, StoreError> {
    serialize_ooxml_part_with_warnings(part, OoxmlConformance::Transitional, None)
}

/// Serializes a canonical [`OoxmlPart`] for the requested [`OoxmlConformance`], returning XML bytes
/// and any diagnostic warnings emitted during Strict attribute normalization.
pub fn serialize_ooxml_part_with_conformance(
    part: &OoxmlPart,
    conformance: OoxmlConformance,
) -> Result<(Vec<u8>, Vec<ImportWarning>), StoreError> {
    let mut warnings = WarningCollector::new(ResourceLimits::DEFAULT.max_warnings);
    let bytes = serialize_ooxml_part_with_warnings(part, conformance, Some(&mut warnings))?;
    Ok((bytes, warnings.into_warnings()))
}

pub(crate) fn serialize_ooxml_part_with_warnings(
    part: &OoxmlPart,
    conformance: OoxmlConformance,
    warnings: Option<&mut WarningCollector>,
) -> Result<Vec<u8>, StoreError> {
    let mut out = String::with_capacity(256);
    out.push_str(XML_DECLARATION);
    serialize_ooxml_element_into(
        &part.root,
        conformance,
        Some(part.part_id.as_str()),
        warnings,
        &mut out,
    )?;
    Ok(out.into_bytes())
}

/// Serializes a single canonical [`OoxmlElement`] subtree as a standalone Transitional XML fragment.
pub fn serialize_ooxml_element(elem: &OoxmlElement) -> Result<String, StoreError> {
    let mut out = String::with_capacity(128);
    serialize_ooxml_element_into(elem, OoxmlConformance::Transitional, None, None, &mut out)?;
    Ok(out)
}

/// Serializes a single canonical [`OoxmlElement`] subtree for the requested [`OoxmlConformance`].
pub fn serialize_ooxml_element_with_conformance(
    elem: &OoxmlElement,
    conformance: OoxmlConformance,
) -> Result<(String, Vec<ImportWarning>), StoreError> {
    let mut warnings = WarningCollector::new(ResourceLimits::DEFAULT.max_warnings);
    let mut out = String::with_capacity(128);
    serialize_ooxml_element_into(elem, conformance, None, Some(&mut warnings), &mut out)?;
    Ok((out, warnings.into_warnings()))
}

fn serialize_ooxml_element_into(
    elem: &OoxmlElement,
    conformance: OoxmlConformance,
    part_name: Option<&str>,
    warnings: Option<&mut WarningCollector>,
    out: &mut String,
) -> Result<(), StoreError> {
    let prefixes = controlled_prefix_map(elem, conformance);
    let (root_bindings, root_declarations) = root_scope_and_declarations(&prefixes, conformance)?;
    let mut ctx = SerializeCtx {
        prefixes: &prefixes,
        conformance,
        part_name,
        warnings,
    };
    serialize_element(
        elem,
        &mut ctx,
        &root_bindings,
        false,
        Some(&root_declarations),
        out,
    )
}

#[cfg(test)]
mod tests;
