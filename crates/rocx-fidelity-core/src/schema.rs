use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use zip::CompressionMethod;
use zip::ZipArchive;

use super::engines::{find_tool_path, run_with_timeout};

/// Single schema validation error emitted by `OoxmlValidator` or ODF checks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaErrorEntry {
    pub id: String,
    pub part: String,
    pub path: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SchemaSignatureCount {
    pub id: String,
    pub part: String,
    pub path: String,
    pub count: usize,
    #[serde(default)]
    pub sample_description: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ValidatorJsonReport {
    #[allow(dead_code)]
    pub valid: bool,
    pub error_count: usize,
    pub errors: Vec<SchemaErrorEntry>,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub signature_counts: Vec<SchemaSignatureCount>,
}

#[derive(Debug, Deserialize)]
struct ValidatorServeStartup {
    ready: bool,
}

#[derive(Debug, Serialize)]
struct ValidatorServeRequest<'a> {
    path: &'a str,
}

#[derive(Debug, Deserialize)]
struct ValidatorServeResponse {
    ok: bool,
    report: Option<ValidatorJsonReport>,
    error: Option<String>,
}

/// Summary of schema validation comparing original vs roundtripped output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct SchemaCheckResult {
    pub available: bool,
    pub note: Option<String>,
    pub original_errors: usize,
    pub roundtrip_errors: usize,
    pub new_errors: usize,
    pub sample_new_errors: Vec<SchemaErrorEntry>,
}

static VALIDATOR_DLL: OnceLock<Result<PathBuf, String>> = OnceLock::new();

/// Ensures `tools/ooxml-validator` is built and returns the path to `OoxmlValidator.dll`.
///
/// Honors `ROCX_OOXML_VALIDATOR_DLL` when set, then probes current directory and workspace
/// root ancestors before falling back to `dotnet build`.
pub fn ensure_ooxml_validator() -> Result<PathBuf, String> {
    if let Ok(explicit) = std::env::var("ROCX_OOXML_VALIDATOR_DLL") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Ok(p);
        }
    }
    VALIDATOR_DLL
        .get_or_init(|| {
            if let Some(path) = find_built_validator_dll() {
                return Ok(path);
            }

            let csproj =
                find_tool_path("tools/ooxml-validator/OoxmlValidator.csproj").ok_or_else(|| {
                    "tools/ooxml-validator/OoxmlValidator.csproj not found".to_owned()
                })?;

            let mut cmd = Command::new("dotnet");
            cmd.arg("build")
                .arg(&csproj)
                .arg("-c")
                .arg("Release")
                .arg("--nologo");
            let out = run_with_timeout(&mut cmd, Duration::from_secs(120))
                .map_err(|err| format!("dotnet build OoxmlValidator failed: {err}"))?;
            if out.exit_code != 0 {
                return Err(format!(
                    "dotnet build OoxmlValidator exited {}: {}",
                    out.exit_code,
                    out.stderr.trim()
                ));
            }

            find_built_validator_dll().ok_or_else(|| {
                "OoxmlValidator.dll not found under tools/ooxml-validator/bin/Release".to_owned()
            })
        })
        .clone()
}

fn find_built_validator_dll() -> Option<PathBuf> {
    let base = find_tool_path("tools/ooxml-validator/bin/Release")?;
    if !base.is_dir() {
        return None;
    }
    let entries = fs::read_dir(base).ok()?;
    for entry in entries.flatten() {
        let candidate = entry.path().join("OoxmlValidator.dll");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Persistent `OoxmlValidator --serve` worker keeping one .NET runtime warm across files.
#[derive(Default)]
pub struct ValidatorSession {
    worker: Option<LiveValidatorWorker>,
}

struct LiveValidatorWorker {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<Result<String, String>>,
}

impl ValidatorSession {
    /// Returns `true` when the persistent `OoxmlValidator --serve` process is currently running.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.worker.is_some()
    }

    /// Starts the persistent `OoxmlValidator --serve` process ahead of parallel work.
    pub fn prewarm(&mut self, timeout: Duration) -> Result<(), String> {
        let dll = ensure_ooxml_validator()?;
        self.ensure_started(&dll, timeout)
    }

    /// Validates `file_path` via the persistent `OoxmlValidator --serve` process.
    pub fn validate_file(
        &mut self,
        file_path: &Path,
        timeout: Duration,
    ) -> Result<ValidatorJsonReport, String> {
        let dll = ensure_ooxml_validator()?;
        self.ensure_started(&dll, timeout)?;

        let abs = if file_path.is_absolute() {
            file_path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(file_path))
                .unwrap_or_else(|_| file_path.to_path_buf())
        };
        let path_str = abs
            .to_str()
            .ok_or_else(|| "non-UTF-8 validator path".to_owned())?;
        let line = serde_json::to_string(&ValidatorServeRequest { path: path_str })
            .map_err(|err| format!("serialize validator request: {err}"))?;

        match self.send_and_await(&line, timeout) {
            Ok(resp) if resp.ok => resp
                .report
                .ok_or_else(|| "OoxmlValidator returned ok=true with missing report".to_owned()),
            Ok(resp) => Err(resp
                .error
                .unwrap_or_else(|| "OoxmlValidator validation failed".to_owned())),
            Err(err) => {
                self.force_reset();
                Err(err)
            }
        }
    }

    fn ensure_started(&mut self, dll: &Path, timeout: Duration) -> Result<(), String> {
        if self.worker.is_some() {
            return Ok(());
        }

        let mut cmd = Command::new("dotnet");
        cmd.arg(dll)
            .arg("--serve")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let mut child = cmd
            .spawn()
            .map_err(|err| format!("spawn OoxmlValidator: {err}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "missing OoxmlValidator stdin".to_owned())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "missing OoxmlValidator stdout".to_owned())?;

        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            loop {
                let mut buf = String::new();
                match reader.read_line(&mut buf) {
                    Ok(0) => {
                        let _ = tx.send(Err("OoxmlValidator stdout closed".to_owned()));
                        break;
                    }
                    Ok(_) => {
                        if tx.send(Ok(buf)).is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        let _ = tx.send(Err(format!("read OoxmlValidator stdout: {err}")));
                        break;
                    }
                }
            }
        });

        let mut live = LiveValidatorWorker { child, stdin, rx };
        let startup_line = match live.rx.recv_timeout(timeout) {
            Ok(Ok(line)) => line,
            Ok(Err(msg)) => {
                kill_live_validator(&mut live);
                return Err(msg);
            }
            Err(RecvTimeoutError::Timeout) => {
                kill_live_validator(&mut live);
                return Err(format!(
                    "OoxmlValidator startup timed out after {}s",
                    timeout.as_secs()
                ));
            }
            Err(RecvTimeoutError::Disconnected) => {
                kill_live_validator(&mut live);
                return Err("OoxmlValidator stdout channel disconnected".to_owned());
            }
        };

        let startup: ValidatorServeStartup =
            serde_json::from_str(startup_line.trim()).map_err(|err| {
                kill_live_validator(&mut live);
                format!("invalid OoxmlValidator startup JSON: {err}")
            })?;
        if !startup.ready {
            kill_live_validator(&mut live);
            return Err("OoxmlValidator reported ready=false".to_owned());
        }

        self.worker = Some(live);
        Ok(())
    }

    fn send_and_await(
        &mut self,
        request_line: &str,
        timeout: Duration,
    ) -> Result<ValidatorServeResponse, String> {
        let Some(live) = &mut self.worker else {
            return Err("OoxmlValidator session missing".to_owned());
        };
        writeln!(live.stdin, "{request_line}")
            .and_then(|()| live.stdin.flush())
            .map_err(|err| format!("write OoxmlValidator request: {err}"))?;

        match live.rx.recv_timeout(timeout) {
            Ok(Ok(line)) => serde_json::from_str::<ValidatorServeResponse>(line.trim())
                .map_err(|err| format!("invalid OoxmlValidator serve JSON: {err}")),
            Ok(Err(msg)) => Err(msg),
            Err(RecvTimeoutError::Timeout) => Err(format!(
                "OoxmlValidator timed out after {}s",
                timeout.as_secs()
            )),
            Err(RecvTimeoutError::Disconnected) => {
                Err("OoxmlValidator worker disconnected".to_owned())
            }
        }
    }

    fn force_reset(&mut self) {
        if let Some(mut live) = self.worker.take() {
            kill_live_validator(&mut live);
        }
    }
}

impl Drop for ValidatorSession {
    fn drop(&mut self) {
        let Some(mut live) = self.worker.take() else {
            return;
        };
        drop(live.stdin);
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match live.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(20)),
                _ => {
                    let _ = live.child.kill();
                    let _ = live.child.wait();
                    return;
                }
            }
        }
    }
}

fn kill_live_validator(live: &mut LiveValidatorWorker) {
    let _ = live.child.kill();
    let _ = live.child.wait();
}

/// Validates original vs roundtripped documents for `.docx`, `.dotx`, or `.odt`.
pub fn validate_schema_pair(
    ext: &str,
    original: &Path,
    roundtrip: &Path,
    timeout: Duration,
) -> SchemaCheckResult {
    let mut session = ValidatorSession::default();
    let mut cached_orig = None;
    validate_schema_pair_cached(
        ext,
        original,
        roundtrip,
        timeout,
        &mut session,
        &mut cached_orig,
    )
}

/// Validates a single generated `.docx` (for example from PDF import) with no baseline `.docx`.
pub fn validate_single_ooxml(
    docx: &Path,
    timeout: Duration,
    session: &mut ValidatorSession,
) -> SchemaCheckResult {
    if let Err(reason) = ensure_ooxml_validator() {
        return SchemaCheckResult {
            available: false,
            note: Some(reason),
            ..SchemaCheckResult::default()
        };
    }

    let rep = match session
        .validate_file(docx, timeout)
        .or_else(|_| validate_ooxml_oneshot(docx, timeout))
    {
        Ok(rep) => rep,
        Err(err) => {
            return SchemaCheckResult {
                available: true,
                note: Some(format!("validation failed: {err}")),
                original_errors: 0,
                roundtrip_errors: 1,
                new_errors: 1,
                sample_new_errors: vec![SchemaErrorEntry {
                    id: "ValidatorFailure".to_owned(),
                    part: String::new(),
                    path: String::new(),
                    description: err,
                }],
            };
        }
    };

    let sample_new_errors = rep.errors.into_iter().take(25).collect();
    let note = if rep.truncated {
        Some("validator signature list truncated at safety cap".to_owned())
    } else {
        None
    };
    SchemaCheckResult {
        available: true,
        note,
        original_errors: 0,
        roundtrip_errors: rep.error_count,
        new_errors: rep.error_count,
        sample_new_errors,
    }
}

/// Validates original vs roundtripped documents, reusing cached original validation across modes.
pub fn validate_schema_pair_cached(
    ext: &str,
    original: &Path,
    roundtrip: &Path,
    timeout: Duration,
    session: &mut ValidatorSession,
    cached_orig: &mut Option<Result<ValidatorJsonReport, String>>,
) -> SchemaCheckResult {
    match ext {
        "docx" | "dotx" => validate_ooxml_pair(original, roundtrip, timeout, session, cached_orig),
        "odt" => validate_odt_pair(original, roundtrip),
        other => SchemaCheckResult {
            available: false,
            note: Some(format!("no schema validator for .{other}")),
            ..SchemaCheckResult::default()
        },
    }
}

fn validate_ooxml_pair(
    original: &Path,
    roundtrip: &Path,
    timeout: Duration,
    session: &mut ValidatorSession,
    cached_orig: &mut Option<Result<ValidatorJsonReport, String>>,
) -> SchemaCheckResult {
    if let Err(reason) = ensure_ooxml_validator() {
        return SchemaCheckResult {
            available: false,
            note: Some(reason),
            ..SchemaCheckResult::default()
        };
    }

    let orig_res = cached_orig.get_or_insert_with(|| {
        session
            .validate_file(original, timeout)
            .or_else(|_| validate_ooxml_oneshot(original, timeout))
    });
    let orig_rep = match orig_res {
        Ok(rep) => rep,
        Err(err) => {
            return SchemaCheckResult {
                available: true,
                note: Some(format!("original validation failed: {err}")),
                ..SchemaCheckResult::default()
            };
        }
    };
    let rt_rep = match session
        .validate_file(roundtrip, timeout)
        .or_else(|_| validate_ooxml_oneshot(roundtrip, timeout))
    {
        Ok(rep) => rep,
        Err(err) => {
            return SchemaCheckResult {
                available: true,
                note: Some(format!("roundtrip validation failed: {err}")),
                original_errors: orig_rep.error_count,
                roundtrip_errors: 1,
                new_errors: 1,
                sample_new_errors: vec![SchemaErrorEntry {
                    id: "ValidatorFailure".to_owned(),
                    part: String::new(),
                    path: String::new(),
                    description: err,
                }],
            };
        }
    };

    let (new_errors, sample_new_errors, note) = diff_validator_reports(orig_rep, &rt_rep);

    SchemaCheckResult {
        available: true,
        note,
        original_errors: orig_rep.error_count,
        roundtrip_errors: rt_rep.error_count,
        new_errors,
        sample_new_errors,
    }
}

fn validate_ooxml_oneshot(docx: &Path, timeout: Duration) -> Result<ValidatorJsonReport, String> {
    let dll = ensure_ooxml_validator()?;
    run_ooxml_validator(&dll, docx, timeout)
}

fn run_ooxml_validator(
    dll: &Path,
    docx: &Path,
    timeout: Duration,
) -> Result<ValidatorJsonReport, String> {
    let mut cmd = Command::new("dotnet");
    cmd.arg(dll).arg(docx);
    let out = run_with_timeout(&mut cmd, timeout)
        .map_err(|err| format!("OoxmlValidator execution failed: {err}"))?;
    if out.exit_code != 0 {
        return Err(format!(
            "OoxmlValidator exited {}: {}",
            out.exit_code,
            out.stderr.trim()
        ));
    }
    serde_json::from_str::<ValidatorJsonReport>(out.stdout.trim())
        .map_err(|err| format!("invalid OoxmlValidator JSON: {err}"))
}

fn normalize_schema_rule_id(id: &str) -> &str {
    match id {
        "Sch_UnexpectedElementContentExpectingComplex"
        | "Sch_InvalidElementContentExpectingComplex" => "Sch_ElementContent",
        other => other,
    }
}

/// Computes newly introduced schema errors from two [`ValidatorJsonReport`] snapshots,
/// preferring exact full-package `signature_counts` multisets when emitted by `OoxmlValidator`.
pub fn diff_validator_reports(
    orig: &ValidatorJsonReport,
    rt: &ValidatorJsonReport,
) -> (usize, Vec<SchemaErrorEntry>, Option<String>) {
    if !orig.signature_counts.is_empty() || !rt.signature_counts.is_empty() {
        let mut orig_counts: BTreeMap<(&str, &str, &str), usize> = BTreeMap::new();
        for sig in &orig.signature_counts {
            *orig_counts
                .entry((
                    normalize_schema_rule_id(&sig.id),
                    sig.part.as_str(),
                    sig.path.as_str(),
                ))
                .or_insert(0) += sig.count;
        }

        let mut new_count = 0usize;
        let mut samples = Vec::new();
        for sig in &rt.signature_counts {
            let key = (
                normalize_schema_rule_id(&sig.id),
                sig.part.as_str(),
                sig.path.as_str(),
            );
            let matched = orig_counts.get_mut(&key).map_or(0, |avail| {
                let take = (*avail).min(sig.count);
                *avail -= take;
                take
            });
            let added = sig.count.saturating_sub(matched);
            if added > 0 {
                new_count += added;
                if samples.len() < 25 {
                    samples.push(SchemaErrorEntry {
                        id: sig.id.clone(),
                        part: sig.part.clone(),
                        path: sig.path.clone(),
                        description: sig.sample_description.clone(),
                    });
                }
            }
        }
        let adjusted = if rt.error_count > orig.error_count {
            new_count.max(rt.error_count - orig.error_count)
        } else {
            new_count
        };
        let note = if orig.truncated || rt.truncated {
            Some("validator signature list truncated at safety cap".to_owned())
        } else {
            None
        };
        return (adjusted, samples, note);
    }

    let (new_errors, sample_new_errors) = diff_schema_errors(&orig.errors, &rt.errors);
    let adjusted_new = if rt.error_count > orig.error_count {
        new_errors.max(rt.error_count - orig.error_count)
    } else {
        new_errors
    };
    (adjusted_new, sample_new_errors, None)
}

/// Computes newly introduced schema errors using `(normalized_id, part, path)` multiset subtraction.
pub fn diff_schema_errors(
    original: &[SchemaErrorEntry],
    roundtrip: &[SchemaErrorEntry],
) -> (usize, Vec<SchemaErrorEntry>) {
    let mut orig_counts: BTreeMap<(&str, &str, &str), usize> = BTreeMap::new();
    for item in original {
        *orig_counts
            .entry((
                normalize_schema_rule_id(&item.id),
                item.part.as_str(),
                item.path.as_str(),
            ))
            .or_insert(0) += 1;
    }

    let mut new_count = 0usize;
    let mut samples = Vec::new();
    for item in roundtrip {
        let key = (
            normalize_schema_rule_id(&item.id),
            item.part.as_str(),
            item.path.as_str(),
        );
        if let Some(count) = orig_counts.get_mut(&key)
            && *count > 0
        {
            *count -= 1;
            continue;
        }
        new_count += 1;
        if samples.len() < 25 {
            samples.push(item.clone());
        }
    }

    (new_count, samples)
}

fn validate_odt_pair(original: &Path, roundtrip: &Path) -> SchemaCheckResult {
    let orig_errs = validate_odt_container(original);
    let rt_errs = validate_odt_container(roundtrip);
    let (new_errors, sample_new_errors) = diff_schema_errors(&orig_errs, &rt_errs);
    SchemaCheckResult {
        available: true,
        note: Some("ODF container + XML well-formedness check".to_owned()),
        original_errors: orig_errs.len(),
        roundtrip_errors: rt_errs.len(),
        new_errors,
        sample_new_errors,
    }
}

/// Validates basic ODF package rules (`mimetype` first & stored uncompressed, core XML well-formed).
pub fn validate_odt_container(path: &Path) -> Vec<SchemaErrorEntry> {
    let Ok(bytes) = fs::read(path) else {
        return vec![SchemaErrorEntry {
            id: "OdfReadFailed".to_owned(),
            part: path.display().to_string(),
            path: String::new(),
            description: "failed to read ODT bytes".to_owned(),
        }];
    };
    validate_odt_bytes(&bytes)
}

/// Validates basic ODF package invariants directly from bytes.
pub fn validate_odt_bytes(bytes: &[u8]) -> Vec<SchemaErrorEntry> {
    let cursor = std::io::Cursor::new(bytes);
    let mut archive = match ZipArchive::new(cursor) {
        Ok(zip) => zip,
        Err(err) => {
            return vec![SchemaErrorEntry {
                id: "OdfInvalidZip".to_owned(),
                part: String::new(),
                path: String::new(),
                description: format!("invalid ZIP archive: {err}"),
            }];
        }
    };

    let mut errors = Vec::new();
    check_odt_mimetype(&mut archive, &mut errors);

    for xml_part in [
        "content.xml",
        "styles.xml",
        "meta.xml",
        "META-INF/manifest.xml",
    ] {
        check_xml_entry(
            &mut archive,
            xml_part,
            xml_part == "content.xml" || xml_part == "META-INF/manifest.xml",
            &mut errors,
        );
    }

    errors
}

fn check_odt_mimetype(
    archive: &mut ZipArchive<std::io::Cursor<&[u8]>>,
    errors: &mut Vec<SchemaErrorEntry>,
) {
    if archive.is_empty() {
        errors.push(SchemaErrorEntry {
            id: "OdfEmptyArchive".to_owned(),
            part: String::new(),
            path: String::new(),
            description: "ODT archive has no entries".to_owned(),
        });
        return;
    }

    match archive.by_index(0) {
        Ok(mut first) => {
            let entry_name = first
                .name()
                .map(|s| s.into_owned())
                .unwrap_or_else(|_| "<invalid-name>".to_owned());
            if entry_name != "mimetype" {
                errors.push(SchemaErrorEntry {
                    id: "OdfMimetypeNotFirst".to_owned(),
                    part: entry_name.clone(),
                    path: String::new(),
                    description: format!("first zip entry must be `mimetype`, got `{entry_name}`"),
                });
            }
            if first.compression() != CompressionMethod::Stored {
                errors.push(SchemaErrorEntry {
                    id: "OdfMimetypeCompressed".to_owned(),
                    part: "mimetype".to_owned(),
                    path: String::new(),
                    description: "ODT `mimetype` entry must use Stored (uncompressed) method"
                        .to_owned(),
                });
            }
            let mut content = String::new();
            let _ = first.read_to_string(&mut content);
            if content.trim() != "application/vnd.oasis.opendocument.text" {
                errors.push(SchemaErrorEntry {
                    id: "OdfMimetypeValue".to_owned(),
                    part: "mimetype".to_owned(),
                    path: String::new(),
                    description: format!("unexpected ODT mimetype `{}`", content.trim()),
                });
            }
        }
        Err(err) => errors.push(SchemaErrorEntry {
            id: "OdfMimetypeUnreadable".to_owned(),
            part: "mimetype".to_owned(),
            path: String::new(),
            description: format!("failed reading entry 0: {err}"),
        }),
    }
}

fn check_xml_entry(
    archive: &mut ZipArchive<std::io::Cursor<&[u8]>>,
    name: &str,
    required: bool,
    errors: &mut Vec<SchemaErrorEntry>,
) {
    let mut entry = match archive.by_name(name) {
        Ok(e) => e,
        Err(_) => {
            if required {
                errors.push(SchemaErrorEntry {
                    id: "OdfMissingPart".to_owned(),
                    part: name.to_owned(),
                    path: String::new(),
                    description: format!("missing required ODT part `{name}`"),
                });
            }
            return;
        }
    };

    let mut xml_bytes = Vec::new();
    if let Err(err) = entry.read_to_end(&mut xml_bytes) {
        errors.push(SchemaErrorEntry {
            id: "OdfPartReadError".to_owned(),
            part: name.to_owned(),
            path: String::new(),
            description: format!("failed reading `{name}`: {err}"),
        });
        return;
    }

    let mut reader = Reader::from_reader(xml_bytes.as_slice());
    reader.config_mut().check_end_names = true;
    let mut depth = 0usize;
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Start(_)) => depth += 1,
            Ok(quick_xml::events::Event::End(_)) => depth = depth.saturating_sub(1),
            Ok(quick_xml::events::Event::Eof) => {
                if depth != 0 {
                    errors.push(SchemaErrorEntry {
                        id: "OdfMalformedXml".to_owned(),
                        part: name.to_owned(),
                        path: format!("offset:{}", reader.error_position()),
                        description: format!("unclosed XML element(s) in `{name}`"),
                    });
                }
                break;
            }
            Ok(_) => {}
            Err(err) => {
                errors.push(SchemaErrorEntry {
                    id: "OdfMalformedXml".to_owned(),
                    part: name.to_owned(),
                    path: format!("offset:{}", reader.error_position()),
                    description: format!("malformed XML in `{name}`: {err}"),
                });
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests;
