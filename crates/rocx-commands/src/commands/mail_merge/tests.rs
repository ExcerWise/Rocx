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

fn build_command_test_xlsx() -> Vec<u8> {
    let workbook = r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Contacts" sheetId="1" r:id="rId1"/>
    <sheet name="Invoices" sheetId="2" r:id="rId2"/>
  </sheets>
</workbook>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>
</Relationships>"#;
    let sheet1 = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" t="inlineStr"><is><t>Name</t></is></c><c r="B1" t="inlineStr"><is><t>City</t></is></c></row>
    <row r="2"><c r="A2" t="inlineStr"><is><t>Ada</t></is></c><c r="B2" t="inlineStr"><is><t>London</t></is></c></row>
    <row r="3"><c r="A3" t="inlineStr"><is><t>Grace</t></is></c><c r="B3" t="inlineStr"><is><t>New York</t></is></c></row>
  </sheetData>
</worksheet>"#;
    let sheet2 = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" t="inlineStr"><is><t>Invoice</t></is></c><c r="B1" t="inlineStr"><is><t>Total</t></is></c></row>
    <row r="2"><c r="A2" t="str"><v>INV-1</v></c><c r="B2"><v>250</v></c></row>
  </sheetData>
</worksheet>"#;
    rocx_store::write_zip_deterministic(&[
        ("xl/workbook.xml".to_owned(), workbook.as_bytes()),
        ("xl/_rels/workbook.xml.rels".to_owned(), rels.as_bytes()),
        ("xl/worksheets/sheet1.xml".to_owned(), sheet1.as_bytes()),
        ("xl/worksheets/sheet2.xml".to_owned(), sheet2.as_bytes()),
    ])
    .unwrap()
}

#[test]
fn mail_merge_load_xlsx_lists_and_selects_sheets() {
    let dir = TempDirGuard::new("xlsx");
    let xlsx_path = dir.path().join("contacts.xlsx");
    std::fs::write(&xlsx_path, build_command_test_xlsx()).unwrap();

    let mut session = EditorSession::new_blank(SessionConfig {
        sandbox: PathSandbox::confined(
            vec![dir.path().to_path_buf()],
            vec![dir.path().to_path_buf()],
        ),
        ..SessionConfig::default()
    })
    .unwrap();

    // Default loads first sheet
    let loaded = session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.loadDataSource").unwrap(),
            json!({ "path": xlsx_path.to_string_lossy() }),
        ))
        .unwrap();
    assert_eq!(loaded.data["sourceKind"], "xlsx");
    assert_eq!(loaded.data["rowCount"], 2);
    assert_eq!(loaded.data["sheets"], json!(["Contacts", "Invoices"]));
    assert_eq!(loaded.data["activeSheet"], "Contacts");
    assert_eq!(loaded.data["columns"], json!(["Name", "City"]));

    // Explicit second sheet selection
    let loaded_inv = session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.loadDataSource").unwrap(),
            json!({
                "path": xlsx_path.to_string_lossy(),
                "format": "xlsx",
                "sheet": "Invoices",
            }),
        ))
        .unwrap();
    assert_eq!(loaded_inv.data["activeSheet"], "Invoices");
    assert_eq!(loaded_inv.data["rowCount"], 1);
    assert_eq!(loaded_inv.data["preview"]["activeRow"]["Invoice"], "INV-1");
    assert_eq!(loaded_inv.data["preview"]["activeRow"]["Total"], "250");

    // Missing sheet fails cleanly
    let err = session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.loadDataSource").unwrap(),
            json!({ "path": xlsx_path.to_string_lossy(), "sheet": "NoSuchSheet" }),
        ))
        .unwrap_err();
    assert!(matches!(err, crate::error::CommandError::BadRequest(_)));
}

#[test]
fn validate_odbc_select_query_allows_safe_selects_and_blocks_mutations() {
    use super::validate_odbc_select_query;

    assert!(validate_odbc_select_query("SELECT * FROM customers").is_ok());
    assert!(
        validate_odbc_select_query(
            "  select\n\tcol1, update_date from orders where note = 'delete me' "
        )
        .is_ok()
    );
    assert!(
        validate_odbc_select_query(
            "SELECT name FROM users WHERE bio = 'O''Brien DROP TABLE users'"
        )
        .is_ok()
    );

    let too_long = format!("SELECT {} FROM t", "a".repeat(4_100));
    for bad in [
        "",
        "   ",
        too_long.as_str(),
        "SELECTED col FROM t",
        "SELECT a FROM t; DROP TABLE t",
        "SELECT a FROM t -- comment",
        "SELECT /* comment */ a FROM t",
        "DELETE FROM customers",
        "SELECT a INTO backup FROM t",
        "SELECT a FROM t WHERE x = 'unterminated",
        "SELECT a FROM t UNION INSERT INTO x VALUES (1)",
        "SELECT a FROM t WHERE UPDATE = 1",
        "SELECT a FROM t WHERE DROP = 1",
        "SELECT a FROM t WHERE ALTER = 1",
        "SELECT a FROM t WHERE CREATE = 1",
        "SELECT a FROM t WHERE EXEC = 1",
        "SELECT a FROM t WHERE EXECUTE = 1",
        "SELECT a FROM t WHERE GRANT = 1",
        "SELECT a FROM t WHERE REVOKE = 1",
        "SELECT a FROM t WHERE TRUNCATE = 1",
    ] {
        assert!(
            validate_odbc_select_query(bad).is_err(),
            "expected query to be rejected: {bad:?}"
        );
    }
}

#[test]
fn odbc_commands_enforce_policy_validation_and_opt_in_feature_gate() {
    use super::odbc_feature_enabled;
    use crate::policy::SessionPolicy;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let st = session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.getState").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert_eq!(st.data["odbcEnabled"], odbc_feature_enabled());
    assert_eq!(st.data["odbcBlockedByPolicy"], false);

    // Empty connection string rejected
    let err_empty = session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.testOdbcConnection").unwrap(),
            json!({ "connectionString": "   " }),
        ))
        .unwrap_err();
    assert!(matches!(
        err_empty,
        crate::error::CommandError::BadRequest(_)
    ));

    // Unsafe query rejected
    let err_sql = session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.loadDataSource").unwrap(),
            json!({
                "odbc": {
                    "connectionString": "DSN=Demo",
                    "query": "DELETE FROM users",
                }
            }),
        ))
        .unwrap_err();
    assert!(matches!(err_sql, crate::error::CommandError::BadRequest(_)));

    // When opt-in odbc feature is disabled, return clear actionable error
    if !odbc_feature_enabled() {
        let err_test = session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.testOdbcConnection").unwrap(),
                json!({ "connectionString": "DSN=Demo" }),
            ))
            .unwrap_err();
        assert!(
            matches!(err_test, crate::error::CommandError::BadRequest(ref m) if m.contains("odbc")),
            "unexpected error: {err_test:?}"
        );
        let err_load = session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.loadDataSource").unwrap(),
                json!({
                    "odbc": {
                        "connectionString": "DSN=Demo",
                        "query": "SELECT Name FROM Contacts",
                    }
                }),
            ))
            .unwrap_err();
        assert!(
            matches!(err_load, crate::error::CommandError::BadRequest(ref m) if m.contains("odbc")),
            "unexpected error: {err_load:?}"
        );
    }

    // Policy block rejects ODBC before any connection attempt
    let mut blocked_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    blocked_session.set_policy(SessionPolicy {
        block_external_network: true,
        ..SessionPolicy::default()
    });
    let blocked_state = blocked_session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.getState").unwrap(),
            json!({}),
        ))
        .unwrap();
    assert_eq!(blocked_state.data["odbcBlockedByPolicy"], true);

    let err_blocked_test = blocked_session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.testOdbcConnection").unwrap(),
            json!({ "connectionString": "DSN=Demo" }),
        ))
        .unwrap_err();
    assert!(matches!(
        err_blocked_test,
        crate::error::CommandError::Engine(rocx_contracts::EngineError::SecurityViolation(_))
    ));
    let err_blocked_load = blocked_session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.loadDataSource").unwrap(),
            json!({
                "odbc": {
                    "connectionString": "DSN=Demo",
                    "query": "SELECT Name FROM Contacts",
                }
            }),
        ))
        .unwrap_err();
    assert!(matches!(
        err_blocked_load,
        crate::error::CommandError::Engine(rocx_contracts::EngineError::SecurityViolation(_))
    ));
}
