# Workspace verification

Run these commands from the Rocx root with the workspace Rust toolchain, rustfmt, Clippy and Python 3.11 or later. Windows uses `python` and other systems use `python3`. Each mode stops on the first failed command.

The verifier builds the sandbox worker in the same profile directory as the test binaries, including the dedicated coverage directory. For manual workspace tests, run `cargo build --locked -p rocx-sandbox-worker` first with the same target directory.

| Command | Checks |
| --- | --- |
| `cargo xtask verify --quick` | Verification tool tests, crate layers, localization catalogs and formatting of changed Rust lines |
| `cargo xtask verify` | Quick checks plus locked workspace compilation, Clippy and tests. Cargo runs all test binaries before reporting failures. |
| `cargo xtask verify --full` | Standard checks plus `cargo deny check` using the repository policy |
| `cargo xtask verify --coverage` | Workspace tests under LLVM instrumentation and an LCOV report in `target/coverage.lcov` |
| `cargo xtask verify --fidelity` | External codec corpus and automatic per-file comparison with the approved snapshot |
| `cargo xtask verify --release` | Full checks, whole-workspace formatting, locked release build, coverage and codec corpus |

Use `rustup component add rustfmt clippy llvm-tools-preview`, `cargo install --locked cargo-deny` and `cargo install --locked cargo-llvm-cov` as needed. On Windows the standard and release modes use `target/verify-build` so workspace builds can link binaries while the launcher is running.

The [CI workflow](../.github/workflows/ci.yml) runs full verification and coverage independently on pull requests, pushes to main and manual dispatch. The coverage job publishes the line percentage and LCOV artifact. This percentage covers the workspace. It does not measure changed-line coverage. CI checks formatting against the PR base or previous push. Local checks compare with HEAD and include untracked Rust files. Use `--base origin/main` to include committed work. The release mode also checks existing formatting debt. External documents and Office applications stay on machines with the relevant local data and software.

## Fidelity history

The corpus defaults to `../rocx-data/test-corpus`. Set `ROCX_CORPUS_DIR` to select an alternate directory. History defaults to `baselines` alongside that directory. Set `ROCX_BASELINE_DIR` to isolate separate collections or engine configurations. Clear `ROCX_CORPUS_FILTER` and `ROCX_CORPUS_LIMIT` before running. The verifier sends each run to a fresh `target/verify/<UTC timestamp>` directory through `ROCX_CORPUS_REPORT_DIR` or the oracle output option.

```powershell
cargo xtask verify --fidelity --format pdf
cargo xtask verify --fidelity --format pdf --approve
cargo xtask verify --fidelity --engine-version "Word 16.0" --oracle --engines word --modes parity
```

Pass the actual engine version for your installation. Put oracle arguments last. Use the existing [fidelity harness](fidelity-testing.md) directly for filtered runs and visual threshold updates. Its metric thresholds still determine visual verdicts. The PDF codec test compares normalized text only.

Each suite (`pdf`, other individual codecs, `all` and `oracle`) has independent UTC-named JSON files. The first run records a snapshot. Later runs compare against the filename in `approved.txt`. Only `--approve` updates that pointer. Use it after reviewing a successful run. Failed, empty, entirely skipped or newly incomplete runs cannot replace a reference. Deliberate fixture replacements require explicit approval. For a smaller collection use a separate history directory.

To promote an existing completed report without rerunning the corpus, specify the revision that produced it. Use the same input directory and unchanged file contents, since hashes are computed at import time.

```powershell
cargo xtask verify --fidelity --format pdf --import-report target/corpus-roundtrip/pdf.tsv --revision HEAD --approve
cargo xtask verify --fidelity --import-report target/fidelity-report/report.tsv --revision HEAD
```

Replace HEAD with the actual commit for historical reports. Imported reports record an unknown working tree state. For a full codec import pass all completed TSV files together. For chunked oracle reports use a separate history directory per chunk.

Snapshots store SHA-256 fingerprints of each file and the corpus, source revision, relative filename, engine, mode, outcome and duration. Oracle snapshots include page counts, text and visual scores, schema errors and semantic differences when reported. Peak memory is included only when a reporter supplies `peak_memory_bytes`. Snapshots omit raw diagnostic text. Keep them private because filenames can be sensitive.

Review the JSON `comparison` lists for fixes, regressions, changed failures, skips, missing or replaced inputs, metric changes and new cases. New failures, newly skipped cases, missing cases and unexpected input replacements fail verification. Performance changes are advisory. A case is flagged when time rises by at least 25% and 100 ms, or reported peak memory rises by at least 25% and 1 MiB. Confirm on comparable hardware with the same worker count and workload before attributing a slowdown to a code change.

## Comparative Word vs. Rocx benchmark

The optional `bench` Cargo feature in `xtask` adds the `bench` subcommand (`manifest`, `run`, `aggregate`, `export-site`) for large-scale paired latency and outcome comparisons against local Microsoft Word on Windows. Default `xtask` builds do not pull in the benchmark dependencies.

- Manifests and raw `results.jsonl` checkpoints stay outside Git (under `../rocx-data/baselines/benchmarks/` and `target/bench-word/`).
- Only compact, PII-scrubbed aggregate JSON generated by `xtask bench export-site` (`<= 50 KiB`) may be exported to `../Rocx-sites/free/src/data/word-benchmark.json`.
- See [benchmarks/README.md](benchmarks/README.md#6-microsoft-word-vs-rocx-comparative-corpus-benchmark-xtask-bench) for commands, fairness controls, and Word registry restoration details.
