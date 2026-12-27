use super::{
    Arc, CT_PPR_SEQUENCE, CT_TBLPR_SEQUENCE, ElementMeta, HashMap, HashSet, MAX_FLATTEN_DEPTH,
    MAX_MERGED_PROPERTIES, MAX_WRAPPER_DEPTH, NamespaceBinding, NodeId, NodeKind, OoxmlAttribute,
    OoxmlElement, OoxmlNode, PartId, PrefixTag, RANGE_ENDS, STORY_NAMES, WarningCollector,
    XmlNamespace, attributes_fit_kind, displayed_text, generic_subtree, is_empty_marker,
    is_repairable_run, is_wml_named, make_wml_container, merged_property_list, own_xml_space,
    push_repair_warning, repaired_property_children, repaired_run, valid_known_kind,
};

pub(super) fn is_paragraph_properties(node: &OoxmlNode) -> bool {
    matches!(node.kind(), Some(NodeKind::ParagraphProperties))
        || (node.kind() == Some(NodeKind::Generic) && is_wml_named(node, "pPr"))
}

pub(super) fn note_demoted_lead(paragraph: &OoxmlElement, demoted: &mut HashSet<usize>) {
    if let Some(first) = paragraph.children.iter().find(|child| !child.is_text())
        && first.kind() == Some(NodeKind::Generic)
        && is_paragraph_properties(first)
        && let Some(elem) = first.as_element()
    {
        demoted.insert(Arc::as_ptr(elem) as usize);
    }
}

pub(super) fn without_leading_ignored(
    children: Vec<OoxmlNode>,
    demoted: &HashSet<usize>,
) -> Vec<OoxmlNode> {
    let first_content = children
        .iter()
        .position(|child| !is_empty_marker(child) && !is_paragraph_properties(child))
        .unwrap_or(children.len());
    children
        .into_iter()
        .enumerate()
        .filter_map(|(idx, child)| {
            if idx >= first_content {
                return Some(child);
            }
            if child.kind() == Some(NodeKind::Generic) && is_paragraph_properties(&child) {
                let keep = child
                    .as_element()
                    .is_some_and(|e| demoted.contains(&(Arc::as_ptr(e) as usize)));
                return keep.then_some(child);
            }
            Some(child)
        })
        .collect()
}

pub(super) fn flattened_inner_paragraphs(
    children: &[OoxmlNode],
    nested: &mut Vec<Arc<OoxmlElement>>,
    depth: usize,
    demoted: &mut HashSet<usize>,
) -> Vec<OoxmlNode> {
    let mut out = Vec::new();
    for child in children {
        if depth < MAX_FLATTEN_DEPTH
            && let Some(elem) = child.as_element()
            && elem.is_wml("p")
        {
            note_demoted_lead(elem, demoted);
            let mut inner = Vec::new();
            for grand in &elem.children {
                if let Some(grand_elem) = grand.as_element()
                    && grand_elem.kind == NodeKind::ParagraphProperties
                {
                    nested.push(Arc::clone(grand_elem));
                } else {
                    inner.push(grand.clone());
                }
            }
            out.extend(flattened_inner_paragraphs(
                &inner,
                nested,
                depth + 1,
                demoted,
            ));
        } else {
            out.push(child.clone());
        }
    }
    out
}

pub(super) fn with_leading_content(
    table: &OoxmlElement,
    content: Vec<OoxmlNode>,
    warnings: &mut WarningCollector,
    part_id: &PartId,
) -> Option<Arc<OoxmlElement>> {
    if content.is_empty() {
        return Some(Arc::new(table.clone()));
    }
    let row_at = table
        .children
        .iter()
        .position(|c| c.kind() == Some(NodeKind::TableRow))?;
    let row = table.children[row_at].as_element()?;
    let cell_at = row
        .children
        .iter()
        .position(|c| c.kind() == Some(NodeKind::TableCell))?;
    let cell = row.children[cell_at].as_element()?;
    let para_at = cell
        .children
        .iter()
        .position(|c| c.kind() == Some(NodeKind::Paragraph))?;
    let para = cell.children[para_at].as_element()?;

    let lead = usize::from(
        para.children
            .first()
            .is_some_and(|c| c.kind() == Some(NodeKind::ParagraphProperties)),
    );
    let mut merged_children = Vec::with_capacity(para.children.len() + content.len());
    merged_children.extend(para.children[..lead].iter().cloned());
    merged_children.extend(content);
    merged_children.extend(para.children[lead..].iter().cloned());
    let repaired = paragraph_children(para, merged_children, &[], warnings, part_id);
    if !valid_known_kind(NodeKind::Paragraph, &repaired) {
        return None;
    }

    let rebuilt_para = para.with_children(repaired);
    let mut cell_children = cell.children.to_vec();
    cell_children[para_at] = OoxmlNode::Element(rebuilt_para);
    let rebuilt_cell = cell.with_children(cell_children);
    let mut row_children_vec = row.children.to_vec();
    row_children_vec[cell_at] = OoxmlNode::Element(rebuilt_cell);
    let rebuilt_row = row.with_children(row_children_vec);
    let mut tbl_children = table.children.to_vec();
    tbl_children[row_at] = OoxmlNode::Element(rebuilt_row);
    Some(table.with_children(tbl_children))
}

pub(super) fn wml_elem(
    template: &OoxmlElement,
    kind: NodeKind,
    local_name: &str,
    attributes: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> OoxmlNode {
    let target_prefix = template.prefix().unwrap_or("");
    let matching_bindings: Vec<NamespaceBinding> = template
        .namespace_bindings()
        .iter()
        .filter(|b| b.prefix == target_prefix)
        .cloned()
        .collect();
    let custom_prefix = if template.prefix_tag == PrefixTag::Custom {
        template
            .meta
            .as_deref()
            .and_then(|m| m.custom_prefix.clone())
    } else {
        None
    };
    let meta = ElementMeta::from_parts(custom_prefix, Arc::from(matching_bindings));
    OoxmlNode::Element(Arc::new(OoxmlElement {
        id: NodeId(0),
        kind,
        prefix_tag: template.prefix_tag,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from(local_name),
        meta,
        attributes: attributes.into_boxed_slice(),
        children: children.into_boxed_slice(),
    }))
}

pub(super) fn mark_paragraph(template: &OoxmlElement) -> OoxmlNode {
    wml_elem(template, NodeKind::Paragraph, "p", Vec::new(), Vec::new())
}

pub(super) fn max_table_columns(tbl: &OoxmlElement) -> usize {
    tbl.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow)
        .map(|tr| {
            tr.children
                .iter()
                .filter(|c| c.kind() == Some(NodeKind::TableCell))
                .count()
        })
        .max()
        .unwrap_or(0)
        .max(1)
}

pub(super) fn ensure_lifted_table_schema_parts(tbl: Arc<OoxmlElement>) -> Arc<OoxmlElement> {
    let has_pr = tbl
        .children
        .iter()
        .any(|c| c.kind() == Some(NodeKind::TableProperties));
    let has_grid = tbl
        .children
        .iter()
        .any(|c| c.kind() == Some(NodeKind::TableGrid));
    if has_pr && has_grid {
        return tbl;
    }

    let mut children = Vec::with_capacity(tbl.children.len() + 2);
    if !has_pr {
        children.push(wml_elem(
            &tbl,
            NodeKind::TableProperties,
            "tblPr",
            Vec::new(),
            Vec::new(),
        ));
    }
    if has_pr {
        for c in tbl
            .children
            .iter()
            .filter(|c| c.kind() == Some(NodeKind::TableProperties))
        {
            children.push(c.clone());
        }
    }
    if !has_grid {
        let cols = max_table_columns(&tbl);
        let grid_cols = (0..cols)
            .map(|_| {
                let attr = OoxmlAttribute::new(
                    XmlNamespace::Wml,
                    "w",
                    tbl.prefix().map(Arc::from),
                    "2400",
                );
                wml_elem(&tbl, NodeKind::Generic, "gridCol", vec![attr], Vec::new())
            })
            .collect();
        children.push(wml_elem(
            &tbl,
            NodeKind::TableGrid,
            "tblGrid",
            Vec::new(),
            grid_cols,
        ));
    }
    for c in &tbl.children {
        if c.kind() != Some(NodeKind::TableProperties) {
            children.push(c.clone());
        }
    }
    tbl.with_children(children)
}

pub(super) fn is_nesting_paragraph(node: &OoxmlNode) -> bool {
    let Some(elem) = node.as_element() else {
        return false;
    };
    elem.is_wml("p")
        && elem
            .children
            .iter()
            .any(|child| child.kind() == Some(NodeKind::Table) || is_wml_named(child, "p"))
}

pub(super) fn flattened_paragraph(
    paragraph: &OoxmlElement,
    warnings: &mut WarningCollector,
    part_id: &PartId,
) -> Option<Vec<OoxmlNode>> {
    if !attributes_fit_kind(NodeKind::Paragraph, &paragraph.attributes) {
        return None;
    }
    let mut blocks: Vec<OoxmlNode> = Vec::new();
    let properties: Vec<Arc<OoxmlElement>> = paragraph
        .children
        .iter()
        .filter(|c| c.kind() == Some(NodeKind::ParagraphProperties))
        .filter_map(|c| c.as_element().cloned())
        .collect();
    let mut nested: Vec<Arc<OoxmlElement>> = Vec::new();
    let mut demoted: HashSet<usize> = HashSet::new();
    note_demoted_lead(paragraph, &mut demoted);

    let mut pending: Vec<OoxmlNode> = Vec::new();
    for child in &paragraph.children {
        if let Some(tbl) = child.as_element()
            && tbl.kind == NodeKind::Table
        {
            let flat = flattened_inner_paragraphs(&pending, &mut nested, 0, &mut demoted);
            let leading = without_leading_ignored(flat, &demoted);
            let rebuilt_tbl = ensure_lifted_table_schema_parts(with_leading_content(
                tbl, leading, warnings, part_id,
            )?);
            blocks.push(OoxmlNode::Element(rebuilt_tbl));
            pending.clear();
        } else if child.kind() != Some(NodeKind::ParagraphProperties) {
            pending.push(child.clone());
        }
    }

    let flat_tail = flattened_inner_paragraphs(&pending, &mut nested, 0, &mut demoted);
    let tail = without_leading_ignored(flat_tail, &demoted);
    let mut combined: Vec<OoxmlNode> = properties.into_iter().map(OoxmlNode::Element).collect();
    combined.extend(tail);
    let repaired = paragraph_children(paragraph, combined, &nested, warnings, part_id);
    if !valid_known_kind(NodeKind::Paragraph, &repaired) {
        return None;
    }
    let last = OoxmlNode::Element(paragraph.with_kind_and_children(NodeKind::Paragraph, repaired));
    if blocks.is_empty() {
        Some(vec![last, mark_paragraph(paragraph)])
    } else {
        blocks.push(last);
        Some(blocks)
    }
}

pub(super) fn paragraph_children(
    owner: &OoxmlElement,
    children: Vec<OoxmlNode>,
    nested: &[Arc<OoxmlElement>],
    warnings: &mut WarningCollector,
    part_id: &PartId,
) -> Vec<OoxmlNode> {
    if nested.is_empty() && !children.iter().any(is_paragraph_properties) {
        return children;
    }
    let mut leading: Vec<Arc<OoxmlElement>> = Vec::new();
    let mut rest: Vec<OoxmlNode> = Vec::with_capacity(children.len());
    let mut seen_content = false;
    let mut saw_late = false;
    let mut saw_leading_generic = false;

    for child in children {
        if child.kind() == Some(NodeKind::ParagraphProperties) && !seen_content {
            if let Some(elem) = child.as_element() {
                leading.push(Arc::clone(elem));
            }
            continue;
        }
        if is_paragraph_properties(&child) {
            if seen_content {
                saw_late = true;
                rest.push(generic_subtree(&child));
            } else {
                saw_leading_generic = true;
                rest.push(child);
            }
            continue;
        }
        if !is_empty_marker(&child) {
            seen_content = true;
        }
        rest.push(child);
    }

    let mut sources = leading;
    sources.extend(nested.iter().cloned());
    if sources.len() > MAX_MERGED_PROPERTIES {
        push_repair_warning(
            warnings,
            part_id,
            "paragraph exceeded MAX_MERGED_PROPERTIES; excess w:pPr containers demoted to Generic",
        );
        let mut out = Vec::with_capacity(sources.len() + rest.len());
        out.push(OoxmlNode::Element(Arc::clone(&sources[0])));
        for extra in &sources[1..] {
            out.push(generic_subtree(&OoxmlNode::Element(Arc::clone(extra))));
        }
        out.extend(rest);
        return out;
    }

    let properties = build_merged_paragraph_properties(
        owner,
        &sources,
        saw_late,
        saw_leading_generic,
        warnings,
        part_id,
    );
    let mut out = Vec::with_capacity(rest.len() + usize::from(properties.is_some()));
    if let Some(props) = properties {
        out.push(props);
    }
    out.extend(rest);
    out
}

pub(super) fn build_merged_paragraph_properties(
    owner: &OoxmlElement,
    sources: &[Arc<OoxmlElement>],
    saw_late: bool,
    saw_leading_generic: bool,
    warnings: &mut WarningCollector,
    part_id: &PartId,
) -> Option<OoxmlNode> {
    if sources.len() == 1 {
        if saw_late {
            push_repair_warning(
                warnings,
                part_id,
                "demoted late w:pPr after paragraph content",
            );
        }
        return Some(OoxmlNode::Element(Arc::clone(&sources[0])));
    }
    if sources.len() > 1 {
        push_repair_warning(
            warnings,
            part_id,
            "merged multiple w:pPr containers in paragraph",
        );
        let mut merged: Vec<OoxmlNode> = Vec::new();
        for src in sources {
            merged = merged_property_list(&merged, &src.children, CT_PPR_SEQUENCE, Some("rPr"));
        }
        let kind = if valid_known_kind(NodeKind::ParagraphProperties, &merged) {
            NodeKind::ParagraphProperties
        } else {
            NodeKind::Generic
        };
        return Some(OoxmlNode::Element(
            sources[0].with_kind_and_children(kind, merged),
        ));
    }
    if saw_late && !saw_leading_generic {
        push_repair_warning(
            warnings,
            part_id,
            "inserted empty leading w:pPr ahead of late w:pPr",
        );
        return Some(OoxmlNode::Element(make_wml_container(
            owner,
            "pPr",
            NodeKind::ParagraphProperties,
            Vec::new(),
        )));
    }
    None
}

pub(super) fn merged_table_properties(properties: &[&Arc<OoxmlElement>]) -> Arc<OoxmlElement> {
    let mut by_name: HashMap<(XmlNamespace, String), OoxmlNode> = HashMap::new();
    let mut insertion_order: Vec<(XmlNamespace, String)> = Vec::new();
    let mut unnamed: Vec<OoxmlNode> = Vec::new();
    for container in properties {
        for child in &container.children {
            let Some(elem) = child.as_element() else {
                unnamed.push(child.clone());
                continue;
            };
            let key = (elem.namespace.clone(), elem.local_name.as_ref().to_owned());
            if !by_name.contains_key(&key) {
                insertion_order.push(key.clone());
            }
            by_name.insert(key, child.clone());
        }
    }
    let mut named: Vec<(usize, usize, OoxmlNode)> = insertion_order
        .into_iter()
        .enumerate()
        .map(|(order, key)| {
            let node = by_name.remove(&key).expect("present");
            let rank = if key.0 == XmlNamespace::Wml {
                CT_TBLPR_SEQUENCE
                    .iter()
                    .position(|&name| name == key.1)
                    .unwrap_or(CT_TBLPR_SEQUENCE.len())
            } else {
                CT_TBLPR_SEQUENCE.len()
            };
            (rank, order, node)
        })
        .collect();
    named.sort_by_key(|(rank, order, _)| (*rank, *order));
    let mut children: Vec<OoxmlNode> = named.into_iter().map(|(_, _, n)| n).collect();
    children.extend(unnamed);
    properties[0].with_children(children)
}

pub(super) fn table_children(
    children: Vec<OoxmlNode>,
    warnings: &mut WarningCollector,
    part_id: &PartId,
) -> Vec<OoxmlNode> {
    let prop_indices: Vec<usize> = children
        .iter()
        .enumerate()
        .filter_map(|(idx, c)| (c.kind() == Some(NodeKind::TableProperties)).then_some(idx))
        .collect();
    let grid_indices: Vec<usize> = children
        .iter()
        .enumerate()
        .filter_map(|(idx, c)| (c.kind() == Some(NodeKind::TableGrid)).then_some(idx))
        .collect();
    if prop_indices.len() <= 1 && grid_indices.len() <= 1 {
        return children;
    }

    let merged_props = if prop_indices.len() > 1 {
        let props: Vec<&Arc<OoxmlElement>> = prop_indices
            .iter()
            .filter_map(|&idx| children[idx].as_element())
            .collect();
        push_repair_warning(
            warnings,
            part_id,
            "merged repeated w:tblPr containers inside w:tbl",
        );
        Some(merged_table_properties(&props))
    } else {
        None
    };

    if grid_indices.len() > 1 {
        push_repair_warning(
            warnings,
            part_id,
            "demoted duplicate w:tblGrid container inside w:tbl",
        );
    }

    let first_prop = prop_indices.first().copied();
    let first_grid = grid_indices.first().copied();
    children
        .into_iter()
        .enumerate()
        .filter_map(|(idx, child)| {
            if child.kind() == Some(NodeKind::TableProperties)
                && let Some(merged) = &merged_props
            {
                return if Some(idx) == first_prop {
                    Some(OoxmlNode::Element(Arc::clone(merged)))
                } else {
                    None
                };
            }
            if child.kind() == Some(NodeKind::TableGrid) && Some(idx) != first_grid {
                return Some(generic_subtree(&child));
            }
            Some(child)
        })
        .collect()
}

pub(super) fn row_children(
    children: Vec<OoxmlNode>,
    warnings: &mut WarningCollector,
    part_id: &PartId,
) -> Vec<OoxmlNode> {
    if !children
        .iter()
        .any(|c| c.kind() == Some(NodeKind::Paragraph))
    {
        return children;
    }
    let mut typed_cell_follows = vec![false; children.len()];
    let mut typed = false;
    for idx in (0..children.len()).rev() {
        typed_cell_follows[idx] = typed;
        if is_wml_named(&children[idx], "tc") {
            typed = children[idx].kind() == Some(NodeKind::TableCell);
        }
    }

    let mut out = Vec::with_capacity(children.len());
    let mut stray: Vec<OoxmlNode> = Vec::new();
    for (idx, child) in children.into_iter().enumerate() {
        if child.kind() == Some(NodeKind::Paragraph) {
            if typed_cell_follows[idx] {
                stray.push(child);
                push_repair_warning(
                    warnings,
                    part_id,
                    "moved stray direct w:p inside w:tr into following w:tc",
                );
            } else {
                out.push(generic_subtree(&child));
                push_repair_warning(
                    warnings,
                    part_id,
                    "demoted stray direct w:p inside w:tr with no following typed w:tc",
                );
            }
            continue;
        }
        if child.kind() == Some(NodeKind::TableCell)
            && !stray.is_empty()
            && let Some(cell) = child.as_element()
        {
            let lead = cell
                .children
                .iter()
                .position(|grand| {
                    !(grand.kind() == Some(NodeKind::Generic) && is_wml_named(grand, "tcPr"))
                })
                .unwrap_or(cell.children.len());
            let mut merged_cell_children = Vec::with_capacity(cell.children.len() + stray.len());
            merged_cell_children.extend(cell.children[..lead].iter().cloned());
            merged_cell_children.append(&mut stray);
            merged_cell_children.extend(cell.children[lead..].iter().cloned());
            out.push(OoxmlNode::Element(cell.with_children(merged_cell_children)));
            continue;
        }
        out.push(child);
    }
    out
}

pub(super) fn is_story_wrapper(node: &OoxmlNode) -> bool {
    is_wml_named(node, "sdt") || is_wml_named(node, "customXml")
}

pub(super) fn wrapped_blocks(wrapper: &OoxmlElement) -> &[OoxmlNode] {
    if wrapper.local_name.as_ref() == "customXml" {
        return &wrapper.children;
    }
    for child in &wrapper.children {
        if let Some(elem) = child.as_element()
            && is_wml_named(child, "sdtContent")
        {
            return &elem.children;
        }
    }
    &[]
}

pub(super) fn holds_block(node: &OoxmlNode, depth: usize) -> bool {
    let Some(elem) = node.as_element() else {
        return false;
    };
    if elem.is_wml("p") || elem.is_wml("tbl") || elem.is_wml("altChunk") {
        return true;
    }
    if !is_story_wrapper(node) || depth >= MAX_WRAPPER_DEPTH {
        return false;
    }
    wrapped_blocks(elem)
        .iter()
        .any(|child| holds_block(child, depth + 1))
}

pub(super) fn last_block_index(children: &[OoxmlNode], depth: usize) -> Option<usize> {
    (0..children.len())
        .rev()
        .find(|&idx| holds_block(&children[idx], depth))
}

pub(super) fn block_ends_with_table(node: Option<&OoxmlNode>, depth: usize) -> bool {
    let Some(elem) = node.and_then(OoxmlNode::as_element) else {
        return false;
    };
    if elem.is_wml("tbl") {
        return true;
    }
    if !is_story_wrapper(node.expect("some")) || depth >= MAX_WRAPPER_DEPTH {
        return false;
    }
    let blocks = wrapped_blocks(elem);
    let last = last_block_index(blocks, depth + 1).map(|idx| &blocks[idx]);
    block_ends_with_table(last, depth + 1)
}

pub(super) fn closes_on_table(node: &OoxmlNode) -> bool {
    match node {
        OoxmlNode::Text(text) => text.value.trim().is_empty(),
        OoxmlNode::Element(elem) => {
            elem.namespace == XmlNamespace::Wml && RANGE_ENDS.contains(&elem.local_name.as_ref())
        }
    }
}

pub(super) fn story_ends_with_paragraph(ns: &XmlNamespace, local_name: &str) -> bool {
    *ns == XmlNamespace::Wml && STORY_NAMES.contains(&local_name)
}

pub(super) fn is_floating_table(node: &OoxmlNode) -> bool {
    let Some(elem) = node.as_element() else {
        return false;
    };
    if !elem.is_wml("tbl") {
        return false;
    }
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|c| c.kind == NodeKind::TableProperties)
        .is_some_and(|pr| pr.children.iter().any(|p| is_wml_named(p, "tblpPr")))
}

pub(super) fn with_story_end_paragraph(
    mut children: Vec<OoxmlNode>,
    warnings: &mut WarningCollector,
    part_id: &PartId,
) -> Vec<OoxmlNode> {
    let Some(idx) = last_block_index(&children, 0) else {
        return children;
    };
    if children.iter().any(|c| is_wml_named(c, "body")) {
        return children;
    }
    if !block_ends_with_table(Some(&children[idx]), 0) {
        return children;
    }
    let has_any_paragraph = children
        .iter()
        .any(|c| c.kind() == Some(NodeKind::Paragraph));
    if !has_any_paragraph && is_floating_table(&children[idx]) {
        return children;
    }
    let Some(last_elem) = children[idx].as_element() else {
        return children;
    };
    let paragraph = mark_paragraph(last_elem);
    let mut insert_at = idx + 1;
    while insert_at < children.len() && closes_on_table(&children[insert_at]) {
        insert_at += 1;
    }
    children.insert(insert_at, paragraph);
    push_repair_warning(
        warnings,
        part_id,
        "appended trailing empty w:p after story-ending table",
    );
    children
}

/// Applies read-time structural repairs to `children` of `owner` prior to final `NodeKind` validation.
pub(crate) fn repaired_children(
    owner: &OoxmlElement,
    candidate_kind: NodeKind,
    root_preserve: bool,
    children: Vec<OoxmlNode>,
    warnings: &mut WarningCollector,
    part_id: &PartId,
) -> Vec<OoxmlNode> {
    if matches!(candidate_kind, NodeKind::Text | NodeKind::DeletedText) {
        let preserve = own_xml_space(&owner.attributes).unwrap_or(root_preserve);
        return displayed_text(children, preserve);
    }

    let mut out = if children.iter().any(is_nesting_paragraph) {
        let mut rebuilt = Vec::with_capacity(children.len());
        for child in children {
            if is_nesting_paragraph(&child)
                && let Some(elem) = child.as_element()
                && let Some(flat) = flattened_paragraph(elem, warnings, part_id)
            {
                push_repair_warning(
                    warnings,
                    part_id,
                    "flattened nested paragraph/table inside w:p",
                );
                rebuilt.extend(flat);
                continue;
            }
            rebuilt.push(child);
        }
        rebuilt
    } else {
        children
    };

    if out.iter().any(is_repairable_run) {
        let mut rebuilt = Vec::with_capacity(out.len());
        for child in out {
            if is_repairable_run(&child)
                && let Some(elem) = child.as_element()
                && let Some(runs) = repaired_run(elem, root_preserve)
            {
                push_repair_warning(warnings, part_id, "repaired malformed w:r structure");
                rebuilt.extend(runs);
                continue;
            }
            rebuilt.push(child);
        }
        out = rebuilt;
    }

    out = repaired_property_children(&owner.namespace, &owner.local_name, out, warnings, part_id);
    if story_ends_with_paragraph(&owner.namespace, &owner.local_name)
        && (candidate_kind == NodeKind::Body || owner.is_wml("txbxContent"))
    {
        return with_story_end_paragraph(out, warnings, part_id);
    }
    match candidate_kind {
        NodeKind::Paragraph => paragraph_children(owner, out, &[], warnings, part_id),
        NodeKind::Table => table_children(out, warnings, part_id),
        NodeKind::TableRow => row_children(out, warnings, part_id),
        _ => out,
    }
}
