use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use super::{
    INSTALL_MANIFEST_FILENAME, InstallManifest, InstallScope, InstalledFileRecord,
    MANIFEST_SCHEMA_VERSION,
};

#[test]
fn scope_parse_and_manifest_round_trip() {
    assert_eq!(InstallScope::parse_str("USER").unwrap(), InstallScope::User);
    assert_eq!(
        InstallScope::parse_str("system").unwrap(),
        InstallScope::System
    );
    assert!(InstallScope::parse_str("global").is_err());

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-install-manifest-{nanos}"));
    let manifest_path = root.join(INSTALL_MANIFEST_FILENAME);
    assert_eq!(
        InstallManifest::load_optional(&manifest_path).unwrap(),
        None
    );

    let mut prev = BTreeMap::new();
    prev.insert(
        "application/pdf".to_owned(),
        Some("org.gnome.Evince.desktop".to_owned()),
    );
    let manifest = InstallManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        edition_id: "community".to_owned(),
        version: "0.1.0".to_owned(),
        scope: InstallScope::User,
        install_dir: root.clone(),
        installed_files: vec![InstalledFileRecord {
            relative_path: "rocx.exe".to_owned(),
            size_bytes: 42,
            sha256_hex: "00".repeat(32),
            executable: true,
        }],
        registered_formats: vec!["docx".to_owned(), "dotx".to_owned()],
        previous_handlers: prev,
        path_added: true,
        shortcuts: vec![root.join("Rocx.lnk")],
    };

    manifest.save_atomic(&manifest_path).unwrap();
    let loaded = InstallManifest::load_optional(&manifest_path)
        .unwrap()
        .expect("manifest saved");
    assert_eq!(loaded, manifest);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn load_and_save_handle_oversized_invalid_json_and_failed_rename_cleanup() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-install-manifest-edge-{nanos}"));
    std::fs::create_dir_all(&root).unwrap();

    // Oversized manifest rejected before JSON deserialization.
    let huge = root.join("huge.json");
    std::fs::write(&huge, vec![b' '; super::MAX_MANIFEST_BYTES + 1]).unwrap();
    assert!(InstallManifest::load_optional(&huge).is_err());

    // Malformed JSON rejected.
    let bad = root.join("bad.json");
    std::fs::write(&bad, b"{not json").unwrap();
    assert!(InstallManifest::load_optional(&bad).is_err());

    // Failing rename into an existing directory cleans up the temporary file.
    let dir_target = root.join("as-dir");
    std::fs::create_dir_all(&dir_target).unwrap();
    let manifest = InstallManifest::default();
    assert!(manifest.save_atomic(&dir_target).is_err());
    let leftover_temps = std::fs::read_dir(&root)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains(".tmp."))
        .count();
    assert_eq!(leftover_temps, 0, "failed save_atomic leaked temp file");

    let _ = std::fs::remove_dir_all(&root);
}
