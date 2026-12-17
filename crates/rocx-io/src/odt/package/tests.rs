use std::io::{Cursor, Write as _};

use rocx_contracts::{EngineError, ResourceLimits};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use super::{
    ODF_MANIFEST_NS, ODT_MIME, OdtWriteEntry, read_odt_package, sniff_odt_zip_magic, write_odt_zip,
};
use crate::{CancellationToken, IoError};

fn minimal_entries<'a>() -> [OdtWriteEntry<'a>; 2] {
    [
        OdtWriteEntry {
            path: "styles.xml",
            bytes: b"<office:document-styles/>",
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: b"<office:document-content/>",
            media_type: "text/xml",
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
fn write_odt_zip_places_stored_mimetype_at_entry_zero_with_zero_extra_len() {
    let limits = ResourceLimits::DEFAULT;
    let cancel = CancellationToken::new();

    let out_a = write_odt_zip(&minimal_entries(), &limits, &cancel).expect("write odt zip");
    let reversed = [minimal_entries()[1], minimal_entries()[0]];
    let out_b = write_odt_zip(&reversed, &limits, &cancel).expect("write odt zip deterministic");
    assert_eq!(out_a, out_b, "ODT ZIP output must be deterministic");

    assert!(out_a.len() >= 38 + ODT_MIME.len());
    assert_eq!(&out_a[0..4], b"PK\x03\x04");
    assert_eq!(u16::from_le_bytes([out_a[8], out_a[9]]), 0);
    assert_eq!(u16::from_le_bytes([out_a[26], out_a[27]]), 8);
    assert_eq!(
        u16::from_le_bytes([out_a[28], out_a[29]]),
        0,
        "entry 0 mimetype local header extra-field length must be 0"
    );
    assert_eq!(&out_a[30..38], b"mimetype");
    assert_eq!(&out_a[38..38 + ODT_MIME.len()], ODT_MIME.as_bytes());
    assert!(sniff_odt_zip_magic(&out_a));

    let archive = read_odt_package(&out_a, &limits, &cancel).expect("read odt zip back");
    assert_eq!(
        archive.entries.get("content.xml").map(Vec::as_slice),
        Some(b"<office:document-content/>".as_slice())
    );
    assert_eq!(
        archive
            .manifest_media_types
            .get("content.xml")
            .map(String::as_str),
        Some("text/xml")
    );
    assert_eq!(
        archive
            .manifest_media_types
            .get("styles.xml")
            .map(String::as_str),
        Some("text/xml")
    );
}

#[test]
fn write_odt_zip_deduplicates_entries_and_validates_explicit_mimetype() {
    let limits = ResourceLimits::DEFAULT;
    let cancel = CancellationToken::new();

    let entries = [
        OdtWriteEntry {
            path: "mimetype",
            bytes: ODT_MIME.as_bytes(),
            media_type: ODT_MIME,
        },
        OdtWriteEntry {
            path: "/content.xml",
            bytes: b"<old/>",
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: b"<new/>",
            media_type: "text/xml",
        },
    ];
    let out = write_odt_zip(&entries, &limits, &cancel).expect("deduplicated write");
    let parsed = read_odt_package(&out, &limits, &cancel).expect("read back");
    assert_eq!(
        parsed.entries.get("content.xml").map(Vec::as_slice),
        Some(b"<new/>".as_slice())
    );

    let bad_mime = [
        OdtWriteEntry {
            path: "mimetype",
            bytes: b"application/vnd.oasis.opendocument.spreadsheet",
            media_type: "text/plain",
        },
        OdtWriteEntry {
            path: "content.xml",
            bytes: b"<c/>",
            media_type: "text/xml",
        },
    ];
    assert!(matches!(
        write_odt_zip(&bad_mime, &limits, &cancel),
        Err(IoError::InvalidInput(_))
    ));
}

#[test]
fn sniff_odt_zip_magic_handles_truncated_and_non_odt_headers() {
    assert!(!sniff_odt_zip_magic(&[]));
    assert!(!sniff_odt_zip_magic(b"PK\x03\x04"));
    assert!(!sniff_odt_zip_magic(&[0u8; 100]));

    // Valid synthetic header with extra_len = 4
    let mime_len = u32::try_from(ODT_MIME.len()).expect("mime len fits u32");
    let mut with_extra = Vec::new();
    with_extra.extend_from_slice(b"PK\x03\x04");
    with_extra.extend_from_slice(&[0u8; 4]);
    with_extra.extend_from_slice(&0u16.to_le_bytes()); // Stored
    with_extra.extend_from_slice(&[0u8; 8]); // time, date, crc32
    with_extra.extend_from_slice(&mime_len.to_le_bytes()); // compressed_size
    with_extra.extend_from_slice(&mime_len.to_le_bytes()); // uncompressed_size
    with_extra.extend_from_slice(&8u16.to_le_bytes()); // name_len = 8
    with_extra.extend_from_slice(&4u16.to_le_bytes()); // extra_len = 4
    with_extra.extend_from_slice(b"mimetype");
    with_extra.extend_from_slice(&[0u8; 4]);
    with_extra.extend_from_slice(ODT_MIME.as_bytes());
    assert!(sniff_odt_zip_magic(&with_extra));

    // `.ott` template MIME shares the ODT_MIME prefix and must NOT sniff as ODT
    let ott_mime = b"application/vnd.oasis.opendocument.text-template";
    let ott_zip = build_raw_zip(&[("mimetype", ott_mime, CompressionMethod::Stored)]);
    assert!(!sniff_odt_zip_magic(&ott_zip));

    let mut ott_synth = with_extra.clone();
    let ott_len = u32::try_from(ott_mime.len()).expect("ott len fits u32");
    ott_synth[18..22].copy_from_slice(&ott_len.to_le_bytes());
    ott_synth[22..26].copy_from_slice(&ott_len.to_le_bytes());
    ott_synth.extend_from_slice(b"-template");
    assert!(!sniff_odt_zip_magic(&ott_synth));

    // Deflated mimetype must not sniff as stored entry-0 ODT magic
    let mut deflated = with_extra.clone();
    deflated[8..10].copy_from_slice(&8u16.to_le_bytes());
    assert!(!sniff_odt_zip_magic(&deflated));

    // Oversized extra_len > 1024 rejected safely
    let mut huge_extra = with_extra.clone();
    huge_extra[28..30].copy_from_slice(&2000u16.to_le_bytes());
    assert!(!sniff_odt_zip_magic(&huge_extra));

    // Wrong MIME payload rejected
    let ods = build_raw_zip(&[(
        "mimetype",
        b"application/vnd.oasis.opendocument.spreadsheet",
        CompressionMethod::Stored,
    )]);
    assert!(!sniff_odt_zip_magic(&ods));
}

#[test]
fn read_odt_package_rejects_encrypted_ole2_traversal_wrong_mime_and_missing_content() {
    let limits = ResourceLimits::DEFAULT;
    let cancel = CancellationToken::new();

    // OLE2 magic rejected as EncryptedDocumentUnsupported
    let ole2 = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0x00];
    assert!(
        read_odt_package(&ole2, &limits, &cancel)
            .unwrap_err()
            .is_encrypted_document()
    );

    // ZIP entry encryption bit rejected
    let mut zip_enc = write_odt_zip(&minimal_entries(), &limits, &cancel).expect("write base odt");
    let flags = u16::from_le_bytes([zip_enc[6], zip_enc[7]]) | 0x0001;
    zip_enc[6..8].copy_from_slice(&flags.to_le_bytes());
    let cd_pos = zip_enc
        .windows(4)
        .position(|w| w == b"PK\x01\x02")
        .expect("cd header");
    let cd_flags = u16::from_le_bytes([zip_enc[cd_pos + 8], zip_enc[cd_pos + 9]]) | 0x0001;
    zip_enc[cd_pos + 8..cd_pos + 10].copy_from_slice(&cd_flags.to_le_bytes());
    assert!(
        read_odt_package(&zip_enc, &limits, &cancel)
            .unwrap_err()
            .is_encrypted_document()
    );

    // <manifest:encryption-data> rejected
    let enc_manifest = format!(
        "<manifest:manifest xmlns:manifest=\"{ODF_MANIFEST_NS}\">\
             <manifest:file-entry manifest:full-path=\"/\" manifest:media-type=\"{ODT_MIME}\"/>\
             <manifest:file-entry manifest:full-path=\"content.xml\" manifest:media-type=\"text/xml\">\
             <manifest:encryption-data manifest:checksum-type=\"SHA256\"/></manifest:file-entry></manifest:manifest>"
    );
    let enc_manifest_zip = build_raw_zip(&[
        ("mimetype", ODT_MIME.as_bytes(), CompressionMethod::Stored),
        (
            "content.xml",
            b"<office:document-content/>",
            CompressionMethod::Deflated,
        ),
        (
            "META-INF/manifest.xml",
            enc_manifest.as_bytes(),
            CompressionMethod::Deflated,
        ),
    ]);
    assert_eq!(
        read_odt_package(&enc_manifest_zip, &limits, &cancel).unwrap_err(),
        IoError::Engine(EngineError::EncryptedDocumentUnsupported)
    );

    // Wrong mimetype (spreadsheet) rejected
    let ods_zip = build_raw_zip(&[
        (
            "mimetype",
            b"application/vnd.oasis.opendocument.spreadsheet",
            CompressionMethod::Stored,
        ),
        (
            "content.xml",
            b"<office:document-content/>",
            CompressionMethod::Deflated,
        ),
    ]);
    assert!(matches!(
        read_odt_package(&ods_zip, &limits, &cancel),
        Err(IoError::UnsupportedFormat(_))
    ));

    // Missing content.xml rejected
    let no_content_zip =
        build_raw_zip(&[("mimetype", ODT_MIME.as_bytes(), CompressionMethod::Stored)]);
    assert!(matches!(
        read_odt_package(&no_content_zip, &limits, &cancel),
        Err(IoError::InvalidInput(_))
    ));

    // Manifest path traversal rejected
    let bad_manifest = format!(
        "<manifest:manifest xmlns:manifest=\"{ODF_MANIFEST_NS}\">\
             <manifest:file-entry manifest:full-path=\"../evil.xml\" manifest:media-type=\"text/xml\"/>\
             </manifest:manifest>"
    );
    let bad_manifest_zip = build_raw_zip(&[
        ("mimetype", ODT_MIME.as_bytes(), CompressionMethod::Stored),
        (
            "content.xml",
            b"<office:document-content/>",
            CompressionMethod::Deflated,
        ),
        (
            "META-INF/manifest.xml",
            bad_manifest.as_bytes(),
            CompressionMethod::Deflated,
        ),
    ]);
    assert!(matches!(
        read_odt_package(&bad_manifest_zip, &limits, &cancel),
        Err(IoError::Store(_))
    ));

    // Manifest root full-path="/" with non-ODT media-type rejected as UnsupportedFormat
    let wrong_root_manifest = format!(
        "<manifest:manifest xmlns:manifest=\"{ODF_MANIFEST_NS}\">\
             <manifest:file-entry manifest:full-path=\"/\" manifest:media-type=\"application/vnd.oasis.opendocument.text-template\"/>\
             </manifest:manifest>"
    );
    let wrong_root_zip = build_raw_zip(&[
        (
            "content.xml",
            b"<office:document-content/>",
            CompressionMethod::Deflated,
        ),
        (
            "META-INF/manifest.xml",
            wrong_root_manifest.as_bytes(),
            CompressionMethod::Deflated,
        ),
    ]);
    assert!(matches!(
        read_odt_package(&wrong_root_zip, &limits, &cancel),
        Err(IoError::UnsupportedFormat(_))
    ));
}

#[test]
fn enforces_cancellation_and_limits_on_read_and_write() {
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert_eq!(
        write_odt_zip(&minimal_entries(), &ResourceLimits::DEFAULT, &cancel).unwrap_err(),
        IoError::Cancelled
    );
    assert_eq!(
        read_odt_package(b"PK\x03\x04", &ResourceLimits::DEFAULT, &cancel).unwrap_err(),
        IoError::Cancelled
    );

    let active = CancellationToken::new();
    let tiny_limits = ResourceLimits {
        max_package_bytes: 16,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        write_odt_zip(&minimal_entries(), &tiny_limits, &active),
        Err(IoError::LimitExceeded(_))
    ));
    let valid =
        write_odt_zip(&minimal_entries(), &ResourceLimits::DEFAULT, &active).expect("valid zip");
    assert!(matches!(
        read_odt_package(&valid, &tiny_limits, &active),
        Err(IoError::LimitExceeded(_))
    ));

    let few_entries = ResourceLimits {
        max_package_entries: 2,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        write_odt_zip(&minimal_entries(), &few_entries, &active),
        Err(IoError::LimitExceeded(_))
    ));

    let explicit_manifest = format!(
        "<manifest:manifest xmlns:manifest=\"{ODF_MANIFEST_NS}\">\
             <manifest:file-entry manifest:full-path=\"/\" manifest:media-type=\"{ODT_MIME}\"/>\
             <manifest:file-entry manifest:full-path=\"Pictures/\" manifest:media-type=\"\"/>\
             <manifest:file-entry manifest:full-path=\"content.xml\" manifest:media-type=\"text/xml\"/>\
             </manifest:manifest>"
    );
    let custom_manifest_entries = [
        OdtWriteEntry {
            path: "content.xml",
            bytes: b"<office:document-content/>",
            media_type: "text/xml",
        },
        OdtWriteEntry {
            path: "META-INF/manifest.xml",
            bytes: explicit_manifest.as_bytes(),
            media_type: "text/xml",
        },
    ];
    let custom_zip = write_odt_zip(&custom_manifest_entries, &ResourceLimits::DEFAULT, &active)
        .expect("write with explicit manifest");
    let parsed_custom =
        read_odt_package(&custom_zip, &ResourceLimits::DEFAULT, &active).expect("read");
    assert!(!parsed_custom.manifest_media_types.contains_key("Pictures/"));
    assert_eq!(
        parsed_custom
            .manifest_media_types
            .get("content.xml")
            .map(String::as_str),
        Some("text/xml")
    );
}
