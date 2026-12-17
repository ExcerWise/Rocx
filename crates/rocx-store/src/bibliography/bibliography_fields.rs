use super::{
    Arc, BIB_NS, BTreeMap, BibAuthor, BibSource, BibSourceType, BibliographyStore,
    CONTENT_TYPE_CUSTOM_XML_PROPS, CONTENT_TYPE_XML, CitationStyle, DS_NS, ElementMeta,
    MAX_BIB_AUTHORS, MAX_BIB_FIELD_LEN, MAX_BIB_SOURCES, MAX_BIB_TAG_LEN, NamespaceBinding,
    NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart,
    OoxmlText, PartId, PrefixTag, REL_TYPE_CUSTOM_XML, REL_TYPE_CUSTOM_XML_PROPS, StoreError,
    StoreRejection, TargetMode, XmlNamespace, add_relationship, ensure_part, is_valid_xml_text,
    part_name_key, rels_part_for, sanitize_hyperlink_url,
};

pub(super) fn validate_bib_field(label: &str, value: &str) -> Result<(), StoreRejection> {
    if value.len() > MAX_BIB_FIELD_LEN {
        return Err(StoreRejection::InvalidArgs(format!(
            "bibliography {label} exceeds {MAX_BIB_FIELD_LEN} bytes"
        )));
    }
    if !is_valid_xml_text(value) || value.contains(['\r', '\n']) {
        return Err(StoreRejection::InvalidArgs(format!(
            "bibliography {label} must be valid XML 1.0 text without line breaks"
        )));
    }
    Ok(())
}

pub(super) fn validate_bib_tag(tag: &str) -> Result<(), StoreRejection> {
    if tag.is_empty() || tag.len() > MAX_BIB_TAG_LEN {
        return Err(StoreRejection::InvalidArgs(format!(
            "bibliography tag length must be in 1..={MAX_BIB_TAG_LEN}"
        )));
    }
    if !is_valid_xml_text(tag)
        || !tag
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\'))
    {
        return Err(StoreRejection::InvalidArgs(
            "bibliography tag must be printable non-space ASCII without quotes or backslashes"
                .to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn validate_bib_author(author: &BibAuthor) -> Result<(), StoreRejection> {
    validate_bib_field("author first name", &author.first)?;
    validate_bib_field("author middle name", &author.middle)?;
    validate_bib_field("author last name", &author.last)?;
    if let Some(corp) = author.corporate.as_deref() {
        validate_bib_field("corporate author", corp)?;
    }
    let has_any = !author.first.trim().is_empty()
        || !author.middle.trim().is_empty()
        || !author.last.trim().is_empty()
        || author
            .corporate
            .as_deref()
            .is_some_and(|c| !c.trim().is_empty());
    if !has_any {
        return Err(StoreRejection::InvalidArgs(
            "bibliography author entry cannot be completely blank".to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn collect_elem_text(elem: &OoxmlElement) -> String {
    let mut out = String::new();
    for ch in &elem.children {
        match ch {
            OoxmlNode::Text(t) => out.push_str(&t.value),
            OoxmlNode::Element(ce) => out.push_str(&collect_elem_text(ce)),
        }
    }
    out
}

pub(super) fn find_bib_child_text(elem: &OoxmlElement, local: &str) -> Option<String> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.namespace.as_str() == BIB_NS && c.local_name.as_ref() == local)
        .map(|c| collect_elem_text(c).trim().to_owned())
}

pub(super) fn parse_citation_style_attr(root: &OoxmlElement) -> CitationStyle {
    for attr_name in ["StyleName", "SelectedStyle"] {
        if let Some(raw) = root
            .attributes
            .iter()
            .find(|a| {
                a.local_name.as_ref() == attr_name
                    && (a.namespace == XmlNamespace::None || a.namespace.as_str() == BIB_NS)
            })
            .map(|a| a.value.trim())
            && let Some(parsed) = parse_ooxml_citation_style(raw)
        {
            return parsed;
        }
    }
    CitationStyle::default()
}

pub(super) fn parse_ooxml_citation_style(raw: &str) -> Option<CitationStyle> {
    let low = raw.trim().to_ascii_lowercase();
    if let Some(direct) = CitationStyle::from_id_str(&low) {
        return Some(direct);
    }
    if low.contains("apa") {
        Some(CitationStyle::Apa)
    } else if low.contains("mla") {
        Some(CitationStyle::Mla)
    } else if low.contains("chicago") || low.contains("turabian") {
        Some(CitationStyle::Chicago)
    } else if low.contains("ieee") {
        Some(CitationStyle::Ieee)
    } else if low.contains("harvard") {
        Some(CitationStyle::Harvard)
    } else if low.contains("iso690") || low.contains("iso 690") || low.contains("iso-690") {
        Some(CitationStyle::Iso690)
    } else {
        None
    }
}

pub(super) fn parse_person_author(person: &OoxmlElement) -> Option<BibAuthor> {
    let first = find_bib_child_text(person, "First").unwrap_or_default();
    let middle = find_bib_child_text(person, "Middle").unwrap_or_default();
    let last = find_bib_child_text(person, "Last").unwrap_or_default();
    if first.is_empty() && middle.is_empty() && last.is_empty() {
        return None;
    }
    Some(BibAuthor {
        first,
        middle,
        last,
        corporate: None,
    })
}

pub(super) fn parse_bib_authors(source_elem: &OoxmlElement) -> Vec<BibAuthor> {
    let mut authors = Vec::new();
    let Some(author_root) = source_elem
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.namespace.as_str() == BIB_NS && c.local_name.as_ref() == "Author")
    else {
        return authors;
    };

    let mut stack = vec![author_root];
    while let Some(cur) = stack.pop() {
        if authors.len() >= MAX_BIB_AUTHORS {
            break;
        }
        if cur.namespace.as_str() == BIB_NS && cur.local_name.as_ref() == "Person" {
            if let Some(a) = parse_person_author(cur) {
                authors.push(a);
            }
            continue;
        }
        if cur.namespace.as_str() == BIB_NS && cur.local_name.as_ref() == "Corporate" {
            let corp = collect_elem_text(cur).trim().to_owned();
            if !corp.is_empty() {
                authors.push(BibAuthor {
                    first: String::new(),
                    middle: String::new(),
                    last: String::new(),
                    corporate: Some(corp),
                });
            }
            continue;
        }
        for ch in cur.children.iter().rev() {
            if let Some(ce) = ch.as_element() {
                stack.push(ce);
            }
        }
    }
    authors
}

pub(super) fn parse_access_date(source_elem: &OoxmlElement) -> String {
    if let Some(d) = find_bib_child_text(source_elem, "DateAccessed")
        .or_else(|| find_bib_child_text(source_elem, "AccessDate"))
        .filter(|s| !s.is_empty())
    {
        return d;
    }
    let y = find_bib_child_text(source_elem, "YearAccessed").unwrap_or_default();
    let m = find_bib_child_text(source_elem, "MonthAccessed").unwrap_or_default();
    let d = find_bib_child_text(source_elem, "DayAccessed").unwrap_or_default();
    let parts: Vec<&str> = [y.as_str(), m.as_str(), d.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
    parts.join("-")
}

pub(super) fn parse_bib_source_elem(elem: &OoxmlElement) -> Option<BibSource> {
    if elem.namespace.as_str() != BIB_NS || elem.local_name.as_ref() != "Source" {
        return None;
    }
    let tag = find_bib_child_text(elem, "Tag")?;
    if validate_bib_tag(&tag).is_err() {
        return None;
    }
    let source_type = find_bib_child_text(elem, "SourceType")
        .and_then(|s| BibSourceType::from_ooxml_str(&s))
        .unwrap_or(BibSourceType::Misc);
    let url = find_bib_child_text(elem, "URL")
        .and_then(|u| sanitize_hyperlink_url(&u))
        .unwrap_or_default();
    let src = BibSource {
        tag,
        source_type,
        title: find_bib_child_text(elem, "Title").unwrap_or_default(),
        authors: parse_bib_authors(elem),
        year: find_bib_child_text(elem, "Year").unwrap_or_default(),
        publisher: find_bib_child_text(elem, "Publisher").unwrap_or_default(),
        city: find_bib_child_text(elem, "City").unwrap_or_default(),
        journal_name: find_bib_child_text(elem, "JournalName").unwrap_or_default(),
        volume: find_bib_child_text(elem, "Volume").unwrap_or_default(),
        issue: find_bib_child_text(elem, "Issue").unwrap_or_default(),
        pages: find_bib_child_text(elem, "Pages").unwrap_or_default(),
        url,
        doi: find_bib_child_text(elem, "DOI").unwrap_or_default(),
        access_date: parse_access_date(elem),
    };
    src.validate().ok().map(|()| src)
}

pub(super) fn find_bib_item_part_id(pkg: &OoxmlPackage) -> Option<PartId> {
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        if rel.rel_type == REL_TYPE_CUSTOM_XML
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && let Some(part) = pkg.part(target)
            && part.root.namespace.as_str() == BIB_NS
            && part.root.local_name.as_ref() == "Sources"
        {
            return Some(target.clone());
        }
    }
    None
}

/// Reads `<b:Sources>` in `BIB_NS` from `REL_TYPE_CUSTOM_XML` targets inside `pkg`.
#[must_use]
pub fn read_bibliography_from_package(pkg: &OoxmlPackage) -> BibliographyStore {
    let Some(item_id) = find_bib_item_part_id(pkg) else {
        return BibliographyStore::default();
    };
    let Some(part) = pkg.part(&item_id) else {
        return BibliographyStore::default();
    };
    let selected_style = parse_citation_style_attr(&part.root);
    let mut sources = BTreeMap::new();
    for child in &part.root.children {
        if sources.len() >= MAX_BIB_SOURCES {
            break;
        }
        if let Some(elem) = child.as_element()
            && let Some(src) = parse_bib_source_elem(elem)
        {
            sources.insert(src.tag.clone(), src);
        }
    }
    BibliographyStore {
        selected_style,
        sources,
    }
}

pub(super) fn ns_elem(
    alloc: &mut NodeIdAllocator,
    prefix: &str,
    ns_uri: &str,
    local: &str,
    attrs: Vec<OoxmlAttribute>,
    bindings: Vec<NamespaceBinding>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    let (prefix_tag, custom_prefix) =
        PrefixTag::from_prefix((!prefix.is_empty()).then_some(prefix));
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag,
        namespace: XmlNamespace::from_uri(ns_uri),
        local_name: Arc::from(local),
        meta: ElementMeta::from_parts(custom_prefix, Arc::from(bindings)),
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(super) fn bib_text_elem(alloc: &mut NodeIdAllocator, local: &str, value: &str) -> OoxmlNode {
    let leaf = Arc::new(OoxmlText {
        id: alloc.alloc(),
        value: value.into(),
    });
    OoxmlNode::Element(ns_elem(
        alloc,
        "b",
        BIB_NS,
        local,
        Vec::new(),
        Vec::new(),
        vec![OoxmlNode::Text(leaf)],
    ))
}

pub(super) fn push_opt_bib_field(
    children: &mut Vec<OoxmlNode>,
    alloc: &mut NodeIdAllocator,
    local: &str,
    value: &str,
) {
    if !value.is_empty() {
        children.push(bib_text_elem(alloc, local, value));
    }
}

pub(super) fn build_bib_authors_node(
    authors: &[BibAuthor],
    alloc: &mut NodeIdAllocator,
) -> Option<OoxmlNode> {
    if authors.is_empty() {
        return None;
    }
    let mut role_children = Vec::new();
    let mut person_nodes = Vec::new();
    for author in authors {
        if let Some(corp) = author.corporate.as_deref().filter(|c| !c.trim().is_empty()) {
            role_children.push(bib_text_elem(alloc, "Corporate", corp.trim()));
        } else {
            let mut p_fields = Vec::with_capacity(3);
            push_opt_bib_field(&mut p_fields, alloc, "Last", author.last.trim());
            push_opt_bib_field(&mut p_fields, alloc, "First", author.first.trim());
            push_opt_bib_field(&mut p_fields, alloc, "Middle", author.middle.trim());
            if !p_fields.is_empty() {
                person_nodes.push(OoxmlNode::Element(ns_elem(
                    alloc,
                    "b",
                    BIB_NS,
                    "Person",
                    Vec::new(),
                    Vec::new(),
                    p_fields,
                )));
            }
        }
    }
    if !person_nodes.is_empty() {
        let name_list = OoxmlNode::Element(ns_elem(
            alloc,
            "b",
            BIB_NS,
            "NameList",
            Vec::new(),
            Vec::new(),
            person_nodes,
        ));
        role_children.insert(0, name_list);
    }
    if role_children.is_empty() {
        return None;
    }
    let inner_author = OoxmlNode::Element(ns_elem(
        alloc,
        "b",
        BIB_NS,
        "Author",
        Vec::new(),
        Vec::new(),
        role_children,
    ));
    Some(OoxmlNode::Element(ns_elem(
        alloc,
        "b",
        BIB_NS,
        "Author",
        Vec::new(),
        Vec::new(),
        vec![inner_author],
    )))
}

pub(super) fn build_bib_source_node(src: &BibSource, alloc: &mut NodeIdAllocator) -> OoxmlNode {
    let mut ch = Vec::with_capacity(14);
    ch.push(bib_text_elem(alloc, "Tag", &src.tag));
    ch.push(bib_text_elem(
        alloc,
        "SourceType",
        src.source_type.as_ooxml_str(),
    ));
    push_opt_bib_field(&mut ch, alloc, "Title", &src.title);
    if let Some(authors_node) = build_bib_authors_node(&src.authors, alloc) {
        ch.push(authors_node);
    }
    push_opt_bib_field(&mut ch, alloc, "Year", &src.year);
    push_opt_bib_field(&mut ch, alloc, "Publisher", &src.publisher);
    push_opt_bib_field(&mut ch, alloc, "City", &src.city);
    push_opt_bib_field(&mut ch, alloc, "JournalName", &src.journal_name);
    push_opt_bib_field(&mut ch, alloc, "Volume", &src.volume);
    push_opt_bib_field(&mut ch, alloc, "Issue", &src.issue);
    push_opt_bib_field(&mut ch, alloc, "Pages", &src.pages);
    push_opt_bib_field(&mut ch, alloc, "URL", src.url.trim());
    push_opt_bib_field(&mut ch, alloc, "DOI", &src.doi);
    push_opt_bib_field(&mut ch, alloc, "DateAccessed", &src.access_date);
    OoxmlNode::Element(ns_elem(
        alloc,
        "b",
        BIB_NS,
        "Source",
        Vec::new(),
        Vec::new(),
        ch,
    ))
}

pub(super) const fn style_xsl_token(style: CitationStyle) -> &'static str {
    match style {
        CitationStyle::Apa => r"\APA.XSL",
        CitationStyle::Mla => r"\MLA.XSL",
        CitationStyle::Chicago => r"\CHICAGO.XSL",
        CitationStyle::Ieee => r"\IEEE.XSL",
        CitationStyle::Harvard => r"\HARVARD.XSL",
        CitationStyle::Iso690 => r"\ISO690.XSL",
    }
}

pub(super) fn build_bib_sources_part(part_id: PartId, store: &BibliographyStore) -> OoxmlPart {
    let mut alloc = NodeIdAllocator::new();
    let children: Vec<OoxmlNode> = store
        .sources
        .values()
        .map(|src| build_bib_source_node(src, &mut alloc))
        .collect();
    let root = ns_elem(
        &mut alloc,
        "b",
        BIB_NS,
        "Sources",
        vec![
            OoxmlAttribute::unprefixed("SelectedStyle", style_xsl_token(store.selected_style)),
            OoxmlAttribute::unprefixed("StyleName", store.selected_style.display_name()),
        ],
        vec![NamespaceBinding {
            prefix: "b".to_owned(),
            namespace: XmlNamespace::from_uri(BIB_NS),
        }],
        children,
    );
    OoxmlPart {
        part_id,
        content_type: CONTENT_TYPE_XML.to_owned(),
        root,
    }
}

pub(super) fn build_bib_props_part(props_id: PartId, item_guid: &str) -> OoxmlPart {
    let mut alloc = NodeIdAllocator::new();
    let ds_ns = XmlNamespace::from_uri(DS_NS);
    let schema_ref = OoxmlNode::Element(ns_elem(
        &mut alloc,
        "ds",
        DS_NS,
        "schemaRef",
        vec![OoxmlAttribute::new(
            ds_ns.clone(),
            "uri",
            Some(Arc::from("ds")),
            BIB_NS,
        )],
        Vec::new(),
        Vec::new(),
    ));
    let schema_refs = OoxmlNode::Element(ns_elem(
        &mut alloc,
        "ds",
        DS_NS,
        "schemaRefs",
        Vec::new(),
        Vec::new(),
        vec![schema_ref],
    ));
    let root = ns_elem(
        &mut alloc,
        "ds",
        DS_NS,
        "datastoreItem",
        vec![OoxmlAttribute::new(
            ds_ns.clone(),
            "itemID",
            Some(Arc::from("ds")),
            item_guid,
        )],
        vec![NamespaceBinding {
            prefix: "ds".to_owned(),
            namespace: ds_ns,
        }],
        vec![schema_refs],
    );
    OoxmlPart {
        part_id: props_id,
        content_type: CONTENT_TYPE_CUSTOM_XML_PROPS.to_owned(),
        root,
    }
}

pub(super) fn part_exists_ci(pkg: &OoxmlPackage, path: &str) -> bool {
    let key = part_name_key(path);
    pkg.parts().keys().any(|k| part_name_key(k.as_str()) == key)
        || pkg
            .raw_parts()
            .keys()
            .any(|k| part_name_key(k.as_str()) == key)
}

pub(super) fn allocate_custom_xml_index(pkg: &OoxmlPackage) -> Result<u32, StoreError> {
    for idx in 1u32..10_000 {
        let item = format!("customXml/item{idx}.xml");
        let props = format!("customXml/itemProps{idx}.xml");
        let rels = format!("customXml/_rels/item{idx}.xml.rels");
        if !part_exists_ci(pkg, &item)
            && !part_exists_ci(pkg, &props)
            && !part_exists_ci(pkg, &rels)
        {
            return Ok(idx);
        }
    }
    Err(StoreError::InvalidArgs(
        "exhausted customXml part slots".to_owned(),
    ))
}

pub(super) fn find_existing_props_for_item(pkg: &OoxmlPackage, item_id: &PartId) -> Option<PartId> {
    for rel in pkg.relationships().for_owner(Some(item_id)) {
        if rel.rel_type == REL_TYPE_CUSTOM_XML_PROPS
            && rel.target_mode == TargetMode::Internal
            && let Some(target) = &rel.resolved_target
            && pkg.part(target).is_some()
        {
            return Some(target.clone());
        }
    }
    None
}

pub(super) fn read_existing_item_guid(pkg: &OoxmlPackage, props_id: &PartId) -> Option<String> {
    let part = pkg.part(props_id)?;
    part.root
        .attributes
        .iter()
        .find(|a| a.local_name.as_ref() == "itemID")
        .map(|a| a.value.as_ref().to_owned())
        .filter(|s| !s.trim().is_empty())
}

pub(super) fn props_has_bib_schema(pkg: &OoxmlPackage, props_id: &PartId) -> bool {
    let Some(part) = pkg.part(props_id) else {
        return false;
    };
    let mut stack = vec![&part.root];
    while let Some(el) = stack.pop() {
        if el.local_name.as_ref() == "schemaRef"
            && el
                .attributes
                .iter()
                .any(|a| a.local_name.as_ref() == "uri" && a.value.as_ref() == BIB_NS)
        {
            return true;
        }
        for ch in &el.children {
            if let Some(ce) = ch.as_element() {
                stack.push(ce);
            }
        }
    }
    false
}

pub(super) fn resolve_item_props_slot(
    pkg: &OoxmlPackage,
    item_id: &PartId,
) -> Result<(PartId, String, bool), StoreError> {
    if let Some(existing_props) = find_existing_props_for_item(pkg, item_id) {
        let guid = read_existing_item_guid(pkg, &existing_props)
            .unwrap_or_else(|| "{9B1C4E80-2D10-4F3A-B100-000000000001}".to_owned());
        return Ok((existing_props, guid, false));
    }
    let idx = allocate_custom_xml_index(pkg)?;
    let props_id = PartId::new(format!("customXml/itemProps{idx}.xml"))?;
    let guid = format!("{{9B1C4E80-2D10-4F3A-B100-{idx:012}}}");
    Ok((props_id, guid, true))
}

/// Writes `store` into `pkg`'s bibliography `customXml` part and returns all modified/created part IDs.
pub(crate) fn write_bibliography_to_package_with_parts(
    pkg: &mut OoxmlPackage,
    store: &BibliographyStore,
) -> Result<Vec<PartId>, StoreError> {
    if store.sources.len() > MAX_BIB_SOURCES {
        return Err(StoreError::InvalidArgs(format!(
            "bibliography sources exceed limit of {MAX_BIB_SOURCES}"
        )));
    }
    for src in store.sources.values() {
        src.validate()
            .map_err(|e| StoreError::InvalidArgs(e.to_string()))?;
    }

    let main_id = pkg.main_part_id().clone();
    let mut touched = Vec::new();
    let (item_id, props_id, item_guid, need_item_rel, need_props_rel) =
        if let Some(existing_item) = find_bib_item_part_id(pkg) {
            let (pid, guid, need_rel) = resolve_item_props_slot(pkg, &existing_item)?;
            (existing_item, pid, guid, false, need_rel)
        } else {
            let idx = allocate_custom_xml_index(pkg)?;
            let iid = PartId::new(format!("customXml/item{idx}.xml"))?;
            let pid = PartId::new(format!("customXml/itemProps{idx}.xml"))?;
            let guid = format!("{{9B1C4E80-2D10-4F3A-B100-{idx:012}}}");
            (iid, pid, guid, true, true)
        };

    let bib_part = build_bib_sources_part(item_id.clone(), store);
    ensure_part(pkg, bib_part)?;
    touched.push(item_id.clone());

    if need_props_rel || !props_has_bib_schema(pkg, &props_id) {
        let props_part = build_bib_props_part(props_id.clone(), &item_guid);
        ensure_part(pkg, props_part)?;
        touched.push(props_id.clone());
    }

    if need_item_rel {
        let rel_target = format!("../{}", item_id.as_str());
        add_relationship(
            pkg,
            Some(&main_id),
            REL_TYPE_CUSTOM_XML,
            &rel_target,
            TargetMode::Internal,
        )?;
        if let Ok(main_rels) = rels_part_for(Some(&main_id)) {
            touched.push(main_rels);
        }
    }

    if need_props_rel {
        let file_name = props_id
            .as_str()
            .rsplit_once('/')
            .map_or(props_id.as_str(), |(_, f)| f);
        add_relationship(
            pkg,
            Some(&item_id),
            REL_TYPE_CUSTOM_XML_PROPS,
            file_name,
            TargetMode::Internal,
        )?;
        if let Ok(item_rels) = rels_part_for(Some(&item_id)) {
            touched.push(item_rels);
        }
    }

    Ok(touched)
}

/// Creates or updates `customXml/itemN.xml`, `itemPropsN.xml`, relationships, and content types.
pub fn write_bibliography_to_package(
    pkg: &mut OoxmlPackage,
    store: &BibliographyStore,
) -> Result<(), StoreError> {
    let _ = write_bibliography_to_package_with_parts(pkg, store)?;
    Ok(())
}

pub(super) fn author_inline_name(author: &BibAuthor, uppercase_last: bool) -> String {
    if let Some(corp) = author.corporate.as_deref().map(str::trim)
        && !corp.is_empty()
    {
        return corp.to_owned();
    }
    let last = author.last.trim();
    if !last.is_empty() {
        return if uppercase_last {
            last.to_uppercase()
        } else {
            last.to_owned()
        };
    }
    let first = author.first.trim();
    if !first.is_empty() {
        return first.to_owned();
    }
    author.middle.trim().to_owned()
}

pub(super) fn format_inline_authors(
    authors: &[BibAuthor],
    amp_for_two: bool,
    uppercase: bool,
) -> String {
    let names: Vec<String> = authors
        .iter()
        .map(|a| author_inline_name(a, uppercase))
        .filter(|s| !s.is_empty())
        .collect();
    match names.len() {
        0 => String::new(),
        1 => names[0].clone(),
        2 => {
            let joiner = if amp_for_two { " & " } else { " and " };
            format!("{}{joiner}{}", names[0], names[1])
        }
        _ => format!("{} et al.", names[0]),
    }
}

pub(super) fn format_page_ref(pages: &str, with_prefix: bool) -> String {
    let p = pages.trim();
    if !with_prefix {
        return p.to_owned();
    }
    if p.contains(['-', '–', ',']) {
        format!("pp. {p}")
    } else {
        format!("p. {p}")
    }
}

pub(super) fn wrap_parens(parts: &[String]) -> String {
    if parts.is_empty() {
        String::new()
    } else {
        format!("({})", parts.join(", "))
    }
}
