//! WordPerfect character set (WP charset 0..=10) to Unicode mapping tables.

const MULTINATIONAL_1: &[char] = &[
    '\u{00C1}', '\u{00E1}', '\u{00C2}', '\u{00E2}', '\u{00C4}', '\u{00E4}', '\u{00C0}', '\u{00E0}',
    '\u{00C5}', '\u{00E5}', '\u{00C6}', '\u{00E6}', '\u{00C7}', '\u{00E7}', '\u{00C9}', '\u{00E9}',
    '\u{00CA}', '\u{00EA}', '\u{00CB}', '\u{00EB}', '\u{00C8}', '\u{00E8}', '\u{00CD}', '\u{00ED}',
    '\u{00CE}', '\u{00EE}', '\u{00CF}', '\u{00EF}', '\u{00CC}', '\u{00EC}', '\u{00D1}', '\u{00F1}',
    '\u{00D3}', '\u{00F3}', '\u{00D4}', '\u{00F4}', '\u{00D6}', '\u{00F6}', '\u{00D2}', '\u{00F2}',
    '\u{00DA}', '\u{00FA}', '\u{00DB}', '\u{00FB}', '\u{00DC}', '\u{00FC}', '\u{00D9}', '\u{00F9}',
    '\u{00DD}', '\u{00FD}', '\u{0178}', '\u{00FF}', '\u{00C3}', '\u{00E3}', '\u{00D0}', '\u{00F0}',
    '\u{00D8}', '\u{00F8}', '\u{00D5}', '\u{00F5}', '\u{00DD}', '\u{00FD}', '\u{00DE}', '\u{00FE}',
    '\u{00DF}', '\u{0152}', '\u{0153}', '\u{0102}', '\u{0103}', '\u{0104}', '\u{0105}', '\u{0106}',
    '\u{0107}', '\u{010C}', '\u{010D}', '\u{010E}', '\u{010F}', '\u{0110}', '\u{0111}', '\u{0118}',
    '\u{0119}', '\u{011A}', '\u{011B}', '\u{011E}', '\u{011F}', '\u{0130}', '\u{0131}', '\u{0141}',
    '\u{0142}', '\u{0143}', '\u{0144}', '\u{0147}', '\u{0148}', '\u{0150}', '\u{0151}', '\u{0158}',
    '\u{0159}', '\u{015A}', '\u{015B}', '\u{015E}', '\u{015F}', '\u{0160}', '\u{0161}', '\u{0164}',
    '\u{0165}', '\u{016E}', '\u{016F}', '\u{0170}', '\u{0171}', '\u{0179}', '\u{017A}', '\u{017B}',
    '\u{017C}', '\u{017D}', '\u{017E}',
];

/// Maps a WordPerfect `(charset, char_num)` pair to a Unicode scalar value.
#[must_use]
pub(crate) fn map_wp_char(charset: u8, char_num: u8) -> Option<char> {
    match charset {
        0 => map_ascii(char_num),
        1 => map_multinational(char_num),
        3 => map_box_drawing(char_num),
        4 => map_typographic(char_num),
        6 => map_math_scientific(char_num),
        8 => map_greek(char_num),
        9 => map_hebrew(char_num),
        10 => map_cyrillic(char_num),
        _ => None,
    }
}

fn map_ascii(code: u8) -> Option<char> {
    if (0x20..=0x7E).contains(&code) {
        Some(char::from(code))
    } else {
        None
    }
}

fn map_multinational(code: u8) -> Option<char> {
    match code {
        0 => Some('\u{00A0}'),
        23 => Some('\u{00DF}'),
        26..=140 => MULTINATIONAL_1.get(usize::from(code - 26)).copied(),
        _ => MULTINATIONAL_1.get(usize::from(code)).copied(),
    }
}

fn map_box_drawing(code: u8) -> Option<char> {
    let ch = match code {
        0 => '\u{2502}',
        1 => '\u{2500}',
        2 => '\u{250C}',
        3 => '\u{2510}',
        4 => '\u{2514}',
        5 => '\u{2518}',
        6 => '\u{251C}',
        7 => '\u{2524}',
        8 => '\u{252C}',
        9 => '\u{2534}',
        10 => '\u{253C}',
        _ => '\u{2500}',
    };
    Some(ch)
}

fn map_typographic(code: u8) -> Option<char> {
    let ch = match code {
        0 => '\u{2022}',  // bullet
        1 => '\u{25E6}',  // hollow bullet
        2 => '\u{25AA}',  // square bullet
        3 => '\u{00B7}',  // middle dot
        4 => '\u{2219}',  // bullet operator
        5 => '\u{00B6}',  // pilcrow
        6 => '\u{00A7}',  // section sign
        7 => '\u{00A1}',  // inverted !
        8 => '\u{00BF}',  // inverted ?
        9 => '\u{00AB}',  // «
        10 => '\u{00BB}', // »
        11 => '\u{00A3}', // £
        12 => '\u{00A5}', // ¥
        17 => '\u{00BD}', // ½
        18 => '\u{00BC}', // ¼
        19 => '\u{00B2}', // ²
        22 => '\u{00A9}', // ©
        23 => '\u{00AE}', // ®
        24 => '\u{00BF}',
        27 => '\u{2018}', // ‘
        28 => '\u{2019}', // ’
        29 => '\u{201A}', // ‚
        30 => '\u{201C}', // “
        31 => '\u{201D}', // ”
        32 => '\u{201E}', // „
        33 => '\u{2013}', // – en-dash
        34 => '\u{2014}', // — em-dash
        35 => '\u{2039}', // ‹
        36 => '\u{203A}', // ›
        37 => '\u{25CB}', // ○
        38 => '\u{25A1}', // □
        41 => '\u{2122}', // ™
        45 => '\u{2020}', // †
        46 => '\u{2021}', // ‡
        51 => '\u{00B0}', // °
        56 => '\u{2026}', // …
        57 => '\u{20AC}', // €
        _ => return None,
    };
    Some(ch)
}

fn map_math_scientific(code: u8) -> Option<char> {
    let ch = match code {
        0 => '\u{2212}',  // −
        1 => '\u{00B1}',  // ±
        2 => '\u{2264}',  // ≤
        3 => '\u{2265}',  // ≥
        6 => '\u{00F7}',  // ÷
        7 => '\u{00D7}',  // ×
        12 => '\u{221E}', // ∞
        15 => '\u{2260}', // ≠
        16 => '\u{2248}', // ≈
        17 => '\u{2211}', // ∑
        18 => '\u{221A}', // √
        _ => return None,
    };
    Some(ch)
}

fn map_greek(code: u8) -> Option<char> {
    let offset = u32::from(code);
    if offset < 48 {
        char::from_u32(0x0391 + offset)
    } else {
        None
    }
}

fn map_hebrew(code: u8) -> Option<char> {
    if code < 27 {
        char::from_u32(0x05D0 + u32::from(code))
    } else {
        None
    }
}

fn map_cyrillic(code: u8) -> Option<char> {
    if code < 64 {
        char::from_u32(0x0410 + u32::from(code))
    } else {
        None
    }
}
