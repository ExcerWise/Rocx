use std::path::Path;

use super::extract_hicolor_png_frames;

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
