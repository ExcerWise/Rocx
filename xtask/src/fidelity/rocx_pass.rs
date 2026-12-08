use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::Deserialize;

use super::args::TestMode;
use super::engines::run_with_timeout;

/// Result of running `rocx-cli` for a roundtrip or parity step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RocxPassOutcome {
    Produced(PathBuf),
    Skipped(String),
    Failed(String),
}

/// Locates the `rocx-cli` executable from `--rocx-cli` or `target/{release,debug}`.
pub fn locate_rocx_cli(explicit: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(path) = explicit {
        if path.is_file() {
            return Ok(path.to_path_buf());
        }
        return Err(format!("--rocx-cli binary not found: {}", path.display()));
    }

    let exe = if cfg!(windows) {
        "rocx-cli.exe"
    } else {
        "rocx-cli"
    };
    let release = PathBuf::from("target").join("release").join(exe);
    if release.is_file() {
        return check_sandbox_worker(release);
    }
    let debug = PathBuf::from("target").join("debug").join(exe);
    if debug.is_file() {
        return check_sandbox_worker(debug);
    }

    Err(format!(
        "`{exe}` not found in target/release or target/debug; build it first with `cargo build --release -p rocx-cli -p rocx-sandbox-worker`"
    ))
}

fn check_sandbox_worker(cli_path: PathBuf) -> Result<PathBuf, String> {
    let worker_name = if cfg!(windows) {
        "rocx-sandbox-worker.exe"
    } else {
        "rocx-sandbox-worker"
    };
    if let Some(dir) = cli_path.parent()
        && !dir.join(worker_name).is_file()
    {
        return Err(format!(
            "`{worker_name}` not found next to `{}`; build both with `cargo build --release -p rocx-cli -p rocx-sandbox-worker`",
            cli_path.display()
        ));
    }
    Ok(cli_path)
}

/// Executes the Rocx pass (`noop`, `dirty`, or `parity`) for `input`.
pub fn execute_rocx_pass(
    rocx_cli: &Path,
    input: &Path,
    ext: &str,
    mode: TestMode,
    work_dir: &Path,
    timeout: Duration,
) -> RocxPassOutcome {
    if let Err(err) = fs::create_dir_all(work_dir) {
        return RocxPassOutcome::Failed(format!("create rocx work dir: {err}"));
    }

    match mode {
        TestMode::Noop => run_noop_convert(rocx_cli, input, ext, work_dir, timeout),
        TestMode::Dirty => run_dirty_script(rocx_cli, input, ext, work_dir, timeout),
        TestMode::Parity => run_pdf_export(rocx_cli, input, ext, work_dir, timeout),
    }
}

fn run_noop_convert(
    rocx_cli: &Path,
    input: &Path,
    ext: &str,
    work_dir: &Path,
    timeout: Duration,
) -> RocxPassOutcome {
    let out_file = work_dir.join(format!("roundtrip.{ext}"));
    let abs_in = absolutize(input);
    let abs_out = absolutize(&out_file);

    let mut cmd = Command::new(rocx_cli);
    cmd.arg("convert")
        .arg(&abs_in)
        .arg(&abs_out)
        .arg("--from")
        .arg(ext)
        .arg("--to")
        .arg(ext)
        .arg("--json");
    attach_confinement(&mut cmd, &abs_in, &abs_out, None);

    match run_with_timeout(&mut cmd, timeout) {
        Ok(out) if out.exit_code == 0 && abs_out.is_file() => RocxPassOutcome::Produced(abs_out),
        Ok(out) => RocxPassOutcome::Failed(format!(
            "rocx-cli convert failed (exit {}): {}",
            out.exit_code,
            first_non_empty(&out.stderr, &out.stdout)
        )),
        Err(err) => RocxPassOutcome::Failed(format!("rocx-cli convert error: {err}")),
    }
}

fn run_dirty_script(
    rocx_cli: &Path,
    input: &Path,
    ext: &str,
    work_dir: &Path,
    timeout: Duration,
) -> RocxPassOutcome {
    if ext != "docx" {
        return RocxPassOutcome::Skipped(format!(
            "dirty script roundtrip only supports .docx (got .{ext})"
        ));
    }

    let script_path = absolutize(&work_dir.join("dirty_noop.json"));
    let script_json = r#"{
  "version": 1,
  "steps": [
    { "id": "ins", "command": "edit.insertText", "params": { "text": "X" } },
    { "id": "undo", "command": "edit.undo", "params": {} }
  ]
}
"#;
    if let Err(err) = fs::write(&script_path, script_json) {
        return RocxPassOutcome::Failed(format!("write dirty script: {err}"));
    }

    let out_file = absolutize(&work_dir.join("dirty_roundtrip.docx"));
    let abs_in = absolutize(input);

    let mut cmd = Command::new(rocx_cli);
    cmd.arg("run")
        .arg("--script")
        .arg(&script_path)
        .arg(&abs_in)
        .arg("--save")
        .arg(&out_file)
        .arg("--json");
    attach_confinement(&mut cmd, &abs_in, &out_file, Some(&script_path));

    match run_with_timeout(&mut cmd, timeout) {
        Ok(out) if out.exit_code == 0 && out_file.is_file() => RocxPassOutcome::Produced(out_file),
        Ok(out) => {
            if let Some(skip_reason) = classify_dirty_rejection_stdout(&out.stdout) {
                return RocxPassOutcome::Skipped(skip_reason);
            }
            RocxPassOutcome::Failed(format!(
                "rocx-cli run failed (exit {}): {}",
                out.exit_code,
                first_non_empty(&out.stderr, &out.stdout)
            ))
        }
        Err(err) => RocxPassOutcome::Failed(format!("rocx-cli run error: {err}")),
    }
}

#[derive(Deserialize)]
struct ScriptStepProbe {
    #[serde(rename = "errorCode")]
    error_code: Option<String>,
    #[serde(rename = "reasonKey")]
    reason_key: Option<String>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct ScriptRunProbe {
    results: Vec<ScriptStepProbe>,
}

/// Returns `Some(reason)` when `rocx-cli run` rejected the dirty edit due to document state
/// (protected/read-only document, locked content control, tracked-changes-only mode, or no editable target).
pub fn classify_dirty_rejection_stdout(stdout: &str) -> Option<String> {
    let json_line = stdout.lines().rev().find(|l| !l.trim().is_empty())?;
    let report = serde_json::from_str::<ScriptRunProbe>(json_line).ok()?;
    let step = report.results.first()?;
    if step.error_code.as_deref() != Some("Rejected") {
        return None;
    }
    let reason_key = step.reason_key.as_deref().unwrap_or("");
    let err_msg = step.error.as_deref().unwrap_or("");
    let skippable = matches!(
        reason_key,
        "disabledReason.contentLocked"
            | "disabledReason.viewing"
            | "disabledReason.trackedOnly"
    ) || err_msg.contains("target node not found");
    if skippable {
        let detail = if !err_msg.is_empty() {
            err_msg
        } else {
            reason_key
        };
        Some(format!("dirty edit blocked by document state: {detail}"))
    } else {
        None
    }
}

fn run_pdf_export(
    rocx_cli: &Path,
    input: &Path,
    ext: &str,
    work_dir: &Path,
    timeout: Duration,
) -> RocxPassOutcome {
    let out_pdf = absolutize(&work_dir.join("rocx_parity.pdf"));
    let abs_in = absolutize(input);

    let mut cmd = Command::new(rocx_cli);
    cmd.arg("convert")
        .arg(&abs_in)
        .arg(&out_pdf)
        .arg("--from")
        .arg(ext)
        .arg("--to")
        .arg("pdf")
        .arg("--json");
    attach_confinement(&mut cmd, &abs_in, &out_pdf, None);

    match run_with_timeout(&mut cmd, timeout) {
        Ok(out) if out.exit_code == 0 && out_pdf.is_file() => RocxPassOutcome::Produced(out_pdf),
        Ok(out) => RocxPassOutcome::Failed(format!(
            "rocx-cli pdf export failed (exit {}): {}",
            out.exit_code,
            first_non_empty(&out.stderr, &out.stdout)
        )),
        Err(err) => RocxPassOutcome::Failed(format!("rocx-cli pdf export error: {err}")),
    }
}

fn attach_confinement(
    cmd: &mut Command,
    input: &Path,
    output: &Path,
    script: Option<&Path>,
) {
    if let Some(in_dir) = input.parent() {
        cmd.arg("--automation-read-root").arg(in_dir);
    }
    if let Some(script_dir) = script.and_then(Path::parent) {
        cmd.arg("--automation-read-root").arg(script_dir);
    }
    if let Some(out_dir) = output.parent() {
        cmd.arg("--automation-write-root").arg(out_dir);
    }
    cmd.arg("--automation-confined");
}

fn first_non_empty<'a>(primary: &'a str, fallback: &'a str) -> &'a str {
    if !primary.trim().is_empty() {
        primary.trim()
    } else {
        fallback.trim()
    }
}

fn absolutize(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    env::current_dir()
        .map(|cwd| cwd.join(path))
        .unwrap_or_else(|_| path.to_path_buf())
}
