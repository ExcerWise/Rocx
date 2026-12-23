<div align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/darkmode-basic-logo.svg">
    <source media="(prefers-color-scheme: light)" srcset="docs/assets/basic-logo.svg">
    <img alt="Rocx Logo" src="docs/assets/basic-logo.svg" width="280">
  </picture>

  <h1>Rocx</h1>

  <p>
    <strong>A native Rust document editor, headless CLI, and programmatic API with lossless OOXML fidelity, sandboxed document loading, and offline proofing.</strong>
  </p>

  <p>
    <a href="https://rocx.dev">Website</a> &middot;
    <a href="https://github.com/ExcerWise/Rocx/releases">Downloads</a> &middot;
    <a href="https://rocx.pro">Commercial / Pro</a> &middot;
    <a href="docs/benchmarks/README.md">Benchmarks</a> &middot;
    <a href="docs/fidelity-testing.md">Fidelity Testing</a> &middot;
    <a href="docs/document-limits.md">Resource Limits</a>
  </p>
</div>

---

## See Rocx in Action

<div align="center">
  <img src="docs/assets/rocx-demo.gif" alt="Rocx Demo — Opening Office Open XML Part 1, creating a Master Document, and switching views" width="820">
</div>

*Opening the 182-page ECMA Office Open XML Part 1 specification, accepting Rocx's automatic Master Document wizard to split it into 21 chapter subdocuments, inspecting expanded chapters in the Navigation pane, switching to Multi-Page Spread with Style Spotlight, toggling Dark Document Canvas, and switching live to Classic Menus &amp; Toolbars.*

---

## Why Rocx

- **Lossless OOXML &amp; 13 Document Formats:** Native `.docx`/`.dotx` editing with unknown-tag passthrough, plus `.doc`, `.odt`, `.fodt`, `.hwpx`, `.rtf`, `.wpd`, `.md`, `.txt`, `.html`, `.epub`, and vector/tagged `.pdf`.
- **Sandboxed Document Loading &amp; Memory Safety:** Untrusted files are parsed inside an OS-isolated `rocx-sandbox-worker` enforcing strict package, XML, media, time, and RAM budgets, built with workspace-wide `#![forbid(unsafe_code)]`.
- **Verifiable Microsoft Word Fidelity:** Validated by a four-layer external-oracle harness (`xtask fidelity`) checking schema validity, ZIP part retention, visual SSIM, and extracted text against Microsoft Word, LibreOffice, and Euro-Office.
- **Dual Switchable UI &amp; Long-Document Publishing:** Switch live between Modern Ribbon and Classic Menus &amp; Toolbars, work comfortably in Dark UI &amp; Dark Document Canvas, use Multi-Page/Book/Split views, and split large manuscripts into Master Documents (`w:subDoc`).
- **Offline Proofing &amp; Multilingual Compliance:** Bundled Hunspell, Liang hyphenation, and MyThes packs, 18 offline orthography/typography compliance rule packs, and 15 live-switchable UI locales with RTL mirroring.
- **Headless CLI &amp; Rust API:** Automate document inspection, conversion, and batch scripts in CI or backend pipelines using `rocx-cli` and `rocx-api` without running a heavyweight office suite.

---

## Download &amp; Install

Prebuilt Community installers and archives are published on [GitHub Releases](https://github.com/ExcerWise/Rocx/releases) and [rocx.dev/download](https://rocx.dev/download/):

| Platform | Artifacts |
| --- | --- |
| **Windows (`x86_64`)** | Setup installer (`-setup.exe`) · Portable archive (`-portable.zip`) |
| **Linux (`x86_64`)** | Debian/Ubuntu package (`.deb`) · Tarball (`.tar.gz`) |
| **macOS (`aarch64` &amp; `x86_64`)** | Apple Silicon &amp; Intel disk images (`.dmg`) |
| **Android 13+ Tablets &amp; Large Screens (`arm64-v8a` &amp; `x86_64`)** | Google Play App Bundle (`.aab`) · Sideload APK (`.apk`) (`smallestScreenWidthDp >= 600`; ChromeOS, Samsung DeX &amp; foldables; no phones) |

### Installer &amp; Document Associations

`rocx-installer` provides both a native GUI setup wizard and scriptable CLI commands across Windows, Linux, and macOS:

```sh
cargo run -p rocx-installer -- status --json
cargo run -p rocx-installer -- install --scope user --associate recommended --add-to-path
cargo run -p rocx-installer -- associations --set all
```

Supported document-type associations (`.docx`, `.dotx`, `.doc`, `.odt`, `.fodt`, `.rtf`, `.wpd`, `.md`, `.txt`, `.html`, `.epub`, `.pdf`) are optional and can also be updated anytime inside Rocx via **Settings -&gt; File Associations**.

---

## Community vs. Pro

Standard `.docx` files authored in both editions remain 100% ISO/IEC 29500 OOXML compliant.

| Capability | Community ([rocx.dev](https://rocx.dev)) | Pro Individual ([rocx.pro](https://rocx.pro)) | Pro Enterprise ([rocx.pro](https://rocx.pro)) |
| --- | --- | --- | --- |
| **Pricing** | **&euro;0** forever | **&euro;29** one-time (perpetual updates) | **&euro;89 / seat** one-time (perpetual updates) |
| **Desktop editor (`Windows`, `macOS`, `Linux`) &amp; Android 13+ tablet app (`>= 600dp` / ChromeOS)** | Included | Included (offline `.rocxlic` unlock) | Included (offline `.rocxlic` / MDM) |
| **Headless `rocx-cli` &amp; embedded `rocx-api`** | Included (desktop &amp; server only; no Android CLI) | Included (desktop &amp; server only) | Included (desktop &amp; server only) |
| **Lossless OOXML, 13 formats, Master Docs, 3-way merge &amp; redaction** | Included | Included | Included |
| **Native stdio MCP server (`rocx-pro-cli mcp`)** | &mdash; | Included (desktop &amp; server only; no Android MCP) | Included (desktop &amp; server only; no Android MCP) |
| **EV-signed Windows MSI/EXE, notarized macOS PKG/DMG &amp; Play-signed `.aab`/`.apk`** | &mdash; | Included | Included |
| **GPO `.admx`, macOS `.mobileconfig`, Android Enterprise MDM (`app_restrictions.xml`) &amp; air-gapped bundles (`.apk` `pro.rocx.app.airgapped` / desktop)** | &mdash; | &mdash; | Included |
| **Compliance pack (PDF/A-2b, PDF/UA-1, X.509 signing, AES-256, audit logs)** | &mdash; | &mdash; | Included |
| **24-month LTS branch, GDPR DPA, VPAT &amp; SLA** | Community (GitHub) | Email (2 business days) | Dedicated SLA + EU VAT / PO invoicing |
| **License** | MIT License | Commercial EULA + SHA-256 SBOM | Commercial EULA + SHA-256 SBOM |

---

## Build &amp; Test

Requires Rust 1.95+ (edition 2024):

```sh
cargo run -p xtask -- layers
cargo test --workspace
cargo build --release --locked -p rocx -p rocx-cli -p rocx-sandbox-worker -p rocx-installer
cargo run -p xtask -- dist
cargo run --release -p xtask -- fidelity
```

Run `cargo xtask verify --quick` for fast local checks or `cargo xtask verify --full` for the workspace and dependency policy. See [Workspace verification](docs/verification.md) for CI, coverage, release checks and persistent fidelity history.

### Rust module layout

Run `cargo run -p xtask -- source-size` from a Git checkout to review large modules and inline test suites. Add `--json` for the full file inventory. The report includes untracked Rust files and separates test code and static tables from implementation code.

Keep public imports stable through re-exports when extracting a submodule. Place unit tests for `feature.rs` in `feature/tests.rs`, with shared fixtures there and larger suites under `feature/tests/`. For a crate root or `mod.rs`, put `tests.rs` beside it. Keep integration tests under the crate's `tests/` directory.

Review module entry points above 300 lines and other files above 1,000 lines. These are advisory thresholds. Shared layout state, platform bindings, a single operation enum such as `TreeDocOp`, and tightly coupled test fixtures can exceed them. Keep ordered localization tables and the slot registry in dedicated data files.

## Releases

Community installers are built manually via separate per-OS `workflow_dispatch` GitHub Actions workflows:

- **Windows (`x86_64`):** [`.github/workflows/release-windows.yml`](.github/workflows/release-windows.yml) (`Release Windows`) -&gt; draft release `v<version>-windows`
- **Linux (`x86_64`):** [`.github/workflows/release-linux.yml`](.github/workflows/release-linux.yml) (`Release Linux`) -&gt; draft release `v<version>-linux`
- **macOS (`aarch64` + `x86_64`):** [`.github/workflows/release-macos.yml`](.github/workflows/release-macos.yml) (`Release macOS`) -&gt; draft release `v<version>-macos`
- **Android 13+ Tablets (`arm64-v8a` + `x86_64`):** [`.github/workflows/release-android.yml`](.github/workflows/release-android.yml) (`Release Android`) -&gt; draft release `v<version>-android`

Each workflow validates crate manifest versions, runs `cargo run --locked -p xtask -- dist` for its platform, verifies `SHA256SUMS.txt` checksums, and creates or updates its draft GitHub Release.

## Document Size &amp; Resource Limits

Rocx enforces bounded package, structural, media, and sandbox worker budgets so oversized or malformed files cannot exhaust memory:

- **OOXML packages (`.docx`/`.dotx`):** `512 MiB` uncompressed (`256 MiB` per part), `10,000` ZIP entries, `4,096` XML parts, `2,000,000` XML nodes, `256` nesting depth, `50,000,000` text characters, and `100:1` inflation ratio guard.
- **Other formats:** `128 MiB` for `.doc`, `.odt`, `.fodt`, `.epub`, `.pdf`; `64 MiB` for `.rtf`, `.html`, `.md`, `.txt`, `.wpd`.
- **Embedded assets:** `64 MiB` / `16,384 × 16,384 px` (`16,777,216` px) per raster image, `8 MiB` / `50,000` XML nodes per SVG, `128 MiB` pre-decoded display cache per open, `32 MiB` per embedded font, and `16 MiB` per OLE object.
- **Sandbox loader tiers:** Desktop/CLI `Standard` (`15 s`, `512 MiB` RAM) and `Elevated` (`60 s`, `1.5 GiB` RAM, `--sandbox-tier elevated`), plus Android 13+ tablet `Standard` (`15 s`, `384 MiB` RAM) and `Elevated` (`45 s`, `768 MiB` RAM) inside `isolatedProcess`, with Safe Recovery (`--skip-embedded-media`) available for large files.

See [Document Size &amp; Resource Limits](docs/document-limits.md) for the complete table covering layout, versioning, AutoRecover, and automation limits.

## Documentation

- [Fidelity &amp; Benchmark Dashboard](docs/benchmarks/README.md) (interactive local view: [`docs/benchmarks/index.html`](docs/benchmarks/index.html))
- [Document Size &amp; Resource Limits](docs/document-limits.md)
- [Android 13+ Tablet Enterprise MDM &amp; Deployment](docs/android-mdm.md)
- [External-Oracle Document Fidelity Testing](docs/fidelity-testing.md)

### Engineering Articles

- [How Rocx Tests `.docx` Fidelity Against Microsoft Word with a Four-Layer Visual &amp; Schema Oracle](docs/articles/four-layer-word-fidelity-oracle.md)
- [Sandboxing Untrusted Office Documents in Pure Rust](docs/articles/sandboxing-untrusted-office-documents.md)
- [Replacing Headless LibreOffice in Document Pipelines with a Native Rust CLI](docs/articles/replacing-headless-libreoffice-with-rocx-cli.md)

## License &amp; Trademarks

The source code in this repository is licensed under the [MIT License](LICENSE).
Third-party font and proofing dictionary notices are located in `crates/rocx-fonts/NOTICE.md` and `crates/rocx-proof/NOTICE.md`.

The `Rocx` name, wordmark, and geometric icon assets in `docs/assets/` are trademarks of Hefaistos68 / ExcerWise Lda. Unofficial forks or redistributions must use distinct branding.
