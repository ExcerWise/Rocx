use std::borrow::Cow;

use super::{
    escape_xml, escape_xml_attr, is_valid_xml_text, is_xml_ncname, parse_f64_bytes,
    parse_i32_bytes, parse_i64_bytes,
};

#[test]
fn validates_and_escapes_xml_text_and_parses_simd_numbers() {
    assert!(is_valid_xml_text("Hello\t\n\r world 😀"));
    assert!(!is_valid_xml_text("bad\x00char"));
    assert!(!is_valid_xml_text("bad\u{FFFE}char"));
    assert_eq!(
        escape_xml("a&b<c>\"'\r").unwrap(),
        "a&amp;b&lt;c&gt;&quot;&apos;&#xD;"
    );
    assert_eq!(escape_xml_attr("a\nb\tc").unwrap(), "a&#xA;b&#x9;c");
    assert!(escape_xml("a\x07b").is_err());
    assert_eq!(parse_i32_bytes(b"-1440"), Some(-1440));
    assert_eq!(parse_i64_bytes(b"914400"), Some(914_400));
    assert_eq!(parse_f64_bytes(b"12.5"), Some(12.5));
    assert_eq!(parse_f64_bytes(b"NaN"), None);
}

#[test]
fn validates_ncname_borrow_fast_path_and_edge_numbers() {
    assert!(!is_valid_xml_text("bad\u{FFFF}char"));
    assert!(matches!(escape_xml("plain text\n\t"), Ok(Cow::Borrowed(_))));
    assert!(escape_xml_attr("a\x00b").is_err());

    assert_eq!(parse_i32_bytes(b"+42"), Some(42));
    assert_eq!(parse_i32_bytes(b"00042"), Some(42));
    assert_eq!(parse_i32_bytes(b"-2147483648"), Some(i32::MIN));
    assert_eq!(parse_i32_bytes(b"2147483647"), Some(i32::MAX));
    assert_eq!(parse_i32_bytes(b"2147483648"), None);
    assert_eq!(parse_i32_bytes(b""), None);
    assert_eq!(parse_i32_bytes(b"12x"), None);
    assert_eq!(parse_f64_bytes(b".5"), Some(0.5));
    assert_eq!(parse_f64_bytes(b"1."), Some(1.0));
    assert_eq!(parse_f64_bytes(b"1e-5"), Some(1e-5));
    assert_eq!(parse_f64_bytes(b"inf"), None);
    assert_eq!(parse_f64_bytes(b"-infinity"), None);
    assert_eq!(parse_f64_bytes(b"12.5px"), None);

    assert!(is_xml_ncname("body"));
    assert!(is_xml_ncname("_rels"));
    assert!(is_xml_ncname("p_1-a.b"));
    assert!(!is_xml_ncname("w:body"));
    assert!(!is_xml_ncname("1abc"));
    assert!(!is_xml_ncname("-abc"));
    assert!(!is_xml_ncname(""));
}
