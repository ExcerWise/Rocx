use serde::{Deserialize, Serialize};

const MAX_SYMBOL_FAMILY_LEN: usize = 64;
const PUA_BASE: u32 = 0xF000;
const TABLE_START: u8 = 0x20;
const TABLE_LEN: usize = 224; // 0x20..=0xFF

/// Legacy proprietary Windows symbol font encodings requiring CP1252/PUA-to-Unicode remapping.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SymbolEncoding {
    Symbol,
    Wingdings,
    Wingdings2,
    Wingdings3,
    Webdings,
}

/// Detects whether a font family name uses one of the legacy symbol encodings.
#[must_use]
pub fn detect_symbol_encoding(family: &str) -> Option<SymbolEncoding> {
    let trimmed = family.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_SYMBOL_FAMILY_LEN {
        return None;
    }

    if trimmed.eq_ignore_ascii_case("symbol") {
        Some(SymbolEncoding::Symbol)
    } else if trimmed.eq_ignore_ascii_case("wingdings") {
        Some(SymbolEncoding::Wingdings)
    } else if trimmed.eq_ignore_ascii_case("wingdings 2") {
        Some(SymbolEncoding::Wingdings2)
    } else if trimmed.eq_ignore_ascii_case("wingdings 3") {
        Some(SymbolEncoding::Wingdings3)
    } else if trimmed.eq_ignore_ascii_case("webdings") {
        Some(SymbolEncoding::Webdings)
    } else {
        None
    }
}

/// Remaps a symbol-font character in `0x0020..=0x00FF` or `0xF020..=0xF0FF` to its Unicode
/// equivalent when known, returning `ch` unchanged if unmapped or out of range.
#[must_use]
pub fn remap_symbol_char(encoding: SymbolEncoding, ch: char) -> char {
    let Some(byte) = extract_symbol_byte(ch) else {
        return ch;
    };
    let table = match encoding {
        SymbolEncoding::Symbol => &SYMBOL_TABLE,
        SymbolEncoding::Wingdings => &WINGDINGS_TABLE,
        SymbolEncoding::Wingdings2 => &WINGDINGS2_TABLE,
        SymbolEncoding::Wingdings3 => &WINGDINGS3_TABLE,
        SymbolEncoding::Webdings => &WEBDINGS_TABLE,
    };
    table[usize::from(byte - TABLE_START)].unwrap_or(ch)
}

const fn extract_symbol_byte(ch: char) -> Option<u8> {
    let code = ch as u32;
    if code >= 0x0020 && code <= 0x00FF {
        Some(code as u8)
    } else if code >= PUA_BASE + 0x20 && code <= PUA_BASE + 0xFF {
        Some((code - PUA_BASE) as u8)
    } else {
        None
    }
}

const fn build_table(pairs: &[(u8, char)]) -> [Option<char>; TABLE_LEN] {
    let mut table = [None; TABLE_LEN];
    let mut idx = 0;
    while idx < pairs.len() {
        let (byte, mapped) = pairs[idx];
        if byte >= TABLE_START {
            table[(byte - TABLE_START) as usize] = Some(mapped);
        }
        idx += 1;
    }
    table
}

// Standard Adobe/Windows Symbol encoding (0x20..=0xFF) -> Unicode.
const SYMBOL_TABLE: [Option<char>; TABLE_LEN] = build_table(&[
    (0x20, ' '),
    (0x21, '!'),
    (0x22, '\u{2200}'), // ∀
    (0x23, '#'),
    (0x24, '\u{2203}'), // ∃
    (0x25, '%'),
    (0x26, '&'),
    (0x27, '\u{220B}'), // ∋
    (0x28, '('),
    (0x29, ')'),
    (0x2A, '\u{2217}'), // ∗
    (0x2B, '+'),
    (0x2C, ','),
    (0x2D, '\u{2212}'), // −
    (0x2E, '.'),
    (0x2F, '/'),
    (0x30, '0'),
    (0x31, '1'),
    (0x32, '2'),
    (0x33, '3'),
    (0x34, '4'),
    (0x35, '5'),
    (0x36, '6'),
    (0x37, '7'),
    (0x38, '8'),
    (0x39, '9'),
    (0x3A, ':'),
    (0x3B, ';'),
    (0x3C, '<'),
    (0x3D, '='),
    (0x3E, '>'),
    (0x3F, '?'),
    (0x40, '\u{2245}'), // ≅
    (0x41, '\u{0391}'), // Α
    (0x42, '\u{0392}'), // Β
    (0x43, '\u{03A7}'), // Χ
    (0x44, '\u{0394}'), // Δ
    (0x45, '\u{0395}'), // Ε
    (0x46, '\u{03A6}'), // Φ
    (0x47, '\u{0393}'), // Γ
    (0x48, '\u{0397}'), // Η
    (0x49, '\u{0399}'), // Ι
    (0x4A, '\u{03D1}'), // ϑ
    (0x4B, '\u{039A}'), // Κ
    (0x4C, '\u{039B}'), // Λ
    (0x4D, '\u{039C}'), // Μ
    (0x4E, '\u{039D}'), // Ν
    (0x4F, '\u{039F}'), // Ο
    (0x50, '\u{03A0}'), // Π
    (0x51, '\u{0398}'), // Θ
    (0x52, '\u{03A1}'), // Ρ
    (0x53, '\u{03A3}'), // Σ
    (0x54, '\u{03A4}'), // Τ
    (0x55, '\u{03A5}'), // Υ
    (0x56, '\u{03C2}'), // ς
    (0x57, '\u{03A9}'), // Ω
    (0x58, '\u{039E}'), // Ξ
    (0x59, '\u{03A8}'), // Ψ
    (0x5A, '\u{0396}'), // Ζ
    (0x5B, '['),
    (0x5C, '\u{2234}'), // ∴
    (0x5D, ']'),
    (0x5E, '\u{22A5}'), // ⊥
    (0x5F, '_'),
    (0x61, '\u{03B1}'), // α
    (0x62, '\u{03B2}'), // β
    (0x63, '\u{03C7}'), // χ
    (0x64, '\u{03B4}'), // δ
    (0x65, '\u{03B5}'), // ε
    (0x66, '\u{03C6}'), // φ
    (0x67, '\u{03B3}'), // γ
    (0x68, '\u{03B7}'), // η
    (0x69, '\u{03B9}'), // ι
    (0x6A, '\u{03D5}'), // ϕ
    (0x6B, '\u{03BA}'), // κ
    (0x6C, '\u{03BB}'), // λ
    (0x6D, '\u{03BC}'), // μ
    (0x6E, '\u{03BD}'), // ν
    (0x6F, '\u{03BF}'), // ο
    (0x70, '\u{03C0}'), // π
    (0x71, '\u{03B8}'), // θ
    (0x72, '\u{03C1}'), // ρ
    (0x73, '\u{03C3}'), // σ
    (0x74, '\u{03C4}'), // τ
    (0x75, '\u{03C5}'), // υ
    (0x76, '\u{03D6}'), // ϖ
    (0x77, '\u{03C9}'), // ω
    (0x78, '\u{03BE}'), // ξ
    (0x79, '\u{03C8}'), // ψ
    (0x7A, '\u{03B6}'), // ζ
    (0x7B, '{'),
    (0x7C, '|'),
    (0x7D, '}'),
    (0x7E, '\u{223C}'), // ∼
    (0xA0, '\u{20AC}'), // €
    (0xA1, '\u{03D2}'), // ϒ
    (0xA2, '\u{2032}'), // ′
    (0xA3, '\u{2264}'), // ≤
    (0xA4, '\u{2044}'), // ⁄
    (0xA5, '\u{221E}'), // ∞
    (0xA6, '\u{0192}'), // ƒ
    (0xA7, '\u{2663}'), // ♣
    (0xA8, '\u{2666}'), // ♦
    (0xA9, '\u{2665}'), // ♥
    (0xAA, '\u{2660}'), // ♠
    (0xAB, '\u{2194}'), // ↔
    (0xAC, '\u{2190}'), // ←
    (0xAD, '\u{2191}'), // ↑
    (0xAE, '\u{2192}'), // →
    (0xAF, '\u{2193}'), // ↓
    (0xB0, '\u{00B0}'), // °
    (0xB1, '\u{00B1}'), // ±
    (0xB2, '\u{2033}'), // ″
    (0xB3, '\u{2265}'), // ≥
    (0xB4, '\u{00D7}'), // ×
    (0xB5, '\u{221D}'), // ∝
    (0xB6, '\u{2202}'), // ∂
    (0xB7, '\u{2022}'), // •
    (0xB8, '\u{00F7}'), // ÷
    (0xB9, '\u{2260}'), // ≠
    (0xBA, '\u{2261}'), // ≡
    (0xBB, '\u{2248}'), // ≈
    (0xBC, '\u{2026}'), // …
    (0xBD, '\u{2223}'), // ∣
    (0xBF, '\u{21B5}'), // ↵
    (0xC0, '\u{2135}'), // ℵ
    (0xC1, '\u{2111}'), // ℑ
    (0xC2, '\u{211C}'), // ℜ
    (0xC3, '\u{2118}'), // ℘
    (0xC4, '\u{2297}'), // ⊗
    (0xC5, '\u{2295}'), // ⊕
    (0xC6, '\u{2205}'), // ∅
    (0xC7, '\u{2229}'), // ∩
    (0xC8, '\u{222A}'), // ∪
    (0xC9, '\u{2283}'), // ⊃
    (0xCA, '\u{2287}'), // ⊇
    (0xCB, '\u{2284}'), // ⊄
    (0xCC, '\u{2282}'), // ⊂
    (0xCD, '\u{2286}'), // ⊆
    (0xCE, '\u{2208}'), // ∈
    (0xCF, '\u{2209}'), // ∉
    (0xD0, '\u{2220}'), // ∠
    (0xD1, '\u{2207}'), // ∇
    (0xD2, '\u{00AE}'), // ®
    (0xD3, '\u{00A9}'), // ©
    (0xD4, '\u{2122}'), // ™
    (0xD5, '\u{220F}'), // ∏
    (0xD6, '\u{221A}'), // √
    (0xD7, '\u{22C5}'), // ⋅
    (0xD8, '\u{00AC}'), // ¬
    (0xD9, '\u{2227}'), // ∧
    (0xDA, '\u{2228}'), // ∨
    (0xDB, '\u{21D4}'), // ⇔
    (0xDC, '\u{21D0}'), // ⇐
    (0xDD, '\u{21D1}'), // ⇑
    (0xDE, '\u{21D2}'), // ⇒
    (0xDF, '\u{21D3}'), // ⇓
    (0xE0, '\u{25CA}'), // ◊
    (0xE1, '\u{2329}'), // 〈
    (0xE2, '\u{00AE}'), // ®
    (0xE3, '\u{00A9}'), // ©
    (0xE4, '\u{2122}'), // ™
    (0xE5, '\u{2211}'), // ∑
    (0xF1, '\u{232A}'), // 〉
    (0xF2, '\u{222B}'), // ∫
    (0xF3, '\u{2320}'), // ⌠
    (0xF4, '\u{23AE}'), // ⎮
    (0xF5, '\u{2321}'), // ⌡
]);

const WINGDINGS_TABLE: [Option<char>; TABLE_LEN] = build_table(&[
    (0x20, ' '),
    (0x3F, '\u{270D}'), // ✍
    (0x45, '\u{261C}'), // ☜
    (0x6C, '\u{25CF}'), // ●
    (0x6E, '\u{25A0}'), // ■
    (0x6F, '\u{25A1}'), // □
    (0x71, '\u{2751}'), // ❑
    (0x72, '\u{2752}'), // ❒
    (0x73, '\u{2B27}'), // ⬧
    (0x76, '\u{2756}'), // ❖
    (0x9F, '\u{2022}'), // •
    (0xA1, '\u{26AA}'), // ⚪
    (0xA7, '\u{25AA}'), // ▪
    (0xA8, '\u{25FB}'), // ◻
    (0xD8, '\u{27A2}'), // ➢
    (0xFB, '\u{2717}'), // ✗
    (0xFC, '\u{2714}'), // ✔
    (0xFD, '\u{2718}'), // ✘
    (0xFE, '\u{2611}'), // ☑
]);

const WINGDINGS2_TABLE: [Option<char>; TABLE_LEN] = build_table(&[
    (0x20, ' '),
    (0x2A, '\u{25AB}'), // ▫
    (0x30, '\u{25AF}'), // ▯
    (0x35, '\u{25A2}'), // ▢
    (0x4F, '\u{2717}'), // ✗
    (0x50, '\u{2713}'), // ✓
    (0x52, '\u{2611}'), // ☑
    (0x53, '\u{2612}'), // ☒
    (0x9A, '\u{2B58}'), // ⭘
    (0xA1, '\u{25FC}'), // ◼
    (0xA3, '\u{25A1}'), // □
    (0xA7, '\u{25A3}'), // ▣
    (0xB7, '\u{25C6}'), // ◆
]);

const WINGDINGS3_TABLE: [Option<char>; TABLE_LEN] = build_table(&[
    (0x20, ' '),
    (0xA7, '\u{2B05}'), // ⬅
]);

const WEBDINGS_TABLE: [Option<char>; TABLE_LEN] = build_table(&[
    (0x20, ' '),
    (0x30, '\u{1F5D5}'), // 🗕
    (0x31, '\u{1F5D6}'), // 🗖
    (0x32, '\u{1F5D7}'), // 🗗
    (0x63, '\u{25A1}'),  // □
    (0x6E, '\u{25CF}'),  // ●
    (0x72, '\u{1F5D9}'), // 🗙
]);

#[cfg(test)]
mod tests {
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
}
