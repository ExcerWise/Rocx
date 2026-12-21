use std::time::{SystemTime, UNIX_EPOCH};

use super::create_windows_lnk;

#[test]
fn create_windows_lnk_emits_valid_shell_link_header() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-win-lnk-{nanos}"));
    std::fs::create_dir_all(&root).unwrap();
    let target = root.join("rocx.exe");
    let lnk = root.join("Rocx.lnk");
    std::fs::write(&target, b"MZ").unwrap();

    create_windows_lnk(
        &lnk,
        &target,
        Some("--workspace \"C:\\test.workspace\""),
        &root,
        "Rocx Document Editor",
        "dev.hefaistos68.rocx",
    )
    .expect("create COM shell link");
    let bytes = std::fs::read(&lnk).expect("read generated .lnk");
    assert!(bytes.len() > 76);
    assert_eq!(&bytes[0..4], &[0x4C, 0x00, 0x00, 0x00]);

    let _ = std::fs::remove_dir_all(&root);
}
