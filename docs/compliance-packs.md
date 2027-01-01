# Configurable Compliance Rule Packs

Rocx evaluates writing, orthography, typography, layout, and document structure rules locally using declarative JSON rule packages (schema v1 and v2). Users, universities, and enterprise IT teams can extend bundled language packs, enforce corporate brand typography, or define custom domain checks without writing code.

See [`docs/schemas/compliance-pack.schema.json`](schemas/compliance-pack.schema.json) for the draft 2020-12 JSON Schema, [`docs/document-limits.md`](document-limits.md) for resource bounds, and [`docs/android-mdm.md`](android-mdm.md) for Android Enterprise Managed Configurations.

## Pack Structure (v2)

| Field | Required | Description |
| --- | --- | --- |
| `$schema` | No | Optional path or URL to `compliance-pack.schema.json` for editor validation. |
| `schemaVersion` | No | `1` (legacy default) or `2`. |
| `id` | Yes | Stable identifier matching `^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$` (used as filename `<id>.json`, no `..`, not a reserved Windows device name). |
| `name` | No | Human-readable display name shown in Compliance Settings (defaults to `id`). |
| `description` | No | Short summary of the pack's scope or standard. |
| `language` | Yes | Normalized BCP-47 tag (for example `en-US`, `pt-BR`, `zh-CN`) or `*` for all languages. |
| `mode` | No | `replace` (default), `extend`, or `additive`. Global (`*`) packs use `additive`. |
| `extends` | Conditional | Base pack ID required when `mode` is `extend`. |
| `enabledByDefault` | No | Defaults to `true`. Opt-in packs (such as bundled academic standards) set `false`. |
| `version` | Yes | Semantic version string. |
| `sources` | No | Public standards, style guides, or W3C references cited by the pack. |
| `zones` | No | Custom declarative document zones (`max 32` per pack). |
| `disabledRuleIds` | No | Inherited rule IDs suppressed when `mode` is `extend`. |
| `rules` | No | Array of rule definitions (`max 256` per pack). |

### Layering, Precedence & Overlap Resolution

- Packs load from three origins: **Bundled** (read-only built-ins), **User** (`<profile>/compliance/<id>.json`), and **Managed** (read-only IT-deployed packs).
- Precedence is **Managed > User > Bundled** when resolving `replace` overrides or overlapping diagnostics on the same text span.
- `extend` packs inherit rules and zones from `extends`, suppress IDs listed in `disabledRuleIds`, override rules sharing the same `id`, and append new rules.
- `additive` packs run alongside bundled and other active packs.

## Declarative Zones & Rule Scope

Rules may restrict execution using `scope` (`zones`, `excludeZones`, `stories`, `styleIds`, `outlineLevels`, `minLines`, `maxLines`, `minWords`) and suppress false positives with bounded `excludePatterns` (max `16` regexes per rule).

Built-in pseudo-zones: `body`, `header`, `footer`, `footnote`, `endnote`, `heading`, `heading1`–`heading6`, `title`, `subtitle`, `caption`, `quote`, `listitem`, `tableheader`, `tablecell`.

Custom zones under `zones` support two selectors:

- **`sectionByHeading`**: opens at a heading matching `headingRegex` (optional `headingOutlineLevels`, `headingStyleIds`, `includeHeading`) and closes on the next heading, `endHeadingRegex`, or `endParagraphRegex`.
- **`paragraphPredicate`**: matches individual paragraphs satisfying all supplied filters (`stories`, `styleIds`, `outlineLevels`, `textRegex`, `minIndentLeft`/`maxIndentLeft`, `minLines`/`maxLines`, `minWords`/`maxWords`, `startsWithQuote`, `inTable`, `inTableHeaderRow`).

## Rule Matchers (19 Total)

| Scope | Matcher `kind` | Purpose |
| --- | --- | --- |
| Text (live) | `literal` | Exact phrase/token replacement or warn-only match. |
| Text (live) | `punctuationSpacing` | Required or forbidden spacing before/after punctuation. |
| Text (live) | `straightQuotes` | Straight ASCII quotes/apostrophes converted to locale marks. |
| Text (live) | `dashAndSymbol` | `--`, `---`, spaced hyphen, numeric range hyphen, `...`, multiplication `×`. |
| Text (live) | `numberUnitSpace` | Required/empty separator before or after units and currency symbols. |
| Text (live) | `capitalization` | Forbidden capitalized tokens, required casing, sentence-initial caps. |
| Text (live) | `scriptPunctuation` | ASCII punctuation mapped to script-native forms (Arabic, Hebrew, CJK, Hangul, Devanagari, Thai, Cyrillic, Greek). |
| Text (live) | `terminology` | Multi-entry corporate glossary, banned/preferred terms, exact brand casing. |
| Text (live) | `pattern` | Bounded linear-time regular expression (zero backtracking, capture templates `$0`, `$1`, `${name}`). |
| Text (live) | `pairedDelimiter` | Balanced delimiter pairs and inner-space hygiene. |
| Text (live) | `whitespace` | Repeated/trailing spaces, tabs, forbidden characters, character replacements. |
| Text (live) | `paragraphMetrics` | Warn-only readability bounds (sentence words, paragraph words/sentences, ALL-CAPS runs, exclamation marks). |
| Run format (live & audit) | `runFormat` | Pattern-anchored inline font family, size, bold, italic, underline, superscript, subscript checks. |
| Zone typography (audit) | `zoneTypography` | Required/forbidden font families, style presets (`regular`, `bold`, `italic`, `boldItalic`), `allowInlineEmphasis` (< 50% of paragraph chars), font size exact/min/max/tolerance, allowed `#RRGGBB` colors. |
| Paragraph (audit) | `paragraphFormat` | Alignment, line spacing (`multiple`, `exact`, `atLeast`), indents, before/after spacing, blank-line separators, outer-quote checks. |
| Zone metrics (audit) | `zoneMetrics` | Min/max paragraphs or words, forbidden elements (`citation`, `table`, `image`, `equation`, `list`), required following zone. |
| Page setup (audit) | `pageSetup` | Paper size (`A4`, `Letter`, or custom), margins, `mirrorMargins`, `PAGE` field placement/alignment/format. |
| Structure (audit) | `documentStructure` | Required/ordered zones, progressive decimal heading numbering, trailing punctuation on headings. |
| Cross-reference (audit) | `crossReference` | `citationToBibliography`, `acronymFirstUse`, and `consistentEmphasisInZone`. |

### Company Style Packs with `zoneTypography`

Use `zoneTypography` to enforce brand typography per zone (`heading1`, `body`, `quote`, `caption`, `tableheader`, `footer`) while allowing short inline bold/italic emphasis via `allowInlineEmphasis: true`. See [`docs/examples/company-brand-style.json`](examples/company-brand-style.json) for a ready-to-customize template.

### Bounded Regular Expressions (`pattern`)

All regexes (`pattern`, `runFormat`, zone selectors, `excludePatterns`, and `crossReference` key extractors) compile with a linear-time finite-automaton engine (zero catastrophic backtracking) capped at `1,024` UTF-8 bytes per pattern, `96` regexes per pack, `256 KiB` NFA size, and `256 KiB` DFA size.

## Atomic Undoable Auto-Fixes

Diagnostics carry typed `ComplianceFixAction` payloads executed as single undoable transactions (`Ctrl+Z`):

- **`replaceText`**: replaces the matched UTF-16 slice.
- **`setRunFormat`**: updates specified run properties (preserving untouched properties such as `w:lang`).
- **`setParagraphFormat`**: updates alignment, line spacing, indents, or vertical spacing.
- **`setSectionPageSetup`**: updates paper size, margins, and `mirrorMargins`. Explicitly rejected while Track Changes is active.
- **`composite`**: depth-1 atomic sequence (up to `8` sub-actions).

Batch **Correct All Safe** orders safe fixes deterministically to preserve offsets: `setSectionPageSetup` (deduplicated per section) → `setParagraphFormat` (deduplicated per paragraph) → `setRunFormat` → `composite` → `replaceText` (descending UTF-16 offset per paragraph, skipping overlaps).

## Bundled Academic Packs (Opt-In)

Rocx bundles 18 always-available language packs plus 8 opt-in academic packs (`enabledByDefault: false`):

| Pack ID | Language | Standard |
| --- | --- | --- |
| `abnt.academic-2023` | `pt-BR` | ABNT NBR 14724, NBR 10520:2023, NBR 6023, NBR 6028:2021 |
| `abnt.article-2023` | `pt-BR` | ABNT scientific article (extends `abnt.academic-2023`, 100–250 word abstract) |
| `apa.7th` | `en-US` | APA 7th Edition |
| `mla.9th` | `en-US` | MLA 9th Edition |
| `din.academic` | `de-DE` | DIN 5008 / DIN ISO 690 academic conventions |
| `nf.academic` | `fr-FR` | French academic / NF Z 44-005 conventions |
| `gost.7-32` | `ru-RU` | GOST 7.32 / 7.0.100 |
| `gbt.7714` | `zh-CN` | GB/T 7714-2015 |

See [`docs/examples/abnt-university-override.json`](examples/abnt-university-override.json) for an institutional `extend` override example.

## Desktop & CLI Workflows

- **Desktop (`Review -> Proofing -> Compliance` -> `Settings`):** toggle the 5 domains (`Writing`, `Orthography`, `Typography`, `Layout`, `Structure`), enable/disable packs (including opt-in academic packs) and individual rules, click **Export JSON…** to save a starter pack, **Import rule pack…** to validate and install into `<profile>/compliance/<id>.json`, **Open Compliance Folder** to manage files directly, or **Remove selected pack** for user packs.
- **CLI (`rocx-cli compliance`):**
  - `rocx-cli compliance list [--json]`
  - `rocx-cli compliance export <pack-id> [--out <file>] [--json]`
  - `rocx-cli compliance validate <pack.json> [--sample-text <text>] [--sample-lang <tag>] [--json]`
  - `rocx-cli compliance check [<file> | --connect <host:port>] [--pack <path>]... [--enable-pack <id>]... [--domain <domain>] [--json]`

## Enterprise IT-Managed Policy

Enterprise deployments can push read-only managed packs, lock them against user disable toggles (`lock_managed_compliance`), and block user pack installation/removal (`block_user_compliance_packs`). Pack install/remove actions emit `compliance_pack_changed` audit events containing only pack `id` and `language` metadata (never document text). On Android 13+ tablets, configure `lock_managed_compliance_packs`, `block_user_compliance_packs`, and `managed_compliance_pack_uris` via MDM as documented in [`docs/android-mdm.md`](android-mdm.md).
