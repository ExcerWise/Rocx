use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_api::{ResourceLimits, ScriptRunReport, ScriptStepStatus};
use rocx_store::{OoxmlPackage, PackageKind, read_zip_bounded, validate_package_invariants};

use crate::{ExitCode, run_args_with_io};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rust_docx_cli_run_{prefix}_{}_{}",
            std::process::id(),
            seq
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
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

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn assert_dry_run_save_and_escape(work_dir: &Path, outside_dir: &Path, ok_script: &Path) {
    let saved_docx = work_dir.join("saved.docx");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let dry_code = run_args_with_io(
        args(&[
            "rocx-cli",
            "run",
            "--script",
            &ok_script.to_string_lossy(),
            "--save",
            &saved_docx.to_string_lossy(),
            "--dry-run",
            "--automation-read-root",
            &work_dir.to_string_lossy(),
            "--automation-write-root",
            &work_dir.to_string_lossy(),
            "--json",
        ]),
        &mut out,
        &mut err,
    );
    assert_eq!(dry_code, ExitCode::Success);
    assert!(err.is_empty());
    let dry_report: ScriptRunReport = serde_json::from_slice(&out).expect("dry report");
    assert!(dry_report.dry_run);
    assert_eq!(dry_report.succeeded, 2);
    assert!(!saved_docx.exists(), "dry-run must not write --save");

    out.clear();
    err.clear();
    let save_code = run_args_with_io(
        args(&[
            "rocx-cli",
            "run",
            "--script",
            &ok_script.to_string_lossy(),
            "--save",
            &saved_docx.to_string_lossy(),
            "--automation-read-root",
            &work_dir.to_string_lossy(),
            "--automation-write-root",
            &work_dir.to_string_lossy(),
            "--json",
        ]),
        &mut out,
        &mut err,
    );
    assert_eq!(save_code, ExitCode::Success);
    assert!(err.is_empty());
    let live_report: ScriptRunReport = serde_json::from_slice(&out).expect("live report");
    assert_eq!(live_report.executed, 2);
    assert_eq!(live_report.failed, 0);
    assert!(saved_docx.exists());

    let disk_bytes = std::fs::read(&saved_docx).expect("read saved");
    let zip = read_zip_bounded(&disk_bytes, &ResourceLimits::DEFAULT).expect("zip");
    assert!(!zip.entries.iter().any(|e| {
        let low = e.key.to_ascii_lowercase();
        low.contains("version") || low.contains("customxml")
    }));
    let (pkg, _) = OoxmlPackage::from_bytes(&disk_bytes, &ResourceLimits::DEFAULT).expect("pkg");
    assert_eq!(pkg.package_kind(), PackageKind::Document);
    validate_package_invariants(&pkg).expect("valid saved docx");

    let bad_save = outside_dir.join("escape.docx");
    out.clear();
    err.clear();
    let escape_code = run_args_with_io(
        args(&[
            "rocx-cli",
            "run",
            "--script",
            &ok_script.to_string_lossy(),
            "--save",
            &bad_save.to_string_lossy(),
            "--automation-read-root",
            &work_dir.to_string_lossy(),
            "--automation-write-root",
            &work_dir.to_string_lossy(),
            "--json",
        ]),
        &mut out,
        &mut err,
    );
    assert_eq!(escape_code, ExitCode::SecurityOrAuth);
    assert!(out.is_empty());
    assert!(!bad_save.exists());
}

fn assert_failed_step_and_bad_json(work_dir: &Path) {
    let fail_script = work_dir.join("fail.json");
    std::fs::write(
        &fail_script,
        br#"{
                "version": 1,
                "steps": [
                    { "command": "edit.insertText", "params": { "text": "One" } },
                    { "command": "doc.unknownStep", "params": {} },
                    { "command": "doc.wordCount", "params": {} }
                ]
            }"#,
    )
    .expect("write fail script");

    let unsaved_on_fail = work_dir.join("should_not_save.docx");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let fail_code = run_args_with_io(
        args(&[
            "rocx-cli",
            "run",
            "--script",
            &fail_script.to_string_lossy(),
            "--save",
            &unsaved_on_fail.to_string_lossy(),
            "--automation-read-root",
            &work_dir.to_string_lossy(),
            "--automation-write-root",
            &work_dir.to_string_lossy(),
            "--json",
        ]),
        &mut out,
        &mut err,
    );
    assert_eq!(fail_code, ExitCode::DocumentOrCommand);
    let fail_report: ScriptRunReport = serde_json::from_slice(&out).expect("fail report");
    assert_eq!(fail_report.failed, 1);
    assert_eq!(fail_report.skipped, 1);
    assert_eq!(fail_report.results[1].status, ScriptStepStatus::Failed);
    assert_eq!(fail_report.results[2].status, ScriptStepStatus::Skipped);
    assert!(!unsaved_on_fail.exists());

    out.clear();
    err.clear();
    let cont_code = run_args_with_io(
        args(&[
            "rocx-cli",
            "run",
            "--script",
            &fail_script.to_string_lossy(),
            "--continue-on-error",
            "--automation-read-root",
            &work_dir.to_string_lossy(),
            "--json",
        ]),
        &mut out,
        &mut err,
    );
    assert_eq!(cont_code, ExitCode::DocumentOrCommand);
    let cont_report: ScriptRunReport = serde_json::from_slice(&out).expect("cont report");
    assert_eq!(cont_report.failed, 1);
    assert_eq!(cont_report.skipped, 0);
    assert_eq!(cont_report.results[2].status, ScriptStepStatus::Executed);

    let bad_json = work_dir.join("bad.json");
    std::fs::write(&bad_json, b"{not valid json").expect("write bad json");
    out.clear();
    err.clear();
    let bad_code = run_args_with_io(
        args(&[
            "rocx-cli",
            "run",
            "--script",
            &bad_json.to_string_lossy(),
            "--automation-read-root",
            &work_dir.to_string_lossy(),
            "--json",
        ]),
        &mut out,
        &mut err,
    );
    assert_eq!(bad_code, ExitCode::BadRequest);
    assert!(out.is_empty());
}

#[test]
fn runs_script_with_dry_run_save_and_maps_failed_step_to_exit_4() {
    let temp = TempDirGuard::new("batch");
    let work_dir = temp.path().join("work");
    let outside_dir = temp.path().join("outside");
    std::fs::create_dir_all(&work_dir).expect("create work dir");
    std::fs::create_dir_all(&outside_dir).expect("create outside dir");

    let ok_script = work_dir.join("ok.json");
    std::fs::write(
            &ok_script,
            br#"{
                "version": 1,
                "steps": [
                    { "id": "s1", "command": "edit.insertText", "params": { "text": "Hello Script" } },
                    { "id": "s2", "command": "doc.wordCount", "params": {} }
                ]
            }"#,
        )
        .expect("write ok script");

    assert_dry_run_save_and_escape(&work_dir, &outside_dir, &ok_script);
    assert_failed_step_and_bad_json(&work_dir);
}

#[test]
fn runs_dotx_edit_template_and_preserves_template_kind() {
    let temp = TempDirGuard::new("dotx_edit");
    let work_dir = temp.path().join("work");
    std::fs::create_dir_all(&work_dir).expect("create work dir");

    let src_dotx = work_dir.join("in.dotx");
    let tpl_bytes = OoxmlPackage::new_blank_template()
        .to_bytes()
        .expect("serialize blank template");
    std::fs::write(&src_dotx, tpl_bytes).expect("write dotx");

    let dirty_script = work_dir.join("dirty.json");
    std::fs::write(
        &dirty_script,
        br#"{
                "version": 1,
                "steps": [
                    { "id": "ins", "command": "edit.insertText", "params": { "text": "X" } },
                    { "id": "undo", "command": "edit.undo", "params": {} }
                ]
            }"#,
    )
    .expect("write dirty script");

    let out_dotx = work_dir.join("out.dotx");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = run_args_with_io(
        args(&[
            "rocx-cli",
            "run",
            "--script",
            &dirty_script.to_string_lossy(),
            "--template-mode",
            "edit",
            &src_dotx.to_string_lossy(),
            "--save",
            &out_dotx.to_string_lossy(),
            "--automation-read-root",
            &work_dir.to_string_lossy(),
            "--automation-write-root",
            &work_dir.to_string_lossy(),
            "--json",
        ]),
        &mut out,
        &mut err,
    );
    assert_eq!(
        code,
        ExitCode::Success,
        "stderr: {}",
        String::from_utf8_lossy(&err)
    );
    let saved_bytes = std::fs::read(&out_dotx).expect("read saved dotx");
    let (pkg, _) =
        OoxmlPackage::from_bytes(&saved_bytes, &ResourceLimits::DEFAULT).expect("load dotx");
    assert_eq!(pkg.package_kind(), PackageKind::Template);
    validate_package_invariants(&pkg).expect("valid saved dotx");
}

#[test]
fn run_text_summary_covers_dry_run_saved_path_and_missing_script() {
    let dir = TempDirGuard::new("text-summary");
    let work_dir = dir.path();
    let script = work_dir.join("ok.json");
    std::fs::write(
        &script,
        br#"{ "version": 1, "steps": [{ "command": "edit.insertText", "params": { "text": "Hi" } }] }"#,
    )
    .expect("write script");

    let saved = work_dir.join("out.docx");
    let mut out = Vec::new();
    let mut err = Vec::new();
    let dry_code = run_args_with_io(
        args(&[
            "rocx-cli",
            "run",
            "--script",
            &script.to_string_lossy(),
            "--dry-run",
            "--automation-read-root",
            &work_dir.to_string_lossy(),
            "--automation-write-root",
            &work_dir.to_string_lossy(),
        ]),
        &mut out,
        &mut err,
    );
    assert_eq!(dry_code, ExitCode::Success);
    assert!(String::from_utf8_lossy(&out).contains("script dry-run:"));

    out.clear();
    err.clear();
    let live_code = run_args_with_io(
        args(&[
            "rocx-cli",
            "run",
            "--script",
            &script.to_string_lossy(),
            "--save",
            &saved.to_string_lossy(),
            "--automation-read-root",
            &work_dir.to_string_lossy(),
            "--automation-write-root",
            &work_dir.to_string_lossy(),
        ]),
        &mut out,
        &mut err,
    );
    assert_eq!(live_code, ExitCode::Success);
    let summary = String::from_utf8_lossy(&out);
    assert!(summary.contains("script executed:") && summary.contains("saved to"));

    // Missing script fails cleanly before execution.
    out.clear();
    err.clear();
    let missing_code = run_args_with_io(
        args(&[
            "rocx-cli",
            "run",
            "--script",
            &work_dir.join("nope.json").to_string_lossy(),
            "--automation-read-root",
            &work_dir.to_string_lossy(),
            "--automation-write-root",
            &work_dir.to_string_lossy(),
        ]),
        &mut out,
        &mut err,
    );
    assert_ne!(missing_code, ExitCode::Success);
}
