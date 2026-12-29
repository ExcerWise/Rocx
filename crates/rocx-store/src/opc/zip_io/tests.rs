use std::io::{Cursor, Write};

use rocx_contracts::{EngineError, ResourceLimits};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use super::{
    METAFILE_RATIO_GRACE_BYTES, SMALL_ENTRY_RATIO_GRACE_BYTES, is_ole2_compound_binary,
    ratio_cap_bytes, read_zip_bounded, write_zip_deterministic,
};
use crate::errors::{PackageInvariantCode, StoreError};

fn build_single_entry_zip(name: &str, payload: &[u8], method: CompressionMethod) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    let mut writer = ZipWriter::new(&mut cursor);
    let opts = SimpleFileOptions::default().compression_method(method);
    writer.start_file(name, opts).expect("start_file");
    writer.write_all(payload).expect("write_all");
    writer.finish().expect("finish");
    cursor.into_inner()
}

fn patch_uncompressed_size_in_zip(bytes: &mut [u8], expected_orig: u32, patched: u32) {
    let orig_le = expected_orig.to_le_bytes();
    let patched_le = patched.to_le_bytes();

    assert_eq!(&bytes[0..4], b"PK\x03\x04", "expected local file header");
    assert_eq!(
        &bytes[22..26],
        &orig_le,
        "local header uncompressed_size mismatch"
    );
    bytes[22..26].copy_from_slice(&patched_le);

    let cd_pos = bytes
        .windows(4)
        .position(|w| w == b"PK\x01\x02")
        .expect("central directory header");
    assert_eq!(
        &bytes[cd_pos + 24..cd_pos + 28],
        &orig_le,
        "central header uncompressed_size mismatch"
    );
    bytes[cd_pos + 24..cd_pos + 28].copy_from_slice(&patched_le);
}

fn patch_compressed_size_in_zip(bytes: &mut [u8], spoofed_compressed: u32) {
    let spoofed_le = spoofed_compressed.to_le_bytes();
    assert_eq!(&bytes[0..4], b"PK\x03\x04", "expected local file header");
    bytes[18..22].copy_from_slice(&spoofed_le);

    let cd_pos = bytes
        .windows(4)
        .position(|w| w == b"PK\x01\x02")
        .expect("central directory header");
    bytes[cd_pos + 20..cd_pos + 24].copy_from_slice(&spoofed_le);
}

fn mark_entry_encrypted(bytes: &mut [u8]) {
    assert_eq!(&bytes[0..4], b"PK\x03\x04");
    let local_flags = u16::from_le_bytes([bytes[6], bytes[7]]) | 0x0001;
    bytes[6..8].copy_from_slice(&local_flags.to_le_bytes());

    let cd_pos = bytes
        .windows(4)
        .position(|w| w == b"PK\x01\x02")
        .expect("central directory header");
    let cd_flags = u16::from_le_bytes([bytes[cd_pos + 8], bytes[cd_pos + 9]]) | 0x0001;
    bytes[cd_pos + 8..cd_pos + 10].copy_from_slice(&cd_flags.to_le_bytes());
}

#[test]
fn zip_reader_blocks_deceptive_header_bomb_and_allows_tiny_high_ratio_xml() {
    let tiny_xml = "<w:p/>".repeat(700);
    assert!(
        tiny_xml.len() > 4000 && tiny_xml.len() < ResourceLimits::DEFAULT.inflate_ratio_floor_bytes
    );
    let tiny_zip = build_single_entry_zip(
        "word/document.xml",
        tiny_xml.as_bytes(),
        CompressionMethod::Deflated,
    );
    let pkg = read_zip_bounded(&tiny_zip, &ResourceLimits::DEFAULT)
        .expect("tiny high-ratio XML below 64 KiB floor must open");
    assert_eq!(
        pkg.get("word/document.xml").unwrap().bytes,
        tiny_xml.as_bytes()
    );

    // Above the 4 MiB small-entry grace, the configured 100:1 ratio applies again.
    let zeros = vec![0u8; 8 * 1024 * 1024];
    let ratio_bomb = build_single_entry_zip("word/bomb.bin", &zeros, CompressionMethod::Deflated);
    assert!(matches!(
        read_zip_bounded(&ratio_bomb, &ResourceLimits::DEFAULT),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));

    let payload = vec![b'A'; 4096];
    let mut deceptive =
        build_single_entry_zip("word/deceptive.xml", &payload, CompressionMethod::Deflated);
    patch_uncompressed_size_in_zip(&mut deceptive, payload.len() as u32, 16);
    assert_eq!(
        zip::ZipArchive::new(Cursor::new(&deceptive))
            .unwrap()
            .by_index_data(0)
            .unwrap()
            .size(),
        16
    );
    let small_limits = ResourceLimits {
        max_part_bytes: 1024,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        read_zip_bounded(&deceptive, &small_limits),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));

    let mut overstated =
        build_single_entry_zip("word/overstated.xml", &payload, CompressionMethod::Deflated);
    patch_uncompressed_size_in_zip(&mut overstated, payload.len() as u32, 1_000_000_000);
    assert!(matches!(
        read_zip_bounded(&overstated, &small_limits),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));

    // Spoofed compressed_size = 3_000_000 on a small ZIP expanding to 8 MiB must fail
    // against clamped remaining archive bytes without buffering up to max_part_bytes.
    let large_zeros = vec![0u8; 8 * 1024 * 1024];
    let mut spoofed_comp = build_single_entry_zip(
        "word/spoofed.xml",
        &large_zeros,
        CompressionMethod::Deflated,
    );
    assert!(spoofed_comp.len() < 16 * 1024);
    patch_compressed_size_in_zip(&mut spoofed_comp, 3_000_000);
    assert_eq!(
        zip::ZipArchive::new(Cursor::new(&spoofed_comp))
            .unwrap()
            .by_index_data(0)
            .unwrap()
            .compressed_size(),
        3_000_000
    );
    assert!(matches!(
        read_zip_bounded(&spoofed_comp, &ResourceLimits::DEFAULT),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));
}

#[test]
fn ratio_guard_grants_deflate_max_grace_to_small_entries_only() {
    let limits = ResourceLimits::DEFAULT;
    // Small entry: DEFLATE maximum ratio wins over the configured 100:1.
    assert_eq!(ratio_cap_bytes(1_000, &limits), 1_032_000);
    // Grace is capped at 4 MiB for general entries.
    assert_eq!(ratio_cap_bytes(10_000, &limits), 4 * 1024 * 1024);
    // Large entry: configured ratio dominates.
    assert_eq!(ratio_cap_bytes(100_000, &limits), 10_000_000);
    // Zero compressed size is treated as one byte.
    assert_eq!(ratio_cap_bytes(0, &limits), 1_032);
    // A more permissive configured ratio is never reduced by the grace.
    let lenient = ResourceLimits {
        max_inflate_ratio: 10_000,
        ..ResourceLimits::DEFAULT
    };
    assert_eq!(ratio_cap_bytes(1_000, &lenient), 10_000_000);

    // A ~1 MiB highly compressible metafile-like payload (ratio far above 100:1) opens.
    let zeros = vec![0u8; 1024 * 1024];
    let emf_like =
        build_single_entry_zip("word/media/image1.emf", &zeros, CompressionMethod::Deflated);
    let pkg = read_zip_bounded(&emf_like, &limits).expect("small high-ratio media opens");
    assert_eq!(
        pkg.get("word/media/image1.emf").unwrap().bytes.len(),
        zeros.len()
    );

    // Boundary: 4 MiB general entry opens; >4 MiB non-metafile high-ratio entry is rejected.
    let at_grace = vec![0u8; SMALL_ENTRY_RATIO_GRACE_BYTES];
    let at_zip =
        build_single_entry_zip("word/media/at.bin", &at_grace, CompressionMethod::Deflated);
    assert!(read_zip_bounded(&at_zip, &limits).is_ok());
    let over_grace = vec![0u8; SMALL_ENTRY_RATIO_GRACE_BYTES + 64 * 1024];
    let over_zip = build_single_entry_zip(
        "word/media/over.bin",
        &over_grace,
        CompressionMethod::Deflated,
    );
    assert!(matches!(
        read_zip_bounded(&over_zip, &limits),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));

    // Metafile parts (.emf/.wmf) permit up to 64 MiB high-ratio payloads (e.g. 54 MiB thumbnail.emf).
    let big_emf = vec![0u8; 55 * 1024 * 1024];
    let emf_zip = build_single_entry_zip(
        "docProps/thumbnail.emf",
        &big_emf,
        CompressionMethod::Deflated,
    );
    assert!(read_zip_bounded(&emf_zip, &limits).is_ok());
    let over_emf = vec![0u8; METAFILE_RATIO_GRACE_BYTES + 64 * 1024];
    let over_emf_zip =
        build_single_entry_zip("docProps/over.emf", &over_emf, CompressionMethod::Deflated);
    assert!(matches!(
        read_zip_bounded(&over_emf_zip, &limits),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));
}

#[test]
fn rejects_ole2_encrypted_docx_and_case_folded_duplicate_zip_entries() {
    let ole2 = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1padding";
    assert!(is_ole2_compound_binary(ole2));
    assert!(matches!(
        read_zip_bounded(ole2, &ResourceLimits::DEFAULT),
        Err(StoreError::Contract(
            EngineError::EncryptedDocumentUnsupported
        ))
    ));

    let mut encrypted =
        build_single_entry_zip("word/document.xml", b"<a/>", CompressionMethod::Stored);
    mark_entry_encrypted(&mut encrypted);
    assert!(matches!(
        read_zip_bounded(&encrypted, &ResourceLimits::DEFAULT),
        Err(StoreError::Contract(
            EngineError::EncryptedDocumentUnsupported
        ))
    ));

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        writer.start_file("word/Document.xml", opts).unwrap();
        writer.write_all(b"<a/>").unwrap();
        writer.start_file("word/document.xml", opts).unwrap();
        writer.write_all(b"<b/>").unwrap();
        writer.finish().unwrap();
    }
    assert!(matches!(
        read_zip_bounded(&cursor.into_inner(), &ResourceLimits::DEFAULT),
        Err(StoreError::PackageInvariant {
            code: PackageInvariantCode::DuplicatePartName,
            ..
        })
    ));

    let deterministic_a = write_zip_deterministic(&[
        ("word/document.xml".to_owned(), b"<a/>".as_slice()),
        ("[Content_Types].xml".to_owned(), b"<Types/>".as_slice()),
    ])
    .expect("deterministic zip write");
    let deterministic_b = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), b"<Types/>".as_slice()),
        ("word/document.xml".to_owned(), b"<a/>".as_slice()),
    ])
    .expect("deterministic zip write");
    assert_eq!(deterministic_a, deterministic_b);
}

#[test]
fn enforces_entry_count_package_bytes_traversal_and_directory_skip() {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        writer.add_directory("word/", opts).unwrap();
        writer.start_file("word/media/My Image.png", opts).unwrap();
        writer.write_all(b"pngbytes").unwrap();
        writer.start_file("word/document.xml", opts).unwrap();
        writer.write_all(b"<w:document/>").unwrap();
        writer.finish().unwrap();
    }
    let pkg = read_zip_bounded(&cursor.into_inner(), &ResourceLimits::DEFAULT).unwrap();
    assert_eq!(pkg.len(), 2);
    let img = pkg.get("word/media/My%20Image.png").unwrap();
    assert_eq!(img.raw_zip_name, "word/media/My Image.png");
    assert_eq!(img.bytes, b"pngbytes");

    let one_entry_cap = ResourceLimits {
        max_package_entries: 1,
        ..ResourceLimits::DEFAULT
    };
    let two_files = write_zip_deterministic(&[
        ("a.xml".to_owned(), b"<a/>".as_slice()),
        ("b.xml".to_owned(), b"<b/>".as_slice()),
    ])
    .unwrap();
    assert!(matches!(
        read_zip_bounded(&two_files, &one_entry_cap),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));

    let tiny_pkg_cap = ResourceLimits {
        max_package_bytes: 5,
        ..ResourceLimits::DEFAULT
    };
    assert!(matches!(
        read_zip_bounded(&two_files, &tiny_pkg_cap),
        Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
    ));

    let traversal = build_single_entry_zip("../evil.xml", b"<x/>", CompressionMethod::Stored);
    assert!(matches!(
        read_zip_bounded(&traversal, &ResourceLimits::DEFAULT),
        Err(StoreError::BadPartName(_))
    ));
}

#[test]
fn write_zip_deterministic_keeps_large_compressible_entry_readable_under_default_ratio_limit() {
    let payload = vec![0u8; 5 * 1024 * 1024];
    let zip = write_zip_deterministic(&[("word/media/large.emf".to_owned(), &payload)])
        .expect("write deterministic 5 MiB payload");
    let pkg = read_zip_bounded(&zip, &ResourceLimits::DEFAULT)
        .expect("read_zip_bounded must accept 5 MiB payload written by write_zip_deterministic");
    let entry = pkg
        .get("word/media/large.emf")
        .expect("large.emf entry present");
    assert_eq!(entry.bytes.len(), payload.len());
    assert_eq!(entry.bytes, payload);
}

fn patch_crc32_in_zip(bytes: &mut [u8], patched_crc: u32) {
    let crc_le = patched_crc.to_le_bytes();
    assert_eq!(&bytes[0..4], b"PK\x03\x04", "expected local file header");
    bytes[14..18].copy_from_slice(&crc_le);

    let cd_pos = bytes
        .windows(4)
        .position(|w| w == b"PK\x01\x02")
        .expect("central directory header");
    bytes[cd_pos + 16..cd_pos + 20].copy_from_slice(&crc_le);
}

#[test]
fn zip_reader_accepts_exact_length_entry_with_stale_or_zero_crc32() {
    let payload = b"\x89PNG\r\n\x1a\nfake-png-payload-bytes";
    for method in [CompressionMethod::Stored, CompressionMethod::Deflated] {
        let mut zip_bytes = build_single_entry_zip("word/media/image1.png", payload, method);
        patch_crc32_in_zip(&mut zip_bytes, 0);
        let pkg = read_zip_bounded(&zip_bytes, &ResourceLimits::DEFAULT)
            .expect("exact-length entry with zero CRC-32 must open");
        assert_eq!(pkg.get("word/media/image1.png").unwrap().bytes, payload);

        let mut stale = build_single_entry_zip("word/media/image1.png", payload, method);
        patch_crc32_in_zip(&mut stale, 0xDEAD_BEEF);
        let pkg2 = read_zip_bounded(&stale, &ResourceLimits::DEFAULT)
            .expect("exact-length entry with stale CRC-32 must open");
        assert_eq!(pkg2.get("word/media/image1.png").unwrap().bytes, payload);
    }

    // Mismatched declared uncompressed size + bad CRC-32 must still fail.
    let mut bad_size = build_single_entry_zip(
        "word/media/image1.png",
        payload,
        CompressionMethod::Deflated,
    );
    patch_uncompressed_size_in_zip(
        &mut bad_size,
        payload.len() as u32,
        (payload.len() + 10) as u32,
    );
    patch_crc32_in_zip(&mut bad_size, 0xDEAD_BEEF);
    assert!(matches!(
        read_zip_bounded(&bad_size, &ResourceLimits::DEFAULT),
        Err(StoreError::Io(_))
    ));
}

#[test]
fn zip_reader_normalizes_safe_windows_backslash_entries_and_blocks_unsafe_paths() {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        writer.start_file("customXml\\", opts).unwrap();
        writer.start_file("customXml\\item1.xml", opts).unwrap();
        writer.write_all(b"<root/>").unwrap();
        writer
            .start_file("customXml\\_rels\\item1.xml.rels", opts)
            .unwrap();
        writer.write_all(b"<Relationships/>").unwrap();
        writer.finish().unwrap();
    }
    let pkg = read_zip_bounded(&cursor.into_inner(), &ResourceLimits::DEFAULT)
        .expect("safe backslash ZIP entries must normalize to forward slashes");
    assert_eq!(pkg.len(), 2);
    assert_eq!(pkg.get("customXml/item1.xml").unwrap().bytes, b"<root/>");
    assert_eq!(
        pkg.get("customXml/_rels/item1.xml.rels").unwrap().bytes,
        b"<Relationships/>"
    );

    // Unsafe backslash paths (traversal, UNC, Windows drive prefix, empty segments) remain rejected.
    for bad in [
        "..\\evil.xml",
        "word\\..\\secret.xml",
        "word\\.\\a.xml",
        "\\\\server\\share\\doc.xml",
        "C:\\Windows\\win.ini",
        "word\\\\document.xml",
        "word\\%2e%2e\\secret.xml",
        "word\\a%5cb.xml",
    ] {
        let zip = build_single_entry_zip(bad, b"<x/>", CompressionMethod::Stored);
        assert!(
            matches!(
                read_zip_bounded(&zip, &ResourceLimits::DEFAULT),
                Err(StoreError::BadPartName(_))
            ),
            "expected BadPartName for `{bad}`"
        );
    }

    // Duplicate entries differing only in separator style must be rejected.
    let mut dup = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut dup);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        writer.start_file("customXml/item1.xml", opts).unwrap();
        writer.write_all(b"<a/>").unwrap();
        writer.start_file("customXml\\item1.xml", opts).unwrap();
        writer.write_all(b"<b/>").unwrap();
        writer.finish().unwrap();
    }
    assert!(matches!(
        read_zip_bounded(&dup.into_inner(), &ResourceLimits::DEFAULT),
        Err(StoreError::PackageInvariant {
            code: PackageInvariantCode::DuplicatePartName,
            ..
        })
    ));
}
