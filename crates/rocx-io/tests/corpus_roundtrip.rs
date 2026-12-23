#![forbid(unsafe_code)]

//! Load/save round-trip survival validation over the external file-format corpus.
//!
//! Every corpus file whose extension belongs to a Rocx format with both an importer and an
//! exporter is loaded through the [`FormatRegistry`], saved back in the same format, and loaded
//! again. The document must survive: the semantic digest (text, paragraph and run properties,
//! structure of every modeled part) of the reloaded document must equal that of the first load.
//! Byte-identical saves are reported separately. Encrypted and password-protected files are
//! skipped.
//!
//! The corpus (`../rocx-data/test-corpus`) is not tracked by Git and
//! holds thousands of files, so the corpus tests are `#[ignore]`d. Run them with:
//!
//! `cargo test -p rocx-io --release --test corpus_roundtrip -- --ignored --nocapture`
//!
//! Environment variables:
//! - `ROCX_CORPUS_DIR`: corpus directory (default `../rocx-data/test-corpus`).
//! - `ROCX_CORPUS_REPORT_DIR`: isolated report directory for verification runs.
//! - `ROCX_CORPUS_FILTER`: only process files whose name contains this substring.
//! - `ROCX_CORPUS_LIMIT`: process at most this many files per format.
//! - `ROCX_CORPUS_TRACE`: when set, log every file before processing it, to attribute process
//!   aborts (allocation failure, stack overflow) that cannot be caught and skip the report.
//! - `ROCX_CORPUS_THREADS`: worker count (default: available parallelism); use `1` with
//!   `ROCX_CORPUS_TRACE` so the last started file is the one that aborted the process.
//!
//! Each run writes a tab-separated report per format to `target/corpus-roundtrip/<format>.tsv`.

use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fs;
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_io::{
    ExportContext, ExportOptions, FormatId, FormatRegistry, ImportOptions, IoError,
    TemplateOpenMode,
};
use rocx_store::{OoxmlPackage, diff_semantic_digests, semantic_digest};

/// Worker stack size; deeply nested inputs must not overflow the default test-thread stack.
const WORKER_STACK_BYTES: usize = 64 * 1024 * 1024;
/// Interval at which the watchdog checks for long-running files.
const WATCHDOG_TICK: Duration = Duration::from_millis(500);
/// Files processed longer than this are reported as possibly hanging.
const SLOW_FILE_THRESHOLD: Duration = Duration::from_secs(60);
/// Progress is printed every this many completed files.
const PROGRESS_INTERVAL: usize = 250;
/// Maximum number of failures listed in the assertion message.
const MAX_LISTED_FAILURES: usize = 25;

/// Result of round-tripping one file.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    /// Saved bytes equal the original bytes.
    Identical,
    /// The reloaded document is semantically equal to the first load.
    Survived,
    /// The importer reported an encrypted or password-protected container (skipped).
    Encrypted,
    /// The file could not be read from disk.
    ReadFailed(String),
    /// No registered codec recognized the bytes.
    Unrecognized,
    /// The importer rejected the file.
    ImportFailed(String),
    /// The exporter failed to save the imported document.
    ExportFailed(String),
    /// The importer rejected the bytes Rocx saved.
    ReloadFailed(String),
    /// The reloaded document differs semantically from the first load.
    Changed {
        /// Number of semantic differences.
        differences: usize,
        /// Path and before/after values of the first difference.
        first: String,
    },
    /// Import or export panicked.
    Panicked(String),
}

impl Outcome {
    /// Returns `true` for outcomes that satisfy the corpus requirement.
    fn is_success(&self) -> bool {
        matches!(self, Self::Identical | Self::Survived | Self::Encrypted)
    }

    /// Short stable label used in summaries and reports.
    fn label(&self) -> &'static str {
        match self {
            Self::Identical => "identical",
            Self::Survived => "survived",
            Self::Encrypted => "encrypted-skipped",
            Self::ReadFailed(_) => "read-failed",
            Self::Unrecognized => "unrecognized",
            Self::ImportFailed(_) => "import-failed",
            Self::ExportFailed(_) => "export-failed",
            Self::ReloadFailed(_) => "reload-failed",
            Self::Changed { .. } => "changed",
            Self::Panicked(_) => "panicked",
        }
    }
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadFailed(msg)
            | Self::ImportFailed(msg)
            | Self::ExportFailed(msg)
            | Self::ReloadFailed(msg)
            | Self::Panicked(msg) => write!(f, "{}: {msg}", self.label()),
            Self::Changed { differences, first } => {
                write!(
                    f,
                    "changed: {differences} semantic difference(s), first: {first}"
                )
            }
            _ => f.write_str(self.label()),
        }
    }
}

/// Loads and saves documents through the built-in codecs.
struct RoundTripper {
    registry: FormatRegistry,
    fonts: FontRegistry,
}

impl RoundTripper {
    /// Creates a round-tripper with every built-in codec and the bundled fonts.
    fn new() -> Self {
        Self {
            registry: FormatRegistry::with_builtin_codecs(),
            fonts: FontRegistry::new(DiscoveryMode::BundledOnly),
        }
    }

    /// Loads `bytes`, saves them in the detected format, reloads, and compares; never panics.
    fn round_trip(&self, bytes: &[u8], extension: &str) -> Outcome {
        catch_unwind(AssertUnwindSafe(|| {
            self.round_trip_unguarded(bytes, extension)
        }))
        .unwrap_or_else(|payload| Outcome::Panicked(panic_message(payload.as_ref())))
    }

    fn round_trip_unguarded(&self, bytes: &[u8], extension: &str) -> Outcome {
        let Some(format) = self.registry.detect_format(bytes, Some(extension), None) else {
            return Outcome::Unrecognized;
        };

        let loaded = match self.load(&format, bytes) {
            Ok(package) => package,
            Err(err) if err.is_encrypted_document() => return Outcome::Encrypted,
            Err(err) => return Outcome::ImportFailed(err.to_string()),
        };
        let saved = match self.save(&format, &loaded) {
            Ok(saved) => saved,
            Err(err) => return Outcome::ExportFailed(err.to_string()),
        };

        if saved == bytes {
            return Outcome::Identical;
        }

        match self.load(&format, &saved) {
            // PDF import reconstructs paragraphs from the page layout, which cannot be a fixed
            // point; for PDF only the document text has to survive.
            Ok(reloaded) if format == FormatId::Pdf => compare_text(&loaded, &reloaded),
            Ok(reloaded) => compare_documents(&loaded, &reloaded),
            Err(err) => Outcome::ReloadFailed(err.to_string()),
        }
    }

    fn load(&self, format: &FormatId, bytes: &[u8]) -> Result<OoxmlPackage, IoError> {
        // Templates must stay templates: opening them as new documents would change the package.
        let opts = ImportOptions {
            template_open_mode: TemplateOpenMode::EditTemplate,
            ..ImportOptions::default()
        };

        Ok(self.registry.import_bytes(format, bytes, &opts)?.package)
    }

    fn save(&self, format: &FormatId, package: &OoxmlPackage) -> Result<Vec<u8>, IoError> {
        let ctx = ExportContext {
            package,
            layout: None,
            fonts: Some(&self.fonts),
        };

        Ok(self
            .registry
            .export_bytes(format, &ctx, &ExportOptions::default())?
            .bytes)
    }

    /// Reads `path` and round-trips its bytes using the file extension as the format hint.
    fn round_trip_file(&self, path: &Path) -> Outcome {
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(err) => return Outcome::ReadFailed(err.to_string()),
        };
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default();

        self.round_trip(&bytes, extension)
    }
}

/// Compares the semantic digests of the first load and the reload of the saved bytes.
fn compare_documents(loaded: &OoxmlPackage, reloaded: &OoxmlPackage) -> Outcome {
    let differences = diff_semantic_digests(&semantic_digest(loaded), &semantic_digest(reloaded));

    match differences.first() {
        None => Outcome::Survived,
        Some(first) => Outcome::Changed {
            differences: differences.len(),
            first: format!("{}: {} -> {}", first.path, first.before, first.after),
        },
    }
}

/// Returns the text of every story with whitespace runs (including paragraph breaks) collapsed.
fn normalized_text(package: &OoxmlPackage) -> String {
    let digest = semantic_digest(package);
    let joined = digest
        .stories
        .iter()
        .flat_map(|story| story.paragraphs.iter())
        .map(|paragraph| paragraph.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");

    joined.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Compares only the normalized text of the first load and the reload.
fn compare_text(loaded: &OoxmlPackage, reloaded: &OoxmlPackage) -> Outcome {
    let before = normalized_text(loaded);
    let after = normalized_text(reloaded);
    let Some(offset) = before
        .chars()
        .zip(after.chars())
        .position(|(a, b)| a != b)
        .or_else(|| {
            (before.chars().count() != after.chars().count())
                .then(|| before.chars().count().min(after.chars().count()))
        })
    else {
        return Outcome::Survived;
    };
    let excerpt = |text: &str| {
        text.chars()
            .skip(offset.saturating_sub(20))
            .take(60)
            .collect::<String>()
    };

    Outcome::Changed {
        differences: 1,
        first: format!(
            "text at char {offset}: {:?} -> {:?}",
            excerpt(&before),
            excerpt(&after)
        ),
    }
}
fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(msg) = payload.downcast_ref::<&str>() {
        return (*msg).to_owned();
    }

    if let Some(msg) = payload.downcast_ref::<String>() {
        return msg.clone();
    }

    "non-string panic payload".to_owned()
}

/// Maps a file extension to the Rocx format that claims it, mirroring the registry rules.
fn format_for_extension(extension: &str) -> Option<FormatId> {
    match extension.to_ascii_lowercase().as_str() {
        "docx" => Some(FormatId::Docx),
        "dotx" => Some(FormatId::Dotx),
        "odt" => Some(FormatId::Odt),
        "fodt" => Some(FormatId::Fodt),
        "md" | "markdown" => Some(FormatId::Markdown),
        "pdf" => Some(FormatId::Pdf),
        "rtf" => Some(FormatId::Rtf),
        "txt" => Some(FormatId::PlainText),
        "html" | "htm" => Some(FormatId::Html),
        "epub" => Some(FormatId::Epub),
        _ => None,
    }
}

/// Narrows which corpus files are processed.
#[derive(Debug, Clone, Default)]
struct CorpusSelection {
    /// Only file names containing this substring are kept.
    filter: Option<String>,
    /// At most this many files are kept, after sorting.
    limit: Option<usize>,
}

impl CorpusSelection {
    /// Reads `ROCX_CORPUS_FILTER` and `ROCX_CORPUS_LIMIT`.
    fn from_env() -> Self {
        Self {
            filter: std::env::var("ROCX_CORPUS_FILTER")
                .ok()
                .filter(|f| !f.is_empty()),
            limit: std::env::var("ROCX_CORPUS_LIMIT")
                .ok()
                .and_then(|value| value.trim().parse().ok()),
        }
    }

    fn accepts(&self, path: &Path, format: &FormatId) -> bool {
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default();

        if format_for_extension(extension).as_ref() != Some(format) {
            return false;
        }

        self.filter.as_deref().is_none_or(|filter| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.contains(filter))
        })
    }
}

/// Recursively collects the sorted files of `format` below `root`.
fn collect_corpus_files(
    root: &Path,
    format: &FormatId,
    selection: &CorpusSelection,
) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];

    while let Some(dir) = pending.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };

        for path in entries.flatten().map(|entry| entry.path()) {
            if path.is_dir() {
                pending.push(path);
            } else if selection.accepts(&path, format) {
                files.push(path);
            }
        }
    }

    files.sort();
    if let Some(limit) = selection.limit {
        files.truncate(limit);
    }

    files
}

/// Round-trip result of one corpus file.
#[derive(Debug, Clone)]
struct FileResult {
    path: PathBuf,
    outcome: Outcome,
    elapsed: Duration,
}

/// State shared by the corpus workers and the watchdog.
struct RunState<'a> {
    files: &'a [PathBuf],
    tripper: &'a RoundTripper,
    trace: bool,
    next: AtomicUsize,
    completed: AtomicUsize,
    done: AtomicBool,
    active: Vec<Mutex<Option<(usize, Instant)>>>,
    results: Mutex<Vec<FileResult>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Round-trips `files` on all available cores and returns the results in input order.
fn run_parallel(files: &[PathBuf], tripper: &RoundTripper) -> Vec<FileResult> {
    let workers = std::env::var("ROCX_CORPUS_THREADS")
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or_else(|| thread::available_parallelism().map_or(1, NonZeroUsize::get))
        .clamp(1, files.len().max(1));
    let state = RunState {
        files,
        tripper,
        trace: std::env::var_os("ROCX_CORPUS_TRACE").is_some(),
        next: AtomicUsize::new(0),
        completed: AtomicUsize::new(0),
        done: AtomicBool::new(false),
        active: (0..workers).map(|_| Mutex::new(None)).collect(),
        results: Mutex::new(Vec::with_capacity(files.len())),
    };

    thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .map(|slot| {
                let state = &state;
                thread::Builder::new()
                    .name(format!("corpus-worker-{slot}"))
                    .stack_size(WORKER_STACK_BYTES)
                    .spawn_scoped(scope, move || worker_loop(state, slot))
                    .expect("spawn corpus worker")
            })
            .collect();
        scope.spawn(|| watchdog(&state));

        for handle in handles {
            handle
                .join()
                .expect("corpus worker panicked outside a round trip");
        }

        state.done.store(true, Ordering::Release);
    });

    let mut results = state
        .results
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner);
    results.sort_by(|a, b| a.path.cmp(&b.path));

    results
}

fn worker_loop(state: &RunState<'_>, slot: usize) {
    loop {
        let index = state.next.fetch_add(1, Ordering::Relaxed);
        let Some(path) = state.files.get(index) else {
            break;
        };

        // Process aborts (allocation failure, stack overflow) skip the report; tracing names the culprit.
        if state.trace {
            eprintln!("[corpus] start `{}`", path.display());
        }

        let started = Instant::now();
        *lock(&state.active[slot]) = Some((index, started));
        let outcome = state.tripper.round_trip_file(path);
        *lock(&state.active[slot]) = None;

        if state.trace {
            eprintln!("[corpus] done `{}`: {}", path.display(), outcome.label());
        }

        lock(&state.results).push(FileResult {
            path: path.clone(),
            outcome,
            elapsed: started.elapsed(),
        });

        let completed = state.completed.fetch_add(1, Ordering::Relaxed) + 1;
        if completed.is_multiple_of(PROGRESS_INTERVAL) {
            eprintln!("[corpus] {completed}/{} files processed", state.files.len());
        }
    }
}

/// Reports files that run longer than [`SLOW_FILE_THRESHOLD`] so hangs can be attributed.
fn watchdog(state: &RunState<'_>) {
    let mut reported: HashSet<usize> = HashSet::new();

    while !state.done.load(Ordering::Acquire) {
        thread::sleep(WATCHDOG_TICK);

        for slot in &state.active {
            let Some((index, started)) = *lock(slot) else {
                continue;
            };

            if started.elapsed() > SLOW_FILE_THRESHOLD && reported.insert(index) {
                eprintln!(
                    "[corpus] still processing `{}` after {}s",
                    state.files[index].display(),
                    started.elapsed().as_secs()
                );
            }
        }
    }
}

/// Replaces report field separators so every result stays on one TSV line.
fn sanitize_field(value: &str) -> String {
    value.replace(['\t', '\r', '\n'], " ")
}

/// Renders the per-file report as tab-separated lines.
fn render_report(results: &[FileResult]) -> String {
    let mut report = String::from("outcome\tmillis\tpath\tdetail\n");

    for result in results {
        report.push_str(&format!(
            "{}\t{}\t{}\t{}\n",
            result.outcome.label(),
            result.elapsed.as_millis(),
            sanitize_field(&result.path.display().to_string()),
            sanitize_field(&result.outcome.to_string()),
        ));
    }

    report
}

/// Counts results per outcome label, rendered as `label=count` pairs.
fn summarize(results: &[FileResult]) -> String {
    let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();

    for result in results {
        *counts.entry(result.outcome.label()).or_default() += 1;
    }

    counts
        .iter()
        .map(|(label, count)| format!("{label}={count}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn corpus_dir() -> PathBuf {
    std::env::var_os("ROCX_CORPUS_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace_root().join("../rocx-data/test-corpus"))
}

fn report_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("ROCX_CORPUS_REPORT_DIR") {
        return PathBuf::from(dir);
    }
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| workspace_root().join("target"))
        .join("corpus-roundtrip")
}

fn write_report(format: &FormatId, results: &[FileResult]) -> PathBuf {
    let dir = report_dir();
    let path = dir.join(format!("{}.tsv", format.as_str()));

    fs::create_dir_all(&dir).expect("create corpus report directory");
    fs::write(&path, render_report(results)).expect("write corpus report");

    path
}

/// Round-trips every corpus file of `format` and fails listing each file that did not survive.
fn assert_corpus_round_trips(format: FormatId) {
    let dir = corpus_dir();
    assert!(
        dir.is_dir(),
        "corpus directory `{}` not found. Set ROCX_CORPUS_DIR to an existing corpus",
        dir.display()
    );

    let files = collect_corpus_files(&dir, &format, &CorpusSelection::from_env());
    if files.is_empty() {
        eprintln!(
            "[corpus] {} selected=0 in `{}`",
            format.as_str(),
            dir.display()
        );
        return;
    }

    let tripper = RoundTripper::new();
    let results = run_parallel(&files, &tripper);
    let report = write_report(&format, &results);
    let summary = summarize(&results);
    eprintln!(
        "[corpus] {}: {summary}; report: {}",
        format.as_str(),
        report.display()
    );

    let failures: Vec<&FileResult> = results.iter().filter(|r| !r.outcome.is_success()).collect();
    let listed: Vec<String> = failures
        .iter()
        .take(MAX_LISTED_FAILURES)
        .map(|r| format!("  {}: {}", r.path.display(), r.outcome))
        .collect();

    assert!(
        failures.is_empty(),
        "{} of {} `{}` files did not survive load, save and reload ({summary}); full report: {}\n{}",
        failures.len(),
        results.len(),
        format.as_str(),
        report.display(),
        listed.join("\n")
    );
}

#[test]
#[ignore = "requires the external corpus in ../rocx-data/test-corpus; run with --ignored"]
fn corpus_docx_files_survive_round_trip() {
    assert_corpus_round_trips(FormatId::Docx);
}

#[test]
#[ignore = "requires the external corpus in ../rocx-data/test-corpus; run with --ignored"]
fn corpus_dotx_files_survive_round_trip() {
    assert_corpus_round_trips(FormatId::Dotx);
}

#[test]
#[ignore = "requires the external corpus in ../rocx-data/test-corpus; run with --ignored"]
fn corpus_odt_files_survive_round_trip() {
    assert_corpus_round_trips(FormatId::Odt);
}

#[test]
#[ignore = "requires the external corpus in ../rocx-data/test-corpus; run with --ignored"]
fn corpus_markdown_files_survive_round_trip() {
    assert_corpus_round_trips(FormatId::Markdown);
}

#[test]
#[ignore = "requires the external corpus in ../rocx-data/test-corpus; run with --ignored"]
fn corpus_pdf_files_survive_round_trip() {
    assert_corpus_round_trips(FormatId::Pdf);
}

#[test]
#[ignore = "requires the external corpus in ../rocx-data/test-corpus; run with --ignored"]
fn corpus_rtf_files_survive_round_trip() {
    assert_corpus_round_trips(FormatId::Rtf);
}

#[test]
#[ignore = "requires the external corpus in ../rocx-data/test-corpus; run with --ignored"]
fn corpus_plain_text_files_survive_round_trip() {
    assert_corpus_round_trips(FormatId::PlainText);
}

#[test]
#[ignore = "requires the external corpus in ../rocx-data/test-corpus; run with --ignored"]
fn corpus_html_files_survive_round_trip() {
    assert_corpus_round_trips(FormatId::Html);
}

#[test]
#[ignore = "requires the external corpus in ../rocx-data/test-corpus; run with --ignored"]
fn corpus_epub_files_survive_round_trip() {
    assert_corpus_round_trips(FormatId::Epub);
}

// ---------------------------------------------------------------------------------------------
// Harness unit tests (always run, no corpus required).
// ---------------------------------------------------------------------------------------------

const OLE2_MAGIC: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0x00, 0x00];

/// Temporary directory removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "rocx_corpus_roundtrip_{name}_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");

        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Bytes Rocx itself saved for a blank document; loading and saving them must be a fixed point.
fn rocx_saved_blank_docx(tripper: &RoundTripper) -> Vec<u8> {
    let package = OoxmlPackage::new_blank();
    let ctx = ExportContext {
        package: &package,
        layout: None,
        fonts: None,
    };

    tripper
        .registry
        .export_bytes(&FormatId::Docx, &ctx, &ExportOptions::default())
        .expect("export blank docx")
        .bytes
}

/// Loads `text` as a plain-text document.
fn plain_text_package(tripper: &RoundTripper, text: &str) -> OoxmlPackage {
    tripper
        .load(&FormatId::PlainText, text.as_bytes())
        .expect("load plain text")
}

#[test]
fn compare_documents_reports_survival_and_semantic_changes() {
    let tripper = RoundTripper::new();
    let hello = plain_text_package(&tripper, "Hello\n");
    let outcome = compare_documents(&hello, &plain_text_package(&tripper, "Goodbye\n"));

    assert_eq!(compare_documents(&hello, &hello.clone()), Outcome::Survived);
    let Outcome::Changed { differences, first } = outcome else {
        panic!("different text must be a semantic change, got {outcome}");
    };
    assert!(differences >= 1);
    assert!(
        first.contains("Hello") && first.contains("Goodbye"),
        "{first}"
    );
}

#[test]
fn compare_text_ignores_paragraph_breaks_and_reports_text_changes() {
    let tripper = RoundTripper::new();
    let split = plain_text_package(&tripper, "Hello\nbrave  world\n");
    let joined = plain_text_package(&tripper, "Hello brave world\n");
    let outcome = compare_text(
        &split,
        &plain_text_package(&tripper, "Hello brave new world\n"),
    );

    assert_eq!(normalized_text(&split), "Hello brave world");
    assert_eq!(compare_text(&split, &joined), Outcome::Survived);
    let Outcome::Changed { first, .. } = outcome else {
        panic!("added text must be a change, got {outcome}");
    };
    assert!(first.starts_with("text at char 12:"), "{first}");
}

#[test]
fn format_for_extension_maps_aliases_case_insensitively_and_rejects_others() {
    assert_eq!(format_for_extension("DOCX"), Some(FormatId::Docx));
    assert_eq!(format_for_extension("dotx"), Some(FormatId::Dotx));
    assert_eq!(format_for_extension("Odt"), Some(FormatId::Odt));
    assert_eq!(format_for_extension("FODT"), Some(FormatId::Fodt));
    assert_eq!(format_for_extension("markdown"), Some(FormatId::Markdown));
    assert_eq!(format_for_extension("md"), Some(FormatId::Markdown));
    assert_eq!(format_for_extension("pdf"), Some(FormatId::Pdf));
    assert_eq!(format_for_extension("rtf"), Some(FormatId::Rtf));
    assert_eq!(format_for_extension("TXT"), Some(FormatId::PlainText));
    assert_eq!(format_for_extension("htm"), Some(FormatId::Html));
    assert_eq!(format_for_extension("html"), Some(FormatId::Html));
    assert_eq!(format_for_extension("epub"), Some(FormatId::Epub));
    assert_eq!(format_for_extension("doc"), None);
    assert_eq!(format_for_extension("xls"), None);
    assert_eq!(format_for_extension("pdf005"), None);
    assert_eq!(format_for_extension(""), None);
}

#[test]
fn outcome_success_covers_identical_survived_and_encrypted_only() {
    assert!(Outcome::Identical.is_success());
    assert!(Outcome::Survived.is_success());
    assert!(Outcome::Encrypted.is_success());
    assert!(!Outcome::Unrecognized.is_success());
    assert!(!Outcome::ReadFailed("x".to_owned()).is_success());
    assert!(!Outcome::ImportFailed("x".to_owned()).is_success());
    assert!(!Outcome::ExportFailed("x".to_owned()).is_success());
    assert!(!Outcome::ReloadFailed("x".to_owned()).is_success());
    assert!(!Outcome::Panicked("x".to_owned()).is_success());
    assert!(
        !Outcome::Changed {
            differences: 1,
            first: "x".to_owned(),
        }
        .is_success()
    );
}

#[test]
fn outcome_display_includes_details() {
    assert_eq!(Outcome::Identical.to_string(), "identical");
    assert_eq!(Outcome::Survived.to_string(), "survived");
    assert_eq!(
        Outcome::ImportFailed("bad zip".to_owned()).to_string(),
        "import-failed: bad zip"
    );
    assert_eq!(
        Outcome::ReloadFailed("bad xml".to_owned()).to_string(),
        "reload-failed: bad xml"
    );
    assert_eq!(
        Outcome::Changed {
            differences: 3,
            first: "word/document.xml.p[0].text: \"a\" -> \"b\"".to_owned(),
        }
        .to_string(),
        "changed: 3 semantic difference(s), first: word/document.xml.p[0].text: \"a\" -> \"b\""
    );
}

#[test]
fn panic_message_extracts_str_and_string_payloads() {
    let str_payload: Box<dyn std::any::Any + Send> = Box::new("boom");
    let string_payload: Box<dyn std::any::Any + Send> = Box::new(String::from("bang"));
    let other_payload: Box<dyn std::any::Any + Send> = Box::new(42_u32);

    assert_eq!(panic_message(str_payload.as_ref()), "boom");
    assert_eq!(panic_message(string_payload.as_ref()), "bang");
    assert_eq!(
        panic_message(other_payload.as_ref()),
        "non-string panic payload"
    );
}

#[test]
fn round_trip_skips_encrypted_ole2_containers() {
    let tripper = RoundTripper::new();

    assert_eq!(tripper.round_trip(OLE2_MAGIC, "docx"), Outcome::Encrypted);
    assert_eq!(tripper.round_trip(OLE2_MAGIC, "odt"), Outcome::Encrypted);
}

#[test]
fn round_trip_reports_unrecognized_bytes() {
    let tripper = RoundTripper::new();

    assert_eq!(
        tripper.round_trip(&[0x80, 0x81, 0xFF], "txt"),
        Outcome::Unrecognized
    );
    assert_eq!(tripper.round_trip(OLE2_MAGIC, "xls"), Outcome::Unrecognized);
    assert_eq!(
        tripper.round_trip(b"%!PS-Adobe-3.0", "ps"),
        Outcome::Unrecognized
    );
}

#[test]
fn round_trip_reports_import_failures() {
    let tripper = RoundTripper::new();
    let outcome = tripper.round_trip(b"PK\x03\x04truncated zip", "docx");

    assert!(matches!(outcome, Outcome::ImportFailed(_)), "{outcome}");
}

#[test]
fn round_trip_accepts_rewritten_rtf_that_survives_reload() {
    let tripper = RoundTripper::new();

    assert_eq!(
        tripper.round_trip(b"{\\rtf1 Hello}", "rtf"),
        Outcome::Survived
    );
}

#[test]
fn round_trip_accepts_docx_saved_by_rocx() {
    let tripper = RoundTripper::new();
    let saved = rocx_saved_blank_docx(&tripper);

    assert_eq!(tripper.round_trip(&saved, "docx"), Outcome::Identical);
}

#[test]
fn collect_corpus_files_filters_by_format_recursively_with_filter_and_limit() {
    let temp = TempDir::new("collect");
    let nested = temp.0.join("nested");
    fs::create_dir_all(&nested).expect("create nested dir");
    for name in ["b.docx", "a.DOCX", "c.doc", "d.pdf005", "e.txt"] {
        fs::write(temp.0.join(name), b"x").expect("write file");
    }
    fs::write(nested.join("z.docx"), b"x").expect("write nested file");

    let all = collect_corpus_files(&temp.0, &FormatId::Docx, &CorpusSelection::default());
    let names: Vec<_> = all
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["a.DOCX", "b.docx", "z.docx"]);

    let filtered = CorpusSelection {
        filter: Some("b.".to_owned()),
        limit: None,
    };
    assert_eq!(
        collect_corpus_files(&temp.0, &FormatId::Docx, &filtered).len(),
        1
    );

    let limited = CorpusSelection {
        filter: None,
        limit: Some(2),
    };
    assert_eq!(
        collect_corpus_files(&temp.0, &FormatId::Docx, &limited).len(),
        2
    );

    let missing = temp.0.join("missing");
    assert!(
        collect_corpus_files(&missing, &FormatId::Docx, &CorpusSelection::default()).is_empty()
    );
}

#[test]
fn run_parallel_round_trips_every_file_in_sorted_order() {
    let temp = TempDir::new("parallel");
    let tripper = RoundTripper::new();
    let encrypted = temp.0.join("a-encrypted.docx");
    let rocx_saved = temp.0.join("b-rocx.docx");
    let invalid = temp.0.join("c-invalid.txt");
    let missing = temp.0.join("d-missing.docx");
    fs::write(&encrypted, OLE2_MAGIC).expect("write encrypted");
    fs::write(&rocx_saved, rocx_saved_blank_docx(&tripper)).expect("write docx");
    fs::write(&invalid, [0x80, 0x81, 0xFF]).expect("write invalid");

    let files = vec![
        invalid.clone(),
        missing.clone(),
        rocx_saved.clone(),
        encrypted.clone(),
    ];
    let results = run_parallel(&files, &tripper);
    let outcomes: Vec<_> = results
        .iter()
        .map(|r| (r.path.clone(), r.outcome.label()))
        .collect();

    assert_eq!(
        outcomes,
        [
            (encrypted, "encrypted-skipped"),
            (rocx_saved, "identical"),
            (invalid, "unrecognized"),
            (missing, "read-failed"),
        ]
    );
    assert_eq!(
        summarize(&results),
        "encrypted-skipped=1, identical=1, read-failed=1, unrecognized=1"
    );
    assert!(run_parallel(&[], &tripper).is_empty());
}

#[test]
fn render_report_writes_one_sanitized_line_per_result() {
    let results = [FileResult {
        path: PathBuf::from("dir/file.docx"),
        outcome: Outcome::ImportFailed("line one\nline\ttwo".to_owned()),
        elapsed: Duration::from_millis(7),
    }];

    assert_eq!(
        render_report(&results),
        "outcome\tmillis\tpath\tdetail\nimport-failed\t7\tdir/file.docx\timport-failed: line one line two\n"
    );
    assert_eq!(sanitize_field("a\tb\r\nc"), "a b  c");
}
