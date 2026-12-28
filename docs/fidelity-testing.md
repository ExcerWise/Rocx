# External-Oracle Document Fidelity Testing

Rocx uses a four-layer external-oracle roundtrip harness (`cargo run --release -p xtask -- fidelity`) to measure real document fidelity against **LibreOffice**, **Euro-Office**, and **Microsoft Word** (when installed locally on Windows).

Use [workspace verification](verification.md#fidelity-history) to keep versioned reports and compare file outcomes across runs.

## Checking PDF text round trips

The PDF corpus test imports each PDF, exports it back to PDF and imports the result again. It compares the text of all document stories in order, collapsing whitespace and paragraph breaks. This catches changes such as a split word or reordered table cells. It cannot verify the first import against the original page or detect purely visual changes.

Run the test from the workspace root in PowerShell. Set `ROCX_CORPUS_DIR` if the corpus is outside the default sibling directory.

```powershell
$env:ROCX_CORPUS_DIR = "P:\source\rocx-data\test-corpus"
cargo test -p rocx-io --release --test corpus_roundtrip corpus_pdf_files_survive_round_trip -- --ignored --nocapture
```

Inspect `target/corpus-roundtrip/pdf.tsv` for the outcome of each file. A `changed` row includes the first text difference. Encrypted files are reported separately as `encrypted-skipped`. Set `ROCX_CORPUS_FILTER` to a filename to reproduce a single failure and clear it before the next full run.

Rocx uses the PDF structure tree to recover reading order when its marked content maps completely to the extracted text and images. For missing, incomplete or unsupported tags, it infers reading order from page geometry.

## Standalone PDF Fidelity Harness (`rocx-pdf-fidelity`)

For large external PDF collections such as `E:\rocx-data` (525k+ university PDFs with `manifest.jsonl`), Rocx provides a dedicated standalone crate (`crates/rocx-pdf-fidelity`) and executable (`apps/rocx-pdf-fidelity`, binary `rocx-pdf-fidelity`) backed by shared primitives in `crates/rocx-fidelity-core`. Keeping it separate from `xtask fidelity` lets DOCX and PDF fidelity suites compile and run concurrently without colliding on output directories, baselines, telemetry logs, or Word COM.

### PDF Test Modes (`--modes`)

| Mode | What it checks |
| --- | --- |
| `sandbox-stress` | OS-confined `rocx-sandbox-worker` import stability, resource-limit containment, and outcome classification (`ok`, `encrypted`, `limit_exceeded`, `unsupported_or_corrupt`, `timeout`, `crash_or_error`). |
| `traits-telemetry` | Pure-Rust structural/script classification (tagged vs. untagged, scanned/image-only, multi-column/tabular, landscape/mixed page sizes, scripts & RTL) plus PII-free `fidelity-telemetry.jsonl` capture. |
| `first-import-text` | Source PDF text (`hayro-interpret`) vs. Rocx first-import `OoxmlPackage` text (Dice similarity, char preservation ratio, bounded LCS reading-order ratio, first diff excerpt). |
| `visual-parity` | Direct visual diff of original PDF vs. Rocx `import -> export PDF` (page count, `±2 pt` size match, 8×8 SSIM, 64×64 `worst_tile_ssim`, pixel diff %, `max_line_x_shift_pt`, 3-panel diff PNGs). |
| `text-roundtrip` | Closed-loop `PDF -> import -> export PDF -> reload` normalized text survival. |
| `docx-schema` | `PDF -> import -> export DOCX`, checking ZIP validity, `rocx-store` package invariants, and `tools/ooxml-validator`. |
| `docx-interop` | `PDF -> import -> export DOCX -> external engine PDF render` compared visually and textually against the original PDF. Defaults to `libreoffice,eurooffice` (excludes Word COM unless explicitly requested via `--engines word` or `--engines auto`). |

`--modes fast` (the default) runs every mode except `docx-interop`. `--modes all` runs all 7 modes.

### Running DOCX and PDF Fidelity Tests in Parallel

Prebuild the binaries and .NET helpers once, then launch both harnesses concurrently into separate output directories:

```powershell
dotnet build tools/ooxml-validator/OoxmlValidator.csproj -c Release --nologo
dotnet build tools/word-exporter/WordExporter.csproj -c Release --nologo
cargo build --release --locked -p rocx-cli -p rocx-sandbox-worker -p xtask -p rocx-pdf-fidelity-cli

# Terminal 1 (or background job): DOCX Word fidelity
target\release\xtask.exe fidelity --suite smoke --engines word --modes parity --output target/fidelity-report

# Terminal 2 (or background job): PDF fidelity sampled from E:\rocx-data
target\release\rocx-pdf-fidelity.exe --manifest E:\rocx-data\manifest.jsonl --sample 200 --modes all --engines libreoffice,eurooffice --output target/pdf-fidelity-report --clean-work
```

Outputs are isolated under `target/pdf-fidelity-report/` (`report.json`, `report.tsv`, `index.html`, `results.jsonl`, `diffs/`, and `logs/fidelity-telemetry.jsonl`), with ratchet baselines defaulting to `fixtures/fidelity/pdf-baseline.json`. Manifest entries are streamed line-by-line, deduplicated by `sha256` (`--dedupe` by default), and sampled deterministically across `(country_code, size_bucket)` via `--sample <n> --seed <str>`. Use `--resume` for resumable chunked runs.

## Why External Oracles Are Required

Closed-loop self-roundtrip testing (`Rocx load -> Rocx save -> Rocx reload`) verifies internal consistency, but cannot detect features that Rocx silently drops or misinterprets identically on both load and reload. Running an external reference engine before and after Rocx measures preservation through the engines users actually open documents in:

1. **Baseline render:** The reference engine converts the original fixture to `baseline.pdf`.
2. **Rocx pass:**
   - `noop`: `rocx-cli convert` loads and saves the document back to its original format.
   - `dirty`: `rocx-cli run` executes an insert-then-undo batch script (`edit.insertText` + `edit.undo`) before saving, forcing full XML serialization rather than untouched-stream passthrough.
   - `parity` (optional): `rocx-cli convert --to pdf` exports Rocx's own PDF for direct visual layout comparison against the reference engine's `baseline.pdf`.
3. **Roundtrip render:** The **same** reference engine re-opens the Rocx-saved file and exports `roundtrip.pdf`.

## Four-Layer Comparison Pipeline

1. **Schema & Container Validation:**
   - `.docx`: Runs `tools/ooxml-validator` (`DocumentFormat.OpenXml` `OpenXmlValidator`) on both original and roundtripped files, computing **newly introduced** schema errors via multiset subtraction.
   - `.odt`: Validates ZIP structure, uncompressed first `mimetype` entry, and well-formed XML across core ODF parts.
2. **Structural & Part-Retention Diff:**
   - Compares ZIP entry inventories and SHA-256 hashes (missing parts, added parts, modified media, dropped extension parts such as `customXml/`, charts, diagrams, or embedded objects).
   - Runs `rocx-store` package invariants, `semantic_digest`, and `canonical_ooxml_hash` on `.docx` files.
3. **Visual & Pagination Diff:**
   - Rasterizes `baseline.pdf` and `roundtrip.pdf` in pure Rust (`hayro`) at the configured DPI (`150` by default).
   - Checks page count equality, `±2 pt` page dimension/orientation parity (`page_sizes_match`, unless `--ignore-page-size-mismatch` is set), non-blank baseline rendering, per-page 8x8 luminance SSIM (`--ssim-floor`), non-uniform `64x64` localized `worst_tile_ssim` (`--worst-tile-ssim-floor`), pixel-delta percentage (`--max-pixel-diff-pct`), and cross-page horizontal alignment on uniquely occurring text lines (`max_line_x_shift_pt` against `--max-x-shift-pt`, catching indent bugs even when page counts differ), writing 3-panel side-by-side PNG overlays (`Baseline | Roundtrip | Diff`) for failing or flagged pages.
4. **Extracted PDF Text Diff:**
   - Extracts normalized Unicode text per page via `hayro-interpret` and computes token Dice similarity against `--text-floor` (`0.95` default), failing immediately if any page extracts empty text despite a non-empty baseline.
5. **OOXML Feature Tagging & Failure Clustering:**
   - Scans `.docx` parts within bounded ZIP limits for 16 OOXML feature categories (`chart`, `framePr`, `floatingTable`, `pageBorders`, `pageBackground`, `comments`, `groupShape`, `oleObject`, `wmfEmf`, `gutterAtTop`, `sdt`, `bidi`, `oMath`, `footnotesEndnotes`, `shadingPattern`, `textbox`) and ranks failure clusters in `report.json` and `index.html`.

## Local Engine Setup

- **LibreOffice:** Auto-detected at `C:\Program Files\LibreOffice\program\soffice.com` (Windows), `/usr/bin/soffice` (Linux), or `ROCX_LIBREOFFICE_BIN`. Each invocation uses an isolated temporary `-env:UserInstallation` profile.
- **Euro-Office:** Auto-detected at `C:\Program Files\Euro-Office\DesktopEditors\converter\x2t.exe`, `/opt/euro-office/desktopeditors/converter/x2t`, or `ROCX_EUROOFFICE_X2T`.
- **Microsoft Word (Windows Desktop — primary reference oracle):** Auto-detected via `WINWORD.EXE` / `Word.Application` COM ProgID and `.NET` (`dotnet`). Exports run through a persistent STA COM worker (`tools/word-exporter`, `Documents.OpenNoRepairDialog` + `SaveAs2(..., wdFormatPDF)`) with alerts suppressed, tracked `WINWORD.EXE` PID teardown, and per-document timeout recovery. Set `ROCX_WORD_COM=0` to disable Word COM probing.

- **Four-Layer Coverage Note:** In `parity` mode, `xtask` invokes `rocx-cli convert --to pdf` with `--markup-mode all` and `--default-paper` matching host locale (A4 on metric locales, Letter otherwise) so Rocx matches Word's `SaveAs2(..., wdFormatPDF)` defaults across charts (`<c:chart>`), embedded WMF/EMF previews, `w:framePr` frames & `gutterAtTop`, page backgrounds & shading patterns, multi-page floating tables, page/paragraph border compound/shadow/z-order rules, right-margin comment balloons, and searchable CID text extraction.

## CLI Reference

Build `rocx-cli` and the OOXML validator (auto-built if `dotnet` is on `PATH`), then run:

```sh
cargo build --release -p rocx-cli -p rocx-sandbox-worker
cargo run --release -p xtask -- fidelity
```

Common options:

- `--input <path>`: Fixture file or directory (repeatable; default `fixtures/fidelity` and `testdata` when present). Supports `.docx`, `.dotx` (opened with `--template-mode edit`), `.doc` (`parity` only), and `.odt`. Use `--input ../rocx-data/test-corpus --limit 50` for bounded corpus sweeps. The ignored codec and round-trip tests use `../rocx-data/test-corpus` by default. Set `ROCX_CORPUS_DIR` to select another collection. The Korean smoke test uses `../rocx-data/korean`.
- `--ext <csv>`: Filter discovered fixtures by extension (`docx,dotx,doc,odt`).
- `--offset <n>`: Skip the first `<n>` discovered fixtures before `--limit` (useful for chunked corpus sweeps).
- `--clean-work`: Delete each fixture's `<output>/_work/<slug>` directory immediately after evaluating it.
- `--resume`: Load `<output>/results.jsonl`, skip already-completed case keys, and append new results incrementally.
- `--max-diff-images <n>`: Cap the total number of side-by-side diff PNGs written during the run.
- `--suite <core|smoke|all>`: Select a preset fixture set (`core` = `01-*..08-*`, `smoke` = curated multi-feature manifest `fixtures/fidelity/smoke-suite.json`, `all` = full default roots). When `--suite smoke --modes parity` runs without `--baseline`, `fixtures/fidelity/parity-baseline.json` is selected automatically.
- `--engines <csv|auto>`: Comma-separated `word,libreoffice,eurooffice` or `auto` (default `auto`).
- `--modes <csv>`: Comma-separated `noop,dirty,parity` (default `noop,dirty`).
- `--dpi <72..=300>`: Rasterization DPI (default `150`).
- `--baseline <path>` / `--update-baseline`: Ratchet baseline file (default `fixtures/fidelity/baseline.json`).
- `--ssim-floor <f>` / `--ssim-tolerance <f>`: Minimum fresh SSIM (default `0.98`) and allowed regression delta (`0.005`).
- `--worst-tile-ssim-floor <f>`: Minimum `64x64` non-uniform tile SSIM for localized glitch detection (default `0.70`).
- `--text-floor <f>`: Minimum extracted text Dice similarity required for fresh passes (default `0.95`).
- `--max-pixel-diff-pct <f>`: Maximum changed-pixel percentage allowed for fresh passes (default `15.0`).
- `--max-x-shift-pt <f>`: Maximum cross-page horizontal shift in points allowed on uniquely occurring lines (default `6.0`).
- `--ignore-page-size-mismatch`: Do not fail on `±2 pt` page size or orientation differences.
- `--strict-floors`: Enforce fresh absolute thresholds (floors) even when a ratchet entry exists in `baseline.json` / `parity-baseline.json`.
- `--save-all-diffs`: Emit side-by-side diff PNGs even for passing cases.
- `--output <dir>`: Report output directory (default `target/fidelity-report`).

### Local Pre-Publish Word Gating Workflow

Before publishing, run the curated smoke suite against local Microsoft Word COM:

```sh
cargo build --release -p rocx-cli -p rocx-sandbox-worker
cargo run --release -p xtask -- fidelity --suite smoke --engines word --modes parity
```

If intentional rendering improvements shift metrics upward, re-seed the parity baseline explicitly with `--update-baseline` and re-run without `--update-baseline` to confirm zero regressions.

## Reports, Ratchet Baselines, and PII-Clean Telemetry

Each run writes:

- `target/fidelity-report/report.tsv`: Machine-readable per-case metrics (`pages_base`, `pages_rt`, `size_match`, `min_ssim`, `worst_tile_ssim`, `max_pixel_diff_pct`, `min_text_sim`, `zero_text_pages`, `new_schema_errs`, `semantic_diffs`, `missing_parts`, `max_x_shift_pt`, `parity_debt`).
- `target/fidelity-report/report.json`: Full structured metrics, `feature_clusters`, `parity_debt_cases`, schema error samples, `telemetry_summary`, and per-page stats.
- `target/fidelity-report/index.html`: Self-contained HTML report with OOXML feature-clustering summary, PII-clean telemetry summary, `Parity Debt` summary/badges for ratchet-passing cases that still fail absolute floors, `max_line_x_shift_pt` samples, and expandable side-by-side visual diff PNGs.
- `<log_dir>/fidelity-telemetry.jsonl`: Bounded rotating (`2 MiB` × `5` files) JSONL stream of **PII-free** fallback/unsupported-feature counters written to `<profile>/logs/fidelity-telemetry.jsonl` by desktop/CLI exports (or `ROCX_LOG_DIR`, which `xtask fidelity` redirects to `<output>/logs/`). Telemetry records contain only schema-fixed enum tags (`FidelityDiagnosticKind`), sanitized ASCII codes (`[a-z0-9_-]`), format names, and page counts—never file paths, filenames, usernames, hostnames, emails, URLs, or document text—and pass through `PiiScrubber` before flushing. See [fidelity-telemetry.md](./fidelity-telemetry.md) for the complete schema, OS paths, and support email submission instructions.

When `fixtures/fidelity/baseline.json` (or `fixtures/fidelity/parity-baseline.json`) exists, cases are evaluated as a **ratchet**: the harness fails with status `regressed` if page counts or page sizes diverge, global or worst-tile SSIM drops beyond `--ssim-tolerance`, pixel diffs grow, horizontal line alignment worsens beyond `+3 pt` above baseline (and exceeds `--max-x-shift-pt`), text fidelity drops or goes empty, new schema errors appear, or ZIP/media retention worsens relative to the recorded baseline. Ratchet-passing cases that remain below absolute parity floors (`min_ssim < 0.98`, `page_count_match == false`, `max_line_x_shift_pt > 6.0 pt`, etc.) are highlighted with `[DEBT: ...]` in CLI output and a `debt` badge in `index.html`. Curated smoke fixtures such as `09-style-numid0-indent-borders.docx` enforce targeted layout rules under `--strict-floors` without page-count masking.
