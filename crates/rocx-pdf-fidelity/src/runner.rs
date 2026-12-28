//! Multi-worker CLI runner with resumable `results.jsonl` checkpointing and watchdog logging.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use rocx_fidelity_core::engines::{
    EngineAvailability, EngineHandle, EngineKind, EngineRuntime, detect_engine,
};
use rocx_fidelity_core::schema::ValidatorSession;
use rocx_fidelity_core::telemetry::collect_telemetry_summary;
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_io::FormatRegistry;

use crate::args::{PDF_FIDELITY_HELP, PdfFidelityOptions, PdfTestMode, parse_pdf_fidelity_args};
use crate::baseline::{
    PdfBaselineFile, PdfCaseResult, PdfCaseVerdict, PdfThresholds, baseline_entry_from_case,
    load_pdf_baseline, save_pdf_baseline,
};
use crate::discovery::{DiscoveredPdf, discover_pdfs};
use crate::pipeline::{ImportBackend, PipelineShared, WorkerState, case_key, run_pdf_fixture};
use crate::report::{PdfFidelityReport, write_pdf_reports};

const WORKER_STACK_BYTES: usize = 64 * 1024 * 1024;
const WATCHDOG_TICK: Duration = Duration::from_millis(500);
const SLOW_FILE_THRESHOLD: Duration = Duration::from_secs(60);

/// CLI entrypoint for the standalone `rocx-pdf-fidelity` executable.
pub fn run_pdf_fidelity_cli<'a>(args: impl IntoIterator<Item = &'a str>) -> Result<(), String> {
    let opts = parse_pdf_fidelity_args(args)?;
    if opts.help {
        println!("{PDF_FIDELITY_HELP}");
        return Ok(());
    }
    let report = run_pdf_fidelity(&opts)?;
    println!(
        "pdf-fidelity: total={} passed={} skipped={} failed={} regressed={} debt={}",
        report.total_cases,
        report.passed,
        report.skipped,
        report.failed,
        report.regressed,
        report.parity_debt_cases
    );
    if !opts.update_baseline && (report.failed > 0 || report.regressed > 0) {
        return Err(format!(
            "pdf fidelity finished with {} failed and {} regressed case(s); report: {}",
            report.failed,
            report.regressed,
            opts.output_dir.join("index.html").display()
        ));
    }
    Ok(())
}

/// Runs the PDF fidelity suite according to `opts` and writes JSON/TSV/HTML reports.
pub fn run_pdf_fidelity(opts: &PdfFidelityOptions) -> Result<PdfFidelityReport, String> {
    let (pdfs, stats) = discover_pdfs(opts)?;
    if pdfs.is_empty() {
        return Err("no .pdf fixtures discovered".to_owned());
    }
    println!(
        "discovered {} pdf(s) (manifest_rows={}, duplicates_skipped={}, missing={})",
        stats.selected, stats.manifest_rows, stats.duplicates_skipped, stats.missing_files
    );

    let backend = resolve_import_backend(opts)?;
    let engines = resolve_engines(opts)?;
    let mut baseline = load_pdf_baseline(
        &opts.baseline_path,
        opts.baseline_explicit && !opts.update_baseline,
    )?;

    fs::create_dir_all(&opts.output_dir)
        .map_err(|err| format!("create output dir `{}`: {err}", opts.output_dir.display()))?;
    let work_root = opts.output_dir.join("_work");
    let log_dir = opts.output_dir.join("logs");
    let _ = fs::create_dir_all(&work_root);
    let _ = fs::create_dir_all(&log_dir);
    prepare_log_dir(&log_dir, opts.resume);

    let results_jsonl = opts.output_dir.join("results.jsonl");
    let resumed_map = if opts.resume {
        load_resumed_cases(&results_jsonl)?
    } else {
        BTreeMap::new()
    };
    let writer = Mutex::new(open_results_jsonl(&results_jsonl, opts.resume)?);

    let font_mode = if opts.bundled_fonts_only {
        DiscoveryMode::BundledOnly
    } else {
        DiscoveryMode::BundledAndSystem
    };
    let base_fonts = Arc::new(FontRegistry::new(font_mode));
    let diff_budget = Mutex::new(opts.max_diff_images);
    let telemetry_lock = Mutex::new(());
    let word_runtime = Mutex::new(EngineRuntime::default());
    let validator = Mutex::new(ValidatorSession::default());
    let sandbox_import_gate = Mutex::new(());

    let prewarm_timeout = Duration::from_secs(opts.timeout_secs);
    if opts.modes.contains(&PdfTestMode::DocxSchema) && opts.schema_check {
        let mut v = validator.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = v.prewarm(prewarm_timeout);
    }
    if opts.modes.contains(&PdfTestMode::DocxInterop)
        && let Some(word_eng) = engines.iter().find(|e| e.kind == EngineKind::Word)
    {
        let mut rt = word_runtime.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = rt.prewarm_word(word_eng, prewarm_timeout);
    }

    let shared = PipelineShared {
        opts,
        thresholds: PdfThresholds::from_opts(opts),
        backend: &backend,
        engines: &engines,
        baseline: &baseline,
        work_root: &work_root,
        log_dir: &log_dir,
        formats: FormatRegistry::with_builtin_codecs(),
        base_fonts,
        diff_budget: &diff_budget,
        telemetry_lock: &telemetry_lock,
        word_runtime: &word_runtime,
        validator: &validator,
        sandbox_import_gate: &sandbox_import_gate,
    };

    let cases = execute_parallel(&pdfs, &shared, &resumed_map, &writer)?;
    drop(writer);

    if opts.update_baseline {
        update_baseline_from_cases(&mut baseline, &cases);
        save_pdf_baseline(&opts.baseline_path, &baseline)?;
        println!("updated pdf baseline: {}", opts.baseline_path.display());
    }

    let telemetry = collect_telemetry_summary(&log_dir).unwrap_or_default();
    write_pdf_reports(&opts.output_dir, &cases, &telemetry)
}

fn execute_parallel(
    pdfs: &[DiscoveredPdf],
    shared: &PipelineShared<'_>,
    resumed_map: &BTreeMap<String, PdfCaseResult>,
    jsonl_writer: &Mutex<BufWriter<File>>,
) -> Result<Vec<PdfCaseResult>, String> {
    let worker_count = shared.opts.workers.clamp(1, pdfs.len().max(1));
    let next = AtomicUsize::new(0);
    let completed = AtomicUsize::new(0);
    let done = AtomicBool::new(false);
    let active: Vec<Mutex<Option<(usize, Instant)>>> =
        (0..worker_count).map(|_| Mutex::new(None)).collect();
    let collected: Mutex<Vec<PdfCaseResult>> = Mutex::new(Vec::new());
    let write_err: Mutex<Option<String>> = Mutex::new(None);

    let ctx = PoolContext {
        pdfs,
        shared,
        resumed_map,
        jsonl_writer,
        next: &next,
        completed: &completed,
        done: &done,
        active: &active,
        collected: &collected,
        write_err: &write_err,
    };

    let ctx_ref = &ctx;
    thread::scope(|scope| {
        let handles: Vec<_> = (0..worker_count)
            .map(|slot| {
                thread::Builder::new()
                    .name(format!("pdf-fidelity-{slot}"))
                    .stack_size(WORKER_STACK_BYTES)
                    .spawn_scoped(scope, move || worker_loop(slot, ctx_ref))
                    .expect("spawn pdf fidelity worker")
            })
            .collect();
        scope.spawn(move || watchdog(ctx_ref));
        for handle in handles {
            handle.join().expect("pdf fidelity worker panicked");
        }
        done.store(true, Ordering::Release);
    });

    if let Some(err) = write_err
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner)
    {
        return Err(err);
    }
    let mut cases = collected
        .into_inner()
        .unwrap_or_else(PoisonError::into_inner);
    cases.sort_by(|a, b| a.fixture.cmp(&b.fixture).then_with(|| a.key.cmp(&b.key)));
    Ok(cases)
}

struct PoolContext<'a> {
    pdfs: &'a [DiscoveredPdf],
    shared: &'a PipelineShared<'a>,
    resumed_map: &'a BTreeMap<String, PdfCaseResult>,
    jsonl_writer: &'a Mutex<BufWriter<File>>,
    next: &'a AtomicUsize,
    completed: &'a AtomicUsize,
    done: &'a AtomicBool,
    active: &'a [Mutex<Option<(usize, Instant)>>],
    collected: &'a Mutex<Vec<PdfCaseResult>>,
    write_err: &'a Mutex<Option<String>>,
}

fn worker_loop(slot: usize, ctx: &PoolContext<'_>) {
    let mut state = WorkerState::default();
    loop {
        let idx = ctx.next.fetch_add(1, Ordering::Relaxed);
        let Some(pdf) = ctx.pdfs.get(idx) else {
            break;
        };

        if let Some(cached) = collect_all_resumed(pdf, ctx.shared, ctx.resumed_map) {
            ctx.collected
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend(cached);
            continue;
        }

        *ctx.active[slot]
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((idx, Instant::now()));
        let results = run_pdf_fixture(pdf, ctx.shared, &mut state);
        *ctx.active[slot]
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;

        if let Err(err) = append_cases_jsonl(ctx.jsonl_writer, &results) {
            let mut slot_err = ctx.write_err.lock().unwrap_or_else(PoisonError::into_inner);
            if slot_err.is_none() {
                *slot_err = Some(err);
            }
        }
        let done_count = ctx.completed.fetch_add(1, Ordering::Relaxed) + 1;
        print_progress(done_count, ctx.pdfs.len(), pdf, &results);
        ctx.collected
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(results);
    }
}

fn collect_all_resumed(
    pdf: &DiscoveredPdf,
    shared: &PipelineShared<'_>,
    resumed: &BTreeMap<String, PdfCaseResult>,
) -> Option<Vec<PdfCaseResult>> {
    if resumed.is_empty() {
        return None;
    }
    let mut cached = Vec::new();
    for &mode in &shared.opts.modes {
        if mode == PdfTestMode::DocxInterop {
            for eng in shared.engines {
                let key = case_key(&pdf.id, eng.kind.as_str(), mode);
                cached.push(resumed.get(&key)?.clone());
            }
        } else {
            let key = case_key(&pdf.id, "rocx", mode);
            cached.push(resumed.get(&key)?.clone());
        }
    }
    Some(cached)
}

fn watchdog(ctx: &PoolContext<'_>) {
    let mut reported: Vec<usize> = Vec::new();
    while !ctx.done.load(Ordering::Acquire) {
        thread::sleep(WATCHDOG_TICK);
        for slot in ctx.active {
            let guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
            let Some((idx, started)) = *guard else {
                continue;
            };
            if started.elapsed() > SLOW_FILE_THRESHOLD && !reported.contains(&idx) {
                reported.push(idx);
                eprintln!(
                    "[pdf-fidelity] still processing `{}` after {}s",
                    ctx.pdfs[idx].id,
                    started.elapsed().as_secs()
                );
            }
        }
    }
}

fn print_progress(idx: usize, total: usize, pdf: &DiscoveredPdf, cases: &[PdfCaseResult]) {
    let bad = cases.iter().filter(|c| !c.verdict.is_ok()).count();
    let tag = if bad == 0 { "ok" } else { "issues" };
    println!("[{idx}/{total}] {tag} {} ({} case(s))", pdf.id, cases.len());
}

fn resolve_import_backend(opts: &PdfFidelityOptions) -> Result<ImportBackend, String> {
    if opts.in_process {
        return Ok(ImportBackend::InProcess);
    }
    if let Some(explicit) = &opts.worker_exe {
        if explicit.is_file() {
            return Ok(ImportBackend::Sandboxed {
                worker_exe: explicit.clone(),
            });
        }
        return Err(format!("--worker-exe not found: {}", explicit.display()));
    }
    let worker_exe = locate_sandbox_worker()?;
    Ok(ImportBackend::Sandboxed { worker_exe })
}

/// Searches for `rocx-sandbox-worker` beside the current executable and standard target dirs.
pub fn locate_sandbox_worker() -> Result<PathBuf, String> {
    let name = if cfg!(windows) {
        "rocx-sandbox-worker.exe"
    } else {
        "rocx-sandbox-worker"
    };
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join(name);
        if sibling.is_file() {
            return Ok(sibling);
        }
        if let Some(parent) = dir.parent() {
            let parent_sibling = parent.join(name);
            if parent_sibling.is_file() {
                return Ok(parent_sibling);
            }
        }
    }
    for rel in [
        format!("target/release/{name}"),
        format!("target/debug/{name}"),
    ] {
        let p = PathBuf::from(&rel);
        if p.is_file() {
            return Ok(p);
        }
    }
    Err(format!(
        "`{name}` not found; build it with `cargo build --release -p rocx-sandbox-worker` \
         or pass --worker-exe / --in-process"
    ))
}

fn resolve_engines(opts: &PdfFidelityOptions) -> Result<Vec<EngineHandle>, String> {
    if !opts.modes.contains(&PdfTestMode::DocxInterop) || opts.engines.is_empty() {
        return Ok(Vec::new());
    }
    let mut resolved = Vec::new();
    for &kind in &opts.engines {
        match detect_engine(kind) {
            EngineAvailability::Available(handle) => {
                println!(
                    "interop engine [{}]: available ({})",
                    kind.as_str(),
                    handle.binary_path.display()
                );
                resolved.push(handle);
            }
            EngineAvailability::Unavailable(reason) => {
                if opts.auto_engines {
                    println!("interop engine [{}]: skipped ({reason})", kind.as_str());
                } else {
                    return Err(format!(
                        "requested engine `{}` unavailable: {reason}",
                        kind.as_str()
                    ));
                }
            }
        }
    }
    if resolved.is_empty() {
        return Err("no reference engines available for docx-interop".to_owned());
    }
    Ok(resolved)
}

fn prepare_log_dir(log_dir: &Path, resume: bool) {
    let active = log_dir.join("fidelity-telemetry.jsonl");
    if !resume && active.is_file() {
        let _ = fs::remove_file(&active);
    }
}

/// Loads previously checkpointed [`PdfCaseResult`] records from `results.jsonl`.
pub fn load_resumed_cases(path: &Path) -> Result<BTreeMap<String, PdfCaseResult>, String> {
    if !path.is_file() {
        return Ok(BTreeMap::new());
    }
    let file =
        File::open(path).map_err(|err| format!("open resume log `{}`: {err}", path.display()))?;
    let mut map = BTreeMap::new();
    for line in BufReader::new(file).lines() {
        let Ok(raw) = line else {
            break;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(case) = serde_json::from_str::<PdfCaseResult>(trimmed) {
            map.insert(case.key.clone(), case);
        }
    }
    Ok(map)
}

fn open_results_jsonl(path: &Path, resume: bool) -> Result<BufWriter<File>, String> {
    let mut opts = OpenOptions::new();
    opts.create(true).write(true);
    if resume {
        opts.append(true);
    } else {
        opts.truncate(true);
    }
    let file = opts
        .open(path)
        .map_err(|err| format!("open results jsonl `{}`: {err}", path.display()))?;
    Ok(BufWriter::new(file))
}

fn append_cases_jsonl(
    writer_mutex: &Mutex<BufWriter<File>>,
    cases: &[PdfCaseResult],
) -> Result<(), String> {
    let mut writer = writer_mutex.lock().unwrap_or_else(PoisonError::into_inner);
    for case in cases {
        serde_json::to_writer(&mut *writer, case)
            .map_err(|err| format!("serialize case jsonl: {err}"))?;
        writer
            .write_all(b"\n")
            .map_err(|err| format!("write case jsonl: {err}"))?;
    }
    writer
        .flush()
        .map_err(|err| format!("flush case jsonl: {err}"))
}

fn update_baseline_from_cases(baseline: &mut PdfBaselineFile, cases: &[PdfCaseResult]) {
    for case in cases {
        if case.verdict == PdfCaseVerdict::Skipped {
            continue;
        }
        if let Some(entry) = baseline_entry_from_case(case) {
            baseline.entries.insert(case.key.clone(), entry);
        }
    }
}

#[cfg(test)]
mod tests;
