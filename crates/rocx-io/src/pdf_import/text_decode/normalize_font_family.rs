use super::{
    AGL_TABLE, Array, BASE_ENCODING, BASE_FONT, BTreeMap, CodespaceRange, DESCENDANT_FONTS,
    DIFFERENCES, Deref, Dict, ENCODING, FLAGS, FONT_DESC, FONT_FAMILY, FONT_NAME, FONT_WEIGHT,
    ITALIC_ANGLE, Name, Object, PDF_FLAG_FIXED_PITCH, PDF_FLAG_FORCE_BOLD, PDF_FLAG_ITALIC,
    PdfFontMeta, SingleByteEncoding,
};

pub(super) fn read_code_with_ranges(bytes: &[u8], ranges: &[CodespaceRange]) -> (u32, usize) {
    for len in 1..=4_u8 {
        let len_usize = usize::from(len);
        if bytes.len() >= len_usize && ranges.iter().any(|r| r.len == len && r.matches(bytes)) {
            let mut code = 0_u32;
            for &b in &bytes[..len_usize] {
                code = (code << 8) | u32::from(b);
            }
            return (code, len_usize);
        }
    }
    if bytes.len() >= 2 && ranges.iter().any(|r| r.len >= 2) {
        let code = u32::from(u16::from_be_bytes([bytes[0], bytes[1]]));
        (code, 2)
    } else {
        (u32::from(bytes[0]), 1)
    }
}

/// Decodes a PDF text string (UTF-16BE BOM, UTF-8 BOM, or `PDFDocEncoding`) into UTF-8.
#[must_use]
pub fn decode_pdf_text_string(bytes: &[u8]) -> Option<String> {
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let (pairs, _) = rest.as_chunks::<2>();
        let units: Vec<u16> = pairs
            .iter()
            .map(|&[hi, lo]| u16::from_be_bytes([hi, lo]))
            .collect();
        let decoded = String::from_utf16(&units).ok()?;
        return Some(decoded.replace('\0', ""));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        let decoded = std::str::from_utf8(rest).ok()?;
        return Some(decoded.replace('\0', ""));
    }
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        if b == 0 {
            continue;
        }
        if let Some(ch) = decode_pdf_doc_encoding(b) {
            out.push(ch);
        }
    }
    Some(out)
}

pub(super) const fn decode_pdf_doc_encoding(code: u8) -> Option<char> {
    match code {
        0x09 | 0x0A | 0x0D | 0x20..=0x7E | 0xA1..=0xFF => Some(code as char),
        0xA0 => Some('\u{20AC}'),
        0x18 => Some('\u{02D8}'),
        0x19 => Some('\u{02C7}'),
        0x1A => Some('\u{02C6}'),
        0x1B => Some('\u{02D9}'),
        0x1C => Some('\u{02DD}'),
        0x1D => Some('\u{02DB}'),
        0x1E => Some('\u{02DA}'),
        0x1F => Some('\u{02DC}'),
        0x80 => Some('\u{2022}'),
        0x81 => Some('\u{2020}'),
        0x82 => Some('\u{2021}'),
        0x83 => Some('\u{2026}'),
        0x84 => Some('\u{2014}'),
        0x85 => Some('\u{2013}'),
        0x86 => Some('\u{0192}'),
        0x87 => Some('\u{2044}'),
        0x88 => Some('\u{2039}'),
        0x89 => Some('\u{203A}'),
        0x8A => Some('\u{2212}'),
        0x8B => Some('\u{2030}'),
        0x8C => Some('\u{201E}'),
        0x8D => Some('\u{201C}'),
        0x8E => Some('\u{201D}'),
        0x8F => Some('\u{2018}'),
        0x90 => Some('\u{2019}'),
        0x91 => Some('\u{201A}'),
        0x92 => Some('\u{2122}'),
        0x93 => Some('\u{FB01}'),
        0x94 => Some('\u{FB02}'),
        0x95 => Some('\u{0141}'),
        0x96 => Some('\u{0152}'),
        0x97 => Some('\u{0160}'),
        0x98 => Some('\u{0178}'),
        0x99 => Some('\u{017D}'),
        0x9A => Some('\u{0131}'),
        0x9B => Some('\u{0142}'),
        0x9C => Some('\u{0153}'),
        0x9D => Some('\u{0161}'),
        0x9E => Some('\u{017E}'),
        _ => None,
    }
}

/// Strips subset prefixes (`ABCDEF+`), leading marker characters, CID/variable suffixes,
/// control characters, and style suffixes to produce a clean ECMA-376 Word family name (`<= 31` chars).
#[must_use]
pub fn normalize_font_family(raw: &str) -> String {
    let scrubbed: String = raw.chars().filter(|c| !c.is_control()).collect();
    let without_subset = strip_subset_prefix(scrubbed.trim());
    let mut base = without_subset
        .trim()
        .trim_start_matches(['*', '.', ' '])
        .trim();

    if let Some(axis_pos) = find_variable_axis_suffix(base) {
        let candidate = base[..axis_pos].trim_end_matches(['-', ',', '_', ' ']);
        if !candidate.is_empty() {
            base = candidate;
        }
    }

    let style_suffixes = [
        "-BoldItalic",
        "-BoldOblique",
        ",BoldItalic",
        ",BoldOblique",
        "-SemiBoldItalic",
        "-DemiBoldItalic",
        "-ExtraBold",
        "-SemiBold",
        "-DemiBold",
        "-ExtraLight",
        "-UltraLight",
        "-SemiLight",
        "-ExtraBlack",
        "-UltraBlack",
        "-Hairline",
        "-Condensed",
        "-Expanded",
        "-Narrow",
        ",ExtraLight",
        ",UltraLight",
        ",Thin",
        ",Light",
        ",Medium",
        "-Bold",
        ",Bold",
        "-Italic",
        ",Italic",
        "-Oblique",
        ",Oblique",
        "-Regular",
        ",Regular",
        "-Roman",
        "-Medium",
        "-Light",
        "-Thin",
        "-Book",
        "-Black",
        "-Heavy",
        "-Demi",
        "-Semi",
        "BoldItalic",
        "BoldOblique",
        "Bold",
        "Italic",
        "Oblique",
        "Regular",
    ];
    loop {
        let mut stripped = false;
        for cid_suffix in ["-Identity-H", "-Identity-V", "_Identity-H", "_Identity-V"] {
            if base.len() > cid_suffix.len() && ends_with_ascii_ci(base, cid_suffix) {
                let candidate =
                    base[..base.len() - cid_suffix.len()].trim_end_matches(['-', ',', '_', ' ']);
                if !candidate.is_empty() {
                    base = candidate;
                    stripped = true;
                    break;
                }
            }
        }
        if stripped {
            continue;
        }
        if let Some(dash_pos) = base.rfind('-') {
            let tail = &base[dash_pos + 1..];
            if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) {
                let candidate = base[..dash_pos].trim_end_matches(['-', ',', ' ']);
                if !candidate.is_empty() {
                    base = candidate;
                    continue;
                }
            }
        }
        for suffix in ["PSMT", "MT", "PS"] {
            if base.len() > suffix.len() && base.ends_with(suffix) {
                let candidate = base[..base.len() - suffix.len()].trim_end_matches(['-', ',']);
                if !candidate.is_empty() {
                    base = candidate;
                    stripped = true;
                    break;
                }
            }
        }
        if stripped {
            continue;
        }
        for suffix in style_suffixes {
            if base.len() > suffix.len() && ends_with_ascii_ci(base, suffix) {
                base = base[..base.len() - suffix.len()].trim_end_matches(['-', ',']);
                stripped = true;
                break;
            }
        }
        if !stripped {
            break;
        }
    }

    let cleaned = base.trim_matches(['-', ',', ' ', '*', '.']);
    let aliased = canonical_family_alias(if cleaned.is_empty() {
        without_subset
    } else {
        cleaned
    });
    clamp_ooxml_font_family(&aliased)
}

fn find_variable_axis_suffix(name: &str) -> Option<usize> {
    const MARKERS: &[&str] = &["_wdth", "_opsz", "_wght", "_GRAD", "_ital", "_slnt"];
    MARKERS.iter().filter_map(|m| name.find(m)).min()
}

/// Clamps a Word `w:rFonts` family name to ECMA-376's 31-character limit on a UTF-8 boundary.
pub(crate) fn clamp_ooxml_font_family(name: &str) -> String {
    const MAX_WML_FONT_NAME_CHARS: usize = 31;
    let trimmed = name.trim();
    if trimmed.chars().count() <= MAX_WML_FONT_NAME_CHARS {
        return trimmed.to_owned();
    }
    trimmed
        .chars()
        .take(MAX_WML_FONT_NAME_CHARS)
        .collect::<String>()
        .trim_end_matches(['-', ',', '_', ' '])
        .to_owned()
}

/// Infers `(bold, italic)` flags from a PostScript/PDF font name.
#[must_use]
pub fn infer_style_from_font_name(name: &str) -> (bool, bool) {
    let lower = strip_subset_prefix(name).to_ascii_lowercase();
    let bold = lower.contains("bold")
        || lower.contains("semibold")
        || lower.contains("demibold")
        || lower.contains("heavy")
        || lower.contains("black");
    let italic = lower.contains("italic") || lower.contains("oblique") || lower.contains("slant");
    (bold, italic)
}

/// Maps an Adobe Glyph List glyph name (including `.variant`, `uniXXXX`, `uXXXX`, and `_` ligatures) to UTF-8.
#[must_use]
pub fn agl_glyph_to_unicode(name: &str) -> Option<String> {
    let base = name.split('.').next().unwrap_or_default();
    if base.is_empty() || base == ".notdef" {
        return None;
    }

    let mut out = String::new();
    for component in base.split('_') {
        if let Some(mapped) = lookup_agl_entry(component) {
            out.push_str(mapped);
        } else if let Some(uni) = decode_uni_component(component) {
            out.push_str(&uni);
        } else {
            out.push(decode_u_component(component)?);
        }
    }

    (!out.is_empty()).then_some(out)
}

pub(super) fn strip_subset_prefix(name: &str) -> &str {
    if let Some((prefix, rest)) = name.split_once('+')
        && prefix.len() == 6
        && prefix.bytes().all(|b| b.is_ascii_uppercase())
        && !rest.is_empty()
    {
        return rest;
    }
    name
}

pub(super) fn ends_with_ascii_ci(haystack: &str, suffix: &str) -> bool {
    let start = haystack.len().saturating_sub(suffix.len());
    haystack
        .get(start..)
        .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
}

pub(super) fn canonical_family_alias(name: &str) -> String {
    match name {
        "TimesNewRoman" => "Times New Roman".to_owned(),
        "CourierNew" => "Courier New".to_owned(),
        "LiberationSans" => "Liberation Sans".to_owned(),
        "LiberationSerif" => "Liberation Serif".to_owned(),
        "LiberationMono" => "Liberation Mono".to_owned(),
        "DejaVuSans" => "DejaVu Sans".to_owned(),
        "DejaVuSerif" => "DejaVu Serif".to_owned(),
        "DejaVuSansMono" => "DejaVu Sans Mono".to_owned(),
        "TeXGyreAdventor" => "TeX Gyre Adventor".to_owned(),
        _ => name.to_owned(),
    }
}

pub(super) fn extract_font_meta(dict: &Dict<'_>, is_type0: bool) -> PdfFontMeta {
    let descendant = if is_type0 {
        dict.get::<Array<'_>>(DESCENDANT_FONTS)
            .and_then(|arr| arr.iter::<Dict<'_>>().next())
    } else {
        None
    };

    let descriptor = descendant
        .as_ref()
        .and_then(|d| d.get::<Dict<'_>>(FONT_DESC))
        .or_else(|| dict.get::<Dict<'_>>(FONT_DESC));

    let raw_name = dict
        .get::<Name<'_>>(BASE_FONT)
        .map(|n| n.as_str().to_owned())
        .or_else(|| {
            descendant
                .as_ref()
                .and_then(|d| d.get::<Name<'_>>(BASE_FONT))
                .map(|n| n.as_str().to_owned())
        })
        .or_else(|| {
            descriptor
                .as_ref()
                .and_then(|d| d.get::<Name<'_>>(FONT_NAME))
                .map(|n| n.as_str().to_owned())
        })
        .unwrap_or_default();

    let family_from_desc = descriptor
        .as_ref()
        .and_then(|d| d.get::<Name<'_>>(FONT_FAMILY))
        .map(|n| normalize_font_family(n.as_str()));

    let family = family_from_desc
        .filter(|f| !f.is_empty())
        .unwrap_or_else(|| {
            if raw_name.is_empty() {
                "Calibri".to_owned()
            } else {
                normalize_font_family(&raw_name)
            }
        });

    let (name_bold, name_italic) = infer_style_from_font_name(&raw_name);
    let flags = descriptor
        .as_ref()
        .and_then(|d| d.get::<u32>(FLAGS))
        .unwrap_or(0);
    let weight = descriptor
        .as_ref()
        .and_then(|d| d.get::<u32>(FONT_WEIGHT))
        .unwrap_or(400);
    let italic_angle = descriptor
        .as_ref()
        .and_then(|d| d.get::<f32>(ITALIC_ANGLE))
        .unwrap_or(0.0);

    let bold = name_bold || weight >= 600 || (flags & PDF_FLAG_FORCE_BOLD) != 0;
    let italic = name_italic || (flags & PDF_FLAG_ITALIC) != 0 || italic_angle.abs() > 1.0;
    let is_monospace = (flags & PDF_FLAG_FIXED_PITCH) != 0
        || family.contains("Courier")
        || family.contains("Mono");

    PdfFontMeta {
        family,
        bold,
        italic,
        is_monospace,
    }
}

pub(super) fn parse_font_encoding(dict: &Dict<'_>) -> (SingleByteEncoding, BTreeMap<u8, String>) {
    let mut differences = BTreeMap::new();
    let Some(enc_obj) = dict.get::<Object<'_>>(ENCODING) else {
        return (SingleByteEncoding::WinAnsi, differences);
    };

    match enc_obj {
        Object::Name(name) => (encoding_from_name(name.deref()), differences),
        Object::Dict(enc_dict) => {
            let base = enc_dict
                .get::<Name<'_>>(BASE_ENCODING)
                .map_or(SingleByteEncoding::WinAnsi, |n| {
                    encoding_from_name(n.deref())
                });
            if let Some(diffs) = enc_dict.get::<Array<'_>>(DIFFERENCES) {
                parse_differences_array(&diffs, &mut differences);
            }
            (base, differences)
        }
        _ => (SingleByteEncoding::WinAnsi, differences),
    }
}

pub(super) fn encoding_from_name(name: &[u8]) -> SingleByteEncoding {
    match name {
        b"MacRomanEncoding" => SingleByteEncoding::MacRoman,
        b"StandardEncoding" => SingleByteEncoding::Standard,
        _ => SingleByteEncoding::WinAnsi,
    }
}

pub(super) fn parse_differences_array(arr: &Array<'_>, out: &mut BTreeMap<u8, String>) {
    let mut cur_code: Option<u16> = None;
    for item in arr.iter::<Object<'_>>() {
        match item {
            Object::Number(num) => {
                let val = num.as_i64();
                if (0..=255).contains(&val) {
                    cur_code = Some(val as u16);
                } else {
                    cur_code = None;
                }
            }
            Object::Name(name) => {
                if let Some(code) = cur_code
                    && let Ok(byte) = u8::try_from(code)
                {
                    if let Some(uni) = agl_glyph_to_unicode(name.as_str()) {
                        out.insert(byte, uni);
                    }
                    cur_code = Some(code.saturating_add(1));
                }
            }
            _ => {}
        }
    }
}

pub(super) fn tokenize_cmap(data: &[u8]) -> Vec<Vec<u8>> {
    let mut tokens = Vec::new();
    let mut i = 0_usize;
    while i < data.len() {
        let b = data[i];
        if b.is_ascii_whitespace() || b == 0 {
            i += 1;
        } else if b == b'%' {
            while i < data.len() && data[i] != b'\n' && data[i] != b'\r' {
                i += 1;
            }
        } else if data[i..].starts_with(b"<<") || data[i..].starts_with(b">>") {
            // Dictionary delimiters (`/CIDSystemInfo << ... >>`) are not hex strings.
            tokens.push(data[i..i + 2].to_vec());
            i += 2;
        } else if b == b'<' {
            let start = i;
            i += 1;
            while i < data.len() && data[i] != b'>' {
                i += 1;
            }
            if i < data.len() {
                i += 1;
            }
            tokens.push(data[start..i].to_vec());
        } else if matches!(b, b'[' | b']' | b'>') {
            // A stray `>` must be consumed here: the word branch below stops on it without
            // advancing, which would loop forever pushing empty tokens.
            tokens.push(vec![b]);
            i += 1;
        } else {
            let start = i;
            while i < data.len()
                && !data[i].is_ascii_whitespace()
                && !matches!(data[i], b'<' | b'>' | b'[' | b']' | b'%')
            {
                i += 1;
            }
            tokens.push(data[start..i].to_vec());
        }
    }
    tokens
}

pub(super) fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

pub(super) fn parse_hex_bytes(token: &[u8]) -> Option<(usize, Vec<u8>)> {
    let inner = token.strip_prefix(b"<")?.strip_suffix(b">")?;
    let mut nibbles = Vec::with_capacity(inner.len());
    for &b in inner {
        if b.is_ascii_whitespace() {
            continue;
        }
        nibbles.push(hex_val(b)?);
    }
    if nibbles.is_empty() {
        return None;
    }
    if nibbles.len() % 2 == 1 {
        nibbles.push(0);
    }
    let (pairs, _) = nibbles.as_chunks::<2>();
    let bytes: Vec<u8> = pairs.iter().map(|&[hi, lo]| (hi << 4) | lo).collect();
    Some((bytes.len(), bytes))
}

pub(super) fn parse_hex_u32(token: &[u8]) -> Option<u32> {
    let (len, bytes) = parse_hex_bytes(token)?;
    if len == 0 || len > 4 {
        return None;
    }
    let mut val = 0_u32;
    for b in bytes {
        val = (val << 8) | u32::from(b);
    }
    Some(val)
}

pub(super) fn parse_hex_utf16be_units(token: &[u8]) -> Option<Vec<u16>> {
    let (len, bytes) = parse_hex_bytes(token)?;
    if len == 1 {
        return Some(vec![u16::from(bytes[0])]);
    }
    if len % 2 != 0 || bytes.is_empty() {
        return None;
    }
    let (pairs, _) = bytes.as_chunks::<2>();
    let units = pairs
        .iter()
        .map(|&[hi, lo]| u16::from_be_bytes([hi, lo]))
        .collect();
    Some(units)
}

pub(super) fn parse_hex_utf16be(token: &[u8]) -> Option<String> {
    let units = parse_hex_utf16be_units(token)?;
    String::from_utf16(&units).ok()
}

pub(super) fn decode_uni_component(component: &str) -> Option<String> {
    let hex = component.strip_prefix("uni")?.as_bytes();
    if hex.is_empty() || !hex.len().is_multiple_of(4) {
        return None;
    }
    let mut out = String::new();
    let (chunks, _) = hex.as_chunks::<4>();
    for chunk in chunks {
        let mut val = 0_u32;
        for &b in chunk {
            let n = match b {
                b'0'..=b'9' => u32::from(b - b'0'),
                b'A'..=b'F' => u32::from(b - b'A' + 10),
                _ => return None,
            };
            val = (val << 4) | n;
        }
        out.push(char::from_u32(val)?);
    }
    Some(out)
}

pub(super) fn decode_u_component(component: &str) -> Option<char> {
    let hex = component.strip_prefix('u')?.as_bytes();
    if !(4..=6).contains(&hex.len()) {
        return None;
    }
    let mut val = 0_u32;
    for &b in hex {
        let n = match b {
            b'0'..=b'9' => u32::from(b - b'0'),
            b'A'..=b'F' => u32::from(b - b'A' + 10),
            _ => return None,
        };
        val = (val << 4) | n;
    }
    char::from_u32(val)
}

pub(super) fn decode_win_ansi(code: u8) -> Option<char> {
    if matches!(code, 0x20..=0x7E | 0xA0..=0xFF) {
        return Some(char::from(code));
    }
    match code {
        0x80 => Some('\u{20AC}'),
        0x82 => Some('\u{201A}'),
        0x83 => Some('\u{0192}'),
        0x84 => Some('\u{201E}'),
        0x85 => Some('\u{2026}'),
        0x86 => Some('\u{2020}'),
        0x87 => Some('\u{2021}'),
        0x88 => Some('\u{02C6}'),
        0x89 => Some('\u{2030}'),
        0x8A => Some('\u{0160}'),
        0x8B => Some('\u{2039}'),
        0x8C => Some('\u{0152}'),
        0x8E => Some('\u{017D}'),
        0x91 => Some('\u{2018}'),
        0x92 => Some('\u{2019}'),
        0x93 => Some('\u{201C}'),
        0x94 => Some('\u{201D}'),
        0x95 => Some('\u{2022}'),
        0x96 => Some('\u{2013}'),
        0x97 => Some('\u{2014}'),
        0x98 => Some('\u{02DC}'),
        0x99 => Some('\u{2122}'),
        0x9A => Some('\u{0161}'),
        0x9B => Some('\u{203A}'),
        0x9C => Some('\u{0153}'),
        0x9E => Some('\u{017E}'),
        0x9F => Some('\u{0178}'),
        _ => None,
    }
}

pub(super) fn decode_mac_roman(code: u8) -> Option<char> {
    if (0x20..=0x7E).contains(&code) {
        return Some(char::from(code));
    }
    const HIGH: [char; 128] = [
        'Ä', 'Å', 'Ç', 'É', 'Ñ', 'Ö', 'Ü', 'á', 'à', 'â', 'ä', 'ã', 'å', 'ç', 'é', 'è', 'ê', 'ë',
        'í', 'ì', 'î', 'ï', 'ñ', 'ó', 'ò', 'ô', 'ö', 'õ', 'ú', 'ù', 'û', 'ü', '†', '°', '¢', '£',
        '§', '•', '¶', 'ß', '®', '©', '™', '´', '¨', '≠', 'Æ', 'Ø', '∞', '±', '≤', '≥', '¥', 'µ',
        '∂', '∑', '∏', 'π', '∫', 'ª', 'º', 'Ω', 'æ', 'ø', '¿', '¡', '¬', '√', 'ƒ', '≈', '∆', '«',
        '»', '…', '\u{00A0}', 'À', 'Ã', 'Õ', 'Œ', 'œ', '–', '—', '“', '”', '‘', '’', '÷', '◊', 'ÿ',
        'Ÿ', '⁄', '€', '‹', '›', 'ﬁ', 'ﬂ', '‡', '·', '‚', '„', '‰', 'Â', 'Ê', 'Á', 'Ë', 'È', 'Í',
        'Î', 'Ï', 'Ì', 'Ó', 'Ô', '\u{F8FF}', 'Ò', 'Ú', 'Û', 'Ù', 'ı', 'ˆ', '˜', '¯', '˘', '˙', '˚',
        '¸', '˝', '˛', 'ˇ',
    ];
    code.checked_sub(0x80).map(|idx| HIGH[usize::from(idx)])
}

pub(super) fn decode_standard_encoding(code: u8) -> Option<char> {
    match code {
        0x27 => Some('\u{2019}'),
        0x60 => Some('\u{2018}'),
        0x20..=0x7E => Some(char::from(code)),
        0xA1 => Some('¡'),
        0xA2 => Some('¢'),
        0xA3 => Some('£'),
        0xA4 => Some('⁄'),
        0xA5 => Some('¥'),
        0xA6 => Some('ƒ'),
        0xA7 => Some('§'),
        0xA8 => Some('¤'),
        0xA9 => Some('\''),
        0xAA => Some('“'),
        0xAB => Some('«'),
        0xAC => Some('‹'),
        0xAD => Some('›'),
        0xAE => Some('ﬁ'),
        0xAF => Some('ﬂ'),
        0xB1 => Some('–'),
        0xB2 => Some('†'),
        0xB3 => Some('‡'),
        0xB4 => Some('·'),
        0xB6 => Some('¶'),
        0xB7 => Some('•'),
        0xB8 => Some('‚'),
        0xB9 => Some('„'),
        0xBA => Some('”'),
        0xBB => Some('»'),
        0xBC => Some('…'),
        0xBD => Some('‰'),
        0xBF => Some('¿'),
        0xC1 => Some('`'),
        0xC2 => Some('´'),
        0xC3 => Some('ˆ'),
        0xC4 => Some('˜'),
        0xC5 => Some('¯'),
        0xC6 => Some('˘'),
        0xC7 => Some('˙'),
        0xC8 => Some('¨'),
        0xCA => Some('˚'),
        0xCB => Some('¸'),
        0xCD => Some('˝'),
        0xCE => Some('˛'),
        0xCF => Some('ˇ'),
        0xD0 => Some('—'),
        0xE1 => Some('Æ'),
        0xE3 => Some('ª'),
        0xE8 => Some('Ł'),
        0xE9 => Some('Ø'),
        0xEA => Some('Œ'),
        0xEB => Some('º'),
        0xF1 => Some('æ'),
        0xF5 => Some('ı'),
        0xF8 => Some('ł'),
        0xF9 => Some('ø'),
        0xFA => Some('œ'),
        0xFB => Some('ß'),
        _ => None,
    }
}

pub(super) fn lookup_agl_entry(name: &str) -> Option<&'static str> {
    if name.len() == 1 {
        let ch = name.chars().next()?;
        if ch.is_ascii_alphanumeric() {
            return Some(match name {
                "A" => "A",
                "B" => "B",
                "C" => "C",
                "D" => "D",
                "E" => "E",
                "F" => "F",
                "G" => "G",
                "H" => "H",
                "I" => "I",
                "J" => "J",
                "K" => "K",
                "L" => "L",
                "M" => "M",
                "N" => "N",
                "O" => "O",
                "P" => "P",
                "Q" => "Q",
                "R" => "R",
                "S" => "S",
                "T" => "T",
                "U" => "U",
                "V" => "V",
                "W" => "W",
                "X" => "X",
                "Y" => "Y",
                "Z" => "Z",
                "a" => "a",
                "b" => "b",
                "c" => "c",
                "d" => "d",
                "e" => "e",
                "f" => "f",
                "g" => "g",
                "h" => "h",
                "i" => "i",
                "j" => "j",
                "k" => "k",
                "l" => "l",
                "m" => "m",
                "n" => "n",
                "o" => "o",
                "p" => "p",
                "q" => "q",
                "r" => "r",
                "s" => "s",
                "t" => "t",
                "u" => "u",
                "v" => "v",
                "w" => "w",
                "x" => "x",
                "y" => "y",
                "z" => "z",
                _ => return None,
            });
        }
    }

    AGL_TABLE
        .binary_search_by_key(&name, |(k, _)| *k)
        .ok()
        .map(|idx| AGL_TABLE[idx].1)
}
