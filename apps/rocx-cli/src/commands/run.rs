//! Handler for `rocx-cli run`.

use std::io::Write;
use std::path::Path;

use rocx_api::{
    ApiError, PathSandbox, ScriptRunOptions, ScriptRunReport, ScriptStepStatus, load_script_file,
    run_script,
};

use crate::cli::RunArgs;
use crate::commands::{
    build_api_config, build_automation_sandbox, open_target_client, report_api_error,
    with_sandbox_worker_flags, write_json_line, write_output_line,
};
use crate::exit_code::ExitCode;

/// Executes `rocx-cli run`, writing output to `out` and diagnostics to `err`.
pub fn run_batch<W: Write, E: Write>(args: &RunArgs, out: &mut W, err: &mut E) -> ExitCode {
    let sandbox = build_automation_sandbox(&args.sandbox);
    if let Err(api_err) = precheck_save_target(&sandbox, args) {
        return report_api_error(err, "run", &api_err);
    }

    let script = match load_script_file(&args.script, &sandbox) {
        Ok(script) => script,
        Err(api_err) => return report_api_error(err, "run", &api_err),
    };

    let api_config = match build_api_config(
        sandbox,
        args.locale,
        args.author.as_ref(),
        args.template_mode,
        args.profile_dir.clone(),
    ) {
        Ok(cfg) => with_sandbox_worker_flags(cfg, &args.sandbox),
        Err(api_err) => return report_api_error(err, "run", &api_err),
    };
    let mut client = match open_target_client(&args.target, api_config) {
        Ok(client) => client,
        Err(api_err) => return report_api_error(err, "run", &api_err),
    };

    let run_opts = ScriptRunOptions {
        dry_run: args.dry_run,
        stop_on_error: !args.continue_on_error,
        ..ScriptRunOptions::default()
    };
    let report = match run_script(&mut client, &script, &run_opts) {
        Ok(report) => report,
        Err(api_err) => return report_api_error(err, "run", &api_err),
    };

    let has_failures = report_has_failures(&report);
    let saved_path = if !args.dry_run && !has_failures {
        match maybe_save_target(&mut client, args.save.as_deref()) {
            Ok(path) => path,
            Err(api_err) => return report_api_error(err, "run", &api_err),
        }
    } else {
        None
    };

    emit_run_result(
        out,
        err,
        args.json,
        &report,
        saved_path.as_deref(),
        has_failures,
    )
}

fn precheck_save_target(sandbox: &PathSandbox, args: &RunArgs) -> Result<(), ApiError> {
    if !args.dry_run
        && let Some(save_path) = &args.save
    {
        let _ = sandbox.resolve_write_path(save_path)?;
    }
    Ok(())
}

fn maybe_save_target(
    client: &mut rocx_api::DocxClient,
    save_path: Option<&Path>,
) -> Result<Option<std::path::PathBuf>, ApiError> {
    save_path.map(|path| client.save_as(path)).transpose()
}

fn report_has_failures(report: &ScriptRunReport) -> bool {
    report.failed > 0
        || report
            .results
            .iter()
            .any(|step| step.status == ScriptStepStatus::Failed)
}

fn emit_run_result<W: Write, E: Write>(
    out: &mut W,
    err: &mut E,
    json: bool,
    report: &ScriptRunReport,
    saved_path: Option<&Path>,
    has_failures: bool,
) -> ExitCode {
    let write_code = if json {
        write_json_line(out, err, report)
    } else {
        let line = format_run_summary(report, saved_path);
        write_output_line(out, err, &line)
    };
    if write_code != ExitCode::Success {
        return write_code;
    }
    if has_failures {
        let _ = writeln!(
            err,
            "rocx-cli run: {} of {} script step(s) failed",
            report.failed, report.total_steps
        );
        return ExitCode::DocumentOrCommand;
    }
    ExitCode::Success
}

fn format_run_summary(report: &ScriptRunReport, saved_path: Option<&Path>) -> String {
    let mode = if report.dry_run {
        "dry-run"
    } else {
        "executed"
    };
    let mut line = format!(
        "script {mode}: {total} total, {succeeded} succeeded, {failed} failed, {skipped} skipped",
        total = report.total_steps,
        succeeded = report.succeeded,
        failed = report.failed,
        skipped = report.skipped,
    );
    if let Some(path) = saved_path {
        line.push_str(&format!(" (saved to {})", path.display()));
    }
    line
}

#[cfg(test)]
mod tests {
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
        let (pkg, _) =
            OoxmlPackage::from_bytes(&disk_bytes, &ResourceLimits::DEFAULT).expect("pkg");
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
        assert_eq!(code, ExitCode::Success, "stderr: {}", String::from_utf8_lossy(&err));
        let saved_bytes = std::fs::read(&out_dotx).expect("read saved dotx");
        let (pkg, _) =
            OoxmlPackage::from_bytes(&saved_bytes, &ResourceLimits::DEFAULT).expect("load dotx");
        assert_eq!(pkg.package_kind(), PackageKind::Template);
        validate_package_invariants(&pkg).expect("valid saved dotx");
    }
}
