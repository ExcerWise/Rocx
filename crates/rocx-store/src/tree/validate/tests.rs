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
