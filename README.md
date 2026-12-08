# Rocx (Free / Community Edition)

Rocx is a native Rust document editor, headless CLI, and programmatic API with lossless OOXML (`.docx`/`.dotx`) fidelity, offline proofing, and sandboxed document loading.

- **Website:** <https://rocx.dev>
- **Commercial / Pro Edition:** <https://rocx.pro>
- **Repository:** <https://github.com/Hefaistos68/Rocx>

## Build & Test

Requires Rust 1.95+ (edition 2024):

```sh
cargo run -p xtask -- layers
cargo test --workspace
cargo build --release --locked -p rocx -p rocx-cli -p rocx-sandbox-worker -p rocx-installer
cargo run -p xtask -- dist
cargo run --release -p xtask -- fidelity
```

## Installer & Document Associations

`rocx-installer` provides both a native GUI setup wizard and scriptable CLI commands across Windows, Linux, and macOS:

```sh
cargo run -p rocx-installer -- status --json
cargo run -p rocx-installer -- install --scope user --associate recommended --add-to-path
cargo run -p rocx-installer -- associations --set all
```

Supported document-type associations (`.docx`, `.dotx`, `.doc`, `.odt`, `.fodt`, `.rtf`, `.wpd`, `.md`, `.txt`, `.html`, `.epub`, `.pdf`) are optional and can also be updated anytime inside Rocx via **Settings -> File Associations**.

## Releases

Community installers are built manually via the **Release Installers** GitHub Actions workflow ([`.github/workflows/release-installers.yml`](.github/workflows/release-installers.yml)) using `workflow_dispatch`. It runs `cargo run --locked -p xtask -- dist` for Windows (`x86_64`), Linux (`x86_64`), and macOS (`aarch64` + `x86_64`), then creates three separate draft GitHub Releases per version (`v<version>-windows`, `v<version>-linux`, and `v<version>-macos`) with verified `SHA256SUMS.txt` checksums.

## Document Size & Resource Limits

Rocx enforces bounded package, structural, media, and sandbox worker budgets so oversized or malformed files cannot exhaust memory:

- **OOXML packages (`.docx`/`.dotx`):** `512 MiB` uncompressed (`256 MiB` per part), `10,000` ZIP entries, `4,096` XML parts, `2,000,000` XML nodes, `256` nesting depth, `50,000,000` text characters, and `100:1` inflation ratio guard.
- **Other formats:** `128 MiB` for `.doc`, `.odt`, `.fodt`, `.epub`, `.pdf`; `64 MiB` for `.rtf`, `.html`, `.md`, `.txt`, `.wpd`.
- **Embedded assets:** `64 MiB` / `16,384 × 16,384 px` (`16,777,216` px) per raster image, `8 MiB` / `50,000` XML nodes per SVG, `128 MiB` pre-decoded display cache per open, `32 MiB` per embedded font, and `16 MiB` per OLE object.
- **Sandbox loader tiers:** `Standard` (`15 s`, `512 MiB` RAM) by default, with `Elevated` (`60 s`, `1.5 GiB` RAM, `--sandbox-tier elevated`) and Safe Recovery (`--skip-embedded-media`) available for large files.

See [Document Size & Resource Limits](docs/document-limits.md) for the complete table covering layout, versioning, AutoRecover, and automation limits.

## Documentation

- [Document Size & Resource Limits](docs/document-limits.md)
- [External-Oracle Document Fidelity Testing](docs/fidelity-testing.md)
- [Writing, Orthography, and Typography Compliance](docs/compliance.md)

## License & Trademarks

The source code in this repository is licensed under the [MIT License](LICENSE).
Third-party font and proofing dictionary notices are located in `crates/rocx-fonts/NOTICE.md` and `crates/rocx-proof/NOTICE.md`.

The `Rocx` name, wordmark, and geometric icon assets in `docs/assets/` are trademarks of Hefaistos68 / ExcerWise Lda. Unofficial forks or redistributions must use distinct branding.
