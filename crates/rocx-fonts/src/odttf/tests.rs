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
