use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use rocx_contracts::RevisionId;
use rocx_store::{OoxmlPackage, TreeDocOp, TreeDocumentStore};

use super::{
    DocumentId, RecoveryError, RecoveryHandle, RecoveryStore, RecoveryWorker, WorkerShared,
    WorkerState, worker_loop_with,
};
use crate::store::RecoveryConfig;

static UNIT_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct UnitTempDir(PathBuf);

impl UnitTempDir {
    fn new(name: &str) -> Self {
        let seq = UNIT_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rust-docx-worker-unit-{name}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create unit temp dir");
        Self(path)
    }
}

impl Drop for UnitTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn test_package(text: &str) -> OoxmlPackage {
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

#[test]
fn worker_panic_sets_shutdown_and_wakes_flush_now_waiters() {
    let dir = UnitTempDir::new("panic-wake");
    let store = RecoveryStore::new(dir.0.join("rec"), RecoveryConfig::default()).expect("store");
    let shared = Arc::new(WorkerShared {
        store,
        state: Mutex::new(WorkerState {
            shutdown: false,
            flush_requested: 0,
            flush_completed: 0,
            active_flush_waiters: 0,
            flush_errors: VecDeque::new(),
            deferred_flush_error: None,
            pending_registrations: BTreeSet::new(),
            docs: BTreeMap::new(),
        }),
        worker_cv: Condvar::new(),
        flush_cv: Condvar::new(),
    });

    let handle = RecoveryHandle {
        shared: Arc::clone(&shared),
    };
    let doc_id = DocumentId::new("doc_panic").expect("doc id");
    handle
        .register_document(doc_id.clone(), Some("Panic.docx".to_owned()), true)
        .expect("register");
    handle
        .notify_dirty(&doc_id, RevisionId(1), &test_package("Before panic"))
        .expect("notify dirty");

    let entered_pass = Arc::new(AtomicBool::new(false));
    let entered_flag = Arc::clone(&entered_pass);
    let thread_shared = Arc::clone(&shared);
    let worker_thread = thread::spawn(move || {
        worker_loop_with(&thread_shared, move || {
            entered_flag.store(true, Ordering::Release);
            panic!("simulated worker panic during flush pass");
        });
    });

    let flush_res = handle.flush_now();
    assert!(
        matches!(flush_res, Err(RecoveryError::WorkerStopped)),
        "expected WorkerStopped from flush_now on panic, got {flush_res:?}"
    );
    assert!(entered_pass.load(Ordering::Acquire));
    assert!(worker_thread.join().is_err());

    assert!(matches!(
        handle.flush_now(),
        Err(RecoveryError::WorkerStopped)
    ));
    assert!(matches!(
        handle.register_document(DocumentId::new("doc_after").expect("id"), None, true),
        Err(RecoveryError::WorkerStopped)
    ));
    assert!(matches!(
        handle.notify_dirty(&doc_id, RevisionId(2), &test_package("After panic")),
        Err(RecoveryError::WorkerStopped)
    ));

    let docs = {
        let mut state = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut state.docs)
    };
    for (_, tracked) in docs {
        tracked.lock.mark_remove_on_drop();
        drop(tracked.lock);
    }
}

#[test]
fn mark_saved_and_clear_blocks_premature_write_while_preserving_post_save_dirty_snapshot() {
    let dir = UnitTempDir::new("clear-race");
    let rec_dir = dir.0.join("rec");
    let cfg = RecoveryConfig {
        interval: Duration::from_secs(60),
        ..RecoveryConfig::default()
    };
    let store = RecoveryStore::new(&rec_dir, cfg).expect("store");
    let worker = RecoveryWorker::spawn(store).expect("spawn worker");
    let handle = worker.handle();

    let doc_id = DocumentId::new("doc_clear_race").expect("doc id");
    handle
        .register_document(doc_id.clone(), Some("Race.docx".to_owned()), true)
        .expect("register");
    handle
        .notify_dirty(&doc_id, RevisionId(1), &test_package("Before save"))
        .expect("notify rev 1");
    handle.flush_now().expect("flush rev 1");

    let io_gate = {
        let state = handle
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Arc::clone(&state.docs.get(&doc_id).expect("tracked doc").io_gate)
    };

    // Hold io_gate to simulate an in-flight epoch-0 write while mark_saved_and_clear starts.
    let held_gate = io_gate.lock().unwrap_or_else(PoisonError::into_inner);

    let clear_handle = handle.clone();
    let clear_doc = doc_id.clone();
    let clear_thread = thread::spawn(move || clear_handle.mark_saved_and_clear(&clear_doc));

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let pending_clears = {
            let state = handle
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.docs.get(&doc_id).map_or(0, |doc| doc.pending_clears)
        };
        if pending_clears == 1 {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "mark_saved_and_clear did not increment pending_clears"
        );
        thread::yield_now();
    }

    // Queue rev 6 while mark_saved_and_clear is waiting on io_gate, and invoke flush_now().
    handle
        .notify_dirty(
            &doc_id,
            RevisionId(6),
            &test_package("Post-save revision 6"),
        )
        .expect("notify rev 6");

    let flush_handle = handle.clone();
    let flush_done = Arc::new(AtomicBool::new(false));
    let flush_done_flag = Arc::clone(&flush_done);
    let flush_thread = thread::spawn(move || {
        let res = flush_handle.flush_now();
        flush_done_flag.store(true, Ordering::Release);
        res
    });

    thread::sleep(Duration::from_millis(30));
    assert!(
        !flush_done.load(Ordering::Acquire),
        "flush_now must not complete before pending clear finishes"
    );

    // Release simulated epoch-0 write gate; clear completes first, then rev 6 is flushed.
    drop(held_gate);
    clear_thread
        .join()
        .expect("clear thread")
        .expect("mark_saved_and_clear");
    flush_thread
        .join()
        .expect("flush thread")
        .expect("flush_now");

    worker.shutdown();

    let read_store = RecoveryStore::new(&rec_dir, RecoveryConfig::default()).expect("store");
    let restored = read_store.restore_draft(&doc_id).expect("restore rev 6");
    assert_eq!(restored.meta.revision, 6);
}

#[test]
fn concurrent_flush_now_callers_see_exact_per_pass_outcomes() {
    use super::{FlushPassError, FlushWaiterGuard, finish_flush_pass};

    let dir = UnitTempDir::new("flush-error-isolation");
    let rec_dir = dir.0.join("rec");
    let store = RecoveryStore::new(
        &rec_dir,
        RecoveryConfig {
            interval: Duration::from_secs(60),
            ..RecoveryConfig::default()
        },
    )
    .expect("store");
    let shared = Arc::new(WorkerShared {
        store,
        state: Mutex::new(WorkerState {
            shutdown: false,
            flush_requested: 2,
            flush_completed: 0,
            active_flush_waiters: 2,
            flush_errors: VecDeque::new(),
            deferred_flush_error: None,
            pending_registrations: BTreeSet::new(),
            docs: BTreeMap::new(),
        }),
        worker_cv: Condvar::new(),
        flush_cv: Condvar::new(),
    });

    let handle = RecoveryHandle {
        shared: Arc::clone(&shared),
    };
    let _waiter_1 = FlushWaiterGuard { shared: &shared };
    let _waiter_2 = FlushWaiterGuard { shared: &shared };

    // Simulate pass 1 (seq 1..=1) succeeding and pass 2 (seq 2..=2) failing BEFORE caller 1 reads.
    {
        let mut state = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
        finish_flush_pass(&mut state, &shared, 1, None);
        finish_flush_pass(
            &mut state,
            &shared,
            2,
            Some(RecoveryError::LimitExceeded("too large".to_owned())),
        );
    }
    assert!(
        handle.wait_for_flush_target(1).is_ok(),
        "earlier pass 1 caller must not observe later pass 2 error"
    );
    assert!(matches!(
        handle.wait_for_flush_target(2),
        Err(RecoveryError::LimitExceeded(_))
    ));

    // Simulate pass 3 (seq 3..=3) failing with UnsafePath and pass 4 (seq 4..=4) succeeding.
    {
        let mut state = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.flush_requested = 4;
        let _: &FlushPassError = state.flush_errors.back().expect("retained error");
        finish_flush_pass(
            &mut state,
            &shared,
            3,
            Some(RecoveryError::UnsafePath(
                "hazard".to_owned(),
                "symlink".to_owned(),
            )),
        );
        finish_flush_pass(&mut state, &shared, 4, None);
    }
    assert!(
        matches!(
            handle.wait_for_flush_target(3),
            Err(RecoveryError::UnsafePath(_, _))
        ),
        "failing pass 3 error must not be cleared by subsequent pass 4 success"
    );
    assert!(handle.wait_for_flush_target(4).is_ok());
}

#[test]
fn worker_spawn_register_flush_clear_unregister_and_shutdown_lifecycle() {
    let dir = UnitTempDir::new("spawn-lifecycle");
    let store = RecoveryStore::new(
        dir.0.join("rec"),
        RecoveryConfig {
            interval: Duration::from_secs(60),
            ..RecoveryConfig::default()
        },
    )
    .expect("store");
    let worker = RecoveryWorker::spawn(store).expect("spawn worker");
    let doc_id = DocumentId::new("worker_doc_1").expect("doc id");
    let unknown_id = DocumentId::new("unregistered_doc").expect("unknown id");

    assert!(matches!(
        worker.notify_dirty(&unknown_id, RevisionId(1), &test_package("X")),
        Err(RecoveryError::DocumentNotRegistered(_))
    ));

    worker
        .register_document(doc_id.clone(), Some("Draft.docx".to_owned()), true)
        .expect("register");
    let h = worker.handle();
    assert!(h.is_registered(&doc_id));
    h.set_allow_autorecover(&doc_id, true).expect("allow");
    h.set_source_name(&doc_id, Some("Renamed.docx".to_owned()))
        .expect("rename");
    worker
        .notify_dirty(&doc_id, RevisionId(1), &test_package("Saved content"))
        .expect("notify dirty");
    worker.flush_now().expect("flush");
    assert!(h.last_error(&doc_id).is_none());
    let drafts_while_locked = worker.store().scan_recoverable().expect("scan locked");
    assert!(drafts_while_locked.is_empty());

    worker.mark_saved_and_clear(&doc_id).expect("clear");
    worker.unregister_document(&doc_id).expect("unregister");
    assert!(!h.is_registered(&doc_id));
    worker.shutdown();

    assert!(matches!(
        h.register_document(doc_id.clone(), None, true),
        Err(RecoveryError::WorkerStopped)
    ));
    assert!(matches!(
        h.preserve_original(&doc_id, b"data", "docx", None),
        Err(RecoveryError::WorkerStopped)
    ));
    assert!(!h.has_original_backup(&doc_id));
}

#[test]
fn worker_preserve_original_works_even_when_autorecover_disabled_and_rejects_unregistered() {
    let dir = UnitTempDir::new("preserve-orig");
    let store = RecoveryStore::new(dir.0.join("rec"), RecoveryConfig::default()).expect("store");
    let worker = RecoveryWorker::spawn(store).expect("spawn");
    let doc_id = DocumentId::new("orig_worker_doc").expect("doc id");
    let h = worker.handle();

    assert!(matches!(
        h.preserve_original(&doc_id, b"raw", "docx", None),
        Err(RecoveryError::DocumentNotRegistered(_))
    ));
    assert!(!h.has_original_backup(&doc_id));

    worker
        .register_document(doc_id.clone(), Some("Sample.docx".to_owned()), false)
        .expect("register");
    assert!(!h.has_original_backup(&doc_id));

    h.preserve_original(&doc_id, b"ORIGINAL_BYTES", "docx", None)
        .expect("preserve");
    assert!(h.has_original_backup(&doc_id));

    worker.mark_saved_and_clear(&doc_id).expect("clear on save");
    assert!(!h.has_original_backup(&doc_id));
    worker.shutdown();
}
