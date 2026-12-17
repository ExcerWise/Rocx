use std::io::{Cursor, Write as _};

use rocx_contracts::{EngineError, ResourceLimits};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use super::{
    HWPX_MIME, HWPX_ODF_MANIFEST_NS, HWPX_OPF_NS, HwpxWriteEntry, read_hwpx_zip_bounded,
    sniff_hwpx_zip_magic, write_hwpx_zip,
};
use crate::limits::MAX_HWPX_SECTIONS;
use crate::{CancellationToken, IoError};

fn minimal_entries<'a>() -> [HwpxWriteEntry<'a>; 2] {
    [
        HwpxWriteEntry {
            path: "Contents/section0.xml",
            bytes: b"<hs:sec/>",
            media_type: "application/xml",
        },
        HwpxWriteEntry {
            path: "Contents/header.xml",
            bytes: b"<hh:head/>",
            media_type: "application/xml",
        },
    ]
}

fn build_raw_zip(entries: &[(&str, &[u8], CompressionMethod)]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let mut opts = SimpleFileOptions::default().large_file(false);
        for (name, bytes, method) in entries {
            opts = opts.compression_method(*method);
            writer.start_file(*name, opts).expect("start_file");
            writer.write_all(bytes).expect("write_all");
        }
        writer.finish().expect("finish");
    }
    cursor.into_inner()
}

#[test]
fn write_hwpx_zip_places_stored_mimetype_at_entry_zero_deterministically() {
    let limits = ResourceLimits::DEFAULT;
    let cancel = CancellationToken::new();

    let out_a = write_hwpx_zip(&minimal_entries(), &limits, &cancel).expect("write hwpx zip");
    let reversed = [minimal_entries()[1], minimal_entries()[0]];
    let out_b = write_hwpx_zip(&reversed, &limits, &cancel).expect("write hwpx zip deterministic");
    assert_eq!(out_a, out_b, "HWPX ZIP output must be deterministic");

    assert!(out_a.len() >= 38 + HWPX_MIME.len());
    assert_eq!(&out_a[0..4], b"PK\x03\x04");
    assert_eq!(u16::from_le_bytes([out_a[8], out_a[9]]), 0);
    assert_eq!(u16::from_le_bytes([out_a[26], out_a[27]]), 8);
    assert_eq!(
        u16::from_le_bytes([out_a[28], out_a[29]]),
        0,
        "entry 0 mimetype local header extra-field length must be 0"
    );
    assert_eq!(&out_a[30..38], b"mimetype");
    assert_eq!(&out_a[38..38 + HWPX_MIME.len()], HWPX_MIME.as_bytes());
    assert!(sniff_hwpx_zip_magic(&out_a));

    let archive = read_hwpx_zip_bounded(&out_a, &limits, &cancel).expect("read hwpx back");
    assert_eq!(
        archive.section_paths,
        vec!["Contents/section0.xml".to_owned()]
    );
    assert_eq!(
        archive
            .entries
            .get("Contents/header.xml")
            .map(Vec::as_slice),
        Some(b"<hh:head/>".as_slice())
    );
    assert_eq!(
        archive
            .manifest_media_types
            .get("Contents/section0.xml")
            .map(String::as_str),
        Some("application/xml")
    );
}

#[test]
fn write_hwpx_zip_deduplicates_entries_and_validates_explicit_mimetype() {
    let limits = ResourceLimits::DEFAULT;
    let cancel = CancellationToken::new();

    let entries = [
        HwpxWriteEntry {
            path: "mimetype",
            bytes: HWPX_MIME.as_bytes(),
            media_type: HWPX_MIME,
        },
        HwpxWriteEntry {
            path: "Contents/header.xml",
            bytes: b"<hh:head/>",
            media_type: "application/xml",
        },
        HwpxWriteEntry {
            path: "/Contents/section0.xml",
            bytes: b"<hs:sec old=\"1\"/>",
            media_type: "application/xml",
        },
        HwpxWriteEntry {
            path: "Contents/section0.xml",
            bytes: b"<hs:sec new=\"1\"/>",
            media_type: "application/xml",
        },
    ];
    let out = write_hwpx_zip(&entries, &limits, &cancel).expect("deduplicated write");
    let parsed = read_hwpx_zip_bounded(&out, &limits, &cancel).expect("read back");
    assert_eq!(
        parsed
            .entries
            .get("Contents/section0.xml")
            .map(Vec::as_slice),
        Some(b"<hs:sec new=\"1\"/>".as_slice())
    );

    let bad_mime = [
        HwpxWriteEntry {
            path: "mimetype",
            bytes: b"application/vnd.oasis.opendocument.text",
            media_type: "text/plain",
        },
        HwpxWriteEntry {
            path: "Contents/header.xml",
            bytes: b"<hh:head/>",
            media_type: "application/xml",
        },
    ];
    assert!(matches!(
        write_hwpx_zip(&bad_mime, &limits, &cancel),
        Err(IoError::InvalidInput(_))
    ));
}

#[test]
fn sniff_hwpx_zip_magic_handles_truncated_extra_deflated_and_non_hwpx() {
    assert!(!sniff_hwpx_zip_magic(&[]));
    assert!(!sniff_hwpx_zip_magic(b"PK\x03\x04"));
    assert!(!sniff_hwpx_zip_magic(&[0u8; 100]));

    let mime_len = u32::try_from(HWPX_MIME.len()).expect("mime len fits u32");
    let mut with_extra = Vec::new();
    with_extra.extend_from_slice(b"PK\x03\x04");
    with_extra.extend_from_slice(&[0u8; 4]);
    with_extra.extend_from_slice(&0u16.to_le_bytes());
    with_extra.extend_from_slice(&[0u8; 8]);
    with_extra.extend_from_slice(&mime_len.to_le_bytes());
    with_extra.extend_from_slice(&mime_len.to_le_bytes());
    with_extra.extend_from_slice(&8u16.to_le_bytes());
    with_extra.extend_from_slice(&4u16.to_le_bytes());
    with_extra.extend_from_slice(b"mimetype");
    with_extra.extend_from_slice(&[0u8; 4]);
    with_extra.extend_from_slice(HWPX_MIME.as_bytes());
    assert!(sniff_hwpx_zip_magic(&with_extra));

    let mut deflated = with_extra.clone();
    deflated[8..10].copy_from_slice(&8u16.to_le_bytes());
    assert!(!sniff_hwpx_zip_magic(&deflated));

    let mut huge_extra = with_extra.clone();
    huge_extra[28..30].copy_from_slice(&2000u16.to_le_bytes());
    assert!(!sniff_hwpx_zip_magic(&huge_extra));

    let odt_zip = build_raw_zip(&[(
        "mimetype",
        b"application/vnd.oasis.opendocument.text",
        CompressionMethod::Stored,
    )]);
    assert!(!sniff_hwpx_zip_magic(&odt_zip));

    let epub_zip = build_raw_zip(&[(
        "mimetype",
        b"application/epub+zip",
        CompressionMethod::Stored,
    )]);
    assert!(!sniff_hwpx_zip_magic(&epub_zip));
}

#[test]
fn read_hwpx_resolves_opf_spine_order_and_numeric_fallback() {
    let limits = ResourceLimits::DEFAULT;
    let cancel = CancellationToken::new();

    // Spine explicitly orders section1 before section0 and includes header (which is skipped)
    let hpf = format!(
        "<opf:package xmlns:opf=\"{HWPX_OPF_NS}\">\
             <opf:manifest>\
               <opf:item id=\"header\" href=\"header.xml\"/>\
               <opf:item id=\"sec0\" href=\"section0.xml\"/>\
               <opf:item id=\"sec1\" href=\"Contents/section1.xml\"/>\
             </opf:manifest>\
             <opf:spine>\
               <opf:itemref idref=\"header\"/>\
               <opf:itemref idref=\"sec1\"/>\
               <opf:itemref idref=\"sec0\"/>\
             </opf:spine>\
             </opf:package>"
    );
    let zip = build_raw_zip(&[
        ("mimetype", HWPX_MIME.as_bytes(), CompressionMethod::Stored),
        (
            "Contents/header.xml",
            b"<hh:head/>",
            CompressionMethod::Deflated,
        ),
        (
            "Contents/section0.xml",
            b"<hs:sec id=\"0\"/>",
            CompressionMethod::Deflated,
        ),
        (
            "Contents/section1.xml",
            b"<hs:sec id=\"1\"/>",
            CompressionMethod::Deflated,
        ),
        (
            "Contents/content.hpf",
            hpf.as_bytes(),
            CompressionMethod::Deflated,
        ),
    ]);
    let archive = read_hwpx_zip_bounded(&zip, &limits, &cancel).expect("read spine archive");
    assert_eq!(
        archive.section_paths,
        vec![
            "Contents/section1.xml".to_owned(),
            "Contents/section0.xml".to_owned()
        ]
    );

    // Fallback without content.hpf sorts section2 before section10 numerically
    let fallback_zip = build_raw_zip(&[
        (
            "Contents/header.xml",
            b"<hh:head/>",
            CompressionMethod::Deflated,
        ),
        (
            "Contents/section10.xml",
            b"<hs:sec/>",
            CompressionMethod::Deflated,
        ),
        (
            "Contents/section2.xml",
            b"<hs:sec/>",
            CompressionMethod::Deflated,
        ),
        (
            "Contents/section0.xml",
            b"<hs:sec/>",
            CompressionMethod::Deflated,
        ),
    ]);
    let fallback =
        read_hwpx_zip_bounded(&fallback_zip, &limits, &cancel).expect("read fallback archive");
    assert_eq!(
        fallback.section_paths,
        vec![
            "Contents/section0.xml".to_owned(),
            "Contents/section2.xml".to_owned(),
            "Contents/section10.xml".to_owned(),
        ]
    );
}

#[test]
fn read_hwpx_rejects_encrypted_traversal_missing_header_missing_section_and_zip_bomb() {
    let limits = ResourceLimits::DEFAULT;
    let cancel = CancellationToken::new();

    // OLE2 rejected as encrypted
    let ole2 = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0x00];
    assert!(
        read_hwpx_zip_bounded(&ole2, &limits, &cancel)
            .unwrap_err()
            .is_encrypted_document()
    );

    // Manifest <encryption-data> rejected
    let enc_manifest = format!(
        "<manifest:manifest xmlns:manifest=\"{HWPX_ODF_MANIFEST_NS}\">\
             <manifest:file-entry manifest:full-path=\"/\" manifest:media-type=\"{HWPX_MIME}\"/>\
             <manifest:file-entry manifest:full-path=\"Contents/section0.xml\" manifest:media-type=\"application/xml\">\
             <manifest:encryption-data manifest:checksum-type=\"SHA256\"/></manifest:file-entry></manifest:manifest>"
    );
    let enc_zip = build_raw_zip(&[
        ("mimetype", HWPX_MIME.as_bytes(), CompressionMethod::Stored),
        (
            "Contents/header.xml",
            b"<hh:head/>",
            CompressionMethod::Deflated,
        ),
        (
            "Contents/section0.xml",
            b"<hs:sec/>",
            CompressionMethod::Deflated,
        ),
        (
            "META-INF/manifest.xml",
            enc_manifest.as_bytes(),
            CompressionMethod::Deflated,
        ),
    ]);
    assert_eq!(
        read_hwpx_zip_bounded(&enc_zip, &limits, &cancel).unwrap_err(),
        IoError::Engine(EngineError::EncryptedDocumentUnsupported)
    );

    // Path traversal in ZIP entry name rejected by read_zip_bounded
    let traversal_zip = build_raw_zip(&[
        ("mimetype", HWPX_MIME.as_bytes(), CompressionMethod::Stored),
        ("../evil.xml", b"<x/>", CompressionMethod::Deflated),
        (
            "Contents/header.xml",
            b"<hh:head/>",
            CompressionMethod::Deflated,
        ),
        (
            "Contents/section0.xml",
            b"<hs:sec/>",
            CompressionMethod::Deflated,
        ),
    ]);
    assert!(matches!(
        read_hwpx_zip_bounded(&traversal_zip, &limits, &cancel),
        Err(IoError::Store(_))
    ));

    // Path traversal in content.hpf href rejected
    let bad_hpf = format!(
        "<opf:package xmlns:opf=\"{HWPX_OPF_NS}\">\
             <opf:manifest><opf:item id=\"sec0\" href=\"../../evil.xml\"/></opf:manifest>\
             <opf:spine><opf:itemref idref=\"sec0\"/></opf:spine></opf:package>"
    );
    let bad_hpf_zip = build_raw_zip(&[
        (
            "Contents/header.xml",
            b"<hh:head/>",
            CompressionMethod::Deflated,
        ),
        (
            "Contents/section0.xml",
            b"<hs:sec/>",
            CompressionMethod::Deflated,
        ),
        (
            "Contents/content.hpf",
            bad_hpf.as_bytes(),
            CompressionMethod::Deflated,
        ),
    ]);
    assert!(matches!(
        read_hwpx_zip_bounded(&bad_hpf_zip, &limits, &cancel),
        Err(IoError::Store(_))
    ));

    // Wrong mimetype rejected as UnsupportedFormat
    let wrong_mime_zip = build_raw_zip(&[
        (
            "mimetype",
            b"application/epub+zip",
            CompressionMethod::Stored,
        ),
        (
            "Contents/header.xml",
            b"<hh:head/>",
            CompressionMethod::Deflated,
        ),
        (
            "Contents/section0.xml",
            b"<hs:sec/>",
            CompressionMethod::Deflated,
        ),
    ]);
    assert!(matches!(
        read_hwpx_zip_bounded(&wrong_mime_zip, &limits, &cancel),
        Err(IoError::UnsupportedFormat(_))
    ));

    // Missing Contents/header.xml rejected
    let no_header_zip = build_raw_zip(&[(
        "Contents/section0.xml",
        b"<hs:sec/>",
        CompressionMethod::Deflated,
    )]);
    assert!(matches!(
        read_hwpx_zip_bounded(&no_header_zip, &limits, &cancel),
        Err(IoError::InvalidInput(_))
    ));

    // Missing sections rejected
    let no_section_zip = build_raw_zip(&[(
        "Contents/header.xml",
        b"<hh:head/>",
        CompressionMethod::Deflated,
    )]);
    assert!(matches!(
        read_hwpx_zip_bounded(&no_section_zip, &limits, &cancel),
        Err(IoError::InvalidInput(_))
    ));

    // Zip bomb / inflate ratio rejected
    let zeroes = vec![0u8; 5 * 1024 * 1024];
    let bomb_zip = build_raw_zip(&[
        ("mimetype", HWPX_MIME.as_bytes(), CompressionMethod::Stored),
        (
            "Contents/header.xml",
            b"<hh:head/>",
            CompressionMethod::Deflated,
        ),
        (
            "Contents/section0.xml",
            &zeroes,
            CompressionMethod::Deflated,
        ),
    ]);
    let tight_limits = ResourceLimits {
        max_part_bytes: 1024 * 1024,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        read_hwpx_zip_bounded(&bomb_zip, &tight_limits, &cancel),
        Err(IoError::LimitExceeded(_))
    ));
}

#[test]
fn enforces_cancellation_and_section_and_entry_limits() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(
        write_hwpx_zip(&minimal_entries(), &ResourceLimits::DEFAULT, &cancel).unwrap_err(),
        IoError::Cancelled
    );
    assert_eq!(
        read_hwpx_zip_bounded(b"PK\x03\x04", &ResourceLimits::DEFAULT, &cancel).unwrap_err(),
        IoError::Cancelled
    );

    let active = CancellationToken::new();
    let tiny_pkg = ResourceLimits {
        max_package_bytes: 16,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        write_hwpx_zip(&minimal_entries(), &tiny_pkg, &active),
        Err(IoError::LimitExceeded(_))
    ));
    let valid =
        write_hwpx_zip(&minimal_entries(), &ResourceLimits::DEFAULT, &active).expect("valid");
    assert!(matches!(
        read_hwpx_zip_bounded(&valid, &tiny_pkg, &active),
        Err(IoError::LimitExceeded(_))
    ));

    let few_entries = ResourceLimits {
        max_package_entries: 2,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        write_hwpx_zip(&minimal_entries(), &few_entries, &active),
        Err(IoError::LimitExceeded(_))
    ));

    // More than MAX_HWPX_SECTIONS rejected
    let mut many_sections: Vec<(String, Vec<u8>)> = Vec::with_capacity(MAX_HWPX_SECTIONS + 2);
    many_sections.push(("Contents/header.xml".to_owned(), b"<hh:head/>".to_vec()));
    for idx in 0..=MAX_HWPX_SECTIONS {
        many_sections.push((format!("Contents/section{idx}.xml"), b"<hs:sec/>".to_vec()));
    }
    let borrowed: Vec<(&str, &[u8], CompressionMethod)> = many_sections
        .iter()
        .map(|(p, b)| (p.as_str(), b.as_slice(), CompressionMethod::Deflated))
        .collect();
    let too_many_sec_zip = build_raw_zip(&borrowed);
    assert!(matches!(
        read_hwpx_zip_bounded(&too_many_sec_zip, &ResourceLimits::DEFAULT, &active),
        Err(IoError::LimitExceeded(_))
    ));
}

fn build_minimal_ole2_cfb(stream_names: &[&[u8]]) -> Vec<u8> {
    let mut buf = vec![0u8; 1024];
    buf[0..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
    buf[0x1A..0x1C].copy_from_slice(&3u16.to_le_bytes()); // major version 3
    buf[0x1C..0x1E].copy_from_slice(&0xFFFEu16.to_le_bytes()); // byte order
    buf[0x1E..0x20].copy_from_slice(&9u16.to_le_bytes()); // 512-byte sectors
    buf[0x20..0x22].copy_from_slice(&6u16.to_le_bytes()); // 64-byte mini sectors
    buf[0x30..0x34].copy_from_slice(&0u32.to_le_bytes()); // first_dir_sector = 0 -> offset 512
    for (slot, name) in stream_names.iter().take(4).enumerate() {
        let entry = &mut buf[512 + slot * 128..512 + (slot + 1) * 128];
        for (i, &b) in name.iter().enumerate() {
            entry[i * 2] = b;
        }
        let name_bytes_len = u16::try_from(name.len() * 2 + 2).expect("name len fits u16");
        entry[64..66].copy_from_slice(&name_bytes_len.to_le_bytes());
        entry[66] = 2; // ENTRY_TYPE_STREAM
    }
    buf
}

#[test]
fn skips_non_xml_spine_items_allows_unembedded_external_manifest_and_flags_hwp5() {
    let cancel = CancellationToken::new();
    let limits = ResourceLimits::DEFAULT;

    // 1. Spine referencing Scripts/headerScripts.js alongside Contents/section0.xml
    let hpf_with_scripts = format!(
        "<opf:package xmlns:opf=\"{HWPX_OPF_NS}\">\
             <opf:manifest>\
             <opf:item id=\"header\" href=\"Contents/header.xml\" media-type=\"application/xml\"/>\
             <opf:item id=\"section0\" href=\"Contents/section0.xml\" media-type=\"application/xml\"/>\
             <opf:item id=\"headersc\" href=\"Scripts/headerScripts.js\" media-type=\"application/x-javascript ;charset=utf-16\"/>\
             <opf:item id=\"settings\" href=\"settings.xml\" media-type=\"application/xml\"/>\
             </opf:manifest>\
             <opf:spine>\
             <opf:itemref idref=\"header\"/>\
             <opf:itemref idref=\"section0\" linear=\"yes\"/>\
             <opf:itemref idref=\"headersc\"/>\
             <opf:itemref idref=\"settings\"/>\
             </opf:spine></opf:package>"
    );
    let scripts_zip = build_raw_zip(&[
        ("mimetype", HWPX_MIME.as_bytes(), CompressionMethod::Stored),
        (
            "Contents/header.xml",
            b"<hh:head/>",
            CompressionMethod::Deflated,
        ),
        (
            "Contents/section0.xml",
            b"<hs:sec/>",
            CompressionMethod::Deflated,
        ),
        (
            "Scripts/headerScripts.js",
            b"function init() {}",
            CompressionMethod::Deflated,
        ),
        (
            "settings.xml",
            b"<ha:HWPApplicationSetting/>",
            CompressionMethod::Deflated,
        ),
        (
            "Contents/content.hpf",
            hpf_with_scripts.as_bytes(),
            CompressionMethod::Deflated,
        ),
    ]);
    let parsed_scripts = read_hwpx_zip_bounded(&scripts_zip, &limits, &cancel)
        .expect("scripts in spine should be skipped cleanly");
    assert_eq!(parsed_scripts.section_paths, vec!["Contents/section0.xml"]);
    assert_eq!(
        parsed_scripts.skipped_spine_items,
        vec!["Scripts/headerScripts.js"]
    );

    // 2. Non-embedded (isEmbeded="0") Windows path in manifest allowed; embedded/spine forbidden
    let hpf_unembedded = format!(
        "<opf:package xmlns:opf=\"{HWPX_OPF_NS}\">\
             <opf:manifest>\
             <opf:item id=\"image1\" href=\"C:\\Temp\\Hnc\\BinData\\EMB001.jpg\" media-type=\"image/jpg\" isEmbeded=\"0\"/>\
             <opf:item id=\"header\" href=\"Contents/header.xml\" media-type=\"application/xml\"/>\
             <opf:item id=\"section0\" href=\"Contents/section0.xml\" media-type=\"application/xml\"/>\
             </opf:manifest>\
             <opf:spine>\
             <opf:itemref idref=\"header\"/>\
             <opf:itemref idref=\"section0\"/>\
             </opf:spine></opf:package>"
    );
    let unembedded_zip = build_raw_zip(&[
        ("mimetype", HWPX_MIME.as_bytes(), CompressionMethod::Stored),
        (
            "Contents/header.xml",
            b"<hh:head/>",
            CompressionMethod::Deflated,
        ),
        (
            "Contents/section0.xml",
            b"<hs:sec/>",
            CompressionMethod::Deflated,
        ),
        (
            "Contents/content.hpf",
            hpf_unembedded.as_bytes(),
            CompressionMethod::Deflated,
        ),
    ]);
    let parsed_unembedded = read_hwpx_zip_bounded(&unembedded_zip, &limits, &cancel)
        .expect("isEmbeded=0 external manifest item must be ignored safely");
    assert_eq!(
        parsed_unembedded.section_paths,
        vec!["Contents/section0.xml"]
    );

    let hpf_unembedded_in_spine = format!(
        "<opf:package xmlns:opf=\"{HWPX_OPF_NS}\">\
             <opf:manifest>\
             <opf:item id=\"ext\" href=\"C:\\Temp\\evil.xml\" media-type=\"application/xml\" isEmbeded=\"0\"/>\
             <opf:item id=\"header\" href=\"Contents/header.xml\" media-type=\"application/xml\"/>\
             </opf:manifest>\
             <opf:spine><opf:itemref idref=\"header\"/><opf:itemref idref=\"ext\"/></opf:spine></opf:package>"
    );
    let spine_ext_zip = build_raw_zip(&[
        (
            "Contents/header.xml",
            b"<hh:head/>",
            CompressionMethod::Deflated,
        ),
        (
            "Contents/section0.xml",
            b"<hs:sec/>",
            CompressionMethod::Deflated,
        ),
        (
            "Contents/content.hpf",
            hpf_unembedded_in_spine.as_bytes(),
            CompressionMethod::Deflated,
        ),
    ]);
    assert!(matches!(
        read_hwpx_zip_bounded(&spine_ext_zip, &limits, &cancel),
        Err(IoError::InvalidInput(_))
    ));

    let hpf_embedded_windows_path = format!(
        "<opf:package xmlns:opf=\"{HWPX_OPF_NS}\">\
             <opf:manifest>\
             <opf:item id=\"evil\" href=\"C:\\Temp\\evil.jpg\" media-type=\"image/jpg\" isEmbeded=\"1\"/>\
             <opf:item id=\"sec0\" href=\"Contents/section0.xml\" media-type=\"application/xml\"/>\
             </opf:manifest>\
             <opf:spine><opf:itemref idref=\"sec0\"/></opf:spine></opf:package>"
    );
    let embedded_win_zip = build_raw_zip(&[
        (
            "Contents/header.xml",
            b"<hh:head/>",
            CompressionMethod::Deflated,
        ),
        (
            "Contents/section0.xml",
            b"<hs:sec/>",
            CompressionMethod::Deflated,
        ),
        (
            "Contents/content.hpf",
            hpf_embedded_windows_path.as_bytes(),
            CompressionMethod::Deflated,
        ),
    ]);
    assert!(matches!(
        read_hwpx_zip_bounded(&embedded_win_zip, &limits, &cancel),
        Err(IoError::Store(_))
    ));

    // 3. Legacy HWP v5 OLE2 vs encrypted/bare OLE2
    let hwp5_cfb = build_minimal_ole2_cfb(&[b"FileHeader", b"DocInfo"]);
    assert!(matches!(
        read_hwpx_zip_bounded(&hwp5_cfb, &limits, &cancel),
        Err(IoError::UnsupportedFormat(_))
    ));

    let encrypted_cfb = build_minimal_ole2_cfb(&[b"FileHeader", b"DocInfo", b"EncryptedPackage"]);
    assert_eq!(
        read_hwpx_zip_bounded(&encrypted_cfb, &limits, &cancel).unwrap_err(),
        IoError::Engine(EngineError::EncryptedDocumentUnsupported)
    );
}
