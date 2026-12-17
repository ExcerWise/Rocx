use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_contracts::{CommandId, ResourceLimits};
use rocx_store::{OoxmlPackage, validate_package_invariants};
use serde_json::json;

use crate::commands::CommandRequest;
use crate::sandbox::PathSandbox;
use crate::session::{EditorSession, SessionConfig};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);
impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let n = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("rocx_mm_cmd_{tag}_{}_{}", std::process::id(), n));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn mail_merge_commands_load_preview_insert_and_execute_single_separate_and_pdf() {
    let dir = TempDirGuard::new("main");
    let outside = TempDirGuard::new("outside");
    let csv_path = dir.path().join("contacts.csv");
    std::fs::write(
            &csv_path,
            "First Name,Last Name,Status\nAda,Lovelace,Active\nSkip,User,Inactive\nGrace,Hopper,Active\n",
        )
        .unwrap();

    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(
            vec![dir.path().to_path_buf()],
            vec![dir.path().to_path_buf()],
        ),
        ..SessionConfig::default()
    })
    .unwrap();

    // Insert GREETINGLINE and MERGEFIELD
    session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.insertField").unwrap(),
            json!({ "kind": "GREETINGLINE", "fallback": "Dear Guest," }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.insertField").unwrap(),
            json!({ "kind": "MERGEFIELD", "fieldName": "First Name", "before": " - " }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.setSettings").unwrap(),
            json!({ "mainDocumentType": "formLetters", "dataType": "textFile" }),
        ))
        .unwrap();

    // PathSandbox rejects outside read path
    let outside_csv = outside.path().join("secret.csv");
    std::fs::write(&outside_csv, "A\n1\n").unwrap();
    let err = session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.loadDataSource").unwrap(),
            json!({ "path": outside_csv.to_string_lossy() }),
        ))
        .unwrap_err();
    assert!(matches!(
        err,
        crate::error::CommandError::SandboxViolation(_)
    ));

    // Load sandboxed CSV
    let loaded = session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.loadDataSource").unwrap(),
            json!({ "path": csv_path.to_string_lossy() }),
        ))
        .unwrap();
    assert_eq!(loaded.data["rowCount"], 3);
    assert_eq!(loaded.data["previewRecordIndex"], 0);

    // Preview record switching
    let p2 = session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.setPreviewRecord").unwrap(),
            json!({ "recordIndex": 2 }),
        ))
        .unwrap();
    assert_eq!(p2.data["previewRecordIndex"], 2);
    assert_eq!(p2.data["preview"]["activeRow"]["First Name"], "Grace");

    // Execute singleDocx + singlePdf + separateDocx + separatePdf with limit=2
    let single_docx = dir.path().join("merged.docx");
    let r_single = session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.execute").unwrap(),
            json!({ "mode": "singleDocx", "outputPath": single_docx.to_string_lossy() }),
        ))
        .unwrap();
    assert_eq!(r_single.data["mergedRecords"], 3);
    let bytes = std::fs::read(&single_docx).unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    validate_package_invariants(&pkg).unwrap();

    let single_pdf = dir.path().join("merged.pdf");
    let r_pdf = session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.execute").unwrap(),
            json!({ "mode": "singlePdf", "outputPath": single_pdf.to_string_lossy(), "limit": 2 }),
        ))
        .unwrap();
    assert_eq!(r_pdf.data["mergedRecords"], 2);
    let pdf_bytes = std::fs::read(&single_pdf).unwrap();
    assert!(pdf_bytes.starts_with(b"%PDF-"));

    let sep_dir = dir.path().join("out_sep");
    std::fs::create_dir_all(&sep_dir).unwrap();
    let r_sep = session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.execute").unwrap(),
            json!({ "mode": "separateDocx", "outputPath": sep_dir.to_string_lossy(), "limit": 2 }),
        ))
        .unwrap();
    assert_eq!(r_sep.data["mergedRecords"], 2);
    assert!(sep_dir.join("merged_0001.docx").exists());
    assert!(sep_dir.join("merged_0002.docx").exists());
}

#[test]
fn mail_merge_insert_field_enforces_protection_and_locked_sdt() {
    use rocx_store::{
        ContentControlKind, ContentControlLock, DocumentProtectionEdit, LifecycleOp,
        StoreRejection, TransactionOptions, TreeDocOp,
    };

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    // 1. Forms protection rejects mailMerge.insertField with DocumentProtected.
    session
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::Forms,
                enforced: true,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    let err = session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.insertField").unwrap(),
            json!({ "kind": "MERGEFIELD", "fieldName": "FirstName" }),
        ))
        .unwrap_err();
    assert!(matches!(
        err,
        crate::error::CommandError::Rejected(StoreRejection::DocumentProtected)
    ));

    // Turn protection off, insert contentLocked block SDT, move caret into it, verify ContentControlLocked.
    session
        .apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::None,
                enforced: false,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
    let para = session.ordered_selection().start.paragraph_id;
    let story = session.selection().story().clone();
    session
        .transact_story(
            story,
            [TreeDocOp::InsertContentControl {
                anchor_id: para,
                range: None,
                kind: ContentControlKind::PlainText,
                alias: None,
                tag: Some("locked".to_owned()),
                lock: Some(ContentControlLock::SdtContentLocked),
                insert_after: true,
                placeholder: Some("locked text".to_owned()),
                tab_index: None,
                required: false,
                validation: None,
            }],
            TransactionOptions::interactive(),
        )
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("nav.goTo").unwrap(),
            json!({ "kind": "paragraph", "value": "2" }),
        ))
        .unwrap();
    let err_sdt = session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.insertField").unwrap(),
            json!({ "kind": "MERGEFIELD", "fieldName": "FirstName" }),
        ))
        .unwrap_err();
    assert!(matches!(
        err_sdt,
        crate::error::CommandError::Rejected(StoreRejection::ContentControlLocked)
    ));
}

#[test]
fn mail_merge_load_data_source_rejects_symlinks_and_directories() {
    let dir = TempDirGuard::new("symlink_src");
    let sub_dir = dir.path().join("subdir.csv");
    std::fs::create_dir_all(&sub_dir).unwrap();
    let real_csv = dir.path().join("real.csv");
    std::fs::write(&real_csv, "Name\nAda\n").unwrap();
    let link_csv = dir.path().join("link.csv");

    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(
            vec![dir.path().to_path_buf()],
            vec![dir.path().to_path_buf()],
        ),
        ..SessionConfig::default()
    })
    .unwrap();

    // Non-regular file (directory named .csv) must be rejected cleanly.
    let dir_err = session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.loadDataSource").unwrap(),
            json!({ "path": sub_dir.to_string_lossy() }),
        ))
        .unwrap_err();
    assert!(matches!(
        dir_err,
        crate::error::CommandError::SandboxViolation(_) | crate::error::CommandError::Io(_)
    ));

    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(&real_csv, &link_csv).is_ok();
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(&real_csv, &link_csv).is_ok();
    if linked {
        let link_err = session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.loadDataSource").unwrap(),
                json!({ "path": link_csv.to_string_lossy() }),
            ))
            .unwrap_err();
        assert!(matches!(
            link_err,
            crate::error::CommandError::SandboxViolation(_)
        ));
    }
}

#[test]
fn mail_merge_state_resets_when_document_replaced() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.loadDataSource").unwrap(),
            json!({
                "table": {
                    "headers": ["Name"],
                    "rows": [["Ada"], ["Grace"]]
                }
            }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.setPreviewRecord").unwrap(),
            json!({ "recordIndex": 1 }),
        ))
        .unwrap();
    let before = session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.getState").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert_eq!(before.data["hasDataset"], true);
    assert_eq!(before.data["rowCount"], 2);
    assert_eq!(before.data["previewRecordIndex"], 1);

    session
        .execute_command(CommandRequest::new(
            CommandId::new("file.newBlank").unwrap(),
            json!({}),
        ))
        .unwrap();
    let after = session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.getState").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert_eq!(after.data["hasDataset"], false);
    assert_eq!(after.data["rowCount"], 0);
    assert!(after.data["previewRecordIndex"].is_null());
    assert!(after.data["sourcePath"].is_null());
    assert!(after.data["columns"].as_array().unwrap().is_empty());
}

#[test]
fn mail_merge_separate_outputs_enforce_sandbox_even_with_zero_emitted_records() {
    let dir = TempDirGuard::new("sep_sandbox_in");
    let outside = TempDirGuard::new("sep_sandbox_out");
    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(
            vec![dir.path().to_path_buf()],
            vec![dir.path().to_path_buf()],
        ),
        ..SessionConfig::default()
    })
    .unwrap();

    // SKIPIF 1 = 1 skips every record => 0 emitted records.
    let para = session.ordered_selection().start.paragraph_id;
    let story = session.selection().story().clone();
    session
        .transact_story(
            story,
            [rocx_store::TreeDocOp::InsertComplexField {
                paragraph_id: para,
                offset: 0,
                instruction: "SKIPIF 1 = 1".to_owned(),
                result: None,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.loadDataSource").unwrap(),
            json!({
                "table": {
                    "headers": ["Name"],
                    "rows": [["Ada"]]
                }
            }),
        ))
        .unwrap();

    for mode in ["separateDocx", "separatePdf"] {
        let err = session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.execute").unwrap(),
                json!({
                    "mode": mode,
                    "outputPath": outside.path().to_string_lossy(),
                }),
            ))
            .unwrap_err();
        assert!(
            matches!(err, crate::error::CommandError::SandboxViolation(_)),
            "mode={mode} must reject out-of-sandbox outputPath even when 0 records emit: {err:?}"
        );
    }
}
