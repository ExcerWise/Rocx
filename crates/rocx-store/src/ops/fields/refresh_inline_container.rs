use super::{
    AppliedOpSummary, Arc, BTreeMap, FieldEvalContext, HashSet, ImpactClass, InsertTocArgs, NodeId,
    NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartId, PartIndex,
    StoreRejection, TocEntry, WmlBuilder, ancestor_sdt_lock, build_result_run,
    commit_part_to_package, extract_fld_simple_rpr, find_complex_field_span, find_element_indexed,
    find_first_fld_char_in_run, find_ppr, fld_char_run, has_revision_ancestor,
    is_allowed_field_instruction, is_run_like, is_valid_block_container,
    normalize_field_runs_if_packed, parse_i32_bytes, project_final_paragraph_text,
    replace_complex_field_result_in_children, replace_element_in_part, subtree_has_locked_sdt,
    subtree_has_revision_markup, tokenize_field_args, validate_inline_plain_text,
    validate_inline_text_value, validate_non_empty_xml, wml_instr_text_elem,
};

pub(super) fn collect_bookmark_texts_in_children(
    children: &[OoxmlNode],
    open_bms: &mut BTreeMap<String, String>,
    out: &mut BTreeMap<String, String>,
    id_to_name: &mut BTreeMap<String, String>,
) {
    for node in children {
        let Some(ce) = node.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::BookmarkStart {
            if let (Some(id), Some(name)) = (ce.wml_attr("id"), ce.wml_attr("name")) {
                id_to_name.insert(id.to_owned(), name.to_owned());
                open_bms.insert(id.to_owned(), String::new());
            }
        } else if ce.kind == NodeKind::BookmarkEnd {
            if let Some(id) = ce.wml_attr("id")
                && let Some(text) = open_bms.remove(id)
                && let Some(name) = id_to_name.get(id)
            {
                out.entry(name.clone()).or_insert(text);
            }
        } else if !open_bms.is_empty() {
            let chunk = match ce.kind {
                NodeKind::Run => project_final_run_text(ce),
                _ => {
                    collect_bookmark_texts_in_children(&ce.children, open_bms, out, id_to_name);
                    String::new()
                }
            };
            if !chunk.is_empty() {
                for buf in open_bms.values_mut() {
                    buf.push_str(&chunk);
                }
            }
        } else {
            collect_bookmark_texts_in_children(&ce.children, open_bms, out, id_to_name);
        }
    }
}

pub(super) fn project_final_run_text(run: &OoxmlElement) -> String {
    let mut out = String::new();
    for child in &run.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::Text {
            for t in &ce.children {
                if let Some(txt) = t.as_text() {
                    out.push_str(&txt.value);
                }
            }
        } else if ce.kind == NodeKind::Tab {
            out.push('\t');
        }
    }
    out
}

pub(super) fn build_eval_context(part: &OoxmlPart) -> FieldEvalContext {
    let mut bookmarks = BTreeMap::new();
    let mut style_texts = BTreeMap::new();
    let mut open_bms = BTreeMap::new();
    let mut id_to_name = BTreeMap::new();

    fn walk(
        elem: &OoxmlElement,
        open_bms: &mut BTreeMap<String, String>,
        bookmarks: &mut BTreeMap<String, String>,
        id_to_name: &mut BTreeMap<String, String>,
        style_texts: &mut BTreeMap<String, String>,
    ) {
        if elem.kind == NodeKind::Paragraph {
            collect_bookmark_texts_in_children(&elem.children, open_bms, bookmarks, id_to_name);
            if let Some((_, ppr)) = find_ppr(elem)
                && let Some(style) = ppr
                    .children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| c.is_wml("pStyle"))
                    .and_then(|c| c.wml_attr("val"))
            {
                let text = project_final_paragraph_text(elem);
                if !text.is_empty() {
                    style_texts.entry(style.to_owned()).or_insert(text);
                }
            }
            return;
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                walk(ce, open_bms, bookmarks, id_to_name, style_texts);
            }
        }
    }

    walk(
        &part.root,
        &mut open_bms,
        &mut bookmarks,
        &mut id_to_name,
        &mut style_texts,
    );
    FieldEvalContext {
        bookmarks,
        style_texts,
        seq_counters: BTreeMap::new(),
        autonum: 0,
    }
}

pub(super) fn evaluate_field_instruction(
    instr: &str,
    overrides: &BTreeMap<String, String>,
    ctx: &mut FieldEvalContext,
) -> Option<String> {
    if !is_allowed_field_instruction(instr) {
        return None;
    }
    let trimmed = instr.trim();
    if let Some(v) = overrides.get(trimmed) {
        return Some(v.clone());
    }
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let keyword = parts.next().unwrap_or("").to_ascii_uppercase();
    let rest = parts.next().unwrap_or("").trim();
    if let Some(v) = overrides
        .iter()
        .find(|(k, _)| k.trim().eq_ignore_ascii_case(trimmed))
        .or_else(|| {
            overrides
                .iter()
                .find(|(k, _)| k.trim().eq_ignore_ascii_case(&keyword))
        })
        .map(|(_, v)| v)
    {
        return Some(v.clone());
    }
    match keyword.as_str() {
        "SEQ" => evaluate_seq_instruction(rest, &mut ctx.seq_counters),
        "AUTONUM" | "AUTONUMLGL" | "AUTONUMOUT" => {
            ctx.autonum += 1;
            Some(format!("{}.", ctx.autonum))
        }
        "REF" => {
            let args = tokenize_field_args(rest)?;
            let bm = args.into_iter().find(|t| !t.starts_with('\\'))?;
            ctx.bookmarks.get(&bm).cloned()
        }
        "STYLEREF" => {
            let args = tokenize_field_args(rest)?;
            let style = args.into_iter().find(|t| !t.starts_with('\\'))?;
            if let Some(txt) = ctx.style_texts.get(&style) {
                return Some(txt.clone());
            }
            if matches!(
                style.trim(),
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"
            ) {
                let heading_key = format!("Heading{}", style.trim());
                return ctx.style_texts.get(&heading_key).cloned();
            }
            None
        }
        _ => None,
    }
}

pub(super) fn evaluate_seq_instruction(
    rest: &str,
    seq_counters: &mut BTreeMap<String, usize>,
) -> Option<String> {
    let args = tokenize_field_args(rest)?;
    let ident = first_seq_identifier(&args)?.to_ascii_uppercase();
    let mut reset_to = None;
    let mut repeat_current = false;
    let mut hide = false;
    let mut i = 0usize;
    while i < args.len() {
        match args[i].to_ascii_lowercase().as_str() {
            "\\r" => {
                if let Some(v) = args.get(i + 1).and_then(|s| s.trim().parse::<usize>().ok()) {
                    reset_to = Some(v);
                }
                i += 2;
            }
            "\\c" => {
                repeat_current = true;
                i += 1;
            }
            "\\h" => {
                hide = true;
                i += 1;
            }
            "\\s" | "\\*" | "\\#" => i += 2,
            _ => i += 1,
        }
    }
    let count = seq_counters.entry(ident).or_insert(0);
    if let Some(r) = reset_to {
        *count = r;
    } else if !repeat_current {
        *count += 1;
    } else if *count == 0 {
        *count = 1;
    }
    if hide {
        Some(String::new())
    } else {
        Some(count.to_string())
    }
}

pub(super) fn first_seq_identifier(args: &[String]) -> Option<&str> {
    let mut i = 0usize;
    while i < args.len() {
        let tok = args[i].as_str();
        if tok.starts_with('\\') {
            if matches!(
                tok.to_ascii_lowercase().as_str(),
                "\\r" | "\\s" | "\\*" | "\\#"
            ) {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        return Some(tok);
    }
    None
}

pub(super) fn refresh_inline_container(
    elem: &Arc<OoxmlElement>,
    overrides: &BTreeMap<String, String>,
    ctx: &mut FieldEvalContext,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    dirty: &mut Vec<NodeId>,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    let mut cur_children = elem.children.to_vec();
    let mut changed = false;

    let mut i = 0usize;
    while i < cur_children.len() {
        let Some(ce) = cur_children[i].as_element().cloned() else {
            i += 1;
            continue;
        };
        if ce.kind == NodeKind::FldSimple {
            if let Some(instr) = ce.wml_attr("instr")
                && let Some(val) = evaluate_field_instruction(instr, overrides, ctx)
            {
                let rpr = extract_fld_simple_rpr(&ce).cloned();
                let next_ch = if val.is_empty() {
                    Vec::new()
                } else {
                    vec![build_result_run(&val, rpr.as_ref(), builder, alloc)]
                };
                cur_children[i] = OoxmlNode::Element(ce.with_children(next_ch));
                changed = true;
            }
            i += 1;
            continue;
        }
        if is_run_like(&ce)
            && let Some((_, fc_id, "begin")) = find_first_fld_char_in_run(&ce)
        {
            let normalized = normalize_field_runs_if_packed(&cur_children, fc_id, builder, alloc);
            if let Ok(span) = find_complex_field_span(&normalized, fc_id) {
                if let Some(val) = evaluate_field_instruction(&span.instruction, overrides, ctx) {
                    let (updated_children, _) = replace_complex_field_result_in_children(
                        &normalized,
                        fc_id,
                        &val,
                        builder,
                        alloc,
                    )?;
                    cur_children = updated_children;
                    changed = true;
                    i = find_complex_field_span(&cur_children, fc_id)
                        .map_or(i + 1, |new_span| new_span.end_run_idx + 1);
                    continue;
                }
                i = span.end_run_idx + 1;
                cur_children = normalized;
                continue;
            }
        }
        if matches!(
            ce.kind,
            NodeKind::Hyperlink | NodeKind::ContentControl | NodeKind::ContentControlContent
        ) || (ce.kind == NodeKind::Generic
            && matches!(
                ce.local_name.as_ref(),
                "smartTag" | "dir" | "bdo" | "customXml" | "sdt" | "sdtContent"
            ))
        {
            if subtree_has_locked_sdt(&ce) || subtree_has_revision_markup(&ce) {
                i += 1;
                continue;
            }
            let updated_sub = refresh_inline_container(&ce, overrides, ctx, builder, alloc, dirty)?;
            if !Arc::ptr_eq(&updated_sub, &ce) {
                cur_children[i] = OoxmlNode::Element(updated_sub);
                changed = true;
            }
        }
        i += 1;
    }

    if changed {
        if !dirty.contains(&elem.id) {
            dirty.push(elem.id);
        }
        Ok(elem.with_children(cur_children))
    } else {
        Ok(Arc::clone(elem))
    }
}

pub(super) fn refresh_tree_walk(
    elem: &Arc<OoxmlElement>,
    overrides: &BTreeMap<String, String>,
    ctx: &mut FieldEvalContext,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
    dirty: &mut Vec<NodeId>,
) -> Result<Arc<OoxmlElement>, StoreRejection> {
    if elem.kind.is_content_revision_kind()
        || ((elem.kind == NodeKind::ContentControl || elem.is_wml("sdt"))
            && subtree_has_locked_sdt(elem))
    {
        return Ok(Arc::clone(elem));
    }
    if elem.kind == NodeKind::Paragraph {
        if subtree_has_revision_markup(elem) {
            return Ok(Arc::clone(elem));
        }
        return refresh_inline_container(elem, overrides, ctx, builder, alloc, dirty);
    }
    let mut changed = false;
    let mut next_children = Vec::with_capacity(elem.children.len());
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            next_children.push(child.clone());
            continue;
        };
        let updated = refresh_tree_walk(ce, overrides, ctx, builder, alloc, dirty)?;
        if !Arc::ptr_eq(&updated, ce) {
            changed = true;
        }
        next_children.push(OoxmlNode::Element(updated));
    }
    if changed {
        Ok(elem.with_children(next_children))
    } else {
        Ok(Arc::clone(elem))
    }
}

pub(super) fn apply_refresh_field_results(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    overrides: &BTreeMap<String, String>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    for (k, v) in overrides {
        validate_non_empty_xml("field override key", k)?;
        validate_inline_text_value("field override value", v)?;
    }
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let builder = WmlBuilder::for_part(&part);
    let mut ctx = build_eval_context(&part);
    let mut dirty = Vec::new();
    let next_root =
        refresh_tree_walk(&part.root, overrides, &mut ctx, &builder, alloc, &mut dirty)?;
    if Arc::ptr_eq(&next_root, &part.root) {
        return Ok(AppliedOpSummary {
            impact: ImpactClass::TextLocal,
            dirty_nodes: Vec::new(),
            created_nodes: Vec::new(),
            deleted_nodes: Vec::new(),
            touched_parts: Vec::new(),
        });
    }
    let updated_part = OoxmlPart {
        part_id: part.part_id,
        content_type: part.content_type,
        root: next_root,
    };
    commit_part_to_package(pkg, index, updated_part);
    Ok(AppliedOpSummary {
        impact: ImpactClass::TextLocal,
        dirty_nodes: dirty,
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: vec![target_part.clone()],
    })
}

pub(crate) fn allocate_unique_sdt_id(part: &OoxmlPart) -> i32 {
    let mut used = HashSet::new();
    let mut max_id = 0i32;

    fn scan(elem: &OoxmlElement, used: &mut HashSet<i32>, max_id: &mut i32) {
        if elem.kind == NodeKind::ContentControlProperties {
            for child in &elem.children {
                if let Some(ce) = child.as_element()
                    && ce.is_wml("id")
                    && let Some(val) = ce.wml_attr("val")
                    && let Some(id) = parse_i32_bytes(val.as_bytes())
                {
                    used.insert(id);
                    if id > *max_id {
                        *max_id = id;
                    }
                }
            }
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                scan(ce, used, max_id);
            }
        }
    }

    scan(&part.root, &mut used, &mut max_id);
    let mut candidate = max_id.saturating_add(1).max(1);
    while used.contains(&candidate) {
        candidate = candidate.saturating_add(1);
    }
    candidate
}

pub(super) fn validate_toc_entries(entries: &[TocEntry]) -> Result<(), StoreRejection> {
    for entry in entries {
        if entry.level == 0 || entry.level > 9 {
            return Err(StoreRejection::InvalidArgs(format!(
                "TOC entry level {} must be in 1..=9",
                entry.level
            )));
        }
        validate_non_empty_xml("TOC entry title", &entry.title)?;
        validate_inline_plain_text("TOC entry title", &entry.title)?;
        validate_non_empty_xml("TOC entry page_number", &entry.page_number)?;
        validate_inline_plain_text("TOC entry page_number", &entry.page_number)?;
        if let Some(ref bm) = entry.bookmark {
            validate_non_empty_xml("TOC entry bookmark", bm)?;
            validate_inline_plain_text("TOC entry bookmark", bm)?;
        }
    }
    Ok(())
}

pub(super) fn build_toc_entry_nodes(
    entry: &TocEntry,
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let title_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(builder.text_elem(alloc, &entry.title))],
    ));
    let tab_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(builder.elem(
            alloc.alloc(),
            NodeKind::Tab,
            "tab",
            Vec::new(),
            Vec::new(),
        ))],
    ));
    let page_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(
            builder.text_elem(alloc, &entry.page_number),
        )],
    ));
    let items = vec![title_run, tab_run, page_run];
    if let Some(ref bm) = entry.bookmark {
        let link = builder.elem(
            alloc.alloc(),
            NodeKind::Hyperlink,
            "hyperlink",
            vec![builder.attr("anchor", bm.as_str())],
            items,
        );
        vec![OoxmlNode::Element(link)]
    } else {
        items
    }
}

pub(super) fn is_tof_instruction(toc_instr: &str) -> bool {
    let trimmed = toc_instr.trim();
    let mut split = trimmed.splitn(2, char::is_whitespace);
    let Some(kw) = split.next() else {
        return false;
    };
    if !kw.eq_ignore_ascii_case("TOC") {
        return false;
    }
    let Some(args) = tokenize_field_args(split.next().unwrap_or("")) else {
        return false;
    };
    args.iter()
        .any(|t| t.eq_ignore_ascii_case("\\c") || t.eq_ignore_ascii_case("\\a"))
}

pub(super) fn build_toc_content_paragraphs(
    toc_instr: &str,
    entries: &[TocEntry],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> Vec<OoxmlNode> {
    let is_tof = is_tof_instruction(toc_instr);
    let (_, begin_run) = fld_char_run("begin", builder, alloc);
    let instr_run = OoxmlNode::Element(builder.elem(
        alloc.alloc(),
        NodeKind::Run,
        "r",
        Vec::new(),
        vec![OoxmlNode::Element(wml_instr_text_elem(
            builder,
            alloc,
            &format!(" {} ", toc_instr.trim()),
        ))],
    ));
    let (_, sep_run) = fld_char_run("separate", builder, alloc);
    let (_, end_run) = fld_char_run("end", builder, alloc);

    if entries.is_empty() {
        let p = builder.elem(
            alloc.alloc(),
            NodeKind::Paragraph,
            "p",
            Vec::new(),
            vec![begin_run, instr_run, sep_run, end_run],
        );
        return vec![OoxmlNode::Element(p)];
    }

    let total = entries.len();
    let mut paragraphs = Vec::with_capacity(total);
    for (idx, entry) in entries.iter().enumerate() {
        let style_val = if is_tof {
            "TableOfFigures".to_owned()
        } else {
            format!("TOC{}", entry.level)
        };
        let pstyle = builder.generic_wml(
            alloc.alloc(),
            "pStyle",
            vec![builder.attr("val", style_val)],
            Vec::new(),
        );
        let ppr = builder.elem(
            alloc.alloc(),
            NodeKind::ParagraphProperties,
            "pPr",
            Vec::new(),
            vec![OoxmlNode::Element(pstyle)],
        );
        let mut children = Vec::with_capacity(8);
        children.push(OoxmlNode::Element(ppr));
        if idx == 0 {
            children.push(begin_run.clone());
            children.push(instr_run.clone());
            children.push(sep_run.clone());
        }
        children.extend(build_toc_entry_nodes(entry, builder, alloc));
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

pub(super) fn resolve_block_insertion(
    part: &OoxmlPart,
    index: &PartIndex,
    anchor_block_id: NodeId,
    insert_after: bool,
    op_label: &str,
) -> Result<(NodeId, Arc<OoxmlElement>, usize), StoreRejection> {
    let anchor =
        find_element_indexed(part, index, anchor_block_id).ok_or(StoreRejection::NodeNotFound)?;
    if !matches!(
        anchor.kind,
        NodeKind::Paragraph | NodeKind::Table | NodeKind::ContentControl
    ) {
        return Err(StoreRejection::InvalidOperation(format!(
            "{op_label} anchor must be a paragraph, table, or content control"
        )));
    }
    if has_revision_ancestor(part, index, anchor_block_id) {
        return Err(StoreRejection::TrackedChangesUnsupported);
    }
    let lock = ancestor_sdt_lock(part, index, anchor_block_id);
    if lock.content_locked || lock.data_bound {
        return Err(StoreRejection::ContentControlLocked);
    }

    let loc = index
        .location(anchor_block_id)
        .ok_or(StoreRejection::NodeNotFound)?;
    let parent_id = loc.parent.ok_or(StoreRejection::NodeNotFound)?;
    let parent = find_element_indexed(part, index, parent_id)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    if !is_valid_block_container(&parent) {
        return Err(StoreRejection::InvalidOperation(format!(
            "{op_label} requires anchor inside a block container"
        )));
    }
    let insert_pos = if insert_after {
        loc.child_index + 1
    } else {
        loc.child_index
    };
    Ok((parent_id, parent, insert_pos))
}

pub(super) fn build_toc_sdt_element(
    part: &OoxmlPart,
    gallery: &str,
    toc_instr: &str,
    entries: &[TocEntry],
    builder: &WmlBuilder,
    alloc: &mut NodeIdAllocator,
) -> (NodeId, Arc<OoxmlElement>) {
    let sdt_num_id = allocate_unique_sdt_id(part);
    let doc_part_gallery = builder.generic_wml(
        alloc.alloc(),
        "docPartGallery",
        vec![builder.attr("val", gallery)],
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
    let paras = build_toc_content_paragraphs(toc_instr, entries, builder, alloc);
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

pub(super) fn apply_insert_toc(
    pkg: &mut OoxmlPackage,
    index: &mut PartIndex,
    target_part: &PartId,
    args: &InsertTocArgs<'_>,
    alloc: &mut NodeIdAllocator,
) -> Result<AppliedOpSummary, StoreRejection> {
    if args.heading_max_level == 0 || args.heading_max_level > 9 {
        return Err(StoreRejection::InvalidArgs(format!(
            "heading_max_level {} must be in 1..=9",
            args.heading_max_level
        )));
    }
    validate_toc_entries(args.entries)?;
    let part = pkg
        .part(target_part)
        .ok_or(StoreRejection::NodeNotFound)?
        .clone();
    let (parent_id, parent, insert_pos) = resolve_block_insertion(
        &part,
        index,
        args.anchor_block_id,
        args.insert_after,
        "InsertToc",
    )?;
    let builder = WmlBuilder::for_part(&part);
    let toc_instr = format!(r#"TOC \o "1-{}" \h \z \u"#, args.heading_max_level);
    let (sdt_id, sdt) = build_toc_sdt_element(
        &part,
        "Table of Contents",
        &toc_instr,
        args.entries,
        &builder,
        alloc,
    );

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
