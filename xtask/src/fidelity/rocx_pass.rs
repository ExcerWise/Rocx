use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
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

/// Parameters for invoking `rocx-cli` during a roundtrip or parity step.
pub struct RocxPassRequest<'a> {
    pub rocx_cli: &'a Path,
    pub input: &'a Path,
    pub ext: &'a str,
    pub mode: TestMode,
    pub work_dir: &'a Path,
    pub log_dir: &'a Path,
    pub timeout: Duration,
}

/// Executes the Rocx pass (`noop`, `dirty`, or `parity`) for `req`.
pub fn execute_rocx_pass(req: &RocxPassRequest<'_>) -> RocxPassOutcome {
    if let Err(err) = fs::create_dir_all(req.work_dir) {
        return RocxPassOutcome::Failed(format!("create rocx work dir: {err}"));
    }

    match req.mode {
        TestMode::Noop => run_noop_convert(req),
        TestMode::Dirty => run_dirty_script(req),
        TestMode::Parity => run_pdf_export(req),
    }
}

fn run_noop_convert(req: &RocxPassRequest<'_>) -> RocxPassOutcome {
    if req.ext == "doc" {
        return RocxPassOutcome::Skipped(
            ".doc is import-only; noop roundtrip not supported".to_owned(),
        );
    }

    let out_file = req.work_dir.join(format!("roundtrip.{}", req.ext));
    let abs_in = absolutize(req.input);
    let abs_out = absolutize(&out_file);

    let mut cmd = Command::new(req.rocx_cli);
    cmd.env("ROCX_LOG_DIR", absolutize(req.log_dir))
        .arg("convert")
        .arg(&abs_in)
        .arg(&abs_out)
        .arg("--from")
        .arg(req.ext)
        .arg("--to")
        .arg(req.ext);
    if req.ext == "dotx" {
        cmd.arg("--template-mode").arg("edit");
    }
    cmd.arg("--json");
    attach_confinement(&mut cmd, &abs_in, &abs_out, None);

    match run_with_timeout(&mut cmd, req.timeout) {
        Ok(out) if out.exit_code == 0 && abs_out.is_file() => RocxPassOutcome::Produced(abs_out),
        Ok(out) => RocxPassOutcome::Failed(format!(
            "rocx-cli convert failed (exit {}): {}",
            out.exit_code,
            first_non_empty(&out.stderr, &out.stdout)
        )),
        Err(err) => RocxPassOutcome::Failed(format!("rocx-cli convert error: {err}")),
    }
}

fn run_dirty_script(req: &RocxPassRequest<'_>) -> RocxPassOutcome {
    if !matches!(req.ext, "docx" | "dotx") {
        return RocxPassOutcome::Skipped(format!(
            "dirty script roundtrip only supports .docx/.dotx (got .{})",
            req.ext
        ));
    }

    let script_path = absolutize(&req.work_dir.join("dirty_noop.json"));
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

    let out_file = absolutize(&req.work_dir.join(format!("dirty_roundtrip.{}", req.ext)));
    let abs_in = absolutize(req.input);

    let mut cmd = Command::new(req.rocx_cli);
    cmd.env("ROCX_LOG_DIR", absolutize(req.log_dir))
        .arg("run")
        .arg("--script")
        .arg(&script_path);
    if req.ext == "dotx" {
        cmd.arg("--template-mode").arg("edit");
    }
    cmd.arg(&abs_in)
        .arg("--save")
        .arg(&out_file)
        .arg("--json");
    attach_confinement(&mut cmd, &abs_in, &out_file, Some(&script_path));

    match run_with_timeout(&mut cmd, req.timeout) {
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

fn pdf_export_args(req: &RocxPassRequest<'_>, abs_in: &Path, out_pdf: &Path) -> Vec<OsString> {
    let mut args = vec![
        OsString::from("convert"),
        abs_in.as_os_str().to_os_string(),
        out_pdf.as_os_str().to_os_string(),
    ];
    // `.doc` fixtures include `.docx`/`.rtf` files saved with a `.doc` extension; let
    // `rocx-cli convert` auto-detect format from magic bytes rather than forcing CFB `.doc`.
    if req.ext != "doc" {
        args.push(OsString::from("--from"));
        args.push(OsString::from(req.ext));
    }
    args.extend([
        OsString::from("--to"),
        OsString::from("pdf"),
        OsString::from("--markup-mode"),
        OsString::from("all"),
        OsString::from("--default-paper"),
        OsString::from(host_default_paper()),
    ]);
    if req.ext == "dotx" {
        args.push(OsString::from("--template-mode"));
        args.push(OsString::from("edit"));
    }
    args.push(OsString::from("--json"));
    args
}

fn run_pdf_export(req: &RocxPassRequest<'_>) -> RocxPassOutcome {
    let out_pdf = absolutize(&req.work_dir.join("rocx_parity.pdf"));
    let abs_in = absolutize(req.input);

    let mut cmd = Command::new(req.rocx_cli);
    cmd.env("ROCX_LOG_DIR", absolutize(req.log_dir))
        .args(pdf_export_args(req, &abs_in, &out_pdf));
    attach_confinement(&mut cmd, &abs_in, &out_pdf, None);

    match run_with_timeout(&mut cmd, req.timeout) {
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

fn host_default_paper() -> &'static str {
    static PAPER: OnceLock<&'static str> = OnceLock::new();
    PAPER.get_or_init(detect_host_default_paper)
}

fn detect_host_default_paper() -> &'static str {
    if cfg!(windows) {
        if let Ok(out) = Command::new("reg")
            .args([
                "query",
                r"HKCU\Control Panel\International",
                "/v",
                "iMeasure",
            ])
            .output()
            && out.status.success()
            && let Some(paper) = parse_windows_imeasure(&String::from_utf8_lossy(&out.stdout))
        {
            return paper;
        }
        return "letter";
    }
    let locale = env::var("LC_PAPER")
        .ok()
        .filter(|v| !v.is_empty())
        .or_else(|| env::var("LC_MEASUREMENT").ok().filter(|v| !v.is_empty()))
        .or_else(|| env::var("LANG").ok())
        .unwrap_or_default();
    paper_from_unix_locale(&locale)
}

fn parse_windows_imeasure(stdout: &str) -> Option<&'static str> {
    for line in stdout.lines() {
        if line.contains("iMeasure") {
            let val = line.split_whitespace().last()?;
            return match val {
                "0" => Some("a4"),
                "1" => Some("letter"),
                _ => None,
            };
        }
    }
    None
}

fn paper_from_unix_locale(locale: &str) -> &'static str {
    let lower = locale.trim().to_ascii_lowercase();
    if lower.starts_with("en_us") || lower.starts_with("en_ca") {
        "letter"
    } else {
        "a4"
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use super::super::args::TestMode;
    use super::{RocxPassRequest, paper_from_unix_locale, parse_windows_imeasure, pdf_export_args};

    fn dummy_req<'a>(ext: &'a str) -> RocxPassRequest<'a> {
        RocxPassRequest {
            rocx_cli: Path::new("rocx-cli"),
            input: Path::new("in.bin"),
            ext,
            mode: TestMode::Parity,
            work_dir: Path::new("work"),
            log_dir: Path::new("logs"),
            timeout: Duration::from_secs(30),
        }
    }

    #[test]
    fn pdf_export_args_omits_from_for_doc_and_keeps_for_docx_and_dotx() {
        let to_strings = |ext: &str| -> Vec<String> {
            pdf_export_args(&dummy_req(ext), Path::new("in.bin"), Path::new("out.pdf"))
                .into_iter()
                .map(|s| s.to_string_lossy().into_owned())
                .collect()
        };

        let doc_args = to_strings("doc");
        assert!(!doc_args.iter().any(|a| a == "--from"));
        assert!(!doc_args.iter().any(|a| a == "--template-mode"));

        let docx_args = to_strings("docx");
        let idx = docx_args.iter().position(|a| a == "--from").unwrap();
        assert_eq!(docx_args[idx + 1], "docx");
        assert!(!docx_args.iter().any(|a| a == "--template-mode"));

        let dotx_args = to_strings("dotx");
        let f_idx = dotx_args.iter().position(|a| a == "--from").unwrap();
        assert_eq!(dotx_args[f_idx + 1], "dotx");
        let t_idx = dotx_args.iter().position(|a| a == "--template-mode").unwrap();
        assert_eq!(dotx_args[t_idx + 1], "edit");
    }

    #[test]
    fn windows_imeasure_maps_metric_to_a4_and_imperial_to_letter() {
        let metric = "\r\nHKEY_CURRENT_USER\\Control Panel\\International\r\n    iMeasure    REG_SZ    0\r\n";
        let imperial = "\r\nHKEY_CURRENT_USER\\Control Panel\\International\r\n    iMeasure    REG_SZ    1\r\n";
        assert_eq!(parse_windows_imeasure(metric), Some("a4"));
        assert_eq!(parse_windows_imeasure(imperial), Some("letter"));
        assert_eq!(parse_windows_imeasure("unrelated output"), None);
    }

    #[test]
    fn unix_locale_maps_us_ca_to_letter_and_others_to_a4() {
        assert_eq!(paper_from_unix_locale("en_US.UTF-8"), "letter");
        assert_eq!(paper_from_unix_locale("en_CA"), "letter");
        assert_eq!(paper_from_unix_locale("de_DE.UTF-8"), "a4");
        assert_eq!(paper_from_unix_locale(""), "a4");
    }
}
