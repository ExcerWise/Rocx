use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rocx_contracts::RevisionId;
use rocx_store::{OoxmlPackage, TreeDocOp, TreeDocumentStore};

use super::{
    DocumentId, GenFileKind, RecoveryConfig, RecoveryError, RecoveryStore, parse_generation_file,
    sha256_hex_str,
};
use crate::limits::{
    MAX_AUTORECOVER_INTERVAL_SECS, MAX_GENERATIONS, MAX_PROFILE_RECOVERY_BYTES, MAX_SNAPSHOT_BYTES,
};

static STORE_TEST_SEQ: AtomicU64 = AtomicU64::new(0);

struct StoreTempDir(PathBuf);

impl StoreTempDir {
    fn new(tag: &str) -> Self {
        let seq = STORE_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!(
            "rust-docx-recstore-unit-{tag}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).expect("mkdir");
        Self(p)
    }
}

impl Drop for StoreTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn pkg_with_text(text: &str) -> OoxmlPackage {
    let mut store = TreeDocumentStore::new(OoxmlPackage::new_blank());
    let p = store.index().paragraphs()[0];
    store
        .transact([TreeDocOp::InsertText {
            paragraph_id: p,
            offset: 0,
            text: text.to_owned(),
        }])
        .expect("edit");
    store.snapshot()
}

#[test]
fn recovery_config_validation_and_filename_parsers_reject_invalid_inputs() {
    assert!(RecoveryConfig::default().validate().is_ok());

    let invalid_cases = [
        RecoveryConfig {
            interval: Duration::ZERO,
            ..RecoveryConfig::default()
        },
        RecoveryConfig {
            interval: Duration::from_secs(MAX_AUTORECOVER_INTERVAL_SECS + 1),
            ..RecoveryConfig::default()
        },
        RecoveryConfig {
            max_generations: 0,
            ..RecoveryConfig::default()
        },
        RecoveryConfig {
            max_generations: MAX_GENERATIONS + 1,
            ..RecoveryConfig::default()
        },
        RecoveryConfig {
            max_snapshot_bytes: 0,
            ..RecoveryConfig::default()
        },
        RecoveryConfig {
            max_snapshot_bytes: MAX_SNAPSHOT_BYTES + 1,
            ..RecoveryConfig::default()
        },
        RecoveryConfig {
            max_profile_bytes: 0,
            ..RecoveryConfig::default()
        },
        RecoveryConfig {
            max_profile_bytes: MAX_PROFILE_RECOVERY_BYTES + 1,
            ..RecoveryConfig::default()
        },
    ];
    for cfg in invalid_cases {
        assert!(matches!(
            cfg.validate(),
            Err(RecoveryError::InvalidConfig(_))
        ));
    }

    assert_eq!(
        parse_generation_file("gen-000001.docx"),
        Some((1, GenFileKind::Docx))
    );
    assert_eq!(
        parse_generation_file("gen-000012.meta.json"),
        Some((12, GenFileKind::Meta))
    );
    assert_eq!(parse_generation_file("gen-000000.docx"), None);
    assert_eq!(parse_generation_file("bad.txt"), None);
    assert_eq!(sha256_hex_str(b"").len(), 64);
}

#[test]
fn recovery_store_lifecycle_prunes_falls_back_on_corruption_and_discards() {
    let tmp = StoreTempDir::new("lifecycle");
    let rec_dir = tmp.0.join("rec");
    let store = RecoveryStore::new(
        &rec_dir,
        RecoveryConfig {
            max_generations: 2,
            ..RecoveryConfig::default()
        },
    )
    .expect("store");
    assert_eq!(store.recovery_dir(), rec_dir.as_path());
    assert!(store.scan_recoverable().expect("empty scan").is_empty());

    let doc_id = DocumentId::new("draft_alpha").expect("doc id");
    assert!(matches!(
        store.restore_draft(&doc_id),
        Err(RecoveryError::DraftNotFound(_))
    ));

    for (idx, txt) in ["rev1", "rev2", "rev3"].into_iter().enumerate() {
        let rev = RevisionId((idx + 1) as u64);
        let pkg = pkg_with_text(txt);
        store
            .write_snapshot(&doc_id, rev, &pkg, Some("notes.docx"))
            .expect("write snapshot");
    }
    let drafts = store.scan_recoverable().expect("scan");
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].generation_count, 2);

    // Corrupt newest generation payload to force fallback to older verified generation with warnings.
    let latest_gen_docx = rec_dir.join("draft_alpha").join("gen-000003.docx");
    fs::write(&latest_gen_docx, b"corrupted").expect("corrupt latest");
    let restored = store.restore_draft(&doc_id).expect("fallback restore");
    assert_eq!(restored.meta.generation, 2);
    assert!(!restored.warnings.is_empty());

    let held_lock = store.lock_document(&doc_id).expect("lock held");
    assert!(store.scan_recoverable().expect("skip locked").is_empty());
    drop(held_lock);

    store.discard_document(&doc_id).expect("discard");
    assert!(store.scan_recoverable().expect("post-discard").is_empty());
}

#[test]
fn profile_cap_counts_retained_files_and_serializes_writers() {
    let tmp = StoreTempDir::new("shared-budget");
    let store = RecoveryStore::new(
        &tmp.0,
        RecoveryConfig {
            max_profile_bytes: 8192,
            ..RecoveryConfig::default()
        },
    )
    .unwrap();
    let results = std::thread::scope(|scope| {
        let write = |name| {
            store.write_original_backup(&DocumentId::new(name).unwrap(), &[0; 5000], "txt", None)
        };
        let a = scope.spawn(move || write("a"));
        let b = scope.spawn(move || write("b"));
        [a.join().unwrap(), b.join().unwrap()]
    });
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| matches!(r, Err(RecoveryError::LimitExceeded(_))))
            .count(),
        1
    );
    let id = DocumentId::new(if results[0].is_ok() { "a" } else { "b" }).unwrap();
    let size = super::compute_recovery_dir_bytes(&tmp.0, None).unwrap();
    let spare = 8192 - size;
    let extra = tmp.0.join(id.as_str()).join("retained.bin");
    fs::write(&extra, vec![0; spare as usize]).unwrap();
    store
        .write_original_backup(&id, &[0; 5000], "txt", None)
        .unwrap();
    assert!(matches!(
        store.write_original_backup(&id, &[0; 5001], "txt", None),
        Err(RecoveryError::LimitExceeded(_))
    ));
    assert_eq!(
        super::compute_recovery_dir_bytes(&tmp.0, None).unwrap(),
        8192
    );
}

#[test]
fn profile_cap_accounts_for_original_and_snapshot_in_both_orders() {
    for original_first in [true, false] {
        let tmp = StoreTempDir::new("combined-budget");
        let store = RecoveryStore::new(
            &tmp.0,
            RecoveryConfig {
                max_profile_bytes: 8192,
                ..RecoveryConfig::default()
            },
        )
        .unwrap();
        let id = DocumentId::new("draft").unwrap();
        let backup = || store.write_original_backup(&id, &[b'x'; 7500], "txt", None);
        let snapshot =
            || store.write_snapshot(&id, RevisionId(1), &OoxmlPackage::new_blank(), None);
        if original_first {
            backup().unwrap();
            backup().unwrap();
            assert!(matches!(snapshot(), Err(RecoveryError::LimitExceeded(_))));
            assert_eq!(
                store
                    .read_original_backup(&id)
                    .unwrap()
                    .unwrap()
                    .bytes
                    .len(),
                7500
            );
        } else {
            snapshot().unwrap();
            assert!(matches!(backup(), Err(RecoveryError::LimitExceeded(_))));
            store.restore_draft(&id).unwrap();
        }
    }
}

#[test]
fn original_backup_roundtrips_detects_tampering_and_survives_pruning() {
    let tmp = StoreTempDir::new("orig-bak");
    let rec_dir = tmp.0.join("rec");
    let store = RecoveryStore::new(
        &rec_dir,
        RecoveryConfig {
            max_generations: 1,
            ..RecoveryConfig::default()
        },
    )
    .expect("store");
    let doc_id = DocumentId::new("orig_doc").expect("doc id");
    assert!(store.read_original_backup(&doc_id).expect("none").is_none());

    let orig_bytes = b"ORIGINAL_BYTES_PAYLOAD";
    let meta = store
        .write_original_backup(&doc_id, orig_bytes, "docx", Some("notes.docx"))
        .expect("write original backup");
    assert_eq!(meta.byte_len, orig_bytes.len() as u64);
    assert_eq!(meta.format_id.as_ref(), "docx");

    // Writing multiple snapshot generations prunes older generations but preserves original.bak.
    for r in 1..=3u64 {
        store
            .write_snapshot(
                &doc_id,
                RevisionId(r),
                &pkg_with_text("edited"),
                Some("notes.docx"),
            )
            .expect("write snapshot");
    }
    let drafts = store.scan_recoverable().expect("scan drafts");
    assert_eq!(drafts.len(), 1);
    assert!(drafts[0].has_original_backup);

    let restored = store
        .read_original_backup(&doc_id)
        .expect("read original")
        .expect("present");
    assert_eq!(restored.bytes, orig_bytes);

    let backups = store
        .scan_original_backups()
        .expect("scan original backups");
    assert_eq!(backups.len(), 1);
    assert_eq!(backups[0].0, doc_id);

    // Tampering with original.bak triggers SHA-256 verification failure.
    fs::write(
        rec_dir.join("orig_doc").join("original.bak"),
        b"TAMPERED_BYTES_PAYLOAD",
    )
    .expect("tamper");
    assert!(matches!(
        store.read_original_backup(&doc_id),
        Err(RecoveryError::VerificationFailed(_, _))
    ));
}

#[cfg(windows)]
#[test]
fn pending_directory_deletion_can_resolve_to_missing_but_denial_is_not_ignored() {
    use super::scan_doc_dir::retry_on_transient_delete;
    use std::io::{Error, ErrorKind};

    let mut attempts = 0;
    let missing = retry_on_transient_delete::<(), _>(|| {
        attempts += 1;
        if attempts == 1 {
            Err(Error::from_raw_os_error(5))
        } else {
            Err(ErrorKind::NotFound.into())
        }
    });
    assert!(matches!(missing, Ok(None)));
    assert_eq!(attempts, 2);

    let denied = retry_on_transient_delete::<(), _>(|| Err(Error::from_raw_os_error(5)));
    assert!(
        matches!(denied, Err(RecoveryError::Io(err)) if err.kind() == ErrorKind::PermissionDenied)
    );
}
