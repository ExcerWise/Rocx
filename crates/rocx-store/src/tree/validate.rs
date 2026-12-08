use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rocx_contracts::NodeId;

use crate::errors::{StoreError, TreeInvariantCode};
use crate::namespaces::{PrefixTag, XmlNamespace};
use crate::tree::classify::{
    DrawingParentContext, NamespaceScope, fld_char_attributes_valid, known_attributes_are_valid,
    note_kind_compatible, valid_known_kind, validate_drawing_node, validate_qname_attribute_values,
};
use crate::tree::node::{NodeKind, OoxmlElement, OoxmlNode, OoxmlPart};
use crate::xml_util::{is_valid_xml_text, is_xml_ncname};

fn tree_err(code: TreeInvariantCode, message: impl Into<String>) -> StoreError {
    StoreError::TreeInvariant {
        code,
        message: message.into(),
    }
}

fn validate_element_header(
    elem: &OoxmlElement,
    parent_scope: &NamespaceScope,
) -> Result<NamespaceScope, StoreError> {
    if !is_xml_ncname(&elem.local_name) {
        return Err(tree_err(
            TreeInvariantCode::InvalidChildKind,
            format!(
                "invalid element local_name `{}` on node {}",
                elem.local_name, elem.id
            ),
        ));
    }
    if elem.namespace == XmlNamespace::Xmlns || !is_valid_xml_text(elem.namespace.as_str()) {
        return Err(tree_err(
            TreeInvariantCode::InvalidChildKind,
            format!("invalid element namespace on node {}", elem.id),
        ));
    }

    let next_scope = parent_scope
        .push_bindings(elem.namespace_bindings())
        .map_err(|e| tree_err(TreeInvariantCode::InvalidChildKind, e.to_string()))?;

    let prefix = match elem.prefix_tag {
        PrefixTag::None => None,
        PrefixTag::Custom => {
            let custom = elem
                .meta
                .as_deref()
                .and_then(|m| m.custom_prefix.as_deref())
                .ok_or_else(|| {
                    tree_err(
                        TreeInvariantCode::InvalidChildKind,
                        format!(
                            "PrefixTag::Custom missing custom_prefix on node {}",
                            elem.id
                        ),
                    )
                })?;
            if !is_xml_ncname(custom) {
                return Err(tree_err(
                    TreeInvariantCode::InvalidChildKind,
                    format!("invalid custom prefix `{custom}` on node {}", elem.id),
                ));
            }
            Some(custom)
        }
        tag => tag.as_str(),
    };

    let resolved = next_scope.resolve_element_prefix(prefix).ok_or_else(|| {
        tree_err(
            TreeInvariantCode::InvalidChildKind,
            format!(
                "undeclared prefix `{}` on node {}",
                prefix.unwrap_or(""),
                elem.id
            ),
        )
    })?;
    if *resolved != elem.namespace {
        return Err(tree_err(
            TreeInvariantCode::InvalidChildKind,
            format!("element namespace mismatch on node {}", elem.id),
        ));
    }
    Ok(next_scope)
}

fn validate_element_attributes(
    elem: &OoxmlElement,
    scope: &NamespaceScope,
) -> Result<(), StoreError> {
    let mut seen: Option<HashSet<(&XmlNamespace, &str)>> = if elem.attributes.len() > 1 {
        Some(HashSet::with_capacity(elem.attributes.len()))
    } else {
        None
    };

    for attr in &elem.attributes {
        if !is_xml_ncname(&attr.local_name) {
            return Err(tree_err(
                TreeInvariantCode::InvalidChildKind,
                format!(
                    "invalid attribute local_name `{}` on node {}",
                    attr.local_name, elem.id
                ),
            ));
        }
        if attr.namespace == XmlNamespace::Xmlns || !is_valid_xml_text(attr.namespace.as_str()) {
            return Err(tree_err(
                TreeInvariantCode::InvalidChildKind,
                format!("invalid attribute namespace on node {}", elem.id),
            ));
        }
        if !is_valid_xml_text(&attr.value) {
            return Err(tree_err(
                TreeInvariantCode::CorruptTextOffset,
                format!(
                    "invalid XML 1.0 text in attribute `{}` on node {}",
                    attr.local_name, elem.id
                ),
            ));
        }
        if let Some(p) = attr.prefix.as_deref()
            && !is_xml_ncname(p)
        {
            return Err(tree_err(
                TreeInvariantCode::InvalidChildKind,
                format!("invalid attribute prefix `{p}` on node {}", elem.id),
            ));
        }
        let resolved = scope
            .resolve_attr_prefix(attr.prefix.as_deref())
            .ok_or_else(|| {
                tree_err(
                    TreeInvariantCode::InvalidChildKind,
                    format!("undeclared attribute prefix on node {}", elem.id),
                )
            })?;
        if *resolved != attr.namespace {
            return Err(tree_err(
                TreeInvariantCode::InvalidChildKind,
                format!(
                    "attribute `{}` namespace mismatch on node {}",
                    attr.local_name, elem.id
                ),
            ));
        }
        if let Some(set) = seen.as_mut()
            && !set.insert((&attr.namespace, attr.local_name.as_ref()))
        {
            return Err(tree_err(
                TreeInvariantCode::InvalidChildKind,
                format!(
                    "duplicate expanded attribute `{}` on node {}",
                    attr.local_name, elem.id
                ),
            ));
        }
    }

    validate_qname_attribute_values(&elem.attributes, scope, &elem.namespace, &elem.local_name)
        .map_err(|e| tree_err(TreeInvariantCode::InvalidChildKind, e.to_string()))
}

fn validate_typed_invariants(
    elem: &OoxmlElement,
    parent: Option<&DrawingParentContext>,
) -> Result<(), StoreError> {
    if elem.kind == NodeKind::Generic {
        return Ok(());
    }
    if !elem
        .kind
        .matches_element_name(&elem.namespace, &elem.local_name)
    {
        return Err(tree_err(
            TreeInvariantCode::InvalidChildKind,
            format!(
                "typed node {} ({:?}) has mismatched XML name {}:{}",
                elem.id, elem.kind, elem.namespace, elem.local_name
            ),
        ));
    }
    if !known_attributes_are_valid(elem.kind, &elem.attributes) {
        return Err(tree_err(
            TreeInvariantCode::InvalidChildKind,
            format!(
                "invalid typed attribute on node {} ({:?})",
                elem.id, elem.kind
            ),
        ));
    }
    if elem.kind.is_drawing_kind() {
        if !validate_drawing_node(
            elem.kind,
            &elem.local_name,
            &elem.attributes,
            &elem.children,
            parent,
        ) {
            return Err(tree_err(
                TreeInvariantCode::InvalidParentKind,
                format!(
                    "drawing invariant violated on node {} ({:?})",
                    elem.id, elem.kind
                ),
            ));
        }
        return Ok(());
    }

    if !valid_known_kind(elem.kind, &elem.children)
        || !note_kind_compatible(elem.kind, &elem.local_name, &elem.attributes)
        || (elem.kind == NodeKind::FldChar && !fld_char_attributes_valid(&elem.attributes))
    {
        return Err(tree_err(
            TreeInvariantCode::InvalidChildKind,
            format!(
                "typed node invariant violated on node {} ({:?})",
                elem.id, elem.kind
            ),
        ));
    }
    Ok(())
}

struct DeltaValidator<'a> {
    touched_ids: HashSet<NodeId>,
    reused_ptrs: HashSet<usize>,
    reused_subtrees: Vec<&'a OoxmlNode>,
}

impl<'a> DeltaValidator<'a> {
    fn new() -> Self {
        Self {
            touched_ids: HashSet::new(),
            reused_ptrs: HashSet::new(),
            reused_subtrees: Vec::new(),
        }
    }

    fn try_prune(
        &mut self,
        node: &'a OoxmlNode,
        prior_node: Option<&OoxmlNode>,
        prior_context: bool,
    ) -> Result<bool, StoreError> {
        if !prior_context {
            return Ok(false);
        }
        let Some(prev_n) = prior_node else {
            return Ok(false);
        };
        let ptr = match (prev_n, node) {
            (OoxmlNode::Element(a), OoxmlNode::Element(b)) if Arc::ptr_eq(a, b) => {
                Arc::as_ptr(b) as usize
            }
            (OoxmlNode::Text(a), OoxmlNode::Text(b)) if Arc::ptr_eq(a, b) => {
                Arc::as_ptr(b) as usize
            }
            _ => return Ok(false),
        };
        if !self.reused_ptrs.insert(ptr) {
            return Err(tree_err(
                TreeInvariantCode::DuplicateNodeId,
                format!("duplicate Arc-shared subtree for NodeId {}", node.id()),
            ));
        }
        self.reused_subtrees.push(node);
        Ok(true)
    }

    fn walk(
        &mut self,
        node: &'a OoxmlNode,
        scope: &NamespaceScope,
        prior_node: Option<&OoxmlNode>,
        prior_context: bool,
        parent: Option<&DrawingParentContext>,
    ) -> Result<(), StoreError> {
        if self.try_prune(node, prior_node, prior_context)? {
            return Ok(());
        }

        let id = node.id();
        if id == NodeId(0) {
            return Err(tree_err(
                TreeInvariantCode::OrphanNode,
                "node has invalid zero NodeId",
            ));
        }
        if !self.touched_ids.insert(id) {
            return Err(tree_err(
                TreeInvariantCode::DuplicateNodeId,
                format!("duplicate NodeId {id}"),
            ));
        }

        match node {
            OoxmlNode::Text(text) => {
                if !is_valid_xml_text(&text.value) {
                    return Err(tree_err(
                        TreeInvariantCode::CorruptTextOffset,
                        format!("invalid XML 1.0 text in node {id}"),
                    ));
                }
                Ok(())
            }
            OoxmlNode::Element(elem) => self.walk_element(
                elem,
                scope,
                prior_node.and_then(OoxmlNode::as_element).map(Arc::as_ref),
                prior_context,
                parent,
            ),
        }
    }

    fn walk_element(
        &mut self,
        elem: &'a OoxmlElement,
        scope: &NamespaceScope,
        prior_elem: Option<&OoxmlElement>,
        prior_context: bool,
        parent: Option<&DrawingParentContext>,
    ) -> Result<(), StoreError> {
        let next_scope = validate_element_header(elem, scope)?;
        validate_element_attributes(elem, &next_scope)?;
        validate_typed_invariants(elem, parent)?;

        let child_context =
            prior_context && prior_elem.is_some_and(|prev_e| prev_e.same_namespace_bindings(elem));
        let prior_children: Option<HashMap<NodeId, &OoxmlNode>> = if child_context {
            prior_elem.map(|prev_e| {
                let mut map = HashMap::with_capacity(prev_e.children.len());
                for child in &prev_e.children {
                    map.entry(child.id()).or_insert(child);
                }
                map
            })
        } else {
            None
        };

        let child_parent = DrawingParentContext {
            wml_local_name: (elem.namespace == XmlNamespace::Wml)
                .then(|| Arc::clone(&elem.local_name)),
            kind: elem.kind,
            attributes: elem.attributes.clone(),
        };

        for child in &elem.children {
            let matched_prior = prior_children
                .as_ref()
                .and_then(|map| map.get(&child.id()).copied());
            self.walk(
                child,
                &next_scope,
                matched_prior,
                child_context,
                Some(&child_parent),
            )?;
        }
        Ok(())
    }

    fn verify_reused_disjoint(&self) -> Result<(), StoreError> {
        if self.touched_ids.is_empty() || self.reused_subtrees.is_empty() {
            return Ok(());
        }
        for root in &self.reused_subtrees {
            check_reused_ids_disjoint(root, &self.touched_ids)?;
        }
        Ok(())
    }
}

fn check_reused_ids_disjoint(
    node: &OoxmlNode,
    touched: &HashSet<NodeId>,
) -> Result<(), StoreError> {
    let id = node.id();
    if id == NodeId(0) {
        return Err(tree_err(
            TreeInvariantCode::OrphanNode,
            "reused node has invalid zero NodeId",
        ));
    }
    if touched.contains(&id) {
        return Err(tree_err(
            TreeInvariantCode::DuplicateNodeId,
            format!("duplicate NodeId {id} across mutated and shared subtrees"),
        ));
    }
    if let OoxmlNode::Element(elem) = node {
        for child in &elem.children {
            check_reused_ids_disjoint(child, touched)?;
        }
    }
    Ok(())
}

/// Validates every node identity, XML name/namespace/QName, and typed invariant in `part`.
pub fn validate_part(part: &OoxmlPart) -> Result<(), StoreError> {
    let root_node = OoxmlNode::Element(Arc::clone(&part.root));
    let mut validator = DeltaValidator::new();
    let scope = NamespaceScope::root();
    validator.walk(&root_node, &scope, None, false, None)
}

/// Validates `next` against previously-validated `prev`, pruning `Arc::ptr_eq` subtrees under
/// identical namespace scope while enforcing global [`NodeId`] uniqueness across touched and
/// reused sets.
pub fn validate_part_delta(prev: &OoxmlPart, next: &OoxmlPart) -> Result<(), StoreError> {
    let prev_root = OoxmlNode::Element(Arc::clone(&prev.root));
    let next_root = OoxmlNode::Element(Arc::clone(&next.root));
    let mut validator = DeltaValidator::new();
    let scope = NamespaceScope::root();
    validator.walk(&next_root, &scope, Some(&prev_root), true, None)?;
    validator.verify_reused_disjoint()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rocx_contracts::{NodeId, PartId, ResourceLimits};

    use super::{validate_part, validate_part_delta};
    use crate::errors::{StoreError, TreeInvariantCode, WarningCollector};
    use crate::namespaces::{PrefixTag, WML_NS, XmlNamespace};
    use crate::tree::classify::build_ooxml_part;
    use crate::tree::index::PartIndex;
    use crate::tree::node::{NodeKind, OoxmlElement, OoxmlNode};
    use crate::xml::read_xml_bounded;

    #[test]
    fn delta_validation_prunes_shared_subtrees_and_index_tracks_locations() {
        let xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>First</w:t></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="2000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p><w:r><w:t>Last</w:t></w:r></w:p>
            </w:body></w:document>"#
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
        validate_part(&part).expect("initial valid");

        let index = PartIndex::build(&part);
        let body = part.root.children[0].as_element().expect("body");
        let tbl = body.children[1].as_element().expect("tbl");
        let tr = tbl.children[1].as_element().expect("tr");
        let tc = tr.children[0].as_element().expect("tc");
        let cell_p = tc.children[0].as_element().expect("cell p");
        let loc = index.location(cell_p.id).expect("cell p indexed");
        assert_eq!(loc.parent, Some(tc.id));
        assert_eq!(loc.child_index, 0);
        assert_eq!(loc.story_root, body.id);

        // Valid replacement of first paragraph with a fresh NodeId succeeds.
        let mut valid_children = body.children.to_vec();
        let fresh_p = body.children[0]
            .as_element()
            .unwrap()
            .with_id(NodeId(99_999));
        valid_children[0] = OoxmlNode::Element(fresh_p);
        let mut valid_next = part.clone();
        valid_next.root = part
            .root
            .with_children(vec![OoxmlNode::Element(body.with_children(valid_children))]);
        validate_part_delta(&part, &valid_next).expect("valid delta");

        // Replacing first paragraph with a duplicate NodeId from untouched subtree fails.
        let mut body_children = body.children.to_vec();
        let mutated_p = body.children[0].as_element().unwrap().with_id(cell_p.id);
        body_children[0] = OoxmlNode::Element(mutated_p);
        let mut next = part.clone();
        next.root = part
            .root
            .with_children(vec![OoxmlNode::Element(body.with_children(body_children))]);
        assert!(matches!(
            validate_part_delta(&part, &next),
            Err(StoreError::TreeInvariant {
                code: TreeInvariantCode::DuplicateNodeId,
                ..
            })
        ));

        // Prove Arc::ptr_eq pruning skips re-validating shared subtrees by placing an invalid
        // leaf inside an untouched Paragraph subtree shared via Arc between prev and next.
        let bogus_tab = Arc::new(OoxmlElement {
            id: NodeId(502),
            kind: NodeKind::Tab,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from("notATab"),
            meta: None,
            attributes: Box::new([]),
            children: Box::new([]),
        });
        let bogus_run = Arc::new(OoxmlElement {
            id: NodeId(501),
            kind: NodeKind::Run,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from("r"),
            meta: None,
            attributes: Box::new([]),
            children: Box::new([OoxmlNode::Element(bogus_tab)]),
        });
        let bogus_shared = Arc::new(OoxmlElement {
            id: NodeId(500),
            kind: NodeKind::Paragraph,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from("p"),
            meta: None,
            attributes: Box::new([]),
            children: Box::new([OoxmlNode::Element(bogus_run)]),
        });
        let mut shared_children = body.children.to_vec();
        shared_children.push(OoxmlNode::Element(bogus_shared));
        let mut prev_with_shared = part.clone();
        prev_with_shared.root = part.root.with_children(vec![OoxmlNode::Element(
            body.with_children(shared_children.clone()),
        )]);
        shared_children[0] = OoxmlNode::Element(
            body.children[0]
                .as_element()
                .unwrap()
                .with_id(NodeId(99_998)),
        );
        let mut next_with_shared = part.clone();
        next_with_shared.root = part.root.with_children(vec![OoxmlNode::Element(
            body.with_children(shared_children),
        )]);
        assert!(validate_part(&prev_with_shared).is_err());
        validate_part_delta(&prev_with_shared, &next_with_shared)
            .expect("delta prunes shared Arc subtree");

        // Changing namespace_bindings on an ancestor disables pruning so reused child subtrees
        // are re-validated under the updated namespace scope.
        use crate::tree::node::ElementMeta;
        use crate::xml::NamespaceBinding;
        let broken_body = Arc::new(OoxmlElement {
            id: body.id,
            kind: body.kind,
            prefix_tag: body.prefix_tag,
            namespace: body.namespace.clone(),
            local_name: Arc::clone(&body.local_name),
            meta: ElementMeta::from_parts(
                None,
                Arc::from(vec![NamespaceBinding {
                    prefix: "w".to_owned(),
                    namespace: XmlNamespace::from_uri("urn:wrong-wml"),
                }]),
            ),
            attributes: body.attributes.clone(),
            children: body.children.clone(),
        });
        let mut ns_changed = part.clone();
        ns_changed.root = part
            .root
            .with_children(vec![OoxmlNode::Element(broken_body)]);
        assert!(validate_part_delta(&part, &ns_changed).is_err());
    }
}
