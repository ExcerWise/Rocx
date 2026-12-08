# External-Oracle Document Fidelity Testing

Rocx uses a four-layer external-oracle roundtrip harness (`cargo run --release -p xtask -- fidelity`) to measure real document fidelity against **LibreOffice**, **Euro-Office**, and **Microsoft Word** (when installed locally on Windows).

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
   - Checks page count equality, non-blank baseline rendering, per-page 8x8 luminance SSIM, and pixel-delta percentage, writing 3-panel side-by-side PNG overlays (`Baseline | Roundtrip | Diff`) for failing or flagged pages.
4. **Extracted PDF Text Diff:**
   - Extracts normalized Unicode text per page via `hayro-interpret` and computes token Dice similarity to separate dropped/reordered text from minor glyph-rasterization drift.

## Local Engine Setup

- **LibreOffice:** Auto-detected at `C:\Program Files\LibreOffice\program\soffice.com` (Windows), `/usr/bin/soffice` (Linux), or `ROCX_LIBREOFFICE_BIN`. Each invocation uses an isolated temporary `-env:UserInstallation` profile.
- **Euro-Office:** Auto-detected at `C:\Program Files\Euro-Office\DesktopEditors\converter\x2t.exe`, `/opt/euro-office/desktopeditors/converter/x2t`, or `ROCX_EUROOFFICE_X2T`.
- **Microsoft Word (Windows Desktop — primary reference oracle):** Auto-detected via `WINWORD.EXE` / `Word.Application` COM ProgID and `.NET` (`dotnet`). Exports run through a persistent STA COM worker (`tools/word-exporter`, `Documents.OpenNoRepairDialog` + `SaveAs2(..., wdFormatPDF)`) with alerts suppressed, tracked `WINWORD.EXE` PID teardown, and per-document timeout recovery. Set `ROCX_WORD_COM=0` to disable Word COM probing.

## CLI Reference

Build `rocx-cli` and the OOXML validator (auto-built if `dotnet` is on `PATH`), then run:

```sh
cargo build --release -p rocx-cli -p rocx-sandbox-worker
cargo run --release -p xtask -- fidelity
```

Common options:

- `--input <path>`: Fixture file or directory (repeatable; default `fixtures/fidelity`). Use `--input testdata/test-corpus --limit 50` for corpus sweeps.
- `--engines <csv|auto>`: Comma-separated `word,libreoffice,eurooffice` or `auto` (default `auto`).
- `--modes <csv>`: Comma-separated `noop,dirty,parity` (default `noop,dirty`).
- `--dpi <72..=300>`: Rasterization DPI (default `150`).
- `--baseline <path>` / `--update-baseline`: Ratchet baseline file (default `fixtures/fidelity/baseline.json`).
- `--save-all-diffs`: Emit side-by-side diff PNGs even for passing cases.
- `--output <dir>`: Report output directory (default `target/fidelity-report`).

## Reports and Ratchet Baselines

Each run writes:

- `target/fidelity-report/report.tsv`: Machine-readable per-case metrics (`pages_base`, `pages_rt`, `min_ssim`, `max_pixel_diff_pct`, `min_text_sim`, `new_schema_errs`, `semantic_diffs`, `missing_parts`).
- `target/fidelity-report/report.json`: Full structured metrics including schema error samples and per-page stats.
- `target/fidelity-report/index.html`: Self-contained HTML report with expandable side-by-side visual diff PNGs.

When `fixtures/fidelity/baseline.json` exists, cases are evaluated as a **ratchet**: CI fails with status `regressed` if page counts diverge, SSIM drops beyond `--ssim-tolerance` (`0.005`), text fidelity drops, new schema errors appear, or ZIP/media retention worsens relative to the recorded baseline.
