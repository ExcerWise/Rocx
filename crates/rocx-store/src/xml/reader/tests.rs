use rocx_contracts::{EngineError, ResourceLimits};

use super::{RawXmlNode, read_xml_bounded};
use crate::errors::StoreError;
use crate::namespaces::{WML_NS, XmlNamespace};

fn encode_utf16le_with_bom(s: &str) -> Vec<u8> {
    let mut out = vec![0xFF, 0xFE];
    for unit in s.encode_utf16() {
        out.extend_from_slice(&unit.to_le_bytes());
    }
    out
}

fn encode_utf16be_with_bom(s: &str) -> Vec<u8> {
    let mut out = vec![0xFE, 0xFF];
    for unit in s.encode_utf16() {
        out.extend_from_slice(&unit.to_be_bytes());
    }
    out
}

#[test]
fn xml_reader_rejects_dtd_entities_depth_node_budget_and_supports_utf16() {
    let limits = ResourceLimits::DEFAULT;

    assert!(matches!(
        read_xml_bounded(b"<!DOCTYPE x [<!ELEMENT x ANY>]><x/>", &limits),
        Err(StoreError::DtdForbidden)
    ));
    assert!(matches!(
        read_xml_bounded(b"<!ENTITY a \"x\"><x/>", &limits),
        Err(StoreError::EntityForbidden)
    ));
    assert!(matches!(
        read_xml_bounded(b"<x>&lol;</x>", &limits),
        Err(StoreError::EntityForbidden)
    ));
    assert!(matches!(
        read_xml_bounded(b"<x a=\"&lol;\"/>", &limits),
        Err(StoreError::EntityForbidden)
    ));
    assert!(matches!(
        read_xml_bounded(&encode_utf16le_with_bom("<!ENTITY a \"x\"><x/>"), &limits),
        Err(StoreError::EntityForbidden)
    ));

    let mut deep = String::new();
    for _ in 0..260 {
        deep.push_str("<a>");
    }
    for _ in 0..260 {
        deep.push_str("</a>");
    }
    assert!(matches!(
        read_xml_bounded(deep.as_bytes(), &limits),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));

    let utf16_le = encode_utf16le_with_bom(&format!(
        "<?xml version=\"1.0\" encoding=\"utf-16\" standalone=\"yes\"?><w:document xmlns:w=\"{WML_NS}\"/>"
    ));
    let root_le = read_xml_bounded(&utf16_le, &limits).expect("UTF-16LE XML parses cleanly");
    assert_eq!(root_le.local_name.as_ref(), "document");
    assert_eq!(root_le.namespace, XmlNamespace::Wml);

    let utf16_be = encode_utf16be_with_bom(&format!(
        "<?xml version=\"1.0\" encoding=\"utf-16\" standalone=\"yes\"?><w:document xmlns:w=\"{WML_NS}\"/>"
    ));
    let root_be = read_xml_bounded(&utf16_be, &limits).expect("UTF-16BE XML parses cleanly");
    assert_eq!(root_be.local_name.as_ref(), "document");
    assert_eq!(root_be.namespace, XmlNamespace::Wml);

    let dup_expanded = b"<root xmlns:a=\"urn:same\" xmlns:b=\"urn:same\" a:x=\"1\" b:x=\"2\"/>";
    assert!(matches!(
        read_xml_bounded(dup_expanded, &limits),
        Err(StoreError::Xml(_))
    ));
    let dup_xmlns = b"<root xmlns:a=\"urn:1\" xmlns:a=\"urn:2\"/>";
    assert!(matches!(
        read_xml_bounded(dup_xmlns, &limits),
        Err(StoreError::Xml(_))
    ));
}

#[test]
fn xml_reader_rejects_empty_xmlns_prefix_and_single_tag_attribute_memory_blowup() {
    let limits = ResourceLimits::DEFAULT;
    assert!(matches!(
        read_xml_bounded(b"<root xmlns:=\"urn:evil\"/>", &limits),
        Err(StoreError::Xml(_))
    ));
    assert!(matches!(
        read_xml_bounded(b"<root xmlns=\"urn:1\" xmlns:=\"urn:2\"/>", &limits),
        Err(StoreError::Xml(_))
    ));
    assert!(matches!(
        read_xml_bounded(b"<root xmlns:a=\"\"/>", &limits),
        Err(StoreError::Xml(_))
    ));

    let mut many_attrs = String::from("<root");
    for i in 0..40 {
        many_attrs.push_str(&format!(" a{i}=\"1\""));
    }
    many_attrs.push_str("/>");
    let tiny_mem = ResourceLimits {
        max_memory_bytes: 2048,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        read_xml_bounded(many_attrs.as_bytes(), &tiny_mem),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));
}

#[test]
fn xml_reader_coalesces_text_validates_chars_and_enforces_node_and_char_budgets() {
    let xml = b"<p a=\"1 &amp; &#x41;\">hi &lt;world&gt;<![CDATA[ !]]>&#65;</p>";
    let root = read_xml_bounded(xml, &ResourceLimits::DEFAULT).expect("valid xml");
    assert_eq!(root.attributes[0].value.as_ref(), "1 & A");
    assert_eq!(root.children.len(), 1);
    assert_eq!(
        root.children[0],
        RawXmlNode::Text("hi <world> !A".to_owned().into_boxed_str())
    );

    assert!(matches!(
        read_xml_bounded(b"<p>&#x1;</p>", &ResourceLimits::DEFAULT),
        Err(StoreError::InvalidXmlText(_))
    ));
    assert!(matches!(
        read_xml_bounded(b"<p a=\"&#xFFFE;\"/>", &ResourceLimits::DEFAULT),
        Err(StoreError::InvalidXmlText(_))
    ));
    assert!(matches!(
        read_xml_bounded(b"<u:p/>", &ResourceLimits::DEFAULT),
        Err(StoreError::Xml(_))
    ));
    assert!(matches!(
        read_xml_bounded(b"<a/><b/>", &ResourceLimits::DEFAULT),
        Err(StoreError::Xml(_))
    ));
    assert!(matches!(
        read_xml_bounded(b"   ", &ResourceLimits::DEFAULT),
        Err(StoreError::Xml(_))
    ));
    assert!(matches!(
        read_xml_bounded(b"<a>", &ResourceLimits::DEFAULT),
        Err(StoreError::Xml(_))
    ));

    let node_cap = ResourceLimits {
        max_xml_nodes: 2,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        read_xml_bounded(b"<a><b/><c/></a>", &node_cap),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));

    let char_cap = ResourceLimits {
        max_text_chars: 3,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        read_xml_bounded(b"<a>abcd</a>", &char_cap),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));
}
