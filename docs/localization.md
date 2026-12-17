# Rocx interface languages

The desktop and shared UI layer support 34 locale identifiers, including all 24 official EU languages. The new catalogs contain machine-assisted drafts. They require linguistic and visual review before release.

## Choosing a language

In Start Screen settings, search for a native name, a translated name, or a language tag. Select a language and save settings. The ribbon language menu also lists native names. An explicit preference takes precedence over first-launch system detection. Portuguese uses pt-PT by default. pt-BR remains available separately.

On Android, choose the interface scope in the language dialog to change the app language. Choose the selection or document scope to change proofing. UI translations do not install dictionaries.

## Editing catalogs

The locale registry in `crates/rocx-i18n/src/catalog.rs` controls tags and native names. Preserve existing variant order and serialized names. Shared messages live in `locales/<tag>.json` and desktop and installer messages in `desktop/<tag>.json` under that crate. The build script compiles the latter into static sorted tables. The app needs no translation service.

Use the English catalogs as the key inventory. Preserve placeholders, plural selectors, product names, keyboard shortcuts and extensions. Run from the repository root with Python 3 available.

```sh
cargo xtask i18n check
cargo xtask i18n coverage
cargo xtask i18n missing --locale pt-PT
cargo xtask i18n sync-android
cargo test -p rocx-i18n
```

The missing report includes English matches for review. Format names, abbreviations and some words can be identical. The file `shared-terms.json` records exceptions by key and locale for the Rust translation tests. Check the actual wording before adding any exception. The sync command regenerates the Android language dialog resources. Commit resource updates with the catalogs.

## Release review

Review each draft with a native speaker, especially destructive actions, recovery, installation, and format-loss warnings. Exercise language switching and restart, keyboard navigation, screen readers, high DPI and narrow windows. Check glyphs and truncation in menus, ribbon, dialogs and status bar. Verify installer and Android variants on devices. Inspect the distribution and confirm the selector works offline. Catalog parity alone cannot demonstrate these properties.
