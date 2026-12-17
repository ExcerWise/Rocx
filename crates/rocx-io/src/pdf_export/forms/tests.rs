use super::{encode_pdf_text_string, strip_top_level_dict_key, trim_dict_delimiters};

#[test]
fn strip_top_level_dict_key_preserves_siblings_and_nested_values() {
    let raw =
        b"<< /Type /Page /Parent 2 0 R /Annots [ 10 0 R << /A (x\\)y) >> ] /Contents 5 0 R >>";
    let inner = trim_dict_delimiters(raw);
    let stripped = strip_top_level_dict_key(inner, b"Annots");
    let s = std::str::from_utf8(&stripped).unwrap();
    assert!(s.contains("/Type /Page"));
    assert!(s.contains("/Parent 2 0 R"));
    assert!(s.contains("/Contents 5 0 R"));
    assert!(!s.contains("/Annots"));
}

#[test]
fn encode_pdf_text_string_escapes_ascii_and_utf16be_unicode() {
    assert_eq!(encode_pdf_text_string("a(b)\\c"), "(a\\(b\\)\\\\c)");
    let uni = encode_pdf_text_string("☒ Café");
    assert!(uni.starts_with("<FEFF"));
    assert!(uni.ends_with('>'));
}
