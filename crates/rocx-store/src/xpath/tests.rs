use std::collections::BTreeMap;

use rocx_contracts::{PartId, ResourceLimits};

use super::{
    MAX_XPATH_BYTES, MAX_XPATH_STEPS, MAX_XPATH_VISITED_NODES, XPathError, XPathTarget,
    clone_xpath_item_in_part, evaluate_xpath_read, evaluate_xpath_targets, evaluate_xpath_write,
    normalize_store_item_id, parse_prefix_mappings, parse_xpath, remove_xpath_item_in_part,
    reorder_xpath_items_in_part, resolve_custom_xml_parts,
};
use crate::errors::WarningCollector;
use crate::opc::{CONTENT_TYPE_XML, REL_TYPE_CUSTOM_XML, REL_TYPE_CUSTOM_XML_PROPS, TargetMode};
use crate::package::OoxmlPackage;
use crate::package_edit::{add_relationship, ensure_part};
use crate::tree::build_ooxml_part;
use crate::xml::read_xml_bounded;

fn make_xml_part(name: &str, xml: &str) -> crate::tree::OoxmlPart {
    let part_id = PartId::new(name).expect("part id");
    let raw = read_xml_bounded(xml.as_bytes(), &ResourceLimits::DEFAULT).expect("parse xml");
    let mut wc = WarningCollector::new(ResourceLimits::DEFAULT.max_warnings);
    build_ooxml_part(part_id, CONTENT_TYPE_XML.to_owned(), &raw, &mut wc).expect("build xml part")
}

#[test]
fn xpath_parser_enforces_bounds_and_rejects_injection_constructs() {
    assert!(matches!(parse_xpath(""), Err(XPathError::InvalidSyntax(_))));
    assert!(matches!(
        parse_xpath(&format!("/{}", "a/".repeat(MAX_XPATH_BYTES))),
        Err(XPathError::BoundsExceeded(_))
    ));
    let too_many_steps = format!("/{}", vec!["a"; MAX_XPATH_STEPS + 1].join("/"));
    assert!(matches!(
        parse_xpath(&too_many_steps),
        Err(XPathError::BoundsExceeded(_))
    ));
    for bad in [
        "/root/../secret",
        "/root[0]",
        "/root[contains(., 'x')]",
        "/root|//other",
        "/root[@id='unclosed]",
    ] {
        assert!(parse_xpath(bad).is_err(), "expected error for `{bad}`");
    }
}

#[test]
fn xpath_eval_supports_prefixes_axes_predicates_and_writeback() {
    let xml = r#"<ns:root xmlns:ns="urn:example:data" xmlns:a="urn:example:attr">
            <ns:items>
                <ns:item a:code="A1"><ns:title>First</ns:title></ns:item>
                <ns:item a:code="B2"><ns:title>Second</ns:title></ns:item>
                <ns:item a:code="C3"><ns:title>Third</ns:title></ns:item>
            </ns:items>
        </ns:root>"#;
    let part = make_xml_part("customXml/item1.xml", xml);
    let prefixes = parse_prefix_mappings("xmlns:d='urn:example:data' xmlns:k=\"urn:example:attr\"")
        .expect("prefixes");

    let e1 = parse_xpath("/d:root/d:items/d:item[2]/d:title").expect("e1");
    assert_eq!(
        evaluate_xpath_read(&part, &e1, &prefixes, None)
            .unwrap()
            .as_deref(),
        Some("Second")
    );

    let e_last = parse_xpath("//d:item[last()]/d:title").expect("last");
    assert_eq!(
        evaluate_xpath_read(&part, &e_last, &prefixes, None)
            .unwrap()
            .as_deref(),
        Some("Third")
    );

    let e_attr_pred =
        parse_xpath("/d:root/d:items/d:item[@k:code='B2']/d:title").expect("attr pred");
    assert_eq!(
        evaluate_xpath_read(&part, &e_attr_pred, &prefixes, None)
            .unwrap()
            .as_deref(),
        Some("Second")
    );

    let e_attr = parse_xpath("/d:root/d:items/d:item[1]/@k:code").expect("attr");
    assert_eq!(
        evaluate_xpath_read(&part, &e_attr, &prefixes, None)
            .unwrap()
            .as_deref(),
        Some("A1")
    );

    let updated = evaluate_xpath_write(&part, &e1, &prefixes, "Updated Second", None)
        .unwrap()
        .expect("matched");
    assert_eq!(
        evaluate_xpath_read(&updated, &e1, &prefixes, None)
            .unwrap()
            .as_deref(),
        Some("Updated Second")
    );

    let updated_attr = evaluate_xpath_write(&updated, &e_attr, &prefixes, "Z9", None)
        .unwrap()
        .expect("matched attr");
    assert_eq!(
        evaluate_xpath_read(&updated_attr, &e_attr, &prefixes, None)
            .unwrap()
            .as_deref(),
        Some("Z9")
    );
}

#[test]
fn xpath_visit_cap_protects_against_dos() {
    let mut items = String::new();
    for i in 0..(MAX_XPATH_VISITED_NODES + 50) {
        items.push_str(&format!("<item>{i}</item>"));
    }
    let xml = format!("<root>{items}</root>");
    let part = make_xml_part("customXml/item1.xml", &xml);
    let expr = parse_xpath("//item").expect("parse");
    let err = evaluate_xpath_targets(&part, &expr, &BTreeMap::new(), None).unwrap_err();
    assert_eq!(err, XPathError::VisitLimitExceeded);
}

#[test]
fn custom_xml_store_item_id_resolution_and_item_ops() {
    let mut pkg = OoxmlPackage::new_blank();
    let item_xml =
        r#"<order><line><name>Widget</name></line><line><name>Gadget</name></line></order>"#;
    let props_xml = r#"<ds:datastoreItem ds:itemID="{11111111-2222-3333-4444-555555555555}" xmlns:ds="http://schemas.openxmlformats.org/officeDocument/2006/customXml"/>"#;
    let item_part = make_xml_part("customXml/item1.xml", item_xml);
    let props_part = make_xml_part("customXml/itemProps1.xml", props_xml);
    let main_id = pkg.main_part_id().clone();
    ensure_part(&mut pkg, item_part.clone()).unwrap();
    ensure_part(&mut pkg, props_part).unwrap();
    add_relationship(
        &mut pkg,
        Some(&main_id),
        REL_TYPE_CUSTOM_XML,
        "../customXml/item1.xml",
        TargetMode::Internal,
    )
    .unwrap();
    add_relationship(
        &mut pkg,
        Some(&PartId::new("customXml/item1.xml").unwrap()),
        REL_TYPE_CUSTOM_XML_PROPS,
        "itemProps1.xml",
        TargetMode::Internal,
    )
    .unwrap();

    assert_eq!(
        normalize_store_item_id("{{ABCDEF01-2345-6789-ABCD-EF0123456789}}"),
        "abcdef01-2345-6789-abcd-ef0123456789"
    );
    let resolved = resolve_custom_xml_parts(&pkg, Some("11111111-2222-3333-4444-555555555555"));
    assert_eq!(resolved, vec![PartId::new("customXml/item1.xml").unwrap()]);

    let expr = parse_xpath("/order/line").unwrap();
    let targets = evaluate_xpath_targets(&item_part, &expr, &BTreeMap::new(), None).unwrap();
    let paths: Vec<Vec<usize>> = targets
        .into_iter()
        .filter_map(|t| match t {
            XPathTarget::Element(p) => Some(p),
            XPathTarget::Attribute { .. } => None,
        })
        .collect();
    assert_eq!(paths.len(), 2);

    let cloned = clone_xpath_item_in_part(&item_part, &paths[0], 2).unwrap();
    let after_clone = evaluate_xpath_targets(&cloned, &expr, &BTreeMap::new(), None).unwrap();
    assert_eq!(after_clone.len(), 3);

    let reordered = reorder_xpath_items_in_part(&item_part, &paths, 0, 1)
        .unwrap()
        .unwrap();
    let name1 = parse_xpath("/order/line[1]/name").unwrap();
    assert_eq!(
        evaluate_xpath_read(&reordered, &name1, &BTreeMap::new(), None)
            .unwrap()
            .as_deref(),
        Some("Gadget")
    );

    let removed = remove_xpath_item_in_part(&reordered, &paths[0]).unwrap();
    assert_eq!(
        evaluate_xpath_targets(&removed, &expr, &BTreeMap::new(), None)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn xpath_descendant_axis_preserves_preorder_document_order() {
    let part = make_xml_part(
        "customXml/item1.xml",
        r#"<root><a><item>1</item></a><item>2</item></root>"#,
    );
    let first_expr = parse_xpath("//item[1]").unwrap();
    let last_expr = parse_xpath("//item[last()]").unwrap();
    let all_expr = parse_xpath("//item").unwrap();
    let prefixes = BTreeMap::new();

    assert_eq!(
        evaluate_xpath_read(&part, &first_expr, &prefixes, None).unwrap(),
        Some("1".to_owned())
    );
    assert_eq!(
        evaluate_xpath_read(&part, &last_expr, &prefixes, None).unwrap(),
        Some("2".to_owned())
    );
    assert_eq!(
        evaluate_xpath_targets(&part, &all_expr, &prefixes, None)
            .unwrap()
            .len(),
        2
    );
}
