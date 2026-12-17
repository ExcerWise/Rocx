use super::{SymbolEncoding, detect_symbol_encoding, remap_symbol_char};

#[test]
fn symbol_encoding_detection_and_pua_remapping_edge_cases() {
    assert_eq!(
        detect_symbol_encoding(" Symbol "),
        Some(SymbolEncoding::Symbol)
    );
    assert_eq!(
        detect_symbol_encoding("Wingdings"),
        Some(SymbolEncoding::Wingdings)
    );
    assert_eq!(
        detect_symbol_encoding("Wingdings 2"),
        Some(SymbolEncoding::Wingdings2)
    );
    assert_eq!(
        detect_symbol_encoding("Wingdings 3"),
        Some(SymbolEncoding::Wingdings3)
    );
    assert_eq!(
        detect_symbol_encoding("Webdings"),
        Some(SymbolEncoding::Webdings)
    );
    assert_eq!(detect_symbol_encoding(""), None);
    assert_eq!(detect_symbol_encoding(&"A".repeat(65)), None);
    assert_eq!(detect_symbol_encoding("Calibri"), None);

    assert_eq!(remap_symbol_char(SymbolEncoding::Symbol, ' '), ' ');
    assert_eq!(
        remap_symbol_char(SymbolEncoding::Symbol, '\u{F022}'),
        '\u{2200}'
    );
    assert_eq!(
        remap_symbol_char(SymbolEncoding::Wingdings, '\u{F0FC}'),
        '\u{2714}'
    );
    assert_eq!(
        remap_symbol_char(SymbolEncoding::Wingdings2, '\u{0050}'),
        '\u{2713}'
    );
    assert_eq!(
        remap_symbol_char(SymbolEncoding::Wingdings3, '\u{F0A7}'),
        '\u{2B05}'
    );
    assert_eq!(
        remap_symbol_char(SymbolEncoding::Webdings, '\u{006E}'),
        '\u{25CF}'
    );
    // Control chars and out-of-range codepoints remain untouched.
    assert_eq!(remap_symbol_char(SymbolEncoding::Symbol, '\x07'), '\x07');
    assert_eq!(remap_symbol_char(SymbolEncoding::Symbol, '€'), '€');
}
