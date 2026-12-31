use std::borrow::Cow;

use crate::errors::StoreError;

/// Returns `true` when `c` matches the XML 1.0 `Char` production.
#[inline]
#[must_use]
pub const fn is_valid_xml_char(c: char) -> bool {
    matches!(
        c as u32,
        0x09 | 0x0A | 0x0D | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
    )
}

/// Returns `true` when every character in `s` matches the XML 1.0 `Char` production.
#[must_use]
pub fn is_valid_xml_text(s: &str) -> bool {
    if s.is_ascii() {
        return s
            .as_bytes()
            .iter()
            .all(|&b| b >= 0x20 || matches!(b, b'\t' | b'\n' | b'\r'));
    }
    s.chars().all(is_valid_xml_char)
}

const fn is_ncname_start_char(c: char) -> bool {
    matches!(
        c,
        'A'..='Z'
            | '_'
            | 'a'..='z'
            | '\u{C0}'..='\u{D6}'
            | '\u{D8}'..='\u{F6}'
            | '\u{F8}'..='\u{2FF}'
            | '\u{370}'..='\u{37D}'
            | '\u{37F}'..='\u{1FFF}'
            | '\u{200C}'..='\u{200D}'
            | '\u{2070}'..='\u{218F}'
            | '\u{2C00}'..='\u{2FEF}'
            | '\u{3001}'..='\u{D7FF}'
            | '\u{F900}'..='\u{FDCF}'
            | '\u{FDF0}'..='\u{FFFD}'
            | '\u{10000}'..='\u{EFFFF}'
    )
}

const fn is_ncname_char(c: char) -> bool {
    is_ncname_start_char(c)
        || matches!(
            c,
            '-' | '.' | '0'..='9' | '\u{B7}' | '\u{0300}'..='\u{036F}' | '\u{203F}'..='\u{2040}'
        )
}

/// Returns `true` when `s` is a valid XML Namespaces 1.0 `NCName` (non-empty, no `:`).
#[must_use]
pub fn is_xml_ncname(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    is_ncname_start_char(first) && chars.all(is_ncname_char)
}

fn find_escape_pos(bytes: &[u8], escape_whitespace: bool) -> Option<usize> {
    let mut best = memchr::memchr3(b'&', b'<', b'>', bytes);
    if let Some(pos) = memchr::memchr3(b'"', b'\'', b'\r', bytes) {
        best = Some(best.map_or(pos, |b| b.min(pos)));
    }
    if escape_whitespace && let Some(pos) = memchr::memchr2(b'\n', b'\t', bytes) {
        best = Some(best.map_or(pos, |b| b.min(pos)));
    }
    best
}

const fn escape_entity(byte: u8) -> &'static str {
    match byte {
        b'&' => "&amp;",
        b'<' => "&lt;",
        b'>' => "&gt;",
        b'"' => "&quot;",
        b'\'' => "&apos;",
        b'\r' => "&#xD;",
        b'\n' => "&#xA;",
        b'\t' => "&#x9;",
        _ => "",
    }
}

fn escape_xml_impl(s: &str, escape_whitespace: bool) -> Result<Cow<'_, str>, StoreError> {
    if !is_valid_xml_text(s) {
        return Err(StoreError::InvalidXmlText(
            "text contains characters forbidden in XML 1.0".to_owned(),
        ));
    }

    let bytes = s.as_bytes();
    let Some(first) = find_escape_pos(bytes, escape_whitespace) else {
        return Ok(Cow::Borrowed(s));
    };

    let mut out = String::with_capacity(s.len().saturating_add(8));
    let mut cursor = 0;
    let mut next = first;
    loop {
        out.push_str(&s[cursor..next]);
        out.push_str(escape_entity(bytes[next]));
        cursor = next + 1;
        match find_escape_pos(&bytes[cursor..], escape_whitespace) {
            Some(rel) => next = cursor + rel,
            None => {
                out.push_str(&s[cursor..]);
                break;
            }
        }
    }
    Ok(Cow::Owned(out))
}

/// Validates XML 1.0 `Char` constraints and escapes `&`, `<`, `>`, `"`, `'`, and `\r`.
pub fn escape_xml(s: &str) -> Result<Cow<'_, str>, StoreError> {
    escape_xml_impl(s, false)
}

/// Validates XML 1.0 `Char` constraints and escapes `&`, `<`, `>`, `"`, `'`, `\r`, `\n`, and `\t`.
pub fn escape_xml_attr(s: &str) -> Result<Cow<'_, str>, StoreError> {
    escape_xml_impl(s, true)
}

/// Parses an ASCII base-10 signed 32-bit integer using `lexical-parse-integer`.
#[must_use]
pub fn parse_i32_bytes(bytes: &[u8]) -> Option<i32> {
    lexical_parse_integer::FromLexical::from_lexical(bytes).ok()
}

/// Parses an ASCII base-10 signed 64-bit integer using `lexical-parse-integer`.
#[must_use]
pub fn parse_i64_bytes(bytes: &[u8]) -> Option<i64> {
    lexical_parse_integer::FromLexical::from_lexical(bytes).ok()
}

/// Parses a finite IEEE-754 `f64` from ASCII bytes using `lexical-parse-float`, rejecting `NaN`/`inf`.
#[must_use]
pub fn parse_f64_bytes(bytes: &[u8]) -> Option<f64> {
    lexical_parse_float::FromLexical::from_lexical(bytes)
        .ok()
        .filter(|value: &f64| value.is_finite())
}

#[cfg(test)]
mod tests;
