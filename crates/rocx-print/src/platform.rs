use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_contracts::DuplexMode;

use crate::printer::{SYSTEM_DEFAULT_PRINTER_NAME, validate_printer_identifier};
use crate::{PrintError, PrintPipelineConfig};

const MAX_TITLE_BYTES: usize = 64;
const MAX_STAGE_RETRIES: usize = 16;
const WINDOWS_PRINT_ENV_VAR: &str = "RUST_DOCX_PRINT_PDF";
const WINDOWS_PRINTER_ENV_VAR: &str = "RUST_DOCX_PRINTER";
const WINDOWS_DUPLEX_ENV_VAR: &str = "RUST_DOCX_PRINT_DUPLEX";
const WINDOWS_TRAY_ENV_VAR: &str = "RUST_DOCX_PRINT_TRAY";
const WINDOWS_PRINT_PS_COMMAND: &str = concat!(
    "$dup = $env:RUST_DOCX_PRINT_DUPLEX; $prev = $null; $changed = $false; $t = $null; ",
    "try { ",
    "if ($dup) { ",
    "$t = (Get-Printer | Where-Object Default | Select-Object -First 1).Name; ",
    "if ($t) { $prev = (Get-PrintConfiguration -PrinterName $t -ErrorAction Stop).DuplexingMode; ",
    "if ($prev -ne $dup) { Set-PrintConfiguration -PrinterName $t -DuplexingMode $dup -ErrorAction SilentlyContinue; $changed = $true } } ",
    "} ",
    "Start-Process -FilePath $env:RUST_DOCX_PRINT_PDF -Verb Print ",
    "} finally { if ($changed -and $t -and $prev) { Set-PrintConfiguration -PrinterName $t -DuplexingMode $prev -ErrorAction SilentlyContinue } }"
);
const WINDOWS_PRINT_TO_PS_COMMAND: &str = concat!(
    "$p = $env:RUST_DOCX_PRINTER; $dup = $env:RUST_DOCX_PRINT_DUPLEX; $prev = $null; $changed = $false; ",
    "try { ",
    "if ($dup -and $p) { ",
    "$prev = (Get-PrintConfiguration -PrinterName $p -ErrorAction Stop).DuplexingMode; ",
    "if ($prev -ne $dup) { Set-PrintConfiguration -PrinterName $p -DuplexingMode $dup -ErrorAction SilentlyContinue; $changed = $true } ",
    "} ",
    "Start-Process -FilePath $env:RUST_DOCX_PRINT_PDF -Verb PrintTo -ArgumentList ('\"' + $p + '\"') ",
    "} finally { if ($changed -and $p -and $prev) { Set-PrintConfiguration -PrinterName $p -DuplexingMode $prev -ErrorAction SilentlyContinue } }"
);

static NEXT_PRINT_JOB_SEQ: AtomicU64 = AtomicU64::new(1);

/// Sanitizes an arbitrary document/job title into a bounded filename-safe ASCII/Unicode stem.
///
/// Keeps only alphanumeric characters, `' '`, `'-'`, and `'_'`, drops control characters,
/// slashes, and dots (`..`), clamps length to at most `64` UTF-8 bytes, and falls back to
/// `"document"` when empty.
#[must_use]
pub fn sanitize_job_title(title: &str) -> String {
    let mut out = String::with_capacity(MAX_TITLE_BYTES);
    let mut pending_space = false;

    for ch in title.chars() {
        if ch == ' ' {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if !(ch.is_alphanumeric() || matches!(ch, '-' | '_')) {
            continue;
        }
        let space_bytes = usize::from(pending_space);
        if out.len() + space_bytes + ch.len_utf8() > MAX_TITLE_BYTES {
            break;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(ch);
    }

    if out.is_empty() {
        "document".to_owned()
    } else {
        out
    }
}

/// Stages `pdf_bytes` into a new uniquely named `.pdf` file inside `dir`.
///
/// Creates `dir` if missing, uses `OpenOptions::create_new(true)` with PID + monotonic atomic
/// sequence numbering so concurrent print jobs never collide or overwrite, flushes to disk,
/// and returns the staged `.pdf` path.
pub fn stage_print_pdf(
    pdf_bytes: &[u8],
    job_title: &str,
    dir: &Path,
) -> Result<PathBuf, PrintError> {
    fs::create_dir_all(dir)
        .map_err(|err| PrintError::PlatformPrint(format!("create staging dir: {err}")))?;

    let safe_title = sanitize_job_title(job_title);
    let pid = std::process::id();

    for _ in 0..MAX_STAGE_RETRIES {
        let seq = NEXT_PRINT_JOB_SEQ.fetch_add(1, Ordering::Relaxed);
        let filename = format!("docx-print-{safe_title}-{pid}-{seq}.pdf");
        let path = dir.join(filename);

        let mut options = OpenOptions::new();
        options.write(true).create_new(true);

        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }

        let mut file = match options.open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(PrintError::PlatformPrint(format!(
                    "create staged PDF file: {err}"
                )));
            }
        };

        if let Err(err) = file.write_all(pdf_bytes).and_then(|()| file.flush()) {
            drop(file);
            let _ = fs::remove_file(&path);
            return Err(PrintError::PlatformPrint(format!(
                "write staged PDF file: {err}"
            )));
        }

        return Ok(path);
    }

    Err(PrintError::PlatformPrint(
        "failed to allocate unique staged PDF filename".to_owned(),
    ))
}

/// Stages `pdf_bytes` into the OS temp print directory and invokes the native print handoff.
///
/// On Windows, invokes PowerShell `Start-Process -FilePath $env:RUST_DOCX_PRINT_PDF -Verb Print`
/// without shell string interpolation. On macOS, opens `Preview` (falling back to `lpr`).
/// Removes the staged temporary PDF file if command spawning or execution fails, and retains
/// it on success so the asynchronous OS spooler or viewer can read it.
pub fn submit_pdf_to_os_print(pdf_bytes: &[u8], job_title: &str) -> Result<PathBuf, PrintError> {
    let stage_dir = std::env::temp_dir().join("rust-docx-print");
    submit_pdf_in_dir_with(pdf_bytes, job_title, &stage_dir, dispatch_os_print)
}

/// Validates `cfg.printer_name` and `cfg.tray` before staging `pdf_bytes`, then invokes the
/// native OS print spooler with hardware options (`printer_name`, `tray`, `duplex`).
pub fn submit_pdf_to_os_print_with_options(
    pdf_bytes: &[u8],
    job_title: &str,
    cfg: &PrintPipelineConfig,
) -> Result<PathBuf, PrintError> {
    let stage_dir = std::env::temp_dir().join("rust-docx-print");
    submit_pdf_with_options_in_dir_with(
        pdf_bytes,
        job_title,
        cfg,
        &stage_dir,
        dispatch_os_print_with_options,
    )
}

fn normalize_validated_options(
    cfg: &PrintPipelineConfig,
) -> Result<(Option<String>, Option<String>), PrintError> {
    let printer_name = match cfg.printer_name.as_deref() {
        Some(raw) => {
            let valid = validate_printer_identifier(raw, "printer_name")?;
            if valid == SYSTEM_DEFAULT_PRINTER_NAME {
                None
            } else {
                Some(valid)
            }
        }
        None => None,
    };
    let tray = match cfg.tray.as_deref() {
        Some(raw) => Some(validate_printer_identifier(raw, "tray")?),
        None => None,
    };
    Ok((printer_name, tray))
}

fn submit_pdf_in_dir_with<F>(
    pdf_bytes: &[u8],
    job_title: &str,
    stage_dir: &Path,
    dispatcher: F,
) -> Result<PathBuf, PrintError>
where
    F: FnOnce(&Path) -> Result<(), PrintError>,
{
    if pdf_bytes.is_empty() {
        return Err(PrintError::PlatformPrint(
            "cannot submit an empty PDF to OS print".to_owned(),
        ));
    }

    let staged_path = stage_print_pdf(pdf_bytes, job_title, stage_dir)?;
    if let Err(err) = dispatcher(&staged_path) {
        let _ = fs::remove_file(&staged_path);
        return Err(err);
    }

    Ok(staged_path)
}

fn submit_pdf_with_options_in_dir_with<F>(
    pdf_bytes: &[u8],
    job_title: &str,
    cfg: &PrintPipelineConfig,
    stage_dir: &Path,
    dispatcher: F,
) -> Result<PathBuf, PrintError>
where
    F: FnOnce(&Path, Option<&str>, Option<&str>, DuplexMode) -> Result<(), PrintError>,
{
    if pdf_bytes.is_empty() {
        return Err(PrintError::PlatformPrint(
            "cannot submit an empty PDF to OS print".to_owned(),
        ));
    }

    let (printer_name, tray) = normalize_validated_options(cfg)?;
    let staged_path = stage_print_pdf(pdf_bytes, job_title, stage_dir)?;
    if let Err(err) = dispatcher(
        &staged_path,
        printer_name.as_deref(),
        tray.as_deref(),
        cfg.duplex,
    ) {
        let _ = fs::remove_file(&staged_path);
        return Err(err);
    }

    Ok(staged_path)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PrintCommandSpec {
    program: &'static str,
    args: Vec<OsString>,
    env: Vec<(&'static str, OsString)>,
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn windows_print_command_spec(path: &Path) -> PrintCommandSpec {
    windows_print_command_spec_with_options(path, None, None, DuplexMode::Simplex)
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn windows_duplex_env_value(duplex: DuplexMode) -> Option<&'static str> {
    match duplex {
        DuplexMode::Simplex => None,
        DuplexMode::LongEdge => Some("TwoSidedLongEdge"),
        DuplexMode::ShortEdge => Some("TwoSidedShortEdge"),
    }
}

#[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
fn windows_print_command_spec_with_options(
    path: &Path,
    printer_name: Option<&str>,
    tray: Option<&str>,
    duplex: DuplexMode,
) -> PrintCommandSpec {
    let mut env = vec![(WINDOWS_PRINT_ENV_VAR, path.as_os_str().to_owned())];
    if let Some(duplex_val) = windows_duplex_env_value(duplex) {
        env.push((WINDOWS_DUPLEX_ENV_VAR, OsString::from(duplex_val)));
    }
    if let Some(tray_id) = tray.filter(|t| !t.eq_ignore_ascii_case("Auto")) {
        env.push((WINDOWS_TRAY_ENV_VAR, OsString::from(tray_id)));
    }
    let command = match printer_name {
        Some(printer) => {
            env.push((WINDOWS_PRINTER_ENV_VAR, OsString::from(printer)));
            WINDOWS_PRINT_TO_PS_COMMAND
        }
        None => WINDOWS_PRINT_PS_COMMAND,
    };

    PrintCommandSpec {
        program: "powershell.exe",
        args: vec![
            OsString::from("-NoProfile"),
            OsString::from("-NonInteractive"),
            OsString::from("-Command"),
            OsString::from(command),
        ],
        env,
    }
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn macos_preview_command_spec(path: &Path) -> PrintCommandSpec {
    PrintCommandSpec {
        program: "open",
        args: vec![
            OsString::from("-a"),
            OsString::from("Preview"),
            path.as_os_str().to_owned(),
        ],
        env: Vec::new(),
    }
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn macos_lpr_command_spec(path: &Path) -> PrintCommandSpec {
    PrintCommandSpec {
        program: "lpr",
        args: vec![OsString::from("--"), path.as_os_str().to_owned()],
        env: Vec::new(),
    }
}

#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
fn macos_lpr_command_spec_with_options(
    path: &Path,
    printer_name: Option<&str>,
    tray: Option<&str>,
    duplex: DuplexMode,
) -> PrintCommandSpec {
    let mut args = Vec::new();
    if let Some(printer) = printer_name {
        args.push(OsString::from("-P"));
        args.push(OsString::from(printer));
    }
    let sides = match duplex {
        DuplexMode::Simplex => "sides=one-sided",
        DuplexMode::LongEdge => "sides=two-sided-long-edge",
        DuplexMode::ShortEdge => "sides=two-sided-short-edge",
    };
    args.push(OsString::from("-o"));
    args.push(OsString::from(sides));
    if let Some(tray_id) = tray {
        args.push(OsString::from("-o"));
        args.push(OsString::from(format!("InputSlot={tray_id}")));
    }
    args.push(OsString::from("--"));
    args.push(path.as_os_str().to_owned());

    PrintCommandSpec {
        program: "lpr",
        args,
        env: Vec::new(),
    }
}

#[cfg_attr(not(any(target_os = "windows", target_os = "macos")), allow(dead_code))]
fn run_command_spec(spec: &PrintCommandSpec) -> std::io::Result<Output> {
    let mut cmd = Command::new(spec.program);
    cmd.args(&spec.args);
    for (key, val) in &spec.env {
        cmd.env(key, val);
    }
    cmd.output()
}

#[cfg(target_os = "windows")]
fn dispatch_os_print(path: &Path) -> Result<(), PrintError> {
    dispatch_windows_spec(&windows_print_command_spec(path))
}

#[cfg(target_os = "windows")]
fn dispatch_os_print_with_options(
    path: &Path,
    printer_name: Option<&str>,
    tray: Option<&str>,
    duplex: DuplexMode,
) -> Result<(), PrintError> {
    dispatch_windows_spec(&windows_print_command_spec_with_options(
        path,
        printer_name,
        tray,
        duplex,
    ))
}

#[cfg(target_os = "windows")]
fn dispatch_windows_spec(spec: &PrintCommandSpec) -> Result<(), PrintError> {
    let output = run_command_spec(spec).map_err(|err| {
        PrintError::PlatformPrint(format!("failed to spawn Windows print command: {err}"))
    })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let detail = if stderr.is_empty() {
            "print verb returned non-zero exit status"
        } else {
            &stderr
        };
        return Err(PrintError::PlatformPrint(format!(
            "Windows print command failed ({}): {detail}",
            output.status
        )));
    }

    Ok(())
}

#[cfg(target_os = "macos")]
fn dispatch_os_print(path: &Path) -> Result<(), PrintError> {
    let preview_spec = macos_preview_command_spec(path);
    if let Ok(output) = run_command_spec(&preview_spec)
        && output.status.success()
    {
        return Ok(());
    }

    run_macos_lpr_spec(&macos_lpr_command_spec(path))
}

#[cfg(target_os = "macos")]
fn dispatch_os_print_with_options(
    path: &Path,
    printer_name: Option<&str>,
    tray: Option<&str>,
    duplex: DuplexMode,
) -> Result<(), PrintError> {
    if printer_name.is_none() && tray.is_none() && duplex == DuplexMode::Simplex {
        return dispatch_os_print(path);
    }
    let spec = macos_lpr_command_spec_with_options(path, printer_name, tray, duplex);
    run_macos_lpr_spec(&spec)
}

#[cfg(target_os = "macos")]
fn run_macos_lpr_spec(spec: &PrintCommandSpec) -> Result<(), PrintError> {
    let lpr = run_command_spec(spec)
        .map_err(|err| PrintError::PlatformPrint(format!("failed to invoke macOS print: {err}")))?;

    if !lpr.status.success() {
        let stderr = String::from_utf8_lossy(&lpr.stderr).trim().to_owned();
        let detail = if stderr.is_empty() {
            "no viewer or printer configured"
        } else {
            &stderr
        };
        return Err(PrintError::PlatformPrint(format!(
            "macOS print handoff failed ({}): {detail}",
            lpr.status
        )));
    }

    Ok(())
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn dispatch_os_print(path: &Path) -> Result<(), PrintError> {
    let _ = path;
    Err(PrintError::PlatformPrint(
        "native OS print handoff is only supported on Windows and macOS".to_owned(),
    ))
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn dispatch_os_print_with_options(
    path: &Path,
    printer_name: Option<&str>,
    tray: Option<&str>,
    duplex: DuplexMode,
) -> Result<(), PrintError> {
    let _ = (path, printer_name, tray, duplex);
    Err(PrintError::PlatformPrint(
        "native OS print handoff is only supported on Windows and macOS".to_owned(),
    ))
}

#[cfg(test)]
mod tests;
