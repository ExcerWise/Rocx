use super::{
    AppliedOpSummary, Arc, BTreeMap, BTreeSet, CitationStyle, CitationTagScanner,
    ComplexFieldInsertArgs, EquationInput, ImpactClass, InsertCitationArgs, NodeId,
    NodeIdAllocator, NodeKind, OMML_NS, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId,
    PartIndex, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER,
    ResourceLimits, StoreRejection, WML_NS, WarningCollector, WmlBuilder, XmlNamespace,
    allocate_unique_sdt_id, ancestor_sdt_lock, build_ooxml_part, clone_subtree_fresh_ids,
    collect_subtree_ids, commit_part_to_package, ensure_ns_bindings_if_absent,
    escape_field_quoted_arg, extract_citation_tag, find_body_insertion_tail, find_element_indexed,
    find_field_instruction_by_kw, find_ppr, find_rpr, fld_char_run, format_inline_citation,
    has_doc_part_gallery, has_revision_ancestor, insert_complex_field_at, is_run_like,
    is_valid_xml_text, latex_to_omml, project_final_paragraph_text, read_bibliography_from_package,
    read_xml_bounded, replace_element_in_part, require_editable_toc_sdt, resolve_block_insertion,
    resolve_internal_target, sdt_content_index, sdt_is_locked, subtree_has_locked_sdt,
    subtree_has_revision_markup, validate_inline_plain_text, validate_non_empty_xml,
    wml_instr_text_elem,
};

pub(super) fn validate_citation_tag(tag: &str) -> Result<(), StoreRejection> {
    if tag.is_empty()
        || tag.len() > 64
        || !is_valid_xml_text(tag)
        || !tag
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\\'))
    {
        return Err(StoreRejection::InvalidArgs(
            "citation tag must be 1..=64 printable ASCII chars without quotes or backslashes"
                .to_owned(),
        ));
    }
    Ok(())
}

pub(super) fn is_deleted_revision_elem(elem: &OoxmlElement) -> bool {
    elem.is_wml("del")
        || elem.is_wml("moveFrom")
        || matches!(
            elem.kind,
            NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom
        )
}

pub(super) fn collect_existing_citation_tags_in_elem(elem: &OoxmlElement, tags: &mut Vec<String>) {
    if is_deleted_revision_elem(elem) {
        return;
    }
    if elem.kind == NodeKind::Paragraph {
        let mut scanner = CitationTagScanner::default();
        scanner.step(elem, tags);
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_existing_citation_tags_in_elem(ce, tags);
        }
    }
}

pub(super) fn collect_existing_citation_tags_in_package(
    pkg: &OoxmlPackage,
    target_part: &PartId,
    tags: &mut Vec<String>,
) {
    let mut visited = BTreeSet::new();
    let main_id = pkg.main_part_id();
    if visited.insert(main_id.clone()) {
        collect_existing_citation_tags_in_elem(&pkg.main_part().root, tags);
    }
    for rel_type in [
        REL_TYPE_FOOTNOTES,
        REL_TYPE_ENDNOTES,
        REL_TYPE_HEADER,
        REL_TYPE_FOOTER,
    ] {
        for rel in pkg.relationships().for_owner(Some(main_id)) {
            if rel.rel_type.as_str() == rel_type
                && let Ok(pid) = resolve_internal_target(Some(main_id), &rel.raw_target)
                && visited.insert(pid.clone())
                && let Some(part) = pkg.part(&pid)
            {
                collect_existing_citation_tags_in_elem(&part.root, tags);
            }
        }
    }
    if visited.insert(target_part.clone())
        && let Some(part) = pkg.part(target_part)
    {
        collect_existing_citation_tags_in_elem(&part.root, tags);
    }
}

pub(super) fn record_citation_tag_from_instr(instr: &str, tags: &mut Vec<String>) {
    if let Some(tag) = extract_citation_tag(instr)
        && !tags.contains(&tag)
    {
        tags.push(tag);
    }
}

pub(super) fn apply_insert_citation(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &InsertCitationArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_citation_tag(args.tag)?;
    let clean_pages = match args.pages {
        Some(p) => {
            validate_inline_plain_text("citation pages", p)?;
            let trimmed = p.trim();
            (!trimmed.is_empty()).then_some(trimmed)
        }
        None => None,
    };

    let bib_store = read_bibliography_from_package(pkg);
    let source = bib_store.sources.get(args.tag).ok_or_else(|| {
        StoreRejection::InvalidArgs(format!("unknown bibliography source tag `{}`", args.tag))
    })?;

    if pkg.part(target_part).is_none() {
        return Err(StoreRejection::NodeNotFound);
    }
    let ieee_index = if bib_store.selected_style == CitationStyle::Ieee {
        let mut seen = Vec::new();
        collect_existing_citation_tags_in_package(pkg, target_part, &mut seen);
        let mut count = 0usize;
        let mut found = None;
        for t in seen
            .iter()
            .filter(|t| bib_store.sources.contains_key(t.as_str()))
        {
            if t == args.tag {
                found = Some(count + 1);
                break;
            }
            count += 1;
        }
        Some(found.unwrap_or(count + 1))
    } else {
        None
    };

    let display = format_inline_citation(
        source,
        bib_store.selected_style,
        ieee_index,
        clean_pages,
        args.suppress_author,
        args.suppress_year,
        args.suppress_title,
    );

    let mut instr = format!("CITATION {} \\l 1033", args.tag);
    if let Some(p) = clean_pages {
        instr.push_str(&format!(r#" \p "{}""#, escape_field_quoted_arg(p)));
    }
    if args.suppress_author {
        instr.push_str(r" \n");
    }
    if args.suppress_year {
        instr.push_str(r" \y");
    }
    if args.suppress_title {
        instr.push_str(r" \t");
    }

    insert_complex_field_at(
        pkg,
        index,
        target_part,
        &ComplexFieldInsertArgs {
            paragraph_id: args.paragraph_id,
            offset: args.offset,
            instruction: &instr,
            result: Some(&display),
        },
        alloc,
    )
}

pub(super) fn is_bibliography_sdt(sdt: &OoxmlElement) -> bool {
    if sdt.kind != NodeKind::ContentControl {
        return false;
    }
    has_doc_part_gallery(sdt, &["Bibliography", "Bibliographies"])
        || find_field_instruction_by_kw(sdt, "BIBLIOGRAPHY").is_some()
}

pub(super) fn build_styled_para(
    style_id: &str,
    mut runs: Vec<OoxmlNode>,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let pstyle = builder.generic_wml(
        alloc.alloc(),
        "pStyle",
        vec![builder.attr("val", style_id)],
        Vec::new(),
    );
    let ppr = builder.elem(
        alloc.alloc(),
        NodeKind::ParagraphProperties,
        "pPr",
        Vec::new(),
        vec![OoxmlNode::Element(pstyle)],
    );
    let mut children = Vec::with_capacity(runs.len() + 1);
    children.push(OoxmlNode::Element(ppr));
    children.append(&mut runs);
    OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Paragraph,
        "p",
        Vec::new(),
        children,
    ))
}

pub(super) fn build_bibliography_field_paragraphs(
    entries: &[String],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let (_, begin_run) = fld_char_run("begin", builder, alloc);
    let instr_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(wml_instr_text_elem(
            builder,
            alloc,
            " BIBLIOGRAPHY ",
        ))],
    ));
    let (_, sep_run) = fld_char_run("separate", builder, alloc);
    let (_, end_run) = fld_char_run("end", builder, alloc);

    if entries.is_empty() {
        return vec![build_styled_para(
            "Bibliography",
            vec![begin_run, instr_run, sep_run, end_run],
            builder,
            alloc,
        )];
    }

    let total = entries.len();
    let mut paragraphs = Vec::with_capacity(total);
    for (idx, entry) in entries.iter().enumerate() {
        let mut runs = Vec::with_capacity(5);
        if idx == 0 {
            runs.push(begin_run.clone());
            runs.push(instr_run.clone());
            runs.push(sep_run.clone());
        }
        runs.push(OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Run,
            "r",
            Vec::new(),
            vec![OoxmlNode::Element(builder.text_elem(alloc, entry))],
        )));
        if idx + 1 == total {
            runs.push(end_run.clone());
        }
        paragraphs.push(build_styled_para("Bibliography", runs, builder, alloc));
    }
    paragraphs
}

pub(super) fn build_bibliography_sdt_element(
    part: &OoxmlPart,
    title: &str,
    entries: &[String],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (NodeId, Arc<OoxmlElement>) {
    let sdt_num_id = allocate_unique_sdt_id(part);
    let doc_part_gallery = builder.generic_wml(
        alloc.alloc(),
        "docPartGallery",
        vec![builder.attr("val", "Bibliography")],
        Vec::new(),
    );
    let doc_part_unique =
        builder.generic_wml(alloc.alloc(), "docPartUnique", Vec::new(), Vec::new());
    let doc_part_obj = builder.generic_wml(
        alloc.alloc(),
        "docPartObj",
        Vec::new(),
        vec![
            OoxmlNode::Element(doc_part_gallery),
            OoxmlNode::Element(doc_part_unique),
        ],
    );
    let id_elem = builder.generic_wml(
        alloc.alloc(),
        "id",
        vec![builder.attr("val", sdt_num_id.to_string())],
        Vec::new(),
    );
    let sdt_pr = builder.elem(
        alloc.alloc(),
        NodeKind::ContentControlProperties,
        "sdtPr",
        Vec::new(),
        vec![
            OoxmlNode::Element(id_elem),
            OoxmlNode::Element(doc_part_obj),
        ],
    );

    let mut paras = Vec::new();
    let trimmed_title = title.trim();
    if !trimmed_title.is_empty() {
        let title_run = OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Run,
            "r",
            Vec::new(),
            vec![OoxmlNode::Element(builder.text_elem(alloc, trimmed_title))],
        ));
        paras.push(build_styled_para(
            "BibliographyHeading",
            vec![title_run],
            builder,
            alloc,
        ));
    }
    paras.extend(build_bibliography_field_paragraphs(entries, builder, alloc));

    let sdt_content = builder.elem(
        alloc.alloc(),
        NodeKind::ContentControlContent,
        "sdtContent",
        Vec::new(),
        paras,
    );
    let sdt_id = alloc.alloc();
    let sdt = builder.elem(
        sdt_id,
        NodeKind::ContentControl,
        "sdt",
        Vec::new(),
        vec![OoxmlNode::Element(sdt_pr), OoxmlNode::Element(sdt_content)],
    );
    (sdt_id, sdt)
}

pub(super) fn validate_bib_entries(entries: &[String]) -> Result<(), StoreRejection> {
    for entry in entries {
        validate_inline_plain_text("bibliography entry", entry)?;
    }
    Ok(())
}

pub(super) fn apply_insert_bibliography(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    insert_after_paragraph_id: Option<NodeId>,
    title: &str,
    entries: &[String],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_inline_plain_text("bibliography title", title)?;
    validate_bib_entries(entries)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let (parent_id, parent, insert_pos) = match insert_after_paragraph_id {
        Some(anchor_id) => {
            resolve_block_insertion(&part, index, anchor_id, true, "InsertBibliography")?
        }
        None => find_body_insertion_tail(&part, index)?,
    };

    let builder = WmlBuilder::for_part(&part);
    let (sdt_id, sdt) = build_bibliography_sdt_element(&part, title, entries, &builder, alloc);

    let mut next_children = parent.children.to_vec();
    next_children.insert(insert_pos, OoxmlNode::Element(sdt));
    let updated_parent = parent.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![parent_id],
        created_nodes: vec![sdt_id],
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn para_has_pstyle(para: &OoxmlElement, target_style: &str) -> bool {
    find_ppr(para).is_some_and(|(_, ppr)| {
        ppr.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|c| c.is_wml("pStyle") && c.wml_attr("val") == Some(target_style))
    })
}

pub(super) fn check_bibliography_sdt_updatable(
    part: &OoxmlPart,
    index: &PartIndex,
    bibliography_id: NodeId,
) -> Result<(Arc<OoxmlElement>, usize), StoreRejection> {
    let sdt = find_element_indexed(part, index, bibliography_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if !is_bibliography_sdt(&sdt) {
        return Err(StoreRejection::InvalidOperation(
            "target content control is not a Bibliography".to_owned(),
        ));
    }
    if has_revision_ancestor(part, index, bibliography_id) || subtree_has_revision_markup(&sdt) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let anc = ancestor_sdt_lock(part, index, bibliography_id);
    if anc.content_locked || anc.data_bound || sdt_is_locked(&sdt, false, true) {
        return Err(StoreRejection::ContentControlLocked);
    }

    let content_idx = sdt_content_index(&sdt).ok_or_else(|| {
        StoreRejection::InvalidOperation("Bibliography SDT is missing sdtContent".to_owned())
    })?;
    let content = sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    if subtree_has_locked_sdt(content) {
        return Err(StoreRejection::ContentControlLocked);
    }
    Ok((sdt, content_idx))
}

/// Returns `true` when `bibliography_id` in `part` can be replaced without lock or revision rejection.
#[must_use]
pub fn is_bibliography_sdt_updatable(
    part: &OoxmlPart,
    index: &PartIndex,
    bibliography_id: NodeId,
) -> bool {
    check_bibliography_sdt_updatable(part, index, bibliography_id).is_ok()
}

pub(super) fn apply_replace_bibliography_result(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    bibliography_id: NodeId,
    entries: &[String],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_bib_entries(entries)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let (sdt, content_idx) = check_bibliography_sdt_updatable(&part, index, bibliography_id)?;
    let content = sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;

    let mut next_paras = Vec::new();
    for ch in &content.children {
        if let Some(ce) = ch.as_element()
            && ce.kind == NodeKind::Paragraph
            && para_has_pstyle(ce, "BibliographyHeading")
            && find_field_instruction_by_kw(ce, "BIBLIOGRAPHY").is_none()
        {
            next_paras.push(OoxmlNode::Element(clone_subtree_fresh_ids(ce, alloc)));
        } else {
            break;
        }
    }
    let builder = WmlBuilder::for_part(&part);
    next_paras.extend(build_bibliography_field_paragraphs(
        entries, &builder, alloc,
    ));
    let updated_content = content.with_children(next_paras);

    let mut deleted = Vec::new();
    collect_subtree_ids(content, &mut deleted);

    let mut next_sdt_children = sdt.children.to_vec();
    next_sdt_children[content_idx] = OoxmlNode::Element(updated_content);
    let updated_sdt = sdt.with_children(next_sdt_children);
    let updated_part = replace_element_in_part(&part, index, bibliography_id, updated_sdt)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![bibliography_id],
        created_nodes: Vec::new(),
        deleted_nodes: deleted,
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn rewrite_page_num_in_nodes(
    nodes: &mut [OoxmlNode],
    new_page: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> bool {
    // Prefer updating last text-bearing run (after tab / PAGEREF result).
    for idx in (0..nodes.len()).rev() {
        let Some(ce) = nodes[idx].as_element().cloned() else {
            continue;
        };
        if ce.kind == NodeKind::Hyperlink {
            let mut inner = ce.children.to_vec();
            if rewrite_page_num_in_nodes(&mut inner, new_page, builder, alloc) {
                nodes[idx] = OoxmlNode::Element(ce.with_children(inner));
                return true;
            }
        } else if is_run_like(&ce)
            && ce
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|c| c.kind == NodeKind::Text)
        {
            let rpr = find_rpr(&ce).map(|(_, p)| p);
            let mut ch = Vec::with_capacity(2);
            if let Some(p) = rpr {
                ch.push(OoxmlNode::Element(clone_subtree_fresh_ids(p, alloc)));
            }
            ch.push(OoxmlNode::Element(builder.text_elem(alloc, new_page)));
            nodes[idx] = OoxmlNode::Element(ce.with_children(ch));
            return true;
        }
    }
    false
}

pub(super) fn extract_toc_entry_keys(para: &OoxmlElement) -> (Option<String>, String) {
    let mut anchor = None;
    for child in &para.children {
        if let Some(ce) = child.as_element()
            && ce.kind == NodeKind::Hyperlink
            && let Some(a) = ce.wml_attr("anchor")
        {
            anchor = Some(a.to_owned());
            break;
        }
    }
    let full_text = project_final_paragraph_text(para);
    let title = full_text
        .split('\t')
        .next()
        .unwrap_or(&full_text)
        .trim()
        .to_owned();
    (anchor, title)
}

pub(super) fn apply_rewrite_toc_page_numbers(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    toc_id: NodeId,
    page_numbers: &BTreeMap<String, String>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    for (k, v) in page_numbers {
        validate_non_empty_xml("TOC key", k)?;
        validate_non_empty_xml("TOC page number", v)?;
        validate_inline_plain_text("TOC page number", v)?;
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let sdt = require_editable_toc_sdt(&part, index, toc_id, false)?.clone();
    let content_idx = sdt_content_index(&sdt).ok_or_else(|| {
        StoreRejection::InvalidOperation("TOC SDT is missing sdtContent".to_owned())
    })?;
    let content = sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    if subtree_has_locked_sdt(content) {
        return Err(StoreRejection::ContentControlLocked);
    }

    let builder = WmlBuilder::for_part(&part);
    let mut next_paras = content.children.to_vec();
    let mut dirty = Vec::new();
    for node in &mut next_paras {
        let Some(para) = node.as_element().cloned() else {
            continue;
        };
        if para.kind != NodeKind::Paragraph {
            continue;
        }
        let (anchor, title) = extract_toc_entry_keys(&para);
        let replacement = anchor
            .as_deref()
            .and_then(|a| page_numbers.get(a))
            .or_else(|| page_numbers.get(&title));
        if let Some(new_page) = replacement {
            let mut ch = para.children.to_vec();
            if rewrite_page_num_in_nodes(&mut ch, new_page, &builder, alloc) {
                dirty.push(para.id);
                *node = OoxmlNode::Element(para.with_children(ch));
            }
        }
    }

    let mut next_sdt_children = sdt.children.to_vec();
    next_sdt_children[content_idx] = OoxmlNode::Element(content.with_children(next_paras));
    let updated_sdt = sdt.with_children(next_sdt_children);
    let updated_part = replace_element_in_part(&part, index, toc_id, updated_sdt)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: dirty,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn subtree_has_rels_attr(elem: &OoxmlElement) -> bool {
    if elem
        .attributes
        .iter()
        .any(|a| a.namespace == XmlNamespace::Rels)
    {
        return true;
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|ce| subtree_has_rels_attr(ce))
}

pub(super) fn parse_omml_fragment(
    xml: &str,
    part: &OoxmlPart,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let trimmed = xml.trim();
    if trimmed.is_empty() || trimmed.starts_with("<?") || trimmed.starts_with("<!") {
        return Err(StoreRejection::InvalidArgs(
            "OMML XML must be a single <m:oMath> or <m:oMathPara> element without XML declarations or DTDs"
                .to_owned(),
        ));
    }
    let wrapped = format!(r#"<w:p xmlns:w="{WML_NS}" xmlns:m="{OMML_NS}">{trimmed}</w:p>"#);
    if wrapped.len() > ResourceLimits::DEFAULT.max_part_bytes {
        return Err(StoreRejection::InvalidArgs(
            "OMML XML fragment exceeds size limit".to_owned(),
        ));
    }
    let raw = read_xml_bounded(wrapped.as_bytes(), &ResourceLimits::DEFAULT)
        .map_err(|e| StoreRejection::InvalidArgs(format!("invalid OMML XML: {e}")))?;
    let mut warnings = WarningCollector::new(16);
    let wrapper_id = PartId::new("word/document.xml")
        .map_err(|e| StoreRejection::InvalidOperation(e.to_string()))?;
    let built = build_ooxml_part(wrapper_id, "application/xml", &raw, &mut warnings)
        .map_err(|e| StoreRejection::InvalidArgs(format!("invalid OMML XML: {e}")))?;

    let elems: Vec<&Arc<OoxmlElement>> = built
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .collect();
    if elems.len() != 1 || !built.root.children.iter().all(|c| !c.is_text()) {
        return Err(StoreRejection::InvalidArgs(
            "OMML fragment must parse to a single <m:oMath> or <m:oMathPara> element".to_owned(),
        ));
    }
    let eq = elems[0];
    if eq.namespace != XmlNamespace::Omml
        || !matches!(eq.local_name.as_ref(), "oMath" | "oMathPara")
    {
        return Err(StoreRejection::InvalidArgs(
            "equation root must be <m:oMath> or <m:oMathPara>".to_owned(),
        ));
    }
    if subtree_has_revision_markup(eq) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    if subtree_has_rels_attr(eq) {
        return Err(StoreRejection::InvalidArgs(
            "raw OMML fragments cannot reference external relationships".to_owned(),
        ));
    }
    let cloned = clone_subtree_fresh_ids(eq, alloc);
    Ok(ensure_ns_bindings_if_absent(
        part,
        cloned,
        &[("m", XmlNamespace::Omml)],
    ))
}

pub(super) fn build_linear_omml_elem(
    text: &str,
    display: bool,
    part: &OoxmlPart,
    alloc: &mut NodeIdAllocator,
) -> Arc<OoxmlElement> {
    let root = crate::latex_omml::linear_text_to_omml(text, display, alloc);
    ensure_ns_bindings_if_absent(part, root, &[("m", XmlNamespace::Omml)])
}

pub(super) fn build_equation_element(
    equation: &EquationInput,
    part: &OoxmlPart,
    alloc: &mut NodeIdAllocator,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    match equation {
        EquationInput::OmmlXml(xml) => parse_omml_fragment(xml, part, alloc),
        EquationInput::LinearText(text) => {
            validate_non_empty_xml("equation text", text)?;
            validate_inline_plain_text("equation text", text)?;
            Ok(build_linear_omml_elem(text, false, part, alloc))
        }
        EquationInput::Linear { text, display } => {
            validate_non_empty_xml("equation text", text)?;
            validate_inline_plain_text("equation text", text)?;
            Ok(build_linear_omml_elem(text, *display, part, alloc))
        }
        EquationInput::Latex { source, display } => {
            let elem = latex_to_omml(source, *display, alloc).map_err(|err| {
                StoreRejection::InvalidArgs(format!(
                    "invalid LaTeX equation at offset {}: {}",
                    err.offset, err.message
                ))
            })?;
            Ok(ensure_ns_bindings_if_absent(
                part,
                elem,
                &[("m", XmlNamespace::Omml)],
            ))
        }
    }
}
