# Replacing Headless LibreOffice in Document Pipelines with a Native Rust CLI

CI pipelines, document indexing services, and backend APIs frequently reach for `soffice --headless` just to convert `.docx` to `.pdf`, extract plain text or Markdown, or inspect document structure. That approach carries predictable operational pain:

- **Heavy container footprint:** A full desktop suite adds hundreds of megabytes of shared libraries and runtime assets (`739.0 MiB` on disk for LibreOffice `26.8.3.1` in our test environment).
- **Profile lock races:** Concurrent `soffice --headless` invocations share a default user profile unless every caller explicitly provisions and cleans up an isolated `-env:UserInstallation=<temp_dir>` directory.
- **Slow cold startup:** Even tiny 1-page conversions pay multi-second initialization overhead (~`2.9–3.0 s` per invocation with an isolated profile).
- **No built-in path confinement or typed exit codes:** Callers get coarse failure modes and unrestricted filesystem access inside the worker.

`rocx-cli` ([`apps/rocx-cli/`](../../apps/rocx-cli/src/cli.rs)) solves those problems with a native Rust binary paired with the OS-confined `rocx-sandbox-worker`.

---

## Measured Head-to-Head Benchmarks (`rocx-cli` vs. LibreOffice)

Measured on Windows 11 (`Intel Core i7-14700`, `63.7 GB` RAM) comparing `rocx-cli 0.2.0` (`--release`) against `LibreOffice 26.8.3.1` using isolated `-env:UserInstallation` directories (1 warmup + 5 measured runs; 3 runs for the 182-page ECMA OOXML Part 1 specification):

| Metric / Workload | `rocx-cli` | LibreOffice `26.8.3.1` | Delta |
| --- | ---: | ---: | --- |
| **Headless disk footprint** | **`96.88 MiB`** (`rocx-cli` + `rocx-sandbox-worker`) | `739.0 MiB` | **`7.6×` smaller** |
| **Cold-start `--version`** | **`24.05 ms`** (`2.6 MB` RAM) | `160.33 ms` (`44.5 MB` RAM) | **`6.7×` faster** |
| **1-page tables `.docx` -&gt; `.pdf`** | **`109.46 ms`** (`39.5 MB` RAM) | `2,970.75 ms` (`318.9 MB` RAM) | **`27.1×` faster · `8.1×` less RAM** |
| **2-page headers/footers `.docx` -&gt; `.pdf`** | **`107.86 ms`** (`39.3 MB` RAM) | `2,881.24 ms` (`319.1 MB` RAM) | **`26.7×` faster · `8.1×` less RAM** |
| **182-page OOXML Spec `.docx` -&gt; `.pdf`** | **`4,638.83 ms`** (`291.6 MB` RAM) | `5,798.69 ms` (`421.4 MB` RAM) | **`1.25×` faster · `1.45×` less RAM** |
| **182-page OOXML Spec `.docx` -&gt; `.html`** | **`370.53 ms`** (`77.2 MB` RAM) | `5,221.23 ms` (`345.6 MB` RAM) | **`14.1×` faster · `4.5×` less RAM** |
| **182-page OOXML Spec `.docx` -&gt; `.md`** | **`360.49 ms`** (`77.1 MB` RAM) | — | Native Markdown export |
| **182-page OOXML Spec `inspect --summary --json`** | **`744.23 ms`** (`256.6 MB` RAM) | — | Structured JSON inspection |

Notice why the gap is dramatic on small and medium documents (`27×` faster, `8×` less RAM) and still wins on a 182-page (`35,983`-word) specification: `rocx-cli` avoids booting a monolithic desktop suite while still running full HarfBuzz-compatible text shaping (`harfrust`) and vector PDF emission (`krilla`) inside a single native binary—and parses every untrusted input inside an OS-sandboxed `rocx-sandbox-worker` process.

---

## Three Composable Subcommands (`convert`, `inspect`, `run`)

`rocx-cli` parses up to `MAX_CLI_ARGS = 128` arguments with zero external CLI-parser crates and exposes three focused subcommands:

1. **`rocx-cli convert <input> <output>`**
   Converts across **13 input formats** (`.docx`, `.dotx`, `.doc`, `.md`, `.odt`, `.fodt`, `.hwpx`, `.rtf`, `.txt`, `.html`, `.epub`, `.wpd`, `.pdf`) and **11 output formats** (`.docx`, `.dotx`, `.md`, `.odt`, `.fodt`, `.hwpx`, `.rtf`, `.txt`, `.html`, `.epub`, `.pdf`), with explicit `--from`, `--to`, `--markup-mode <all|simple|none|original>` (rendering inline revisions and right-margin comment balloons in `all` mode), `--default-paper <letter|a4>` (for sections omitting `pgSz`), and `--bundled-fonts-only` (for deterministic container builds independent of host system fonts), while preserving searchable PDF text across body prose, lists, fields, charts, group shapes, and faux-bold/italic/variable fonts.
2. **`rocx-cli inspect`**
   Extracts `--summary`, `--text`, `--paragraphs`, `--tables`, `--outline`, or `--selection` from files, `.dotx` templates, or a live desktop window (`--connect <host:port|port>`), with bounded pagination (`--offset`, `--limit`, `--max-chars`) and `--story <body|headers|footers|footnotes|endnotes|all>`.
3. **`rocx-cli run --script <script.json>`**
   Executes bounded JSON command scripts (supporting `--dry-run`, `--continue-on-error`, and `--save <out>`) against a file or a live Rocx desktop window over authenticated `127.0.0.1` loopback TCP.

---

## Built for Automation: Exit Codes, PathSandboxing &amp; JSON

Every subcommand supports `--json` for machine-readable output and maps failures to deterministic exit codes in [`apps/rocx-cli/src/exit_code.rs`](../../apps/rocx-cli/src/exit_code.rs):

| Exit Code | Enum Variant | Meaning |
| --- | --- | --- |
| `0` | `ExitCode::Success` | Completed cleanly |
| `2` | `ExitCode::BadRequest` | Invalid CLI flags, malformed JSON, or invalid parameters |
| `3` | `ExitCode::SecurityOrAuth` | `PathSandbox` denial, symlink escape, disallowed host, or control auth failure |
| `4` | `ExitCode::DocumentOrCommand` | Corrupt/unsupported document, worker OOM/timeout, or rejected edit |
| `5` | `ExitCode::IoOrConnection` | Filesystem stream, loopback TCP, or IPC transport failure |

For multi-tenant backends or CI workers, callers can lock down filesystem I/O with fail-closed `PathSandbox` flags:

```sh
rocx-cli convert /in/report.docx /out/report.pdf \
  --to pdf \
  --bundled-fonts-only \
  --sandbox-tier standard \
  --automation-read-root /in \
  --automation-write-root /out \
  --json
```

If an unusually large document exceeds the `15 s` / `512 MiB` / `2,000,000`-node `Standard` sandbox tier, pipelines can opt into `--sandbox-tier elevated` (`60 s` / `1.5 GiB` / `5,000,000` nodes) or `--skip-embedded-media` for fast text/structure recovery—and for programmatic Rust services, `crates/rocx-api` exposes the same engine directly in-process without spawning a CLI wrapper.

---

## Honest Boundaries

`rocx-cli` is designed as a focused, deterministic replacement for document conversion, inspection, and structured editing—not a drop-in macro runner. You still need LibreOffice or Microsoft Office if your pipeline depends on:

- Exporting legacy binary `.doc` files (Rocx imports `.doc` and `.wpd`, and exports modern `.docx`/`.odt`/`.fodt`/`.pdf`/`.html`/`.md`/`.epub`).
- Executing VBA or StarBasic document macros (Rocx forbids embedded macro execution by design).

For `.docx`, `.odt`, `.fodt`, `.rtf`, `.md`, `.html`, `.epub`, and `.pdf` generation and inspection, `rocx-cli` delivers an order-of-magnitude faster startup, `7.6×` smaller disk footprint, deterministic exit codes, and built-in OS sandboxing. See the [Fidelity &amp; Benchmark Dashboard](../benchmarks/README.md) to inspect the raw numbers or reproduce the measurements locally.
