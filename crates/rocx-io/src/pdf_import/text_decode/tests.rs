use super::{
    SingleByteEncoding, ToUnicodeMap, agl_glyph_to_unicode, infer_style_from_font_name,
    normalize_font_family,
};

#[test]
fn agl_table_is_strictly_sorted() {
    for pair in super::AGL_TABLE.windows(2) {
        assert!(
            pair[0].0 < pair[1].0,
            "AGL_TABLE out of order: {} vs {}",
            pair[0].0,
            pair[1].0
        );
    }
}

#[test]
fn parses_tounicode_bfchar_and_bfrange_with_ligatures_and_bounds() {
    let cmap_bytes = br#"
/CIDInit /ProcSet findresource begin
12 dict begin
begincmap
1 begincodespacerange
<0000> <FFFF>
endcodespacerange
2 beginbfchar
<0003> <0041>
<0004> <00660069>
endbfchar
2 beginbfrange
<0010> <0012> <0042>
<0020> <0021> [<00E9> <D83DDE00>]
endbfrange
1 beginbfrange
<1000> <FFFFFFFF> <0020>
endbfrange
endcmap
"#;
    let map = ToUnicodeMap::parse(cmap_bytes);
    assert_eq!(map.code_bytes(), Some(2));
    assert_eq!(map.lookup(0x0003), Some("A"));
    assert_eq!(map.lookup(0x0004), Some("fi"));
    assert_eq!(map.lookup(0x0010), Some("B"));
    assert_eq!(map.lookup(0x0011), Some("C"));
    assert_eq!(map.lookup(0x0012), Some("D"));
    assert_eq!(map.lookup(0x0020), Some("é"));
    assert_eq!(map.lookup(0x0021), Some("😀"));
    assert_eq!(map.lookup(0x1000), Some(" "));
    assert_eq!(map.lookup(0xFFFF_FFFF), None);

    // Variable-width codespacerange (1-byte ASCII + 2-byte CJK/multi-byte).
    let mixed_cmap = br#"
begincmap
2 begincodespacerange
<00> <7F>
<8140> <9FFC>
endcodespacerange
2 beginbfchar
<41> <0041>
<82A0> <3042>
endbfchar
endcmap
"#;
    let mixed_map = ToUnicodeMap::parse(mixed_cmap);
    let decoder = super::PdfFontDecoder {
        meta: super::PdfFontMeta::default(),
        is_type0: true,
        to_unicode: Some(mixed_map),
        encoding_codespaces: Vec::new(),
        base_encoding: SingleByteEncoding::WinAnsi,
        differences: std::collections::BTreeMap::new(),
    };
    let raw = b"\x41\x82\xA0\x41";
    let (c0, l0) = decoder.read_code(raw, 0).expect("first 1-byte code");
    assert_eq!((c0, l0), (0x41, 1));
    assert_eq!(decoder.decode_code(c0).as_deref(), Some("A"));
    let (c1, l1) = decoder.read_code(raw, l0).expect("second 2-byte code");
    assert_eq!((c1, l1), (0x82A0, 2));
    assert_eq!(decoder.decode_code(c1).as_deref(), Some("あ"));
    let (c2, l2) = decoder.read_code(raw, l0 + l1).expect("third 1-byte code");
    assert_eq!((c2, l2), (0x41, 1));
}

#[test]
fn tokenize_cmap_consumes_dictionary_delimiters_and_stray_closing_brackets() {
    assert_eq!(
        super::tokenize_cmap(b"<< /Registry (Adobe) >> <0041> > end"),
        [
            b"<<".to_vec(),
            b"/Registry".to_vec(),
            b"(Adobe)".to_vec(),
            b">>".to_vec(),
            b"<0041>".to_vec(),
            b">".to_vec(),
            b"end".to_vec(),
        ]
    );
    assert_eq!(super::tokenize_cmap(b">"), [b">".to_vec()]);
    assert_eq!(
        super::tokenize_cmap(b">>>"),
        [b">>".to_vec(), b">".to_vec()]
    );
    assert_eq!(super::tokenize_cmap(b"<<"), [b"<<".to_vec()]);
    assert_eq!(super::tokenize_cmap(b"<00"), [b"<00".to_vec()]);
    assert!(super::tokenize_cmap(b"").is_empty());
    assert!(
        super::tokenize_cmap(b"word>")
            .iter()
            .all(|token| !token.is_empty())
    );
}

#[test]
fn parses_tounicode_with_cid_system_info_dictionary() {
    // Standard CMap header shape that previously never terminated (testdata 000816.pdf).
    let cmap_bytes = br#"
/CIDInit /ProcSet findresource begin
12 dict begin
begincmap
/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def
/CMapName /Adobe-Identity-UCS def
1 begincodespacerange
<00> <FF>
endcodespacerange
1 beginbfchar
<41> <0041>
endbfchar
endcmap
"#;
    let map = ToUnicodeMap::parse(cmap_bytes);

    assert_eq!(map.code_bytes(), Some(1));
    assert_eq!(map.lookup(0x41), Some("A"));
}

#[test]
fn decodes_encodings_agl_and_font_names() {
    assert_eq!(SingleByteEncoding::WinAnsi.decode(0x80), Some('€'));
    assert_eq!(SingleByteEncoding::WinAnsi.decode(0xE9), Some('é'));
    assert_eq!(SingleByteEncoding::MacRoman.decode(0x8E), Some('é'));
    assert_eq!(SingleByteEncoding::Standard.decode(0xAE), Some('ﬁ'));

    assert_eq!(agl_glyph_to_unicode("fi").as_deref(), Some("ﬁ"));
    assert_eq!(agl_glyph_to_unicode("f_i.liga").as_deref(), Some("fi"));
    assert_eq!(agl_glyph_to_unicode("uni00E9").as_deref(), Some("é"));
    assert_eq!(agl_glyph_to_unicode("u1F600").as_deref(), Some("😀"));

    assert_eq!(normalize_font_family("ABCDEF+Carlito"), "Carlito");
    assert_eq!(normalize_font_family("XYZABC+Carlito-Bold"), "Carlito");
    assert_eq!(
        normalize_font_family("TimesNewRomanPS-BoldItalicMT"),
        "Times New Roman"
    );
    assert_eq!(
        normalize_font_family("*Microsoft Sans Serif-8537-Identity-H"),
        "Microsoft Sans Serif"
    );
    assert_eq!(
        normalize_font_family("*Times New Roman-Bold-5337-Identity-H"),
        "Times New Roman"
    );
    assert_eq!(
        normalize_font_family("*Times New Roman-Italic-1037-Identity-H"),
        "Times New Roman"
    );
    assert_eq!(
        normalize_font_family("*Arial-BoldItalic-6749-Identity-H"),
        "Arial"
    );
    assert_eq!(
        normalize_font_family("TimesNewRomanPS-BoldMT-Identity-H"),
        "Times New Roman"
    );
    assert_eq!(
        normalize_font_family(".SFNS-Regular_wdth_opsz110000_GRAD_wght"),
        "SFNS"
    );
    assert_eq!(
        normalize_font_family("BricolageGrotesque24pt-ExtraLight"),
        "BricolageGrotesque24pt"
    );
    let long_utf8 = "Ä".repeat(40);
    let clamped = normalize_font_family(&long_utf8);
    assert_eq!(clamped.chars().count(), 31);
    assert!(clamped.is_char_boundary(clamped.len()));
    assert_eq!(
        infer_style_from_font_name("ABCDEF+Carlito-BoldItalic"),
        (true, true)
    );
}

#[test]
fn decode_pdf_text_string_handles_utf16be_utf8_pdfdoc_and_nuls() {
    // UTF-16BE BOM with Tamil "தமிழ்" and an embedded NUL.
    let mut utf16 = vec![0xFE, 0xFF];
    for unit in "த\0மிழ்".encode_utf16() {
        utf16.extend_from_slice(&unit.to_be_bytes());
    }
    assert_eq!(
        super::decode_pdf_text_string(&utf16).as_deref(),
        Some("தமிழ்")
    );

    // Invalid UTF-16BE lone surrogate returns None.
    assert_eq!(
        super::decode_pdf_text_string(&[0xFE, 0xFF, 0xD8, 0x00]),
        None
    );

    // UTF-8 BOM.
    assert_eq!(
        super::decode_pdf_text_string(b"\xEF\xBB\xBFA\0B").as_deref(),
        Some("AB")
    );

    // PDFDocEncoding: 0xA0=Euro, 0xAD=soft-hyphen, 0x80=bullet, 0x18=breve, NUL stripped.
    assert_eq!(
        super::decode_pdf_text_string(b"\xA0\xAD\x80\x18\0OK").as_deref(),
        Some("€\u{00AD}•\u{02D8}OK")
    );
}

#[test]
fn compact_bfrange_avoids_heap_expansion_and_preserves_override_order() {
    let identity_cmap = br#"
begincmap
1 begincodespacerange
<0000> <FFFF>
endcodespacerange
1 beginbfrange
<0000> <FFFF> <0000>
endbfrange
endcmap
"#;
    let map = ToUnicodeMap::parse(identity_cmap);
    assert!(
        map.map.is_empty(),
        "full BMP identity bfrange stays compact"
    );
    assert_eq!(map.compact_ranges.len(), 1);
    assert_eq!(map.lookup(0x0000), None);
    assert_eq!(map.decode_owned(0x0000), None);
    assert_eq!(map.lookup(0xD800), None);
    assert_eq!(map.decode_owned(0xD800), None);
    assert_eq!(map.lookup(0x0041), Some("A"));
    assert_eq!(map.decode_owned(0x0041).as_deref(), Some("A"));

    // bfrange overridden by later bfchar, and bfchar overridden by later bfrange.
    let override_cmap = br#"
begincmap
1 begincodespacerange
<0000> <FFFF>
endcodespacerange
1 beginbfchar
<0010> <0058>
endbfchar
1 beginbfrange
<0010> <0015> <0041>
endbfrange
1 beginbfchar
<0012> <005A>
endbfchar
endcmap
"#;
    let ov = ToUnicodeMap::parse(override_cmap);
    assert_eq!(ov.lookup(0x0010), Some("A"));
    assert_eq!(ov.decode_owned(0x0010).as_deref(), Some("A"));
    assert_eq!(ov.lookup(0x0012), Some("Z"));
    assert_eq!(ov.decode_owned(0x0012).as_deref(), Some("Z"));
    assert_eq!(ov.lookup(0x0015), Some("F"));
}
