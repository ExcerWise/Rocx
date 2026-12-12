pub mod args;
pub mod baseline;
pub mod engines;
pub mod features;
pub mod report;
pub mod rocx_pass;
pub mod schema;
pub mod structural;
pub mod visual;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use args::{
    DiscoveredFixture, EngineKind, FIDELITY_HELP, FidelityOptions, TestMode,
    discover_fixtures_for_options, parse_fidelity_args,
};
use baseline::{
    BaselineFile, CaseResult, CaseVerdict, ThresholdConfig, entry_from_case, evaluate_metrics,
    evaluate_parity_debt, load_baseline, save_baseline,
};
use engines::{EngineAvailability, EngineHandle, EngineRuntime, detect_engine};
use features::detect_docx_features;
use report::{collect_telemetry_summary, write_reports_with_telemetry};
use rocx_pass::{RocxPassOutcome, RocxPassRequest, execute_rocx_pass, locate_rocx_cli};
use schema::validate_schema_pair;
use structural::compare_structure;
use visual::{VisualCompareOptions, compare_pdfs};

/// Entrypoint for `cargo run -p xtask -- fidelity ...`.
pub fn run_fidelity_cli<'a>(args: impl IntoIterator<Item = &'a str>) -> Result<(), String> {
    let opts = parse_fidelity_args(args)?;
    if opts.help {
        println!("{FIDELITY_HELP}");
        return Ok(());
    }

    let rocx_cli = locate_rocx_cli(opts.rocx_cli.as_deref())?;
    let engines = resolve_engines(&opts)?;
    let fixtures = discover_fixtures_for_options(&opts)?;
    if fixtures.is_empty() {
        return Err("no .docx or .odt fixtures discovered".to_owned());
    }

    let mut baseline = load_baseline(
        &opts.baseline_path,
        opts.baseline_explicit && !opts.update_baseline,
    )?;
    let timeout = Duration::from_secs(opts.timeout_secs);
    let work_root = opts.output_dir.join("_work");
    let mut runtime = EngineRuntime::default();
    let mut baseline_pdfs: BTreeMap<(String, EngineKind), Result<PathBuf, String>> = BTreeMap::new();
    let log_dir = opts.output_dir.join("logs");
    let _ = fs::create_dir_all(&log_dir);
    let telemetry_summary = {
        // Pre-clear stale active telemetry file inside this report output_dir so aggregation reflects this run only.
        let active_log = log_dir.join("fidelity-telemetry.jsonl");
        if active_log.is_file() {
            let _ = fs::remove_file(&active_log);
        }
        BTreeMap::new()
    };
    let mut cases = Vec::new();

    for fixture in &fixtures {
        let encrypted_ole2 = is_encrypted_ole2_file(&fixture.path);
        let features = if encrypted_ole2 {
            Vec::new()
        } else {
            detect_docx_features(&fixture.path)
        };
        for engine in &engines {
            let base_key = (fixture.id.clone(), engine.kind);
            let base_pdf = if encrypted_ole2 {
                Err("encrypted/password-protected container".to_owned())
            } else {
                baseline_pdfs
                    .entry(base_key.clone())
                    .or_insert_with(|| {
                        render_baseline_pdf(&mut runtime, fixture, engine, &work_root, timeout)
                    })
                    .clone()
            };

            for &mode in &opts.modes {
                let mut case = if encrypted_ole2 {
                    skipped_case(
                        fixture,
                        engine,
                        mode,
                        "encrypted/password-protected container".to_owned(),
                    )
                } else {
                    run_single_case(
                        &mut runtime,
                        &mut baseline_pdfs,
                        &CaseContext {
                            fixture,
                            engine,
                            mode,
                            rocx_cli: &rocx_cli,
                            log_dir: &log_dir,
                            base_pdf: &base_pdf,
                            work_root: &work_root,
                            opts: &opts,
                            baseline: &baseline,
                            timeout,
                        },
                    )
                };
                case.features = features.clone();
                print_case_line(&case);
                if opts.update_baseline
                    && let Some(entry) = entry_from_case(&case)
                    && !case
                        .visual
                        .as_ref()
                        .is_some_and(|v| v.baseline_render_suspect)
                {
                    baseline.entries.insert(case.key.clone(), entry);
                }
                cases.push(case);
            }
        }
    }

    let telemetry_summary = collect_telemetry_summary(&log_dir).unwrap_or(telemetry_summary);
    write_reports_with_telemetry(&opts.output_dir, &cases, &telemetry_summary)?;
    if opts.update_baseline {
        save_baseline(&opts.baseline_path, &baseline)?;
        println!("updated baseline: {}", opts.baseline_path.display());
    }

    summarize_or_fail(&opts, &cases)
}

struct CaseContext<'a> {
    fixture: &'a DiscoveredFixture,
    engine: &'a EngineHandle,
    mode: TestMode,
    rocx_cli: &'a Path,
    log_dir: &'a Path,
    base_pdf: &'a Result<PathBuf, String>,
    work_root: &'a Path,
    opts: &'a FidelityOptions,
    baseline: &'a BaselineFile,
    timeout: Duration,
}

fn resolve_engines(opts: &FidelityOptions) -> Result<Vec<EngineHandle>, String> {
    let mut resolved = Vec::new();
    for &kind in &opts.engines {
        match detect_engine(kind) {
            EngineAvailability::Available(handle) => {
                println!(
                    "engine [{}]: available ({})",
                    kind.as_str(),
                    handle.binary_path.display()
                );
                resolved.push(handle);
            }
            EngineAvailability::Unavailable(reason) => {
                if opts.auto_engines {
                    println!("engine [{}]: skipped ({reason})", kind.as_str());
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
        return Err("no reference engines detected on this host".to_owned());
    }
    Ok(resolved)
}

/// Returns the canonical staging path used when rendering both baseline and roundtrip files
/// so document `FILENAME` / `FILENAME \p` fields evaluate identically.
pub fn staged_eval_path(work_root: &Path, fixture: &DiscoveredFixture, engine: EngineKind) -> PathBuf {
    let slug = sanitize_slug(&fixture.id);
    let file_name = fixture
        .path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("document.docx");
    work_root
        .join(slug)
        .join(engine.as_str())
        .join("eval")
        .join(file_name)
}

const OLE2_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// Returns `true` when `bytes` start with the OLE2 Compound Binary magic (used by encrypted OOXML).
pub fn is_encrypted_ole2_bytes(bytes: &[u8]) -> bool {
    bytes.len() >= OLE2_MAGIC.len() && bytes[..OLE2_MAGIC.len()] == OLE2_MAGIC
}

/// Returns `true` when `path` begins with the OLE2 Compound Binary magic.
pub fn is_encrypted_ole2_file(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut header = [0u8; 8];
    matches!(file.read_exact(&mut header), Ok(()) if is_encrypted_ole2_bytes(&header))
}

/// Returns `true` when the reference engine rejected an unmodified source fixture as corrupt/unopenable.
pub fn is_unopenable_source_error(err: &str) -> bool {
    [
        "The file appears to be corrupted",
        "Word experienced an error trying to open",
        "Word was unable to read this document",
        "This command is not available",
        "Command failed",
    ]
    .iter()
    .any(|needle| err.contains(needle))
}

fn stage_for_engine(src: &Path, staged: &Path) -> Result<(), String> {
    if let Some(parent) = staged.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("create eval staging dir `{}`: {err}", parent.display()))?;
    }
    let mut last_err = String::new();
    for attempt in 1..=5 {
        if staged.exists()
            && let Err(err) = fs::remove_file(staged)
        {
            last_err = format!("remove stale staged `{}`: {err}", staged.display());
            thread::sleep(Duration::from_millis(150 * attempt));
            continue;
        }
        match fs::copy(src, staged) {
            Ok(_) => return Ok(()),
            Err(err) => {
                last_err = format!(
                    "stage `{}` -> `{}` failed: {err}",
                    src.display(),
                    staged.display()
                );
                thread::sleep(Duration::from_millis(150 * attempt));
            }
        }
    }
    Err(last_err)
}

fn render_baseline_pdf(
    runtime: &mut EngineRuntime,
    fixture: &DiscoveredFixture,
    engine: &EngineHandle,
    work_root: &Path,
    timeout: Duration,
) -> Result<PathBuf, String> {
    let slug = sanitize_slug(&fixture.id);
    let dir = work_root.join(slug).join(engine.kind.as_str());
    let pdf_path = dir.join("baseline.pdf");
    let staged = staged_eval_path(work_root, fixture, engine.kind);
    stage_for_engine(&fixture.path, &staged)?;
    runtime
        .convert_to_pdf(engine, &staged, &pdf_path, &dir, timeout)
        .map_err(|err| format!("baseline render ({}) failed: {err}", engine.kind.as_str()))?;
    Ok(pdf_path)
}

fn skipped_case(
    fixture: &DiscoveredFixture,
    engine: &EngineHandle,
    mode: TestMode,
    reason: String,
) -> CaseResult {
    let key = format!(
        "{}::{}::{}",
        fixture.id,
        engine.kind.as_str(),
        mode.as_str()
    );
    CaseResult {
        key,
        fixture: fixture.id.clone(),
        engine: engine.kind.as_str().to_owned(),
        mode: mode.as_str().to_owned(),
        verdict: CaseVerdict::Skipped,
        reasons: vec![reason],
        parity_debt: Vec::new(),
        duration_ms: 0,
        features: Vec::new(),
        visual: None,
        schema: None,
        structural: None,
    }
}

fn run_single_case(
    runtime: &mut EngineRuntime,
    baseline_pdfs: &mut BTreeMap<(String, EngineKind), Result<PathBuf, String>>,
    ctx: &CaseContext<'_>,
) -> CaseResult {
    let start = Instant::now();
    let key = format!(
        "{}::{}::{}",
        ctx.fixture.id,
        ctx.engine.kind.as_str(),
        ctx.mode.as_str()
    );
    let slug = sanitize_slug(&ctx.fixture.id);
    let case_dir = ctx
        .work_root
        .join(&slug)
        .join(ctx.engine.kind.as_str())
        .join(ctx.mode.as_str());

    let base_pdf_path = match ctx.base_pdf {
        Ok(path) => path,
        Err(err) if is_unopenable_source_error(err) => {
            return CaseResult {
                key,
                fixture: ctx.fixture.id.clone(),
                engine: ctx.engine.kind.as_str().to_owned(),
                mode: ctx.mode.as_str().to_owned(),
                verdict: CaseVerdict::Skipped,
                reasons: vec![format!(
                    "source fixture rejected by reference engine as corrupted/unopenable: {err}"
                )],
                parity_debt: Vec::new(),
                duration_ms: start.elapsed().as_millis() as u64,
                features: Vec::new(),
                visual: None,
                schema: None,
                structural: None,
            };
        }
        Err(err) => {
            return failed_case(ctx, &key, start, err.clone());
        }
    };

    let case_rocx_dir = case_dir.join("rocx");
    let rocx_out = match execute_rocx_pass(&RocxPassRequest {
        rocx_cli: ctx.rocx_cli,
        input: &ctx.fixture.path,
        ext: &ctx.fixture.extension,
        mode: ctx.mode,
        work_dir: &case_rocx_dir,
        log_dir: ctx.log_dir,
        timeout: ctx.timeout,
    }) {
        RocxPassOutcome::Produced(path) => path,
        RocxPassOutcome::Skipped(reason) => {
            return CaseResult {
                key,
                fixture: ctx.fixture.id.clone(),
                engine: ctx.engine.kind.as_str().to_owned(),
                mode: ctx.mode.as_str().to_owned(),
                verdict: CaseVerdict::Skipped,
                reasons: vec![reason],
                parity_debt: Vec::new(),
                duration_ms: start.elapsed().as_millis() as u64,
                features: Vec::new(),
                visual: None,
                schema: None,
                structural: None,
            };
        }
        RocxPassOutcome::Failed(reason) => {
            return failed_case(ctx, &key, start, reason);
        }
    };

    let (rt_pdf_path, schema, structural) = if ctx.mode == TestMode::Parity {
        (rocx_out, None, None)
    } else {
        let rt_pdf = case_dir.join("roundtrip.pdf");
        let staged = staged_eval_path(ctx.work_root, ctx.fixture, ctx.engine.kind);
        if let Err(err) = stage_for_engine(&rocx_out, &staged) {
            return failed_case(ctx, &key, start, err);
        }
        if let Err(err) =
            runtime.convert_to_pdf(ctx.engine, &staged, &rt_pdf, &case_dir, ctx.timeout)
        {
            return failed_case(
                ctx,
                &key,
                start,
                format!("roundtrip render ({}) failed: {err}", ctx.engine.kind.as_str()),
            );
        }
        let schema = if ctx.opts.schema_check {
            Some(validate_schema_pair(
                &ctx.fixture.extension,
                &ctx.fixture.path,
                &rocx_out,
                ctx.timeout,
            ))
        } else {
            None
        };
        let structural = run_structural_check(&ctx.fixture.extension, &ctx.fixture.path, &rocx_out);
        (rt_pdf, schema, structural)
    };

    evaluate_visual_and_build(
        runtime,
        baseline_pdfs,
        ctx,
        &key,
        start,
        base_pdf_path,
        &rt_pdf_path,
        schema,
        structural,
    )
}

fn run_structural_check(
    ext: &str,
    orig_path: &Path,
    rt_path: &Path,
) -> Option<structural::StructuralComparison> {
    let orig_bytes = fs::read(orig_path).ok()?;
    let rt_bytes = fs::read(rt_path).ok()?;
    compare_structure(ext, &orig_bytes, &rt_bytes).ok()
}

fn should_retry_word_baseline(
    ctx: &CaseContext<'_>,
    visual: &visual::VisualComparison,
    structural: Option<&structural::StructuralComparison>,
) -> bool {
    let visual_failed = !visual.page_count_match || visual.min_ssim < ctx.opts.ssim_floor;
    let semantic_equal = structural
        .and_then(|s| s.ooxml.as_ref())
        .is_some_and(|o| o.semantic_diff_count == 0);
    ctx.engine.kind == EngineKind::Word && visual_failed && semantic_equal
}

#[allow(clippy::too_many_arguments)]
fn evaluate_visual_and_build(
    runtime: &mut EngineRuntime,
    baseline_pdfs: &mut BTreeMap<(String, EngineKind), Result<PathBuf, String>>,
    ctx: &CaseContext<'_>,
    key: &str,
    start: Instant,
    base_pdf_path: &Path,
    rt_pdf_path: &Path,
    schema: Option<schema::SchemaCheckResult>,
    structural: Option<structural::StructuralComparison>,
) -> CaseResult {
    let mut base_bytes = match fs::read(base_pdf_path) {
        Ok(b) => b,
        Err(err) => return failed_case(ctx, key, start, format!("read baseline pdf: {err}")),
    };
    let rt_bytes = match fs::read(rt_pdf_path) {
        Ok(b) => b,
        Err(err) => return failed_case(ctx, key, start, format!("read roundtrip pdf: {err}")),
    };

    let diff_dir = ctx
        .opts
        .output_dir
        .join("diffs")
        .join(sanitize_slug(&ctx.fixture.id))
        .join(ctx.engine.kind.as_str())
        .join(ctx.mode.as_str());
    let vis_opts = VisualCompareOptions {
        dpi: ctx.opts.dpi,
        ssim_floor: ctx.opts.ssim_floor,
        worst_tile_ssim_floor: ctx.opts.worst_tile_ssim_floor,
        max_x_shift_pt: ctx.opts.max_x_shift_pt,
        save_all_diffs: ctx.opts.save_all_diffs,
        diff_dir: &diff_dir,
        report_root: &ctx.opts.output_dir,
    };

    let mut visual = match compare_pdfs(&base_bytes, &rt_bytes, &vis_opts) {
        Ok(v) => v,
        Err(err) => return failed_case(ctx, key, start, format!("visual compare failed: {err}")),
    };

    if should_retry_word_baseline(ctx, &visual, structural.as_ref())
        && let Ok(refreshed) = render_baseline_pdf(
            runtime,
            ctx.fixture,
            ctx.engine,
            ctx.work_root,
            ctx.timeout,
        )
        && let Ok(new_base_bytes) = fs::read(&refreshed)
    {
        base_bytes = new_base_bytes;
        baseline_pdfs.insert(
            (ctx.fixture.id.clone(), ctx.engine.kind),
            Ok(refreshed),
        );
        if let Ok(recompared) = compare_pdfs(&base_bytes, &rt_bytes, &vis_opts) {
            visual = recompared;
        }
    }

    let thresholds = ThresholdConfig {
        ssim_tolerance: ctx.opts.ssim_tolerance,
        ssim_floor: ctx.opts.ssim_floor,
        text_floor: ctx.opts.text_floor,
        worst_tile_ssim_floor: ctx.opts.worst_tile_ssim_floor,
        max_pixel_diff_pct: ctx.opts.max_pixel_diff_pct,
        max_x_shift_pt: ctx.opts.max_x_shift_pt,
        ignore_page_size_mismatch: ctx.opts.ignore_page_size_mismatch,
    };
    let parity_debt =
        evaluate_parity_debt(&visual, schema.as_ref(), structural.as_ref(), &thresholds);
    let (verdict, reasons) = if ctx.opts.update_baseline {
        let mut r = Vec::new();
        if visual.baseline_render_suspect {
            r.push("baseline PDF contains a blank page despite non-empty text".to_owned());
        }
        let v = if r.is_empty() {
            CaseVerdict::Pass
        } else {
            CaseVerdict::Fail
        };
        (v, r)
    } else {
        let baseline_entry = if ctx.opts.strict_floors {
            None
        } else {
            ctx.baseline.entries.get(key)
        };
        evaluate_metrics(
            &visual,
            schema.as_ref(),
            structural.as_ref(),
            baseline_entry,
            &thresholds,
        )
    };

    CaseResult {
        key: key.to_owned(),
        fixture: ctx.fixture.id.clone(),
        engine: ctx.engine.kind.as_str().to_owned(),
        mode: ctx.mode.as_str().to_owned(),
        verdict,
        reasons,
        parity_debt,
        duration_ms: start.elapsed().as_millis() as u64,
        features: Vec::new(),
        visual: Some(visual),
        schema,
        structural,
    }
}

fn failed_case(ctx: &CaseContext<'_>, key: &str, start: Instant, reason: String) -> CaseResult {
    CaseResult {
        key: key.to_owned(),
        fixture: ctx.fixture.id.clone(),
        engine: ctx.engine.kind.as_str().to_owned(),
        mode: ctx.mode.as_str().to_owned(),
        verdict: CaseVerdict::Fail,
        reasons: vec![reason],
        parity_debt: Vec::new(),
        duration_ms: start.elapsed().as_millis() as u64,
        features: Vec::new(),
        visual: None,
        schema: None,
        structural: None,
    }
}

fn print_case_line(case: &CaseResult) {
    let ssim = case
        .visual
        .as_ref()
        .map_or_else(|| "-".to_owned(), |v| format!("{:.4}", v.min_ssim));
    let pages = case.visual.as_ref().map_or_else(
        || "-".to_owned(),
        |v| format!("{}/{}", v.baseline_pages, v.roundtrip_pages),
    );
    let schema = case
        .schema
        .as_ref()
        .map_or_else(|| "-".to_owned(), |s| s.new_errors.to_string());
    let suffix = if !case.reasons.is_empty() {
        format!(" ({})", case.reasons.join("; "))
    } else if case.verdict == CaseVerdict::Pass && !case.parity_debt.is_empty() {
        format!(" [DEBT: {}]", case.parity_debt.join("; "))
    } else {
        String::new()
    };
    println!(
        "[{:9}] {:<36} {:<11} {:<6} pages={} ssim={} +schema={}{}",
        case.verdict.as_str(),
        case.fixture,
        case.engine,
        case.mode,
        pages,
        ssim,
        schema,
        suffix
    );
}

fn summarize_or_fail(opts: &FidelityOptions, cases: &[CaseResult]) -> Result<(), String> {
    let failures: Vec<&CaseResult> = cases.iter().filter(|c| !c.verdict.is_ok()).collect();
    let parity_debt_cases = cases
        .iter()
        .filter(|c| c.verdict == CaseVerdict::Pass && !c.parity_debt.is_empty())
        .count();
    println!(
        "fidelity report: {} (total={}, failed={}, parity_debt={parity_debt_cases})",
        opts.output_dir.join("index.html").display(),
        cases.len(),
        failures.len()
    );
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{} fidelity check(s) failed or regressed; inspect {}",
            failures.len(),
            opts.output_dir.join("report.tsv").display()
        ))
    }
}

fn sanitize_slug(id: &str) -> String {
    id.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}
