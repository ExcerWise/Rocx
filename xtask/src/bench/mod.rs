//! Feature-gated comparative benchmark harness comparing Microsoft Word and Rocx.

mod aggregate;
mod args;
mod checkpoint;
mod manifest;
mod rocx_runner;
mod types;
mod validate;
mod word_runner;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use args::{BenchCommand, RunArgs, parse_bench_args};
use checkpoint::{CheckpointWriter, build_alternated_schedule, load_checkpoint};
use manifest::{build_manifest, load_manifest};
use rocx_runner::RocxBenchRunner;
use types::{BenchEngine, ManifestEntry, OutcomeCode, ParallelBatchSummary};
use word_runner::WordBenchRunner;

/// Entry point for `cargo run --release --locked -p xtask --features bench -- bench ...`.
pub fn run_bench_cli<'a>(iter: impl IntoIterator<Item = &'a str>) -> Result<(), String> {
    match parse_bench_args(iter)? {
        BenchCommand::Manifest(args) => {
            build_manifest(&args)?;
            Ok(())
        }
        BenchCommand::Run(args) => run_benchmark(&args),
        BenchCommand::Aggregate(args) => {
            aggregate::run_aggregate(&args)?;
            Ok(())
        }
        BenchCommand::ExportSite(args) => aggregate::run_export_site(&args),
    }
}

fn run_benchmark(args: &RunArgs) -> Result<(), String> {
    let mut entries = load_manifest(&args.manifest)?;
    if let Some(limit) = args.limit {
        entries.truncate(limit);
    }
    if entries.is_empty() {
        return Err("manifest contains zero entries".to_owned());
    }

    let scratch_dir = args.scratch_dir.clone().unwrap_or_else(|| {
        std::env::temp_dir().join(format!("rocx-word-bench-{}", std::process::id()))
    });
    fs::create_dir_all(&scratch_dir)
        .map_err(|err| format!("create scratch dir {}: {err}", scratch_dir.display()))?;
    fs::create_dir_all(&args.out_dir)
        .map_err(|err| format!("create out dir {}: {err}", args.out_dir.display()))?;

    let results_path = args.out_dir.join("results.jsonl");
    if let Some(workers) = args.parallel_workers {
        return run_rocx_parallel(args, &entries, &scratch_dir, workers);
    }

    let result = run_serial_paired(args, &entries, &results_path, &scratch_dir);
    let _ = fs::remove_dir_all(&scratch_dir);
    result
}

fn run_serial_paired(
    args: &RunArgs,
    entries: &[ManifestEntry],
    results_path: &Path,
    scratch_dir: &Path,
) -> Result<(), String> {
    let completed: HashSet<(String, BenchEngine)> = if args.resume {
        let (recs, keys) = load_checkpoint(results_path)?;
        println!(
            "bench: resuming from {} completed record(s) in {}",
            recs.len(),
            results_path.display()
        );
        keys
    } else {
        if results_path.is_file() {
            fs::remove_file(results_path)
                .map_err(|err| format!("clear existing {}: {err}", results_path.display()))?;
        }
        HashSet::new()
    };

    let mut writer = CheckpointWriter::open_append(results_path)?;
    let schedule = build_alternated_schedule(entries.len(), args.block_size, &args.engines);
    let total_scheduled = schedule.len();

    let rocx = if args.engines.contains(&BenchEngine::Rocx) {
        Some(RocxBenchRunner::new(
            args.worker_exe.clone(),
            Duration::from_secs(args.open_timeout_secs),
            args.measure_paginate,
        )?)
    } else {
        None
    };

    let outer_word_timeout = Duration::from_secs(
        args.open_timeout_secs
            .saturating_add(args.save_timeout_secs)
            .saturating_add(args.export_timeout_secs)
            .saturating_add(15),
    );
    let mut word = if args.engines.contains(&BenchEngine::Word) {
        Some(WordBenchRunner::new(
            args.exporter_dll.clone(),
            args.max_word_exports,
            args.dialog_grace_ms,
            outer_word_timeout,
            args.measure_paginate,
        )?)
    } else {
        None
    };

    let start = Instant::now();
    let mut executed = 0usize;
    let mut skipped = 0usize;
    let mut ok_count = 0usize;
    let mut non_ok = 0usize;

    for item in schedule {
        let entry = &entries[item.entry_index];
        let key = (entry.file_id.clone(), item.engine);
        if completed.contains(&key) {
            skipped += 1;
            continue;
        }
        let input_path = resolve_entry_path(&args.corpus_root, entry);
        let rec = match item.engine {
            BenchEngine::Rocx => {
                let runner = rocx.as_ref().ok_or("rocx runner missing")?;
                runner.run_one(entry, &input_path, scratch_dir, item.block_index)
            }
            BenchEngine::Word => {
                let runner = word.as_mut().ok_or("word runner missing")?;
                runner.run_one(entry, &input_path, scratch_dir, item.block_index)
            }
        };
        if rec.outcome == OutcomeCode::Ok {
            ok_count += 1;
        } else {
            non_ok += 1;
        }
        writer.append(&rec)?;
        executed += 1;

        if executed.is_multiple_of(50) || executed + skipped == total_scheduled {
            let elapsed = start.elapsed().as_secs_f64();
            let rate = if elapsed > 0.0 {
                executed as f64 / elapsed
            } else {
                0.0
            };
            let remaining = total_scheduled.saturating_sub(executed + skipped);
            let eta_min = if rate > 0.0 {
                (remaining as f64 / rate) / 60.0
            } else {
                0.0
            };
            println!(
                "bench: {}/{} (exec={}, skip={}, ok={}, non_ok={}, {:.2} ops/s, ETA {:.1} min)",
                executed + skipped,
                total_scheduled,
                executed,
                skipped,
                ok_count,
                non_ok,
                rate,
                eta_min,
            );
        }
    }
    Ok(())
}

fn run_rocx_parallel(
    args: &RunArgs,
    entries: &[ManifestEntry],
    scratch_dir: &Path,
    workers: usize,
) -> Result<(), String> {
    if !args.engines.contains(&BenchEngine::Rocx) {
        return Err("`--parallel-workers` is only supported for `--engines rocx`".to_owned());
    }
    let runner = Arc::new(RocxBenchRunner::new(
        args.worker_exe.clone(),
        Duration::from_secs(args.open_timeout_secs),
        false,
    )?);
    let next_idx = Mutex::new(0usize);
    let total_ok = Mutex::new(0usize);
    let total_bytes = Mutex::new(0u64);
    let start = Instant::now();

    thread::scope(|scope| {
        for worker_id in 0..workers {
            let runner_ref = Arc::clone(&runner);
            let idx_ref = &next_idx;
            let ok_ref = &total_ok;
            let bytes_ref = &total_bytes;
            let worker_scratch = scratch_dir.join(format!("w-{worker_id}"));
            let corpus_root = &args.corpus_root;
            scope.spawn(move || {
                loop {
                    let idx = {
                        let mut guard = idx_ref.lock().unwrap_or_else(|e| e.into_inner());
                        let cur = *guard;
                        if cur >= entries.len() {
                            break;
                        }
                        *guard += 1;
                        cur
                    };
                    let entry = &entries[idx];
                    let input_path = resolve_entry_path(corpus_root, entry);
                    let rec = runner_ref.run_one(entry, &input_path, &worker_scratch, 0);
                    if rec.outcome == OutcomeCode::Ok {
                        *ok_ref.lock().unwrap_or_else(|e| e.into_inner()) += 1;
                        *bytes_ref.lock().unwrap_or_else(|e| e.into_inner()) += entry.size_bytes;
                    }
                }
            });
        }
    });

    let wall_seconds = start.elapsed().as_secs_f64();
    let succeeded = *total_ok.lock().unwrap_or_else(|e| e.into_inner());
    let ok_bytes = *total_bytes.lock().unwrap_or_else(|e| e.into_inner());
    let summary = ParallelBatchSummary {
        workers,
        total_files: entries.len(),
        succeeded,
        wall_seconds: (wall_seconds * 100.0).round() / 100.0,
        files_per_sec: if wall_seconds > 0.0 {
            ((succeeded as f64 / wall_seconds) * 100.0).round() / 100.0
        } else {
            0.0
        },
        mb_per_sec: if wall_seconds > 0.0 {
            (((ok_bytes as f64 / (1024.0 * 1024.0)) / wall_seconds) * 100.0).round() / 100.0
        } else {
            0.0
        },
    };
    let out_path = args.out_dir.join("parallel-rocx.json");
    let json = serde_json::to_string_pretty(&summary)
        .map_err(|err| format!("serialize parallel summary: {err}"))?;
    fs::write(&out_path, json).map_err(|err| format!("write {}: {err}", out_path.display()))?;
    let _ = fs::remove_dir_all(scratch_dir);
    println!(
        "bench parallel: {} workers, {}/{} ok in {:.2}s ({:.2} files/s, {:.2} MB/s) -> {}",
        summary.workers,
        summary.succeeded,
        summary.total_files,
        summary.wall_seconds,
        summary.files_per_sec,
        summary.mb_per_sec,
        out_path.display()
    );
    Ok(())
}

fn resolve_entry_path(corpus_root: &Path, entry: &ManifestEntry) -> PathBuf {
    corpus_root.join(entry.rel_path.replace('/', std::path::MAIN_SEPARATOR_STR))
}

#[cfg(test)]
mod tests;
