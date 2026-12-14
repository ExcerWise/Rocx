use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use rocx_contracts::NodeId;
use serde_json::{Value as JsonValue, json};
use sha2::{Digest, Sha256};

use crate::namespaces::{WML_NS, XmlNamespace};
use crate::serialize::{
    default_namespace_bindings, extended_bindings, inherited_preserve_of,
    normalized_element_attributes, resolved_mc_name_match_token, resolved_prefix_namespace_set,
    resolved_qname_token, significant_children,
};
use crate::tree::classify::{is_mc_prefix_list_attr, is_mc_qname_list_attr};
use crate::tree::{NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart};

/// Default node-pair comparison budget for [`canonical_tree_diff`].
pub const DEFAULT_TREE_DIFF_BUDGET: usize = 250_000;

/// Coarse classification of how far a tree difference reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TreeDiffReach {
    /// Trees are semantically identical.
    Equal,
    /// Only paragraph text or inline run text formatting changed.
    ParagraphText,
    /// Element structure or attributes inside paragraphs changed.
    ParagraphContent,
    /// At least one change sits outside paragraphs.
    OutsideParagraph,
}

/// Incremental subtree comparison result skipping `Arc::ptr_eq` subtrees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalTreeDiff {
    /// True when the trees are proven semantically equal within `budget`.
    pub equal: bool,
    /// True when the walk exceeded `budget` or met changed `xmlns` bindings.
    pub undecided: bool,
    /// Widest impact reach observed.
    pub reach: TreeDiffReach,
    /// Paragraph [`NodeId`]s owning a difference.
    pub paragraph_ids: Vec<NodeId>,
    /// True when every compared node pair kept identical [`NodeId`]s.
    pub ids_preserved: bool,
    /// Paragraph [`NodeId`]s whose descendants changed ids.
    pub renamed_paragraph_ids: Vec<NodeId>,
    /// True when any node outside a paragraph changed id.
    pub renamed_outside_paragraphs: bool,
    /// Node pairs inspected (`Arc::ptr_eq` matches count as 1).
    pub visited: usize,
}

fn canonical_qname_attr_value(
    attr: &OoxmlAttribute,
    bindings: &BTreeMap<String, XmlNamespace>,
    owner_ns: &XmlNamespace,
    owner_local: &str,
) -> String {
    if is_mc_prefix_list_attr(attr, owner_ns, owner_local) {
        return match resolved_prefix_namespace_set(&attr.value, bindings) {
            Ok(uris) => uris.join(" "),
            Err(_) => format!("invalid-mc-list:{}", attr.value),
        };
    }
    if is_mc_qname_list_attr(attr) {
        let mut tokens = Vec::new();
        for token in attr.value.split_whitespace() {
            match resolved_mc_name_match_token(token, bindings) {
                Ok((ns, local)) => {
                    tokens.push(json!([ns.as_str(), local]).to_string());
                }
                Err(_) => tokens.push(format!("invalid-qname:{token}")),
            }
        }
        tokens.sort();
        return tokens.join(" ");
    }
    if attr.namespace == XmlNamespace::Xsi && attr.local_name.as_ref() == "type" {
        let trimmed = attr.value.trim();
        return match resolved_qname_token(trimmed, bindings) {
            Ok((ns, local)) => json!([ns.as_str(), local]).to_string(),
            Err(_) => format!("invalid-qname:{trimmed}"),
        };
    }
    attr.value.as_ref().to_owned()
}

fn sorted_attr_refs(attrs: &[OoxmlAttribute]) -> Vec<&OoxmlAttribute> {
    let mut refs: Vec<&OoxmlAttribute> = attrs.iter().collect();
    refs.sort_by(|a, b| {
        a.namespace
            .as_str()
            .cmp(b.namespace.as_str())
            .then_with(|| a.local_name.as_ref().cmp(b.local_name.as_ref()))
    });
    refs
}

fn fingerprint_node_value(
    node: &OoxmlNode,
    inherited_preserve: bool,
    inherited_bindings: &BTreeMap<String, XmlNamespace>,
) -> JsonValue {
    match node {
        OoxmlNode::Text(text) => json!(["text", text.value.as_ref()]),
        OoxmlNode::Element(elem) => {
            fingerprint_element_value(elem, inherited_preserve, inherited_bindings)
        }
    }
}

fn fingerprint_element_value(
    elem: &OoxmlElement,
    inherited_preserve: bool,
    inherited_bindings: &BTreeMap<String, XmlNamespace>,
) -> JsonValue {
    let bindings = extended_bindings(inherited_bindings, elem.namespace_bindings());
    let elem_attrs = normalized_element_attributes(elem);
    let preserve = inherited_preserve_of(elem_attrs.as_ref(), inherited_preserve);

    let sorted_attrs = sorted_attr_refs(elem_attrs.as_ref());
    let attrs_json: Vec<JsonValue> = sorted_attrs
        .into_iter()
        .map(|attr| {
            let val = canonical_qname_attr_value(
                attr,
                bindings.as_ref(),
                &elem.namespace,
                &elem.local_name,
            );
            json!([attr.namespace.as_str(), attr.local_name.as_ref(), val])
        })
        .collect();

    let sig_children = significant_children(elem, preserve);
    let children_json: Vec<JsonValue> = sig_children
        .iter()
        .map(|child| fingerprint_node_value(child, preserve, bindings.as_ref()))
        .collect();

    json!([
        "element",
        elem.namespace.as_str(),
        elem.local_name.as_ref(),
        attrs_json,
        children_json
    ])
}

/// Computes the canonical JSON fingerprint of an arbitrary node under `inherited_bindings`.
pub(crate) fn canonical_node_fingerprint(
    node: &OoxmlNode,
    inherited_bindings: &BTreeMap<String, XmlNamespace>,
) -> String {
    fingerprint_node_value(node, false, inherited_bindings).to_string()
}

/// Computes the canonical JSON fingerprint of `elem` with a filtered child slice.
pub(crate) fn canonical_element_fingerprint_with_children(
    elem: &OoxmlElement,
    children: Vec<OoxmlNode>,
    inherited_bindings: &BTreeMap<String, XmlNamespace>,
) -> String {
    let temp = elem.with_children(children);
    fingerprint_element_value(&temp, false, inherited_bindings).to_string()
}

/// Produces the namespace-aware canonical JSON fingerprint string for `part`.
#[must_use]
pub fn canonical_ooxml_fingerprint(part: &OoxmlPart) -> String {
    let bindings = default_namespace_bindings();
    fingerprint_element_value(&part.root, false, &bindings).to_string()
}

/// Computes the 64-character lowercase SHA-256 hex digest of [`canonical_ooxml_fingerprint`].
#[must_use]
pub fn canonical_ooxml_hash(part: &OoxmlPart) -> String {
    let fp = canonical_ooxml_fingerprint(part);
    let digest = Sha256::digest(fp.as_bytes());
    hex::encode(digest)
}

struct DiffWalk {
    budget: usize,
    visited: usize,
    undecided: bool,
    reach: TreeDiffReach,
    ids_preserved: bool,
    paragraph_ids: HashSet<NodeId>,
    renamed_paragraph_ids: HashSet<NodeId>,
    renamed_outside_paragraphs: bool,
}

impl DiffWalk {
    fn new(budget: usize) -> Self {
        Self {
            budget,
            visited: 0,
            undecided: false,
            reach: TreeDiffReach::Equal,
            ids_preserved: true,
            paragraph_ids: HashSet::new(),
            renamed_paragraph_ids: HashSet::new(),
            renamed_outside_paragraphs: false,
        }
    }

    fn visit_tick(&mut self) -> bool {
        self.visited = self.visited.saturating_add(1);
        if self.visited > self.budget {
            self.undecided = true;
            false
        } else {
            true
        }
    }

    fn record_difference(&mut self, paragraph_id: Option<NodeId>, reach: TreeDiffReach) {
        let Some(pid) = paragraph_id else {
            self.reach = TreeDiffReach::OutsideParagraph;
            return;
        };
        self.paragraph_ids.insert(pid);
        if reach > self.reach {
            self.reach = reach;
        }
    }
}

fn node_arc_ptr(node: &OoxmlNode) -> usize {
    match node {
        OoxmlNode::Element(elem) => Arc::as_ptr(elem) as usize,
        OoxmlNode::Text(text) => Arc::as_ptr(text) as usize,
    }
}

fn nodes_ptr_eq(left: &OoxmlNode, right: &OoxmlNode) -> bool {
    match (left, right) {
        (OoxmlNode::Element(a), OoxmlNode::Element(b)) => Arc::ptr_eq(a, b),
        (OoxmlNode::Text(a), OoxmlNode::Text(b)) => Arc::ptr_eq(a, b),
        _ => false,
    }
}

fn is_text_flow_element(elem: &OoxmlElement) -> bool {
    elem.namespace.as_str() == WML_NS
        && matches!(
            elem.local_name.as_ref(),
            "r" | "t" | "delText" | "ins" | "del" | "rPr"
        )
}

fn is_text_flow_elem_subtree(elem: &OoxmlElement, walk: &mut DiffWalk) -> bool {
    if !walk.visit_tick() {
        return false;
    }
    if !is_text_flow_element(elem) {
        return false;
    }
    if elem.local_name.as_ref() == "rPr" {
        return true;
    }
    elem.children
        .iter()
        .all(|child| is_text_flow_subtree(child, walk))
}

fn is_text_flow_subtree(node: &OoxmlNode, walk: &mut DiffWalk) -> bool {
    let Some(elem) = node.as_element() else {
        return walk.visit_tick();
    };
    is_text_flow_elem_subtree(elem, walk)
}

fn replaced_children_are_text_flow(
    left: &[OoxmlNode],
    right: &[OoxmlNode],
    walk: &mut DiffWalk,
) -> bool {
    let left_ptrs: HashSet<usize> = left.iter().map(node_arc_ptr).collect();
    let right_ptrs: HashSet<usize> = right.iter().map(node_arc_ptr).collect();
    left.iter()
        .all(|c| right_ptrs.contains(&node_arc_ptr(c)) || is_text_flow_subtree(c, walk))
        && right
            .iter()
            .all(|c| left_ptrs.contains(&node_arc_ptr(c)) || is_text_flow_subtree(c, walk))
}

fn fingerprint_attrs_match(
    left: &[OoxmlAttribute],
    right: &[OoxmlAttribute],
    bindings: &BTreeMap<String, XmlNamespace>,
    owner: &OoxmlElement,
) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let left_sorted = sorted_attr_refs(left);
    let right_sorted = sorted_attr_refs(right);
    left_sorted.into_iter().zip(right_sorted).all(|(a, b)| {
        a.namespace == b.namespace
            && a.local_name == b.local_name
            && canonical_qname_attr_value(a, bindings, &owner.namespace, &owner.local_name)
                == canonical_qname_attr_value(b, bindings, &owner.namespace, &owner.local_name)
    })
}

struct DiffNodeCtx<'a> {
    inherited_preserve: bool,
    inherited_bindings: &'a BTreeMap<String, XmlNamespace>,
    paragraph_id: Option<NodeId>,
    text_is_char_data: bool,
}

fn diff_nodes(left: &OoxmlNode, right: &OoxmlNode, ctx: &DiffNodeCtx<'_>, walk: &mut DiffWalk) {
    if walk.undecided || !walk.visit_tick() || nodes_ptr_eq(left, right) {
        return;
    }
    if left.id() != right.id() {
        walk.ids_preserved = false;
        if let Some(pid) = ctx.paragraph_id
            && left.kind() != Some(NodeKind::Paragraph)
        {
            walk.renamed_paragraph_ids.insert(pid);
        } else {
            walk.renamed_outside_paragraphs = true;
        }
    }
    match (left, right) {
        (OoxmlNode::Text(lt), OoxmlNode::Text(rt)) => {
            if lt.value != rt.value {
                let reach = if ctx.text_is_char_data {
                    TreeDiffReach::ParagraphText
                } else {
                    TreeDiffReach::ParagraphContent
                };
                walk.record_difference(ctx.paragraph_id, reach);
            }
        }
        (OoxmlNode::Element(le), OoxmlNode::Element(re)) => {
            diff_elements(le, re, ctx, walk);
        }
        _ => {
            walk.record_difference(ctx.paragraph_id, TreeDiffReach::ParagraphContent);
        }
    }
}

fn diff_elements(le: &OoxmlElement, re: &OoxmlElement, ctx: &DiffNodeCtx<'_>, walk: &mut DiffWalk) {
    if le.kind != re.kind || le.namespace != re.namespace || le.local_name != re.local_name {
        let replaced = is_text_flow_elem_subtree(le, walk)
            && is_text_flow_elem_subtree(re, walk)
            && !walk.undecided;
        let reach = if replaced {
            TreeDiffReach::ParagraphText
        } else {
            TreeDiffReach::ParagraphContent
        };
        walk.record_difference(ctx.paragraph_id, reach);
        return;
    }
    if !le.same_namespace_bindings(re) {
        walk.undecided = true;
        return;
    }
    let scope_para = if le.kind == NodeKind::Paragraph {
        Some(re.id)
    } else {
        ctx.paragraph_id
    };
    let bindings = extended_bindings(ctx.inherited_bindings, le.namespace_bindings());
    let left_attrs = normalized_element_attributes(le);
    let right_attrs = normalized_element_attributes(re);
    if !fingerprint_attrs_match(
        left_attrs.as_ref(),
        right_attrs.as_ref(),
        bindings.as_ref(),
        le,
    ) {
        let reach = if is_text_flow_element(le) {
            TreeDiffReach::ParagraphText
        } else {
            TreeDiffReach::ParagraphContent
        };
        walk.record_difference(scope_para, reach);
        return;
    }
    let preserve = inherited_preserve_of(left_attrs.as_ref(), ctx.inherited_preserve);
    let left_children = significant_children(le, preserve);
    let right_children = significant_children(re, preserve);
    if left_children.len() != right_children.len() {
        let rearranged = (le.kind == NodeKind::Paragraph || is_text_flow_element(le))
            && replaced_children_are_text_flow(
                left_children.as_ref(),
                right_children.as_ref(),
                walk,
            )
            && !walk.undecided;
        let reach = if rearranged {
            TreeDiffReach::ParagraphText
        } else {
            TreeDiffReach::ParagraphContent
        };
        walk.record_difference(scope_para, reach);
        return;
    }
    let next_ctx = DiffNodeCtx {
        inherited_preserve: preserve,
        inherited_bindings: bindings.as_ref(),
        paragraph_id: scope_para,
        text_is_char_data: matches!(le.kind, NodeKind::Text | NodeKind::DeletedText),
    };
    for (lc, rc) in left_children.iter().zip(right_children.iter()) {
        diff_nodes(lc, rc, &next_ctx, walk);
        if walk.undecided {
            return;
        }
    }
}

/// Compares `prev` and `next` incrementally while pruning `Arc::ptr_eq` subtrees.
#[must_use]
pub fn canonical_tree_diff(prev: &OoxmlPart, next: &OoxmlPart, budget: usize) -> CanonicalTreeDiff {
    let mut walk = DiffWalk::new(budget);
    let bindings = default_namespace_bindings();
    let ctx = DiffNodeCtx {
        inherited_preserve: false,
        inherited_bindings: &bindings,
        paragraph_id: None,
        text_is_char_data: false,
    };
    let prev_root = OoxmlNode::Element(Arc::clone(&prev.root));
    let next_root = OoxmlNode::Element(Arc::clone(&next.root));
    diff_nodes(&prev_root, &next_root, &ctx, &mut walk);

    let mut paragraph_ids: Vec<NodeId> = walk.paragraph_ids.into_iter().collect();
    paragraph_ids.sort();
    let mut renamed_paragraph_ids: Vec<NodeId> = walk.renamed_paragraph_ids.into_iter().collect();
    renamed_paragraph_ids.sort();

    CanonicalTreeDiff {
        equal: !walk.undecided && walk.reach == TreeDiffReach::Equal,
        undecided: walk.undecided,
        reach: walk.reach,
        paragraph_ids,
        ids_preserved: walk.ids_preserved,
        renamed_paragraph_ids,
        renamed_outside_paragraphs: walk.renamed_outside_paragraphs,
        visited: walk.visited,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rocx_contracts::{NodeId, PartId, ResourceLimits};

    use super::{
        DEFAULT_TREE_DIFF_BUDGET, TreeDiffReach, canonical_ooxml_fingerprint, canonical_ooxml_hash,
        canonical_tree_diff,
    };
    use crate::errors::WarningCollector;
    use crate::namespaces::{MC_NS, W14_NS, W15_NS, WML_NS};
    use crate::tree::{OoxmlNode, OoxmlText, build_ooxml_part};
    use crate::xml::read_xml_bounded;

    #[test]
    fn fingerprint_ignores_prefix_spellings_and_attr_order_and_canonicalizes_mc_qnames() {
        let xml_a = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:w14="{W14_NS}" xmlns:w15="{W15_NS}" mc:Ignorable="w14 w15">
                <w:body><w:p w14:paraId="00000001" w:rsidR="00AA1122"><w:r><w:t xml:space="preserve"> hi </w:t></w:r></w:p></w:body>
            </w:document>"#
        );
        let xml_b = format!(
            r#"<wml:document xmlns:wml="{WML_NS}" xmlns:m="{MC_NS}" xmlns:extB="{W15_NS}" xmlns:extA="{W14_NS}" m:Ignorable="extB extA">
                <wml:body><wml:p wml:rsidR="00AA1122" extA:paraId="00000001"><wml:r><wml:t xml:space="preserve"> hi </wml:t></wml:r></wml:p></wml:body>
            </wml:document>"#
        );

        let mut warnings = WarningCollector::new(16);
        let raw_a = read_xml_bounded(xml_a.as_bytes(), &ResourceLimits::DEFAULT).expect("raw a");
        let raw_b = read_xml_bounded(xml_b.as_bytes(), &ResourceLimits::DEFAULT).expect("raw b");
        let part_id = PartId::new("word/document.xml").unwrap();
        let part_a =
            build_ooxml_part(part_id.clone(), "application/xml", &raw_a, &mut warnings).unwrap();
        let part_b = build_ooxml_part(part_id, "application/xml", &raw_b, &mut warnings).unwrap();

        let fp_a = canonical_ooxml_fingerprint(&part_a);
        let fp_b = canonical_ooxml_fingerprint(&part_b);
        assert_eq!(fp_a, fp_b);
        let hash_a = canonical_ooxml_hash(&part_a);
        assert_eq!(hash_a.len(), 64);
        assert_eq!(hash_a, canonical_ooxml_hash(&part_b));
    }

    #[test]
    fn canonical_tree_diff_prunes_shared_subtrees_and_reports_paragraph_text_reach() {
        let xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>First</w:t></w:r></w:p>
                <w:p><w:r><w:t>Second</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
        let mut warnings = WarningCollector::new(16);
        let prev = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            "application/xml",
            &raw,
            &mut warnings,
        )
        .unwrap();

        let same = canonical_tree_diff(&prev, &prev, DEFAULT_TREE_DIFF_BUDGET);
        assert!(same.equal);
        assert_eq!(same.visited, 1);

        let body = prev.root.children[0].as_element().unwrap();
        let p2 = body.children[1].as_element().unwrap();
        let r2 = p2.children[0].as_element().unwrap();
        let t2 = r2.children[0].as_element().unwrap();
        let updated_t = t2.with_children(vec![OoxmlNode::Text(Arc::new(OoxmlText {
            id: NodeId(9001),
            value: Box::from("Updated"),
        }))]);
        let updated_r = r2.with_children(vec![OoxmlNode::Element(updated_t)]);
        let updated_p2 = p2.with_children(vec![OoxmlNode::Element(updated_r)]);
        let updated_body = body.with_children(vec![
            body.children[0].clone(),
            OoxmlNode::Element(updated_p2),
        ]);
        let mut next = prev.clone();
        next.root = prev
            .root
            .with_children(vec![OoxmlNode::Element(updated_body)]);

        let diff = canonical_tree_diff(&prev, &next, DEFAULT_TREE_DIFF_BUDGET);
        assert!(!diff.equal);
        assert!(!diff.undecided);
        assert_eq!(diff.reach, TreeDiffReach::ParagraphText);
        assert_eq!(diff.paragraph_ids, vec![p2.id]);
        assert!(!diff.ids_preserved);
        // p1 subtree skipped in 1 visit!
        assert!(diff.visited < 12);

        // Budget exhaustion sets undecided = true cleanly.
        let budgeted = canonical_tree_diff(&prev, &next, 1);
        assert!(budgeted.undecided);
        assert!(!budgeted.equal);

        // Authored namespace_bindings divergence within an existing element marks undecided = true.
        let xml_ns = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>First</w:t></w:r></w:p>
                <w:p xmlns:w14="{W14_NS}"><w:r><w:t>Second</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let raw_ns = read_xml_bounded(xml_ns.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
        let next_ns = build_ooxml_part(
            PartId::new("word/document.xml").unwrap(),
            "application/xml",
            &raw_ns,
            &mut warnings,
        )
        .unwrap();
        let ns_diff = canonical_tree_diff(&prev, &next_ns, DEFAULT_TREE_DIFF_BUDGET);
        assert!(ns_diff.undecided);
    }
}
