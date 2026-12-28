use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// External reference engine supported by the fidelity harnesses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EngineKind {
    Word,
    LibreOffice,
    EuroOffice,
}

impl EngineKind {
    /// Stable lowercase identifier used in reports and baseline keys.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Word => "word",
            Self::LibreOffice => "libreoffice",
            Self::EuroOffice => "eurooffice",
        }
    }

    /// Parses an engine name from CLI flags.
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "word" | "msword" => Ok(Self::Word),
            "libreoffice" | "lo" | "soffice" => Ok(Self::LibreOffice),
            "eurooffice" | "euro-office" | "eo" | "x2t" => Ok(Self::EuroOffice),
            other => Err(format!(
                "unknown engine `{other}`; expected one of: word, libreoffice, eurooffice"
            )),
        }
    }
}

/// Result of detecting a reference engine on the current host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineAvailability {
    Available(EngineHandle),
    Unavailable(String),
}

/// Resolved executable / adapter handle for an available reference engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineHandle {
    pub kind: EngineKind,
    pub binary_path: PathBuf,
    pub label: String,
}

/// Captured subprocess execution output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Error returned when invoking an external engine or helper process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    SpawnFailed(String),
    TimedOut(u64),
    CommandFailed {
        exit_code: i32,
        stderr: String,
        stdout: String,
    },
    OutputMissing(String),
}

impl std::fmt::Display for EngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SpawnFailed(msg) => write!(f, "spawn failed: {msg}"),
            Self::TimedOut(secs) => write!(f, "timed out after {secs}s"),
            Self::CommandFailed {
                exit_code,
                stderr,
                stdout,
            } => {
                let detail = if stderr.trim().is_empty() {
                    stdout.trim()
                } else {
                    stderr.trim()
                };
                write!(f, "exited with {exit_code}: {detail}")
            }
            Self::OutputMissing(msg) => write!(f, "missing output: {msg}"),
        }
    }
}

/// Startup message emitted by `WordExporter --serve`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct WordStartup {
    pub ready: bool,
    pub word_pid: Option<u32>,
    pub error: Option<String>,
}

/// Export response emitted by `WordExporter --serve`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct WordExportResponse {
    pub ok: bool,
    pub error: Option<String>,
    pub word_pid: Option<u32>,
}

#[derive(Debug, Serialize)]
struct WordExportRequest<'a> {
    input: &'a str,
    output: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    allow_recycle: Option<bool>,
}

/// Serializes an NDJSON export request line for `WordExporter --serve`.
pub fn format_word_request_json(input: &Path, output: &Path) -> Result<String, EngineError> {
    format_word_request_json_with_recycle(input, output, true)
}

/// Serializes an NDJSON export request line with an explicit `allow_recycle` policy.
pub fn format_word_request_json_with_recycle(
    input: &Path,
    output: &Path,
    allow_recycle: bool,
) -> Result<String, EngineError> {
    let req = WordExportRequest {
        input: input
            .to_str()
            .ok_or_else(|| EngineError::SpawnFailed("non-UTF-8 input path".to_owned()))?,
        output: output
            .to_str()
            .ok_or_else(|| EngineError::SpawnFailed("non-UTF-8 output path".to_owned()))?,
        allow_recycle: (!allow_recycle).then_some(false),
    };
    serde_json::to_string(&req)
        .map_err(|err| EngineError::SpawnFailed(format!("serialize Word request: {err}")))
}

/// Parses a startup JSON line emitted by `WordExporter --serve`.
pub fn parse_word_startup(line: &str) -> Result<WordStartup, String> {
    serde_json::from_str::<WordStartup>(line.trim())
        .map_err(|err| format!("invalid WordExporter startup JSON: {err}"))
}

/// Parses a per-document response JSON line emitted by `WordExporter --serve`.
pub fn parse_word_response(line: &str) -> Result<WordExportResponse, String> {
    serde_json::from_str::<WordExportResponse>(line.trim())
        .map_err(|err| format!("invalid WordExporter response JSON: {err}"))
}

/// Returns `true` when a Word COM error indicates a poisoned/crashed Word instance that must be recycled.
pub fn is_poisoned_word_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    [
        "not enough memory or disk space",
        "insufficient memory or disk space",
        "cannot display the requested font",
        "normal.dotm",
        "dialog box is open",
        "the remote procedure call failed",
        "0x800706be",
        "the rpc server is unavailable",
        "0x800706ba",
        "0x80010108",
        "0x80010105",
        "0x800a13e9",
        "missing or empty pdf",
        "command failed",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// Shared runtime holding reusable long-lived engine sessions across fixtures.
#[derive(Default)]
pub struct EngineRuntime {
    word_session: Option<WordSession>,
}

impl EngineRuntime {
    /// Returns `true` when a persistent `WordExporter --serve` session is currently running.
    #[must_use]
    pub fn is_word_running(&self) -> bool {
        self.word_session
            .as_ref()
            .is_some_and(WordSession::is_running)
    }

    /// Starts the persistent `WordExporter --serve` session ahead of parallel work.
    ///
    /// No-op for non-Word engines.
    pub fn prewarm_word(
        &mut self,
        engine: &EngineHandle,
        timeout: Duration,
    ) -> Result<(), EngineError> {
        if engine.kind != EngineKind::Word {
            return Ok(());
        }
        let session = self
            .word_session
            .get_or_insert_with(|| WordSession::new(engine.binary_path.clone()));
        session.ensure_started(timeout)
    }

    /// Exports `input` to `out_pdf` via `engine`, reusing a persistent Word session when applicable.
    pub fn convert_to_pdf(
        &mut self,
        engine: &EngineHandle,
        input: &Path,
        out_pdf: &Path,
        work_dir: &Path,
        timeout: Duration,
    ) -> Result<(), EngineError> {
        self.convert_to_pdf_with_recycle(engine, input, out_pdf, work_dir, timeout, true)
    }

    /// Exports `input` to `out_pdf` via `engine`, controlling whether Word may proactively recycle.
    pub fn convert_to_pdf_with_recycle(
        &mut self,
        engine: &EngineHandle,
        input: &Path,
        out_pdf: &Path,
        work_dir: &Path,
        timeout: Duration,
        allow_recycle: bool,
    ) -> Result<(), EngineError> {
        prepare_output_dirs(out_pdf, work_dir)?;
        match engine.kind {
            EngineKind::LibreOffice => {
                convert_libreoffice(engine, input, out_pdf, work_dir, timeout)
            }
            EngineKind::EuroOffice => convert_eurooffice(engine, input, out_pdf, timeout),
            EngineKind::Word => {
                let session = self
                    .word_session
                    .get_or_insert_with(|| WordSession::new(engine.binary_path.clone()));
                session.export_pdf_with_recycle(input, out_pdf, timeout, allow_recycle)
            }
        }
    }
}

/// Persistent `WordExporter --serve` child process keeping one STA Word COM instance warm.
pub struct WordSession {
    exporter_dll: PathBuf,
    worker: Option<LiveWordWorker>,
}

struct LiveWordWorker {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Result<String, String>>,
    word_pid: Option<u32>,
}

impl WordSession {
    /// Creates an unstarted session pointing at `exporter_dll`.
    pub fn new(exporter_dll: PathBuf) -> Self {
        Self {
            exporter_dll,
            worker: None,
        }
    }

    /// Returns `true` when the underlying `WordExporter --serve` worker process is running.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.worker.is_some()
    }

    /// Exports `input` to `out_pdf` with an explicit proactive-recycle policy.
    pub fn export_pdf_with_recycle(
        &mut self,
        input: &Path,
        out_pdf: &Path,
        timeout: Duration,
        allow_recycle: bool,
    ) -> Result<(), EngineError> {
        let abs_in = absolutize_path(input);
        let abs_out = absolutize_path(out_pdf);
        let line = format_word_request_json_with_recycle(&abs_in, &abs_out, allow_recycle)?;

        for attempt in 0..2 {
            let reused = self.worker.is_some();
            self.ensure_started(timeout)?;

            match self.send_and_await(&line, timeout) {
                Ok(resp) => {
                    if let Some(pid) = resp.word_pid
                        && let Some(w) = &mut self.worker
                    {
                        w.word_pid = Some(pid);
                    }
                    if !resp.ok {
                        let detail = resp
                            .error
                            .unwrap_or_else(|| "Word export failed".to_owned());
                        if is_poisoned_word_error(&detail) {
                            self.force_reset();
                            let always_retry = detail.to_ascii_lowercase().contains("normal.dotm");
                            if attempt == 0 && (reused || always_retry) {
                                continue;
                            }
                        }
                        return Err(EngineError::CommandFailed {
                            exit_code: 1,
                            stderr: detail,
                            stdout: String::new(),
                        });
                    }
                    if !abs_out.is_file()
                        || fs::metadata(&abs_out).map(|m| m.len()).unwrap_or(0) == 0
                    {
                        return Err(EngineError::OutputMissing(format!(
                            "Word produced missing or empty PDF at {}",
                            abs_out.display()
                        )));
                    }
                    return Ok(());
                }
                Err(err) => {
                    self.force_reset();
                    return Err(err);
                }
            }
        }
        unreachable!("Word export retry loop always returns on attempt 0 or 1")
    }

    fn ensure_started(&mut self, timeout: Duration) -> Result<(), EngineError> {
        if self.worker.is_some() {
            return Ok(());
        }

        let mut cmd = Command::new("dotnet");
        cmd.arg(&self.exporter_dll)
            .arg("--serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .map_err(|err| EngineError::SpawnFailed(format!("spawn WordExporter: {err}")))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| EngineError::SpawnFailed("missing WordExporter stdin".to_owned()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| EngineError::SpawnFailed("missing WordExporter stdout".to_owned()))?;

        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut buf = String::new();
                match reader.read_line(&mut buf) {
                    Ok(0) => {
                        let _ = tx.send(Err("WordExporter stdout closed".to_owned()));
                        break;
                    }
                    Ok(_) => {
                        if tx.send(Ok(buf)).is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        let _ = tx.send(Err(format!("read WordExporter stdout: {err}")));
                        break;
                    }
                }
            }
        });

        let mut live = LiveWordWorker {
            child,
            stdin,
            rx,
            word_pid: None,
        };

        let startup_line = match live.rx.recv_timeout(timeout) {
            Ok(Ok(line)) => line,
            Ok(Err(msg)) => {
                kill_live_worker(&mut live);
                return Err(EngineError::SpawnFailed(msg));
            }
            Err(RecvTimeoutError::Timeout) => {
                kill_live_worker(&mut live);
                return Err(EngineError::TimedOut(timeout.as_secs()));
            }
            Err(RecvTimeoutError::Disconnected) => {
                kill_live_worker(&mut live);
                return Err(EngineError::SpawnFailed(
                    "WordExporter stdout channel disconnected".to_owned(),
                ));
            }
        };

        let startup = parse_word_startup(&startup_line).map_err(|err| {
            kill_live_worker(&mut live);
            EngineError::SpawnFailed(err)
        })?;
        live.word_pid = startup.word_pid;
        if !startup.ready {
            let detail = startup
                .error
                .unwrap_or_else(|| "WordExporter failed to initialize Word COM".to_owned());
            kill_live_worker(&mut live);
            return Err(EngineError::SpawnFailed(detail));
        }

        self.worker = Some(live);
        Ok(())
    }

    fn send_and_await(
        &mut self,
        request_line: &str,
        timeout: Duration,
    ) -> Result<WordExportResponse, EngineError> {
        let Some(live) = &mut self.worker else {
            return Err(EngineError::SpawnFailed(
                "WordExporter session missing".to_owned(),
            ));
        };

        if let Err(err) = writeln!(live.stdin, "{request_line}").and_then(|()| live.stdin.flush()) {
            return Err(EngineError::SpawnFailed(format!(
                "write WordExporter request: {err}"
            )));
        }

        match live.rx.recv_timeout(timeout) {
            Ok(Ok(line)) => parse_word_response(&line).map_err(|err| EngineError::CommandFailed {
                exit_code: 1,
                stderr: err,
                stdout: line,
            }),
            Ok(Err(msg)) => Err(EngineError::CommandFailed {
                exit_code: 1,
                stderr: msg,
                stdout: String::new(),
            }),
            Err(RecvTimeoutError::Timeout) => Err(EngineError::TimedOut(timeout.as_secs())),
            Err(RecvTimeoutError::Disconnected) => Err(EngineError::CommandFailed {
                exit_code: 1,
                stderr: "WordExporter worker disconnected".to_owned(),
                stdout: String::new(),
            }),
        }
    }

    fn force_reset(&mut self) {
        if let Some(mut live) = self.worker.take() {
            kill_live_worker(&mut live);
        }
    }
}

impl Drop for WordSession {
    fn drop(&mut self) {
        let Some(mut live) = self.worker.take() else {
            return;
        };
        drop(live.stdin);
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            match live.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(25)),
                _ => {
                    let _ = live.child.kill();
                    let _ = live.child.wait();
                    if let Some(pid) = live.word_pid {
                        kill_windows_pid(pid);
                    }
                    return;
                }
            }
        }
    }
}

fn kill_live_worker(live: &mut LiveWordWorker) {
    let _ = live.child.kill();
    let _ = live.child.wait();
    if let Some(pid) = live.word_pid {
        kill_windows_pid(pid);
    }
}

fn kill_windows_pid(pid: u32) {
    if cfg!(windows) {
        let _ = Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn spawn_pipe_reader<R: Read + Send + 'static>(pipe: Option<R>) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut reader) = pipe {
            let _ = reader.read_to_end(&mut buf);
        }
        buf
    })
}

/// Runs `cmd` with a hard wall-clock timeout, killing the child if exceeded.
pub fn run_with_timeout(
    cmd: &mut Command,
    timeout: Duration,
) -> Result<ProcessOutput, EngineError> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|err| EngineError::SpawnFailed(err.to_string()))?;

    let stdout_handle = spawn_pipe_reader(child.stdout.take());
    let stderr_handle = spawn_pipe_reader(child.stderr.take());

    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stdout = stdout_handle.join().unwrap_or_default();
                let stderr = stderr_handle.join().unwrap_or_default();
                return Ok(ProcessOutput {
                    exit_code: status.code().unwrap_or(-1),
                    stdout: String::from_utf8_lossy(&stdout).into_owned(),
                    stderr: String::from_utf8_lossy(&stderr).into_owned(),
                });
            }
            Ok(None) => {
                if start.elapsed() >= timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = stdout_handle.join();
                    let _ = stderr_handle.join();
                    return Err(EngineError::TimedOut(timeout.as_secs()));
                }
                thread::sleep(Duration::from_millis(25));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = stdout_handle.join();
                let _ = stderr_handle.join();
                return Err(EngineError::SpawnFailed(err.to_string()));
            }
        }
    }
}

/// Detects whether `kind` is available locally.
pub fn detect_engine(kind: EngineKind) -> EngineAvailability {
    match kind {
        EngineKind::LibreOffice => detect_libreoffice(),
        EngineKind::EuroOffice => detect_eurooffice(),
        EngineKind::Word => detect_word(),
    }
}

fn detect_libreoffice() -> EngineAvailability {
    if let Ok(explicit) = env::var("ROCX_LIBREOFFICE_BIN") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return EngineAvailability::Available(EngineHandle {
                kind: EngineKind::LibreOffice,
                binary_path: p,
                label: "LibreOffice (ROCX_LIBREOFFICE_BIN)".to_owned(),
            });
        }
    }

    // On Windows, `soffice.com` waits synchronously for conversion whereas `soffice.exe` can detach.
    let candidates: &[&str] = if cfg!(windows) {
        &[
            r"C:\Program Files\LibreOffice\program\soffice.com",
            r"C:\Program Files (x86)\LibreOffice\program\soffice.com",
            r"C:\Program Files\LibreOffice\program\soffice.exe",
            r"C:\Program Files (x86)\LibreOffice\program\soffice.exe",
        ]
    } else {
        &[
            "/usr/bin/soffice",
            "/usr/local/bin/soffice",
            "/Applications/LibreOffice.app/Contents/MacOS/soffice",
        ]
    };

    for raw in candidates {
        let p = PathBuf::from(raw);
        if p.is_file() {
            return EngineAvailability::Available(EngineHandle {
                kind: EngineKind::LibreOffice,
                binary_path: p,
                label: "LibreOffice".to_owned(),
            });
        }
    }

    let path_bin = if cfg!(windows) {
        find_in_path("soffice.com").or_else(|| find_in_path("soffice.exe"))
    } else {
        find_in_path("soffice")
    };
    if let Some(p) = path_bin {
        return EngineAvailability::Available(EngineHandle {
            kind: EngineKind::LibreOffice,
            binary_path: p,
            label: "LibreOffice (PATH)".to_owned(),
        });
    }

    EngineAvailability::Unavailable(
        "LibreOffice not found (checked Program Files and PATH)".to_owned(),
    )
}

fn detect_eurooffice() -> EngineAvailability {
    if let Ok(explicit) = env::var("ROCX_EUROOFFICE_X2T") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return EngineAvailability::Available(EngineHandle {
                kind: EngineKind::EuroOffice,
                binary_path: p,
                label: "Euro-Office x2t (ROCX_EUROOFFICE_X2T)".to_owned(),
            });
        }
    }

    let candidates: &[&str] = if cfg!(windows) {
        &[
            r"C:\Program Files\Euro-Office\DesktopEditors\converter\x2t.exe",
            r"C:\Program Files (x86)\Euro-Office\DesktopEditors\converter\x2t.exe",
            r"C:\Program Files\ONLYOFFICE\DesktopEditors\converter\x2t.exe",
        ]
    } else {
        &[
            "/opt/euro-office/desktopeditors/converter/x2t",
            "/opt/onlyoffice/desktopeditors/converter/x2t",
            "/usr/bin/x2t",
        ]
    };

    for raw in candidates {
        let p = PathBuf::from(raw);
        if p.is_file() {
            return EngineAvailability::Available(EngineHandle {
                kind: EngineKind::EuroOffice,
                binary_path: p,
                label: "Euro-Office x2t".to_owned(),
            });
        }
    }

    let path_bin = if cfg!(windows) {
        find_in_path("x2t.exe")
    } else {
        find_in_path("x2t")
    };
    if let Some(p) = path_bin {
        return EngineAvailability::Available(EngineHandle {
            kind: EngineKind::EuroOffice,
            binary_path: p,
            label: "Euro-Office x2t (PATH)".to_owned(),
        });
    }

    EngineAvailability::Unavailable(
        "Euro-Office x2t converter not found (checked Program Files and PATH)".to_owned(),
    )
}

static WORD_EXPORTER_DLL: OnceLock<Result<PathBuf, String>> = OnceLock::new();

/// Ensures `tools/word-exporter` is built and returns the path to `WordExporter.dll`.
///
/// Honors `ROCX_WORD_EXPORTER_DLL` when set, then probes current directory and workspace
/// root ancestors before falling back to `dotnet build`.
pub fn ensure_word_exporter() -> Result<PathBuf, String> {
    if let Ok(explicit) = env::var("ROCX_WORD_EXPORTER_DLL") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Ok(p);
        }
    }
    WORD_EXPORTER_DLL
        .get_or_init(|| {
            if let Some(path) = find_built_exporter_dll() {
                return Ok(path);
            }

            let csproj = find_tool_path("tools/word-exporter/WordExporter.csproj")
                .ok_or_else(|| "tools/word-exporter/WordExporter.csproj not found".to_owned())?;

            let mut cmd = Command::new("dotnet");
            cmd.arg("build")
                .arg(&csproj)
                .arg("-c")
                .arg("Release")
                .arg("--nologo");
            let out = run_with_timeout(&mut cmd, Duration::from_secs(120))
                .map_err(|err| format!("dotnet build WordExporter failed: {err}"))?;
            if out.exit_code != 0 {
                return Err(format!(
                    "dotnet build WordExporter exited {}: {}",
                    out.exit_code,
                    out.stderr.trim()
                ));
            }

            find_built_exporter_dll().ok_or_else(|| {
                "WordExporter.dll not found under tools/word-exporter/bin/Release".to_owned()
            })
        })
        .clone()
}

pub(crate) fn find_tool_path(rel: &str) -> Option<PathBuf> {
    let direct = PathBuf::from(rel);
    if direct.exists() {
        return Some(direct);
    }
    let manifest_root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for ancestor in manifest_root.ancestors() {
        let candidate = ancestor.join(rel);
        if candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

fn find_built_exporter_dll() -> Option<PathBuf> {
    let base = find_tool_path("tools/word-exporter/bin/Release")?;
    if !base.is_dir() {
        return None;
    }
    let entries = fs::read_dir(base).ok()?;
    for entry in entries.flatten() {
        let candidate = entry.path().join("WordExporter.dll");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn detect_word() -> EngineAvailability {
    if !cfg!(windows) {
        return EngineAvailability::Unavailable(
            "Microsoft Word COM automation is only supported on Windows".to_owned(),
        );
    }
    if env::var("ROCX_WORD_COM").ok().as_deref() == Some("0") {
        return EngineAvailability::Unavailable("disabled via ROCX_WORD_COM=0".to_owned());
    }
    if find_in_path("dotnet.exe").is_none() && find_in_path("dotnet").is_none() {
        return EngineAvailability::Unavailable(
            "dotnet runtime not found for WordExporter helper".to_owned(),
        );
    }
    if !has_installed_word() {
        return EngineAvailability::Unavailable(
            "Desktop Microsoft Word is not installed".to_owned(),
        );
    }

    match ensure_word_exporter() {
        Ok(dll) => EngineAvailability::Available(EngineHandle {
            kind: EngineKind::Word,
            binary_path: dll,
            label: "Microsoft Word (COM)".to_owned(),
        }),
        Err(reason) => EngineAvailability::Unavailable(reason),
    }
}

fn has_installed_word() -> bool {
    let winword_candidates = [
        r"C:\Program Files\Microsoft Office\root\Office16\WINWORD.EXE",
        r"C:\Program Files (x86)\Microsoft Office\root\Office16\WINWORD.EXE",
        r"C:\Program Files\Microsoft Office\Office16\WINWORD.EXE",
        r"C:\Program Files (x86)\Microsoft Office\Office16\WINWORD.EXE",
    ];
    if winword_candidates
        .iter()
        .any(|raw| Path::new(raw).is_file())
    {
        return true;
    }

    let mut probe = Command::new("powershell.exe");
    probe.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "if ($null -ne [Type]::GetTypeFromProgID('Word.Application')) { exit 0 } else { exit 1 }",
    ]);
    matches!(run_with_timeout(&mut probe, Duration::from_secs(5)), Ok(out) if out.exit_code == 0)
}

/// Searches `PATH` for an executable file name.
pub fn find_in_path(exe_name: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let candidate = dir.join(exe_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Formats a directory path as a LibreOffice `-env:UserInstallation=file:///...` URI.
pub fn format_libreoffice_profile_uri(dir: &Path) -> String {
    let abs = absolutize_path(dir);
    let raw = abs.to_string_lossy().replace('\\', "/");
    let stripped = raw.strip_prefix("//?/").unwrap_or(raw.as_str());
    if stripped.starts_with('/') {
        format!("file://{stripped}")
    } else {
        format!("file:///{stripped}")
    }
}

fn prepare_output_dirs(out_pdf: &Path, work_dir: &Path) -> Result<(), EngineError> {
    if let Some(parent) = out_pdf.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| EngineError::SpawnFailed(format!("create pdf dir: {err}")))?;
    }
    fs::create_dir_all(work_dir)
        .map_err(|err| EngineError::SpawnFailed(format!("create work dir: {err}")))?;
    Ok(())
}

fn convert_libreoffice(
    engine: &EngineHandle,
    input: &Path,
    out_pdf: &Path,
    work_dir: &Path,
    timeout: Duration,
) -> Result<(), EngineError> {
    let abs_in = absolutize_path(input);
    let abs_out_dir = absolutize_path(work_dir).join("lo_out");
    let profile_dir = absolutize_path(work_dir).join("lo_profile");
    fs::create_dir_all(&abs_out_dir)
        .map_err(|err| EngineError::SpawnFailed(format!("create lo_out dir: {err}")))?;
    fs::create_dir_all(&profile_dir)
        .map_err(|err| EngineError::SpawnFailed(format!("create lo_profile dir: {err}")))?;

    let profile_arg = format!(
        "-env:UserInstallation={}",
        format_libreoffice_profile_uri(&profile_dir)
    );

    let mut cmd = Command::new(&engine.binary_path);
    cmd.args([
        "--headless",
        "--nologo",
        "--nodefault",
        "--nofirststartwizard",
        "--norestore",
    ])
    .arg(profile_arg)
    .arg("--convert-to")
    .arg("pdf")
    .arg("--outdir")
    .arg(&abs_out_dir)
    .arg(&abs_in);

    let out = run_with_timeout(&mut cmd, timeout)?;
    if out.exit_code != 0 {
        return Err(EngineError::CommandFailed {
            exit_code: out.exit_code,
            stderr: out.stderr,
            stdout: out.stdout,
        });
    }

    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| EngineError::OutputMissing("invalid input file stem".to_owned()))?;
    let generated = abs_out_dir.join(format!("{stem}.pdf"));
    if !generated.is_file() {
        return Err(EngineError::OutputMissing(format!(
            "LibreOffice did not produce {}",
            generated.display()
        )));
    }
    if fs::metadata(&generated).map(|m| m.len()).unwrap_or(0) == 0 {
        return Err(EngineError::OutputMissing(
            "LibreOffice produced an empty PDF".to_owned(),
        ));
    }

    if generated != out_pdf {
        fs::copy(&generated, out_pdf)
            .map_err(|err| EngineError::SpawnFailed(format!("copy LO pdf: {err}")))?;
    }
    Ok(())
}

fn convert_eurooffice(
    engine: &EngineHandle,
    input: &Path,
    out_pdf: &Path,
    timeout: Duration,
) -> Result<(), EngineError> {
    let abs_in = absolutize_path(input);
    let abs_out = absolutize_path(out_pdf);

    let mut cmd = Command::new(&engine.binary_path);
    if let Some(conv_dir) = engine.binary_path.parent() {
        cmd.current_dir(conv_dir);
    }
    cmd.arg(&abs_in).arg(&abs_out);

    let out = run_with_timeout(&mut cmd, timeout)?;
    if out.exit_code != 0 {
        return Err(EngineError::CommandFailed {
            exit_code: out.exit_code,
            stderr: out.stderr,
            stdout: out.stdout,
        });
    }
    if !abs_out.is_file() || fs::metadata(&abs_out).map(|m| m.len()).unwrap_or(0) == 0 {
        return Err(EngineError::OutputMissing(format!(
            "Euro-Office x2t produced missing or empty PDF at {}",
            abs_out.display()
        )));
    }
    Ok(())
}

fn absolutize_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    env::current_dir()
        .map(|cwd| cwd.join(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

#[cfg(test)]
mod tests;
