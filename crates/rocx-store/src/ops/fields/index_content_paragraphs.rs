use super::{
    AppliedOpSummary, Arc, CompiledIndexParagraph, ComplexFieldInsertArgs, DEFAULT_TOC_INSTR,
    ImpactClass, IndexEntrySpec, InsertIndexArgs, NodeId, NodeIdAllocator, NodeKind, OoxmlElement,
    OoxmlNode, OoxmlPackage, OoxmlPart, PartId, PartIndex, StoreRejection, TocEntry, WmlBuilder,
    allocate_unique_sdt_id, ancestor_sdt_lock, build_toc_content_paragraphs,
    check_block_subtree_removable, collect_subtree_ids, commit_part_to_package,
    find_element_indexed, first_seq_identifier, fld_char_run, has_revision_ancestor,
    insert_complex_field_at, is_paragraph_forms_protected, replace_element_in_part,
    resolve_block_insertion, sdt_content_index, subtree_has_locked_sdt,
    subtree_has_revision_markup, tokenize_field_args, validate_inline_plain_text,
    validate_non_empty_xml, validate_toc_entries, wml_instr_text_elem,
};

pub(super) fn validate_caption_label(kind: &str, label: &str) -> Result<String, StoreRejection> {
    validate_non_empty_xml(kind, label)?;
    validate_inline_plain_text(kind, label)?;
    let trimmed = label.trim();
    if trimmed.is_empty() || trimmed.contains(['"', '\\']) {
        return Err(StoreRejection::InvalidArgs(format!(
            "{kind} cannot be empty or contain quotes/backslashes"
        )));
    }
    Ok(trimmed.to_owned())
}

pub(super) fn count_existing_seq_before(
    elem: &OoxmlElement,
    target_label: &str,
    count: &mut usize,
) {
    if elem.kind == NodeKind::FldSimple
        && let Some(instr) = elem.wml_attr("instr")
    {
        let mut parts = instr.trim().splitn(2, char::is_whitespace);
        if parts
            .next()
            .is_some_and(|kw| kw.eq_ignore_ascii_case("SEQ"))
            && let Some(args) = tokenize_field_args(parts.next().unwrap_or(""))
            && let Some(id) = first_seq_identifier(&args)
            && id.eq_ignore_ascii_case(target_label)
        {
            *count += 1;
        }
        return;
    }
    if elem.kind == NodeKind::InstrText || elem.is_wml("instrText") {
        let mut s = String::new();
        for c in &elem.children {
            if let Some(t) = c.as_text() {
                s.push_str(&t.value);
            }
        }
        let mut parts = s.trim().splitn(2, char::is_whitespace);
        if parts
            .next()
            .is_some_and(|kw| kw.eq_ignore_ascii_case("SEQ"))
            && let Some(args) = tokenize_field_args(parts.next().unwrap_or(""))
            && let Some(id) = first_seq_identifier(&args)
            && id.eq_ignore_ascii_case(target_label)
        {
            *count += 1;
        }
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            count_existing_seq_before(ce, target_label, count);
        }
    }
}

pub(super) fn build_fld_simple(
    instr: &str,
    cached_text: &str,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> OoxmlNode {
    let text_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(builder.text_elem(alloc, cached_text))],
    ));
    OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::FldSimple,
        "fldSimple",
        vec![builder.attr("instr", instr)],
        vec![text_run],
    ))
}

pub(super) fn find_body_insertion_tail(
    part: &OoxmlPart,
    index: &PartIndex,
) -> Result<(NodeId, Arc<OoxmlElement>, usize), StoreRejection> {
    let body = part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body)
        .ok_or_else(|| StoreRejection::InvalidOperation("document is missing <w:body>".to_owned()))?
        .clone();
    if has_revision_ancestor(part, index, body.id) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let pos = body
        .children
        .iter()
        .position(|n| n.as_element().is_some_and(|e| e.is_wml("sectPr")))
        .unwrap_or(body.children.len());
    Ok((body.id, body, pos))
}

pub(super) fn find_field_instruction_by_kw(elem: &OoxmlElement, kw_upper: &str) -> Option<String> {
    if elem.kind == NodeKind::InstrText || elem.is_wml("instrText") {
        let mut s = String::new();
        for c in &elem.children {
            if let Some(t) = c.as_text() {
                s.push_str(&t.value);
            }
        }
        if s.split_whitespace()
            .next()
            .is_some_and(|kw| kw.eq_ignore_ascii_case(kw_upper))
        {
            return Some(s.trim().to_owned());
        }
    }
    if elem.kind == NodeKind::FldSimple
        && let Some(instr) = elem.wml_attr("instr")
        && instr
            .split_whitespace()
            .next()
            .is_some_and(|kw| kw.eq_ignore_ascii_case(kw_upper))
    {
        return Some(instr.trim().to_owned());
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_field_instruction_by_kw(ce, kw_upper)
        {
            return Some(found);
        }
    }
    None
}

pub(super) fn find_toc_instruction(elem: &OoxmlElement) -> Option<String> {
    find_field_instruction_by_kw(elem, "TOC")
}

pub(super) fn find_index_instruction(elem: &OoxmlElement) -> Option<String> {
    find_field_instruction_by_kw(elem, "INDEX")
}

pub(super) fn has_doc_part_gallery(sdt: &OoxmlElement, galleries: &[&str]) -> bool {
    let Some(pr) = sdt
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlProperties || e.is_wml("sdtPr"))
    else {
        return false;
    };
    for child in &pr.children {
        if let Some(ce) = child.as_element()
            && ce.is_wml("docPartObj")
            && ce
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|g| {
                    g.is_wml("docPartGallery")
                        && g.wml_attr("val").is_some_and(|v| galleries.contains(&v))
                })
        {
            return true;
        }
    }
    false
}

pub(super) fn is_toc_sdt(sdt: &OoxmlElement) -> bool {
    if sdt.kind != NodeKind::ContentControl {
        return false;
    }
    has_doc_part_gallery(sdt, &["Table of Contents", "Table of Figures"])
        || find_toc_instruction(sdt).is_some()
}

pub(super) fn is_index_sdt(sdt: &OoxmlElement) -> bool {
    if sdt.kind != NodeKind::ContentControl {
        return false;
    }
    has_doc_part_gallery(sdt, &["Index"]) || find_index_instruction(sdt).is_some()
}

pub(crate) fn sdt_is_locked(sdt: &OoxmlElement, check_wrapper: bool, check_content: bool) -> bool {
    let Some(pr) = sdt
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlProperties || e.is_wml("sdtPr"))
    else {
        return false;
    };
    let mut wrapper = false;
    let mut content = false;
    let mut bound = false;
    for child in &pr.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::ContentControlDataBinding || ce.is_wml("dataBinding") {
            bound = true;
        } else if ce.is_wml("lock")
            && let Some(val) = ce.wml_attr("val")
        {
            match val {
                "sdtLocked" => wrapper = true,
                "contentLocked" => content = true,
                "sdtContentLocked" => {
                    wrapper = true;
                    content = true;
                }
                _ => {}
            }
        }
    }
    (check_wrapper && wrapper) || (check_content && (content || bound))
}

pub(super) fn require_editable_toc_sdt<'a>(
    part: &'a OoxmlPart,
    index: &PartIndex,
    toc_id: NodeId,
    check_wrapper: bool,
) -> Result<&'a Arc<OoxmlElement>, StoreRejection> {
    let sdt = find_element_indexed(part, index, toc_id).ok_or(StoreRejection::NodeNotFound)?;
    if !is_toc_sdt(sdt) {
        return Err(StoreRejection::InvalidOperation(
            "target content control is not a Table of Contents".to_owned(),
        ));
    }
    if has_revision_ancestor(part, index, toc_id) || subtree_has_revision_markup(sdt) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let anc = ancestor_sdt_lock(part, index, toc_id);
    if anc.content_locked
        || anc.data_bound
        || (check_wrapper && anc.wrapper_locked)
        || sdt_is_locked(sdt, check_wrapper, true)
    {
        return Err(StoreRejection::ContentControlLocked);
    }
    Ok(sdt)
}

/// Returns `true` when `toc_id` in `part_id` can be replaced without lock, revision, or `Forms` rejection.
#[must_use]
pub fn is_toc_sdt_updatable(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    index: &PartIndex,
    toc_id: NodeId,
) -> bool {
    let Some(part) = pkg.part(part_id) else {
        return false;
    };
    let Ok(sdt) = require_editable_toc_sdt(part, index, toc_id, false) else {
        return false;
    };
    let Some(content_idx) = sdt_content_index(sdt) else {
        return false;
    };
    let Some(content) = sdt.children[content_idx].as_element() else {
        return false;
    };
    !subtree_has_locked_sdt(content) && !is_paragraph_forms_protected(pkg, part_id, index, toc_id)
}

pub(super) fn apply_replace_toc_result(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    toc_id: NodeId,
    entries: &[TocEntry],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_toc_entries(entries)?;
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

    let instr = find_toc_instruction(&sdt).unwrap_or_else(|| DEFAULT_TOC_INSTR.to_owned());
    let builder = WmlBuilder::for_part(&part);
    let next_paras = build_toc_content_paragraphs(&instr, entries, &builder, alloc);
    let updated_content = content.with_children(next_paras);

    let mut deleted = Vec::new();
    collect_subtree_ids(content, &mut deleted);

    let mut next_sdt_children = sdt.children.to_vec();
    next_sdt_children[content_idx] = OoxmlNode::Element(updated_content);
    let updated_sdt = sdt.with_children(next_sdt_children);
    let updated_part = replace_element_in_part(&part, index, toc_id, updated_sdt)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![toc_id],
        created_nodes: Vec::new(),
        deleted_nodes: deleted,
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn apply_remove_toc(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    toc_id: NodeId,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let sdt = require_editable_toc_sdt(&part, index, toc_id, true)?.clone();
    if let Some(idx) = sdt_content_index(&sdt)
        && let Some(content) = sdt.children[idx].as_element()
        && subtree_has_locked_sdt(content)
    {
        return Err(StoreRejection::ContentControlLocked);
    }
    let loc = index.location(toc_id).ok_or(StoreRejection::NodeNotFound)?;
    let parent_id = loc.parent.ok_or(StoreRejection::NodeNotFound)?;
    let doomed = check_block_subtree_removable(&part, index, &sdt, parent_id, loc.story_root)?;

    let parent = find_element_indexed(&part, index, parent_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut next_children = parent.children.to_vec();
    next_children.remove(loc.child_index);
    let updated_parent = parent.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![parent_id],
        created_nodes: Vec::new(),
        deleted_nodes: doomed,
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn escape_field_quoted_arg(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '\\' | '"') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub(super) fn escape_xe_level_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '\\' | '"' | ':') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

pub(super) fn build_tc_instruction(
    text: &str,
    level: u8,
    identifier: Option<&str>,
) -> Result<String, StoreRejection> {
    if !(1..=9).contains(&level) {
        return Err(StoreRejection::InvalidArgs(format!(
            "TC entry level {level} must be in 1..=9"
        )));
    }
    validate_non_empty_xml("TC entry text", text)?;
    validate_inline_plain_text("TC entry text", text)?;
    if text.trim().is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "TC entry text cannot be blank".to_owned(),
        ));
    }
    let mut instr = format!(r#"TC "{}" \l {level}"#, escape_field_quoted_arg(text));
    if let Some(id) = identifier {
        let clean = validate_caption_label("TC identifier", id)?;
        instr.push_str(&format!(r#" \f "{clean}""#));
    }
    Ok(instr)
}

pub(super) fn build_xe_instruction(spec: &IndexEntrySpec) -> Result<String, StoreRejection> {
    validate_non_empty_xml("XE main_entry", &spec.main_entry)?;
    validate_inline_plain_text("XE main_entry", &spec.main_entry)?;
    if spec.main_entry.trim().is_empty() {
        return Err(StoreRejection::InvalidArgs(
            "XE main_entry cannot be blank".to_owned(),
        ));
    }
    let mut full_entry = escape_xe_level_text(spec.main_entry.trim());
    if let Some(ref sub) = spec.sub_entry {
        validate_non_empty_xml("XE sub_entry", sub)?;
        validate_inline_plain_text("XE sub_entry", sub)?;
        if sub.trim().is_empty() {
            return Err(StoreRejection::InvalidArgs(
                "XE sub_entry cannot be blank".to_owned(),
            ));
        }
        full_entry.push(':');
        full_entry.push_str(&escape_xe_level_text(sub.trim()));
    }
    let mut instr = format!(r#"XE "{full_entry}""#);
    if let Some(ref xref) = spec.cross_ref {
        validate_non_empty_xml("XE cross_ref", xref)?;
        validate_inline_plain_text("XE cross_ref", xref)?;
        if xref.trim().is_empty() {
            return Err(StoreRejection::InvalidArgs(
                "XE cross_ref cannot be blank".to_owned(),
            ));
        }
        instr.push_str(&format!(
            r#" \t "{}""#,
            escape_field_quoted_arg(xref.trim())
        ));
    }
    if let Some(ref bm) = spec.range_bookmark {
        let clean_bm = validate_caption_label("XE range_bookmark", bm)?;
        instr.push_str(&format!(r#" \r "{clean_bm}""#));
    }
    if spec.bold {
        instr.push_str(r" \b");
    }
    if spec.italic {
        instr.push_str(r" \i");
    }
    Ok(instr)
}

pub(super) fn apply_insert_tc_entry(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &(NodeId, usize, &str, u8, Option<&str>),
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let (paragraph_id, offset, text, level, identifier) = *args;
    let instr = build_tc_instruction(text, level, identifier)?;
    insert_complex_field_at(
        pkg,
        index,
        target_part,
        &ComplexFieldInsertArgs {
            paragraph_id,
            offset,
            instruction: &instr,
            result: None,
        },
        alloc,
    )
}

pub(super) fn apply_insert_xe_entry(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    paragraph_id: NodeId,
    offset: usize,
    spec: &IndexEntrySpec,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    let instr = build_xe_instruction(spec)?;
    insert_complex_field_at(
        pkg,
        index,
        target_part,
        &ComplexFieldInsertArgs {
            paragraph_id,
            offset,
            instruction: &instr,
            result: None,
        },
        alloc,
    )
}

pub(super) fn validate_index_paragraphs(
    paragraphs: &[CompiledIndexParagraph],
) -> Result<(), StoreRejection> {
    for p in paragraphs {
        validate_non_empty_xml("index style_id", &p.style_id)?;
        validate_inline_plain_text("index style_id", &p.style_id)?;
        validate_inline_plain_text("index paragraph text", &p.text)?;
    }
    Ok(())
}

pub(super) fn build_index_content_paragraphs(
    index_instr: &str,
    paragraphs_in: &[CompiledIndexParagraph],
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
            &format!(" {} ", index_instr.trim()),
        ))],
    ));
    let (_, sep_run) = fld_char_run("separate", builder, alloc);
    let (_, end_run) = fld_char_run("end", builder, alloc);

    if paragraphs_in.is_empty() {
        let p = builder.elem(
            alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            vec![begin_run, instr_run, sep_run, end_run],
        );
        return vec![OoxmlNode::Element(p)];
    }

    let total = paragraphs_in.len();
    let mut paragraphs = Vec::with_capacity(total);
    for (idx, entry) in paragraphs_in.iter().enumerate() {
        let pstyle = builder.generic_wml(
            alloc.alloc(),
            "pStyle",
            vec![builder.attr("val", entry.style_id.as_str())],
            Vec::new(),
        );
        let ppr = builder.elem(
            alloc.alloc(),
            NodeKind::ParagraphProperties,
            "pPr",
            Vec::new(),
            vec![OoxmlNode::Element(pstyle)],
        );
        let mut children = Vec::with_capacity(6);
        children.push(OoxmlNode::Element(ppr));
        if idx == 0 {
            children.push(begin_run.clone());
            children.push(instr_run.clone());
            children.push(sep_run.clone());
        }
        let text_run = OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Run,
            "r",
            Vec::new(),
            vec![OoxmlNode::Element(builder.text_elem(alloc, &entry.text))],
        ));
        children.push(text_run);
        if idx + 1 == total {
            children.push(end_run.clone());
        }
        let para = builder.elem(
            alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            children,
        );
        paragraphs.push(OoxmlNode::Element(para));
    }
    paragraphs
}

pub(super) fn build_index_sdt_element(
    part: &OoxmlPart,
    index_instr: &str,
    paragraphs: &[CompiledIndexParagraph],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (NodeId, Arc<OoxmlElement>) {
    let sdt_num_id = allocate_unique_sdt_id(part);
    let doc_part_gallery = builder.generic_wml(
        alloc.alloc(),
        "docPartGallery",
        vec![builder.attr("val", "Index")],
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
    let paras = build_index_content_paragraphs(index_instr, paragraphs, builder, alloc);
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

pub(super) fn apply_insert_index(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &InsertIndexArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if !(1..=4).contains(&args.columns) {
        return Err(StoreRejection::InvalidArgs(format!(
            "index columns {} must be in 1..=4",
            args.columns
        )));
    }
    let clean_entry_type = match args.entry_type {
        Some(et) => {
            validate_non_empty_xml("index entry_type", et)?;
            validate_inline_plain_text("index entry_type", et)?;
            let trimmed = et.trim();
            if trimmed.is_empty() || trimmed.starts_with('\\') {
                return Err(StoreRejection::InvalidArgs(
                    "index entry_type cannot be blank or start with `\\`".to_owned(),
                ));
            }
            Some(trimmed)
        }
        None => None,
    };
    if let Some(sep) = args.separator {
        validate_inline_plain_text("index separator", sep)?;
    }
    validate_index_paragraphs(args.paragraphs)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let (parent_id, parent, insert_pos) = match args.insert_after_paragraph_id {
        Some(anchor_id) => resolve_block_insertion(&part, index, anchor_id, true, "InsertIndex")?,
        None => find_body_insertion_tail(&part, index)?,
    };

    let mut instr = format!(r#"INDEX \c "{}""#, args.columns);
    if args.heading_letter {
        instr.push_str(r#" \h "A""#);
    }
    if args.run_in {
        instr.push_str(r" \r");
    }
    if let Some(et) = clean_entry_type {
        instr.push_str(&format!(r#" \f "{}""#, escape_field_quoted_arg(et)));
    }
    if let Some(sep) = args.separator
        && sep != ", "
    {
        instr.push_str(&format!(r#" \e "{}""#, escape_field_quoted_arg(sep)));
    }
    let builder = WmlBuilder::for_part(&part);
    let (sdt_id, sdt) = build_index_sdt_element(&part, &instr, args.paragraphs, &builder, alloc);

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

pub(super) fn require_editable_index_sdt<'a>(
    part: &'a OoxmlPart,
    index: &PartIndex,
    index_id: NodeId,
    check_wrapper: bool,
) -> Result<&'a Arc<OoxmlElement>, StoreRejection> {
    let sdt = find_element_indexed(part, index, index_id).ok_or(StoreRejection::NodeNotFound)?;
    if !is_index_sdt(sdt) {
        return Err(StoreRejection::InvalidOperation(
            "target content control is not an Index".to_owned(),
        ));
    }
    if has_revision_ancestor(part, index, index_id) || subtree_has_revision_markup(sdt) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let anc = ancestor_sdt_lock(part, index, index_id);
    if anc.content_locked
        || anc.data_bound
        || (check_wrapper && anc.wrapper_locked)
        || sdt_is_locked(sdt, check_wrapper, true)
    {
        return Err(StoreRejection::ContentControlLocked);
    }
    Ok(sdt)
}

/// Returns `true` when `index_id` in `part_id` can be replaced without lock, revision, or `Forms` rejection.
#[must_use]
pub fn is_index_sdt_updatable(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    index: &PartIndex,
    index_id: NodeId,
) -> bool {
    let Some(part) = pkg.part(part_id) else {
        return false;
    };
    let Ok(sdt) = require_editable_index_sdt(part, index, index_id, false) else {
        return false;
    };
    let Some(content_idx) = sdt_content_index(sdt) else {
        return false;
    };
    let Some(content) = sdt.children[content_idx].as_element() else {
        return false;
    };
    !subtree_has_locked_sdt(content) && !is_paragraph_forms_protected(pkg, part_id, index, index_id)
}

pub(super) fn apply_replace_index_result(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    index_id: NodeId,
    paragraphs: &[CompiledIndexParagraph],
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    validate_index_paragraphs(paragraphs)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let sdt = require_editable_index_sdt(&part, index, index_id, false)?.clone();
    let content_idx = sdt_content_index(&sdt).ok_or_else(|| {
        StoreRejection::InvalidOperation("Index SDT is missing sdtContent".to_owned())
    })?;
    let content = sdt.children[content_idx]
        .as_element()
        .ok_or(StoreRejection::NodeNotFound)?;
    if subtree_has_locked_sdt(content) {
        return Err(StoreRejection::ContentControlLocked);
    }

    let instr = find_index_instruction(&sdt).unwrap_or_else(|| r#"INDEX \c "2" \h "A""#.to_owned());
    let builder = WmlBuilder::for_part(&part);
    let next_paras = build_index_content_paragraphs(&instr, paragraphs, &builder, alloc);
    let updated_content = content.with_children(next_paras);

    let mut deleted = Vec::new();
    collect_subtree_ids(content, &mut deleted);

    let mut next_sdt_children = sdt.children.to_vec();
    next_sdt_children[content_idx] = OoxmlNode::Element(updated_content);
    let updated_sdt = sdt.with_children(next_sdt_children);
    let updated_part = replace_element_in_part(&part, index, index_id, updated_sdt)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![index_id],
        created_nodes: Vec::new(),
        deleted_nodes: deleted,
        touched_parts: vec![target_part.clone()],
    })
}

pub(super) fn apply_remove_index(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    index_id: NodeId,
) -> Result<AppliedOpSummary, StoreRejection> {
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let sdt = require_editable_index_sdt(&part, index, index_id, true)?.clone();
    if let Some(idx) = sdt_content_index(&sdt)
        && let Some(content) = sdt.children[idx].as_element()
        && subtree_has_locked_sdt(content)
    {
        return Err(StoreRejection::ContentControlLocked);
    }
    let loc = index
        .location(index_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let parent_id = loc.parent.ok_or(StoreRejection::NodeNotFound)?;
    let doomed = check_block_subtree_removable(&part, index, &sdt, parent_id, loc.story_root)?;

    let parent = find_element_indexed(&part, index, parent_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let mut next_children = parent.children.to_vec();
    next_children.remove(loc.child_index);
    let updated_parent = parent.with_children(next_children);
    let updated_part = replace_element_in_part(&part, index, parent_id, updated_parent)?;
    commit_part_to_package(pkg, index, updated_part);

    Ok(AppliedOpSummary {
        impact: ImpactClass::FlowStructural,
        dirty_nodes: vec![parent_id],
        created_nodes: Vec::new(),
        deleted_nodes: doomed,
        touched_parts: vec![target_part.clone()],
    })
}
