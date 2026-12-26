use std::path::Path;

use super::{
    PNG_MAGIC, extract_hicolor_png_frames, extract_icns_chunk, parse_ico_png_frames,
    validate_png_dimensions,
};

#[test]
fn extracts_all_seven_verified_png_icon_sizes_from_repo_assets() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent().unwrap();
    let core_root = if root.join("vendor").join("rocx").is_dir() {
        root.join("vendor").join("rocx")
    } else {
        root.to_path_buf()
    };
    let ico = core_root
        .join("apps")
        .join("rocx")
        .join("assets")
        .join("rocx.ico");
    let icns = core_root
        .join("apps")
        .join("rocx")
        .join("assets")
        .join("macos")
        .join("Rocx.icns");

    let frames = extract_hicolor_png_frames(&ico, &icns).expect("extract png frames");
    let sizes: Vec<u32> = frames.keys().copied().collect();
    assert_eq!(sizes, vec![16, 32, 48, 64, 128, 256, 512]);
    for bytes in frames.values() {
        assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
    }
}

#[test]
fn rejects_malformed_ico_icns_png_and_missing_files() {
    // Missing files
    assert!(
        extract_hicolor_png_frames(Path::new("no_such.ico"), Path::new("no_such.icns")).is_err()
    );

    // ICO error branches
    assert!(parse_ico_png_frames(&[]).is_err());
    assert!(parse_ico_png_frames(&[0, 0, 1, 0, 0, 0]).is_err()); // count == 0
    assert!(parse_ico_png_frames(&[0, 0, 1, 0, 1, 0, 0, 0]).is_err()); // truncated entry table

    let mut oob_ico = vec![0, 0, 1, 0, 1, 0];
    oob_ico.extend_from_slice(&[16, 16, 0, 0, 1, 0, 32, 0]);
    oob_ico.extend_from_slice(&100u32.to_le_bytes()); // len
    oob_ico.extend_from_slice(&22u32.to_le_bytes()); // off -> OOB
    assert!(parse_ico_png_frames(&oob_ico).is_err());

    // ICNS error & absent-tag branches
    assert!(extract_icns_chunk(b"bad!", *b"ic09").is_err());
    let mut trunc_icns = Vec::from(&b"icns"[..]);
    trunc_icns.extend_from_slice(&20u32.to_be_bytes());
    trunc_icns.extend_from_slice(b"ic09");
    trunc_icns.extend_from_slice(&4u32.to_be_bytes()); // chunk_len < 8
    assert!(extract_icns_chunk(&trunc_icns, *b"ic09").is_err());

    let mut no_tag_icns = Vec::from(&b"icns"[..]);
    no_tag_icns.extend_from_slice(&16u32.to_be_bytes());
    no_tag_icns.extend_from_slice(b"ic08");
    no_tag_icns.extend_from_slice(&8u32.to_be_bytes());
    assert_eq!(extract_icns_chunk(&no_tag_icns, *b"ic09").unwrap(), None);

    // PNG magic & dimension mismatch
    assert!(validate_png_dimensions(b"not a png", 16).is_err());
    let mut bad_dim = Vec::from(PNG_MAGIC);
    bad_dim.extend_from_slice(&13u32.to_be_bytes());
    bad_dim.extend_from_slice(b"IHDR");
    bad_dim.extend_from_slice(&32u32.to_be_bytes());
    bad_dim.extend_from_slice(&32u32.to_be_bytes());
    assert!(validate_png_dimensions(&bad_dim, 16).is_err());
    assert!(validate_png_dimensions(&bad_dim, 32).is_ok());
}
