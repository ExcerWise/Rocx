use std::io::Write as _;
use std::time::{SystemTime, UNIX_EPOCH};

use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use super::{
    PayloadPackEntry, PayloadSource, append_embedded_payload, extract_payload_verified,
    pack_payload_zip, read_embedded_payload_zip, resolve_default_payload_source,
    validate_relative_payload_path,
};

fn temp_root(label: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rocx-install-payload-{label}-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn signed_setup_reads_only_the_payload_before_the_certificate_table() {
    let root = temp_root("authenticode");
    std::fs::create_dir_all(&root).unwrap();
    let stub = root.join("stub.exe");
    let payload = root.join("payload.zip");
    let exe = root.join("setup.exe");
    std::fs::write(&payload, b"example").unwrap();
    for (magic, directory) in [(0x10b_u16, 96), (0x20b, 112)] {
        let mut pe = vec![0; 512];
        pe[..2].copy_from_slice(b"MZ");
        pe[60] = 64;
        pe[64..68].copy_from_slice(b"PE\0\0");
        pe[84] = 240;
        pe[88..90].copy_from_slice(&magic.to_le_bytes());
        pe[88 + directory - 4] = 16;
        std::fs::write(&stub, pe).unwrap();
        append_embedded_payload(&stub, &payload, &exe).unwrap();
        let mut image = std::fs::read(&exe).unwrap();
        let offset = image.len().next_multiple_of(8);
        image.resize(offset + 64, 0);
        let entry = 88 + directory + 32;
        image[entry..entry+4].copy_from_slice(&(offset as u32).to_le_bytes());
        image[entry+4] = 64;
        image[offset+12..offset+24].copy_from_slice(super::PAYLOAD_TRAILER_MAGIC);
        std::fs::write(&exe, &image).unwrap();
        assert_eq!(read_embedded_payload_zip(&exe).unwrap().unwrap(), b"example");
        image[512] ^= 1;
        std::fs::write(&exe, &image).unwrap();
        assert!(read_embedded_payload_zip(&exe).is_err());
    }
    assert!(super::is_executable_payload_rel_path("rocx-pro-mip-bridge"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn packs_embeds_verifies_and_extracts_payload() {
    let root = temp_root("roundtrip");
    let src_dir = root.join("src");
    std::fs::create_dir_all(&src_dir).unwrap();
    let bin_file = src_dir.join("rocx.exe");
    let lic_file = src_dir.join("LICENSE");
    std::fs::write(&bin_file, b"MZ-rocx-binary").unwrap();
    std::fs::write(&lic_file, b"MIT License").unwrap();

    let zip_path = root.join("payload.zip");
    let zip_sha = pack_payload_zip(
        &[
            PayloadPackEntry {
                relative_path: "rocx.exe".to_owned(),
                source_path: bin_file,
                executable: true,
            },
            PayloadPackEntry {
                relative_path: "docs/LICENSE".to_owned(),
                source_path: lic_file,
                executable: false,
            },
        ],
        &zip_path,
    )
    .expect("pack payload zip");
    assert_eq!(zip_sha.len(), 64);

    let stub_exe = root.join("stub-installer.exe");
    std::fs::write(&stub_exe, b"MZ-installer-stub").unwrap();
    assert_eq!(read_embedded_payload_zip(&stub_exe).unwrap(), None);

    let bundled_exe = root.join("rocx-setup.exe");
    append_embedded_payload(&stub_exe, &zip_path, &bundled_exe).unwrap();

    let resolved = resolve_default_payload_source(Some(&bundled_exe)).unwrap();
    assert_eq!(resolved, PayloadSource::EmbeddedSelf);

    let staging = root.join("staging");
    let records =
        extract_payload_verified(&PayloadSource::EmbeddedSelf, &staging, Some(&bundled_exe))
            .expect("extract embedded payload");
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].relative_path, "docs/LICENSE");
    assert!(!records[0].executable);
    assert_eq!(records[1].relative_path, "rocx.exe");
    assert!(records[1].executable);
    assert_eq!(
        std::fs::read(staging.join("rocx.exe")).unwrap(),
        b"MZ-rocx-binary"
    );

    // Tampering with embedded payload bytes must fail SHA-256 verification.
    let mut tampered = std::fs::read(&bundled_exe).unwrap();
    let tamper_idx = tampered.len() - 60;
    tampered[tamper_idx] ^= 0xFF;
    let tampered_exe = root.join("tampered.exe");
    std::fs::write(&tampered_exe, tampered).unwrap();
    assert!(read_embedded_payload_zip(&tampered_exe).is_err());

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn rejects_zip_slip_and_bad_relative_paths() {
    assert!(validate_relative_payload_path("../evil").is_err());
    assert!(validate_relative_payload_path("/abs/file").is_err());
    assert!(validate_relative_payload_path("a\\b").is_err());
    assert!(validate_relative_payload_path("").is_err());
    assert_eq!(
        validate_relative_payload_path("Contents/MacOS/rocx").unwrap(),
        std::path::PathBuf::from("Contents/MacOS/rocx")
    );

    let root = temp_root("zipslip");
    let bad_zip = root.join("bad.zip");
    {
        let file = std::fs::File::create(&bad_zip).unwrap();
        let mut writer = ZipWriter::new(file);
        writer
            .start_file("../escape.txt", SimpleFileOptions::default())
            .unwrap();
        writer.write_all(b"boom").unwrap();
        writer.finish().unwrap();
    }
    let err = extract_payload_verified(&PayloadSource::ZipFile(bad_zip), &root.join("stage"), None)
        .expect_err("must reject zip slip");
    assert!(err.to_string().contains("traversal"));

    let _ = std::fs::remove_dir_all(&root);
}
