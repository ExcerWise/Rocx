# Rocx Fidelity &amp; Benchmark Dashboard

> Interactive local dashboard: open [`index.html`](index.html) directly in any browser (`file://` or HTTP — zero external dependencies, backed by [`benchmark-data.json`](benchmark-data.json)).

## Test Environment

| Property | Value |
| --- | --- |
| **Captured (UTC)** | `2026-12-10T10:12:43Z` |
| **OS** | `Microsoft Windows 11 Pro Insider Preview (10.0.26220)` |
| **CPU / RAM** | `Intel(R) Core(TM) i7-14700` (28 logical cores) · `63.7 GB` RAM |
| **Toolchain** | `rustc 1.100.0 (0ef1bc386 2026-11-09)` |
| **Rocx CLI** | `rocx-cli 0.2.0` (`--release`, `opt-level = 3`, `lto = "thin"`) |
| **Reference Engines** | **Microsoft Word** (`tools/word-exporter` STA COM) · **LibreOffice** `26.8.3.1` · **Euro-Office** (`x2t.exe`) |

---

## 1. External-Oracle Document Fidelity (`45 / 45` Executable Cases Passed)

Measured with `cargo run --release -p xtask -- fidelity --engines auto --modes noop,dirty --save-all-diffs` against all three reference engines on the 8 core baseline fixtures (`48` matrix combinations: `45` passed, `0` failed, `0` regressed, `3` `.odt` `dirty` cases skipped because the `edit.insertText` + `edit.undo` dirty pass targets `.docx`).

| Metric | `.docx` (7 fixtures × 3 engines × 2 modes = 42 cases) | `.odt` (1 fixture × 3 engines × `noop` = 3 cases) |
| --- | --- | --- |
| **Pass / Fail / Regressed** | `42 / 0 / 0` | `3 / 0 / 0` |
| **Page Count Match** | `42 / 42` (`100%`) | `3 / 3` (`100%`) |
| **Min 8×8 Luminance SSIM** | `1.000000` (all 42 cases) | `1.000000` (Word) · `0.999826` (Euro-Office) · `0.993863` (LibreOffice) |
| **Max Pixel Delta (&gt;12/255)** | `0.0000%` | `0.0000%` (Word) · `0.017%` (Euro-Office) · `0.15%` (LibreOffice) |
| **Min Text Dice Similarity** | `1.000000` (all 42 cases) | `1.000000` (Word, LibreOffice) · `0.944444` (Euro-Office) |
| **New Schema Errors** | `0` across all 42 cases (`OpenXmlValidator`) | `0` across all 3 cases (ODF container &amp; XML) |
| **Missing ZIP / Media Parts** | `0` across all 42 cases | `0` across all 3 cases |

<details>
<summary>Full 48-entry fidelity breakdown (all 8 fixtures × 3 engines × noop/dirty)</summary>

| Fixture | Engine | Mode | Verdict | Pages | Min SSIM | Text Sim | +Schema Errs | Missing Parts |
| --- | --- | --- | --- | --- | ---: | ---: | ---: | ---: |
| `01-typography-paragraphs.docx` | `word` | `noop` / `dirty` | `pass` | `1/1` | `1.0000` | `1.0000` | `0` | `0` |
| `01-typography-paragraphs.docx` | `libreoffice` | `noop` / `dirty` | `pass` | `1/1` | `1.0000` | `1.0000` | `0` | `0` |
| `01-typography-paragraphs.docx` | `eurooffice` | `noop` / `dirty` | `pass` | `1/1` | `1.0000` | `1.0000` | `0` | `0` |
| `02-tables-merges-borders.docx` | `word` | `noop` / `dirty` | `pass` | `1/1` | `1.0000` | `1.0000` | `0` | `0` |
| `02-tables-merges-borders.docx` | `libreoffice` | `noop` / `dirty` | `pass` | `1/1` | `1.0000` | `1.0000` | `0` | `0` |
| `02-tables-merges-borders.docx` | `eurooffice` | `noop` / `dirty` | `pass` | `1/1` | `1.0000` | `1.0000` | `0` | `0` |
| `03-lists-numbering.docx` | `word` | `noop` / `dirty` | `pass` | `1/1` | `1.0000` | `1.0000` | `0` | `0` |
| `03-lists-numbering.docx` | `libreoffice` | `noop` / `dirty` | `pass` | `1/1` | `1.0000` | `1.0000` | `0` | `0` |
| `03-lists-numbering.docx` | `eurooffice` | `noop` / `dirty` | `pass` | `1/1` | `1.0000` | `1.0000` | `0` | `0` |
| `04-headers-footers-multipage.docx` | `word` | `noop` / `dirty` | `pass` | `2/2` | `1.0000` | `1.0000` | `0` | `0` |
| `04-headers-footers-multipage.docx` | `libreoffice` | `noop` / `dirty` | `pass` | `2/2` | `1.0000` | `1.0000` | `0` | `0` |
| `04-headers-footers-multipage.docx` | `eurooffice` | `noop` / `dirty` | `pass` | `2/2` | `1.0000` | `1.0000` | `0` | `0` |
| `05-footnotes-hyperlinks.docx` | `word` | `noop` / `dirty` | `pass` | `1/1` | `1.0000` | `1.0000` | `0` | `0` |
| `05-footnotes-hyperlinks.docx` | `libreoffice` | `noop` / `dirty` | `pass` | `1/1` | `1.0000` | `1.0000` | `0` | `0` |
| `05-footnotes-hyperlinks.docx` | `eurooffice` | `noop` / `dirty` | `pass` | `1/1` | `1.0000` | `1.0000` | `0` | `0` |
| `06-libreoffice-authored.docx` | `word` | `noop` / `dirty` | `pass` | `1/1` | `1.0000` | `1.0000` | `0` | `0` |
| `06-libreoffice-authored.docx` | `libreoffice` | `noop` / `dirty` | `pass` | `1/1` | `1.0000` | `1.0000` | `0` | `0` |
| `06-libreoffice-authored.docx` | `eurooffice` | `noop` / `dirty` | `pass` | `1/1` | `1.0000` | `1.0000` | `0` | `0` |
| `07-libreoffice-native.odt` | `word` | `noop` | `pass` | `1/1` | `1.0000` | `1.0000` | `0` | `0` |
| `07-libreoffice-native.odt` | `libreoffice` | `noop` | `pass` | `1/1` | `0.9939` | `1.0000` | `0` | `0` |
| `07-libreoffice-native.odt` | `eurooffice` | `noop` | `pass` | `1/1` | `0.9998` | `0.9444` | `0` | `0` |
| `07-libreoffice-native.odt` | all 3 | `dirty` | `skipped` | — | — | — | — | `.docx`-only mode |
| `08-eurooffice-authored.docx` | `word` | `noop` / `dirty` | `pass` | `1/1` | `1.0000` | `1.0000` | `0` | `0` |
| `08-eurooffice-authored.docx` | `libreoffice` | `noop` / `dirty` | `pass` | `1/1` | `1.0000` | `1.0000` | `0` | `0` |
| `08-eurooffice-authored.docx` | `eurooffice` | `noop` / `dirty` | `pass` | `1/1` | `1.0000` | `1.0000` | `0` | `0` |

</details>

---

## 2. Visual Roundtrip Proof (`Baseline | Roundtrip | Diff`)

Each 3-panel image below is rasterized directly from the reference engine's PDF before (`Baseline`, left) and after (`Roundtrip`, middle) a Rocx pass, with the pixel-delta overlay on the right (`Diff`):

| Tables, Cell Merges &amp; Borders (Microsoft Word · `dirty` · `SSIM 1.0000`) | Multi-Page Headers, Footers &amp; Margins (Microsoft Word · `dirty` · `SSIM 1.0000`) |
| --- | --- |
| ![Tables Word Dirty Diff](diffs/02-tables-word-dirty.png) | ![Headers Footers Word Dirty Diff](diffs/04-headers-word-dirty.png) |

| LibreOffice-Authored `.docx` (LibreOffice · `dirty` · `SSIM 1.0000`) | Native `.odt` Roundtrip (Microsoft Word · `noop` · `SSIM 1.0000`) |
| --- | --- |
| ![LibreOffice Authored Dirty Diff](diffs/06-libreoffice-dirty.png) | ![Native ODT Word Noop Diff](diffs/07-odt-word-noop.png) |

---

## 3. Headless CLI &amp; Footprint Benchmarks (`rocx-cli` vs. LibreOffice)

All LibreOffice runs use `--headless --norestore --nolockcheck -env:UserInstallation=<fresh_temp_dir>` to match safe concurrent CI/backend execution without profile lock collisions. Every `rocx-cli` run automatically parses inputs inside an isolated `rocx-sandbox-worker` process; peak RAM captures the maximum `PeakWorkingSet64` across both the CLI process and any spawned worker (`soffice.bin` for LibreOffice).

### Binary &amp; Installed Disk Footprint

| Artifact / Suite | Category | Disk Size |
| --- | --- | ---: |
| `rocx-cli.exe` | Headless CLI binary | `63.35 MiB` (`66,432,512` B) |
| `rocx-sandbox-worker.exe` | OS-confined parser worker | `33.53 MiB` (`35,154,944` B) |
| **`rocx-cli + rocx-sandbox-worker`** | **Total headless deployment** | **`96.88 MiB`** |
| `rocx.exe` | Native desktop editor | `106.50 MiB` |
| LibreOffice `26.8.3.1` (installed) | Reference office suite | `739.0 MiB` (`7.6×` larger) |
| Euro-Office (installed) | Reference office suite | `1,737.5 MiB` (`17.9×` larger) |

### Conversion &amp; Inspection Latency (1 warmup + 5 measured runs; 3 runs for 182-page spec)

| Workload | `rocx-cli` Median | `rocx-cli` Peak RAM | LibreOffice Median | LibreOffice Peak RAM | Speedup |
| --- | ---: | ---: | ---: | ---: | ---: |
| Cold-start `--version` | **`24.05 ms`** (`p95 31.74 ms`) | `2.6 MB` | `160.33 ms` (`p95 184.79 ms`) | `44.5 MB` | **`6.7×`** |
| Small tables `.docx` -&gt; `.pdf` (1 page) | **`109.46 ms`** (`p95 122.68 ms`) | `39.5 MB` | `2,970.75 ms` (`p95 3,311.31 ms`) | `318.9 MB` | **`27.1×`** |
| Multi-page `.docx` -&gt; `.pdf` (headers/footers) | **`107.86 ms`** (`p95 124.15 ms`) | `39.3 MB` | `2,881.24 ms` (`p95 3,342.80 ms`) | `319.1 MB` | **`26.7×`** |
| 182-page OOXML Spec `.docx` -&gt; `.pdf` (`35,983` words) | **`4,638.83 ms`** | `291.6 MB` | `5,798.69 ms` | `421.4 MB` | **`1.25×`** |
| 182-page OOXML Spec `.docx` -&gt; `.html` | **`370.53 ms`** | `77.2 MB` | `5,221.23 ms` | `345.6 MB` | **`14.1×`** |
| 182-page OOXML Spec `.docx` -&gt; `.md` | **`360.49 ms`** | `77.1 MB` | — | — | — |
| 182-page OOXML Spec `inspect --summary --json` | **`744.23 ms`** | `256.6 MB` | — | — | — |

---

## 4. 15,504-File Real-World Corpus Stress Test

Results from the release-build sandboxed corpus sweep across `15,886` scanned files (`15,504` supported tested, `234,450` rendered pages, `12` worker jobs on 28 logical cores, `45 s` per-file limit, `SandboxedDocumentLoader::standard()`):

- **Host stability:** `0` timeouts, `0` host crashes, and `0` panics across all `15,504` files (`200.44 s` total wall time).
- **Sandbox containment under adversarial/corrupt files:** `283` rejected inputs cleanly contained inside `rocx-sandbox-worker` (including `217` password-encrypted files, `3` PDF workers killed cleanly at the `512 MiB` / `536,870,912`-byte memory cap, `1` PDF raster bomb rejected at `93,372,928 px` &gt; `16,777,216 px`, and `3` oversized plain-text files rejected above the `500,000`-line XML node budget).

| Format | Tested | Succeeded | Rejected | Pages | Load p50 (ms) | Total p50 (ms) | Total p95 (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `docx` | `1,865` | `1,854` | `11` | `2,917` | `63.00` | `67.99` | `203.85` |
| `doc` | `327` | `319` | `8` | `1,692` | `56.13` | `69.77` | `465.43` |
| `pdf` | `6,464` | `6,206` | `258` | `42,031` | `55.02` | `68.75` | `794.53` |
| `rtf` | `606` | `606` | `0` | `962` | `62.96` | `64.45` | `192.23` |
| `txt` | `6,235` | `6,229` | `6` | `186,835` | `41.35` | `73.54` | `297.16` |
| `odt` | `4` | `4` | `0` | `8` | `36.18` | `37.62` | `42.94` |
| `wpd` | `3` | `3` | `0` | `5` | `30.63` | `57.20` | `116.94` |
| **ALL** | **`15,504`** | **`15,221`** | **`283`** | **`234,450`** | **`48.65`** | **`70.38`** | **`475.95`** |

---

## 5. Reproduce Locally

```powershell
# 1. Build release binaries
cargo build --release --locked -p rocx -p rocx-cli -p rocx-sandbox-worker

# 2. Run the 4-layer external-oracle fidelity harness
cargo run --release -p xtask -- fidelity `
  --input fixtures/fidelity/01-typography-paragraphs.docx `
  --input fixtures/fidelity/02-tables-merges-borders.docx `
  --input fixtures/fidelity/03-lists-numbering.docx `
  --input fixtures/fidelity/04-headers-footers-multipage.docx `
  --input fixtures/fidelity/05-footnotes-hyperlinks.docx `
  --input fixtures/fidelity/06-libreoffice-authored.docx `
  --input fixtures/fidelity/07-libreoffice-native.odt `
  --input fixtures/fidelity/08-eurooffice-authored.docx `
  --engines auto --modes noop,dirty --save-all-diffs `
  --output target/fidelity-report-core

# 3. Re-run CLI & footprint benchmarks and regenerate benchmark-data.json
powershell -NoProfile -ExecutionPolicy Bypass -File docs/benchmarks/run-benchmarks.ps1
```

---

## 6. Microsoft Word vs. Rocx Comparative Corpus Benchmark (`xtask bench`)

The feature-gated `xtask bench` harness (`--features bench`) benchmarks **Open**, **Save (`.docx`)**, and **Export (`.pdf`)** side by side between local **Microsoft Word** (persistent STA COM via `tools/word-exporter --serve --benchmark --suppress-pdf-warning`) and **Rocx** (production OS-confined `rocx-sandbox-worker.exe` at `Standard` tier, warm `BundledAndSystem` font registry) across a deterministic, SHA-256-deduplicated corpus manifest spanning `.doc`, `.docx`, and `.pdf` files from `../rocx-data`.

Fairness & validation rules:
- **Block-alternated scheduling:** Executes manifest entries in alternating blocks (default `50` files per block) flipping `Word -> Rocx` and `Rocx -> Word` order to balance page-cache warmth and thermal behavior.
- **Full `.docx` serialization:** `OoxmlPackage::to_bytes_with_conformance` re-serializes every modeled XML part unconditionally on save (no clean-stream passthrough shortcut).
- **Equal output validation:** Every `ok` `.docx` output must be a readable ZIP containing `word/document.xml`, and every `ok` `.pdf` output must start with `%PDF-` and parse with `hayro-syntax` yielding `>= 1` page before scratch files are removed.
- **Resumable checkpoints & modal safety:** Results append and flush per record to `results.jsonl` (`--resume` skips completed keys and tolerates truncated final lines). Word's `DisableConvertPdfWarning` flag is backed up and restored by both `WordRegistryGuard` and the parent `xtask` runner; `WordDialogWatchdog` detects and terminates blocking modal dialogs after `--dialog-grace-ms`.
- **Full outcome accounting & PII scrubbing:** Reports exact counts across `ok`, `encrypted`, `unsupported_or_corrupt`, `limit_exceeded`, `modal_blocked`, `timeout`, and `crash_or_error`. Latency percentiles and speedups are computed strictly on the paired intersection where both engines succeeded. `export-site` writes a compact (`<= 50 KiB`) aggregate JSON verified free of local paths, filenames, usernames, and hostnames.

```powershell
# 1. Build Release binaries & Word exporter
dotnet build tools/word-exporter/WordExporter.csproj -c Release
cargo build --release --locked -p rocx -p rocx-cli -p rocx-sandbox-worker
cargo build --release --locked -p xtask --features bench

# 2. Generate frozen calibration (300 files) and full (12,000 files) manifests
cargo run --release --locked -p xtask --features bench -- bench manifest `
  --corpus-root ../rocx-data --out-dir ../rocx-data/baselines/benchmarks `
  --per-format 100 --name word-vs-rocx-300
cargo run --release --locked -p xtask --features bench -- bench manifest `
  --corpus-root ../rocx-data --out-dir ../rocx-data/baselines/benchmarks `
  --per-format 4000 --name word-vs-rocx-12k

# 3. Run paired benchmark (resumable), secondary parallel Rocx throughput, aggregate & export
cargo run --release --locked -p xtask --features bench -- bench run `
  --corpus-root ../rocx-data `
  --manifest ../rocx-data/baselines/benchmarks/word-vs-rocx-12k-manifest.jsonl `
  --out-dir target/bench-word --block-size 50 --resume
cargo run --release --locked -p xtask --features bench -- bench run `
  --corpus-root ../rocx-data `
  --manifest ../rocx-data/baselines/benchmarks/word-vs-rocx-12k-manifest.jsonl `
  --out-dir target/bench-word --engines rocx --parallel-workers 8
cargo run --release --locked -p xtask --features bench -- bench aggregate `
  --manifest ../rocx-data/baselines/benchmarks/word-vs-rocx-12k-manifest.jsonl `
  --results target/bench-word/results.jsonl --out-dir target/bench-word `
  --parallel-results target/bench-word/parallel-rocx.json
cargo run --release --locked -p xtask --features bench -- bench export-site `
  --report-json target/bench-word/report.json `
  --manifest ../rocx-data/baselines/benchmarks/word-vs-rocx-12k-manifest.jsonl `
  --site-out ../Rocx-sites/free/src/data/word-benchmark.json
```

## Related Documentation

- [Interactive HTML Dashboard](index.html) &middot; [Raw Benchmark JSON](benchmark-data.json)
- [External-Oracle Document Fidelity Testing](../fidelity-testing.md)
- [Document Size &amp; Resource Limits](../document-limits.md)
- [How Rocx Tests `.docx` Fidelity Against Microsoft Word](../articles/four-layer-word-fidelity-oracle.md)
- [Sandboxing Untrusted Office Documents in Pure Rust](../articles/sandboxing-untrusted-office-documents.md)
- [Replacing Headless LibreOffice with a Native Rust CLI](../articles/replacing-headless-libreoffice-with-rocx-cli.md)
