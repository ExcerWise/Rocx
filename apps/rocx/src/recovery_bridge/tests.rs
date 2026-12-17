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
    let sandbox_other =
        rocx_commands::PathSandbox::confined(vec![allowed_dir.clone()], vec![allowed_dir.clone()]);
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
    let sandbox_ro =
        rocx_commands::PathSandbox::confined(vec![recovery_dir.clone()], vec![allowed_dir.clone()]);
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

    let vstore =
        Arc::new(VersionStore::new(VersionStoreConfig::with_versions_root(versions_dir)).unwrap());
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
