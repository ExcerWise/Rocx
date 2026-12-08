//! Clean-room PDF font metadata, `/ToUnicode` CMap, single-byte encoding, and AGL decoding.

use std::collections::BTreeMap;
use std::ops::Deref;

use hayro_syntax::object::dict::keys::{
    BASE_ENCODING, BASE_FONT, DESCENDANT_FONTS, DIFFERENCES, ENCODING, FLAGS, FONT_DESC,
    FONT_FAMILY, FONT_NAME, FONT_WEIGHT, ITALIC_ANGLE, SUBTYPE, TO_UNICODE,
};
use hayro_syntax::object::{Array, Dict, Name, Object, Stream};

const MAX_BF_RANGE_ENTRIES: u32 = 65_536;
const MAX_TO_UNICODE_ENTRIES: usize = 131_072;
const MAX_CODESPACE_RANGES: usize = 256;

const PDF_FLAG_FIXED_PITCH: u32 = 1 << 0;
const PDF_FLAG_ITALIC: u32 = 1 << 6;
const PDF_FLAG_FORCE_BOLD: u32 = 1 << 18;

/// Normalized font style metadata extracted from a PDF font dictionary or embedded OpenType table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdfFontMeta {
    /// Normalized family name suitable for OOXML `<w:rFonts>`.
    pub family: String,
    /// `true` when the font face or descriptor indicates bold weight.
    pub bold: bool,
    /// `true` when the font face or descriptor indicates italic or oblique posture.
    pub italic: bool,
    /// `true` when the font is monospaced.
    pub is_monospace: bool,
}

impl Default for PdfFontMeta {
    fn default() -> Self {
        Self {
            family: "Calibri".to_owned(),
            bold: false,
            italic: false,
            is_monospace: false,
        }
    }
}

/// Single-byte PDF base encoding table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SingleByteEncoding {
    /// Windows ANSI (`WinAnsiEncoding`, ISO 32000-1 Annex D.2).
    #[default]
    WinAnsi,
    /// Macintosh Roman (`MacRomanEncoding`, ISO 32000-1 Annex D.2).
    MacRoman,
    /// Adobe Standard (`StandardEncoding`, ISO 32000-1 Annex D.2).
    Standard,
}

impl SingleByteEncoding {
    /// Decodes a single byte code using this encoding table.
    #[must_use]
    pub fn decode(self, code: u8) -> Option<char> {
        match self {
            Self::WinAnsi => decode_win_ansi(code),
            Self::MacRoman => decode_mac_roman(code),
            Self::Standard => decode_standard_encoding(code),
        }
    }
}

/// Single CMap `codespacerange` byte-span entry (`1..=4` bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodespaceRange {
    len: u8,
    lo: [u8; 4],
    hi: [u8; 4],
}

impl CodespaceRange {
    fn from_bounds(lo_bytes: &[u8], hi_bytes: &[u8]) -> Option<Self> {
        let len = lo_bytes.len().max(hi_bytes.len());
        if !(1..=4).contains(&len) {
            return None;
        }
        let mut lo = [0_u8; 4];
        let mut hi = [0_u8; 4];
        let lo_pad = len - lo_bytes.len();
        let hi_pad = len - hi_bytes.len();
        lo[lo_pad..len].copy_from_slice(lo_bytes);
        hi[hi_pad..len].copy_from_slice(hi_bytes);
        if (0..len).any(|i| lo[i] > hi[i]) {
            return None;
        }
        Some(Self {
            len: u8::try_from(len).ok()?,
            lo,
            hi,
        })
    }

    fn matches(self, bytes: &[u8]) -> bool {
        let len = usize::from(self.len);
        if len == 0 || bytes.len() < len {
            return false;
        }
        (0..len).all(|i| bytes[i] >= self.lo[i] && bytes[i] <= self.hi[i])
    }
}

/// Parsed `/ToUnicode` CMap mapping PDF character codes to UTF-8 strings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToUnicodeMap {
    map: BTreeMap<u32, String>,
    code_bytes: Option<u8>,
    codespace_ranges: Vec<CodespaceRange>,
}

impl ToUnicodeMap {
    /// Parses a `/ToUnicode` CMap byte stream cleanly with strict entry bounds.
    #[must_use]
    pub fn parse(data: &[u8]) -> Self {
        let mut out = Self::default();
        let tokens = tokenize_cmap(data);
        let mut idx = 0_usize;

        while idx < tokens.len() {
            match tokens[idx].as_slice() {
                b"begincodespacerange" => {
                    idx = out.parse_codespace_range(&tokens, idx + 1);
                }
                b"beginbfchar" => {
                    idx = out.parse_bfchar(&tokens, idx + 1);
                }
                b"beginbfrange" => {
                    idx = out.parse_bfrange(&tokens, idx + 1);
                }
                _ => {
                    idx += 1;
                }
            }
        }

        out
    }

    /// Looks up the decoded Unicode string for `code`.
    #[must_use]
    pub fn lookup(&self, code: u32) -> Option<&str> {
        self.map.get(&code).map(String::as_str)
    }

    /// Returns the expected character code byte width inferred from `codespacerange`, if known.
    #[must_use]
    pub const fn code_bytes(&self) -> Option<u8> {
        self.code_bytes
    }

    fn insert_bounded(&mut self, code: u32, text: String) {
        if !text.is_empty() && text != "\0" && self.map.len() < MAX_TO_UNICODE_ENTRIES {
            self.map.insert(code, text);
        }
    }

    fn parse_codespace_range(&mut self, tokens: &[Vec<u8>], mut idx: usize) -> usize {
        while idx < tokens.len() {
            if tokens[idx] == b"endcodespacerange" {
                return idx + 1;
            }
            if idx + 1 < tokens.len()
                && let (Some((_, lo_bytes)), Some((_, hi_bytes))) = (
                    parse_hex_bytes(&tokens[idx]),
                    parse_hex_bytes(&tokens[idx + 1]),
                )
            {
                if let Some(range) = CodespaceRange::from_bounds(&lo_bytes, &hi_bytes) {
                    self.code_bytes = Some(
                        self.code_bytes
                            .map_or(range.len, |prev| prev.max(range.len)),
                    );
                    if self.codespace_ranges.len() < MAX_CODESPACE_RANGES {
                        self.codespace_ranges.push(range);
                    }
                }
                idx += 2;
            } else {
                idx += 1;
            }
        }
        idx
    }

    fn parse_bfchar(&mut self, tokens: &[Vec<u8>], mut idx: usize) -> usize {
        while idx < tokens.len() {
            if tokens[idx] == b"endbfchar" {
                return idx + 1;
            }
            if idx + 1 < tokens.len()
                && let (Some(src), Some(dst)) = (
                    parse_hex_u32(&tokens[idx]),
                    parse_hex_utf16be(&tokens[idx + 1]),
                )
            {
                self.insert_bounded(src, dst);
                idx += 2;
            } else {
                idx += 1;
            }
        }
        idx
    }

    fn parse_bfrange(&mut self, tokens: &[Vec<u8>], mut idx: usize) -> usize {
        while idx < tokens.len() {
            if tokens[idx] == b"endbfrange" {
                return idx + 1;
            }
            if idx + 2 < tokens.len()
                && let (Some(lo), Some(hi)) =
                    (parse_hex_u32(&tokens[idx]), parse_hex_u32(&tokens[idx + 1]))
            {
                if tokens[idx + 2] == b"[" {
                    idx = self.parse_bfrange_array(tokens, idx + 3, lo, hi);
                } else if let Some(base_units) = parse_hex_utf16be_units(&tokens[idx + 2]) {
                    self.insert_bfrange_span(lo, hi, &base_units);
                    idx += 3;
                } else {
                    idx += 1;
                }
            } else {
                idx += 1;
            }
        }
        idx
    }

    fn parse_bfrange_array(
        &mut self,
        tokens: &[Vec<u8>],
        mut idx: usize,
        lo: u32,
        hi: u32,
    ) -> usize {
        let count = hi
            .saturating_sub(lo)
            .saturating_add(1)
            .min(MAX_BF_RANGE_ENTRIES);
        let mut offset = 0_u32;
        while idx < tokens.len() {
            if tokens[idx] == b"]" {
                return idx + 1;
            }
            if tokens[idx] == b"endbfrange" {
                return idx;
            }
            if offset < count
                && let Some(dst) = parse_hex_utf16be(&tokens[idx])
            {
                self.insert_bounded(lo.saturating_add(offset), dst);
                offset = offset.saturating_add(1);
            }
            idx += 1;
        }
        idx
    }

    fn insert_bfrange_span(&mut self, lo: u32, hi: u32, base_units: &[u16]) {
        if hi < lo || base_units.is_empty() {
            return;
        }
        let span = hi.saturating_sub(lo).min(MAX_BF_RANGE_ENTRIES - 1);
        let mut units = base_units.to_vec();
        let last_idx = units.len() - 1;
        let base_last = units[last_idx];
        for step in 0..=span {
            let Some(next_unit) = u16::try_from(u32::from(base_last).saturating_add(step)).ok()
            else {
                break;
            };
            units[last_idx] = next_unit;
            if let Ok(text) = String::from_utf16(&units) {
                self.insert_bounded(lo.saturating_add(step), text);
            }
        }
    }
}

/// Page-level PDF font decoder combining `/ToUnicode`, encoding tables, `/Differences`, and AGL.
#[derive(Debug, Clone)]
pub struct PdfFontDecoder {
    /// Extracted and normalized style metadata for this font dictionary.
    pub meta: PdfFontMeta,
    is_type0: bool,
    to_unicode: Option<ToUnicodeMap>,
    encoding_codespaces: Vec<CodespaceRange>,
    base_encoding: SingleByteEncoding,
    differences: BTreeMap<u8, String>,
}

impl PdfFontDecoder {
    /// Builds a decoder from a PDF `/Font` resource dictionary.
    #[must_use]
    pub fn from_dict(dict: &Dict<'_>) -> Self {
        let subtype = dict.get::<Name<'_>>(SUBTYPE);
        let is_type0 = subtype.as_deref() == Some(b"Type0");
        let meta = extract_font_meta(dict, is_type0);

        let to_unicode = dict
            .get::<Stream<'_>>(TO_UNICODE)
            .and_then(|stream| stream.decoded_data().ok())
            .map(|bytes| ToUnicodeMap::parse(bytes.as_ref()));

        let encoding_codespaces = if is_type0 {
            dict.get::<Stream<'_>>(ENCODING)
                .and_then(|stream| stream.decoded_data().ok())
                .map(|bytes| ToUnicodeMap::parse(bytes.as_ref()).codespace_ranges)
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        let (base_encoding, differences) = parse_font_encoding(dict);

        Self {
            meta,
            is_type0,
            to_unicode,
            encoding_codespaces,
            base_encoding,
            differences,
        }
    }

    /// Decodes a single character code using `/ToUnicode` first, then `/Differences` + base encoding.
    #[must_use]
    pub fn decode_code(&self, code: u32) -> Option<String> {
        if let Some(to_unicode) = &self.to_unicode
            && let Some(text) = to_unicode.lookup(code)
        {
            return Some(text.to_owned());
        }

        if !self.is_type0
            && let Ok(byte) = u8::try_from(code)
        {
            if let Some(diff) = self.differences.get(&byte) {
                return Some(diff.clone());
            }
            if let Some(ch) = self.base_encoding.decode(byte) {
                return Some(ch.to_string());
            }
            if byte.is_ascii_graphic() || byte == b' ' {
                return Some(char::from(byte).to_string());
            }
        }

        None
    }

    /// Reads the next character code `(code, byte_len)` from a raw PDF text-operator string.
    #[must_use]
    pub fn read_code(&self, bytes: &[u8], offset: usize) -> Option<(u32, usize)> {
        let rem = bytes.get(offset..)?;
        if rem.is_empty() {
            return None;
        }
        if !self.is_type0 {
            return Some((u32::from(rem[0]), 1));
        }

        if !self.encoding_codespaces.is_empty() {
            return Some(read_code_with_ranges(rem, &self.encoding_codespaces));
        }
        if let Some(to_uni) = &self.to_unicode
            && !to_uni.codespace_ranges.is_empty()
        {
            return Some(read_code_with_ranges(rem, &to_uni.codespace_ranges));
        }

        if rem.len() >= 2 {
            let code = u32::from(u16::from_be_bytes([rem[0], rem[1]]));
            Some((code, 2))
        } else {
            Some((u32::from(rem[0]), 1))
        }
    }
}

fn read_code_with_ranges(bytes: &[u8], ranges: &[CodespaceRange]) -> (u32, usize) {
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

const fn decode_pdf_doc_encoding(code: u8) -> Option<char> {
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

/// Strips subset prefixes (`ABCDEF+`), control characters, and style suffixes to produce a clean Word family name.
#[must_use]
pub fn normalize_font_family(raw: &str) -> String {
    let scrubbed: String = raw.chars().filter(|c| !c.is_control()).collect();
    let without_subset = strip_subset_prefix(scrubbed.trim());
    let mut base = without_subset.trim();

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
        "-Book",
        "-Black",
        "-Heavy",
        "BoldItalic",
        "BoldOblique",
        "Bold",
        "Italic",
        "Oblique",
        "Regular",
    ];
    loop {
        let mut stripped = false;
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

    let cleaned = base.trim_matches(['-', ',', ' ']);
    canonical_family_alias(if cleaned.is_empty() {
        without_subset
    } else {
        cleaned
    })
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

fn strip_subset_prefix(name: &str) -> &str {
    if let Some((prefix, rest)) = name.split_once('+')
        && prefix.len() == 6
        && prefix.bytes().all(|b| b.is_ascii_uppercase())
        && !rest.is_empty()
    {
        return rest;
    }
    name
}

fn ends_with_ascii_ci(haystack: &str, suffix: &str) -> bool {
    let start = haystack.len().saturating_sub(suffix.len());
    haystack
        .get(start..)
        .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
}

fn canonical_family_alias(name: &str) -> String {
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

fn extract_font_meta(dict: &Dict<'_>, is_type0: bool) -> PdfFontMeta {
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

fn parse_font_encoding(dict: &Dict<'_>) -> (SingleByteEncoding, BTreeMap<u8, String>) {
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

fn encoding_from_name(name: &[u8]) -> SingleByteEncoding {
    match name {
        b"MacRomanEncoding" => SingleByteEncoding::MacRoman,
        b"StandardEncoding" => SingleByteEncoding::Standard,
        _ => SingleByteEncoding::WinAnsi,
    }
}

fn parse_differences_array(arr: &Array<'_>, out: &mut BTreeMap<u8, String>) {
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

fn tokenize_cmap(data: &[u8]) -> Vec<Vec<u8>> {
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

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn parse_hex_bytes(token: &[u8]) -> Option<(usize, Vec<u8>)> {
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

fn parse_hex_u32(token: &[u8]) -> Option<u32> {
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

fn parse_hex_utf16be_units(token: &[u8]) -> Option<Vec<u16>> {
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

fn parse_hex_utf16be(token: &[u8]) -> Option<String> {
    let units = parse_hex_utf16be_units(token)?;
    String::from_utf16(&units).ok()
}

fn decode_uni_component(component: &str) -> Option<String> {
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

fn decode_u_component(component: &str) -> Option<char> {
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

fn decode_win_ansi(code: u8) -> Option<char> {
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

fn decode_mac_roman(code: u8) -> Option<char> {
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

fn decode_standard_encoding(code: u8) -> Option<char> {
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

fn lookup_agl_entry(name: &str) -> Option<&'static str> {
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

// Sorted lexicographically by glyph name for `binary_search_by_key`.
const AGL_TABLE: &[(&str, &str)] = &[
    ("AE", "Æ"),
    ("Aacute", "Á"),
    ("Acircumflex", "Â"),
    ("Adieresis", "Ä"),
    ("Agrave", "À"),
    ("Aring", "Å"),
    ("Atilde", "Ã"),
    ("Ccedilla", "Ç"),
    ("Delta", "Δ"),
    ("Eacute", "É"),
    ("Ecircumflex", "Ê"),
    ("Edieresis", "Ë"),
    ("Egrave", "È"),
    ("Eth", "Ð"),
    ("Euro", "€"),
    ("Iacute", "Í"),
    ("Icircumflex", "Î"),
    ("Idieresis", "Ï"),
    ("Igrave", "Ì"),
    ("Lslash", "Ł"),
    ("Ntilde", "Ñ"),
    ("OE", "Œ"),
    ("Oacute", "Ó"),
    ("Ocircumflex", "Ô"),
    ("Odieresis", "Ö"),
    ("Ograve", "Ò"),
    ("Omega", "Ω"),
    ("Oslash", "Ø"),
    ("Otilde", "Õ"),
    ("Scaron", "Š"),
    ("Thorn", "Þ"),
    ("Uacute", "Ú"),
    ("Ucircumflex", "Û"),
    ("Udieresis", "Ü"),
    ("Ugrave", "Ù"),
    ("Yacute", "Ý"),
    ("Ydieresis", "Ÿ"),
    ("Zcaron", "Ž"),
    ("aacute", "á"),
    ("acircumflex", "â"),
    ("acute", "´"),
    ("adieresis", "ä"),
    ("ae", "æ"),
    ("agrave", "à"),
    ("ampersand", "&"),
    ("approxequal", "≈"),
    ("aring", "å"),
    ("asciicircum", "^"),
    ("asciitilde", "~"),
    ("asterisk", "*"),
    ("at", "@"),
    ("atilde", "ã"),
    ("backslash", "\\"),
    ("bar", "|"),
    ("braceleft", "{"),
    ("braceright", "}"),
    ("bracketleft", "["),
    ("bracketright", "]"),
    ("brokenbar", "¦"),
    ("bullet", "•"),
    ("ccedilla", "ç"),
    ("cedilla", "¸"),
    ("cent", "¢"),
    ("circumflex", "ˆ"),
    ("colon", ":"),
    ("comma", ","),
    ("copyright", "©"),
    ("currency", "¤"),
    ("dagger", "†"),
    ("daggerdbl", "‡"),
    ("degree", "°"),
    ("dieresis", "¨"),
    ("divide", "÷"),
    ("dollar", "$"),
    ("dotlessi", "ı"),
    ("eacute", "é"),
    ("ecircumflex", "ê"),
    ("edieresis", "ë"),
    ("egrave", "è"),
    ("eight", "8"),
    ("ellipsis", "…"),
    ("emdash", "—"),
    ("endash", "–"),
    ("equal", "="),
    ("eth", "ð"),
    ("exclam", "!"),
    ("exclamdown", "¡"),
    ("ff", "ﬀ"),
    ("ffi", "ﬃ"),
    ("ffl", "ﬄ"),
    ("fi", "ﬁ"),
    ("five", "5"),
    ("fl", "ﬂ"),
    ("florin", "ƒ"),
    ("four", "4"),
    ("fraction", "⁄"),
    ("germandbls", "ß"),
    ("grave", "`"),
    ("greater", ">"),
    ("greaterequal", "≥"),
    ("guillemotleft", "«"),
    ("guillemotright", "»"),
    ("guilsinglleft", "‹"),
    ("guilsinglright", "›"),
    ("hyphen", "-"),
    ("iacute", "í"),
    ("icircumflex", "î"),
    ("idieresis", "ï"),
    ("igrave", "ì"),
    ("infinity", "∞"),
    ("integral", "∫"),
    ("less", "<"),
    ("lessequal", "≤"),
    ("logicalnot", "¬"),
    ("lslash", "ł"),
    ("macron", "¯"),
    ("minus", "−"),
    ("mu", "µ"),
    ("multiply", "×"),
    ("nine", "9"),
    ("notequal", "≠"),
    ("ntilde", "ñ"),
    ("numbersign", "#"),
    ("oacute", "ó"),
    ("ocircumflex", "ô"),
    ("odieresis", "ö"),
    ("oe", "œ"),
    ("ograve", "ò"),
    ("one", "1"),
    ("onehalf", "½"),
    ("onequarter", "¼"),
    ("onesuperior", "¹"),
    ("ordfeminine", "ª"),
    ("ordmasculine", "º"),
    ("oslash", "ø"),
    ("otilde", "õ"),
    ("paragraph", "¶"),
    ("parenleft", "("),
    ("parenright", ")"),
    ("partialdiff", "∂"),
    ("percent", "%"),
    ("period", "."),
    ("periodcentered", "·"),
    ("perthousand", "‰"),
    ("pi", "π"),
    ("plus", "+"),
    ("plusminus", "±"),
    ("product", "∏"),
    ("question", "?"),
    ("questiondown", "¿"),
    ("quotedbl", "\""),
    ("quotedblbase", "„"),
    ("quotedblleft", "“"),
    ("quotedblright", "”"),
    ("quoteleft", "‘"),
    ("quoteright", "’"),
    ("quotesinglbase", "‚"),
    ("quotesingle", "'"),
    ("radical", "√"),
    ("registered", "®"),
    ("ring", "˚"),
    ("scaron", "š"),
    ("section", "§"),
    ("semicolon", ";"),
    ("seven", "7"),
    ("six", "6"),
    ("slash", "/"),
    ("space", " "),
    ("sterling", "£"),
    ("summation", "∑"),
    ("thorn", "þ"),
    ("three", "3"),
    ("threequarters", "¾"),
    ("threesuperior", "³"),
    ("tilde", "˜"),
    ("trademark", "™"),
    ("two", "2"),
    ("twosuperior", "²"),
    ("uacute", "ú"),
    ("ucircumflex", "û"),
    ("udieresis", "ü"),
    ("ugrave", "ù"),
    ("underscore", "_"),
    ("yacute", "ý"),
    ("ydieresis", "ÿ"),
    ("yen", "¥"),
    ("zcaron", "ž"),
    ("zero", "0"),
];

#[cfg(test)]
mod tests {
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
}
