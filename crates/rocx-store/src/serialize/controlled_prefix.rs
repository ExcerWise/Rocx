use super::*;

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

pub(super) fn resolve_parsed_name_token(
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

pub(super) fn collect_namespaces_and_aliases(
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

pub(super) fn collect_non_empty_prefix_uris(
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

pub(super) fn alias_conflicts(
    prefix: &str,
    target_uri: &str,
    alias_uris: &BTreeMap<String, BTreeSet<String>>,
) -> bool {
    alias_uris
        .get(prefix)
        .is_some_and(|uris| uris.iter().any(|u| u != target_uri))
}

pub(super) fn preferred_authored_prefix(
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

pub(super) fn allocate_prefix(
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

pub(super) fn allocate_fallback_prefix(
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

pub(super) fn controlled_prefix_map(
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

pub(super) fn needs_synthesized_wml_prefix(root: &OoxmlElement) -> bool {
    if root.is_wml("document") {
        return true;
    }
    let mut stack = vec![root];
    while let Some(elem) = stack.pop() {
        if (elem.is_wml("tblLook") || elem.is_wml("cnfStyle")) && elem.wml_attr("val").is_some() {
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

pub(super) fn assert_serializable_name(local_name: &str) -> Result<(), StoreError> {
    if !is_xml_ncname(local_name) {
        return Err(StoreError::Xml(format!(
            "invalid XML local name for serialization: `{local_name}`"
        )));
    }
    Ok(())
}

pub(super) fn assert_serializable_namespace(ns: &XmlNamespace) -> Result<(), StoreError> {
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

pub(super) fn prefix_for_attribute_or_qname<'a>(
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

pub(super) fn controlled_element_qname(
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

pub(super) fn controlled_attribute_qname(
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

pub(super) fn ordered_unique_attributes<'a>(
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
    // Microsoft Word's streaming XML parsers across multiple OOXML namespaces (e.g. VML `style`
    // before `from`/`to`, ChartEx `cx:lvl` `ptCount` before `formatCode`, and WML sequential
    // properties) are attribute-order sensitive. Keep authored order after duplicate validation.
    let _ = elem_ns;
    Ok(attrs.iter().collect())
}

pub(super) fn controlled_attribute_value(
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

pub(super) fn root_scope_and_declarations(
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

pub(super) fn controlled_root_declares(
    binding: &NamespaceBinding,
    prefixes: &ControlledPrefixes,
) -> bool {
    let uri = binding.namespace.as_str();
    prefixes.by_uri.contains_key(uri) || prefixes.attribute_aliases.contains_key(uri)
}

pub(super) fn collect_element_declarations(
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

pub(super) fn parse_ascii_digits(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse::<u32>().ok()
}

pub(super) fn is_leap_year(year: u32) -> bool {
    (year.is_multiple_of(4) && !year.is_multiple_of(100)) || year.is_multiple_of(400)
}

pub(super) fn days_in_month(year: u32, month: u32) -> Option<u32> {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => Some(31),
        4 | 6 | 9 | 11 => Some(30),
        2 => Some(if is_leap_year(year) { 29 } else { 28 }),
        _ => None,
    }
}
