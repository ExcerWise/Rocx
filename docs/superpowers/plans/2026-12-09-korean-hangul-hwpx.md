# Korean Language, Hangul Script & Hancom HWPX Support — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use `superpowers:subagent-driven-development` to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add full Korean language and Hangul script support (using OS system font fallbacks) plus round-trip Hancom HWPX (KS X 6101 / OWPML) import and export across the Rocx workspace and `Rocx-sites`.

**Architecture:** Track A extends existing font fallback chains, i18n catalogs, `Normal.dotx` defaults, OOXML numbering, proofing/compliance, RTF decoding, and desktop UI wiring for Korean (`ko` / `ko-KR`) and Hangul. Track B adds a self-contained pure-Rust `crates/rocx-io/src/hwpx/` codec mirroring `crates/rocx-io/src/odt/` (bounded ZIP/XML packaging, exact `HWPUNIT` conversion, flat `header.xml` resource tables, `sectionN.xml` <-> `OoxmlPackage` translation, and pre-export loss inspection) wired through `rocx-io`, `rocx-api`, `rocx-commands`, `rocx-cli`, `apps/rocx`, `rocx-install`, and `P:\source\Rocx-sites`.

**Tech Stack:** Rust 1.95 (edition 2024), `harfrust`, `fontique`, `unicode-script`, `unicode-linebreak`, `spellbook 0.4.2`, `encoding_rs`, `zip`, `rocx-store` XML/ZIP primitives, `gpui-kit`, TypeScript (`Rocx-sites`).

## Global Constraints

- **Safe Rust & lints:** Enforce `#![forbid(unsafe_code)]`, `cognitive_complexity = "deny"`, `too_many_arguments = "deny"`, and `wildcard_imports = "deny"` by keeping XML/table/formatter helpers small and modular.
- **System font fallback only:** Do not bundle Korean font binaries into `crates/rocx-fonts/assets/`.
- **Test coverage:** Unit tests for every new module and edge case (>= 75% coverage); `cargo test --workspace` and `cargo clippy --workspace --all-targets` must pass.
- **Naming & UI rules:** No "MIT" in product names, specs, or docs (license references only); verify Korean UI labels do not clip Hangul glyphs and scrollbars do not obscure list content.
- **Git branch hygiene:** Both `P:\source\Rocx` and `P:\source\Rocx-sites` are on `feature/korean-hangul-hwpx`. Leave pre-existing uncommitted files in `P:\source\Rocx` (`apps/rocx-installer/src/gui.rs`, `docs/assets/icon.png`) unstaged and untouched.

## Review Focus

1. **Missing-glyph Hangul rendering:** Documents with Hangul lacking an explicit installed Korean font must resolve via a dedicated OS Korean fallback chain rather than falling into Japanese/Chinese fonts -> pinned in Task 1.
2. **Korean Hunspell `ICONV`/`OCONV` & 16 MiB cap:** Korean Hunspell dictionaries rely on NFC->NFD Jamo conversion rules and can be large; pack size (`<= MAX_DICTIONARY_BYTES`) and `spellbook` check/suggest behavior must be verified -> pinned in Task 3.
3. **Hangul in-place IME composition:** Syllable transitions (`ㅎ` -> `하` -> `한`), commit-plus-next-syllable (`ㄱ` -> `그` -> `글`), cancel restoring clean state, and undo under Track Changes must preserve exact UTF-16 offsets -> pinned in Task 5.
4. **Non-canonical & encrypted HWPX archives:** Deflated or non-entry-0 `mimetype` ZIPs (with `.hwpx`/MIME hint), zip bombs/path traversal, and encrypted `manifest.xml` (`encryption-data` -> `EncryptedDocumentUnsupported`) must be handled cleanly -> pinned in Task 6.
5. **Hancom Office strict export invariants:** Exported `.hwpx` packages must carry uncompressed entry-0 `mimetype`, valid `version.xml` / `META-INF/container.xml` / `META-INF/manifest.xml` / `Contents/content.hpf`, required default `header.xml` entries (`borderFill` IDs 1-2, `charPr`/`paraPr`/`style` ID 0), and non-overlapping `cellAddr`/`cellSpan` table grids -> pinned in Tasks 7 & 9.

---

### Task 1: Hangul System Font Fallback (`rocx-fonts`)
**Files:** `crates/rocx-fonts/src/shaper.rs` (lines 47-58 and 441-455).
- Add `const SYSTEM_HANGUL_FALLBACKS: &[&str] = &["Malgun Gothic", "Apple SD Gothic Neo", "Noto Sans CJK KR", "Noto Sans KR", "NanumGothic", "Batang", "Gulim", "Dotum", "UnDotum"];`.
- In `system_fallbacks_for(script, symbol_encoding)`: route `Script::Hangul => SYSTEM_HANGUL_FALLBACKS`, leaving `Script::Han | Script::Hiragana | Script::Katakana => SYSTEM_EA_FALLBACKS`.
- Do NOT bundle any Korean font assets (`crates/rocx-fonts/assets/` stays unchanged).
- Tests: Assert `system_fallbacks_for(Script::Hangul, None)` equals `SYSTEM_HANGUL_FALLBACKS` and contains `"Malgun Gothic"`, `"Apple SD Gothic Neo"`, `"Noto Sans CJK KR"`. Assert `shape_run` for `"한글 테스트"` under `DiscoveryMode::BundledAndSystem` resolves non-zero glyph IDs (`.notdef` != glyph_id) when a system Korean font is installed on the host, and succeeds deterministically under `DiscoveryMode::BundledOnly`.
- Verification: `cargo test -p rocx-fonts` and `cargo clippy -p rocx-fonts --all-targets` pass with zero warnings.
- Commit: `feat(fonts): add Hangul system font fallback chain`.

### Task 2: Korean Template Defaults, OOXML Numbering, Line Breaking & RTF CP949 (`rocx-store`, `rocx-layout`, `rocx-io`)
**Files:**
- `crates/rocx-store/src/templates/default_normal.rs` (lines 241-295)
- `crates/rocx-layout/src/numbering.rs` (lines 25-92 + helper formatters)
- `crates/rocx-layout/src/line_break.rs` (audit + Hangul wrapping tests)
- `crates/rocx-io/src/rtf.rs` (lines 458-464, 1118-1127, 1423-1439)
- Exact changes:
  - `default_normal.rs`: Add `"ko" => "ko-KR".to_owned()` to `normalize_ooxml_lang_tag`; update `let is_east_asia = matches!(primary, "ja" | "zh" | "ko");`. Verify `default_page_size_twips_for_lang("ko")` and `"ko-KR"` return A4 `(11_906, 16_838)`.
  - `numbering.rs`: Extend `#[repr(u8)] pub enum NumberFormat` with `Ganada = 14` (`"ganada"`), `Chosung = 15` (`"chosung"`), `KoreanDigital = 16` (`"koreanDigital"`), `KoreanDigital2 = 17` (`"koreanDigital2"`), `KoreanCounting = 18` (`"koreanCounting"`), `KoreanLegal = 19` (`"koreanLegal"`). Keep each formatter a small helper function so cognitive complexity stays low.
  - `line_break.rs`: Verify Korean space-separated *eojeol* wrapping via `unicode_linebreak::linebreaks`. Add a layout test wrapping `"대한민국 헌법은 자유민주적 기본질서를 존중합니다."` at a constrained width that fits words, verifying line breaks occur at word spaces rather than mid-word Hangul syllables. Fix if any CJK heuristic breaks Hangul mid-word when `wordWrap` is on.
  - `rtf.rs`: Add `CodePage::Cp949`, set on `"ansicpg"` when `param == Some(949)`, and in `flush_hex_bytes` decode `CodePage::Cp949` using `encoding_rs::EUC_KR.decode(&raw).0.into_owned()`.
- Verification: `cargo test -p rocx-store -p rocx-layout -p rocx-io` and clippy pass with zero warnings.
- Commit: `feat(core): add Korean template defaults, OOXML numbering, and RTF CP949`.

### Task 3: Korean Proofing — Hunspell Catalog, Won Currency Filter & Compliance Pack (`rocx-proof`)
**Files:**
- `crates/rocx-proof/src/hunspell.rs` (line 214)
- `crates/rocx-proof/src/catalog.rs` (lines 312-636 and test on line 791)
- `crates/rocx-proof/assets/compliance/ko.json` (new)
- `crates/rocx-proof/src/compliance/mod.rs` (lines 28-83 and tests)
- Exact changes:
  - `hunspell.rs`: Add `'₩'` and `'¥'` to `is_numeric_token` currency chars. Add unit tests for `is_numeric_token("₩15,000")` and a synthetic Hangul `ICONV`/`OCONV` NFC<->NFD affix dictionary proving `HunspellDictionary::from_aff_dic_bytes` checks and suggests NFC Hangul words cleanly.
  - `catalog.rs`: Fetch and verify `https://raw.githubusercontent.com/wooorm/dictionaries/8cfea406b505e4d7df52d5a19bce525df98c54ab/dictionaries/ko/index.aff` and `index.dic` (check exact byte sizes `aff + dic <= MAX_DICTIONARY_BYTES` (16 MiB) and compute lowercase hex SHA-256). Add `wooorm_dict_pack!("dict-ko-KR", "ko-KR", "Korean", "hunspell-dict-ko", "MPL-2.0 / GPL-2.0 / LGPL-2.1", <approx_kb>, "ko", "<aff_sha256>", "<dic_sha256>")` to `EXTENDED_PACK_CATALOG`. Update `EXTENDED_PACK_CATALOG.len()` assertion (`24` -> `25`) and add `"ko-KR" => return Some("한국어")`.
  - `assets/compliance/ko.json` + `compliance/mod.rs`: Create `ko.json` matching `ja.json` schema (`id: "compliance.ko"`, `language: "ko"`, `version: "1.0.0"`, sources citing 국립국어원 한글 맞춤법 / 문장부호 규정 and W3C KLReq, rules for curly double/single quotes `“…”`/`‘…’`, two-em ellipsis `……`, and high-confidence Korean orthography fixes: `안되요`->`안 돼요`, `되서`->`돼서`, `몇일`->`며칠`, `금새`->`금세`, `어떻해`->`어떡해`). Register `("ko", BUNDLED_KO_JSON)` in `compliance/mod.rs`, update `BUNDLED_COMPLIANCE_LOCALES` (`17` -> `18`), and add resolution/evaluation tests for `ko` and `ko-KR`.
- Verification: `cargo test -p rocx-proof` and `cargo clippy -p rocx-proof --all-targets` pass.
- Commit: `feat(proof): add Korean Hunspell catalog entry, Won filter, and compliance pack`.

### Task 4: Korean UI Localization (`rocx-i18n`)
**Files:**
- `crates/rocx-i18n/locales/ko.json` (new)
- `crates/rocx-i18n/src/catalog.rs` (lines 80-261, 894-917, 1063-1080)
- `crates/rocx-i18n/src/desktop_keys.rs` (lines 3585-end)
- `crates/rocx-i18n/src/lib.rs` (lines 64-147)
- Exact changes:
  - Add `Locale::Ko` between `Ja` and `Pl`. Update `Locale::ALL: [Self; 15]`, `bcp47_tag()`, `match_primary_language()`, `cldr_plural_category()`, and `raw_locale_json()`.
  - Create `crates/rocx-i18n/locales/ko.json` translating all 1,260 keys from `en.json` into natural Korean Office UI terminology (`_lang: "ko"`, `_dir: "ltr"`), preserving all `{placeholder}` variables identically and leaving zero untranslated English stubs.
  - Update `desktop_keys.rs` `locale_table_index` (`Locale::Ko => 9`) and expand every `[&str; 14]` tuple in `DESKTOP_LOCALIZED_KEYS` to `[&str; 15]` inserting Korean translations at index 9.
  - Update `lib.rs` (`Locale::ALL.len() == 15` and BCP-47 cases).
- Verification: `cargo test -p rocx-i18n` and `cargo clippy -p rocx-i18n --all-targets` pass.
- Commit: `feat(i18n): add Korean (ko) UI localization catalog`.

### Task 5: Desktop App Korean Locale Wiring & Hangul IME Tests (`apps/rocx`)
**Files:**
- `apps/rocx/src/ui/slot_widgets.rs` (`locale_display_name`: `Locale::Ko => "한국어"`)
- `apps/rocx/src/measurement.rs` (`Locale::Ko => Self::Metric`, plus test cases)
- `apps/rocx/src/ui/canvas.rs` (`Locale::Ko => Self::Centimeters`)
- `apps/rocx/src/ui/dialogs/formatting_dialogs.rs` (`Locale::Ko => ["#,##0.00", "₩#,##0", "0%"]`, add `("ko-KR", "₩#,##0")` and `"ko-KR"`)
- `apps/rocx/src/ui/dialogs/proofing_templates.rs` (add `("ko-KR", "한국어")`)
- `apps/rocx/src/profile.rs` (add `"ko"` to `TEMPLATE_LANGUAGE_SUBFOLDERS` and `resolve_template_language_folder_exact`)
- `apps/rocx/src/ui/help.rs` (add `?KO` URL test)
- `apps/rocx/src/ime_bridge.rs` (add Hangul IME composition tests)
- Verification: `cargo test -p rocx` and `cargo clippy -p rocx --all-targets` pass.
- Commit: `feat(desktop): wire Korean locale, presets, templates, and Hangul IME tests`.

### Task 6: HWPX Container, Limits, Error, Units & Format Sniffing (`rocx-io`)
**Files:**
- `crates/rocx-io/src/limits.rs` (`MAX_HWPX_BYTES` 128 MiB, `MAX_HWPX_SECTIONS` 256, `MAX_HWPX_STYLES` 4,096, `MAX_HWPX_IMAGES` 1,024, `MAX_HWPX_TABLE_COLS` 63, `MAX_HWPX_TABLE_ROWS` 10,000, `MAX_HWPX_NESTING_DEPTH` 32)
- `crates/rocx-io/src/error.rs` (`IoError::Hwpx(String)`)
- `crates/rocx-io/src/hwpx/package.rs`, `units.rs`, `mod.rs` (new)
- `crates/rocx-io/src/registry.rs`, `lib.rs` (`FormatId::Hwpx`, `"hwpx"`, `"application/hwp+zip"`, ZIP sniffing + extension/MIME hint fallback)
- Verification: `cargo test -p rocx-io` passes.
- Commit: `feat(io): add HWPX format ID, bounded ZIP container, and unit conversions`.

### Task 7: HWPX `Contents/header.xml` Parser & Resource Table Builder (`rocx-io`)
**Files:** Create `crates/rocx-io/src/hwpx/header.rs`, update `hwpx/mod.rs`.
- Parse `<hh:head><hh:refList>` (`fontfaces`, `borderFills`, `charProperties`, `tabProperties`, `numberings`, `bullets`, `paraProperties`, `styles`) enforcing `MAX_HWPX_STYLES`.
- Implement deduplicating `HwpxHeaderBuilder` seeding required default IDs (`borderFill` 1–2, `charPr`/`paraPr`/`tabPr`/`style` 0) and emitting `Contents/header.xml`.
- Verification: `cargo test -p rocx-io hwpx::header` passes.
- Commit: `feat(io): add HWPX header.xml resource table parser and builder`.

### Task 8: HWPX Importer (`Contents/section*.xml` -> `OoxmlPackage`) (`rocx-io`)
**Files:** Create `crates/rocx-io/src/hwpx/import.rs`, implement `DocumentImporter for HwpxCodec` (`is_lossy() == true`) in `hwpx/mod.rs`.
- Translate styles, numbering, sections/page setup, headers/footers, paragraphs/runs, tables (`cellAddr`/`cellSpan`/`cellSz`/`borderFillIDRef`), `BinData/*` images, footnotes/endnotes, hyperlinks/bookmarks, and non-fatal `ImportWarning`s. Validate invariants.
- Verification: `cargo test -p rocx-io hwpx` passes.
- Commit: `feat(io): implement HWPX importer`.

### Task 9: HWPX Exporter (`OoxmlPackage` -> `.hwpx`), Loss Scanner & Registry Wiring (`rocx-io`)
**Files:** Create `crates/rocx-io/src/hwpx/export.rs`, `loss.rs`; update `hwpx/mod.rs`, `loss.rs`, `registry.rs`, `lib.rs`, `tests/m3_codecs_roundtrip.rs`, `tests/m3_codec_security.rs`.
- Implement `DocumentExporter for HwpxCodec` (`is_lossy() == true`), `inspect_hwpx_save_loss`, register `HwpxCodec` in `FormatRegistry::with_default_codecs()`.
- Verification: `cargo test -p rocx-io` and `cargo clippy -p rocx-io --all-targets` pass.
- Commit: `feat(io): implement HWPX exporter, loss scanner, and codec registration`.

### Task 10: Workspace Integration — API, Commands, CLI, Desktop App & Installer
**Files:** `rocx-api/{types,convert,review}.rs`, `rocx-commands/{session,commands/io_ops}.rs`, `apps/rocx-cli/{cli,commands/convert}.rs`, `apps/rocx/{native_io,state,ui/mod}.rs`, `rocx-install/catalog.rs`, and `rocx-i18n/desktop_keys.rs` if any new UI strings are added. Do NOT modify `apps/rocx-installer/src/gui.rs`.
- Verification: `cargo test --workspace` and `cargo clippy --workspace --all-targets` pass.
- Commit: `feat(app): integrate HWPX across API, commands, CLI, desktop UI, and installer`.

### Task 11: Documentation & Help Sites (`P:\source\Rocx-sites`)
**Files:** `shared/src/data/{commercial,comparison,features}.ts`, `help/src/data/*.ts`, `free/src/pages.ts`, `pro/src/pages.ts`.
- Verification: `npm test` and `npm run build` in `P:\source\Rocx-sites` pass.
- Commit in `P:\source\Rocx-sites` on `feature/korean-hangul-hwpx`.
