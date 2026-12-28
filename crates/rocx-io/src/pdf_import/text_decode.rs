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
const MAX_COMPACT_BF_RANGES: usize = 4_096;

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

/// Compact representation of a single-code-unit `/ToUnicode` `bfrange` span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CompactBfRange {
    lo: u32,
    hi: u32,
    base_cp: u32,
    seq: u32,
}

/// Parsed `/ToUnicode` CMap mapping PDF character codes to UTF-8 strings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToUnicodeMap {
    map: BTreeMap<u32, (String, u32)>,
    compact_ranges: Vec<CompactBfRange>,
    logical_entries: usize,
    next_seq: u32,
    code_bytes: Option<u8>,
    codespace_ranges: Vec<CodespaceRange>,
}

fn bmp_single_char_str(cp: u32) -> Option<&'static str> {
    use std::sync::OnceLock;

    if cp == 0 || cp > u32::from(u16::MAX) || char::from_u32(cp).is_none() {
        return None;
    }
    static BMP_TABLE: OnceLock<(String, Box<[u32]>)> = OnceLock::new();
    let (buf, offsets) = BMP_TABLE.get_or_init(|| {
        let mut s = String::with_capacity(190_000);
        let mut off = Vec::with_capacity(usize::from(u16::MAX) + 2);
        for c in 0..=u32::from(u16::MAX) {
            off.push(s.len() as u32);
            if c != 0
                && let Some(ch) = char::from_u32(c)
            {
                s.push(ch);
            }
        }
        off.push(s.len() as u32);
        (s, off.into_boxed_slice())
    });
    let idx = cp as usize;
    let start = offsets[idx] as usize;
    let end = offsets[idx + 1] as usize;
    (start < end).then(|| &buf[start..end])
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
        let explicit = self.map.get(&code);
        let compact = self.lookup_compact_cp(code);
        match (explicit, compact) {
            (Some((s, eseq)), Some((ch, cseq))) => {
                if cseq > *eseq {
                    bmp_single_char_str(u32::from(ch))
                } else {
                    Some(s.as_str())
                }
            }
            (Some((s, _)), None) => Some(s.as_str()),
            (None, Some((ch, _))) => bmp_single_char_str(u32::from(ch)),
            (None, None) => None,
        }
    }

    pub(crate) fn decode_owned(&self, code: u32) -> Option<String> {
        let explicit = self.map.get(&code);
        let compact = self.lookup_compact_cp(code);
        match (explicit, compact) {
            (Some((s, eseq)), Some((ch, cseq))) => {
                if cseq > *eseq {
                    Some(ch.to_string())
                } else {
                    Some(s.clone())
                }
            }
            (Some((s, _)), None) => Some(s.clone()),
            (None, Some((ch, _))) => Some(ch.to_string()),
            (None, None) => None,
        }
    }

    fn lookup_compact_cp(&self, code: u32) -> Option<(char, u32)> {
        for r in self.compact_ranges.iter().rev() {
            if code >= r.lo && code <= r.hi {
                let cp = r.base_cp.saturating_add(code - r.lo);
                if cp == 0 {
                    return None;
                }
                return char::from_u32(cp).map(|ch| (ch, r.seq));
            }
        }
        None
    }

    fn alloc_seq(&mut self) -> u32 {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        seq
    }

    /// Returns the expected character code byte width inferred from `codespacerange`, if known.
    #[must_use]
    pub const fn code_bytes(&self) -> Option<u8> {
        self.code_bytes
    }

    fn insert_bounded(&mut self, code: u32, text: String) {
        if text.is_empty() || text == "\0" {
            return;
        }
        if !self.map.contains_key(&code) {
            if self.logical_entries >= MAX_TO_UNICODE_ENTRIES {
                return;
            }
            self.logical_entries = self.logical_entries.saturating_add(1);
        }
        let seq = self.alloc_seq();
        self.map.insert(code, (text, seq));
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
        if hi < lo || base_units.is_empty() || self.logical_entries >= MAX_TO_UNICODE_ENTRIES {
            return;
        }
        if base_units.len() == 1 {
            let available = MAX_TO_UNICODE_ENTRIES.saturating_sub(self.logical_entries);
            if available == 0 || self.compact_ranges.len() >= MAX_COMPACT_BF_RANGES {
                return;
            }
            let base = u32::from(base_units[0]);
            let max_by_u16 = u32::from(u16::MAX).saturating_sub(base);
            let span = hi
                .saturating_sub(lo)
                .min(MAX_BF_RANGE_ENTRIES - 1)
                .min(max_by_u16)
                .min((available - 1) as u32);
            let hi_eff = lo.saturating_add(span);
            let seq = self.alloc_seq();
            self.compact_ranges.push(CompactBfRange {
                lo,
                hi: hi_eff,
                base_cp: base,
                seq,
            });
            self.logical_entries = self.logical_entries.saturating_add((span as usize) + 1);
            return;
        }
        let span = hi.saturating_sub(lo).min(MAX_BF_RANGE_ENTRIES - 1);
        let mut units = base_units.to_vec();
        let last_idx = units.len() - 1;
        let base_last = units[last_idx];
        for step in 0..=span {
            if self.logical_entries >= MAX_TO_UNICODE_ENTRIES {
                break;
            }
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
            && let Some(text) = to_unicode.decode_owned(code)
        {
            return Some(text);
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

mod normalize_font_family;
pub(crate) use self::normalize_font_family::clamp_ooxml_font_family;
pub use self::normalize_font_family::{
    agl_glyph_to_unicode, decode_pdf_text_string, infer_style_from_font_name, normalize_font_family,
};
use self::normalize_font_family::{
    decode_mac_roman, decode_standard_encoding, decode_win_ansi, extract_font_meta,
    parse_font_encoding, parse_hex_bytes, parse_hex_u32, parse_hex_utf16be,
    parse_hex_utf16be_units, read_code_with_ranges, tokenize_cmap,
};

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
mod tests;
