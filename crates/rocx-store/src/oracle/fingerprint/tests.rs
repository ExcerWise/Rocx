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
