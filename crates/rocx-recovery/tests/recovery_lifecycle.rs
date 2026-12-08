#![forbid(unsafe_code)]

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use rocx_contracts::{ResourceLimits, RevisionId};
use rocx_recovery::limits::{
    MAX_AUTORECOVER_INTERVAL_SECS, MAX_DOCUMENT_ID_LEN, MAX_GENERATIONS, MAX_META_JSON_BYTES,
    MAX_PROFILE_RECOVERY_BYTES, MAX_RECOVERY_DOCUMENTS, MAX_SNAPSHOT_BYTES, MAX_SOURCE_NAME_BYTES,
};
use rocx_recovery::{
    DocumentId, DocumentLock, RecoveryConfig, RecoveryError, RecoveryStore, RecoveryWorker,
    SnapshotMeta,
};
use rocx_store::{
    NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, TreeDocOp, TreeDocumentStore,
    canonical_ooxml_hash, project_final_paragraph_text,
};
use sha2::{Digest, Sha256};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(name: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rust-docx-recovery-{name}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp test dir");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn package_with_text(text: &str) -> OoxmlPackage {
    let mut store = TreeDocumentStore::new(OoxmlPackage::new_blank());
    let para_id = store.index().paragraphs()[0];
    store
        .transact([TreeDocOp::InsertText {
            paragraph_id: para_id,
            offset: 0,
            text: text.to_owned(),
        }])
        .expect("insert text");
    store.snapshot()
}

fn find_first_paragraph(elem: &OoxmlElement) -> Option<&OoxmlElement> {
    if elem.kind == NodeKind::Paragraph {
        return Some(elem);
    }
    for child in &elem.children {
        if let OoxmlNode::Element(child_elem) = child
            && let Some(found) = find_first_paragraph(child_elem)
        {
            return Some(found);
        }
    }
    None
}

fn first_paragraph_text(pkg: &OoxmlPackage) -> String {
    let para = find_first_paragraph(&pkg.main_part().root).expect("first paragraph present");
    project_final_paragraph_text(para)
}

fn dir_files_recursive(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                out.extend(dir_files_recursive(&path));
            } else {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

fn total_dir_bytes(dir: &Path) -> u64 {
    dir_files_recursive(dir)
        .into_iter()
        .filter_map(|p| fs::metadata(p).ok())
        .map(|m| m.len())
        .sum()
}

#[test]
fn atomic_write_verify_and_restore_as_untitled_preserves_source_file() {
    let root = TempTestDir::new("atomic-restore");
    let source_path = root.path().join("Quarterly Report.docx");
    let recovery_dir = root.path().join("recovery");

    let original_pkg = package_with_text("Original saved contents");
    let original_bytes = original_pkg.to_bytes().expect("serialize original");
    fs::write(&source_path, &original_bytes).expect("write source file");

    let modified_pkg = package_with_text("Unsaved draft edits 🚀");
    let expected_hash = canonical_ooxml_hash(modified_pkg.main_part());

    let store = RecoveryStore::new(&recovery_dir, RecoveryConfig::default()).expect("store");
    let doc_id = DocumentId::new("doc_quarterly_1").expect("valid doc id");
    let meta = store
        .write_snapshot(
            &doc_id,
            RevisionId(3),
            &modified_pkg,
            Some("Quarterly Report.docx"),
        )
        .expect("write snapshot");

    assert_eq!(meta.generation, 1);
    assert_eq!(meta.revision, 3);
    assert_eq!(meta.source_name.as_deref(), Some("Quarterly Report.docx"));

    let doc_dir = recovery_dir.join(doc_id.as_str());
    let temp_leftovers: Vec<_> = fs::read_dir(&doc_dir)
        .expect("read doc dir")
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".part"))
        .collect();
    assert!(temp_leftovers.is_empty(), "no temp .part files may remain");

    let drafts = store.scan_recoverable().expect("scan recoverable");
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].doc_id, doc_id);
    assert_eq!(drafts[0].meta.generation, 1);
    assert_eq!(drafts[0].meta.revision, 3);
    assert_eq!(
        drafts[0].meta.source_name.as_deref(),
        Some("Quarterly Report.docx")
    );
    assert!(drafts[0].warnings.is_empty());

    let restored = store.restore_draft(&doc_id).expect("restore draft");
    assert_eq!(restored.doc_id, doc_id);
    assert_eq!(restored.meta.generation, 1);
    assert_eq!(restored.meta.revision, 3);
    assert_eq!(
        restored.meta.source_name.as_deref(),
        Some("Quarterly Report.docx")
    );
    assert!(restored.warnings.is_empty());
    assert_eq!(
        canonical_ooxml_hash(restored.package.main_part()),
        expected_hash
    );
    assert_eq!(
        first_paragraph_text(&restored.package),
        "Unsaved draft edits 🚀"
    );

    let reserialized = restored.package.to_bytes().expect("reserialize restored");
    let (reopened, open_warnings) =
        OoxmlPackage::from_bytes(&reserialized, &ResourceLimits::DEFAULT).expect("reopen restored");
    assert!(open_warnings.is_empty());
    assert_eq!(first_paragraph_text(&reopened), "Unsaved draft edits 🚀");

    // Restoring as untitled must never touch the original source .docx file.
    let disk_bytes = fs::read(&source_path).expect("read source file");
    assert_eq!(disk_bytes, original_bytes);
}

#[test]
fn corrupt_newest_generation_falls_back_to_prior_verified_generation() {
    let root = TempTestDir::new("corrupt-fallback");
    let recovery_dir = root.path().join("recovery");
    let store = RecoveryStore::new(&recovery_dir, RecoveryConfig::default()).expect("store");

    // Case A: Corrupt payload in generation 2 falls back to verified generation 1.
    let doc_payload = DocumentId::new("doc_corrupt_payload").expect("doc id");
    let pkg1 = package_with_text("Verified Generation One");
    let pkg2 = package_with_text("Corrupted Generation Two");
    store
        .write_snapshot(&doc_payload, RevisionId(1), &pkg1, Some("PayloadTest.docx"))
        .expect("write gen 1");
    store
        .write_snapshot(&doc_payload, RevisionId(2), &pkg2, Some("PayloadTest.docx"))
        .expect("write gen 2");

    let gen2_docx = recovery_dir
        .join(doc_payload.as_str())
        .join("gen-000002.docx");
    let mut bytes = fs::read(&gen2_docx).expect("read gen 2 docx");
    bytes[0] ^= 0xFF;
    let last = bytes.len() - 1;
    bytes[last] ^= 0xFF;
    fs::write(&gen2_docx, &bytes).expect("corrupt gen 2 docx");

    let drafts = store.scan_recoverable().expect("scan with corrupt gen 2");
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].meta.generation, 1);
    assert!(!drafts[0].warnings.is_empty());

    let restored_a = store
        .restore_draft(&doc_payload)
        .expect("fallback restore gen 1");
    assert_eq!(restored_a.meta.generation, 1);
    assert_eq!(restored_a.meta.revision, 1);
    assert_eq!(
        first_paragraph_text(&restored_a.package),
        "Verified Generation One"
    );
    assert!(
        !restored_a.warnings.is_empty(),
        "must emit fallback notice when newest generation is corrupt"
    );

    // Case B: Corrupt metadata JSON in generation 2 falls back to verified generation 1.
    let doc_meta = DocumentId::new("doc_corrupt_meta").expect("doc id");
    store
        .write_snapshot(&doc_meta, RevisionId(10), &pkg1, Some("MetaTest.docx"))
        .expect("write gen 1");
    store
        .write_snapshot(&doc_meta, RevisionId(11), &pkg2, Some("MetaTest.docx"))
        .expect("write gen 2");

    let gen2_meta = recovery_dir
        .join(doc_meta.as_str())
        .join("gen-000002.meta.json");
    fs::write(&gen2_meta, b"{truncated_corrupt_json").expect("corrupt gen 2 meta");

    let restored_b = store
        .restore_draft(&doc_meta)
        .expect("fallback restore gen 1 on bad meta");
    assert_eq!(restored_b.meta.generation, 1);
    assert_eq!(restored_b.meta.revision, 10);
    assert_eq!(
        first_paragraph_text(&restored_b.package),
        "Verified Generation One"
    );
    assert!(!restored_b.warnings.is_empty());

    // Case C: SHA-256 mismatch in metadata falls back cleanly.
    let doc_sha = DocumentId::new("doc_corrupt_sha").expect("doc id");
    store
        .write_snapshot(&doc_sha, RevisionId(20), &pkg1, Some("ShaTest.docx"))
        .expect("write gen 1");
    let m2 = store
        .write_snapshot(&doc_sha, RevisionId(21), &pkg2, Some("ShaTest.docx"))
        .expect("write gen 2");
    let gen2_sha_meta = recovery_dir
        .join(doc_sha.as_str())
        .join("gen-000002.meta.json");
    let mut tampered = m2;
    tampered.sha256_hex = "0".repeat(64).into_boxed_str();
    fs::write(
        &gen2_sha_meta,
        serde_json::to_vec(&tampered).expect("serialize tampered"),
    )
    .expect("overwrite meta with wrong sha256");

    let restored_c = store
        .restore_draft(&doc_sha)
        .expect("fallback restore on sha mismatch");
    assert_eq!(restored_c.meta.generation, 1);
    assert_eq!(
        first_paragraph_text(&restored_c.package),
        "Verified Generation One"
    );
    assert!(!restored_c.warnings.is_empty());
}

#[test]
fn active_os_file_lock_blocks_concurrent_scan_and_reclaim() {
    let root = TempTestDir::new("lock-contention");
    let recovery_dir = root.path().join("recovery");

    let store1 = RecoveryStore::new(&recovery_dir, RecoveryConfig::default()).expect("store 1");
    let store2 = RecoveryStore::new(&recovery_dir, RecoveryConfig::default()).expect("store 2");

    let locked_id = DocumentId::new("doc_locked").expect("doc id");
    let unlocked_id = DocumentId::new("doc_unlocked").expect("doc id");

    store1
        .write_snapshot(
            &locked_id,
            RevisionId(1),
            &package_with_text("Locked Draft"),
            Some("Locked.docx"),
        )
        .expect("write locked draft");
    store1
        .write_snapshot(
            &unlocked_id,
            RevisionId(1),
            &package_with_text("Unlocked Draft"),
            Some("Unlocked.docx"),
        )
        .expect("write unlocked draft");

    let lock1 = store1.lock_document(&locked_id).expect("acquire lock 1");
    assert!(recovery_dir.join("doc_locked.lock").exists());

    // Sibling store2 must exclude locked_id from scan and reject restore/discard/lock.
    let scanned = store2.scan_recoverable().expect("scan from store 2");
    assert_eq!(scanned.len(), 1);
    assert_eq!(scanned[0].doc_id, unlocked_id);

    assert!(matches!(
        store2.restore_draft(&locked_id),
        Err(RecoveryError::DocumentLocked(_))
    ));
    assert!(matches!(
        store2.discard_document(&locked_id),
        Err(RecoveryError::DocumentLocked(_))
    ));
    assert!(matches!(
        store2.lock_document(&locked_id),
        Err(RecoveryError::DocumentLocked(_))
    ));

    // Releasing handle 1 allows store 2 to scan, restore, and discard cleanly.
    drop(lock1);

    let scanned_after = store2.scan_recoverable().expect("scan after unlock");
    assert_eq!(scanned_after.len(), 2);

    let restored = store2
        .restore_draft(&locked_id)
        .expect("restore after unlock");
    assert_eq!(first_paragraph_text(&restored.package), "Locked Draft");

    store2
        .discard_document(&locked_id)
        .expect("discard after unlock");
    assert!(!recovery_dir.join("doc_locked").exists());
    assert!(!recovery_dir.join("doc_locked.lock").exists());
}

#[test]
fn worker_throttles_dirty_revisions_and_cleans_up_on_save_or_discard() {
    let root = TempTestDir::new("worker-throttle");
    let recovery_dir = root.path().join("recovery");
    let pkgs: Vec<OoxmlPackage> = (1..=6u64)
        .map(|rev| package_with_text(&format!("Revision {rev}")))
        .collect();

    // 1. Long throttle interval deterministically validates throttling, coalescing, unchanged-rev
    //    skip, allow_autorecover = false, mark_saved_and_clear, and unregister cleanup.
    let cfg = RecoveryConfig {
        interval: Duration::from_secs(60),
        ..RecoveryConfig::default()
    };
    let store = RecoveryStore::new(&recovery_dir, cfg).expect("store");
    let worker = RecoveryWorker::spawn(store).expect("spawn worker");
    let handle = worker.handle();

    let doc_active = DocumentId::new("doc_worker_active").expect("doc id");
    let doc_disabled = DocumentId::new("doc_worker_disabled").expect("doc id");

    handle
        .register_document(doc_active.clone(), Some("Active.docx".to_owned()), true)
        .expect("register active");
    handle
        .register_document(
            doc_disabled.clone(),
            Some("Disabled.docx".to_owned()),
            false,
        )
        .expect("register disabled");

    for (idx, pkg) in pkgs.iter().take(5).enumerate() {
        let rev = (idx + 1) as u64;
        handle
            .notify_dirty(&doc_active, RevisionId(rev), pkg)
            .expect("notify active");
        handle
            .notify_dirty(&doc_disabled, RevisionId(rev), pkg)
            .expect("notify disabled");
    }

    let active_dir = recovery_dir.join(doc_active.as_str());
    assert!(
        !active_dir.exists(),
        "dirty notifications must be throttled until interval or flush_now"
    );

    worker.flush_now().expect("flush coalesced revisions 1..=5");

    assert!(
        !recovery_dir.join(doc_disabled.as_str()).exists(),
        "allow_autorecover = false must write zero files"
    );

    let files = dir_files_recursive(&active_dir);
    assert_eq!(
        files.len(),
        2,
        "coalesced revisions 1..=5 must write exactly 1 .docx + 1 .meta.json, got {files:?}"
    );
    assert!(active_dir.join("gen-000001.docx").exists());
    assert!(active_dir.join("gen-000001.meta.json").exists());
    let written_meta: SnapshotMeta = serde_json::from_slice(
        &fs::read(active_dir.join("gen-000001.meta.json")).expect("read gen 1 meta"),
    )
    .expect("parse gen 1 meta");
    assert_eq!(written_meta.revision, 5);

    // Unchanged revision must skip redundant write.
    handle
        .notify_dirty(&doc_active, RevisionId(5), &pkgs[4])
        .expect("notify unchanged revision");
    worker.flush_now().expect("flush after unchanged rev");
    let files_after_same_rev = dir_files_recursive(&active_dir);
    assert_eq!(
        files_after_same_rev.len(),
        2,
        "unchanged revision must skip redundant generation write"
    );

    // mark_saved_and_clear deletes snapshot dir while keeping doc registered & locked.
    handle
        .mark_saved_and_clear(&doc_active)
        .expect("mark saved and clear");
    assert!(
        !active_dir.exists(),
        "mark_saved_and_clear must delete generation and meta directory"
    );
    let sibling_store =
        RecoveryStore::new(&recovery_dir, RecoveryConfig::default()).expect("sibling store");
    assert!(
        matches!(
            sibling_store.lock_document(&doc_active),
            Err(RecoveryError::DocumentLocked(_))
        ),
        "document must remain locked while still registered after mark_saved_and_clear"
    );

    // Subsequent edit writes cleanly again.
    handle
        .notify_dirty(&doc_active, RevisionId(6), &pkgs[5])
        .expect("notify rev 6");
    worker.flush_now().expect("flush rev 6");
    assert!(active_dir.exists());

    // unregister_document removes snapshots and releases lock file cleanly.
    handle
        .unregister_document(&doc_active)
        .expect("unregister active");
    assert!(!active_dir.exists());
    assert!(!recovery_dir.join("doc_worker_active.lock").exists());

    drop(worker);
    assert!(!recovery_dir.join("doc_worker_disabled.lock").exists());

    // 2. Background interval tick writes automatically without flush_now() within 10s deadline.
    let tick_recovery = root.path().join("recovery-tick");
    let tick_cfg = RecoveryConfig {
        interval: Duration::from_millis(120),
        ..RecoveryConfig::default()
    };
    let tick_store = RecoveryStore::new(&tick_recovery, tick_cfg).expect("tick store");
    let tick_worker = RecoveryWorker::spawn(tick_store).expect("spawn tick worker");
    let doc_tick = DocumentId::new("doc_tick").expect("tick id");
    tick_worker
        .register_document(doc_tick.clone(), Some("Tick.docx".to_owned()), true)
        .expect("register tick doc");
    tick_worker
        .notify_dirty(&doc_tick, RevisionId(1), &pkgs[0])
        .expect("notify tick doc");

    let tick_dir = tick_recovery.join(doc_tick.as_str());
    let tick_meta_path = tick_dir.join("gen-000001.meta.json");
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let mut flushed = false;
    while std::time::Instant::now() < deadline {
        if tick_meta_path.exists() {
            flushed = true;
            break;
        }
        thread::sleep(Duration::from_millis(15));
    }
    assert!(
        flushed,
        "background AutoRecover interval tick did not commit {} within 10s",
        tick_meta_path.display()
    );

    let tick_files = dir_files_recursive(&tick_dir);
    assert_eq!(
        tick_files.len(),
        2,
        "background tick must leave exactly 2 committed files, got {tick_files:?}"
    );
    let tick_meta: SnapshotMeta =
        serde_json::from_slice(&fs::read(&tick_meta_path).expect("read tick meta"))
            .expect("parse tick meta");
    assert_eq!(tick_meta.revision, 1);

    tick_worker.shutdown();
    assert!(!tick_recovery.join("doc_tick.lock").exists());
}

#[test]
fn enforces_snapshot_profile_and_id_traversal_limits() {
    let too_long = "a".repeat(MAX_DOCUMENT_ID_LEN + 1);
    for bad_id in [
        "",
        ".",
        "..",
        "../x",
        "a/b",
        r"a\b",
        "bad id",
        "bad\0id",
        "café",
        too_long.as_str(),
    ] {
        assert!(
            matches!(
                DocumentId::new(bad_id),
                Err(RecoveryError::InvalidDocumentId(_))
            ),
            "expected InvalidDocumentId for {bad_id:?}"
        );
    }

    let max_len_id = "a".repeat(MAX_DOCUMENT_ID_LEN);
    assert_eq!(
        DocumentId::new(max_len_id.as_str())
            .expect("64-char ASCII id valid")
            .as_str(),
        max_len_id
    );

    let root = TempTestDir::new("limits");
    let pkg = package_with_text("Bounded document payload");
    let pkg_len = pkg.to_bytes().expect("serialize").len();

    // 1. Reject single snapshot exceeding max_snapshot_bytes.
    let small_snap_dir = root.path().join("small-snap");
    let small_snap_store = RecoveryStore::new(
        &small_snap_dir,
        RecoveryConfig {
            max_snapshot_bytes: pkg_len.saturating_sub(1).max(1),
            ..RecoveryConfig::default()
        },
    )
    .expect("small snap store");
    let id1 = DocumentId::new("doc_oversize").expect("id1");
    assert!(matches!(
        small_snap_store.write_snapshot(&id1, RevisionId(1), &pkg, None),
        Err(RecoveryError::LimitExceeded(_))
    ));
    assert!(!small_snap_dir.join("doc_oversize").exists());

    // 2. Measure exact one-snapshot footprint, then enforce max_profile_bytes across docs.
    let profile_dir = root.path().join("profile-cap");
    let probe_store =
        RecoveryStore::new(&profile_dir, RecoveryConfig::default()).expect("probe store");
    let doc_a = DocumentId::new("doc_a").expect("doc_a");
    probe_store
        .write_snapshot(&doc_a, RevisionId(1), &pkg, Some("A.docx"))
        .expect("probe write");
    let single_doc_total_bytes = total_dir_bytes(&profile_dir);
    probe_store.discard_document(&doc_a).expect("discard probe");

    let cap_bytes = single_doc_total_bytes + (single_doc_total_bytes / 2);
    let capped_store = RecoveryStore::new(
        &profile_dir,
        RecoveryConfig {
            max_profile_bytes: cap_bytes,
            ..RecoveryConfig::default()
        },
    )
    .expect("capped store");

    capped_store
        .write_snapshot(&doc_a, RevisionId(1), &pkg, Some("A.docx"))
        .expect("first doc fits within profile cap");
    let doc_b = DocumentId::new("doc_b").expect("doc_b");
    assert!(
        matches!(
            capped_store.write_snapshot(&doc_b, RevisionId(1), &pkg, Some("B.docx")),
            Err(RecoveryError::LimitExceeded(_))
        ),
        "second doc exceeding max_profile_bytes must be rejected"
    );
    assert!(total_dir_bytes(&profile_dir) <= cap_bytes);

    // 3. Bound reads on corrupt oversized .meta.json and .docx files on disk without OOM.
    let bounded_dir = root.path().join("bounded-reads");
    let bounded_snap_cap = pkg_len + 1024;
    let bounded_store = RecoveryStore::new(
        &bounded_dir,
        RecoveryConfig {
            max_snapshot_bytes: bounded_snap_cap,
            ..RecoveryConfig::default()
        },
    )
    .expect("bounded store");
    let doc_bound = DocumentId::new("doc_bounded").expect("doc_bound");
    let meta1 = bounded_store
        .write_snapshot(&doc_bound, RevisionId(1), &pkg, Some("Good.docx"))
        .expect("write good gen 1");

    let bound_doc_dir = bounded_dir.join(doc_bound.as_str());

    // Oversized gen-000002.meta.json (> MAX_META_JSON_BYTES).
    let huge_meta_path = bound_doc_dir.join("gen-000002.meta.json");
    let mut f_meta = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&huge_meta_path)
        .expect("create huge meta");
    f_meta
        .write_all(&vec![b' '; MAX_META_JSON_BYTES + 4096])
        .expect("write huge meta");
    fs::write(bound_doc_dir.join("gen-000002.docx"), b"placeholder").expect("write gen2 docx");

    // Oversized gen-000003.docx (> max_snapshot_bytes) with matching metadata.
    let huge_docx_len = bounded_snap_cap + 4096;
    fs::write(
        bound_doc_dir.join("gen-000003.docx"),
        vec![b'P'; huge_docx_len],
    )
    .expect("write huge docx");
    let mut meta3 = meta1;
    meta3.generation = 3;
    meta3.byte_len = huge_docx_len as u64;
    fs::write(
        bound_doc_dir.join("gen-000003.meta.json"),
        serde_json::to_vec(&meta3).expect("serialize meta3"),
    )
    .expect("write meta3");

    let restored = bounded_store
        .restore_draft(&doc_bound)
        .expect("must skip oversized corrupt gens and recover gen 1");
    assert_eq!(restored.meta.generation, 1);
    assert_eq!(
        first_paragraph_text(&restored.package),
        "Bounded document payload"
    );
    assert!(restored.warnings.len() >= 2);
}

#[test]
fn prunes_generations_and_rejects_invalid_configs_and_unsafe_paths() {
    // 1. Validate RecoveryConfig bounds.
    let bad_configs = [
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
    let root = TempTestDir::new("prune-and-config");
    for cfg in bad_configs {
        assert!(
            matches!(
                RecoveryStore::new(root.path().join("bad"), cfg),
                Err(RecoveryError::InvalidConfig(_))
            ),
            "expected InvalidConfig for {cfg:?}"
        );
    }

    // 2. Generation pruning keeps only newest max_generations (2) on disk.
    let gen_dir = root.path().join("gen-prune");
    let store = RecoveryStore::new(
        &gen_dir,
        RecoveryConfig {
            max_generations: 2,
            ..RecoveryConfig::default()
        },
    )
    .expect("store");
    let doc_id = DocumentId::new("doc_prune").expect("doc id");
    for rev in 1..=3u64 {
        let pkg = package_with_text(&format!("Gen {rev}"));
        store
            .write_snapshot(&doc_id, RevisionId(rev), &pkg, Some("Prune.docx"))
            .expect("write snapshot");
    }
    let doc_dir = gen_dir.join("doc_prune");
    assert!(!doc_dir.join("gen-000001.docx").exists());
    assert!(!doc_dir.join("gen-000001.meta.json").exists());
    assert!(doc_dir.join("gen-000002.docx").exists());
    assert!(doc_dir.join("gen-000003.docx").exists());
    let restored = store.restore_draft(&doc_id).expect("restore gen 3");
    assert_eq!(restored.meta.generation, 3);
    assert_eq!(first_paragraph_text(&restored.package), "Gen 3");

    // 3. Same-doc profile pressure prunes down to 1 generation when 2 gens exceed max_profile_bytes.
    let one_gen_bytes = total_dir_bytes(&gen_dir) / 2;
    let tight_dir = root.path().join("tight-profile");
    let tight_store = RecoveryStore::new(
        &tight_dir,
        RecoveryConfig {
            max_generations: 2,
            max_profile_bytes: one_gen_bytes + (one_gen_bytes / 2),
            ..RecoveryConfig::default()
        },
    )
    .expect("tight store");
    let tight_id = DocumentId::new("doc_tight").expect("tight id");
    tight_store
        .write_snapshot(
            &tight_id,
            RevisionId(1),
            &package_with_text("Gen 1"),
            Some("Tight.docx"),
        )
        .expect("tight gen 1");
    tight_store
        .write_snapshot(
            &tight_id,
            RevisionId(2),
            &package_with_text("Gen 2"),
            Some("Tight.docx"),
        )
        .expect("tight gen 2 prunes gen 1 to fit profile cap");
    assert!(!tight_dir.join("doc_tight").join("gen-000001.docx").exists());
    assert!(tight_dir.join("doc_tight").join("gen-000002.docx").exists());

    // 4. Reject non-directory recovery root and directory-shaped lock target hazards.
    let file_as_dir = root.path().join("not-a-dir");
    fs::write(&file_as_dir, b"regular file").expect("create regular file");
    let bad_root_store =
        RecoveryStore::new(&file_as_dir, RecoveryConfig::default()).expect("construct store");
    assert!(matches!(
        bad_root_store.lock_document(&doc_id),
        Err(RecoveryError::UnsafePath(_, _))
    ));

    let lock_hazard_dir = root.path().join("lock-hazard");
    fs::create_dir_all(lock_hazard_dir.join("doc_dir_lock.lock")).expect("create dir as lock");
    let hazard_store =
        RecoveryStore::new(&lock_hazard_dir, RecoveryConfig::default()).expect("hazard store");
    let hazard_id = DocumentId::new("doc_dir_lock").expect("hazard id");
    assert!(matches!(
        hazard_store.lock_document(&hazard_id),
        Err(RecoveryError::UnsafePath(_, _))
    ));

    #[cfg(unix)]
    {
        let sym_root = root.path().join("sym-root");
        let outside = root.path().join("outside");
        fs::create_dir_all(&outside).expect("outside dir");
        std::os::unix::fs::symlink(&outside, &sym_root).expect("create unix symlink");
        let sym_store =
            RecoveryStore::new(&sym_root, RecoveryConfig::default()).expect("sym store");
        assert!(matches!(
            sym_store.lock_document(&doc_id),
            Err(RecoveryError::UnsafePath(_, _))
        ));
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0F) as usize] as char);
    }
    out
}

fn write_raw_committed_generation(
    doc_dir: &Path,
    generation: u64,
    revision: u64,
    payload: &[u8],
    source_name: Option<&str>,
) {
    fs::create_dir_all(doc_dir).expect("create doc dir");
    fs::write(doc_dir.join(format!("gen-{generation:06}.docx")), payload).expect("write payload");
    let meta = SnapshotMeta {
        generation,
        revision,
        sha256_hex: sha256_hex(payload).into_boxed_str(),
        source_name: source_name.map(Box::<str>::from),
        timestamp_epoch_secs: 1_700_000_000,
        byte_len: payload.len() as u64,
    };
    fs::write(
        doc_dir.join(format!("gen-{generation:06}.meta.json")),
        serde_json::to_vec(&meta).expect("serialize meta"),
    )
    .expect("write meta");
}

#[cfg(windows)]
#[test]
fn rejects_windows_ntfs_junction_recovery_roots_and_subdirs() {
    use std::process::Command;

    let root = TempTestDir::new("ntfs-junction");
    let outside = root.path().join("outside");
    fs::create_dir_all(&outside).expect("create outside dir");

    let junc_root = root.path().join("junc-root");
    let status = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junc_root)
        .arg(&outside)
        .status()
        .expect("run mklink /J");
    assert!(status.success(), "mklink /J must succeed");

    let junc_store = RecoveryStore::new(&junc_root, RecoveryConfig::default()).expect("junc store");
    let doc_id = DocumentId::new("doc_junc").expect("doc id");
    assert!(matches!(
        junc_store.lock_document(&doc_id),
        Err(RecoveryError::UnsafePath(_, _))
    ));
    assert!(matches!(
        junc_store.scan_recoverable(),
        Err(RecoveryError::UnsafePath(_, _))
    ));
    assert!(matches!(
        junc_store.restore_draft(&doc_id),
        Err(RecoveryError::UnsafePath(_, _))
    ));

    let real_rec = root.path().join("real-rec");
    let real_store = RecoveryStore::new(&real_rec, RecoveryConfig::default()).expect("real store");
    let doc_ok = DocumentId::new("doc_ok").expect("doc ok");
    real_store
        .write_snapshot(
            &doc_ok,
            RevisionId(1),
            &package_with_text("Valid"),
            Some("Ok.docx"),
        )
        .expect("write valid doc");

    let doc_sub_junc = real_rec.join("doc_sub_junc");
    let sub_status = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&doc_sub_junc)
        .arg(&outside)
        .status()
        .expect("run mklink /J for subdir");
    assert!(sub_status.success(), "subdir mklink /J must succeed");

    let scanned = real_store.scan_recoverable().expect("scan skips junction");
    assert_eq!(scanned.len(), 1);
    assert_eq!(scanned[0].doc_id, doc_ok);

    let bad_sub_id = DocumentId::new("doc_sub_junc").expect("bad sub id");
    assert!(matches!(
        real_store.restore_draft(&bad_sub_id),
        Err(RecoveryError::UnsafePath(_, _))
    ));
    assert!(!real_rec.join("doc_sub_junc.lock").exists());

    let _ = fs::remove_dir(&doc_sub_junc);
    let _ = fs::remove_dir(&junc_root);
}

#[test]
fn enforces_max_recovery_documents_and_avoids_stray_lock_files() {
    let root = TempTestDir::new("max-docs-stray-locks");
    let rec_dir = root.path().join("rec");
    let cfg = RecoveryConfig {
        interval: Duration::from_secs(60),
        ..RecoveryConfig::default()
    };
    let store = RecoveryStore::new(&rec_dir, cfg).expect("store");

    // Failed restore, discard, and oversize/invalid write_snapshot must create zero stray .lock files.
    let unknown_id = DocumentId::new("doc_unknown").expect("unknown id");
    assert!(matches!(
        store.restore_draft(&unknown_id),
        Err(RecoveryError::DraftNotFound(_))
    ));
    store.discard_document(&unknown_id).expect("discard absent");
    assert!(!rec_dir.exists());

    let pkg = package_with_text("Stray lock test payload");
    let bad_source = "x".repeat(MAX_SOURCE_NAME_BYTES + 1);
    let bad_src_id = DocumentId::new("doc_bad_src").expect("bad src id");
    assert!(matches!(
        store.write_snapshot(&bad_src_id, RevisionId(1), &pkg, Some(&bad_source)),
        Err(RecoveryError::LimitExceeded(_))
    ));
    assert!(!rec_dir.join("doc_bad_src.lock").exists());

    let tight_dir = root.path().join("tight");
    let tight_store = RecoveryStore::new(
        &tight_dir,
        RecoveryConfig {
            max_snapshot_bytes: 16,
            ..RecoveryConfig::default()
        },
    )
    .expect("tight store");
    let over_id = DocumentId::new("doc_over").expect("over id");
    assert!(matches!(
        tight_store.write_snapshot(&over_id, RevisionId(1), &pkg, None),
        Err(RecoveryError::LimitExceeded(_))
    ));
    assert!(!tight_dir.exists());

    // Worker enforces MAX_RECOVERY_DOCUMENTS without creating stray .lock for doc 257.
    let worker = RecoveryWorker::spawn(store).expect("spawn worker");
    for i in 0..MAX_RECOVERY_DOCUMENTS {
        let doc_id = DocumentId::new(format!("doc_{i:03}")).expect("doc id");
        worker
            .register_document(doc_id, None, false)
            .expect("register within limit");
    }
    let overflow_id = DocumentId::new("doc_overflow").expect("overflow id");
    assert!(matches!(
        worker.register_document(overflow_id, None, true),
        Err(RecoveryError::LimitExceeded(_))
    ));
    assert!(!rec_dir.join("doc_overflow.lock").exists());

    worker.shutdown();
}

#[test]
fn all_corrupt_orphan_fallback_and_encrypted_ole2_handling() {
    let root = TempTestDir::new("corrupt-orphan-ole2");
    let rec_dir = root.path().join("rec");
    let store = RecoveryStore::new(&rec_dir, RecoveryConfig::default()).expect("store");
    let pkg1 = package_with_text("Valid Gen One");
    let pkg2 = package_with_text("Valid Gen Two");

    // 1. All committed generations corrupt -> VerificationFailed on restore, skipped in scan.
    let doc_all_corrupt = DocumentId::new("doc_all_corrupt").expect("id");
    store
        .write_snapshot(&doc_all_corrupt, RevisionId(1), &pkg1, Some("AllBad.docx"))
        .expect("write 1");
    store
        .write_snapshot(&doc_all_corrupt, RevisionId(2), &pkg2, Some("AllBad.docx"))
        .expect("write 2");
    fs::write(
        rec_dir.join("doc_all_corrupt").join("gen-000001.docx"),
        b"not a zip",
    )
    .expect("corrupt gen 1");
    fs::write(
        rec_dir.join("doc_all_corrupt").join("gen-000002.docx"),
        b"also not a zip",
    )
    .expect("corrupt gen 2");

    assert!(matches!(
        store.restore_draft(&doc_all_corrupt),
        Err(RecoveryError::VerificationFailed(_, _))
    ));
    assert!(
        store
            .scan_recoverable()
            .expect("scan skips all-bad")
            .is_empty()
    );

    // 2. Orphan single-file generations (missing .meta.json and missing .docx) fall back cleanly.
    let doc_orphan = DocumentId::new("doc_orphan").expect("orphan id");
    let meta1 = store
        .write_snapshot(&doc_orphan, RevisionId(1), &pkg1, Some("Orphan.docx"))
        .expect("write valid gen 1");
    let orphan_dir = rec_dir.join("doc_orphan");
    fs::write(
        orphan_dir.join("gen-000002.docx"),
        pkg2.to_bytes().expect("bytes"),
    )
    .expect("write orphan docx");
    let mut meta3 = meta1;
    meta3.generation = 3;
    fs::write(
        orphan_dir.join("gen-000003.meta.json"),
        serde_json::to_vec(&meta3).expect("serialize meta3"),
    )
    .expect("write orphan meta");

    let restored_orphan = store.restore_draft(&doc_orphan).expect("fallback to gen 1");
    assert_eq!(restored_orphan.meta.generation, 1);
    assert_eq!(
        first_paragraph_text(&restored_orphan.package),
        "Valid Gen One"
    );
    assert!(restored_orphan.warnings.len() >= 2);

    // 3. Encrypted OLE2 .docx payload with matching valid SHA-256 & byte_len is rejected.
    let ole2_bytes = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1encrypted-ms-offcrypto-stream";
    let doc_ole_only = DocumentId::new("doc_ole_only").expect("ole only id");
    write_raw_committed_generation(
        &rec_dir.join("doc_ole_only"),
        1,
        1,
        ole2_bytes,
        Some("Encrypted.docx"),
    );
    let err = store
        .restore_draft(&doc_ole_only)
        .expect_err("sole encrypted OLE2 generation must fail verification");
    assert!(
        matches!(err, RecoveryError::VerificationFailed(_, ref msg) if msg.contains("encrypted")),
        "unexpected error for OLE2 snapshot: {err:?}"
    );

    let doc_ole_fallback = DocumentId::new("doc_ole_fallback").expect("ole fallback id");
    store
        .write_snapshot(
            &doc_ole_fallback,
            RevisionId(1),
            &pkg1,
            Some("Fallback.docx"),
        )
        .expect("write good gen 1");
    write_raw_committed_generation(
        &rec_dir.join("doc_ole_fallback"),
        2,
        2,
        ole2_bytes,
        Some("Fallback.docx"),
    );
    let restored_ole_fallback = store
        .restore_draft(&doc_ole_fallback)
        .expect("falls back past encrypted OLE2 gen 2");
    assert_eq!(restored_ole_fallback.meta.generation, 1);
    assert!(
        restored_ole_fallback
            .warnings
            .iter()
            .any(|w| w.contains("encrypted")),
        "expected encrypted fallback warning, got {:?}",
        restored_ole_fallback.warnings
    );
}

#[test]
fn worker_flush_now_preserves_error_kinds_and_isolates_passes() {
    let root = TempTestDir::new("flush-errors");
    let pkg = package_with_text("Flush error test");
    let pkg_len = pkg.to_bytes().expect("bytes").len();

    // 1. LimitExceeded preserved by flush_now().
    let limit_dir = root.path().join("limit");
    let limit_store = RecoveryStore::new(
        &limit_dir,
        RecoveryConfig {
            interval: Duration::from_secs(60),
            max_snapshot_bytes: pkg_len.saturating_sub(1).max(1),
            ..RecoveryConfig::default()
        },
    )
    .expect("limit store");
    let limit_worker = RecoveryWorker::spawn(limit_store).expect("spawn limit worker");
    let limit_doc = DocumentId::new("doc_limit_err").expect("limit doc");
    limit_worker
        .register_document(limit_doc.clone(), None, true)
        .expect("register limit doc");
    limit_worker
        .notify_dirty(&limit_doc, RevisionId(1), &pkg)
        .expect("notify limit doc");
    let limit_err = limit_worker
        .flush_now()
        .expect_err("flush_now must return LimitExceeded");
    assert!(matches!(limit_err, RecoveryError::LimitExceeded(_)));
    assert!(limit_worker.handle().last_error(&limit_doc).is_some());
    limit_worker.shutdown();

    // 2. Non-LimitExceeded error (UnsafePath) preserved faithfully, then cleared on next valid pass.
    let unsafe_dir = root.path().join("unsafe");
    let unsafe_store = RecoveryStore::new(
        &unsafe_dir,
        RecoveryConfig {
            interval: Duration::from_secs(60),
            ..RecoveryConfig::default()
        },
    )
    .expect("unsafe store");
    let unsafe_worker = RecoveryWorker::spawn(unsafe_store).expect("spawn unsafe worker");
    let unsafe_doc = DocumentId::new("doc_unsafe_err").expect("unsafe doc");
    unsafe_worker
        .register_document(unsafe_doc.clone(), None, true)
        .expect("register unsafe doc");

    let hazard_path = unsafe_dir.join(unsafe_doc.as_str());
    fs::write(&hazard_path, b"blocking regular file").expect("plant regular file at doc dir");
    unsafe_worker
        .notify_dirty(&unsafe_doc, RevisionId(1), &pkg)
        .expect("notify unsafe doc");
    let unsafe_err = unsafe_worker
        .flush_now()
        .expect_err("flush_now must preserve UnsafePath");
    assert!(
        matches!(unsafe_err, RecoveryError::UnsafePath(_, _)),
        "expected UnsafePath, got {unsafe_err:?}"
    );
    assert!(unsafe_worker.handle().last_error(&unsafe_doc).is_some());

    fs::remove_file(&hazard_path).expect("remove hazard file");
    unsafe_worker
        .notify_dirty(&unsafe_doc, RevisionId(2), &pkg)
        .expect("notify valid rev 2");
    unsafe_worker
        .flush_now()
        .expect("subsequent pass succeeds cleanly");
    assert!(unsafe_worker.handle().last_error(&unsafe_doc).is_none());
    unsafe_worker.shutdown();
}

#[test]
fn generation_counter_overflow_returns_limit_exceeded() {
    let root = TempTestDir::new("gen-overflow");
    let rec_dir = root.path().join("rec");
    let store = RecoveryStore::new(&rec_dir, RecoveryConfig::default()).expect("store");
    let doc_id = DocumentId::new("doc_maxgen").expect("doc id");
    let doc_dir = rec_dir.join(doc_id.as_str());
    fs::create_dir_all(&doc_dir).expect("create doc dir");
    fs::write(doc_dir.join(format!("gen-{}.docx", u64::MAX)), b"stub").expect("plant max gen");

    let pkg = package_with_text("Next gen overflows");
    let err = store
        .write_snapshot(&doc_id, RevisionId(1), &pkg, None)
        .expect_err("must reject u64::MAX generation increment");
    assert!(matches!(err, RecoveryError::LimitExceeded(_)));
    assert!(!rec_dir.join("doc_maxgen.lock").exists());
}

#[test]
fn concurrent_lock_acquire_and_unlock_and_remove_never_fails_with_permission_denied() {
    let root = TempTestDir::new("concurrent-lock-unlink");
    let rec_dir = root.path().join("rec");
    fs::create_dir_all(&rec_dir).expect("create rec dir");
    let doc_id = DocumentId::new("doc_race").expect("doc id");

    let mut threads = Vec::new();
    for _ in 0..4 {
        let dir = rec_dir.clone();
        let id = doc_id.clone();
        threads.push(thread::spawn(move || {
            for _ in 0..150 {
                match DocumentLock::try_acquire(&dir, &id) {
                    Ok(lock) => {
                        thread::yield_now();
                        lock.unlock_and_remove();
                    }
                    Err(RecoveryError::DocumentLocked(_)) => {}
                    Err(other) => {
                        panic!("unexpected error under concurrent lock/unlink: {other:?}")
                    }
                }
            }
        }));
    }
    for handle in threads {
        handle.join().expect("lock race thread");
    }
    assert!(!rec_dir.join("doc_race.lock").exists());
}

#[cfg(windows)]
#[test]
fn windows_concurrent_remove_file_cannot_poison_active_lock_with_delete_pending() {
    let root = TempTestDir::new("win-delete-pending");
    let rec_dir = root.path().join("rec");
    let store = RecoveryStore::new(&rec_dir, RecoveryConfig::default()).expect("store");
    let doc_id = DocumentId::new("doc_win_lock").expect("doc id");
    store
        .write_snapshot(
            &doc_id,
            RevisionId(1),
            &package_with_text("Active draft"),
            Some("WinLock.docx"),
        )
        .expect("write snapshot");

    let active_lock = store.lock_document(&doc_id).expect("acquire active lock");
    // Simulate a lagging sibling process calling fs::remove_file after active_lock opened the file.
    let rm_res = fs::remove_file(active_lock.lock_path());
    assert!(
        rm_res.is_err(),
        "FILE_SHARE_DELETE omission must reject concurrent remove_file while locked"
    );

    // A third session must observe DocumentLocked and scan_recoverable must not fail with PermissionDenied.
    assert!(matches!(
        store.lock_document(&doc_id),
        Err(RecoveryError::DocumentLocked(_))
    ));
    let scanned = store
        .scan_recoverable()
        .expect("scan_recoverable must not fail on delete-pending");
    assert!(scanned.is_empty());

    active_lock.unlock_and_remove();
    assert!(!rec_dir.join("doc_win_lock.lock").exists());
}

#[test]
fn directory_walkers_tolerate_concurrent_entry_removal() {
    let root = TempTestDir::new("walker-notfound");
    let rec_dir = root.path().join("rec");
    let store = RecoveryStore::new(&rec_dir, RecoveryConfig::default()).expect("store");
    let pkg = package_with_text("Stable doc");
    let doc_stable = DocumentId::new("doc_stable").expect("stable id");
    store
        .write_snapshot(&doc_stable, RevisionId(1), &pkg, Some("Stable.docx"))
        .expect("write stable");

    let churn_dir = rec_dir.clone();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stop_flag = std::sync::Arc::clone(&stop);
    let churn_thread = thread::spawn(move || {
        for i in 0..300 {
            if stop_flag.load(Ordering::Relaxed) {
                break;
            }
            let tmp_doc = churn_dir.join(format!("doc_churn_{}", i % 8));
            let _ = fs::create_dir_all(&tmp_doc);
            let _ = fs::write(tmp_doc.join("tmp-1-1.part"), b"ephemeral");
            let _ = fs::remove_dir_all(&tmp_doc);
        }
    });

    for rev in 2..=15u64 {
        let drafts = store.scan_recoverable().expect("scan tolerates churn");
        assert!(drafts.iter().any(|d| d.doc_id == doc_stable));
        store
            .write_snapshot(&doc_stable, RevisionId(rev), &pkg, Some("Stable.docx"))
            .expect("write tolerates churn");
    }

    stop.store(true, Ordering::Release);
    churn_thread.join().expect("churn thread");
}

#[test]
fn original_backup_is_preserved_while_editing_survives_crash_and_is_cleared_only_on_save() {
    let root = TempTestDir::new("orig-lifecycle");
    let rec_dir = root.path().join("rec");
    let store = RecoveryStore::new(&rec_dir, RecoveryConfig::default()).expect("store");
    let worker = RecoveryWorker::spawn(store.clone()).expect("spawn");
    let handle = worker.handle();

    let doc_id = DocumentId::new("doc_orig_keep").expect("doc id");
    handle
        .register_document(doc_id.clone(), Some("Report.docx".to_owned()), true)
        .expect("register");

    let original_bytes = b"ORIGINAL_REPORT_BYTES_V1";
    handle
        .preserve_original(&doc_id, original_bytes, "docx", Some("Report.docx"))
        .expect("preserve original");
    assert!(handle.has_original_backup(&doc_id));

    // Edit and flush snapshots while original backup remains intact.
    handle
        .notify_dirty(&doc_id, RevisionId(1), &package_with_text("Edited once"))
        .expect("notify dirty");
    handle.flush_now().expect("flush");
    assert!(handle.has_original_backup(&doc_id));

    // Saving explicitly removes both snapshots and the original backup copy.
    handle.mark_saved_and_clear(&doc_id).expect("clear on save");
    assert!(!handle.has_original_backup(&doc_id));
    assert!(
        store
            .read_original_backup(&doc_id)
            .expect("none after save")
            .is_none()
    );

    // Subsequent edit preserves the new post-save baseline; simulate crash (drop without clearing).
    let original_v2 = b"SAVED_REPORT_BYTES_V2";
    handle
        .preserve_original(&doc_id, original_v2, "docx", Some("Report.docx"))
        .expect("preserve v2");
    handle
        .notify_dirty(
            &doc_id,
            RevisionId(2),
            &package_with_text("Edited after save"),
        )
        .expect("notify v2");
    handle.flush_now().expect("flush v2");
    worker.shutdown();

    let drafts = store.scan_recoverable().expect("scan drafts after crash");
    assert_eq!(drafts.len(), 1);
    assert!(drafts[0].has_original_backup);
    let backups = store
        .scan_original_backups()
        .expect("scan backups after crash");
    assert_eq!(backups.len(), 1);
    assert_eq!(backups[0].0, doc_id);
    let restored = store
        .read_original_backup(&doc_id)
        .expect("read backup")
        .expect("backup present");
    assert_eq!(restored.bytes, original_v2);
}
