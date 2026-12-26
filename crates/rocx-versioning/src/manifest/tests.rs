use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::{
    MANIFEST_FILE_NAME, VersionEntry, VersionKind, VersionManifest, atomic_write_verified,
    read_manifest, sha256_hex, validate_version_id, validate_version_label, write_manifest,
};
use crate::error::VersioningError;
use crate::limits::{
    MANIFEST_SCHEMA_VERSION, MAX_MANIFEST_BYTES, MAX_VERSION_ID_BYTES, MAX_VERSION_LABEL_BYTES,
};
use crate::lock::VersionDocKey;

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(name: &str) -> Self {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rust-docx-versioning-manifest-{name}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn count_tmp_files(dir: &Path) -> usize {
    fs::read_dir(dir)
        .expect("read dir")
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(".tmp."))
        .count()
}

#[test]
fn manifest_atomic_round_trip_and_corruption_detection() {
    let root = TempDirGuard::new("roundtrip");
    let doc_key = VersionDocKey::from_stable_id("manifest-doc-1").expect("doc key");
    let other_key = VersionDocKey::from_stable_id("manifest-doc-2").expect("other key");
    let doc_dir = root.path().join(doc_key.as_str());

    let sha_a = sha256_hex(b"blob-a").into_boxed_str();
    let sha_b = sha256_hex(b"blob-b").into_boxed_str();

    let manifest = VersionManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        doc_key: doc_key.clone(),
        source_display_name: Some("Proposal.docx".to_owned()),
        entries: vec![
            VersionEntry {
                version_id: "ver_0001".into(),
                sha256_hex: sha_a,
                byte_len: 6,
                kind: VersionKind::AutoSave,
                pinned: false,
                label: None,
                author: "Alice".into(),
                created_epoch_secs: 1_700_000_000,
            },
            VersionEntry {
                version_id: "ver_0002".into(),
                sha256_hex: sha_b,
                byte_len: 6,
                kind: VersionKind::Named,
                pinned: true,
                label: Some("Baseline".into()),
                author: "Bob".into(),
                created_epoch_secs: 1_700_000_120,
            },
        ],
    };

    assert_eq!(manifest.entries[0].version_id(), "ver_0001");
    assert_eq!(manifest.entries[0].byte_len(), 6);
    assert_eq!(manifest.entries[0].kind(), VersionKind::AutoSave);
    assert!(!manifest.entries[0].is_pinned());
    assert_eq!(manifest.entries[0].label(), None);
    assert_eq!(manifest.entries[1].label(), Some("Baseline"));
    assert_eq!(manifest.entries[1].author(), "Bob");
    assert_eq!(manifest.entries[1].created_epoch_secs(), 1_700_000_120);

    let encoded = serde_json::to_vec(&manifest).expect("serialize manifest");
    atomic_write_verified(&doc_dir, MANIFEST_FILE_NAME, &encoded)
        .expect("atomic_write_verified manifest");
    assert_eq!(count_tmp_files(&doc_dir), 0);

    let reloaded = read_manifest(&doc_dir, &doc_key).expect("read manifest");
    assert_eq!(reloaded, manifest);

    // Overwrite via write_manifest and reload again.
    let mut updated = manifest.clone();
    updated.entries[0].pinned = true;
    write_manifest(&doc_dir, &updated).expect("write_manifest");
    assert_eq!(count_tmp_files(&doc_dir), 0);
    assert_eq!(
        read_manifest(&doc_dir, &doc_key).expect("reload updated"),
        updated
    );

    // Truncated/invalid JSON fails with CorruptManifest.
    let manifest_path = doc_dir.join(MANIFEST_FILE_NAME);
    fs::write(&manifest_path, b"{\"schema_version\":1,").expect("corrupt json");
    assert!(matches!(
        read_manifest(&doc_dir, &doc_key),
        Err(VersioningError::CorruptManifest(_))
    ));

    // Wrong schema_version fails with CorruptManifest.
    let wrong_schema = VersionManifest {
        schema_version: MANIFEST_SCHEMA_VERSION + 1,
        ..manifest.clone()
    };
    fs::write(
        &manifest_path,
        serde_json::to_vec(&wrong_schema).expect("serialize wrong schema"),
    )
    .expect("write wrong schema");
    assert!(matches!(
        read_manifest(&doc_dir, &doc_key),
        Err(VersioningError::CorruptManifest(_))
    ));

    // Mismatched doc_key fails with CorruptManifest.
    let mismatched = VersionManifest {
        doc_key: other_key,
        ..manifest.clone()
    };
    fs::write(
        &manifest_path,
        serde_json::to_vec(&mismatched).expect("serialize mismatched"),
    )
    .expect("write mismatched");
    assert!(matches!(
        read_manifest(&doc_dir, &doc_key),
        Err(VersioningError::CorruptManifest(_))
    ));

    // Invalid entry version_id / sha256_hex / oversized label inside manifest JSON fail with CorruptManifest.
    let mut bad_id_manifest = manifest.clone();
    bad_id_manifest.entries[0].version_id = "../escape".into();
    fs::write(
        &manifest_path,
        serde_json::to_vec(&bad_id_manifest).expect("serialize bad id"),
    )
    .expect("write bad id manifest");
    assert!(matches!(
        read_manifest(&doc_dir, &doc_key),
        Err(VersioningError::CorruptManifest(_))
    ));

    let mut bad_sha_manifest = manifest;
    bad_sha_manifest.entries[0].sha256_hex = "A".repeat(64).into_boxed_str();
    fs::write(
        &manifest_path,
        serde_json::to_vec(&bad_sha_manifest).expect("serialize bad sha"),
    )
    .expect("write bad sha manifest");
    assert!(matches!(
        read_manifest(&doc_dir, &doc_key),
        Err(VersioningError::CorruptManifest(_))
    ));

    // Oversized manifest (> MAX_MANIFEST_BYTES) fails with ResourceLimitExceeded.
    fs::write(&manifest_path, vec![b' '; MAX_MANIFEST_BYTES + 1]).expect("write oversized");
    assert!(matches!(
        read_manifest(&doc_dir, &doc_key),
        Err(VersioningError::ResourceLimitExceeded(_))
    ));
}

#[test]
fn atomic_write_and_validators_reject_unsafe_targets_and_invalid_fields() {
    let root = TempDirGuard::new("safety");
    let doc_dir = root.path().join("doc");

    for unsafe_name in [
        "",
        ".",
        "..",
        "../escape.json",
        "sub/file.json",
        r"sub\file.json",
        "bad\0name.json",
        "line\nbreak.json",
        ".tmp.1.2",
        "NUL",
        "CON.json",
        "C:manifest.json",
        "manifest.json:stream",
    ] {
        assert!(
            matches!(
                atomic_write_verified(&doc_dir, unsafe_name, b"hello"),
                Err(VersioningError::PathUnsafe(_))
            ),
            "expected PathUnsafe for {unsafe_name:?}"
        );
    }

    // If target path is an existing directory, atomic_write_verified fails closed and leaves zero .tmp.*.
    fs::create_dir_all(doc_dir.join("dir_target")).expect("create dir target");
    assert!(matches!(
        atomic_write_verified(&doc_dir, "dir_target", b"hello"),
        Err(VersioningError::PathUnsafe(_))
    ));
    assert_eq!(count_tmp_files(&doc_dir), 0);

    // Version id & label bounds.
    assert!(validate_version_id("v_1-abc").is_ok());
    assert!(matches!(
        validate_version_id(""),
        Err(VersioningError::InvalidVersionId(_))
    ));
    assert!(matches!(
        validate_version_id("../x"),
        Err(VersioningError::InvalidVersionId(_))
    ));
    assert!(matches!(
        validate_version_id(&"x".repeat(MAX_VERSION_ID_BYTES + 1)),
        Err(VersioningError::InvalidVersionId(_))
    ));

    assert!(validate_version_label("Before Q4 edits").is_ok());
    assert!(matches!(
        validate_version_label("   "),
        Err(VersioningError::InvalidLabel(_))
    ));
    assert!(matches!(
        validate_version_label("bad\0label"),
        Err(VersioningError::InvalidLabel(_))
    ));
    assert!(matches!(
        validate_version_label(&"z".repeat(MAX_VERSION_LABEL_BYTES + 1)),
        Err(VersioningError::InvalidLabel(_))
    ));
}

#[cfg(unix)]
#[test]
fn read_manifest_and_atomic_write_reject_unix_symlinks() {
    let root = TempDirGuard::new("unix-sym");
    let outside = root.path().join("outside");
    fs::create_dir_all(&outside).expect("outside dir");
    let outside_file = outside.join("manifest.json");
    fs::write(&outside_file, b"{}").expect("outside file");

    let doc_key = VersionDocKey::from_stable_id("sym-manifest").expect("doc key");
    let doc_dir = root.path().join(doc_key.as_str());
    fs::create_dir_all(&doc_dir).expect("doc dir");
    std::os::unix::fs::symlink(&outside_file, doc_dir.join(MANIFEST_FILE_NAME))
        .expect("symlink manifest");

    assert!(matches!(
        read_manifest(&doc_dir, &doc_key),
        Err(VersioningError::PathUnsafe(_))
    ));
    assert!(matches!(
        atomic_write_verified(&doc_dir, MANIFEST_FILE_NAME, b"{}"),
        Err(VersioningError::PathUnsafe(_))
    ));
}

#[test]
fn rename_retry_backoff_sleeps_after_initial_yields() {
    use std::time::Duration;

    use crate::lock::retry_backoff_duration;

    let mut slept = 0usize;
    for attempt in 0..super::MAX_RENAME_RETRIES {
        let expected = if attempt < 4 {
            None
        } else {
            if attempt + 1 < super::MAX_RENAME_RETRIES {
                slept += 1;
            }
            Some(Duration::from_millis(1))
        };
        assert_eq!(
            retry_backoff_duration(attempt),
            expected,
            "unexpected backoff duration at attempt {attempt}"
        );
    }
    assert!(
        slept >= 3,
        "rename retry budget must execute sleeping backoff retries, observed {slept}"
    );
}

#[test]
fn manifest_field_validators_reject_bounds_and_control_chars() {
    use super::{
        MAX_AUTHOR_NAME_BYTES, MAX_SOURCE_DISPLAY_NAME_BYTES, validate_author, validate_sha256_hex,
        validate_source_display_name,
    };

    assert!(validate_sha256_hex(&"a".repeat(64)).is_ok());
    assert!(validate_sha256_hex(&"A".repeat(64)).is_err());
    assert!(validate_sha256_hex("short").is_err());

    assert!(validate_author("Ada Lovelace").is_ok());
    assert!(matches!(
        validate_author(&"a".repeat(MAX_AUTHOR_NAME_BYTES + 1)),
        Err(VersioningError::ResourceLimitExceeded(_))
    ));
    assert!(matches!(
        validate_author("bad\nauthor"),
        Err(VersioningError::CorruptManifest(_))
    ));

    assert!(validate_source_display_name("report.docx").is_ok());
    assert!(matches!(
        validate_source_display_name(&"d".repeat(MAX_SOURCE_DISPLAY_NAME_BYTES + 1)),
        Err(VersioningError::ResourceLimitExceeded(_))
    ));
    assert!(matches!(
        validate_source_display_name("bad\tname.docx"),
        Err(VersioningError::CorruptManifest(_))
    ));
}

#[test]
fn manifest_and_entry_validation_reject_oversized_schema_key_and_duplicate_ids() {
    use super::{MAX_VERSION_BLOB_BYTES, VersionEntry, VersionManifest};

    let valid_sha = "0123456789abcdef".repeat(4);
    let oversized_entry = VersionEntry {
        version_id: "v1".into(),
        sha256_hex: valid_sha.clone().into(),
        byte_len: MAX_VERSION_BLOB_BYTES + 1,
        kind: crate::VersionKind::Named,
        pinned: false,
        label: Some("v1".into()),
        author: "Ada".into(),
        created_epoch_secs: 1_700_000_000,
    };
    assert!(matches!(
        oversized_entry.validate(),
        Err(VersioningError::ResourceLimitExceeded(_))
    ));

    let doc_key = VersionDocKey::from_stable_id("manifest-val-doc").expect("doc key");
    let other_key = VersionDocKey::from_stable_id("other-doc").expect("other key");
    let ok_entry = VersionEntry {
        version_id: "v1".into(),
        sha256_hex: valid_sha.into(),
        byte_len: 128,
        kind: crate::VersionKind::Named,
        pinned: true,
        label: Some("Initial".into()),
        author: "Ada".into(),
        created_epoch_secs: 1_700_000_000,
    };
    assert_eq!(ok_entry.author(), "Ada");
    assert_eq!(ok_entry.created_epoch_secs(), 1_700_000_000);
    assert_eq!(ok_entry.kind(), crate::VersionKind::Named);
    assert!(ok_entry.is_pinned());

    let mut bad_schema = VersionManifest::new(doc_key.clone(), Some("doc.docx".to_owned()));
    bad_schema.schema_version = 99;
    assert!(matches!(
        bad_schema.validate(Some(&doc_key)),
        Err(VersioningError::CorruptManifest(_))
    ));

    let wrong_key_manifest = VersionManifest::new(doc_key.clone(), None);
    assert!(matches!(
        wrong_key_manifest.validate(Some(&other_key)),
        Err(VersioningError::CorruptManifest(_))
    ));

    let mut dup_manifest = VersionManifest::new(doc_key.clone(), Some("doc.docx".to_owned()));
    dup_manifest.entries.push(ok_entry.clone());
    dup_manifest.entries.push(ok_entry);
    assert!(matches!(
        dup_manifest.validate(Some(&doc_key)),
        Err(VersioningError::CorruptManifest(_))
    ));
}
