use std::borrow::Cow;
use std::collections::BTreeMap;

use super::*;

#[test]
fn subslice_search_handles_empty_needle_oversized_needle_and_matches() {
    assert_eq!(find_subslice(b"abcabc", b""), None);
    assert_eq!(rfind_subslice(b"abcabc", b""), None);
    assert_eq!(find_subslice(b"", b""), None);
    assert_eq!(rfind_subslice(b"", b""), None);
    assert_eq!(find_subslice(b"ab", b"abc"), None);
    assert_eq!(rfind_subslice(b"ab", b"abc"), None);
    assert_eq!(find_subslice(b"abcabc", b"bc"), Some(1));
    assert_eq!(rfind_subslice(b"abcabc", b"bc"), Some(4));
    assert_eq!(find_subslice(b"abc", b"abc"), Some(0));
    assert_eq!(rfind_subslice(b"abc", b"abc"), Some(0));
}

#[test]
fn sniff_zip_mimetype_handles_valid_truncated_and_oversized_extra() {
    let mime = "application/vnd.oasis.opendocument.text";
    let mut header = vec![0u8; 30];
    header[0..4].copy_from_slice(b"PK\x03\x04");
    let len_bytes = (mime.len() as u32).to_le_bytes();
    header[18..22].copy_from_slice(&len_bytes);
    header[22..26].copy_from_slice(&len_bytes);
    header[26..28].copy_from_slice(&8u16.to_le_bytes());
    header.extend_from_slice(b"mimetype");
    header.extend_from_slice(mime.as_bytes());

    assert!(sniff_zip_mimetype(&header, mime));
    assert!(!sniff_zip_mimetype(&header, "application/epub+zip"));
    assert!(!sniff_zip_mimetype(&header[..10], mime));

    // Compressed entry-0 (method = 8) must fail.
    let mut compressed = header.clone();
    compressed[8..10].copy_from_slice(&8u16.to_le_bytes());
    assert!(!sniff_zip_mimetype(&compressed, mime));

    // Excess extra field length (> 1024) must fail cleanly without overflow.
    let mut huge_extra = header;
    huge_extra[28..30].copy_from_slice(&2048u16.to_le_bytes());
    assert!(!sniff_zip_mimetype(&huge_extra, mime));
}

#[test]
fn sanitize_xml_10_text_borrows_valid_and_replaces_invalid_controls() {
    let (clean, changed) = sanitize_xml_10_text("Hello\t\r\nWorld");
    assert!(!changed);
    assert!(matches!(clean, Cow::Borrowed(_)));
    assert_eq!(clean, "Hello\t\r\nWorld");

    let (fixed, changed) = sanitize_xml_10_text("A\u{0000}B\u{000B}C\u{FFFE}D");
    assert!(changed);
    assert_eq!(fixed, "A\u{FFFD}B\u{FFFD}C\u{FFFD}D");
}

#[test]
fn wml_flag_and_color_and_doc_rels_helpers_handle_edge_cases() {
    assert!(wml_flag_on(None));
    assert!(wml_flag_on(Some("1")));
    assert!(wml_flag_on(Some("true")));
    assert!(wml_flag_on(Some("TRUE")));
    assert!(wml_flag_on(Some("on")));
    assert!(!wml_flag_on(Some("0")));
    assert!(!wml_flag_on(Some(" false ")));
    assert!(!wml_flag_on(Some("FALSE")));
    assert!(!wml_flag_on(Some("False")));
    assert!(!wml_flag_on(Some("off")));
    assert!(!wml_flag_on(Some(" OFF ")));
    assert!(!wml_flag_on(Some("Off")));
}

#[test]
fn wml_color_space_preserve_and_doc_rels_helpers_handle_edge_cases() {
    assert_eq!(normalize_hex_rgb(" #a1b2c3 "), Some("A1B2C3".to_owned()));
    assert_eq!(normalize_hex_rgb("auto"), None);
    assert_eq!(highlight_name_to_hex(" DarkCyan "), Some("008080"));
    assert_eq!(highlight_name_to_hex("unknown"), None);

    assert!(needs_xml_space_preserve(" leading"));
    assert!(needs_xml_space_preserve("trailing "));
    assert!(needs_xml_space_preserve("a\tb"));
    assert!(!needs_xml_space_preserve("plain"));

    let mut exts = BTreeMap::new();
    exts.insert("png".to_owned(), "image/png");
    let ct = build_ooxml_content_types(&exts, true, true);
    assert!(ct.contains("footnotes.xml"));
    assert!(ct.contains("core.xml"));
    assert!(ct.contains("image/png"));

    let dynamic = vec![(
        "rId5".to_owned(),
        "http://example.invalid/rel",
        "https://example.com/\u{0000}ok".to_owned(),
        true,
    )];
    let stripped = build_ooxml_doc_rels(&dynamic, false, true).expect("strips invalid control");
    assert!(stripped.contains("https://example.com/ok"));
    assert!(build_ooxml_doc_rels(&dynamic, false, false).is_err());
}
