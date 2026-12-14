use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rocx_contracts::{ImportWarning, ImportWarningKind, NodeId, PartId};

use crate::errors::WarningCollector;
use crate::namespaces::{
    CT_PPR_SEQUENCE, CT_RPR_SEQUENCE, CT_TBLPR_SEQUENCE, PrefixTag, XmlNamespace,
    property_order_rank,
};
use crate::tree::classify::{attributes_fit_kind, generic_subtree, is_wml_named, valid_known_kind};
use crate::tree::node::{
    ElementMeta, NodeKind, OoxmlAttribute, OoxmlAttributeKind, OoxmlElement, OoxmlNode, OoxmlText,
};
use crate::xml::NamespaceBinding;

/// Maximum repeated property containers merged into one.
pub const MAX_MERGED_PROPERTIES: usize = 32;
/// Maximum nested paragraph/run flattening depth.
pub const MAX_FLATTEN_DEPTH: usize = 8;

const MAX_NESTED_RUNS: usize = 8;
const MAX_RUN_PROPERTIES: usize = 32;
const MAX_COPIED_NODES: usize = 2048;
const MAX_WRAPPER_DEPTH: usize = 32;

const INLINE_WRAPPERS: &[&str] = &[
    "hyperlink",
    "ins",
    "del",
    "moveFrom",
    "moveTo",
    "fldSimple",
    "smartTag",
    "customXml",
    "dir",
    "bdo",
];

const RUN_CONTENT: &[&str] = &[
    "t",
    "delText",
    "tab",
    "instrText",
    "delInstrText",
    "fldChar",
];

const EMPTY_MARKERS: &[&str] = &[
    "lastRenderedPageBreak",
    "proofErr",
    "permStart",
    "permEnd",
    "customXmlInsRangeStart",
    "customXmlInsRangeEnd",
    "customXmlDelRangeStart",
    "customXmlDelRangeEnd",
    "customXmlMoveFromRangeStart",
    "customXmlMoveFromRangeEnd",
    "customXmlMoveToRangeStart",
    "customXmlMoveToRangeEnd",
];

const REVISION_MARKS: &[&str] = &[
    "ins",
    "del",
    "cellIns",
    "cellDel",
    "cellMerge",
    "trPrChange",
    "tcPrChange",
    "tblPrExChange",
];

const STORY_NAMES: &[&str] = &["body", "txbxContent"];

const RANGE_ENDS: &[&str] = &[
    "bookmarkEnd",
    "commentRangeEnd",
    "permEnd",
    "moveFromRangeEnd",
    "moveToRangeEnd",
    "customXmlInsRangeEnd",
    "customXmlDelRangeEnd",
    "customXmlMoveFromRangeEnd",
    "customXmlMoveToRangeEnd",
];

/// Returns `true` when `local_name` must remain `Generic` directly under `parent_local`.
pub(crate) fn stays_generic_under(local_name: &str, parent_local: &str) -> bool {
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

fn push_repair_warning(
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

fn normalize_newlines_and_tabs(raw: &str, replace_tabs: bool) -> String {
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

fn is_revision_mark(node: &OoxmlNode) -> bool {
    let Some(elem) = node.as_element() else {
        return false;
    };
    elem.namespace == XmlNamespace::Wml && REVISION_MARKS.contains(&elem.local_name.as_ref())
}

fn without_repeated_properties(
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

fn has_tblp_before_tbl_style(children: &[OoxmlNode]) -> bool {
    let tblp_idx = children
        .iter()
        .position(|child| is_wml_named(child, "tblpPr"));
    let style_idx = children
        .iter()
        .position(|child| is_wml_named(child, "tblStyle"));
    matches!((tblp_idx, style_idx), (Some(p), Some(s)) if p < s)
}

fn in_schema_order(container_local: &str, children: Vec<OoxmlNode>) -> (Vec<OoxmlNode>, bool) {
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

fn slot_of_cell_or_row_prop(elem: &OoxmlElement) -> &str {
    if matches!(
        elem.local_name.as_ref(),
        "cellIns" | "cellDel" | "cellMerge"
    ) {
        "cellMarkup"
    } else {
        elem.local_name.as_ref()
    }
}

fn try_merge_container_copies(children: &[OoxmlNode], local_name: &str) -> Option<Vec<OoxmlNode>> {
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

fn repaired_property_children(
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

fn merged_attributes(earlier: &[OoxmlAttribute], later: &[OoxmlAttribute]) -> Vec<OoxmlAttribute> {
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

fn tab_pos(node: &OoxmlNode) -> Option<f64> {
    let elem = node.as_element()?;
    let raw = elem
        .wml_attr("pos")
        .or_else(|| elem.attr(&XmlNamespace::None, "pos"))?;
    crate::xml_util::parse_f64_bytes(raw.as_bytes())
}

fn merged_tabs(earlier: &[OoxmlNode], later: &[OoxmlNode]) -> Vec<OoxmlNode> {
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

fn merged_element(earlier: &OoxmlElement, later: &OoxmlElement) -> Arc<OoxmlElement> {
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

fn property_merge_rank(elem: &OoxmlElement, sequence: &[&str], unknown_rank: usize) -> usize {
    if elem.namespace != XmlNamespace::Wml {
        return unknown_rank;
    }
    sequence
        .iter()
        .position(|&name| name == elem.local_name.as_ref())
        .map_or(unknown_rank, |idx| idx * 2)
}

fn merged_property_list(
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

fn is_empty_marker(child: &OoxmlNode) -> bool {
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

fn subtree_size_bounded(node: &OoxmlNode, limit: usize) -> usize {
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

fn clone_fresh_node(node: &OoxmlNode) -> OoxmlNode {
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

fn wml_prefix_meta_for_template(template: &OoxmlElement) -> (PrefixTag, Option<Box<ElementMeta>>) {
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

fn make_wml_container(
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

fn split_text_element(node: &OoxmlElement, root_preserve: bool) -> Option<Vec<OoxmlNode>> {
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

#[derive(Clone)]
struct RunPart {
    properties: Option<Vec<OoxmlNode>>,
    source: Option<Arc<OoxmlElement>>,
    content: Vec<OoxmlNode>,
    insertion: Option<Arc<OoxmlElement>>,
}

struct RunScanState {
    parts: Vec<RunPart>,
    properties: Option<Vec<OoxmlNode>>,
    source: Option<Arc<OoxmlElement>>,
    content: Vec<OoxmlNode>,
    trailing: bool,
    root_preserve: bool,
}

impl RunScanState {
    fn close(&mut self, insertion: Option<Arc<OoxmlElement>>, inserted: Option<Vec<OoxmlNode>>) {
        if !self.content.is_empty() {
            self.parts.push(RunPart {
                properties: self.properties.clone(),
                source: self.source.clone(),
                content: std::mem::take(&mut self.content),
                insertion: None,
            });
        }
        if let (Some(ins), Some(ins_content)) = (insertion, inserted) {
            self.parts.push(RunPart {
                properties: self.properties.clone(),
                source: self.source.clone(),
                content: ins_content,
                insertion: Some(ins),
            });
        }
    }

    fn read_nodes(&mut self, nodes: &[OoxmlNode], depth: usize) -> bool {
        let mut property_count = 0usize;
        for child in nodes {
            if !self.process_child(child, depth, &mut property_count) {
                return false;
            }
        }
        true
    }

    fn process_child(
        &mut self,
        child: &OoxmlNode,
        depth: usize,
        property_count: &mut usize,
    ) -> bool {
        let Some(elem) = child.as_element() else {
            self.content.push(child.clone());
            if !is_empty_marker(child) {
                self.trailing = false;
            }
            return true;
        };

        if depth < MAX_NESTED_RUNS && is_wml_named(child, "r") {
            let outer_props = self.properties.clone();
            let outer_source = self.source.clone();
            if !self.read_nodes(&elem.children, depth + 1) {
                return false;
            }
            self.close(None, None);
            self.properties = outer_props;
            self.source = outer_source;
            self.trailing = false;
            return true;
        }

        if elem.kind == NodeKind::RunProperties {
            *property_count += 1;
            if *property_count > MAX_RUN_PROPERTIES {
                return false;
            }
            self.close(None, None);
            self.source = if self.properties.is_none() {
                Some(Arc::clone(elem))
            } else {
                None
            };
            let base = self.properties.as_deref().unwrap_or(&[]);
            self.properties = Some(merged_property_list(
                base,
                &elem.children,
                CT_RPR_SEQUENCE,
                None,
            ));
            self.trailing = true;
            return true;
        }

        if elem.kind == NodeKind::Generic && (elem.is_wml("t") || elem.is_wml("delText")) {
            let Some(pieces) = split_text_element(elem, self.root_preserve) else {
                return false;
            };
            self.content.extend(pieces);
            self.trailing = false;
            return true;
        }

        if elem.kind == NodeKind::Generic
            && elem.is_wml("ins")
            && attributes_fit_kind(NodeKind::RevisionInsert, &elem.attributes)
            && elem
                .children
                .iter()
                .all(|grand| grand.kind() != Some(NodeKind::Run))
        {
            self.close(Some(Arc::clone(elem)), Some(elem.children.to_vec()));
            self.trailing = false;
            return true;
        }

        self.content.push(child.clone());
        if !is_empty_marker(child) {
            self.trailing = false;
        }
        true
    }
}

fn coalesce_empty_marker_parts(parts: Vec<RunPart>) -> Vec<RunPart> {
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

fn check_copied_property_budget(joined: &[RunPart]) -> bool {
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

fn hides_content(node: &OoxmlNode) -> bool {
    let Some(elem) = node.as_element() else {
        return false;
    };
    elem.kind == NodeKind::Generic
        && elem.namespace == XmlNamespace::Wml
        && matches!(elem.local_name.as_ref(), "t" | "delText" | "ins")
}

fn is_repairable_run(node: &OoxmlNode) -> bool {
    let Some(elem) = node.as_element() else {
        return false;
    };
    elem.is_wml("r")
        && (elem.kind == NodeKind::Generic
            || (elem.kind == NodeKind::Run && elem.children.iter().any(hides_content)))
}

fn repaired_run(run: &OoxmlElement, root_preserve: bool) -> Option<Vec<OoxmlNode>> {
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

fn is_paragraph_properties(node: &OoxmlNode) -> bool {
    matches!(node.kind(), Some(NodeKind::ParagraphProperties))
        || (node.kind() == Some(NodeKind::Generic) && is_wml_named(node, "pPr"))
}

fn note_demoted_lead(paragraph: &OoxmlElement, demoted: &mut HashSet<usize>) {
    if let Some(first) = paragraph.children.iter().find(|child| !child.is_text())
        && first.kind() == Some(NodeKind::Generic)
        && is_paragraph_properties(first)
        && let Some(elem) = first.as_element()
    {
        demoted.insert(Arc::as_ptr(elem) as usize);
    }
}

fn without_leading_ignored(children: Vec<OoxmlNode>, demoted: &HashSet<usize>) -> Vec<OoxmlNode> {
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

fn flattened_inner_paragraphs(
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

fn with_leading_content(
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

fn wml_elem(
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

fn mark_paragraph(template: &OoxmlElement) -> OoxmlNode {
    wml_elem(template, NodeKind::Paragraph, "p", Vec::new(), Vec::new())
}

fn max_table_columns(tbl: &OoxmlElement) -> usize {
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

fn ensure_lifted_table_schema_parts(tbl: Arc<OoxmlElement>) -> Arc<OoxmlElement> {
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
        for c in tbl.children.iter().filter(|c| c.kind() == Some(NodeKind::TableProperties)) {
            children.push(c.clone());
        }
    }
    if !has_grid {
        let cols = max_table_columns(&tbl);
        let grid_cols = (0..cols)
            .map(|_| {
                let attr =
                    OoxmlAttribute::new(XmlNamespace::Wml, "w", tbl.prefix().map(Arc::from), "2400");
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

fn is_nesting_paragraph(node: &OoxmlNode) -> bool {
    let Some(elem) = node.as_element() else {
        return false;
    };
    elem.is_wml("p")
        && elem
            .children
            .iter()
            .any(|child| child.kind() == Some(NodeKind::Table) || is_wml_named(child, "p"))
}

fn flattened_paragraph(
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

fn paragraph_children(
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

fn build_merged_paragraph_properties(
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

fn merged_table_properties(properties: &[&Arc<OoxmlElement>]) -> Arc<OoxmlElement> {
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

fn table_children(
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

fn row_children(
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

fn is_story_wrapper(node: &OoxmlNode) -> bool {
    is_wml_named(node, "sdt") || is_wml_named(node, "customXml")
}

fn wrapped_blocks(wrapper: &OoxmlElement) -> &[OoxmlNode] {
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

fn holds_block(node: &OoxmlNode, depth: usize) -> bool {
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

fn last_block_index(children: &[OoxmlNode], depth: usize) -> Option<usize> {
    (0..children.len())
        .rev()
        .find(|&idx| holds_block(&children[idx], depth))
}

fn block_ends_with_table(node: Option<&OoxmlNode>, depth: usize) -> bool {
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

fn closes_on_table(node: &OoxmlNode) -> bool {
    match node {
        OoxmlNode::Text(text) => text.value.trim().is_empty(),
        OoxmlNode::Element(elem) => {
            elem.namespace == XmlNamespace::Wml && RANGE_ENDS.contains(&elem.local_name.as_ref())
        }
    }
}

fn story_ends_with_paragraph(ns: &XmlNamespace, local_name: &str) -> bool {
    *ns == XmlNamespace::Wml && STORY_NAMES.contains(&local_name)
}

fn is_floating_table(node: &OoxmlNode) -> bool {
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

fn with_story_end_paragraph(
    mut children: Vec<OoxmlNode>,
    warnings: &mut WarningCollector,
    part_id: &PartId,
) -> Vec<OoxmlNode> {
    let Some(idx) = last_block_index(&children, 0) else {
        return children;
    };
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
    if story_ends_with_paragraph(&owner.namespace, &owner.local_name) {
        return with_story_end_paragraph(out, warnings, part_id);
    }
    match candidate_kind {
        NodeKind::Paragraph => paragraph_children(owner, out, &[], warnings, part_id),
        NodeKind::Table => table_children(out, warnings, part_id),
        NodeKind::TableRow => row_children(out, warnings, part_id),
        _ => out,
    }
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{ImportWarningKind, PartId, ResourceLimits};

    use crate::errors::WarningCollector;
    use crate::namespaces::{PIC_NS, WML_NS, WP_NS};
    use crate::tree::classify::build_ooxml_part;
    use crate::tree::node::{NodeKind, OoxmlNode};
    use crate::xml::read_xml_bounded;

    fn collect_by_local(node: &OoxmlNode, local: &str, out: &mut Vec<NodeKind>) {
        if let OoxmlNode::Element(elem) = node {
            if elem.local_name.as_ref() == local {
                out.push(elem.kind);
            }
            for child in &elem.children {
                collect_by_local(child, local, out);
            }
        }
    }

    #[test]
    fn demotes_invalid_known_nodes_and_repairs_structure() {
        let mut line_tos = String::new();
        for i in 0..515 {
            line_tos.push_str(&format!(r#"<wp:lineTo x="{i}" y="{i}"/>"#));
        }
        let xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:wp="{WP_NS}" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="{PIC_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
              <w:body>
                <w:p>
                  <w:r><w:fldChar/></w:r>
                  <w:r><w:t xml:space="preserve">  hi  </w:t></w:r>
                  <w:r><w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" relativeHeight="1" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV><wp:extent cx="100" cy="100"/><wp:wrapTight wrapText="bothSides"><wp:wrapPolygon edited="0"><wp:start x="0" y="0"/>{line_tos}</wp:wrapPolygon></wp:wrapTight><wp:docPr id="1" name="P"/><a:graphic><a:graphicData uri="{PIC_NS}"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="a"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId1"/></pic:blipFill><pic:spPr/></pic:pic></a:graphicData></a:graphic></wp:anchor></w:drawing></w:r>
                </w:p>
                <w:p><w:r><w:t>outer</w:t></w:r><w:p><w:r><w:t>inner</w:t></w:r></w:p></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
              </w:body>
            </w:document>"#
        );
        let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
        let mut warnings = WarningCollector::new(100);
        let part = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml",
            &raw,
            &mut warnings,
        )
        .expect("build part");

        let root_node = OoxmlNode::Element(part.root.clone());
        let mut fld_kinds = Vec::new();
        collect_by_local(&root_node, "fldChar", &mut fld_kinds);
        assert_eq!(fld_kinds, vec![NodeKind::Generic]);

        let mut drawing_kinds = Vec::new();
        collect_by_local(&root_node, "drawing", &mut drawing_kinds);
        collect_by_local(&root_node, "pic", &mut drawing_kinds);
        assert_eq!(drawing_kinds, vec![NodeKind::Generic, NodeKind::Generic]);

        let body = part.root.children[0].as_element().expect("body");
        assert_eq!(body.kind, NodeKind::Body);
        assert_eq!(
            body.children.last().and_then(OoxmlNode::kind),
            Some(NodeKind::Paragraph)
        );
        assert!(
            warnings
                .into_warnings()
                .iter()
                .any(|w| w.kind == ImportWarningKind::Repair)
        );
    }

    #[test]
    fn enforces_flatten_and_merge_caps_and_repairs_runs_rows_and_property_order() {
        use crate::tree::validate::validate_part;

        // 1) Flatten nested paragraphs up to MAX_FLATTEN_DEPTH = 8; depth 9 stays Generic.
        // Outer wrapper layers carry invalid xml:space so only the outer valid w:p attempts
        // the multi-level flatten, while the innermost w:p is typed Paragraph.
        let mut depth8 = String::from("<w:p><w:r><w:t>deep</w:t></w:r></w:p>");
        for _ in 0..7 {
            depth8 = format!(r#"<w:p xml:space="bogus">{depth8}</w:p>"#);
        }
        let mut depth9 = String::from("<w:p><w:r><w:t>too-deep</w:t></w:r></w:p>");
        for _ in 0..8 {
            depth9 = format!(r#"<w:p xml:space="bogus">{depth9}</w:p>"#);
        }
        let xml_caps = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>{depth8}</w:p>
                <w:p>{depth9}</w:p>
            </w:body></w:document>"#
        );
        let raw = read_xml_bounded(xml_caps.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
        let mut w = WarningCollector::new(200);
        let part = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            "application/xml",
            &raw,
            &mut w,
        )
        .expect("build");
        validate_part(&part).expect("valid");
        let body = part.root.children[0].as_element().unwrap();
        assert_eq!(body.children.len(), 3);
        let flat_p = body.children[0].as_element().unwrap();
        assert_eq!(flat_p.kind, NodeKind::Paragraph);
        assert_eq!(flat_p.children[0].kind(), Some(NodeKind::Run));
        assert_eq!(body.children[1].kind(), Some(NodeKind::Paragraph));
        let unflattened_p = body.children[2].as_element().unwrap();
        assert!(unflattened_p.children[0].as_element().unwrap().is_wml("p"));
        assert_eq!(unflattened_p.children[0].kind(), Some(NodeKind::Generic));

        // 2) >32 leading w:pPr stops merging past MAX_MERGED_PROPERTIES = 32;
        //    broken run (w:t with w:br, w:ins inside w:r, late w:rPr) repairs cleanly;
        //    stray w:p in w:tr moves into next typed w:tc; out-of-order w:pPr sorts into schema order.
        let many_ppr = "<w:pPr><w:jc w:val=\"center\"/></w:pPr>".repeat(33);
        let xml_repairs = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>{many_ppr}<w:r><w:t>capped</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="right"/><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>A<w:br/>B</w:t><w:rPr><w:b/></w:rPr><w:t>C</w:t></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:p><w:r><w:t>stray</w:t></w:r></w:p><w:tc><w:p><w:r><w:t>cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p/>
            </w:body></w:document>"#
        );
        let raw2 = read_xml_bounded(xml_repairs.as_bytes(), &ResourceLimits::DEFAULT).expect("xml");
        let part2 = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            "application/xml",
            &raw2,
            &mut w,
        )
        .expect("build");
        validate_part(&part2).expect("valid after repairs");

        let body2 = part2.root.children[0].as_element().unwrap();
        let capped_p = body2.children[0].as_element().unwrap();
        assert_eq!(capped_p.kind, NodeKind::Paragraph);
        assert_eq!(capped_p.children.len(), 34);
        assert_eq!(
            capped_p.children[0].kind(),
            Some(NodeKind::ParagraphProperties)
        );
        assert!(
            capped_p.children[1..33]
                .iter()
                .all(|c| c.kind() == Some(NodeKind::Generic))
        );

        let ordered_p = body2.children[1].as_element().unwrap();
        let p_pr = ordered_p.children[0].as_element().unwrap();
        assert_eq!(
            p_pr.children[0].as_element().unwrap().local_name.as_ref(),
            "pStyle"
        );
        assert_eq!(
            p_pr.children[1].as_element().unwrap().local_name.as_ref(),
            "jc"
        );
        assert_eq!(ordered_p.children[1].kind(), Some(NodeKind::Run));
        assert_eq!(ordered_p.children[2].kind(), Some(NodeKind::Run));

        let tbl = body2.children[2].as_element().unwrap();
        let tr = tbl.children[1].as_element().unwrap();
        assert_eq!(tr.children.len(), 1);
        let tc = tr.children[0].as_element().unwrap();
        assert_eq!(tc.children.len(), 2);
    }

    #[test]
    fn preserves_footnote_table_and_floating_only_body_and_lifted_table_schema() {
        use crate::tree::validate::validate_part;

        // 1) Footnote ending in a table must not receive a synthetic trailing w:p.
        let fn_xml = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>FN</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:footnote></w:footnotes>"#
        );
        let fn_raw = read_xml_bounded(fn_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
        let mut w = WarningCollector::new(50);
        let fn_part = build_ooxml_part(
            PartId::new("word/footnotes.xml").unwrap(),
            "application/xml",
            &fn_raw,
            &mut w,
        )
        .unwrap();
        let footnote = fn_part.root.children[0].as_element().unwrap();
        assert_eq!(footnote.children.len(), 1);
        assert_eq!(footnote.children[0].kind(), Some(NodeKind::Table));

        // 2) Body whose sole block is a floating table (w:tblpPr) must not get a trailing w:p.
        let float_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:tbl><w:tblPr><w:tblpPr w:vertAnchor="page" w:tblpY="1000"/></w:tblPr><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>F</w:t></w:r></w:p></w:tc></w:tr></w:tbl><w:sectPr/></w:body></w:document>"#
        );
        let float_raw = read_xml_bounded(float_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
        let float_part = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            "application/xml",
            &float_raw,
            &mut w,
        )
        .unwrap();
        let fbody = float_part.root.children[0].as_element().unwrap();
        assert_eq!(fbody.children.len(), 2);
        assert_eq!(fbody.children[0].kind(), Some(NodeKind::Table));

        // 3) Lifted malformed w:tbl inside w:p receives w:tblPr + w:tblGrid before w:tr.
        let nested_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:tbl><w:tr><w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:p><w:p/></w:body></w:document>"#
        );
        let nested_raw = read_xml_bounded(nested_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
        let nested_part = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            "application/xml",
            &nested_raw,
            &mut w,
        )
        .unwrap();
        validate_part(&nested_part).expect("lifted table valid");
        let nbody = nested_part.root.children[0].as_element().unwrap();
        let lifted = nbody.children[0].as_element().unwrap();
        assert_eq!(lifted.kind, NodeKind::Table);
        assert_eq!(lifted.children[0].kind(), Some(NodeKind::TableProperties));
        assert_eq!(lifted.children[1].kind(), Some(NodeKind::TableGrid));
        assert_eq!(lifted.children[2].kind(), Some(NodeKind::TableRow));
    }

    #[test]
    fn tbl_pr_preserves_tblp_before_tbl_style_and_sorts_normal_tbl_pr() {
        let mut w = WarningCollector::new(64);
        let preserve_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:tbl><w:tblPr><w:tblpPr w:vertAnchor="page" w:tblpY="10261"/><w:tblStyle w:val="TableGrid"/><w:tblW w:w="5000" w:type="pct"/></w:tblPr><w:tblGrid><w:gridCol w:w="1000"/></w:tblGrid><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl></w:body></w:document>"#
        );
        let preserve_raw =
            read_xml_bounded(preserve_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
        let preserve_part = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            "application/xml",
            &preserve_raw,
            &mut w,
        )
        .unwrap();
        assert!(
            !w.into_warnings()
                .iter()
                .any(|item| item.message.contains("reordered w:tblPr"))
        );
        let pbody = preserve_part.root.children[0].as_element().unwrap();
        let ptbl = pbody.children[0].as_element().unwrap();
        let ptbl_pr = ptbl.children[0].as_element().unwrap();
        let read_names: Vec<&str> = ptbl_pr
            .children
            .iter()
            .filter_map(|n| n.as_element().map(|e| e.local_name.as_ref()))
            .collect();
        assert_eq!(read_names, vec!["tblpPr", "tblStyle", "tblW"]);
        let ser_ordered = super::serialized_property_order(ptbl_pr, ptbl_pr.children.to_vec());
        let ser_names: Vec<&str> = ser_ordered
            .iter()
            .filter_map(|n| n.as_element().map(|e| e.local_name.as_ref()))
            .collect();
        assert_eq!(ser_names, vec!["tblpPr", "tblStyle", "tblW"]);

        let mut w2 = WarningCollector::new(64);
        let sort_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:tbl><w:tblPr><w:tblW w:w="5000" w:type="pct"/><w:tblStyle w:val="TableGrid"/></w:tblPr><w:tblGrid><w:gridCol w:w="1000"/></w:tblGrid><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl></w:body></w:document>"#
        );
        let sort_raw = read_xml_bounded(sort_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
        let sort_part = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            "application/xml",
            &sort_raw,
            &mut w2,
        )
        .unwrap();
        let sbody = sort_part.root.children[0].as_element().unwrap();
        let stbl = sbody.children[0].as_element().unwrap();
        let stbl_pr = stbl.children[0].as_element().unwrap();
        let sorted_names: Vec<&str> = stbl_pr
            .children
            .iter()
            .filter_map(|n| n.as_element().map(|e| e.local_name.as_ref()))
            .collect();
        assert_eq!(sorted_names, vec!["tblStyle", "tblW"]);
    }

    #[test]
    fn repairs_rpr_w14_unmodeled_extensions_cell_margins_and_borders_in_schema_order() {
        use crate::namespaces::W14_NS;

        let child_names = |elem: &crate::tree::node::OoxmlElement| -> Vec<String> {
            elem.children
                .iter()
                .filter_map(|n| {
                    n.as_element()
                        .map(|e| format!("{}:{}", e.namespace.as_str(), e.local_name))
                })
                .collect()
        };

        // Out-of-order rPr with w14:textOutline, unmodeled w15:unknownExt, and trailing w:rPrChange
        let xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:w14="{W14_NS}" xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml"><w:body><w:p><w:r><w:rPr><w:rFonts w:ascii="SimSun"/><w:sz w:val="44"/><w:szCs w:val="44"/><w14:textOutline w14:w="6350"/><w15:unknownExt/><w:spacing w:val="-9"/><w:rPrChange w:id="1" w:author="A"><w:rPr/></w:rPrChange></w:rPr><w:t>X</w:t></w:r></w:p><w:tbl><w:tblPr><w:tblCellMar><w:left w:w="0" w:type="dxa"/><w:right w:w="0" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:top w:w="0" w:type="dxa"/></w:tblCellMar></w:tblPr><w:tblGrid><w:gridCol w:w="1000"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:tcBorders><w:bottom w:val="single"/><w:top w:val="single"/><w:tl2br w:val="single"/><w:left w:val="single"/></w:tcBorders><w:tcMar><w:top w:w="0" w:type="dxa"/><w:left w:w="108" w:type="dxa"/></w:tcMar></w:tcPr><w:p/></w:tc></w:tr></w:tbl></w:body></w:document>"#
        );
        let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
        let mut w = WarningCollector::new(64);
        let part = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            "application/xml",
            &raw,
            &mut w,
        )
        .unwrap();
        let warns = w.into_warnings();
        assert!(warns.iter().any(|item| item.message.contains("reordered w:rPr")));
        assert!(warns.iter().any(|item| item.message.contains("reordered w:tblCellMar")));
        assert!(warns.iter().any(|item| item.message.contains("reordered w:tcBorders")));
        assert!(!warns.iter().any(|item| item.message.contains("reordered w:tcMar")));

        let body = part.root.children[0].as_element().unwrap();
        let rpr = body.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap();
        assert_eq!(
            child_names(rpr),
            vec![
                format!("{WML_NS}:rFonts"),
                format!("{WML_NS}:spacing"),
                format!("{WML_NS}:sz"),
                format!("{WML_NS}:szCs"),
                format!("{W14_NS}:textOutline"),
                "http://schemas.microsoft.com/office/word/2012/wordml:unknownExt".to_owned(),
                format!("{WML_NS}:rPrChange"),
            ]
        );

        let tbl = body.children[1].as_element().unwrap();
        let tbl_mar = tbl.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap();
        assert_eq!(
            child_names(tbl_mar),
            vec![
                format!("{WML_NS}:top"),
                format!("{WML_NS}:left"),
                format!("{WML_NS}:bottom"),
                format!("{WML_NS}:right"),
            ]
        );

        let tc_pr = tbl.children[2]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap();
        let tc_borders = tc_pr.children[0].as_element().unwrap();
        assert_eq!(
            child_names(tc_borders),
            vec![
                format!("{WML_NS}:top"),
                format!("{WML_NS}:left"),
                format!("{WML_NS}:bottom"),
                format!("{WML_NS}:tl2br"),
            ]
        );
        // Check serialized_property_order path mirrors repair on cell margins & borders too.
        let ser_borders = super::serialized_property_order(tc_borders, tc_borders.children.to_vec());
        assert_eq!(ser_borders.len(), 4);
    }

    #[test]
    fn repairs_out_of_order_ruby_pr_into_schema_sequence() {
        let child_names = |el: &super::OoxmlElement| -> Vec<String> {
            el.children
                .iter()
                .filter_map(|c| {
                    c.as_element()
                        .map(|e| format!("{}:{}", e.namespace.as_str(), e.local_name))
                })
                .collect()
        };
        let xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:ruby><w:rubyPr><w:lid w:val="ja-JP"/><w:hpsBaseText w:val="20"/><w:hpsRaise w:val="18"/><w:hps w:val="10"/><w:rubyAlign w:val="center"/></w:rubyPr><w:rt><w:r><w:t>rt</w:t></w:r></w:rt><w:rubyBase><w:r><w:t>base</w:t></w:r></w:rubyBase></w:ruby></w:r></w:p></w:body></w:document>"#
        );
        let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
        let mut w = WarningCollector::new(32);
        let part = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            "application/xml",
            &raw,
            &mut w,
        )
        .unwrap();
        let warns = w.into_warnings();
        assert!(warns.iter().any(|item| item.message.contains("reordered w:rubyPr")));

        let ruby = part.root.children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap()
            .children[0]
            .as_element()
            .unwrap();
        let ruby_pr = ruby.children[0].as_element().unwrap();
        let expected = vec![
            format!("{WML_NS}:rubyAlign"),
            format!("{WML_NS}:hps"),
            format!("{WML_NS}:hpsRaise"),
            format!("{WML_NS}:hpsBaseText"),
            format!("{WML_NS}:lid"),
        ];
        assert_eq!(child_names(ruby_pr), expected);
        let ser_ordered = super::serialized_property_order(
            ruby_pr,
            ruby_pr.children.iter().rev().cloned().collect(),
        );
        let ser_names: Vec<String> = ser_ordered
            .iter()
            .filter_map(|c| {
                c.as_element()
                    .map(|e| format!("{}:{}", e.namespace.as_str(), e.local_name))
            })
            .collect();
        assert_eq!(ser_names, expected);
    }
}
