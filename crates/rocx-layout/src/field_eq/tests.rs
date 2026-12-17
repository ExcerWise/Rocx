use rocx_contracts::NodeId;

use super::{eq_nodes_to_omml_element, eq_nodes_to_plain_text, parse_eq_field};
use crate::limits::MAX_FIELD_EXPANSION_DEPTH;

#[test]
fn parse_and_lower_eq_switches_to_omml_and_text() {
    let nodes = parse_eq_field("\\f(a+1,b) + \\r(3,x) + \\s\\up2(n) + \\b\\bc\\{(y)").expect("eq");
    let plain = eq_nodes_to_plain_text(&nodes);
    assert!(plain.contains("(a+1/b)"));
    assert!(plain.contains("√("));
    assert!(plain.contains("^n"));

    let omml = eq_nodes_to_omml_element(&nodes, NodeId(100));
    assert_eq!(omml.local_name.as_ref(), "oMath");
    assert!(!omml.children.is_empty());

    let integral = parse_eq_field("\\i\\su(i=1,n,x_i)").expect("integral");
    let omml_int = eq_nodes_to_omml_element(&integral, NodeId(200));
    assert_eq!(omml_int.local_name.as_ref(), "oMath");

    let mat = parse_eq_field("\\a\\co2(1,2,3,4)").expect("array");
    let mat_txt = eq_nodes_to_plain_text(&mat);
    assert!(mat_txt.contains("1"));
    assert!(mat_txt.contains("4"));

    let over = parse_eq_field("\\o(a,^) \\d\\fo4()").expect("overstrike+displace");
    let omml_over = eq_nodes_to_omml_element(&over, NodeId(300));
    assert!(!omml_over.children.is_empty());
}

#[test]
fn eq_parser_enforces_depth_limit() {
    let mut deeply = "x".to_owned();
    for _ in 0..=MAX_FIELD_EXPANSION_DEPTH + 2 {
        deeply = format!("\\f({deeply},2)");
    }
    assert!(parse_eq_field(&deeply).is_none());
}
