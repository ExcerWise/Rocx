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
mod tests {
    use std::ffi::OsString;
    use std::path::Path;

    use rocx_contracts::DuplexMode;

    use crate::platform::{
        WINDOWS_DUPLEX_ENV_VAR, WINDOWS_PRINT_ENV_VAR, WINDOWS_PRINT_PS_COMMAND,
        WINDOWS_PRINT_TO_PS_COMMAND, WINDOWS_PRINTER_ENV_VAR, WINDOWS_TRAY_ENV_VAR,
        macos_lpr_command_spec, macos_lpr_command_spec_with_options, macos_preview_command_spec,
        submit_pdf_in_dir_with, submit_pdf_with_options_in_dir_with, windows_print_command_spec,
        windows_print_command_spec_with_options,
    };
    use crate::{
        PrintError, PrintPipelineConfig, sanitize_job_title, stage_print_pdf,
        submit_pdf_to_os_print, submit_pdf_to_os_print_with_options,
    };

    #[test]
    fn sanitizes_job_title_and_stages_pdf_file() {
        assert_eq!(sanitize_job_title("Report\0\n../evil"), "Reportevil");
        assert_eq!(sanitize_job_title("...///\0\r\n   "), "document");
        assert_eq!(sanitize_job_title(""), "document");
        assert_eq!(sanitize_job_title("Q1_Summary-2026"), "Q1_Summary-2026");

        let long_title = "A".repeat(200);
        let sanitized_long = sanitize_job_title(&long_title);
        assert!(sanitized_long.len() <= 64);
        assert!(!sanitized_long.is_empty());

        let dir = std::env::temp_dir().join(format!("rust-docx-print-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path1 = stage_print_pdf(b"%PDF-1.7\n%%EOF\n", "Quarterly Report", &dir).expect("stage");
        let path2 =
            stage_print_pdf(b"%PDF-1.7\n%%EOF\n", "Quarterly Report", &dir).expect("stage 2");
        assert!(path1.exists());
        assert!(path2.exists());
        assert_ne!(path1, path2);
        assert_eq!(path1.extension().and_then(|e| e.to_str()), Some("pdf"));
        assert_eq!(path2.extension().and_then(|e| e.to_str()), Some("pdf"));
        assert_eq!(
            std::fs::read(&path1).expect("read staged pdf"),
            b"%PDF-1.7\n%%EOF\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_empty_pdf_submission_before_spawning_os_print() {
        assert!(matches!(
            submit_pdf_to_os_print(&[], "Empty"),
            Err(PrintError::PlatformPrint(_))
        ));
        assert!(matches!(
            submit_pdf_to_os_print_with_options(&[], "Empty", &PrintPipelineConfig::default()),
            Err(PrintError::PlatformPrint(_))
        ));
    }

    #[test]
    fn builds_windows_and_macos_command_specs_without_interpolating_apostrophes() {
        let win_path = Path::new(r"C:\Users\O'Connor\Temp\job.pdf");
        let win_spec = windows_print_command_spec(win_path);
        assert_eq!(win_spec.program, "powershell.exe");
        assert_eq!(
            win_spec.args,
            vec![
                OsString::from("-NoProfile"),
                OsString::from("-NonInteractive"),
                OsString::from("-Command"),
                OsString::from(WINDOWS_PRINT_PS_COMMAND),
            ]
        );
        assert!(
            win_spec
                .args
                .iter()
                .all(|arg| !arg.to_string_lossy().contains("O'Connor")
                    && !arg.to_string_lossy().contains("job.pdf")
                    && !arg.to_string_lossy().contains('\'')
                    && !arg.to_string_lossy().contains('"'))
        );
        assert_eq!(
            win_spec.env,
            vec![(WINDOWS_PRINT_ENV_VAR, win_path.as_os_str().to_owned())]
        );

        let mac_path = Path::new("/Users/O'Connor/Temp/job.pdf");
        let preview_spec = macos_preview_command_spec(mac_path);
        assert_eq!(preview_spec.program, "open");
        assert_eq!(
            preview_spec.args,
            vec![
                OsString::from("-a"),
                OsString::from("Preview"),
                mac_path.as_os_str().to_owned(),
            ]
        );
        assert!(preview_spec.env.is_empty());

        let lpr_spec = macos_lpr_command_spec(mac_path);
        assert_eq!(lpr_spec.program, "lpr");
        assert_eq!(
            lpr_spec.args,
            vec![OsString::from("--"), mac_path.as_os_str().to_owned()]
        );
        assert!(lpr_spec.env.is_empty());
    }

    #[test]
    fn printer_validation_blocks_injection_and_builds_safe_os_specs() {
        let dir = std::env::temp_dir().join(format!(
            "rust-docx-print-options-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);

        for bad_printer in [
            "; calc.exe",
            "$(whoami)",
            "-o evil",
            "bad\nprinter",
            "bad\"quote",
        ] {
            let cfg = PrintPipelineConfig {
                printer_name: Some(bad_printer.to_owned()),
                ..PrintPipelineConfig::default()
            };
            assert!(
                matches!(
                    submit_pdf_to_os_print_with_options(b"%PDF-1.7\n%%EOF\n", "Doc", &cfg),
                    Err(PrintError::PlatformPrint(_))
                ),
                "expected rejection for printer_name {bad_printer:?}"
            );
            assert!(matches!(
                submit_pdf_with_options_in_dir_with(
                    b"%PDF-1.7\n%%EOF\n",
                    "Doc",
                    &cfg,
                    &dir,
                    |_, _, _, _| panic!("must never reach dispatcher on invalid printer_name")
                ),
                Err(PrintError::PlatformPrint(_))
            ));
        }

        for bad_tray in ["; rm -rf /", "$(id)", "-P evil", "Tray'1"] {
            let cfg = PrintPipelineConfig {
                tray: Some(bad_tray.to_owned()),
                ..PrintPipelineConfig::default()
            };
            assert!(
                matches!(
                    submit_pdf_to_os_print_with_options(b"%PDF-1.7\n%%EOF\n", "Doc", &cfg),
                    Err(PrintError::PlatformPrint(_))
                ),
                "expected rejection for tray {bad_tray:?}"
            );
        }
        assert!(
            !dir.exists(),
            "validation failure must happen before staging dir creation"
        );

        let mac_path = Path::new("/tmp/rocx-job.pdf");
        let mac_spec = macos_lpr_command_spec_with_options(
            mac_path,
            Some("Office_Printer"),
            Some("Tray 2"),
            DuplexMode::LongEdge,
        );
        assert_eq!(mac_spec.program, "lpr");
        assert_eq!(
            mac_spec.args,
            vec![
                OsString::from("-P"),
                OsString::from("Office_Printer"),
                OsString::from("-o"),
                OsString::from("sides=two-sided-long-edge"),
                OsString::from("-o"),
                OsString::from("InputSlot=Tray 2"),
                OsString::from("--"),
                mac_path.as_os_str().to_owned(),
            ]
        );
        assert!(mac_spec.env.is_empty());

        let short_spec =
            macos_lpr_command_spec_with_options(mac_path, None, None, DuplexMode::ShortEdge);
        assert_eq!(
            short_spec.args,
            vec![
                OsString::from("-o"),
                OsString::from("sides=two-sided-short-edge"),
                OsString::from("--"),
                mac_path.as_os_str().to_owned(),
            ]
        );

        let win_path = Path::new(r"C:\Temp\rocx-job.pdf");
        let win_spec = windows_print_command_spec_with_options(
            win_path,
            Some("Office Printer"),
            Some("Tray 2"),
            DuplexMode::LongEdge,
        );
        assert_eq!(win_spec.program, "powershell.exe");
        assert_eq!(
            win_spec.args.last(),
            Some(&OsString::from(WINDOWS_PRINT_TO_PS_COMMAND))
        );
        assert!(win_spec.args.iter().all(|a| {
            let s = a.to_string_lossy();
            !s.contains("Office Printer") && !s.contains("rocx-job.pdf") && !s.contains("Tray 2")
        }));
        assert!(
            win_spec
                .env
                .iter()
                .any(|(k, v)| *k == WINDOWS_PRINTER_ENV_VAR && v == "Office Printer")
        );
        assert!(
            win_spec
                .env
                .iter()
                .any(|(k, v)| *k == WINDOWS_PRINT_ENV_VAR && v == win_path.as_os_str())
        );
        assert!(
            win_spec
                .env
                .iter()
                .any(|(k, v)| *k == WINDOWS_DUPLEX_ENV_VAR && v == "TwoSidedLongEdge")
        );
        assert!(
            win_spec
                .env
                .iter()
                .any(|(k, v)| *k == WINDOWS_TRAY_ENV_VAR && v == "Tray 2")
        );

        let win_default_spec = windows_print_command_spec_with_options(
            win_path,
            None,
            Some("Auto"),
            DuplexMode::ShortEdge,
        );
        assert_eq!(
            win_default_spec.args.last(),
            Some(&OsString::from(WINDOWS_PRINT_PS_COMMAND))
        );
        assert!(
            win_default_spec
                .env
                .iter()
                .any(|(k, v)| *k == WINDOWS_DUPLEX_ENV_VAR && v == "TwoSidedShortEdge")
        );
        assert!(
            win_default_spec
                .env
                .iter()
                .all(|(k, _)| *k != WINDOWS_TRAY_ENV_VAR && *k != WINDOWS_PRINTER_ENV_VAR)
        );

        // "System Default" normalizes to None while preserving tray & duplex options.
        let default_cfg = PrintPipelineConfig {
            printer_name: Some("System Default".to_owned()),
            tray: Some("Auto".to_owned()),
            duplex: DuplexMode::ShortEdge,
            ..PrintPipelineConfig::default()
        };
        let staged = submit_pdf_with_options_in_dir_with(
            b"%PDF-1.7\n%%EOF\n",
            "Normalized",
            &default_cfg,
            &dir,
            |path, printer, tray, duplex| {
                assert!(path.exists());
                assert_eq!(printer, None);
                assert_eq!(tray, Some("Auto"));
                assert_eq!(duplex, DuplexMode::ShortEdge);
                Ok(())
            },
        )
        .expect("normalized options");
        assert!(staged.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleans_up_staged_pdf_on_dispatch_failure_and_retains_on_success() {
        let dir = std::env::temp_dir().join(format!(
            "rust-docx-print-dispatch-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);

        let err = submit_pdf_in_dir_with(b"%PDF-1.7\n%%EOF\n", "Failed Job", &dir, |path| {
            assert!(path.exists());
            Err(PrintError::PlatformPrint("simulated print failure".into()))
        })
        .expect_err("dispatch failure must propagate");
        assert!(matches!(err, PrintError::PlatformPrint(_)));
        let remaining: Vec<_> = std::fs::read_dir(&dir)
            .expect("read staging dir")
            .collect::<Result<Vec<_>, _>>()
            .expect("dir entries");
        assert!(
            remaining.is_empty(),
            "failed dispatch must clean up staged PDF, found: {remaining:?}"
        );

        let ok_path = submit_pdf_in_dir_with(b"%PDF-1.7\n%%EOF\n", "Success Job", &dir, |path| {
            assert!(path.exists());
            Ok(())
        })
        .expect("dispatch success");
        assert!(
            ok_path.exists(),
            "successful dispatch must retain staged PDF for async spooler"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
