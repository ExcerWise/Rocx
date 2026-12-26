//! Persistent Microsoft Word COM benchmark runner talking to `WordExporter --serve --benchmark`.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::types::{BenchEngine, BenchResultRecord, ManifestEntry, OutcomeCode};
use super::validate::{validate_docx_file, validate_pdf_file};

#[derive(Debug, Deserialize)]
struct WordStartupLine {
    ready: bool,
    word_pid: Option<u32>,
    error: Option<String>,
}

#[derive(Debug, Serialize)]
struct WordBenchReq<'a> {
    mode: &'static str,
    input: &'a str,
    out_docx: &'a str,
    out_pdf: &'a str,
    allow_recycle: bool,
    max_exports_per_instance: usize,
    dialog_grace_ms: u64,
    measure_paginate: bool,
}

#[derive(Debug, Deserialize)]
struct WordBenchResp {
    ok: bool,
    outcome: String,
    error: Option<String>,
    word_pid: Option<u32>,
    word_version: Option<String>,
    #[serde(default)]
    recycled: bool,
    recycle_ms: Option<f64>,
    open_ms: Option<f64>,
    paginate_ms: Option<f64>,
    word_page_count: Option<usize>,
    save_docx_ms: Option<f64>,
    export_pdf_ms: Option<f64>,
    close_ms: Option<f64>,
    working_set_bytes: Option<u64>,
    peak_working_set_bytes: Option<u64>,
    dialog_title: Option<String>,
}

struct LiveWordBench {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: Receiver<Result<String, String>>,
    word_pid: Option<u32>,
}

/// Parent-side backup ensuring `DisableConvertPdfWarning` is restored even if `dotnet` is killed.
struct WindowsPdfWarningGuard {
    prior_value: Option<String>,
    restored: bool,
}

impl WindowsPdfWarningGuard {
    const KEY: &'static str = r"HKCU\Software\Microsoft\Office\16.0\Word\Options";
    const VALUE: &'static str = "DisableConvertPdfWarning";

    fn capture() -> Option<Self> {
        if !cfg!(windows) {
            return None;
        }
        let prior_value = query_reg_dword(Self::KEY, Self::VALUE);
        Some(Self {
            prior_value,
            restored: false,
        })
    }

    fn restore(&mut self) {
        if self.restored || !cfg!(windows) {
            return;
        }
        self.restored = true;
        if let Some(val) = &self.prior_value {
            let _ = Command::new("reg")
                .args([
                    "add",
                    Self::KEY,
                    "/v",
                    Self::VALUE,
                    "/t",
                    "REG_DWORD",
                    "/d",
                    val,
                    "/f",
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        } else {
            let _ = Command::new("reg")
                .args(["delete", Self::KEY, "/v", Self::VALUE, "/f"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

impl Drop for WindowsPdfWarningGuard {
    fn drop(&mut self) {
        self.restore();
    }
}

fn query_reg_dword(key: &str, value_name: &str) -> Option<String> {
    let out = Command::new("reg")
        .args(["query", key, "/v", value_name])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if line.contains(value_name) && line.contains("REG_DWORD") {
            return line.split_whitespace().last().map(ToOwned::to_owned);
        }
    }
    None
}

/// Manages a long-lived `WordExporter --serve --benchmark --suppress-pdf-warning` process.
pub struct WordBenchRunner {
    exporter_dll: PathBuf,
    max_exports: usize,
    dialog_grace_ms: u64,
    outer_timeout: Duration,
    measure_paginate: bool,
    worker: Option<LiveWordBench>,
    registry_guard: Option<WindowsPdfWarningGuard>,
    last_version: Option<String>,
}

impl WordBenchRunner {
    /// Creates a new unstarted Word benchmark runner.
    pub fn new(
        exporter_dll: PathBuf,
        max_exports: usize,
        dialog_grace_ms: u64,
        outer_timeout: Duration,
        measure_paginate: bool,
    ) -> Result<Self, String> {
        if !exporter_dll.is_file() {
            return Err(format!(
                "WordExporter.dll not found at {} (run `dotnet build tools/word-exporter/WordExporter.csproj -c Release`)",
                exporter_dll.display()
            ));
        }
        Ok(Self {
            exporter_dll,
            max_exports: max_exports.max(1),
            dialog_grace_ms,
            outer_timeout,
            measure_paginate,
            worker: None,
            registry_guard: WindowsPdfWarningGuard::capture(),
            last_version: None,
        })
    }

    /// Runs Open, optional pagination probe, Save `.docx`, Export `.pdf`, and Close in Word.
    pub fn run_one(
        &mut self,
        entry: &ManifestEntry,
        input_path: &Path,
        scratch_dir: &Path,
        block_index: usize,
    ) -> BenchResultRecord {
        let mut rec = base_record(entry, block_index, self.last_version.as_deref());
        let out_docx = scratch_dir.join(format!("word-{}.docx", entry.file_id));
        let out_pdf = scratch_dir.join(format!("word-{}.pdf", entry.file_id));
        let _ = fs::create_dir_all(scratch_dir);

        let abs_in = absolutize(input_path);
        let abs_docx = absolutize(&out_docx);
        let abs_pdf = absolutize(&out_pdf);

        if let Err(err) = self.ensure_started() {
            rec.outcome = OutcomeCode::CrashOrError;
            rec.error_detail = Some(err);
            return rec;
        }

        let req = WordBenchReq {
            mode: "benchmark",
            input: &abs_in.to_string_lossy(),
            out_docx: &abs_docx.to_string_lossy(),
            out_pdf: &abs_pdf.to_string_lossy(),
            allow_recycle: true,
            max_exports_per_instance: self.max_exports,
            dialog_grace_ms: self.dialog_grace_ms,
            measure_paginate: self.measure_paginate,
        };
        let req_line = match serde_json::to_string(&req) {
            Ok(s) => s,
            Err(err) => {
                rec.outcome = OutcomeCode::CrashOrError;
                rec.error_detail = Some(format!("serialize request: {err}"));
                return rec;
            }
        };

        let resp = match self.send_and_await(&req_line) {
            Ok(r) => r,
            Err((outcome, msg)) => {
                self.force_reset();
                cleanup_pair(&out_docx, &out_pdf);
                rec.outcome = outcome;
                rec.error_detail = Some(msg);
                return rec;
            }
        };

        if let Some(pid) = resp.word_pid
            && let Some(live) = &mut self.worker
        {
            live.word_pid = Some(pid);
        }
        if let Some(ver) = resp.word_version.clone() {
            self.last_version = Some(ver.clone());
            rec.engine_version = Some(ver);
        }
        rec.recycled = resp.recycled;
        rec.recycle_ms = resp.recycle_ms;
        rec.open_ms = resp.open_ms;
        rec.paginate_ms = resp.paginate_ms;
        rec.word_page_count = resp.word_page_count;
        rec.save_docx_ms = resp.save_docx_ms;
        rec.export_pdf_ms = resp.export_pdf_ms;
        rec.close_ms = resp.close_ms;
        rec.working_set_bytes = resp.working_set_bytes;
        rec.peak_working_set_bytes = resp.peak_working_set_bytes;
        rec.dialog_title = resp.dialog_title;

        if !resp.ok {
            rec.outcome = OutcomeCode::from_word_outcome(&resp.outcome);
            rec.error_detail = resp.error;
            if matches!(
                rec.outcome,
                OutcomeCode::ModalBlocked | OutcomeCode::CrashOrError
            ) {
                self.force_reset();
            }
            cleanup_pair(&out_docx, &out_pdf);
            return rec;
        }

        match (validate_docx_file(&out_docx), validate_pdf_file(&out_pdf)) {
            (Ok(docx_len), Ok((pdf_len, pages))) => {
                rec.output_docx_bytes = Some(docx_len);
                rec.output_pdf_bytes = Some(pdf_len);
                rec.output_pages = Some(pages);
                rec.outcome = OutcomeCode::Ok;
            }
            (Err(msg), _) | (_, Err(msg)) => {
                rec.outcome = OutcomeCode::CrashOrError;
                rec.error_detail = Some(msg);
            }
        }
        cleanup_pair(&out_docx, &out_pdf);
        rec
    }

    fn ensure_started(&mut self) -> Result<(), String> {
        if self.worker.is_some() {
            return Ok(());
        }
        let mut child = Command::new("dotnet")
            .arg(&self.exporter_dll)
            .arg("--serve")
            .arg("--benchmark")
            .arg("--suppress-pdf-warning")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|err| format!("spawn WordExporter: {err}"))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "missing WordExporter stdin".to_owned())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "missing WordExporter stdout".to_owned())?;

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

        let mut live = LiveWordBench {
            child,
            stdin: Some(stdin),
            rx,
            word_pid: None,
        };
        let startup_line = match live.rx.recv_timeout(Duration::from_secs(60)) {
            Ok(Ok(line)) => line,
            Ok(Err(msg)) => {
                kill_live(&mut live);
                return Err(msg);
            }
            Err(RecvTimeoutError::Timeout) => {
                kill_live(&mut live);
                return Err("WordExporter startup timed out after 60s".to_owned());
            }
            Err(RecvTimeoutError::Disconnected) => {
                kill_live(&mut live);
                return Err("WordExporter stdout disconnected".to_owned());
            }
        };

        let startup: WordStartupLine =
            serde_json::from_str(startup_line.trim()).map_err(|err| {
                kill_live(&mut live);
                format!("invalid WordExporter startup JSON: {err}")
            })?;
        live.word_pid = startup.word_pid;
        if !startup.ready {
            kill_live(&mut live);
            return Err(startup
                .error
                .unwrap_or_else(|| "WordExporter failed to initialize Word COM".to_owned()));
        }
        self.worker = Some(live);
        Ok(())
    }

    fn send_and_await(
        &mut self,
        request_line: &str,
    ) -> Result<WordBenchResp, (OutcomeCode, String)> {
        let Some(live) = &mut self.worker else {
            return Err((
                OutcomeCode::CrashOrError,
                "WordExporter session missing".to_owned(),
            ));
        };
        let Some(stdin) = live.stdin.as_mut() else {
            return Err((
                OutcomeCode::CrashOrError,
                "WordExporter stdin closed".to_owned(),
            ));
        };
        if let Err(err) = writeln!(stdin, "{request_line}").and_then(|()| stdin.flush()) {
            return Err((
                OutcomeCode::CrashOrError,
                format!("write WordExporter request: {err}"),
            ));
        }
        let line = match live.rx.recv_timeout(self.outer_timeout) {
            Ok(Ok(line)) => line,
            Ok(Err(msg)) => return Err((OutcomeCode::CrashOrError, msg)),
            Err(RecvTimeoutError::Timeout) => {
                // Kill WINWORD.EXE first so WordExporter can observe the broken COM call and exit cleanly.
                if cfg!(windows)
                    && let Some(pid) = live.word_pid
                {
                    kill_windows_pid(pid);
                }
                let _ = live.rx.recv_timeout(Duration::from_secs(2));
                return Err((
                    OutcomeCode::Timeout,
                    format!("Word timed out after {}s", self.outer_timeout.as_secs()),
                ));
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err((
                    OutcomeCode::CrashOrError,
                    "WordExporter channel disconnected".to_owned(),
                ));
            }
        };
        serde_json::from_str::<WordBenchResp>(line.trim()).map_err(|err| {
            (
                OutcomeCode::CrashOrError,
                format!("invalid WordExporter response JSON: {err}"),
            )
        })
    }

    fn force_reset(&mut self) {
        if let Some(mut live) = self.worker.take() {
            kill_live(&mut live);
        }
    }
}

impl Drop for WordBenchRunner {
    fn drop(&mut self) {
        if let Some(mut live) = self.worker.take() {
            // Closing stdin lets WordExporter exit cleanly and restore DisableConvertPdfWarning.
            drop(live.stdin.take());
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                match live.child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if Instant::now() < deadline => {
                        thread::sleep(Duration::from_millis(25));
                    }
                    _ => {
                        kill_live(&mut live);
                        break;
                    }
                }
            }
        }
        if let Some(mut guard) = self.registry_guard.take() {
            guard.restore();
        }
    }
}

fn kill_windows_pid(pid: u32) {
    let _ = Command::new("taskkill")
        .args(["/F", "/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn kill_live(live: &mut LiveWordBench) {
    if cfg!(windows)
        && let Some(pid) = live.word_pid
    {
        kill_windows_pid(pid);
    }
    let _ = live.child.kill();
    let _ = live.child.wait();
}

fn base_record(
    entry: &ManifestEntry,
    block_index: usize,
    version: Option<&str>,
) -> BenchResultRecord {
    BenchResultRecord {
        file_id: entry.file_id.clone(),
        format: entry.format,
        size_bytes: entry.size_bytes,
        size_bucket: entry.size_bucket,
        engine: BenchEngine::Word,
        block_index,
        outcome: OutcomeCode::CrashOrError,
        open_ms: None,
        paginate_ms: None,
        save_docx_ms: None,
        export_pdf_ms: None,
        close_ms: None,
        recycle_ms: None,
        recycled: false,
        output_docx_bytes: None,
        output_pdf_bytes: None,
        output_pages: None,
        word_page_count: None,
        working_set_bytes: None,
        peak_working_set_bytes: None,
        engine_version: version.map(ToOwned::to_owned),
        dialog_title: None,
        error_detail: None,
    }
}

fn absolutize(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }
    std::env::current_dir()
        .map(|cwd| cwd.join(path))
        .unwrap_or_else(|_| path.to_path_buf())
}

fn cleanup_pair(docx: &Path, pdf: &Path) {
    let _ = fs::remove_file(docx);
    let _ = fs::remove_file(pdf);
}
