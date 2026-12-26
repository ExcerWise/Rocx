//! Command-line argument parsing for `xtask bench`.

use std::path::PathBuf;

use super::types::BenchEngine;

/// Parsed top-level command for `xtask bench`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BenchCommand {
    Manifest(ManifestArgs),
    Run(RunArgs),
    Aggregate(AggregateArgs),
    ExportSite(ExportSiteArgs),
}

/// Options for `xtask bench manifest`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestArgs {
    pub corpus_root: PathBuf,
    pub out_dir: PathBuf,
    pub per_format: usize,
    pub seed: String,
    pub name: String,
}

/// Options for `xtask bench run`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunArgs {
    pub corpus_root: PathBuf,
    pub manifest: PathBuf,
    pub out_dir: PathBuf,
    pub worker_exe: PathBuf,
    pub exporter_dll: PathBuf,
    pub engines: Vec<BenchEngine>,
    pub block_size: usize,
    pub limit: Option<usize>,
    pub resume: bool,
    pub measure_paginate: bool,
    pub parallel_workers: Option<usize>,
    pub max_word_exports: usize,
    pub dialog_grace_ms: u64,
    pub open_timeout_secs: u64,
    pub save_timeout_secs: u64,
    pub export_timeout_secs: u64,
    pub scratch_dir: Option<PathBuf>,
}

/// Options for `xtask bench aggregate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AggregateArgs {
    pub manifest: PathBuf,
    pub manifest_meta: Option<PathBuf>,
    pub results: PathBuf,
    pub out_dir: PathBuf,
    pub parallel_results: Option<PathBuf>,
    pub calibration_json: Option<PathBuf>,
    pub rocx_version: String,
    pub block_size: usize,
}

/// Options for `xtask bench export-site`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportSiteArgs {
    pub report_json: PathBuf,
    pub manifest: PathBuf,
    pub site_out: PathBuf,
}

pub fn parse_bench_args<'a>(
    iter: impl IntoIterator<Item = &'a str>,
) -> Result<BenchCommand, String> {
    let args: Vec<&str> = iter.into_iter().collect();
    let Some(sub) = args.first().copied() else {
        return Err(usage_text().to_owned());
    };
    match sub {
        "manifest" => parse_manifest_args(&args[1..]).map(BenchCommand::Manifest),
        "run" => parse_run_args(&args[1..]).map(BenchCommand::Run),
        "aggregate" => parse_aggregate_args(&args[1..]).map(BenchCommand::Aggregate),
        "export-site" => parse_export_site_args(&args[1..]).map(BenchCommand::ExportSite),
        "--help" | "-h" | "help" => Err(usage_text().to_owned()),
        other => Err(format!(
            "unknown bench subcommand `{other}`\n{}",
            usage_text()
        )),
    }
}

pub const fn usage_text() -> &'static str {
    "usage: cargo run --release --locked -p xtask --features bench -- bench <manifest|run|aggregate|export-site> [options]"
}

fn next_val<'a>(args: &[&'a str], idx: &mut usize, flag: &str) -> Result<&'a str, String> {
    *idx += 1;
    args.get(*idx)
        .copied()
        .ok_or_else(|| format!("missing value for `{flag}`"))
}

fn parse_usize(raw: &str, flag: &str) -> Result<usize, String> {
    raw.parse::<usize>()
        .map_err(|_| format!("invalid integer `{raw}` for `{flag}`"))
}

fn parse_u64(raw: &str, flag: &str) -> Result<u64, String> {
    raw.parse::<u64>()
        .map_err(|_| format!("invalid integer `{raw}` for `{flag}`"))
}

fn parse_engines(raw: &str) -> Result<Vec<BenchEngine>, String> {
    let mut out = Vec::new();
    for token in raw.split(',').map(|s| s.trim().to_ascii_lowercase()) {
        let engine = match token.as_str() {
            "word" => BenchEngine::Word,
            "rocx" => BenchEngine::Rocx,
            other => return Err(format!("unknown engine `{other}` (expected word,rocx)")),
        };
        if !out.contains(&engine) {
            out.push(engine);
        }
    }
    if out.is_empty() {
        return Err("`--engines` must include at least one engine".to_owned());
    }
    Ok(out)
}

fn parse_manifest_args(args: &[&str]) -> Result<ManifestArgs, String> {
    let mut out = ManifestArgs {
        corpus_root: PathBuf::from("../rocx-data"),
        out_dir: PathBuf::from("../rocx-data/baselines/benchmarks"),
        per_format: 4_000,
        seed: "rocx-word-bench-2026-12-25".to_owned(),
        name: "word-vs-rocx-12k".to_owned(),
    };
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--corpus-root" => {
                out.corpus_root = PathBuf::from(next_val(args, &mut i, "--corpus-root")?)
            }
            "--out-dir" => out.out_dir = PathBuf::from(next_val(args, &mut i, "--out-dir")?),
            "--per-format" => {
                out.per_format =
                    parse_usize(next_val(args, &mut i, "--per-format")?, "--per-format")?;
            }
            "--seed" => out.seed = next_val(args, &mut i, "--seed")?.to_owned(),
            "--name" => out.name = next_val(args, &mut i, "--name")?.to_owned(),
            other => return Err(format!("unknown flag `{other}` for `bench manifest`")),
        }
        i += 1;
    }
    if out.per_format == 0 {
        return Err("`--per-format` must be >= 1".to_owned());
    }
    Ok(out)
}

fn parse_run_args(args: &[&str]) -> Result<RunArgs, String> {
    let mut out = RunArgs {
        corpus_root: PathBuf::from("../rocx-data"),
        manifest: PathBuf::from(
            "../rocx-data/baselines/benchmarks/word-vs-rocx-12k-manifest.jsonl",
        ),
        out_dir: PathBuf::from("target/bench-word"),
        worker_exe: PathBuf::from("target/release/rocx-sandbox-worker.exe"),
        exporter_dll: PathBuf::from("tools/word-exporter/bin/Release/net11.0/WordExporter.dll"),
        engines: vec![BenchEngine::Word, BenchEngine::Rocx],
        block_size: 50,
        limit: None,
        resume: false,
        measure_paginate: false,
        parallel_workers: None,
        max_word_exports: 100,
        dialog_grace_ms: 5_000,
        open_timeout_secs: 30,
        save_timeout_secs: 60,
        export_timeout_secs: 60,
        scratch_dir: None,
    };
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--corpus-root" => {
                out.corpus_root = PathBuf::from(next_val(args, &mut i, "--corpus-root")?)
            }
            "--manifest" => out.manifest = PathBuf::from(next_val(args, &mut i, "--manifest")?),
            "--out-dir" => out.out_dir = PathBuf::from(next_val(args, &mut i, "--out-dir")?),
            "--worker-exe" => {
                out.worker_exe = PathBuf::from(next_val(args, &mut i, "--worker-exe")?)
            }
            "--exporter-dll" => {
                out.exporter_dll = PathBuf::from(next_val(args, &mut i, "--exporter-dll")?)
            }
            "--engines" => out.engines = parse_engines(next_val(args, &mut i, "--engines")?)?,
            "--block-size" => {
                out.block_size =
                    parse_usize(next_val(args, &mut i, "--block-size")?, "--block-size")?
            }
            "--limit" => {
                out.limit = Some(parse_usize(next_val(args, &mut i, "--limit")?, "--limit")?)
            }
            "--resume" => out.resume = true,
            "--measure-paginate" => out.measure_paginate = true,
            "--parallel-workers" => {
                out.parallel_workers = Some(parse_usize(
                    next_val(args, &mut i, "--parallel-workers")?,
                    "--parallel-workers",
                )?);
            }
            "--max-word-exports" => {
                out.max_word_exports = parse_usize(
                    next_val(args, &mut i, "--max-word-exports")?,
                    "--max-word-exports",
                )?;
            }
            "--dialog-grace-ms" => {
                out.dialog_grace_ms = parse_u64(
                    next_val(args, &mut i, "--dialog-grace-ms")?,
                    "--dialog-grace-ms",
                )?;
            }
            "--open-timeout-secs" => {
                out.open_timeout_secs = parse_u64(
                    next_val(args, &mut i, "--open-timeout-secs")?,
                    "--open-timeout-secs",
                )?;
            }
            "--save-timeout-secs" => {
                out.save_timeout_secs = parse_u64(
                    next_val(args, &mut i, "--save-timeout-secs")?,
                    "--save-timeout-secs",
                )?;
            }
            "--export-timeout-secs" => {
                out.export_timeout_secs = parse_u64(
                    next_val(args, &mut i, "--export-timeout-secs")?,
                    "--export-timeout-secs",
                )?;
            }
            "--scratch-dir" => {
                out.scratch_dir = Some(PathBuf::from(next_val(args, &mut i, "--scratch-dir")?))
            }
            other => return Err(format!("unknown flag `{other}` for `bench run`")),
        }
        i += 1;
    }
    if out.block_size == 0 {
        return Err("`--block-size` must be >= 1".to_owned());
    }
    if let Some(workers) = out.parallel_workers
        && workers == 0
    {
        return Err("`--parallel-workers` must be >= 1".to_owned());
    }
    Ok(out)
}

fn parse_aggregate_args(args: &[&str]) -> Result<AggregateArgs, String> {
    let mut out = AggregateArgs {
        manifest: PathBuf::from(
            "../rocx-data/baselines/benchmarks/word-vs-rocx-12k-manifest.jsonl",
        ),
        manifest_meta: None,
        results: PathBuf::from("target/bench-word/results.jsonl"),
        out_dir: PathBuf::from("target/bench-word"),
        parallel_results: None,
        calibration_json: None,
        rocx_version: env!("CARGO_PKG_VERSION").to_owned(),
        block_size: 50,
    };
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--manifest" => out.manifest = PathBuf::from(next_val(args, &mut i, "--manifest")?),
            "--manifest-meta" => {
                out.manifest_meta = Some(PathBuf::from(next_val(args, &mut i, "--manifest-meta")?))
            }
            "--results" => out.results = PathBuf::from(next_val(args, &mut i, "--results")?),
            "--out-dir" => out.out_dir = PathBuf::from(next_val(args, &mut i, "--out-dir")?),
            "--parallel-results" => {
                out.parallel_results =
                    Some(PathBuf::from(next_val(args, &mut i, "--parallel-results")?))
            }
            "--calibration-json" => {
                out.calibration_json =
                    Some(PathBuf::from(next_val(args, &mut i, "--calibration-json")?))
            }
            "--rocx-version" => {
                out.rocx_version = next_val(args, &mut i, "--rocx-version")?.to_owned()
            }
            "--block-size" => {
                out.block_size =
                    parse_usize(next_val(args, &mut i, "--block-size")?, "--block-size")?
            }
            other => return Err(format!("unknown flag `{other}` for `bench aggregate`")),
        }
        i += 1;
    }
    Ok(out)
}

fn parse_export_site_args(args: &[&str]) -> Result<ExportSiteArgs, String> {
    let mut out = ExportSiteArgs {
        report_json: PathBuf::from("target/bench-word/report.json"),
        manifest: PathBuf::from(
            "../rocx-data/baselines/benchmarks/word-vs-rocx-12k-manifest.jsonl",
        ),
        site_out: PathBuf::from("../Rocx-sites/free/src/data/word-benchmark.json"),
    };
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--report-json" => {
                out.report_json = PathBuf::from(next_val(args, &mut i, "--report-json")?)
            }
            "--manifest" => out.manifest = PathBuf::from(next_val(args, &mut i, "--manifest")?),
            "--site-out" => out.site_out = PathBuf::from(next_val(args, &mut i, "--site-out")?),
            other => return Err(format!("unknown flag `{other}` for `bench export-site`")),
        }
        i += 1;
    }
    Ok(out)
}
