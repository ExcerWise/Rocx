use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::{
    DocumentId, DocumentLock, ensure_safe_dir, validate_existing_safe_dir,
    verify_existing_regular_file,
};
use crate::error::RecoveryError;
use crate::limits::MAX_DOCUMENT_ID_LEN;

static LOCK_TEST_SEQ: AtomicU64 = AtomicU64::new(0);

struct LockTempDir(PathBuf);

impl LockTempDir {
    fn new(tag: &str) -> Self {
        let seq = LOCK_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!(
            "rust-docx-lock-unit-{tag}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).expect("mkdir");
        Self(p)
    }
}

impl Drop for LockTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn document_id_validation_and_lock_contention_edge_cases() {
    for bad in [
        "",
        "../escape",
        "has space",
        &"x".repeat(MAX_DOCUMENT_ID_LEN + 1),
    ] {
        assert!(matches!(
            DocumentId::new(bad),
            Err(RecoveryError::InvalidDocumentId(_))
        ));
    }
    let id = DocumentId::try_from("Doc_1-ok".to_owned()).expect("valid id");
    assert_eq!(id.as_str(), "Doc_1-ok");
    assert_eq!(id.as_ref(), "Doc_1-ok");
    assert_eq!(id.to_string(), "Doc_1-ok");

    let dir = LockTempDir::new("contention");
    assert!(matches!(
        ensure_safe_dir(Path::new("")),
        Err(RecoveryError::UnsafePath(_, _))
    ));
    let blocker_file = dir.0.join("not_a_dir");
    fs::write(&blocker_file, b"x").expect("file");
    assert!(matches!(
        ensure_safe_dir(&blocker_file),
        Err(RecoveryError::UnsafePath(_, _))
    ));
    assert!(matches!(
        verify_existing_regular_file(&dir.0),
        Err(RecoveryError::UnsafePath(_, _))
    ));
    assert!(!validate_existing_safe_dir(&dir.0.join("missing")).expect("missing ok"));

    let lock1 = DocumentLock::try_acquire(&dir.0, &id).expect("first lock");
    assert_eq!(lock1.doc_id(), &id);
    assert!(matches!(
        DocumentLock::try_acquire(&dir.0, &id),
        Err(RecoveryError::DocumentLocked(_))
    ));
    let path = lock1.lock_path().to_path_buf();
    lock1.unlock_and_remove();
    assert!(!path.exists());
}
