#![forbid(unsafe_code)]

//! Crash AutoRecover startup scanning, restore-as-untitled flow, and explicit save/discard cleanup.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rocx_commands::{EditorSession, PathSandbox, SessionConfig};
use rocx_recovery::{
    DocumentId, RecoveryHandle, RecoveryStore, RecoveryWorker, RestoredOriginalBackup,
};
use thiserror::Error;

/// Returns `true` when `sandbox` allows both reading and writing AutoRecover files in `recovery_dir`.
#[must_use]
pub fn recovery_dir_allowed_by_sandbox(sandbox: &PathSandbox, recovery_dir: &Path) -> bool {
    if !sandbox.is_confined() {
        return true;
    }
    let write_probe = recovery_dir.join(".sandbox-probe");
    sandbox.resolve_read_dir(recovery_dir).is_ok()
        && sandbox.resolve_write_path(&write_probe).is_ok()
}

/// Summary of an orphaned recoverable draft presented to the user at startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingRecoveryDraft {
    pub doc_id: DocumentId,
    pub display_name: String,
    pub generation: u64,
    pub timestamp_epoch_secs: u64,
    pub byte_len: u64,
    pub has_original_backup: bool,
    pub warnings: Vec<String>,
}

/// Live desktop AutoRecover worker coordinator scoped to one profile `recovery/` directory.
pub struct RecoveryCoordinator {
    worker: RecoveryWorker,
    recovery_dir: PathBuf,
}

impl RecoveryCoordinator {
    /// Spawns a background [`RecoveryWorker`] backed by `recovery_dir`.
    pub fn spawn(recovery_dir: impl Into<PathBuf>) -> Result<Self, RecoveryBridgeError> {
        let dir = recovery_dir.into();
        let store = RecoveryStore::with_defaults(dir.clone())
            .map_err(|err| RecoveryBridgeError::Store(err.to_string()))?;
        let worker = RecoveryWorker::spawn(store)
            .map_err(|err| RecoveryBridgeError::Store(err.to_string()))?;
        Ok(Self {
            worker,
            recovery_dir: dir,
        })
    }

    /// Returns a clonable handle used by [`EditorSession`] and explicit save/discard cleanup.
    #[must_use]
    pub fn handle(&self) -> RecoveryHandle {
        self.worker.handle()
    }

    /// Returns the root directory monitored for AutoRecover snapshots.
    #[must_use]
    pub fn recovery_dir(&self) -> &Path {
        &self.recovery_dir
    }

    /// Flushes any pending coalesced snapshots and stops the background worker cleanly.
    pub fn shutdown(self) {
        let _ = self.worker.flush_now();
        self.worker.shutdown();
    }
}

/// Errors produced by recovery scanning, restoration, or cleanup.
#[derive(Debug, Error)]
pub enum RecoveryBridgeError {
    #[error("recovery store error: {0}")]
    Store(String),
    #[error("session restore error: {0}")]
    Session(String),
    #[error("recovery path blocked by sandbox policy: {0}")]
    SandboxBlocked(String),
}

/// Scans `recovery_dir` only when permitted by `sandbox`, skipping safely otherwise.
pub fn scan_recoverable_drafts_in_sandbox(
    recovery_dir: &Path,
    sandbox: &PathSandbox,
) -> Result<Vec<PendingRecoveryDraft>, RecoveryBridgeError> {
    if !recovery_dir_allowed_by_sandbox(sandbox, recovery_dir) {
        return Ok(Vec::new());
    }
    scan_recoverable_drafts(recovery_dir)
}

/// Scans `recovery_dir` for unlocked crash drafts that belong to no live process.
pub fn scan_recoverable_drafts(
    recovery_dir: &Path,
) -> Result<Vec<PendingRecoveryDraft>, RecoveryBridgeError> {
    if !recovery_dir.exists() {
        return Ok(Vec::new());
    }
    let store = RecoveryStore::with_defaults(recovery_dir)
        .map_err(|err| RecoveryBridgeError::Store(err.to_string()))?;
    let drafts = store
        .scan_recoverable()
        .map_err(|err| RecoveryBridgeError::Store(err.to_string()))?;
    Ok(drafts
        .into_iter()
        .map(|draft| PendingRecoveryDraft {
            doc_id: draft.doc_id,
            display_name: draft
                .meta
                .source_name
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("Untitled")
                .to_owned(),
            generation: draft.meta.generation,
            timestamp_epoch_secs: draft.meta.timestamp_epoch_secs,
            byte_len: draft.meta.byte_len,
            has_original_backup: draft.has_original_backup,
            warnings: draft.warnings,
        })
        .collect())
}

/// Restores `doc_id` into an untitled [`EditorSession`] (`requires_save_as() == true`) registered
/// under a fresh recovery handle, then discards the old orphaned draft folder.
pub fn restore_draft_as_untitled(
    recovery_dir: &Path,
    doc_id: &DocumentId,
    template_session: &EditorSession,
    recovery_handle: Option<RecoveryHandle>,
) -> Result<(EditorSession, Vec<String>), RecoveryBridgeError> {
    let store = RecoveryStore::with_defaults(recovery_dir)
        .map_err(|err| RecoveryBridgeError::Store(err.to_string()))?;
    let restored = store
        .restore_draft(doc_id)
        .map_err(|err| RecoveryBridgeError::Store(err.to_string()))?;

    let config = SessionConfig {
        document_id: None,
        font_registry: Some(Arc::clone(template_session.fonts_arc())),
        locale: template_session.locale(),
        chrome_mode: template_session.chrome_mode(),
        zoom: template_session.zoom(),
        allow_autorecover: template_session.lifecycle().allow_autorecover,
        recovery: recovery_handle.clone(),
        resource_limits: *template_session.resource_limits(),
        sandbox: template_session.sandbox().clone(),
        author: template_session.author().clone(),
        markup_mode: template_session.markup_mode(),
        markup_filter: template_session.markup_filter().clone(),
        version_store: template_session.version_store().cloned(),
        ..SessionConfig::default()
    };

    let mut restored_session = EditorSession::from_package(restored.package, None, config)
        .map_err(|err| RecoveryBridgeError::Session(err.to_string()))?;
    restored_session.lifecycle_mut().display_name =
        restored.meta.source_name.as_deref().map(ToOwned::to_owned);
    restored_session.lifecycle_mut().dirty = true;

    if let Some(handle) = &recovery_handle {
        let rev = restored_session.snapshot().revision;
        handle
            .notify_dirty(
                restored_session.document_id(),
                rev,
                restored_session.package(),
            )
            .map_err(|err| RecoveryBridgeError::Store(err.to_string()))?;
        handle
            .flush_now()
            .map_err(|err| RecoveryBridgeError::Store(err.to_string()))?;
    }

    store
        .discard_document(doc_id)
        .map_err(|err| RecoveryBridgeError::Store(err.to_string()))?;

    Ok((restored_session, restored.warnings))
}

/// Sandbox-gated variant of [`restore_draft_as_untitled`] verifying read+write containment.
pub fn restore_draft_as_untitled_in_sandbox(
    recovery_dir: &Path,
    doc_id: &DocumentId,
    template_session: &EditorSession,
    recovery_handle: Option<RecoveryHandle>,
) -> Result<(EditorSession, Vec<String>), RecoveryBridgeError> {
    if !recovery_dir_allowed_by_sandbox(template_session.sandbox(), recovery_dir) {
        return Err(RecoveryBridgeError::SandboxBlocked(
            recovery_dir.display().to_string(),
        ));
    }
    restore_draft_as_untitled(recovery_dir, doc_id, template_session, recovery_handle)
}

/// Restores the verified untouched original backup bytes preserved for `doc_id`, if present.
pub fn restore_original_backup(
    recovery_dir: &Path,
    doc_id: &DocumentId,
) -> Result<Option<RestoredOriginalBackup>, RecoveryBridgeError> {
    if !recovery_dir.exists() {
        return Ok(None);
    }
    let store = RecoveryStore::with_defaults(recovery_dir)
        .map_err(|err| RecoveryBridgeError::Store(err.to_string()))?;
    store
        .read_original_backup(doc_id)
        .map_err(|err| RecoveryBridgeError::Store(err.to_string()))
}

/// Permanently discards `doc_id` from `recovery_dir`.
pub fn discard_recoverable_draft(
    recovery_dir: &Path,
    doc_id: &DocumentId,
) -> Result<(), RecoveryBridgeError> {
    let store = RecoveryStore::with_defaults(recovery_dir)
        .map_err(|err| RecoveryBridgeError::Store(err.to_string()))?;
    store
        .discard_document(doc_id)
        .map_err(|err| RecoveryBridgeError::Store(err.to_string()))
}

/// Sandbox-gated variant of [`discard_recoverable_draft`] verifying read+write containment.
pub fn discard_recoverable_draft_in_sandbox(
    recovery_dir: &Path,
    doc_id: &DocumentId,
    sandbox: &PathSandbox,
) -> Result<(), RecoveryBridgeError> {
    if !recovery_dir_allowed_by_sandbox(sandbox, recovery_dir) {
        return Err(RecoveryBridgeError::SandboxBlocked(
            recovery_dir.display().to_string(),
        ));
    }
    discard_recoverable_draft(recovery_dir, doc_id)
}

/// Formats a Unix epoch timestamp (seconds since `1970-01-01 00:00:00 UTC`) as `"YYYY-MM-DD HH:MM UTC"`
/// using pure-`std` Howard Hinnant `civil_from_days` calendar arithmetic.
#[must_use]
pub fn format_epoch_utc_human(epoch_secs: u64) -> String {
    let days = i128::from(epoch_secs / 86_400);
    let rem = epoch_secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = y + i128::from(month <= 2);

    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02} UTC")
}

/// Clears and unregisters the active session's recovery state on explicit `"Don't Save"`.
pub fn clear_active_recovery_on_discard(session: &EditorSession, handle: Option<&RecoveryHandle>) {
    let Some(handle) = handle else {
        return;
    };
    let _ = handle.mark_saved_and_clear(session.document_id());
}

#[cfg(test)]
mod tests;
