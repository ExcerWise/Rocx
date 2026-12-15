use skrifa::FontRef;

use crate::{FontError, limits::MAX_EMBEDDED_FONT_BYTES};

const GUID_GROUP_LENS: [usize; 5] = [8, 4, 4, 4, 12];
const OBFUSCATED_HEADER_BYTES: usize = 32;

/// Parses a braced (`{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}`) or bare ODTTF UUID/GUID
/// string into 16 raw bytes in big-endian string order.
///
/// ECMA-376 Part 2 §15.2.15 XORs the font header with these 16 bytes in reversed order
/// (`bytes[15 - (i % 16)]`).
pub fn parse_odttf_guid(guid: &str) -> Result<[u8; 16], FontError> {
    let inner = if let Some(rest) = guid.strip_prefix('{') {
        rest.strip_suffix('}')
            .ok_or_else(|| FontError::InvalidGuid("unclosed '{' in ODTTF GUID".to_owned()))?
    } else if guid.ends_with('}') {
        return Err(FontError::InvalidGuid(
            "unexpected '}' without matching '{' in ODTTF GUID".to_owned(),
        ));
    } else {
        guid
    };

    let groups: Vec<&str> = inner.split('-').collect();
    if groups.len() != GUID_GROUP_LENS.len() {
        return Err(FontError::InvalidGuid(format!(
            "expected 5 hyphenated UUID groups, found {}",
            groups.len()
        )));
    }

    let mut hex = [0u8; 32];
    let mut cursor = 0usize;
    for (group, expected_len) in groups.iter().zip(GUID_GROUP_LENS) {
        if group.len() != expected_len || !group.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(FontError::InvalidGuid(
                "ODTTF GUID segment has invalid length or non-hex character".to_owned(),
            ));
        }
        hex[cursor..cursor + expected_len].copy_from_slice(group.as_bytes());
        cursor += expected_len;
    }

    let mut out = [0u8; 16];
    for (idx, slot) in out.iter_mut().enumerate() {
        let hi = decode_hex_nibble(hex[idx * 2])?;
        let lo = decode_hex_nibble(hex[idx * 2 + 1])?;
        *slot = (hi << 4) | lo;
    }
    Ok(out)
}

fn decode_hex_nibble(byte: u8) -> Result<u8, FontError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(FontError::InvalidGuid(
            "non-hexadecimal digit in ODTTF GUID".to_owned(),
        )),
    }
}

pub(crate) fn validate_and_xor_odttf_header(guid: &str, bytes: &[u8]) -> Result<Vec<u8>, FontError> {
    if bytes.len() > MAX_EMBEDDED_FONT_BYTES {
        return Err(FontError::ResourceLimitExceeded(format!(
            "embedded ODTTF payload ({} bytes) exceeds MAX_EMBEDDED_FONT_BYTES ({MAX_EMBEDDED_FONT_BYTES})",
            bytes.len()
        )));
    }
    if bytes.len() < OBFUSCATED_HEADER_BYTES {
        return Err(FontError::InvalidFontData(format!(
            "ODTTF payload too short ({} bytes, minimum {OBFUSCATED_HEADER_BYTES})",
            bytes.len()
        )));
    }

    let guid_bytes = parse_odttf_guid(guid)?;
    let mut out = bytes.to_vec();
    for (idx, byte) in out[..OBFUSCATED_HEADER_BYTES].iter_mut().enumerate() {
        *byte ^= guid_bytes[15 - (idx % 16)];
    }
    Ok(out)
}

/// De-obfuscates an ECMA-376 `.odttf` embedded font payload and validates its SFNT structure.
///
/// Enforces `32 <= obfuscated.len() <= MAX_EMBEDDED_FONT_BYTES`, XORs bytes `0..16` and
/// `16..32` using the reversed 16-byte GUID order defined in ECMA-376 Part 2 §15.2.15,
/// leaves bytes `32..` intact, and checks SFNT validity via [`skrifa::FontRef::from_index`].
pub fn deobfuscate_odttf(guid: &str, obfuscated: &[u8]) -> Result<Vec<u8>, FontError> {
    let restored = validate_and_xor_odttf_header(guid, obfuscated)?;

    FontRef::from_index(&restored, 0).map_err(|err| {
        FontError::InvalidFontData(format!("invalid SFNT after ODTTF de-obfuscation: {err}"))
    })?;

    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::{deobfuscate_odttf, parse_odttf_guid};
    use crate::limits::MAX_EMBEDDED_FONT_BYTES;
    use crate::{DiscoveryMode, FontError, FontRegistry, FontResolveQuery, FontWeight};

    #[test]
    fn parse_odttf_guid_and_deobfuscate_edge_and_roundtrip_cases() {
        let braced = "{01234567-89AB-CDEF-0123-456789ABCDEF}";
        let bare = "01234567-89ab-cdef-0123-456789abcdef";
        let g1 = parse_odttf_guid(braced).expect("braced guid");
        let g2 = parse_odttf_guid(bare).expect("bare guid");
        assert_eq!(g1, g2);

        for bad in [
            "{01234567-89AB-CDEF-0123-456789ABCDEF",
            "01234567-89AB-CDEF-0123-456789ABCDEF}",
            "01234567-89AB-CDEF-0123",
            "0123456-89AB-CDEF-0123-456789ABCDEF",
            "0123456Z-89AB-CDEF-0123-456789ABCDEF",
        ] {
            assert!(matches!(
                parse_odttf_guid(bad),
                Err(FontError::InvalidGuid(_))
            ));
        }

        assert!(matches!(
            deobfuscate_odttf(bare, &[0u8; 31]),
            Err(FontError::InvalidFontData(_))
        ));
        assert!(matches!(
            deobfuscate_odttf(bare, &vec![0u8; MAX_EMBEDDED_FONT_BYTES + 1]),
            Err(FontError::ResourceLimitExceeded(_))
        ));
        assert!(matches!(
            deobfuscate_odttf(bare, &[0u8; 64]),
            Err(FontError::InvalidFontData(_))
        ));

        let reg = FontRegistry::new(DiscoveryMode::BundledOnly);
        let face = reg
            .resolve(&FontResolveQuery {
                family: "Calibri",
                weight: FontWeight::NORMAL,
                italic: false,
                fallback_chain: &[],
            })
            .expect("bundled face");
        let (bytes, idx) = reg.font_bytes(face.key).expect("font bytes");
        assert_eq!(idx, 0);
        let mut obfuscated = bytes.as_slice().to_vec();
        for (i, b) in obfuscated[..32].iter_mut().enumerate() {
            *b ^= g1[15 - (i % 16)];
        }
        let plain = deobfuscate_odttf(braced, &obfuscated).expect("roundtrip sfnt");
        assert_eq!(plain, bytes.as_slice());
    }
}
