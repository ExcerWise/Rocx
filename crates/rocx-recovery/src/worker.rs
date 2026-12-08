use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use rocx_contracts::RevisionId;
use rocx_store::OoxmlPackage;

use crate::error::RecoveryError;
use crate::limits::MAX_RECOVERY_DOCUMENTS;
use crate::lock::{DocumentId, DocumentLock};
use crate::store::{OriginalBackupMeta, RecoveryStore};

const MAX_RETAINED_FLUSH_ERRORS: usize = 256;

#[derive(Debug)]
struct PendingSnapshot {
    revision: RevisionId,
    package: OoxmlPackage,
}

#[derive(Debug)]
struct TrackedDoc {
    lock: Arc<DocumentLock>,
    io_gate: Arc<Mutex<()>>,
    clear_epoch: u64,
    pending_clears: usize,
    allow_autorecover: bool,
    source_name: Option<String>,
    pending: Option<PendingSnapshot>,
    last_written_rev: Option<RevisionId>,
    last_error: Option<String>,
}

#[derive(Debug)]
struct FlushPassError {
    start_seq: u64,
    end_seq: u64,
    error: RecoveryError,
}

#[derive(Debug)]
struct WorkerState {
    shutdown: bool,
    flush_requested: u64,
    flush_completed: u64,
    active_flush_waiters: usize,
    flush_errors: VecDeque<FlushPassError>,
    deferred_flush_error: Option<RecoveryError>,
    pending_registrations: BTreeSet<DocumentId>,
    docs: BTreeMap<DocumentId, TrackedDoc>,
}

#[derive(Debug)]
struct WorkerShared {
    store: RecoveryStore,
    state: Mutex<WorkerState>,
    worker_cv: Condvar,
    flush_cv: Condvar,
}

struct WriteJob {
    doc_id: DocumentId,
    revision: RevisionId,
    package: OoxmlPackage,
    source_name: Option<String>,
    lock: Arc<DocumentLock>,
    io_gate: Arc<Mutex<()>>,
    clear_epoch: u64,
}

struct WorkerShutdownGuard<'a> {
    shared: &'a WorkerShared,
}

impl Drop for WorkerShutdownGuard<'_> {
    fn drop(&mut self) {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.shutdown = true;
        self.shared.worker_cv.notify_all();
        self.shared.flush_cv.notify_all();
    }
}

struct FlushWaiterGuard<'a> {
    shared: &'a WorkerShared,
}

impl Drop for FlushWaiterGuard<'_> {
    fn drop(&mut self) {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.active_flush_waiters = state.active_flush_waiters.saturating_sub(1);
        if state.active_flush_waiters == 0 {
            state.flush_errors.clear();
        }
    }
}

struct PendingClearGuard<'a> {
    shared: &'a WorkerShared,
    doc_id: &'a DocumentId,
    armed: bool,
}

impl Drop for PendingClearGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(doc) = state.docs.get_mut(self.doc_id) {
                doc.pending_clears = doc.pending_clears.saturating_sub(1);
            }
            self.shared.worker_cv.notify_all();
        }
    }
}

struct RegistrationReservation<'a> {
    shared: &'a WorkerShared,
    doc_id: &'a DocumentId,
    armed: bool,
}

impl Drop for RegistrationReservation<'_> {
    fn drop(&mut self) {
        if self.armed {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.pending_registrations.remove(self.doc_id);
        }
    }
}

/// Thread-safe, `Clone` handle used by document sessions to schedule AutoRecover snapshots.
#[derive(Debug, Clone)]
pub struct RecoveryHandle {
    shared: Arc<WorkerShared>,
}

impl RecoveryHandle {
    /// Returns the underlying [`RecoveryStore`].
    #[must_use]
    pub fn store(&self) -> &RecoveryStore {
        &self.shared.store
    }

    /// Registers `doc_id` with the worker, acquiring `<doc_id>.lock` immediately.
    pub fn register_document(
        &self,
        doc_id: DocumentId,
        source_name: Option<String>,
        allow_autorecover: bool,
    ) -> Result<(), RecoveryError> {
        {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if state.shutdown {
                return Err(RecoveryError::WorkerStopped);
            }
            if state.docs.contains_key(&doc_id) || state.pending_registrations.contains(&doc_id) {
                return Err(RecoveryError::DocumentLocked(doc_id.as_str().to_owned()));
            }
            if state
                .docs
                .len()
                .saturating_add(state.pending_registrations.len())
                >= MAX_RECOVERY_DOCUMENTS
            {
                return Err(RecoveryError::LimitExceeded(format!(
                    "registered recovery document count exceeds {MAX_RECOVERY_DOCUMENTS}"
                )));
            }
            state.pending_registrations.insert(doc_id.clone());
        }

        let mut reservation = RegistrationReservation {
            shared: &self.shared,
            doc_id: &doc_id,
            armed: true,
        };
        let lock = self.shared.store.lock_document(&doc_id)?;

        enum PostLockOutcome {
            Stopped,
            AlreadyRegistered,
            LimitExceeded,
        }

        let outcome = {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.pending_registrations.remove(&doc_id);
            reservation.armed = false;

            if state.shutdown {
                PostLockOutcome::Stopped
            } else if state.docs.contains_key(&doc_id) {
                PostLockOutcome::AlreadyRegistered
            } else if state.docs.len() >= MAX_RECOVERY_DOCUMENTS {
                PostLockOutcome::LimitExceeded
            } else {
                state.docs.insert(
                    doc_id.clone(),
                    TrackedDoc {
                        lock: Arc::new(lock),
                        io_gate: Arc::new(Mutex::new(())),
                        clear_epoch: 0,
                        pending_clears: 0,
                        allow_autorecover,
                        source_name,
                        pending: None,
                        last_written_rev: None,
                        last_error: None,
                    },
                );
                return Ok(());
            }
        };

        match outcome {
            PostLockOutcome::Stopped => {
                lock.unlock_and_remove();
                Err(RecoveryError::WorkerStopped)
            }
            PostLockOutcome::AlreadyRegistered => {
                drop(lock);
                Err(RecoveryError::DocumentLocked(doc_id.as_str().to_owned()))
            }
            PostLockOutcome::LimitExceeded => {
                lock.unlock_and_remove();
                Err(RecoveryError::LimitExceeded(format!(
                    "registered recovery document count exceeds {MAX_RECOVERY_DOCUMENTS}"
                )))
            }
        }
    }

    /// Coalesces a dirty `package` snapshot at `revision` into `doc_id`'s single pending slot.
    ///
    /// Performs only an O(1) `Arc`-backed clone under the worker mutex; never blocks on disk I/O
    /// and never wakes the background thread early outside [`Self::flush_now`] or `interval`.
    pub fn notify_dirty(
        &self,
        doc_id: &DocumentId,
        revision: RevisionId,
        package: &OoxmlPackage,
    ) -> Result<(), RecoveryError> {
        let mut _replaced: Option<PendingSnapshot> = None;
        {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if state.shutdown {
                return Err(RecoveryError::WorkerStopped);
            }
            let Some(doc) = state.docs.get_mut(doc_id) else {
                return Err(RecoveryError::DocumentNotRegistered(
                    doc_id.as_str().to_owned(),
                ));
            };
            if !doc.allow_autorecover {
                _replaced = doc.pending.take();
                return Ok(());
            }
            if doc.pending.as_ref().is_some_and(|p| p.revision == revision) {
                return Ok(());
            }
            if doc.last_written_rev == Some(revision) && doc.pending.is_none() {
                return Ok(());
            }
            _replaced = doc.pending.replace(PendingSnapshot {
                revision,
                package: package.clone(),
            });
        }
        Ok(())
    }

    /// Enables or disables AutoRecover snapshot writes for a registered document.
    pub fn set_allow_autorecover(
        &self,
        doc_id: &DocumentId,
        allow: bool,
    ) -> Result<(), RecoveryError> {
        let mut _cleared: Option<PendingSnapshot> = None;
        {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if state.shutdown {
                return Err(RecoveryError::WorkerStopped);
            }
            let Some(doc) = state.docs.get_mut(doc_id) else {
                return Err(RecoveryError::DocumentNotRegistered(
                    doc_id.as_str().to_owned(),
                ));
            };
            doc.allow_autorecover = allow;
            if !allow {
                _cleared = doc.pending.take();
            }
        }
        Ok(())
    }

    /// Updates the display `source_name` recorded on future snapshots for `doc_id`.
    pub fn set_source_name(
        &self,
        doc_id: &DocumentId,
        source_name: Option<String>,
    ) -> Result<(), RecoveryError> {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if state.shutdown {
            return Err(RecoveryError::WorkerStopped);
        }
        let Some(doc) = state.docs.get_mut(doc_id) else {
            return Err(RecoveryError::DocumentNotRegistered(
                doc_id.as_str().to_owned(),
            ));
        };
        doc.source_name = source_name;
        Ok(())
    }

    /// Wakes the background thread and blocks until all currently pending snapshots finish flushing.
    pub fn flush_now(&self) -> Result<(), RecoveryError> {
        let target = {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if state.shutdown {
                return Err(RecoveryError::WorkerStopped);
            }
            state.flush_requested = state.flush_requested.saturating_add(1);
            state.active_flush_waiters = state.active_flush_waiters.saturating_add(1);
            self.shared.worker_cv.notify_all();
            state.flush_requested
        };
        let _waiter_guard = FlushWaiterGuard {
            shared: &self.shared,
        };
        self.wait_for_flush_target(target)
    }

    fn wait_for_flush_target(&self, target: u64) -> Result<(), RecoveryError> {
        let mut state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        while !state.shutdown && state.flush_completed < target {
            state = self
                .shared
                .flush_cv
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if state.shutdown && state.flush_completed < target {
            return Err(RecoveryError::WorkerStopped);
        }
        if let Some(entry) = state
            .flush_errors
            .iter()
            .find(|entry| entry.start_seq <= target && target <= entry.end_seq)
        {
            return Err(entry.error.clone_preserving_kind());
        }
        Ok(())
    }

    /// Atomically preserves the untouched original document copy (`original.bak`) for `doc_id`
    /// while editing; removed only on [`Self::mark_saved_and_clear`] or [`Self::unregister_document`].
    pub fn preserve_original(
        &self,
        doc_id: &DocumentId,
        bytes: &[u8],
        format_id: &str,
        source_name: Option<&str>,
    ) -> Result<OriginalBackupMeta, RecoveryError> {
        let (lock, io_gate, effective_name) = {
            let state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if state.shutdown {
                return Err(RecoveryError::WorkerStopped);
            }
            let Some(doc) = state.docs.get(doc_id) else {
                return Err(RecoveryError::DocumentNotRegistered(
                    doc_id.as_str().to_owned(),
                ));
            };
            let name = source_name
                .map(str::to_owned)
                .or_else(|| doc.source_name.clone());
            (Arc::clone(&doc.lock), Arc::clone(&doc.io_gate), name)
        };

        let _io_guard = io_gate.lock().unwrap_or_else(PoisonError::into_inner);
        self.shared.store.write_original_backup_locked(
            &lock,
            bytes,
            format_id,
            effective_name.as_deref(),
        )
    }

    /// Returns `true` when `doc_id` currently has a verified preserved original document copy.
    #[must_use]
    pub fn has_original_backup(&self, doc_id: &DocumentId) -> bool {
        let (lock, io_gate) = {
            let state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if state.shutdown {
                return false;
            }
            let Some(doc) = state.docs.get(doc_id) else {
                return false;
            };
            (Arc::clone(&doc.lock), Arc::clone(&doc.io_gate))
        };
        let _io_guard = io_gate.lock().unwrap_or_else(PoisonError::into_inner);
        self.shared
            .store
            .verify_original_backup_locked(&lock, false)
            .is_ok_and(|o| o.is_some())
    }

    /// Clears pending dirty state and deletes on-disk snapshots for `doc_id` after explicit save,
    /// while keeping `doc_id` registered and locked for subsequent edits.
    pub fn mark_saved_and_clear(&self, doc_id: &DocumentId) -> Result<(), RecoveryError> {
        let (_dropped_pending, lock, io_gate) = {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if state.shutdown {
                return Err(RecoveryError::WorkerStopped);
            }
            let Some(doc) = state.docs.get_mut(doc_id) else {
                return Err(RecoveryError::DocumentNotRegistered(
                    doc_id.as_str().to_owned(),
                ));
            };
            let dropped = doc.pending.take();
            doc.last_written_rev = None;
            doc.last_error = None;
            doc.clear_epoch = doc.clear_epoch.saturating_add(1);
            doc.pending_clears = doc.pending_clears.saturating_add(1);
            (dropped, Arc::clone(&doc.lock), Arc::clone(&doc.io_gate))
        };
        drop(_dropped_pending);

        let mut clear_guard = PendingClearGuard {
            shared: &self.shared,
            doc_id,
            armed: true,
        };
        let io_guard = io_gate.lock().unwrap_or_else(PoisonError::into_inner);
        let clear_res = self.shared.store.clear_snapshot_dir_locked(&lock);
        {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(doc) = state.docs.get_mut(doc_id) {
                doc.pending_clears = doc.pending_clears.saturating_sub(1);
            }
            clear_guard.armed = false;
            self.shared.worker_cv.notify_all();
        }
        drop(io_guard);
        clear_res
    }

    /// Clears pending snapshots, deletes on-disk recovery generations, and releases `doc_id`'s OS lock.
    pub fn unregister_document(&self, doc_id: &DocumentId) -> Result<(), RecoveryError> {
        let tracked = {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if state.shutdown {
                return Err(RecoveryError::WorkerStopped);
            }
            let removed = state
                .docs
                .remove(doc_id)
                .ok_or_else(|| RecoveryError::DocumentNotRegistered(doc_id.as_str().to_owned()))?;
            self.shared.worker_cv.notify_all();
            removed
        };

        let io_guard = tracked
            .io_gate
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let clear_res = self.shared.store.clear_snapshot_dir_locked(&tracked.lock);
        drop(io_guard);

        tracked.lock.mark_remove_on_drop();
        drop(tracked.lock);
        clear_res
    }

    /// Returns `true` if `doc_id` is currently registered with this worker.
    #[must_use]
    pub fn is_registered(&self, doc_id: &DocumentId) -> bool {
        let state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.docs.contains_key(doc_id)
    }

    /// Returns the most recent background snapshot error recorded for `doc_id`, if any.
    #[must_use]
    pub fn last_error(&self, doc_id: &DocumentId) -> Option<String> {
        let state = self
            .shared
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state
            .docs
            .get(doc_id)
            .and_then(|doc| doc.last_error.clone())
    }
}

/// Single background AutoRecover worker owning the flush thread and active document locks.
#[derive(Debug)]
pub struct RecoveryWorker {
    shared: Arc<WorkerShared>,
    thread: Option<JoinHandle<()>>,
}

impl RecoveryWorker {
    /// Spawns a throttled background AutoRecover thread backed by `store`.
    pub fn spawn(store: RecoveryStore) -> Result<Self, RecoveryError> {
        store.config().validate()?;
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

        let thread_shared = Arc::clone(&shared);
        let thread = thread::Builder::new()
            .name("rocx-recovery".to_owned())
            .spawn(move || worker_loop(&thread_shared))?;

        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    /// Returns a cloneable [`RecoveryHandle`] bound to this worker.
    #[must_use]
    pub fn handle(&self) -> RecoveryHandle {
        RecoveryHandle {
            shared: Arc::clone(&self.shared),
        }
    }

    /// Returns the underlying [`RecoveryStore`].
    #[must_use]
    pub fn store(&self) -> &RecoveryStore {
        &self.shared.store
    }

    /// Registers `doc_id` via [`RecoveryHandle::register_document`].
    pub fn register_document(
        &self,
        doc_id: DocumentId,
        source_name: Option<String>,
        allow_autorecover: bool,
    ) -> Result<(), RecoveryError> {
        self.handle()
            .register_document(doc_id, source_name, allow_autorecover)
    }

    /// Coalesces a dirty snapshot via [`RecoveryHandle::notify_dirty`].
    pub fn notify_dirty(
        &self,
        doc_id: &DocumentId,
        revision: RevisionId,
        package: &OoxmlPackage,
    ) -> Result<(), RecoveryError> {
        self.handle().notify_dirty(doc_id, revision, package)
    }

    /// Flushes all pending dirty documents immediately via [`RecoveryHandle::flush_now`].
    pub fn flush_now(&self) -> Result<(), RecoveryError> {
        self.handle().flush_now()
    }

    /// Marks `doc_id` saved and deletes its snapshots via [`RecoveryHandle::mark_saved_and_clear`].
    pub fn mark_saved_and_clear(&self, doc_id: &DocumentId) -> Result<(), RecoveryError> {
        self.handle().mark_saved_and_clear(doc_id)
    }

    /// Unregisters `doc_id` and cleans up its snapshots and lock via
    /// [`RecoveryHandle::unregister_document`].
    pub fn unregister_document(&self, doc_id: &DocumentId) -> Result<(), RecoveryError> {
        self.handle().unregister_document(doc_id)
    }

    /// Signals shutdown, joins the worker thread, and cleanly releases all document locks.
    pub fn shutdown(self) {
        drop(self);
    }
}

impl Drop for RecoveryWorker {
    fn drop(&mut self) {
        {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.shutdown = true;
            self.shared.worker_cv.notify_all();
            self.shared.flush_cv.notify_all();
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        let docs = {
            let mut state = self
                .shared
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut state.docs)
        };
        for (_, tracked) in docs {
            tracked.lock.mark_remove_on_drop();
            drop(tracked.lock);
        }
    }
}

fn worker_loop(shared: &WorkerShared) {
    worker_loop_with(shared, || {});
}

fn worker_loop_with<F>(shared: &WorkerShared, mut on_pass_start: F)
where
    F: FnMut(),
{
    let _shutdown_guard = WorkerShutdownGuard { shared };
    let interval = shared.store.config().interval;
    let mut state = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
    let mut next_tick = Instant::now() + interval;

    loop {
        if state.shutdown {
            break;
        }

        let now = Instant::now();
        let flush_pending = state.flush_requested > state.flush_completed;
        let tick_due = now >= next_tick;

        if !flush_pending && !tick_due {
            let wait_dur = next_tick.saturating_duration_since(now);
            let (guard, _) = shared
                .worker_cv
                .wait_timeout(state, wait_dur)
                .unwrap_or_else(PoisonError::into_inner);
            state = guard;
            continue;
        }

        let target_flush = state.flush_requested;
        let (jobs, has_deferred, dropped_disabled) = collect_dirty_jobs(&mut state);
        if jobs.is_empty() {
            if has_deferred {
                if !dropped_disabled.is_empty() {
                    drop(state);
                    drop(dropped_disabled);
                    state = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
                    continue;
                }
                drop(dropped_disabled);
                state = shared
                    .worker_cv
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            }
            finish_flush_pass(&mut state, shared, target_flush, None);
            if tick_due {
                next_tick = Instant::now() + interval;
            }
            if !dropped_disabled.is_empty() {
                drop(state);
                drop(dropped_disabled);
                state = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
            }
            continue;
        }

        drop(state);
        drop(dropped_disabled);
        on_pass_start();
        let pass_error = execute_write_jobs(shared, jobs);
        state = shared.state.lock().unwrap_or_else(PoisonError::into_inner);

        if has_deferred && !state.shutdown {
            if state.deferred_flush_error.is_none() {
                state.deferred_flush_error = pass_error;
            }
            continue;
        }

        finish_flush_pass(&mut state, shared, target_flush, pass_error);
        next_tick = Instant::now() + interval;
    }
}

fn finish_flush_pass(
    state: &mut WorkerState,
    shared: &WorkerShared,
    target_flush: u64,
    pass_error: Option<RecoveryError>,
) {
    let combined_error = state.deferred_flush_error.take().or(pass_error);
    let prev_completed = state.flush_completed;
    if target_flush > prev_completed {
        if let Some(err) = combined_error
            && state.active_flush_waiters > 0
        {
            if state.flush_errors.len() >= MAX_RETAINED_FLUSH_ERRORS {
                state.flush_errors.pop_front();
            }
            state.flush_errors.push_back(FlushPassError {
                start_seq: prev_completed + 1,
                end_seq: target_flush,
                error: err,
            });
        }
        state.flush_completed = target_flush;
    }
    shared.flush_cv.notify_all();
}

fn collect_dirty_jobs(state: &mut WorkerState) -> (Vec<WriteJob>, bool, Vec<PendingSnapshot>) {
    let mut jobs = Vec::new();
    let mut has_deferred = false;
    let mut dropped_disabled = Vec::new();
    for (doc_id, doc) in &mut state.docs {
        if !doc.allow_autorecover {
            if let Some(prev) = doc.pending.take() {
                dropped_disabled.push(prev);
            }
            continue;
        }
        if doc.pending_clears > 0 {
            if doc
                .pending
                .as_ref()
                .is_some_and(|pending| doc.last_written_rev != Some(pending.revision))
            {
                has_deferred = true;
            }
            continue;
        }
        let Some(pending) = doc.pending.take() else {
            continue;
        };
        if doc.last_written_rev == Some(pending.revision) {
            dropped_disabled.push(pending);
            continue;
        }
        jobs.push(WriteJob {
            doc_id: doc_id.clone(),
            revision: pending.revision,
            package: pending.package,
            source_name: doc.source_name.clone(),
            lock: Arc::clone(&doc.lock),
            io_gate: Arc::clone(&doc.io_gate),
            clear_epoch: doc.clear_epoch,
        });
    }
    (jobs, has_deferred, dropped_disabled)
}

fn execute_write_jobs(shared: &WorkerShared, jobs: Vec<WriteJob>) -> Option<RecoveryError> {
    let mut first_error: Option<RecoveryError> = None;

    for job in jobs {
        let _io = job.io_gate.lock().unwrap_or_else(PoisonError::into_inner);
        let still_valid = {
            let state = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
            !state.shutdown
                && state.docs.get(&job.doc_id).is_some_and(|doc| {
                    doc.allow_autorecover
                        && doc.clear_epoch == job.clear_epoch
                        && doc.pending_clears == 0
                })
        };
        if !still_valid {
            continue;
        }

        let outcome = shared.store.write_snapshot_with_lock(
            &job.lock,
            job.revision,
            &job.package,
            job.source_name.as_deref(),
        );

        let mut state = shared.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(doc) = state.docs.get_mut(&job.doc_id)
            && doc.clear_epoch == job.clear_epoch
            && doc.pending_clears == 0
        {
            match outcome {
                Ok(_) => {
                    doc.last_written_rev = Some(job.revision);
                    doc.last_error = None;
                }
                Err(err) => {
                    doc.last_error = Some(err.to_string());
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                }
            }
        }
    }

    first_error
}

#[cfg(test)]
mod tests {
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
        let store =
            RecoveryStore::new(dir.0.join("rec"), RecoveryConfig::default()).expect("store");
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
        let store =
            RecoveryStore::new(dir.0.join("rec"), RecoveryConfig::default()).expect("store");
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
}
