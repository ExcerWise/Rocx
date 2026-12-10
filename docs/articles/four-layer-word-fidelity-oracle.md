# How Rocx Tests `.docx` Fidelity Against Microsoft Word with a Four-Layer Visual &amp; Schema Oracle

Every document editor claims Microsoft Word compatibility, yet users routinely open a roundtripped `.docx` in Word only to discover shifted page breaks, dropped custom XML parts, broken table merges, or schema corruption warnings. Closed-loop testing (`Rocx load -> Rocx save -> Rocx reload`) catches crashes and internal serialization bugs, but it suffers from a blind spot: if an importer and exporter make symmetric mistakes—or silently discard an OOXML element they do not understand—a self-roundtrip passes while Microsoft Word breaks.

To eliminate that blind spot, Rocx validates its document pipeline using an **external-oracle four-layer fidelity harness** (`cargo run --release -p xtask -- fidelity`, implemented in [`xtask/src/fidelity/`](../../xtask/src/fidelity/mod.rs)). Instead of grading its own homework, Rocx runs the original document and the Rocx-saved output through the **same** external reference engines—**Microsoft Word**, **LibreOffice**, and **Euro-Office**—and diffs schema validity, ZIP container retention, pixel-level rasterizations, and extracted Unicode text.

---

## Noop Passthrough vs. Dirty Serialization vs. Parity

A common pitfall in OOXML roundtrip benchmarks is relying on untouched-stream passthrough: if an editor detects no edits, it copies the original `word/document.xml` bytes verbatim and declares 100% fidelity.

Rocx tests three explicit modes in [`xtask/src/fidelity/rocx_pass.rs`](../../xtask/src/fidelity/rocx_pass.rs):

1. **`noop`**: Runs `rocx-cli convert` to load and save the document back to its original format without edits.
2. **`dirty`**: Runs `rocx-cli run` to execute an `edit.insertText` followed immediately by `edit.undo` before saving. This forces Rocx's full canonical OOXML tree serialization path rather than untouched-stream passthrough, exposing any serializer drops or attribute reordering issues even when the document content returns to its logical starting state.
3. **`parity`** (optional): Runs `rocx-cli convert --to pdf` to compare Rocx's own pure-Rust PDF rendering directly against the reference engine's baseline PDF.

For each fixture and engine, the reference engine renders `baseline.pdf` from the original file, and then the **same** reference engine re-opens the Rocx-saved output to render `roundtrip.pdf`.

---

## The Four Verification Layers

Comparing two PDFs or two `.docx` ZIPs on a single metric is never enough. Pixel diffs alone conflate harmless subpixel font-hinting drift with dropped paragraphs; schema checks alone miss pagination regressions. Rocx runs four orthogonal checks on every case:

### Layer 1: Schema &amp; Container Validation (`schema.rs`)

For `.docx` fixtures, [`xtask/src/fidelity/schema.rs`](../../xtask/src/fidelity/schema.rs) builds and invokes `tools/ooxml-validator`, a small .NET helper wrapping Microsoft's `DocumentFormat.OpenXml.Validation.OpenXmlValidator` against both the original and roundtripped files.

Real-world `.docx` corpora frequently contain pre-existing schema quirks from third-party generators. Instead of failing on pre-existing noise, Rocx performs **multiset subtraction** on `(id, part, path, description)` tuples between original and roundtripped validator reports, failing whenever **`new_errors > 0`**.

For `.odt` fixtures, `schema.rs` verifies ZIP container structure, confirms the first `mimetype` entry is stored uncompressed (`CompressionMethod::Stored`), and parses core ODF XML parts (`content.xml`, `styles.xml`, `meta.xml`, `settings.xml`) with `quick-xml` to guarantee well-formedness.

### Layer 2: Structural &amp; Part-Retention Diff (`structural.rs`)

[`xtask/src/fidelity/structural.rs`](../../xtask/src/fidelity/structural.rs) hashes every entry inside both ZIP containers with SHA-256 (`compare_zip_parts`) and flags:

- `missing_parts`: Any ZIP entry present in the original package that disappeared after Rocx saved it.
- `lost_extension_parts`: Dropped `customXml/`, `charts/`, `diagrams/`, `embeddings/`, or `activeX/` parts.
- `changed_media_parts`: Binary media files (`word/media/...`) whose SHA-256 digest changed instead of passing through losslessly.

For `.docx` packages, `compare_ooxml_structure` additionally invokes `rocx-store`'s `validate_package_invariants`, `semantic_digest`, and `canonical_ooxml_hash` to verify canonical XML tree equality (`semantic_diff_count` and `main_part_canonical_equal`).

### Layer 3: Visual &amp; Pagination Diff (`visual.rs`)

[`xtask/src/fidelity/visual.rs`](../../xtask/src/fidelity/visual.rs) rasterizes `baseline.pdf` and `roundtrip.pdf` completely in pure Rust at `150` DPI (configurable `72..=300`) using `hayro` and `vello_cpu`, converting premultiplied RGBA pixmaps to straight RGBA8 bytes (`premul_to_straight_rgba`).

Across every page, Rocx checks:

- **Exact page count parity** (`baseline_pages == roundtrip_pages`) and non-blank baseline rendering (`baseline_has_blank_page`, `baseline_render_suspect`).
- **8×8 block luminance SSIM** with standard constants `C1 = (0.01 * 255)^2` and `C2 = (0.03 * 255)^2`.
- **Pixel-delta percentage** counting pixels whose channel delta exceeds `PIXEL_DELTA_THRESHOLD = 12` (out of `255`).

For failing cases—or all cases when `--save-all-diffs` is passed—`visual.rs` writes a 3-panel side-by-side PNG (`Baseline | Roundtrip | Diff`) so engineers can inspect visual drift directly in `index.html`.

### Layer 4: Extracted PDF Text Diff (`visual.rs`)

To separate missing or reordered content from subtle rasterizer antialiasing differences, `visual.rs` runs `hayro_interpret::interpret_page` across both PDFs to extract normalized Unicode text per page and computes **token Dice similarity** (`min_text_similarity`).

---

## Driving Three Real Reference Engines Reliably

Automating three desktop office engines at CI speed without orphaned processes or modal popups requires distinct integration strategies in [`xtask/src/fidelity/engines.rs`](../../xtask/src/fidelity/engines.rs):

- **Microsoft Word (`WordExporter`):** Spawning a fresh `WINWORD.EXE` process per document is slow and error-prone. On Windows, Rocx drives a persistent STA COM worker (`tools/word-exporter`) via NDJSON (`WordExportRequest` / `WordExportResponse`) over stdin/stdout. It opens documents with `Documents.OpenNoRepairDialog` and `DisplayAlerts` suppressed, exports via `SaveAs2(..., wdFormatPDF)`, tracks the exact `WINWORD.EXE` PID for deterministic teardown, and kills/restarts on per-document timeout.
- **LibreOffice (`soffice.com`):** Invoked with `--headless --norestore --nolockcheck` and an isolated per-invocation `-env:UserInstallation=<temp_dir>` profile so concurrent runs never contend on user profile locks.
- **Euro-Office (`x2t.exe`):** Invoked directly via its native document-to-PDF converter binary.

---

## Ratchet Baselines &amp; Live Results

Fidelity metrics are pinned in [`fixtures/fidelity/baseline.json`](../../fixtures/fidelity/baseline.json). Rather than relying on static pass/fail thresholds alone, `xtask fidelity` evaluates each run as a **ratchet**: CI exits with status `regressed` if page counts diverge, `min_ssim` drops by more than `--ssim-tolerance` (`0.005`), `min_text_similarity` drops, `new_schema_errors` increases, or ZIP/media part retention worsens relative to the recorded baseline.

On the 8 core baseline fixtures across all three reference engines (`48` total matrix combinations: `45` executable, `3` `.odt` `dirty` skipped because `dirty` script roundtrip targets `.docx`):

- **`45 / 45` executable cases passed (`0` failed, `0` regressed).**
- **All `42 / 42` `.docx` cases** (`noop` and `dirty` across Microsoft Word, LibreOffice, and Euro-Office) achieved **`1.0000` SSIM**, **`1.0000` text similarity**, **`0` newly introduced schema errors**, **`0` missing parts**, and **`0` changed media parts**.
- **Native `.odt` (`07-libreoffice-native.odt`, `noop`)** achieved **`1.0000` SSIM** under Microsoft Word, **`0.9939`** under LibreOffice, and **`0.9998`** under Euro-Office with **`0` new schema errors**.

See the [Fidelity &amp; Benchmark Dashboard](../benchmarks/README.md) (and interactive [`index.html`](../benchmarks/index.html)) for the full 48-case breakdown and side-by-side `Baseline | Roundtrip | Diff` PNG proofs, and [External-Oracle Document Fidelity Testing](../fidelity-testing.md) for CLI flags.
