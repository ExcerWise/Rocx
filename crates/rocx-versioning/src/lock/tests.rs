use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::{VersionDocKey, VersionLock};
use crate::error::VersioningError;

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(name: &str) -> Self {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rust-docx-versioning-lock-{name}-{}-{seq}",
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

#[test]
fn doc_key_derivation_is_deterministic_and_rejects_traversal_on_deserialize() {
    let k1 = VersionDocKey::from_canonical_path(Path::new("/docs/report.docx"))
        .expect("canonical path key");
    let k2 = VersionDocKey::from_canonical_path(Path::new("/docs/report.docx"))
        .expect("deterministic canonical path key");
    assert_eq!(k1, k2);
    assert_eq!(k1.as_str().len(), 64);
    assert!(
        k1.as_str()
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    );

    let k_other = VersionDocKey::from_canonical_path(Path::new("/docs/other.docx"))
        .expect("distinct path key");
    assert_ne!(k1, k_other);

    let id1 = VersionDocKey::from_stable_id("uuid-1234").expect("stable id key");
    let id2 = VersionDocKey::from_stable_id("uuid-1234").expect("deterministic stable id");
    assert_eq!(id1, id2);
    assert_eq!(id1.as_str().len(), 64);
    assert_ne!(
        id1,
        VersionDocKey::from_canonical_path(Path::new("uuid-1234")).expect("path vs id")
    );

    let json_ok = serde_json::to_string(&k1).expect("serialize doc key");
    let decoded: VersionDocKey = serde_json::from_str(&json_ok).expect("round-trip doc key");
    assert_eq!(decoded, k1);

    let valid_hex = "0123456789abcdef".repeat(4);
    assert_eq!(
        VersionDocKey::new(valid_hex.clone())
            .expect("valid hex")
            .as_str(),
        valid_hex
    );

    let uppercase_64 = "A".repeat(64);
    let non_hex_64 = "g".repeat(64);
    let too_short = "a".repeat(63);
    let too_long = "a".repeat(65);
    let nul_64 = format!("{}\0", "a".repeat(63));
    let traversal_64 = format!("../{}", "a".repeat(61));
    for bad in [
        "",
        "../",
        "..",
        uppercase_64.as_str(),
        non_hex_64.as_str(),
        too_short.as_str(),
        too_long.as_str(),
        nul_64.as_str(),
        traversal_64.as_str(),
    ] {
        assert!(
            matches!(
                VersionDocKey::new(bad),
                Err(VersioningError::InvalidDocKey(_))
            ),
            "new() must reject {bad:?}"
        );
        let encoded = serde_json::to_string(bad).expect("serialize bad string");
        assert!(
            serde_json::from_str::<VersionDocKey>(&encoded).is_err(),
            "serde_json::from_str must reject {bad:?}"
        );
    }

    assert!(matches!(
        VersionDocKey::from_canonical_path(Path::new("")),
        Err(VersioningError::InvalidDocKey(_))
    ));
    assert!(matches!(
        VersionDocKey::from_canonical_path(Path::new("/docs/../secret.docx")),
        Err(VersioningError::InvalidDocKey(_))
    ));
    assert!(matches!(
        VersionDocKey::from_canonical_path(Path::new("./secret.docx")),
        Err(VersioningError::InvalidDocKey(_))
    ));
    assert!(matches!(
        VersionDocKey::from_stable_id(""),
        Err(VersioningError::InvalidDocKey(_))
    ));
    assert!(matches!(
        VersionDocKey::from_stable_id("bad\0id"),
        Err(VersioningError::InvalidDocKey(_))
    ));
}

#[test]
fn version_lock_enforces_exclusivity_and_releases_on_drop() {
    let dir = TempDirGuard::new("exclusivity");
    let doc_key = VersionDocKey::from_stable_id("lock-test-doc").expect("doc key");

    let lock1 = VersionLock::try_acquire(dir.path(), &doc_key).expect("acquire first lock");
    assert_eq!(lock1.doc_key(), &doc_key);
    assert_eq!(
        lock1.lock_path(),
        dir.path().join(format!("{}.lock", doc_key.as_str()))
    );
    assert!(lock1.lock_path().exists());
    assert!(!dir.path().join(doc_key.as_str()).exists());

    let second = VersionLock::try_acquire(dir.path(), &doc_key);
    assert!(
        matches!(second, Err(VersioningError::LockHeld(_))),
        "second lock acquisition must fail with LockHeld, got {second:?}"
    );

    drop(lock1);

    let lock2 = VersionLock::try_acquire(dir.path(), &doc_key).expect("re-acquire after drop");
    let lock_path = lock2.lock_path().to_path_buf();
    lock2.unlock_and_remove();
    assert!(!lock_path.exists());
}

#[test]
fn version_lock_rejects_non_dir_root_and_dir_shaped_lock_target() {
    let dir = TempDirGuard::new("hazards");
    let doc_key = VersionDocKey::from_stable_id("hazard-doc").expect("doc key");

    let file_root = dir.path().join("file-root");
    fs::write(&file_root, b"not-a-dir").expect("write file root");
    assert!(matches!(
        VersionLock::try_acquire(&file_root, &doc_key),
        Err(VersioningError::PathUnsafe(_))
    ));

    let hazard_root = dir.path().join("hazard-root");
    let lock_as_dir = hazard_root.join(format!("{}.lock", doc_key.as_str()));
    fs::create_dir_all(&lock_as_dir).expect("create directory at lock path");
    assert!(matches!(
        VersionLock::try_acquire(&hazard_root, &doc_key),
        Err(VersioningError::PathUnsafe(_))
    ));
}

#[cfg(windows)]
#[test]
fn version_lock_rejects_windows_ntfs_junction_root_and_lock_target() {
    use std::process::Command;

    let dir = TempDirGuard::new("win-junction");
    let outside = dir.path().join("outside");
    fs::create_dir_all(&outside).expect("outside dir");
    let junc_root = dir.path().join("junc-root");

    let status = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junc_root)
        .arg(&outside)
        .status()
        .expect("run mklink /J");
    assert!(status.success(), "mklink /J must succeed");

    let doc_key = VersionDocKey::from_stable_id("junc-doc").expect("doc key");
    assert!(matches!(
        VersionLock::try_acquire(&junc_root, &doc_key),
        Err(VersioningError::PathUnsafe(_))
    ));

    let _ = fs::remove_dir(&junc_root);
}

#[cfg(unix)]
#[test]
fn version_lock_rejects_unix_symlinks() {
    let dir = TempDirGuard::new("unix-symlink");
    let outside = dir.path().join("outside");
    fs::create_dir_all(&outside).expect("outside dir");
    let sym_root = dir.path().join("sym-root");
    std::os::unix::fs::symlink(&outside, &sym_root).expect("create dir symlink");

    let doc_key = VersionDocKey::from_stable_id("sym-doc").expect("doc key");
    assert!(matches!(
        VersionLock::try_acquire(&sym_root, &doc_key),
        Err(VersioningError::PathUnsafe(_))
    ));

    let real_root = dir.path().join("real-root");
    fs::create_dir_all(&real_root).expect("real root");
    let outside_file = outside.join("target.lock");
    fs::write(&outside_file, b"").expect("write outside lock file");
    std::os::unix::fs::symlink(
        &outside_file,
        real_root.join(format!("{}.lock", doc_key.as_str())),
    )
    .expect("create lock symlink");
    assert!(matches!(
        VersionLock::try_acquire(&real_root, &doc_key),
        Err(VersioningError::PathUnsafe(_))
    ));
}
