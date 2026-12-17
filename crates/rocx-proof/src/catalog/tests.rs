use std::collections::BTreeSet;

use super::{
    EXTENDED_PACK_CATALOG, PackFileRole, PackKind, ROCX_DICTS_COMMIT,
    catalog_language_display_name, decode_hunspell_bytes, find_catalog_pack, validate_catalog_url,
};
use crate::{ProofError, parse_strict_bcp47_tag};

fn assert_catalog_file_valid(file: &crate::DownloadablePackFile) {
    validate_catalog_url(file.url).expect("catalog URL must validate");
    assert!(
        file.url
            .contains("8cfea406b505e4d7df52d5a19bce525df98c54ab")
            || file
                .url
                .contains("79195b017e6d70151337856c59e7d13d311d6630")
            || file.url.contains(ROCX_DICTS_COMMIT),
        "catalog URL `{}` must be pinned to a commit SHA",
        file.url
    );
    assert_eq!(file.sha256.len(), 64);
    assert!(
        file.sha256
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')),
        "catalog sha256 for `{}` must be lowercase hex",
        file.url
    );
}

fn assert_catalog_spec_valid(spec: &crate::DownloadablePackSpec) {
    assert!(!spec.display_name.trim().is_empty());
    assert!(!spec.license.trim().is_empty());
    assert!(!spec.upstream.trim().is_empty());
    assert!(spec.approx_size_kb > 0);
    let parsed_tag =
        parse_strict_bcp47_tag(spec.language).expect("catalog language tag must be valid");
    assert_eq!(parsed_tag.as_str(), spec.language);

    match spec.kind {
        PackKind::Dictionary => {
            assert_eq!(spec.files.len(), 2);
            assert!(spec.files.iter().any(|f| f.role == PackFileRole::Aff));
            assert!(spec.files.iter().any(|f| f.role == PackFileRole::Dic));
            assert!(spec.members.is_empty());
        }
        PackKind::DictionaryBundle => {
            assert_eq!(spec.files.len(), 1);
            assert_eq!(spec.files[0].role, PackFileRole::BundleZip);
            assert!(!spec.members.is_empty());
            let mut seen_members = BTreeSet::new();
            for member in spec.members {
                assert!(seen_members.insert(member.language));
                assert!(!member.display_name.trim().is_empty());
                let parsed = parse_strict_bcp47_tag(member.language)
                    .expect("bundle member language tag must be valid");
                assert_eq!(parsed.as_str(), member.language);
            }
        }
        PackKind::Thesaurus => {
            assert_eq!(spec.files.len(), 1);
            assert_eq!(spec.files[0].role, PackFileRole::ThesaurusDat);
            assert!(spec.members.is_empty());
        }
    }
    for file in spec.files {
        assert_catalog_file_valid(file);
    }
}

#[test]
fn extended_catalog_entries_have_unique_ids_valid_tags_and_pinned_urls() {
    assert_eq!(EXTENDED_PACK_CATALOG.len(), 25);
    let mut seen_ids = BTreeSet::new();
    for spec in EXTENDED_PACK_CATALOG {
        assert!(
            seen_ids.insert(spec.id),
            "duplicate catalog id `{}`",
            spec.id
        );
        assert_catalog_spec_valid(spec);
    }

    assert!(find_catalog_pack("dict-de-DE").is_some());
    assert!(find_catalog_pack("dict-ko-KR").is_some());
    assert!(find_catalog_pack("pack-br-indigenous").is_some());
    assert!(find_catalog_pack("pack-na-indigenous").is_some());
    assert!(find_catalog_pack("thes-de").is_some());
    assert!(find_catalog_pack("does-not-exist").is_none());
    assert_eq!(
        catalog_language_display_name("pt-BR"),
        Some("Português (Brasil)")
    );
    assert_eq!(catalog_language_display_name("ko-KR"), Some("한국어"));
    assert_eq!(catalog_language_display_name("yrl-BR"), Some("Nheengatu"));
    assert_eq!(catalog_language_display_name("gug"), Some("Guaraní"));
    assert_eq!(catalog_language_display_name("nv-US"), Some("Navajo"));
    assert_eq!(catalog_language_display_name("chr-US"), Some("Cherokee"));
    assert_eq!(catalog_language_display_name("iu-CA"), Some("Inuktitut"));
    assert_eq!(catalog_language_display_name("quc-GT"), Some("K'iche'"));
    assert_eq!(catalog_language_display_name("xx-XX"), None);
}

#[test]
fn validate_catalog_url_rejects_untrusted_and_malformed_urls() {
    validate_catalog_url(
            "https://raw.githubusercontent.com/wooorm/dictionaries/8cfea406b505e4d7df52d5a19bce525df98c54ab/dictionaries/de/index.aff",
        )
        .expect("trusted URL allowed");

    for bad in [
        "http://raw.githubusercontent.com/a/b/c",
        "https://example.com/a/b",
        "https://raw.githubusercontent.com/",
        "https://raw.githubusercontent.com/user@evil.com/a",
        "https://raw.githubusercontent.com/a/../b",
        "https://raw.githubusercontent.com/a\\b",
        "https://raw.githubusercontent.com/a b",
        "https://raw.githubusercontent.com/a\nb",
        "https://raw.githubusercontent.com/a#frag",
    ] {
        assert!(
            matches!(
                validate_catalog_url(bad),
                Err(ProofError::InvalidDictionary(_))
            ),
            "expected rejection for `{bad}`"
        );
    }
}

#[test]
fn decode_hunspell_bytes_supports_utf8_bom_legacy_set_and_limits() {
    let utf8 = decode_hunspell_bytes("\u{FEFF}SET UTF-8\n1\nhello\n".as_bytes(), 1024)
        .expect("UTF-8 BOM decoded");
    assert!(utf8.starts_with("SET UTF-8"));

    let iso1 =
        decode_hunspell_bytes(b"SET ISO8859-1\n1\ncaf\xE9\n", 1024).expect("ISO8859-1 decoded");
    assert!(iso1.contains("café"));

    let iso2 = decode_hunspell_bytes(b"SET ISO8859-2\n1\n\xB3\n", 1024).expect("ISO8859-2 decoded");
    assert!(iso2.contains('ł'));

    assert!(matches!(
        decode_hunspell_bytes(&[0xFF, 0xFE, 0xFD], 1024),
        Err(ProofError::InvalidDictionary(_))
    ));
    assert!(matches!(
        decode_hunspell_bytes(b"12345", 4),
        Err(ProofError::ResourceLimitExceeded(_))
    ));
}
