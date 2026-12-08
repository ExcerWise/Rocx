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
mod tests {
    use std::sync::Arc;
    use std::time::{SystemTime, UNIX_EPOCH};

    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::{AuthorIdentity, CommandId, MarkupFilter, MarkupViewMode, RevisionId};
    use rocx_recovery::{DocumentId, RecoveryConfig, RecoveryStore, RecoveryWorker};
    use rocx_store::OoxmlPackage;
    use rocx_versioning::{VersionStore, VersionStoreConfig};
    use serde_json::json;

    use super::{
        clear_active_recovery_on_discard, discard_recoverable_draft, restore_draft_as_untitled,
        scan_recoverable_drafts,
    };

    #[test]
    fn startup_scan_finds_orphaned_drafts_ignores_locked_and_restores_as_untitled() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rocx-rec-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();

        let orphan_id = DocumentId::new("orphan-draft-1").unwrap();
        let store = RecoveryStore::new(dir.clone(), RecoveryConfig::default()).unwrap();
        store
            .write_snapshot(
                &orphan_id,
                RevisionId(1),
                &OoxmlPackage::new_blank(),
                Some("Report.docx"),
            )
            .unwrap();

        let worker = RecoveryWorker::spawn(store).unwrap();
        let active_id = DocumentId::new("active-live-1").unwrap();
        worker
            .handle()
            .register_document(active_id.clone(), Some("Live.docx".to_owned()), true)
            .unwrap();

        let found = scan_recoverable_drafts(&dir).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].doc_id, orphan_id);
        assert_eq!(found[0].display_name, "Report.docx");

        let current = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let (restored, _warnings) =
            restore_draft_as_untitled(&dir, &orphan_id, &current, Some(worker.handle())).unwrap();
        assert!(restored.requires_save_as());
        assert!(restored.lifecycle().source_path.is_none());
        assert!(restored.snapshot().dirty);
        assert_ne!(restored.document_id(), &orphan_id);

        // Old orphan folder is cleared once restored under fresh handle, while new snapshot + lock already exist on disk.
        assert!(!dir.join("orphan-draft-1").exists());
        let new_dir = dir.join(restored.document_id().as_str());
        assert!(new_dir.join("gen-000001.docx").exists());
        assert!(
            dir.join(format!("{}.lock", restored.document_id().as_str()))
                .exists()
        );

        // Explicit Don't Save cleanup clears snapshots and dropping unregisters lock cleanly.
        let new_id = restored.document_id().clone();
        clear_active_recovery_on_discard(&restored, Some(&worker.handle()));
        drop(restored);
        assert!(!dir.join(format!("{}.lock", new_id.as_str())).exists());

        worker.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn discard_and_explicit_save_remove_recovery_snapshots() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rocx-rec-save-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();

        let orphan_id = DocumentId::new("orphan-discard-1").unwrap();
        let store = RecoveryStore::with_defaults(dir.clone()).unwrap();
        store
            .write_snapshot(
                &orphan_id,
                RevisionId(1),
                &OoxmlPackage::new_blank(),
                Some("Old.docx"),
            )
            .unwrap();
        discard_recoverable_draft(&dir, &orphan_id).unwrap();
        assert!(scan_recoverable_drafts(&dir).unwrap().is_empty());

        let worker = RecoveryWorker::spawn(store).unwrap();
        let mut session = EditorSession::new_blank(SessionConfig {
            recovery: Some(worker.handle()),
            ..SessionConfig::default()
        })
        .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Draft text" }),
            ))
            .unwrap();
        worker.handle().flush_now().unwrap();
        let doc_folder = dir.join(session.document_id().as_str());
        assert!(doc_folder.exists());

        let out_docx = dir.join("saved.docx");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("file.saveAs").unwrap(),
                json!({ "path": out_docx.to_string_lossy(), "format": "docx" }),
            ))
            .unwrap();
        worker.handle().flush_now().unwrap();
        assert!(
            !doc_folder.exists(),
            "explicit save must clear recovery folder"
        );

        drop(session);
        worker.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sandbox_gates_autorecover_scan_restore_and_discard_outside_allowed_roots() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-rec-sbx-{nanos}"));
        let recovery_dir = root.join("recovery");
        let allowed_dir = root.join("allowed");
        std::fs::create_dir_all(&recovery_dir).unwrap();
        std::fs::create_dir_all(&allowed_dir).unwrap();

        let orphan_id = DocumentId::new("orphan-sbx-1").unwrap();
        let store = RecoveryStore::with_defaults(recovery_dir.clone()).unwrap();
        store
            .write_snapshot(
                &orphan_id,
                RevisionId(1),
                &OoxmlPackage::new_blank(),
                Some("Outside.docx"),
            )
            .unwrap();

        // Confined strictly to `allowed_dir`: scan skips and restore/discard refuse.
        let sandbox_other = rocx_commands::PathSandbox::confined(
            vec![allowed_dir.clone()],
            vec![allowed_dir.clone()],
        );
        assert!(!super::recovery_dir_allowed_by_sandbox(
            &sandbox_other,
            &recovery_dir
        ));
        assert!(
            super::scan_recoverable_drafts_in_sandbox(&recovery_dir, &sandbox_other)
                .unwrap()
                .is_empty()
        );
        let session_other = EditorSession::new_blank(SessionConfig {
            sandbox: sandbox_other.clone(),
            ..SessionConfig::default()
        })
        .unwrap();
        assert!(matches!(
            super::restore_draft_as_untitled_in_sandbox(
                &recovery_dir,
                &orphan_id,
                &session_other,
                None
            ),
            Err(super::RecoveryBridgeError::SandboxBlocked(_))
        ));
        assert!(matches!(
            super::discard_recoverable_draft_in_sandbox(&recovery_dir, &orphan_id, &sandbox_other),
            Err(super::RecoveryBridgeError::SandboxBlocked(_))
        ));

        // Read-allowed but write-disallowed: still blocked because recovery writes locks/snapshots.
        let sandbox_ro = rocx_commands::PathSandbox::confined(
            vec![recovery_dir.clone()],
            vec![allowed_dir.clone()],
        );
        assert!(!super::recovery_dir_allowed_by_sandbox(
            &sandbox_ro,
            &recovery_dir
        ));

        // When both read and write roots include recovery_dir, sandbox check permits operations.
        let sandbox_rw = rocx_commands::PathSandbox::confined(
            vec![recovery_dir.clone()],
            vec![recovery_dir.clone()],
        );
        assert!(super::recovery_dir_allowed_by_sandbox(
            &sandbox_rw,
            &recovery_dir
        ));
        assert_eq!(
            super::scan_recoverable_drafts_in_sandbox(&recovery_dir, &sandbox_rw)
                .unwrap()
                .len(),
            1
        );

        assert!(recovery_dir.join("orphan-sbx-1").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn restore_draft_as_untitled_preserves_review_and_version_config() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-rec-cfg-{nanos}"));
        let recovery_dir = root.join("recovery");
        let versions_dir = root.join("versions");
        std::fs::create_dir_all(&recovery_dir).unwrap();

        let orphan_id = DocumentId::new("orphan-cfg-1").unwrap();
        let store = RecoveryStore::with_defaults(recovery_dir.clone()).unwrap();
        store
            .write_snapshot(
                &orphan_id,
                RevisionId(1),
                &OoxmlPackage::new_blank(),
                Some("Recovered.docx"),
            )
            .unwrap();

        let vstore = Arc::new(
            VersionStore::new(VersionStoreConfig::with_versions_root(versions_dir)).unwrap(),
        );
        let mut filter = MarkupFilter {
            show_comments: false,
            show_formatting: false,
            ..MarkupFilter::default()
        };
        filter.hidden_authors.insert("Bob".to_owned());

        let template_session = EditorSession::new_blank(SessionConfig {
            author: AuthorIdentity::new("Reviewer One", Some("RO")).unwrap(),
            markup_mode: MarkupViewMode::AllMarkup,
            markup_filter: filter.clone(),
            version_store: Some(Arc::clone(&vstore)),
            ..SessionConfig::default()
        })
        .unwrap();

        let (restored, _warnings) =
            restore_draft_as_untitled(&recovery_dir, &orphan_id, &template_session, None).unwrap();

        assert!(restored.requires_save_as());
        assert!(restored.version_store().is_some());
        assert!(Arc::ptr_eq(
            restored.version_store().unwrap(),
            template_session.version_store().unwrap()
        ));
        assert_eq!(restored.author(), template_session.author());
        assert_eq!(restored.markup_mode(), template_session.markup_mode());
        assert_eq!(restored.markup_filter(), template_session.markup_filter());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn format_epoch_utc_human_handles_epoch_leap_days_and_recent_dates() {
        assert_eq!(super::format_epoch_utc_human(0), "1970-01-01 00:00 UTC");
        assert_eq!(
            super::format_epoch_utc_human(86_399),
            "1970-01-01 23:59 UTC"
        );
        // Century leap day (2000-02-29) and non-leap century rollover (2100-03-01).
        assert_eq!(
            super::format_epoch_utc_human(951_782_400),
            "2000-02-29 00:00 UTC"
        );
        assert_eq!(
            super::format_epoch_utc_human(1_709_164_800),
            "2024-02-29 00:00 UTC"
        );
        assert_eq!(
            super::format_epoch_utc_human(1_795_545_600),
            "2026-11-24 18:40 UTC"
        );
        assert_eq!(
            super::format_epoch_utc_human(4_107_542_400),
            "2100-03-01 00:00 UTC"
        );
        assert!(super::format_epoch_utc_human(u64::MAX).ends_with(" UTC"));
    }

    #[test]
    fn restore_original_backup_reads_orphaned_copy_and_scan_reports_flag() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rocx-orig-bridge-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();

        let store = RecoveryStore::new(&dir, RecoveryConfig::default()).unwrap();
        let doc_id = DocumentId::new("bridge_orig_doc").unwrap();
        assert!(
            super::restore_original_backup(&dir, &doc_id)
                .unwrap()
                .is_none()
        );

        store
            .write_original_backup(&doc_id, b"ORIGINAL_BRIDGE_DOC", "docx", Some("Work.docx"))
            .unwrap();
        store
            .write_snapshot(
                &doc_id,
                RevisionId(1),
                &OoxmlPackage::new_blank(),
                Some("Work.docx"),
            )
            .unwrap();

        let drafts = scan_recoverable_drafts(&dir).unwrap();
        assert_eq!(drafts.len(), 1);
        assert!(drafts[0].has_original_backup);

        let restored = super::restore_original_backup(&dir, &doc_id)
            .unwrap()
            .expect("original backup present");
        assert_eq!(restored.bytes, b"ORIGINAL_BRIDGE_DOC");
        assert_eq!(restored.meta.format_id.as_ref(), "docx");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
