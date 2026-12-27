use super::{
    Arc, CT_RPR_SEQUENCE, EMPTY_MARKERS, ElementMeta, HashMap, HashSet, INLINE_WRAPPERS,
    ImportWarning, ImportWarningKind, MAX_COPIED_NODES, NodeId, NodeKind, OoxmlAttribute,
    OoxmlAttributeKind, OoxmlElement, OoxmlNode, OoxmlText, PartId, PrefixTag, REVISION_MARKS,
    RUN_CONTENT, RunPart, RunScanState, WarningCollector, XmlNamespace, attributes_fit_kind,
    generic_subtree, is_wml_named, property_order_rank, valid_known_kind,
};

/// Returns `true` when `local_name` must remain `Generic` directly under `parent_local`.
pub(crate) fn stays_generic_under(local_name: &str, parent_local: &str) -> bool {
    if local_name == "body" && parent_local != "document" {
        return true;
    }
    if parent_local == "p" {
        return RUN_CONTENT.contains(&local_name);
    }
    (local_name == "pPr" || local_name == "rPr") && INLINE_WRAPPERS.contains(&parent_local)
}

/// Reads an element's own `xml:space` attribute (`Some(true)` for preserve, `Some(false)` for default).
pub(crate) fn own_xml_space(attributes: &[OoxmlAttribute]) -> Option<bool> {
    attributes
        .iter()
        .find(|attr| attr.kind() == OoxmlAttributeKind::XmlSpace)
        .map(|attr| attr.value.as_ref() == "preserve")
}

pub(super) fn push_repair_warning(
    warnings: &mut WarningCollector,
    part_id: &PartId,
    message: impl Into<String>,
) {
    warnings.push(ImportWarning {
        kind: ImportWarningKind::Repair,
        part: Some(part_id.as_str().to_owned()),
        message: message.into(),
    });
}

pub(super) fn normalize_newlines_and_tabs(raw: &str, replace_tabs: bool) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push(' ');
            }
            '\n' => out.push(' '),
            '\t' if replace_tabs => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

/// Normalizes `w:t` / `w:delText` whitespace according to XML/Word whitespace semantics.
pub(crate) fn displayed_text(children: Vec<OoxmlNode>, preserve: bool) -> Vec<OoxmlNode> {
    if children.is_empty() || children.iter().any(|child| !child.is_text()) {
        return children;
    }
    let len = children.len();
    let mut changed = false;
    let mut normalized = Vec::with_capacity(len);
    for (idx, child) in children.iter().enumerate() {
        let Some(text) = child.as_text() else {
            continue;
        };
        let mut s = normalize_newlines_and_tabs(&text.value, !preserve);
        if !preserve {
            if idx == 0 {
                let trimmed = s.trim_start_matches(' ');
                if trimmed.len() != s.len() {
                    s = trimmed.to_owned();
                }
            }
            if idx + 1 == len {
                let trimmed = s.trim_end_matches(' ');
                if trimmed.len() != s.len() {
                    s = trimmed.to_owned();
                }
            }
        }
        if s != text.value.as_ref() {
            changed = true;
            if !s.is_empty() {
                normalized.push(OoxmlNode::Text(Arc::new(OoxmlText {
                    id: text.id,
                    value: s.into_boxed_str(),
                })));
            }
        } else {
            normalized.push(child.clone());
        }
    }
    if !changed { children } else { normalized }
}

pub(super) fn is_revision_mark(node: &OoxmlNode) -> bool {
    let Some(elem) = node.as_element() else {
        return false;
    };
    elem.namespace == XmlNamespace::Wml && REVISION_MARKS.contains(&elem.local_name.as_ref())
}

pub(super) fn without_repeated_properties(
    local_name: &str,
    children: Vec<OoxmlNode>,
) -> (Vec<OoxmlNode>, bool) {
    if !matches!(local_name, "tcPr" | "tblPrEx") || children.len() < 2 {
        return (children, false);
    }
    let mut seen: HashSet<&str> = HashSet::new();
    let mut keep = vec![true; children.len()];
    let mut dropped_any = false;
    for idx in (0..children.len()).rev() {
        let Some(elem) = children[idx].as_element() else {
            continue;
        };
        if elem.namespace != XmlNamespace::Wml || is_revision_mark(&children[idx]) {
            continue;
        }
        if !seen.insert(elem.local_name.as_ref()) {
            keep[idx] = false;
            dropped_any = true;
        }
    }
    if !dropped_any {
        return (children, false);
    }
    let filtered = children
        .into_iter()
        .zip(keep)
        .filter_map(|(child, k)| if k { Some(child) } else { None })
        .collect();
    (filtered, true)
}

pub(super) fn has_tblp_before_tbl_style(children: &[OoxmlNode]) -> bool {
    let tblp_idx = children
        .iter()
        .position(|child| is_wml_named(child, "tblpPr"));
    let style_idx = children
        .iter()
        .position(|child| is_wml_named(child, "tblStyle"));
    matches!((tblp_idx, style_idx), (Some(p), Some(s)) if p < s)
}

pub(super) fn in_schema_order(
    container_local: &str,
    children: Vec<OoxmlNode>,
) -> (Vec<OoxmlNode>, bool) {
    // Word's sequential reader ignores w:tblpPr placed before w:tblStyle; preserving that order avoids shifting tables.
    if container_local == "tblPr" && has_tblp_before_tbl_style(&children) {
        return (children, false);
    }
    let mut ordered = true;
    let mut last_rank: Option<usize> = None;

    for child in &children {
        let Some(elem) = child.as_element() else {
            continue;
        };
        let Some(rank) = property_order_rank(container_local, &elem.namespace, &elem.local_name)
        else {
            continue;
        };
        if let Some(prev) = last_rank
            && rank < prev
        {
            ordered = false;
            break;
        }
        last_rank = Some(rank);
    }

    if ordered {
        return (children, false);
    }

    (
        crate::ops::formatting::sort_property_children(container_local, children),
        true,
    )
}

pub(super) fn slot_of_cell_or_row_prop(elem: &OoxmlElement) -> &str {
    if matches!(
        elem.local_name.as_ref(),
        "cellIns" | "cellDel" | "cellMerge"
    ) {
        "cellMarkup"
    } else {
        elem.local_name.as_ref()
    }
}

pub(super) fn try_merge_container_copies(
    children: &[OoxmlNode],
    local_name: &str,
) -> Option<Vec<OoxmlNode>> {
    let copy_indices: Vec<usize> = children
        .iter()
        .enumerate()
        .filter_map(|(idx, child)| is_wml_named(child, local_name).then_some(idx))
        .collect();
    if copy_indices.len() < 2 {
        return None;
    }
    let first_idx = copy_indices[0];
    let first = children[first_idx].as_element()?;
    let mut at: HashMap<String, usize> = HashMap::new();
    let mut merged: Vec<OoxmlNode> = Vec::new();

    for &copy_idx in &copy_indices {
        let copy = children[copy_idx].as_element()?;
        for child in &copy.children {
            let Some(child_elem) = child.as_element() else {
                if copy_idx == first_idx {
                    merged.push(child.clone());
                }
                continue;
            };
            if child_elem.namespace != XmlNamespace::Wml {
                merged.push(child.clone());
                continue;
            }
            let slot = slot_of_cell_or_row_prop(child_elem).to_owned();
            if copy_idx == first_idx || !at.contains_key(&slot) {
                at.insert(slot, merged.len());
                merged.push(child.clone());
                continue;
            }
            let earlier_idx = at[&slot];
            if is_revision_mark(child) || is_revision_mark(&merged[earlier_idx]) {
                return None;
            }
            merged[earlier_idx] = child.clone();
        }
    }

    let (deduped, _) = without_repeated_properties(local_name, merged);
    let (ordered, _) = in_schema_order(local_name, deduped);
    let rebuilt_first = first.with_children(ordered);
    let drop_set: HashSet<usize> = copy_indices[1..].iter().copied().collect();
    let out = children
        .iter()
        .enumerate()
        .filter_map(|(idx, child)| {
            if idx == first_idx {
                Some(OoxmlNode::Element(Arc::clone(&rebuilt_first)))
            } else if drop_set.contains(&idx) {
                None
            } else {
                Some(child.clone())
            }
        })
        .collect();
    Some(out)
}

pub(super) fn repaired_property_children(
    ns: &XmlNamespace,
    local_name: &str,
    mut children: Vec<OoxmlNode>,
    warnings: &mut WarningCollector,
    part_id: &PartId,
) -> Vec<OoxmlNode> {
    if *ns != XmlNamespace::Wml {
        return children;
    }
    let container_targets: &[&str] = match local_name {
        "tr" => &["tblPrEx", "trPr"],
        "tc" => &["tcPr"],
        _ => &[],
    };
    if !container_targets.is_empty() {
        for target in container_targets {
            if let Some(merged) = try_merge_container_copies(&children, target) {
                children = merged;
                push_repair_warning(
                    warnings,
                    part_id,
                    format!("merged repeated w:{target} containers inside w:{local_name}"),
                );
            }
        }
        return children;
    }
    if !matches!(
        local_name,
        "pPr"
            | "rPr"
            | "rubyPr"
            | "tblPr"
            | "tblPrEx"
            | "trPr"
            | "tcPr"
            | "tblCellMar"
            | "tcMar"
            | "tblBorders"
            | "tcBorders"
    ) {
        return children;
    }
    let (deduped, dropped) = without_repeated_properties(local_name, children);
    if dropped {
        push_repair_warning(
            warnings,
            part_id,
            format!("deduplicated repeated properties inside w:{local_name}"),
        );
    }
    let (ordered, reordered) = in_schema_order(local_name, deduped);
    if reordered {
        push_repair_warning(
            warnings,
            part_id,
            format!("reordered w:{local_name} children into ECMA-376 schema sequence"),
        );
    }
    ordered
}

/// Applies canonical ECMA-376 property container merging and ordering without emitting warnings.
pub(crate) fn serialized_property_order(
    elem: &OoxmlElement,
    mut children: Vec<OoxmlNode>,
) -> Vec<OoxmlNode> {
    if elem.namespace != XmlNamespace::Wml {
        return children;
    }
    let container_targets: &[&str] = match elem.local_name.as_ref() {
        "tr" => &["tblPrEx", "trPr"],
        "tc" => &["tcPr"],
        _ => &[],
    };
    if !container_targets.is_empty() {
        for target in container_targets {
            if let Some(merged) = try_merge_container_copies(&children, target) {
                children = merged;
            }
        }
        return children;
    }
    if !matches!(
        elem.local_name.as_ref(),
        "pPr"
            | "rPr"
            | "rubyPr"
            | "tblPr"
            | "tblPrEx"
            | "trPr"
            | "tcPr"
            | "tblCellMar"
            | "tcMar"
            | "tblBorders"
            | "tcBorders"
    ) {
        return children;
    }
    let (deduped, _) = without_repeated_properties(&elem.local_name, children);
    let (ordered, _) = in_schema_order(&elem.local_name, deduped);
    ordered
}

pub(super) fn merged_attributes(
    earlier: &[OoxmlAttribute],
    later: &[OoxmlAttribute],
) -> Vec<OoxmlAttribute> {
    let mut out: Vec<OoxmlAttribute> = earlier
        .iter()
        .filter(|attr| {
            !later
                .iter()
                .any(|lat| lat.namespace == attr.namespace && lat.local_name == attr.local_name)
        })
        .cloned()
        .collect();
    out.extend(later.iter().cloned());
    out
}

pub(super) fn tab_pos(node: &OoxmlNode) -> Option<f64> {
    let elem = node.as_element()?;
    let raw = elem
        .wml_attr("pos")
        .or_else(|| elem.attr(&XmlNamespace::None, "pos"))?;
    crate::xml_util::parse_f64_bytes(raw.as_bytes())
}

pub(super) fn merged_tabs(earlier: &[OoxmlNode], later: &[OoxmlNode]) -> Vec<OoxmlNode> {
    let taken: Vec<f64> = later.iter().filter_map(tab_pos).collect();
    let mut combined: Vec<(bool, f64, usize, OoxmlNode)> = Vec::new();
    for node in earlier {
        let pos = tab_pos(node);
        if let Some(p) = pos
            && taken.contains(&p)
        {
            continue;
        }
        let order = combined.len();
        combined.push((pos.is_none(), pos.unwrap_or(0.0), order, node.clone()));
    }
    for node in later {
        let pos = tab_pos(node);
        let order = combined.len();
        combined.push((pos.is_none(), pos.unwrap_or(0.0), order, node.clone()));
    }
    combined.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.total_cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    combined.into_iter().map(|(_, _, _, node)| node).collect()
}

pub(super) fn merged_element(earlier: &OoxmlElement, later: &OoxmlElement) -> Arc<OoxmlElement> {
    let children = if later.is_wml("tabs") {
        merged_tabs(&earlier.children, &later.children)
    } else if later.is_wml("rPr") {
        merged_property_list(&earlier.children, &later.children, CT_RPR_SEQUENCE, None)
    } else if !later.children.is_empty() {
        later.children.to_vec()
    } else {
        earlier.children.to_vec()
    };
    Arc::new(OoxmlElement {
        id: later.id,
        kind: later.kind,
        prefix_tag: later.prefix_tag,
        namespace: later.namespace.clone(),
        local_name: Arc::clone(&later.local_name),
        meta: later.meta.clone(),
        attributes: merged_attributes(&earlier.attributes, &later.attributes).into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(super) fn property_merge_rank(
    elem: &OoxmlElement,
    sequence: &[&str],
    unknown_rank: usize,
) -> usize {
    if elem.namespace != XmlNamespace::Wml {
        return unknown_rank;
    }
    sequence
        .iter()
        .position(|&name| name == elem.local_name.as_ref())
        .map_or(unknown_rank, |idx| idx * 2)
}

pub(super) fn merged_property_list(
    earlier: &[OoxmlNode],
    later: &[OoxmlNode],
    sequence: &[&str],
    unknown_before: Option<&str>,
) -> Vec<OoxmlNode> {
    let mut by_name: HashMap<(XmlNamespace, String), usize> = HashMap::new();
    let mut named: Vec<Arc<OoxmlElement>> = Vec::new();
    let mut loose: Vec<OoxmlNode> = Vec::new();

    for list in [earlier, later] {
        for child in list {
            let Some(elem) = child.as_element() else {
                loose.push(child.clone());
                continue;
            };
            let key = (elem.namespace.clone(), elem.local_name.as_ref().to_owned());
            if let Some(&idx) = by_name.get(&key) {
                named[idx] = merged_element(&named[idx], elem);
            } else {
                let idx = named.len();
                by_name.insert(key, idx);
                named.push(Arc::clone(elem));
            }
        }
    }

    let unknown_rank = unknown_before
        .and_then(|target| sequence.iter().position(|&name| name == target))
        .map_or(sequence.len() * 2, |idx| idx * 2 - 1);

    let mut ranked: Vec<(usize, usize, Arc<OoxmlElement>)> = named
        .into_iter()
        .enumerate()
        .map(|(order, elem)| {
            let r = property_merge_rank(&elem, sequence, unknown_rank);
            (r, order, elem)
        })
        .collect();
    ranked.sort_by_key(|(rank, order, _)| (*rank, *order));

    let mut out: Vec<OoxmlNode> = ranked
        .into_iter()
        .map(|(_, _, elem)| OoxmlNode::Element(elem))
        .collect();
    out.extend(loose);
    out
}

pub(super) fn is_empty_marker(child: &OoxmlNode) -> bool {
    match child {
        OoxmlNode::Text(text) => text.value.trim().is_empty(),
        OoxmlNode::Element(elem) => {
            if matches!(elem.kind, NodeKind::BookmarkStart | NodeKind::BookmarkEnd)
                || elem.kind.is_range_marker_kind()
            {
                return true;
            }
            elem.kind == NodeKind::Generic
                && elem.namespace == XmlNamespace::Wml
                && elem.children.is_empty()
                && EMPTY_MARKERS.contains(&elem.local_name.as_ref())
        }
    }
}

pub(super) fn subtree_size_bounded(node: &OoxmlNode, limit: usize) -> usize {
    match node {
        OoxmlNode::Text(_) => 1,
        OoxmlNode::Element(elem) => {
            let mut size = 1usize.saturating_add(elem.attributes.len());
            for child in &elem.children {
                if size > limit {
                    break;
                }
                size = size.saturating_add(subtree_size_bounded(child, limit - size));
            }
            size
        }
    }
}

pub(super) fn clone_fresh_node(node: &OoxmlNode) -> OoxmlNode {
    match node {
        OoxmlNode::Text(text) => OoxmlNode::Text(Arc::new(OoxmlText {
            id: NodeId(0),
            value: text.value.clone(),
        })),
        OoxmlNode::Element(elem) => {
            let children: Vec<OoxmlNode> = elem.children.iter().map(clone_fresh_node).collect();
            OoxmlNode::Element(Arc::new(OoxmlElement {
                id: NodeId(0),
                kind: elem.kind,
                prefix_tag: elem.prefix_tag,
                namespace: elem.namespace.clone(),
                local_name: Arc::clone(&elem.local_name),
                meta: elem.meta.clone(),
                attributes: elem.attributes.clone(),
                children: children.into_boxed_slice(),
            }))
        }
    }
}

pub(super) fn wml_prefix_meta_for_template(
    template: &OoxmlElement,
) -> (PrefixTag, Option<Box<ElementMeta>>) {
    let custom_prefix = if template.prefix_tag == PrefixTag::Custom {
        template
            .meta
            .as_deref()
            .and_then(|meta| meta.custom_prefix.clone())
    } else {
        None
    };
    (
        template.prefix_tag,
        ElementMeta::from_parts(custom_prefix, Arc::from([])),
    )
}

pub(super) fn make_wml_container(
    template: &OoxmlElement,
    local_name: &str,
    kind: NodeKind,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    let (prefix_tag, meta) = wml_prefix_meta_for_template(template);
    Arc::new(OoxmlElement {
        id: NodeId(0),
        kind,
        prefix_tag,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from(local_name),
        meta,
        attributes: Box::new([]),
        children: children.into_boxed_slice(),
    })
}

pub(super) fn split_text_element(
    node: &OoxmlElement,
    root_preserve: bool,
) -> Option<Vec<OoxmlNode>> {
    let kind = if node.local_name.as_ref() == "t" {
        NodeKind::Text
    } else {
        NodeKind::DeletedText
    };
    if !attributes_fit_kind(kind, &node.attributes) {
        return None;
    }
    let preserve = own_xml_space(&node.attributes).unwrap_or(root_preserve);
    let mut pieces: Vec<OoxmlNode> = Vec::new();
    let mut pending_text: Vec<OoxmlNode> = Vec::new();

    let flush = |pieces: &mut Vec<OoxmlNode>, pending: &mut Vec<OoxmlNode>| {
        if pending.is_empty() {
            return;
        }
        let cleaned = displayed_text(std::mem::take(pending), preserve);
        pieces.push(OoxmlNode::Element(
            node.with_kind_and_children(kind, cleaned),
        ));
    };

    for child in &node.children {
        if child.is_text() {
            pending_text.push(child.clone());
            continue;
        }
        flush(&mut pieces, &mut pending_text);
        let Some(child_elem) = child.as_element() else {
            continue;
        };
        if is_wml_named(child, "br")
            && child_elem.children.is_empty()
            && attributes_fit_kind(NodeKind::HardBreak, &child_elem.attributes)
        {
            pieces.push(OoxmlNode::Element(
                child_elem.with_kind_and_children(NodeKind::HardBreak, Vec::new()),
            ));
        } else {
            pieces.push(OoxmlNode::Element(node.with_kind_and_children(
                NodeKind::Generic,
                vec![generic_subtree(child)],
            )));
        }
    }
    flush(&mut pieces, &mut pending_text);
    Some(pieces)
}

pub(super) fn coalesce_empty_marker_parts(parts: Vec<RunPart>) -> Vec<RunPart> {
    let mut joined: Vec<RunPart> = Vec::with_capacity(parts.len());
    let mut held: Vec<OoxmlNode> = Vec::new();
    for mut part in parts {
        if part.insertion.is_none()
            && !part.content.is_empty()
            && part.content.iter().all(is_empty_marker)
        {
            held.extend(part.content);
            continue;
        }
        if !held.is_empty() {
            let mut combined = std::mem::take(&mut held);
            combined.extend(part.content);
            part.content = combined;
        }
        joined.push(part);
    }
    if !held.is_empty() {
        if let Some(last) = joined.last_mut() {
            last.content.extend(held);
        } else {
            joined.push(RunPart {
                properties: None,
                source: None,
                content: held,
                insertion: None,
            });
        }
    }
    joined
}

pub(super) fn check_copied_property_budget(joined: &[RunPart]) -> bool {
    let mut seen_sources: HashSet<usize> = HashSet::new();
    let mut copied = 0usize;
    for part in joined {
        let Some(props) = &part.properties else {
            continue;
        };
        if let Some(src) = &part.source {
            let ptr = Arc::as_ptr(src) as usize;
            if seen_sources.insert(ptr) {
                continue;
            }
        }
        for child in props {
            copied = copied.saturating_add(subtree_size_bounded(child, MAX_COPIED_NODES));
            if copied > MAX_COPIED_NODES {
                return false;
            }
        }
    }
    true
}

pub(super) fn hides_content(node: &OoxmlNode) -> bool {
    let Some(elem) = node.as_element() else {
        return false;
    };
    elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(elem.local_name.as_ref(), "t" | "delText" | "ins")
}

pub(super) fn is_repairable_run(node: &OoxmlNode) -> bool {
    let Some(elem) = node.as_element() else {
        return false;
    };
    elem.is_wml("r")
        && (elem.kind == NodeKind::Generic
            || (elem.kind == NodeKind::Run && elem.children.iter().any(hides_content)))
}

pub(super) fn repaired_run(run: &OoxmlElement, root_preserve: bool) -> Option<Vec<OoxmlNode>> {
    if !attributes_fit_kind(NodeKind::Run, &run.attributes) {
        return None;
    }
    let mut state = RunScanState {
        parts: Vec::new(),
        properties: None,
        source: None,
        content: Vec::new(),
        trailing: false,
        root_preserve,
    };
    if !state.read_nodes(&run.children, 0) {
        return None;
    }
    state.close(None, None);
    if let Some(props) = state.properties
        && state.trailing
    {
        state.parts.push(RunPart {
            properties: Some(props),
            source: state.source,
            content: Vec::new(),
            insertion: None,
        });
    }

    let joined = coalesce_empty_marker_parts(state.parts);
    if joined.is_empty() || !check_copied_property_budget(&joined) {
        return None;
    }

    let mut used_sources: HashSet<usize> = HashSet::new();
    let mut runs: Vec<OoxmlNode> = Vec::with_capacity(joined.len());
    for part in joined {
        let mut children = Vec::with_capacity(part.content.len() + 1);
        if let Some(props) = part.properties {
            let r_pr = if let Some(src) = part.source
                && used_sources.insert(Arc::as_ptr(&src) as usize)
            {
                src
            } else {
                let cloned: Vec<OoxmlNode> = props.iter().map(clone_fresh_node).collect();
                make_wml_container(run, "rPr", NodeKind::RunProperties, cloned)
            };
            children.push(OoxmlNode::Element(r_pr));
        }
        children.extend(part.content);
        let piece = run.with_kind_and_children(NodeKind::Run, children);
        if !valid_known_kind(NodeKind::Run, &piece.children) {
            return None;
        }
        if let Some(ins) = part.insertion {
            let wrapped = ins
                .with_kind_and_children(NodeKind::RevisionInsert, vec![OoxmlNode::Element(piece)]);
            if !valid_known_kind(NodeKind::RevisionInsert, &wrapped.children) {
                return None;
            }
            runs.push(OoxmlNode::Element(wrapped));
        } else {
            runs.push(OoxmlNode::Element(piece));
        }
    }
    Some(runs)
}
