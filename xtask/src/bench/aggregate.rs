//! Statistical aggregation, full-corpus reconciliation, and PII-scrubbed site export.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;
use std::process::Command;

use super::args::{AggregateArgs, ExportSiteArgs};
use super::checkpoint::load_checkpoint;
use super::manifest::load_manifest;
use super::types::{
    BenchEngine, BenchFormat, BenchResultRecord, BenchStage, BenchmarkReport, CalibrationNote,
    EnvironmentMeta, FootprintEntry, HistogramBin, LatencyStats, ManifestEntry, ManifestMeta,
    MemorySummary, OutcomeCode, OutcomeSummary, PageAgreementBucket, PageAgreementSummary,
    PairedStageSummary, ParallelBatchSummary, SizeBucket, SizeBucketSummary,
};

const HIST_EDGES: &[(f64, f64, &str)] = &[
    (0.0, 25.0, "< 25 ms"),
    (25.0, 50.0, "25–50 ms"),
    (50.0, 100.0, "50–100 ms"),
    (100.0, 250.0, "100–250 ms"),
    (250.0, 500.0, "250–500 ms"),
    (500.0, 1_000.0, "0.5–1 s"),
    (1_000.0, 2_500.0, "1–2.5 s"),
    (2_500.0, 5_000.0, "2.5–5 s"),
    (5_000.0, 15_000.0, "5–15 s"),
    (15_000.0, f64::INFINITY, ">= 15 s"),
];

/// Runs aggregation over checkpoint JSONL and writes `report.json` + `summary.md`.
pub fn run_aggregate(args: &AggregateArgs) -> Result<BenchmarkReport, String> {
    let manifest = load_manifest(&args.manifest)?;
    let (records, _) = load_checkpoint(&args.results)?;
    let manifest_sha = read_manifest_sha(args);
    let parallel_batch = load_parallel_summary(args.parallel_results.as_deref())?;
    let calibration = load_calibration_note(args.calibration_json.as_deref())?;

    let mut report = aggregate_records(
        &manifest,
        &records,
        &manifest_sha,
        &args.rocx_version,
        args.block_size,
    );
    report.parallel_batch = parallel_batch;
    report.calibration = calibration;
    report.footprint = collect_disk_footprint();

    fs::create_dir_all(&args.out_dir)
        .map_err(|err| format!("create output dir {}: {err}", args.out_dir.display()))?;
    let report_path = args.out_dir.join("report.json");
    let json = serde_json::to_string_pretty(&report)
        .map_err(|err| format!("serialize report.json: {err}"))?;
    fs::write(&report_path, json)
        .map_err(|err| format!("write {}: {err}", report_path.display()))?;
    let md_path = args.out_dir.join("summary.md");
    fs::write(&md_path, render_summary_markdown(&report))
        .map_err(|err| format!("write {}: {err}", md_path.display()))?;

    println!(
        "aggregate: {} manifest files, {} paired all-ok -> {}",
        report.environment.total_manifest_files,
        report.environment.paired_all_ok_files,
        report_path.display()
    );
    Ok(report)
}

/// Validates and exports compact PII-clean JSON to `rocx-free`.
pub fn run_export_site(args: &ExportSiteArgs) -> Result<(), String> {
    let raw = fs::read_to_string(&args.report_json)
        .map_err(|err| format!("read report {}: {err}", args.report_json.display()))?;
    let report: BenchmarkReport = serde_json::from_str(&raw)
        .map_err(|err| format!("parse report {}: {err}", args.report_json.display()))?;
    let compact = serde_json::to_string(&report)
        .map_err(|err| format!("serialize compact site json: {err}"))?;
    if compact.len() > 50 * 1024 {
        return Err(format!(
            "exported site JSON is {} bytes (> 50 KiB limit)",
            compact.len()
        ));
    }

    let manifest = load_manifest(&args.manifest).unwrap_or_default();
    let denylist = build_pii_denylist(&manifest);
    assert_no_pii_leaks(&compact, &denylist)?;

    if let Some(parent) = args.site_out.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("create site data dir {}: {err}", parent.display()))?;
    }
    fs::write(&args.site_out, &compact)
        .map_err(|err| format!("write {}: {err}", args.site_out.display()))?;
    println!(
        "export-site: wrote {} bytes (PII clean) -> {}",
        compact.len(),
        args.site_out.display()
    );
    Ok(())
}

/// Pure aggregation core over loaded manifest entries and benchmark records.
pub fn aggregate_records(
    manifest: &[ManifestEntry],
    records: &[BenchResultRecord],
    manifest_sha256: &str,
    rocx_version: &str,
    block_size: usize,
) -> BenchmarkReport {
    let mut by_key: HashMap<(&str, BenchEngine), &BenchResultRecord> = HashMap::new();
    let mut word_version = "Microsoft Word".to_owned();
    for rec in records {
        by_key.insert((rec.file_id.as_str(), rec.engine), rec);
        if rec.engine == BenchEngine::Word
            && let Some(ver) = &rec.engine_version
            && !ver.is_empty()
        {
            word_version = ver.clone();
        }
    }

    let paired_all_ok_files = manifest
        .iter()
        .filter(|e| {
            matches!(
                (
                    by_key.get(&(e.file_id.as_str(), BenchEngine::Word)),
                    by_key.get(&(e.file_id.as_str(), BenchEngine::Rocx)),
                ),
                (Some(w), Some(r)) if w.outcome == OutcomeCode::Ok && r.outcome == OutcomeCode::Ok
            )
        })
        .count();

    let mut paired_stages = Vec::new();
    let mut size_buckets = Vec::new();
    for scope in [
        None,
        Some(BenchFormat::Doc),
        Some(BenchFormat::Docx),
        Some(BenchFormat::Pdf),
    ] {
        for stage in BenchStage::ALL {
            paired_stages.push(summarize_paired_stage(manifest, &by_key, scope, stage));
            if let Some(fmt) = scope {
                for bucket in SizeBucket::ALL {
                    if let Some(summary) =
                        summarize_size_bucket(manifest, &by_key, fmt, stage, bucket)
                    {
                        size_buckets.push(summary);
                    }
                }
            }
        }
    }

    let outcomes = build_outcome_matrix(manifest, &by_key);
    let page_agreement = build_page_agreement(manifest, &by_key);
    let word_peak_memory = summarize_memory(records, BenchEngine::Word);
    let rocx_peak_memory = summarize_memory(records, BenchEngine::Rocx);
    let env = detect_environment(
        rocx_version,
        &word_version,
        manifest_sha256,
        block_size,
        manifest.len(),
        paired_all_ok_files,
    );

    BenchmarkReport {
        schema_version: 1,
        environment: env,
        paired_stages,
        size_buckets,
        outcomes,
        page_agreement,
        word_peak_memory,
        rocx_peak_memory,
        footprint: Vec::new(),
        parallel_batch: None,
        calibration: None,
    }
}

fn stage_ms(rec: &BenchResultRecord, stage: BenchStage) -> Option<f64> {
    match stage {
        BenchStage::Open => rec.open_ms,
        BenchStage::SaveDocx => rec.save_docx_ms,
        BenchStage::ExportPdf => rec.export_pdf_ms,
    }
    .filter(|v| v.is_finite() && *v >= 0.0)
}

fn summarize_paired_stage(
    manifest: &[ManifestEntry],
    by_key: &HashMap<(&str, BenchEngine), &BenchResultRecord>,
    format_scope: Option<BenchFormat>,
    stage: BenchStage,
) -> PairedStageSummary {
    let mut rocx_vals = Vec::new();
    let mut word_vals = Vec::new();
    let mut speedups = Vec::new();
    let mut total_bytes: u64 = 0;
    let mut word_only_ok = 0usize;
    let mut rocx_only_ok = 0usize;
    let mut rocx_faster = 0usize;

    for entry in manifest {
        if let Some(fmt) = format_scope
            && entry.format != fmt
        {
            continue;
        }
        let w = by_key
            .get(&(entry.file_id.as_str(), BenchEngine::Word))
            .copied();
        let r = by_key
            .get(&(entry.file_id.as_str(), BenchEngine::Rocx))
            .copied();
        let w_ok = w
            .filter(|x| x.outcome == OutcomeCode::Ok)
            .and_then(|x| stage_ms(x, stage));
        let r_ok = r
            .filter(|x| x.outcome == OutcomeCode::Ok)
            .and_then(|x| stage_ms(x, stage));
        match (w_ok, r_ok) {
            (Some(wm), Some(rm)) => {
                word_vals.push(wm);
                rocx_vals.push(rm);
                total_bytes = total_bytes.saturating_add(entry.size_bytes);
                if rm > 0.0 {
                    speedups.push(wm / rm);
                }
                if rm < wm {
                    rocx_faster += 1;
                }
            }
            (Some(_), None) => word_only_ok += 1,
            (None, Some(_)) => rocx_only_ok += 1,
            (None, None) => {}
        }
    }

    let paired_count = rocx_vals.len();
    let rocx_stats = compute_latency_stats(&rocx_vals);
    let word_stats = compute_latency_stats(&word_vals);
    let median_speedup = round_n(percentile_unsorted(&speedups, 0.50), 2);
    let geo_speedup = round_n(geometric_mean(&speedups), 2);
    let p50_ratio = safe_ratio(word_stats.p50_ms, rocx_stats.p50_ms);
    let p95_ratio = safe_ratio(word_stats.p95_ms, rocx_stats.p95_ms);
    let rocx_faster_pct = if paired_count == 0 {
        0.0
    } else {
        round_n((rocx_faster as f64 / paired_count as f64) * 100.0, 1)
    };
    let total_mb = total_bytes as f64 / (1024.0 * 1024.0);
    let rocx_sec = rocx_stats.total_ms / 1_000.0;
    let word_sec = word_stats.total_ms / 1_000.0;

    PairedStageSummary {
        format: format_scope.map_or("all", BenchFormat::as_str).to_owned(),
        stage: stage.as_str().to_owned(),
        paired_count,
        total_input_bytes: total_bytes,
        word_only_ok,
        rocx_only_ok,
        rocx: rocx_stats,
        word: word_stats,
        median_speedup,
        geometric_mean_speedup: geo_speedup,
        p50_ratio_speedup: p50_ratio,
        p95_ratio_speedup: p95_ratio,
        rocx_faster_pct,
        rocx_files_per_sec: safe_ratio(paired_count as f64, rocx_sec),
        word_files_per_sec: safe_ratio(paired_count as f64, word_sec),
        rocx_mb_per_sec: safe_ratio(total_mb, rocx_sec),
        word_mb_per_sec: safe_ratio(total_mb, word_sec),
        histogram: build_log_histogram(&rocx_vals, &word_vals),
    }
}

fn summarize_size_bucket(
    manifest: &[ManifestEntry],
    by_key: &HashMap<(&str, BenchEngine), &BenchResultRecord>,
    format: BenchFormat,
    stage: BenchStage,
    bucket: SizeBucket,
) -> Option<SizeBucketSummary> {
    let mut rocx_vals = Vec::new();
    let mut word_vals = Vec::new();
    let mut speedups = Vec::new();
    let mut rocx_faster = 0usize;

    for entry in manifest {
        if entry.format != format || entry.size_bucket != bucket {
            continue;
        }
        let w = by_key
            .get(&(entry.file_id.as_str(), BenchEngine::Word))
            .copied();
        let r = by_key
            .get(&(entry.file_id.as_str(), BenchEngine::Rocx))
            .copied();
        let (Some(wm), Some(rm)) = (
            w.filter(|x| x.outcome == OutcomeCode::Ok)
                .and_then(|x| stage_ms(x, stage)),
            r.filter(|x| x.outcome == OutcomeCode::Ok)
                .and_then(|x| stage_ms(x, stage)),
        ) else {
            continue;
        };
        word_vals.push(wm);
        rocx_vals.push(rm);
        if rm > 0.0 {
            speedups.push(wm / rm);
        }
        if rm < wm {
            rocx_faster += 1;
        }
    }
    if rocx_vals.is_empty() {
        return None;
    }
    let count = rocx_vals.len();
    Some(SizeBucketSummary {
        format: format.as_str().to_owned(),
        stage: stage.as_str().to_owned(),
        bucket: bucket.as_str().to_owned(),
        label: bucket.label().to_owned(),
        paired_count: count,
        rocx_p50_ms: round_n(percentile_unsorted(&rocx_vals, 0.50), 2),
        word_p50_ms: round_n(percentile_unsorted(&word_vals, 0.50), 2),
        rocx_p95_ms: round_n(percentile_unsorted(&rocx_vals, 0.95), 2),
        word_p95_ms: round_n(percentile_unsorted(&word_vals, 0.95), 2),
        median_speedup: round_n(percentile_unsorted(&speedups, 0.50), 2),
        rocx_faster_pct: round_n((rocx_faster as f64 / count as f64) * 100.0, 1),
    })
}

fn build_outcome_matrix(
    manifest: &[ManifestEntry],
    by_key: &HashMap<(&str, BenchEngine), &BenchResultRecord>,
) -> BTreeMap<String, BTreeMap<String, OutcomeSummary>> {
    let mut matrix = BTreeMap::new();
    for engine in [BenchEngine::Rocx, BenchEngine::Word] {
        let mut per_fmt = BTreeMap::new();
        for scope in [
            None,
            Some(BenchFormat::Doc),
            Some(BenchFormat::Docx),
            Some(BenchFormat::Pdf),
        ] {
            let mut summary = OutcomeSummary {
                total: 0,
                ok: 0,
                encrypted: 0,
                unsupported_or_corrupt: 0,
                limit_exceeded: 0,
                modal_blocked: 0,
                timeout: 0,
                crash_or_error: 0,
            };
            for entry in manifest {
                if let Some(fmt) = scope
                    && entry.format != fmt
                {
                    continue;
                }
                summary.total += 1;
                let code = by_key
                    .get(&(entry.file_id.as_str(), engine))
                    .map_or(OutcomeCode::CrashOrError, |r| r.outcome);
                match code {
                    OutcomeCode::Ok => summary.ok += 1,
                    OutcomeCode::Encrypted => summary.encrypted += 1,
                    OutcomeCode::UnsupportedOrCorrupt => summary.unsupported_or_corrupt += 1,
                    OutcomeCode::LimitExceeded => summary.limit_exceeded += 1,
                    OutcomeCode::ModalBlocked => summary.modal_blocked += 1,
                    OutcomeCode::Timeout => summary.timeout += 1,
                    OutcomeCode::CrashOrError => summary.crash_or_error += 1,
                }
            }
            per_fmt.insert(scope.map_or("all", BenchFormat::as_str).to_owned(), summary);
        }
        matrix.insert(engine.as_str().to_owned(), per_fmt);
    }
    matrix
}

fn build_page_agreement(
    manifest: &[ManifestEntry],
    by_key: &HashMap<(&str, BenchEngine), &BenchResultRecord>,
) -> PageAgreementSummary {
    let mut compared = 0usize;
    let mut exact = 0usize;
    let mut within_one = 0usize;
    let mut by_format = BTreeMap::new();

    for fmt in BenchFormat::ALL {
        let mut f_comp = 0usize;
        let mut f_exact = 0usize;
        let mut f_w1 = 0usize;
        for entry in manifest {
            if entry.format != fmt {
                continue;
            }
            let wp = by_key
                .get(&(entry.file_id.as_str(), BenchEngine::Word))
                .filter(|r| r.outcome == OutcomeCode::Ok)
                .and_then(|r| r.output_pages);
            let rp = by_key
                .get(&(entry.file_id.as_str(), BenchEngine::Rocx))
                .filter(|r| r.outcome == OutcomeCode::Ok)
                .and_then(|r| r.output_pages);
            if let (Some(w), Some(r)) = (wp, rp) {
                f_comp += 1;
                if w == r {
                    f_exact += 1;
                }
                if w.abs_diff(r) <= 1 {
                    f_w1 += 1;
                }
            }
        }
        compared += f_comp;
        exact += f_exact;
        within_one += f_w1;
        by_format.insert(
            fmt.as_str().to_owned(),
            PageAgreementBucket {
                compared: f_comp,
                exact_match: f_exact,
                within_one_page: f_w1,
                exact_match_pct: pct(f_exact, f_comp),
            },
        );
    }
    PageAgreementSummary {
        compared,
        exact_match: exact,
        within_one_page: within_one,
        exact_match_pct: pct(exact, compared),
        within_one_page_pct: pct(within_one, compared),
        by_format,
    }
}

fn summarize_memory(records: &[BenchResultRecord], engine: BenchEngine) -> Option<MemorySummary> {
    let mb_vals: Vec<f64> = records
        .iter()
        .filter(|r| r.engine == engine)
        .filter_map(|r| r.peak_working_set_bytes)
        .filter(|&b| b > 0)
        .map(|b| b as f64 / (1024.0 * 1024.0))
        .collect();
    if mb_vals.is_empty() {
        return None;
    }
    Some(MemorySummary {
        samples: mb_vals.len(),
        p50_mb: round_n(percentile_unsorted(&mb_vals, 0.50), 1),
        p95_mb: round_n(percentile_unsorted(&mb_vals, 0.95), 1),
        max_mb: round_n(mb_vals.iter().copied().fold(0.0, f64::max), 1),
    })
}

/// Computes distribution statistics for a latency slice (returns zeros if empty).
pub fn compute_latency_stats(values: &[f64]) -> LatencyStats {
    if values.is_empty() {
        return LatencyStats {
            count: 0,
            min_ms: 0.0,
            p10_ms: 0.0,
            p25_ms: 0.0,
            p50_ms: 0.0,
            p75_ms: 0.0,
            p90_ms: 0.0,
            p95_ms: 0.0,
            p99_ms: 0.0,
            max_ms: 0.0,
            mean_ms: 0.0,
            trimmed_mean_5pct_ms: 0.0,
            total_ms: 0.0,
        };
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let total: f64 = sorted.iter().sum();
    let count = sorted.len();
    LatencyStats {
        count,
        min_ms: round_n(sorted[0], 2),
        p10_ms: round_n(percentile_sorted(&sorted, 0.10), 2),
        p25_ms: round_n(percentile_sorted(&sorted, 0.25), 2),
        p50_ms: round_n(percentile_sorted(&sorted, 0.50), 2),
        p75_ms: round_n(percentile_sorted(&sorted, 0.75), 2),
        p90_ms: round_n(percentile_sorted(&sorted, 0.90), 2),
        p95_ms: round_n(percentile_sorted(&sorted, 0.95), 2),
        p99_ms: round_n(percentile_sorted(&sorted, 0.99), 2),
        max_ms: round_n(sorted[count - 1], 2),
        mean_ms: round_n(total / count as f64, 2),
        trimmed_mean_5pct_ms: round_n(trimmed_mean_sorted(&sorted, 0.05), 2),
        total_ms: round_n(total, 2),
    }
}

/// Builds logarithmic latency histogram bins comparing Rocx and Word counts.
pub fn build_log_histogram(rocx_vals: &[f64], word_vals: &[f64]) -> Vec<HistogramBin> {
    let mut bins: Vec<HistogramBin> = HIST_EDGES
        .iter()
        .map(|&(min_ms, max_ms, label)| HistogramBin {
            label: label.to_owned(),
            min_ms,
            max_ms: if max_ms.is_finite() { max_ms } else { 60_000.0 },
            rocx_count: 0,
            word_count: 0,
        })
        .collect();
    for &v in rocx_vals {
        bins[find_hist_bin(v)].rocx_count += 1;
    }
    for &v in word_vals {
        bins[find_hist_bin(v)].word_count += 1;
    }
    bins
}

fn find_hist_bin(ms: f64) -> usize {
    for (idx, &(lo, hi, _)) in HIST_EDGES.iter().enumerate() {
        if ms >= lo && ms < hi {
            return idx;
        }
    }
    HIST_EDGES.len() - 1
}

/// Verifies exported JSON contains zero forbidden path, host, user, domain, or filename markers.
pub fn assert_no_pii_leaks(json_text: &str, denylist: &[String]) -> Result<(), String> {
    let lower = json_text.to_ascii_lowercase();
    for marker in [
        "p:\\",
        "c:\\",
        "/users/",
        "/home/",
        "universities/",
        "test-corpus/",
    ] {
        if lower.contains(marker) {
            return Err(format!(
                "PII check failed: found forbidden path marker `{marker}`"
            ));
        }
    }
    for term in denylist {
        let needle = term.trim();
        if needle.len() < 4 {
            continue;
        }
        if lower.contains(&needle.to_ascii_lowercase()) {
            return Err(format!(
                "PII check failed: found leaked identifier `{needle}`"
            ));
        }
    }
    Ok(())
}

fn build_pii_denylist(manifest: &[ManifestEntry]) -> Vec<String> {
    let mut terms = Vec::new();
    for env_key in ["USERNAME", "USER", "COMPUTERNAME", "HOSTNAME"] {
        if let Ok(val) = std::env::var(env_key)
            && val.len() >= 4
        {
            terms.push(val);
        }
    }
    for entry in manifest.iter().take(500) {
        if let Some(file_name) = Path::new(&entry.rel_path)
            .file_name()
            .and_then(|s| s.to_str())
            && file_name.len() >= 8
        {
            terms.push(file_name.to_owned());
        }
    }
    terms
}

fn percentile_unsorted(values: &[f64], p: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    percentile_sorted(&sorted, p)
}

fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((p.clamp(0.0, 1.0) * (sorted.len() as f64)).ceil() as usize)
        .saturating_sub(1)
        .min(sorted.len() - 1);
    sorted[idx]
}

fn trimmed_mean_sorted(sorted: &[f64], trim_frac: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let cut = (sorted.len() as f64 * trim_frac).floor() as usize;
    if cut * 2 >= sorted.len() {
        return sorted.iter().sum::<f64>() / sorted.len() as f64;
    }
    let slice = &sorted[cut..sorted.len() - cut];
    slice.iter().sum::<f64>() / slice.len() as f64
}

fn geometric_mean(ratios: &[f64]) -> f64 {
    let valid: Vec<f64> = ratios
        .iter()
        .copied()
        .filter(|&v| v > 0.0 && v.is_finite())
        .collect();
    if valid.is_empty() {
        return 0.0;
    }
    let sum_ln: f64 = valid.iter().map(|v| v.ln()).sum();
    (sum_ln / valid.len() as f64).exp()
}

fn safe_ratio(num: f64, den: f64) -> f64 {
    if den <= 0.0 || !num.is_finite() || !den.is_finite() {
        0.0
    } else {
        round_n(num / den, 2)
    }
}

fn pct(part: usize, total: usize) -> f64 {
    if total == 0 {
        0.0
    } else {
        round_n((part as f64 / total as f64) * 100.0, 1)
    }
}

fn round_n(value: f64, decimals: u32) -> f64 {
    if !value.is_finite() {
        return 0.0;
    }
    let factor = 10f64.powi(decimals as i32);
    (value * factor).round() / factor
}

fn read_manifest_sha(args: &AggregateArgs) -> String {
    let meta_path = args.manifest_meta.clone().unwrap_or_else(|| {
        let s = args.manifest.to_string_lossy();
        if let Some(stem) = s.strip_suffix("-manifest.jsonl") {
            Path::new(&format!("{stem}-meta.json")).to_path_buf()
        } else {
            args.manifest.with_extension("meta.json")
        }
    });
    fs::read_to_string(meta_path)
        .ok()
        .and_then(|txt| serde_json::from_str::<ManifestMeta>(&txt).ok())
        .map(|m| m.manifest_sha256)
        .unwrap_or_else(|| "unknown".to_owned())
}

fn load_parallel_summary(path: Option<&Path>) -> Result<Option<ParallelBatchSummary>, String> {
    let Some(p) = path else {
        return Ok(None);
    };
    if !p.is_file() {
        return Ok(None);
    }
    let txt = fs::read_to_string(p).map_err(|err| format!("read parallel summary: {err}"))?;
    let parsed: ParallelBatchSummary =
        serde_json::from_str(&txt).map_err(|err| format!("parse parallel summary: {err}"))?;
    Ok(Some(parsed))
}

fn load_calibration_note(path: Option<&Path>) -> Result<Option<CalibrationNote>, String> {
    let Some(p) = path else {
        return Ok(None);
    };
    if !p.is_file() {
        return Ok(None);
    }
    let txt = fs::read_to_string(p).map_err(|err| format!("read calibration note: {err}"))?;
    let parsed: CalibrationNote =
        serde_json::from_str(&txt).map_err(|err| format!("parse calibration note: {err}"))?;
    Ok(Some(parsed))
}

fn detect_environment(
    rocx_version: &str,
    word_version: &str,
    manifest_sha256: &str,
    block_size: usize,
    total_manifest_files: usize,
    paired_all_ok_files: usize,
) -> EnvironmentMeta {
    let logical_cores = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1);
    let (os, cpu, ram_gb) = query_windows_hw_info().unwrap_or_else(|| {
        (
            std::env::consts::OS.to_owned(),
            std::env::consts::ARCH.to_owned(),
            0.0,
        )
    });
    EnvironmentMeta {
        captured_utc: now_utc_iso8601(),
        os,
        cpu,
        logical_cores,
        ram_gb,
        rocx_version: rocx_version.to_owned(),
        word_version: word_version.to_owned(),
        manifest_sha256: manifest_sha256.to_owned(),
        block_size,
        total_manifest_files,
        paired_all_ok_files,
    }
}

fn query_windows_hw_info() -> Option<(String, String, f64)> {
    if !cfg!(windows) {
        return None;
    }
    let out = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "$os=(Get-CimInstance Win32_OperatingSystem); $cpu=(Get-CimInstance Win32_Processor | Select-Object -First 1); $cs=(Get-CimInstance Win32_ComputerSystem); \"$($os.Caption.Trim()) ($($os.Version))|$($cpu.Name.Trim())|$([Math]::Round([double]$cs.TotalPhysicalMemory/1GB,1))\"",
        ])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&out.stdout);
    let parts: Vec<&str> = line.trim().split('|').collect();
    if parts.len() != 3 {
        return None;
    }
    let ram = parts[2].trim().parse::<f64>().unwrap_or(0.0);
    Some((parts[0].trim().to_owned(), parts[1].trim().to_owned(), ram))
}

fn collect_disk_footprint() -> Vec<FootprintEntry> {
    let mut entries = Vec::new();
    let pairs = [
        ("Rocx Desktop (rocx.exe)", "target/release/rocx.exe"),
        ("Rocx CLI (rocx-cli.exe)", "target/release/rocx-cli.exe"),
        (
            "Rocx Sandbox Worker",
            "target/release/rocx-sandbox-worker.exe",
        ),
    ];
    for (label, path) in pairs {
        if let Ok(meta) = fs::metadata(path) {
            entries.push(FootprintEntry {
                label: label.to_owned(),
                size_mb: round_n(meta.len() as f64 / (1024.0 * 1024.0), 1),
            });
        }
    }
    if let (Ok(cli), Ok(worker)) = (
        fs::metadata("target/release/rocx-cli.exe"),
        fs::metadata("target/release/rocx-sandbox-worker.exe"),
    ) {
        entries.push(FootprintEntry {
            label: "Rocx Headless Total".to_owned(),
            size_mb: round_n((cli.len() + worker.len()) as f64 / (1024.0 * 1024.0), 1),
        });
    }
    entries
}

pub fn now_utc_iso8601() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Civil date conversion (Howard Hinnant's algorithm) without extra date crate.
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}Z")
}

fn render_summary_markdown(report: &BenchmarkReport) -> String {
    let mut md = String::new();
    md.push_str("# Microsoft Word vs. Rocx Comparative Benchmark\n\n");
    md.push_str(&format!(
        "- Captured: `{}`\n- OS: `{}`\n- CPU: `{}` ({} logical cores, {:.1} GB RAM)\n- Word: `{}`\n- Rocx: `{}`\n- Manifest: `{}` ({} files, {} paired all-ok)\n\n",
        report.environment.captured_utc,
        report.environment.os,
        report.environment.cpu,
        report.environment.logical_cores,
        report.environment.ram_gb,
        report.environment.word_version,
        report.environment.rocx_version,
        report.environment.manifest_sha256,
        report.environment.total_manifest_files,
        report.environment.paired_all_ok_files,
    ));
    md.push_str("| Format | Operation | Paired | Rocx p50 (ms) | Word p50 (ms) | Rocx p95 (ms) | Word p95 (ms) | Median Speedup | GeoMean | Rocx Faster |\n");
    md.push_str("| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |\n");
    for s in &report.paired_stages {
        md.push_str(&format!(
            "| `{}` | `{}` | {} | {:.2} | {:.2} | {:.2} | {:.2} | {:.2}x | {:.2}x | {:.1}% |\n",
            s.format,
            s.stage,
            s.paired_count,
            s.rocx.p50_ms,
            s.word.p50_ms,
            s.rocx.p95_ms,
            s.word.p95_ms,
            s.median_speedup,
            s.geometric_mean_speedup,
            s.rocx_faster_pct,
        ));
    }
    md
}
