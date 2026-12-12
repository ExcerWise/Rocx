# Local Fidelity Telemetry (PII-Free Diagnostics)

Rocx runs **100% offline** with **zero automatic network telemetry**. Nothing is ever transmitted over the network in the background. When rendering or exporting documents, Rocx records structured, PII-free fallback and unsupported-feature counters strictly to a local rotating log file inside the logs directory so users can inspect what degraded and optionally email those diagnostic logs to support.

## How It Works

### When Records Are Written

1. **Desktop exports ([`apps/rocx`](../apps/rocx/src/native_io.rs)):** Exporting to PDF (or any other format that emits fidelity diagnostics) appends a record with `operation: "pdf_export"` into `<profile>/logs/fidelity-telemetry.jsonl` (or `<ROCX_LOG_DIR>/fidelity-telemetry.jsonl`).
2. **CLI and embedded API conversions ([`crates/rocx-api`](../crates/rocx-api/src/convert.rs)):** Running `rocx-cli convert` or `rocx_api::convert` appends a record with `operation: "convert"` to the logs directory and returns the same non-PII diagnostic counters in `rocx-cli convert --json` output.
3. **Fidelity test harness ([`xtask/src/fidelity`](../xtask/src/fidelity/mod.rs)):** Redirects `ROCX_LOG_DIR` to `<output>/logs/` per run and aggregates the JSONL entries into `report.json` and `index.html` without touching user profile logs.

### JSONL Record Schema (`schema_version = 1`)

Each line in `fidelity-telemetry.jsonl` is a single bounded JSON object ([`TelemetryLogRecord`](../crates/rocx-contracts/src/telemetry.rs)):

| Field | Type | Description |
| :--- | :--- | :--- |
| `schema_version` | `u32` | Currently `1`. |
| `timestamp_utc` | `string` | UTC timestamp of the export or conversion. |
| `app_version` | `string` | Sanitized workspace version (for example, `0_2_3`). |
| `operation` | `string` | One of `"convert"`, `"pdf_export"`, or `"paint"`. |
| `source_format` | `string` | Sanitized format token (max 16 chars, e.g. `"docx"`, `"odt"`). |
| `target_format` | `string` | Sanitized target token (e.g. `"pdf"`). |
| `page_count` | `u32` | Rendered or exported page count. |
| `diagnostics` | `array` | Up to `64` deduplicated `{ kind, code, count }` buckets sorted deterministically (omitted if empty). |
| `overflow_count` | `u32` | Count of extra diagnostic events beyond the 64-key per-export cap (omitted when zero). |

#### `FidelityDiagnosticKind` Categories

Every diagnostic entry uses a closed enum tag paired with a static ASCII identifier (`[a-z0-9_-]`, max 48 chars):

| `kind` | Meaning |
| :--- | :--- |
| `unsupported_xml_element` | Encountered an unrecognized or unimplemented OOXML/ODT/HWPX element. |
| `unsupported_fill_pattern` | Pattern/gradient fill fell back to solid shading or simplified output. |
| `unsupported_border_style` | Specialized border style fell back to a simpler stroke (e.g. solid). |
| `unsupported_embedded_media` | Embedded binary media format (e.g. legacy WMF/EMF/OLE) fell back or skipped. |
| `font_outline_fallback_synthesized` | Synthesized font weight/italic styling because no exact face was resolved. |
| `font_outline_fallback_variable` | Variable-font glyph outlines fell back during PDF export subsetting. |
| `font_outline_fallback_unsubsettable` | Font tables prevented PDF subsetting and triggered fallback outline handling. |
| `missing_media_relationship` | Referenced image or media relationship target was missing or broken. |
| `unsupported_chart_kind` | Unsupported DrawingML chart type degraded during chart layout/paint. |
| `unsupported_shape_preset` | Preset geometry fell back to bounding box or simplified geometry. |
| `text_fallback_dropped` | Rare text run could not be emitted with full fidelity. |

### Privacy & Storage Guarantees

- **Zero PII by schema:** Records accept no file paths, filenames, document titles, authors, OS usernames, hostnames, emails, IP addresses, URLs, or document text.
- **Defense-in-depth scrubbing:** Every serialized line passes through [`PiiScrubber`](../crates/rocx-recovery/src/telemetry_log.rs) and is re-parsed as `TelemetryLogRecord` before flushing.
- **Bounded & symlink-safe storage:** Writes enforce `16 KiB` max line size, `2 MiB` max active file size, up to `5` rotating files (`fidelity-telemetry.jsonl` plus `.1` through `.4`), `0o600` file mode on Unix, and symlink/reparse rejection on both the logs folder and log files.

## Where Telemetry Files Are Located

From the desktop app, click **Help → About Rocx… → Open Logs Folder** (`<profile>/logs/`).

Default profile log locations by operating system:

| Platform | Default Path |
| :--- | :--- |
| **Windows** | `%APPDATA%\Rocx\logs\fidelity-telemetry.jsonl` (fallback `%USERPROFILE%\AppData\Roaming\Rocx\logs\fidelity-telemetry.jsonl`) |
| **macOS** | `~/Library/Application Support/Rocx/logs/fidelity-telemetry.jsonl` |
| **Linux** | `$XDG_DATA_HOME/Rocx/logs/fidelity-telemetry.jsonl` (fallback `~/.local/share/Rocx/logs/fidelity-telemetry.jsonl`) |

Set the `ROCX_LOG_DIR` environment variable to redirect `fidelity-telemetry.jsonl` to a custom directory.

## How to Submit Telemetry When Reporting Document Issues

If a document exhibits missing elements, font substitutions, layout shifts, or broken PDF output, email the local telemetry logs to **`support@rocx.dev`**:

1. **Generate a fresh entry:** Open the affected document in Rocx and export it to PDF (or run `rocx-cli convert <input> <output.pdf> --json`) so the latest diagnostics are appended.
2. **Open the logs folder:** Choose **Help → About Rocx… → Open Logs Folder** in the desktop app, or navigate directly to the OS path listed above.
3. **Review (optional):** Open `fidelity-telemetry.jsonl` in any text editor to confirm it contains only timestamps, versions, formats, page counts, and diagnostic codes.
4. **Copy environment info:** Click **Copy Info** in **Help → About Rocx…** to copy the exact Rocx version and OS details.
5. **Email support:** Send an email to **[support@rocx.dev](mailto:support@rocx.dev)** with:
   - Attached `fidelity-telemetry.jsonl` (plus rotated `fidelity-telemetry.jsonl.1`–`.4` files if multiple conversions happened recently).
   - The pasted version/OS info from **Copy Info**.
   - Page number(s) and a brief description of what looked wrong compared to Microsoft Word.
   - Only if shareable: a screenshot or redacted minimal sample `.docx`.
