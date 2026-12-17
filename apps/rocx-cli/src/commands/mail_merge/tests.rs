use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_api::{ApiConfig, DocxClient, PathSandbox};

use crate::{ExitCode, execute_cli_with_edition, parse_cli_args};

static CLI_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);
impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let n = CLI_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("rocx_mm_cli_{tag}_{}_{}", std::process::id(), n));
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
fn cli_mail_merge_single_docx_and_sandbox_rejection() {
    let dir = TempDirGuard::new("work");
    let outside = TempDirGuard::new("out");
    let template_path = dir.path().join("template.docx");
    let csv_path = dir.path().join("data.csv");
    let out_docx = dir.path().join("merged.docx");

    // Build a template docx with a MERGEFIELD
    let mut client = DocxClient::new_blank(ApiConfig::default()).unwrap();
    client
        .insert_mail_merge_field(&rocx_api::MailMergeFieldInsertParams {
            kind: "MERGEFIELD".to_owned(),
            field_name: Some("Name".to_owned()),
            ..Default::default()
        })
        .unwrap();
    client.save_as(&template_path).unwrap();

    std::fs::write(&csv_path, "Name\nAda\nGrace\n").unwrap();

    let args = [
        "rocx-cli",
        "mail-merge",
        template_path.to_str().unwrap(),
        "--data",
        csv_path.to_str().unwrap(),
        "--mode",
        "single-docx",
        "--out",
        out_docx.to_str().unwrap(),
        "--limit",
        "1",
        "--automation-confined",
        "--automation-read-root",
        dir.path().to_str().unwrap(),
        "--automation-write-root",
        dir.path().to_str().unwrap(),
        "--json",
    ]
    .into_iter()
    .map(str::to_owned);

    let cmd = parse_cli_args(args).expect("parse mail-merge args");
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let code = execute_cli_with_edition(
        &rocx_contracts::EditionInfo::COMMUNITY,
        "0.3.0",
        cmd,
        &mut stdout,
        &mut stderr,
    );
    assert_eq!(
        code,
        ExitCode::Success,
        "stderr: {}",
        String::from_utf8_lossy(&stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&stdout).unwrap();
    assert_eq!(json["mergedRecords"], 1);
    assert!(out_docx.exists());

    // Escaping write sandbox must return SecurityOrAuth
    let escaped_out = outside.path().join("escape.docx");
    let bad_args = [
        "rocx-cli",
        "mail-merge",
        template_path.to_str().unwrap(),
        "--data",
        csv_path.to_str().unwrap(),
        "--mode",
        "single-docx",
        "--out",
        escaped_out.to_str().unwrap(),
        "--automation-confined",
        "--automation-read-root",
        dir.path().to_str().unwrap(),
        "--automation-write-root",
        dir.path().to_str().unwrap(),
    ]
    .into_iter()
    .map(str::to_owned);
    let bad_cmd = parse_cli_args(bad_args).unwrap();
    let mut bad_err = Vec::new();
    let bad_code = execute_cli_with_edition(
        &rocx_contracts::EditionInfo::COMMUNITY,
        "0.3.0",
        bad_cmd,
        &mut Vec::new(),
        &mut bad_err,
    );
    assert_eq!(bad_code, ExitCode::SecurityOrAuth);
    let _ = PathSandbox::unrestricted();
}
