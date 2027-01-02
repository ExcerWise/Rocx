# Writing Custom Compliance Rule Packs

Rocx checks writing, spelling style, typography, page layout, and document structure right on your device using plain JSON rule-pack files (version 1 or 2). You do not need to write code: you can tweak an existing language pack, enforce your organization's brand fonts and margins, or create academic guidelines tailored to your school or publisher.

![Compliance Rule Pack Transformation Demo](assets/compliance-demo.gif)

*Enabling a custom brand rule pack, reviewing findings, applying a single rule, and running **Correct All Safe** to transform an unformatted draft into a brand-styled document.*

- **JSON Schema (editor autocomplete & checks):** [`docs/schemas/compliance-pack.schema.json`](schemas/compliance-pack.schema.json) (also published at `https://rocx.dev/schemas/compliance-pack-v2.schema.json`)
- **Starter examples:** [`company-brand-style.json`](examples/company-brand-style.json) and [`abnt-university-override.json`](examples/abnt-university-override.json)
- **Safety limits:** [`docs/document-limits.md`](document-limits.md)
- **Android Enterprise deployment:** [`docs/android-mdm.md`](android-mdm.md)

## Quick Start (5 Minutes)

1. Open **Tools -> Proofing -> Compliance** (Classic Menu: **Tools -> Compliance…**) and switch to the **Settings** tab.
2. Select a pack close to what you need and click **Export JSON…** to save a starter copy.
3. Open the file in any text editor. Optionally add `"$schema": "https://rocx.dev/schemas/compliance-pack-v2.schema.json"` at the top to get hints and typo checking in editors that support JSON Schema.
4. Edit the pack ID, display name, and rules.
5. Test your file from the command line if available:

   ```sh
   rocx-cli compliance validate my-brand-style.json
   ```

6. Back in **Compliance -> Settings**, click **Import rule pack…** and choose your file. Rocx validates it and copies it to `<profile>/compliance/<id>.json`. You can also open that folder directly with **Open Compliance Folder**.

### Minimal Starter Example

Save this as `acme.quick-start.json` to enforce a preferred term and Heading 1 style across any language:

```json
{
  "$schema": "https://rocx.dev/schemas/compliance-pack-v2.schema.json",
  "schemaVersion": 2,
  "id": "acme.quick-start",
  "name": "Acme Quick Start Style",
  "description": "Checks one preferred term and Heading 1 font styling.",
  "language": "*",
  "mode": "additive",
  "enabledByDefault": true,
  "version": "1.0.0",
  "rules": [
    {
      "id": "acme.quick.prefer-use",
      "domain": "orthography",
      "title": "Use plain wording",
      "description": "Prefer 'use' instead of 'utilize'.",
      "sourceRef": "Style Guide §1",
      "severity": "warning",
      "matcher": {
        "kind": "terminology",
        "exactCasing": ["AcmeCloud"],
        "entries": [
          {
            "patterns": ["utilize"],
            "replacements": ["use"],
            "message": "Use \"{suggestion}\" instead of \"{match}\"."
          }
        ]
      }
    },
    {
      "id": "acme.quick.heading1",
      "domain": "layout",
      "title": "Heading 1 font and size",
      "description": "Heading 1 must use Inter or Arial Bold at 18 pt.",
      "sourceRef": "Style Guide §2",
      "severity": "warning",
      "matcher": {
        "kind": "zoneTypography",
        "zones": ["heading1"],
        "allowedFontFamilies": ["Inter", "Arial"],
        "requiredStyle": "bold",
        "fontSizePt": { "exact": 18 }
      }
    }
  ]
}
```

---

## Pack File Basics (Top-Level Fields)

| Field | Required | Default | What it does |
| --- | --- | --- | --- |
| `$schema` | No | — | Optional link to `compliance-pack-v2.schema.json` for editor hints and validation. |
| `schemaVersion` | No | `1` | Use `2` for custom packs that use zones, layout, structure, or cross-reference rules. |
| `id` | Yes | — | Unique pack name saved as `<id>.json`. Start with a letter or digit and use only letters, digits, `.`, `_`, or `-` (1–64 characters, no `..`, not a reserved Windows device name like `CON` or `NUL`). |
| `name` | No | `id` | Friendly label shown in **Compliance -> Settings**. |
| `description` | No | `""` | Short explanation of what the pack checks. |
| `language` | Yes | — | Language code such as `en-US`, `de-DE`, or `pt-BR`, or `"*"` to apply to every language. |
| `mode` | No | `"replace"` | How the pack combines with others: `"additive"` (runs alongside other packs), `"extend"` (inherits and modifies one base pack), or `"replace"` (overrides the matching language pack). Global (`"*"`) packs use `"additive"`. |
| `extends` | Only for `extend` | — | ID of the base pack to inherit from (for example, `"abnt.academic-2023"` or `"compliance.en-US"`). |
| `enabledByDefault` | No | `true` | Set to `false` for opt-in packs users must turn on manually. |
| `version` | Yes | — | Version string such as `"1.0.0"`. |
| `sources` | No | `[]` | List of style guides or standards your pack is based on. |
| `zones` | No | `{}` | Custom named document sections or paragraph groups (up to `32` per pack). |
| `disabledRuleIds` | No | `[]` | List of inherited rule IDs to turn off when `mode` is `"extend"`. |
| `rules` | No | `[]` | List of rule entries to check (up to `256` per pack). |

### How Packs Combine & Priority

- **Origins:** Packs come from three places: **Bundled** (built into Rocx, read-only), **User** (`<profile>/compliance/<id>.json`), and **Managed** (read-only packs deployed by IT).
- **Priority:** When two packs conflict or flag the same text span, **Managed** wins over **User**, which wins over **Bundled**.
- **Choosing a mode:**
  - Use **`additive`** for a company brand pack or extra checks you want on top of normal language checking.
  - Use **`extend`** when tweaking a built-in pack (like a university adapting `abnt.academic-2023`). List unchanged rules by leaving them out, disable unwanted rules in `disabledRuleIds`, override an existing rule by reusing its `id`, and add new rules with new IDs.
  - Use **`replace`** only when you want to completely replace the built-in pack for a specific language.

---

## Anatomy of a Rule

Each entry in `rules` describes one check:

| Field | Required | Default | What it does |
| --- | --- | --- | --- |
| `id` | Yes | — | Unique ID within the pack (reuse a base rule's ID when overriding in `extend` mode). |
| `domain` | Yes | — | One of the 5 tabs/filters in Compliance: `"writing"`, `"orthography"`, `"typography"`, `"layout"`, or `"structure"`. |
| `title` | Yes | — | Short heading displayed on issue cards and in the per-rule checklist. |
| `description` | Yes | — | Plain explanation of the rule shown in settings and help summaries. |
| `sourceRef` | Yes | — | Citation such as `"Brand Guide §2.1"` (use `""` if none). |
| `severity` | No | `"warning"` | `"error"`, `"warning"`, or `"suggestion"`. |
| `message` | No | Auto-generated | Custom text shown with each finding. Supports `{match}` (flagged text), `{suggestion}` (recommended text fix), and `{actual}` (measured value on formatting/layout checks). |
| `enabledByDefault` | No | `true` | Set to `false` to leave the rule off until a user checks it in **Compliance -> Settings**. |
| `autoFixSafe` | No | `true` | Set to `false` if **Correct All Safe** should skip this rule and leave fixes for manual review. |
| `scope` | No | Entire document | Narrows where the rule runs (see next section). |
| `excludePatterns` | No | `[]` | Up to `16` patterns that silence false positives inside matching text. |
| `matcher` | Yes | — | The actual check to run (one of the 19 rule types below). |

> **Tip:** JSON field names (`domain`, `zoneTypography`, `autoFixSafe`, and so on) must stay in English, but `name`, `title`, `description`, `sourceRef`, and `message` can be written in any language.

---

## Targeting Parts of a Document (Zones & Scope)

### Built-In Zones

You can limit any rule to common parts of a document without defining custom zones. Zone names are **case-insensitive**:

| Zone name | Matches |
| --- | --- |
| `body` | Main document text (everything outside headers, footers, and notes) |
| `header` / `footer` | Page headers and footers |
| `footnote` / `endnote` | Footnote and endnote text |
| `heading` | Any heading paragraph (`heading1`–`heading6` or outline level) |
| `heading1` – `heading6` | Specific heading level 1 through 6 |
| `title` / `subtitle` | Title and Subtitle paragraphs |
| `caption` | Figure and table captions |
| `quote` | Block quote paragraphs |
| `listItem` | Bulleted or numbered list items |
| `tableHeader` | Table header rows |
| `tableCell` | Regular table cells (outside header rows) |

### Narrowing a Rule with `scope` and `excludePatterns`

Any rule can include a `scope` object. Every filter you provide must match:

| Field | What it does |
| --- | --- |
| `zones` | Only check paragraphs inside at least one listed built-in or custom zone. |
| `excludeZones` | Skip paragraphs inside any listed zone (useful with `"zones": ["body"]`). |
| `stories` | Limit to document areas: `"body"`, `"header"`, `"footer"`, `"footnote"`, `"endnote"`. |
| `styleIds` | Match specific paragraph style names/IDs (case-insensitive). |
| `outlineLevels` | Match heading outline levels `1` through `9`. |
| `minLines` / `maxLines` | Only check paragraphs with at least / at most that many laid-out lines. |
| `minWords` | Only check paragraphs with at least that many words. |

URLs, email addresses, hexadecimal codes, and text marked "do not check" are automatically skipped. Add `excludePatterns` (up to `16` patterns) for additional exceptions such as product codes or legal citations.

### Defining Custom Zones (`zones`)

You can define up to `32` named zones at the top level of your pack using two selector kinds:

1. **`sectionByHeading`** — captures all paragraphs after a matching heading until the next heading of the same or higher level, an optional `endHeadingRegex`, or an optional `endParagraphRegex`.
   - Fields: `headingRegex` (required), `headingOutlineLevels`, `headingStyleIds`, `endHeadingRegex`, `endParagraphRegex`, `includeHeading` (default `false`).
2. **`paragraphPredicate`** — captures individual paragraphs matching every supplied filter.
   - Fields: `stories`, `styleIds`, `outlineLevels`, `textRegex`, `minIndentLeft`, `maxIndentLeft`, `minLines`, `maxLines`, `minWords`, `maxWords`, `startsWithQuote`, `inTable`, `inTableHeaderRow`.

```json
"zones": {
  "abstract": {
    "kind": "sectionByHeading",
    "headingRegex": "^(Abstract|Summary)$",
    "endParagraphRegex": "^Keywords:",
    "includeHeading": false
  },
  "longQuote": {
    "kind": "paragraphPredicate",
    "stories": ["body"],
    "minLines": 4,
    "minIndentLeft": "2 cm"
  }
}
```

---

## Measurements & Ranges Cheat Sheet

- **Lengths:** Write a number with a unit — `"2 cm"`, `"25 mm"`, `"1 in"`, or `"12 pt"` — or an object like `{ "value": 2, "unit": "cm" }`.
- **Ranges:** Font sizes and spacing lengths accept an object with any combination of `exact`, `min`, `max`, and `tolerance`. When `exact` is set, Rocx also knows the target value to use for automatic fixes.
- **Default tolerances** (so minor rounding differences do not cause noise):

| Check | Default tolerance |
| --- | --- |
| Font size (`fontSizePt`) | `0.25 pt` |
| Indents and paragraph spacing | `1.5 pt` |
| Page margins | `2 pt` |
| Paper size | `3 pt` |
| Line-spacing multiple (`multiple`) | `0.05` |
| Fixed line height (`exact` / `atLeast`) | `1 pt` |

---

## Complete Reference of All 19 Rule Types

Every rule uses a `matcher` object with a `kind` field.

### 1. Words, Brand Names & Text Patterns

| `kind` | Auto-fix | Purpose & key fields |
| --- | --- | --- |
| `terminology` | Optional | Multi-entry glossary and brand casing checker. Fields: `entries` (array of `{ patterns, replacements, caseSensitive, wholeWord, message }`), `exactCasing` (canonical names such as `["AcmeCloud", "GitHub"]`). Leave `replacements` empty for warn-only. |
| `literal` | Optional | Single phrase or word check. Fields: `pattern` (required), `replacement` or `replacements`, `caseSensitive` (default `false`), `wholeWord` (default `true`). |
| `capitalization` | Yes | Flags capitalized words that should be lowercase (`forbiddenCapitalizedWords`), enforces exact casing (`requiredCasing`), and flags lowercase sentence starts (`requireSentenceInitial`, default `false`). |
| `pattern` | Optional | Safe, fast text pattern search (never stalls on tricky input). Fields: `regex` (required), `replacements` (templates supporting `$0`, `$1`, `${name}`, `$$`), `caseInsensitive` (default `false`), `unicode` (default `true`). |

```json
"matcher": {
  "kind": "pattern",
  "regex": "\\b(\\d{4})/(\\d{2})/(\\d{2})\\b",
  "replacements": ["$1-$2-$3"]
}
```

### 2. Quotes, Dashes, Punctuation, Spacing & Scripts

| `kind` | Auto-fix | Purpose & key fields |
| --- | --- | --- |
| `straightQuotes` | Yes | Replaces straight ASCII quotes/apostrophes with regional marks. Fields: `openDouble`, `closeDouble`, `openSingle`, `closeSingle` (all required), `apostrophe`, `innerSpace` (e.g. narrow non-breaking space in French). |
| `dashAndSymbol` | Yes | Converts dashes, dots, and multiplication marks. Fields: `doubleHyphenTo`, `tripleHyphenTo`, `spacedHyphenTo`, `numericRangeHyphenTo`, `tripleDotTo`, `multiplicationX` (default `false`). |
| `punctuationSpacing` | Yes | Controls space before/after punctuation. Fields: `punctuation` (list of single characters, required), `requireBefore`, `forbidBefore` (default `false`), `requireAfter`, `forbidAfter` (default `false`). |
| `numberUnitSpace` | Yes | Enforces the separator between numbers and units/currency symbols. Fields: `units` (required), `separator` (required; `""` means no space), `position` (`"after"` default, or `"before"`). |
| `pairedDelimiter` | Warn-only / spacing | Checks balanced pairs like `( )`, `[ ]`, `« »`. Fields: `pairs` (array of `{ open, close }`, required), `requireMatched` (default `true`), `forbidSpaceAfterOpen` (default `false`), `forbidSpaceBeforeClose` (default `false`). |
| `whitespace` | Yes | Cleans extra spaces, tabs, and unwanted characters. Fields: `forbidMultipleSpaces`, `forbidTrailingSpaces`, `forbidTabs`, `forbidChars` (single-character list), `replaceChars` (array of `{ from, to, message }`). |
| `scriptPunctuation` | Yes | Replaces ASCII punctuation with script-native forms in non-Latin text. Fields: `replacements` (array of `{ ascii, replacement, message }`, required), `scripts` (optional list: `arabic`, `hebrew`, `devanagari`, `cjk`, `hangul`, `thai`, `cyrillic`, `greek`, `anyNonLatin`). |

### 3. Readability

| `kind` | Auto-fix | Purpose & key fields |
| --- | --- | --- |
| `paragraphMetrics` | Warn-only | Flags overly dense or noisy writing. Fields: `maxSentenceWords`, `maxParagraphWords`, `maxParagraphSentences`, `maxConsecutiveAllCapsWords`, `maxExclamationMarks`. |

### 4. Fonts, Inline Emphasis & Paragraph Layout

| `kind` | Auto-fix | Purpose & key fields |
| --- | --- | --- |
| `zoneTypography` | Yes | Enforces font family, style, size, and color inside target zones. Fields: `zones` (shorthand merged with `scope.zones`), `allowedFontFamilies` (first is used for auto-fix), `forbidFontFamilies`, `requiredStyle` (`"regular"`, `"bold"`, `"italic"`, `"boldItalic"`), `requireBold`, `requireItalic`, `requireUnderline`, `requireAllCaps`, `requireSmallCaps`, `allowInlineEmphasis` (default `false` — set `true` on body text so short bold/italic phrases covering less than half of a paragraph stay allowed), `fontSizePt` (numeric range), `allowedColorsHex` (`#RRGGBB`, first is used for auto-fix). |
| `runFormat` | Yes | Checks formatting of specific matched words/phrases (such as scientific names or trademarks). Fields: `pattern` (required), `isRegex` (default `true`), `caseInsensitive` (default `false`), `requireItalic`, `requireBold`, `requireUnderline`, `requireSuperscript`, `requireSubscript`, `allowedFontFamilies`, `fontSizePt`. |
| `paragraphFormat` | Yes | Checks alignment, line spacing, indents, spacing before/after, blank-line separators, and outer quotes. Fields: `allowedAlignments` (`left`, `center`, `right`, `justify`), `lineSpacing` (`multiple`, `exact`, `atLeast`, `tolerance`), `indentLeft`, `indentRight`, `indentFirstLine`, `indentHanging`, `spaceBefore`, `spaceAfter` (length ranges), `requireBlankLineBetweenEntries`, `forbidOuterQuotes`, `requireOuterQuotes`. |

```json
"matcher": {
  "kind": "zoneTypography",
  "zones": ["body"],
  "allowedFontFamilies": ["Inter", "Arial"],
  "requiredStyle": "regular",
  "allowInlineEmphasis": true,
  "fontSizePt": { "exact": 10.5 }
}
```

### 5. Page Setup, Section Limits, Structure & Cross-Checks

| `kind` | Auto-fix | Purpose & key fields |
| --- | --- | --- |
| `pageSetup` | Yes (skipped if Track Changes is on) | Checks paper size (`"A4"`, `"Letter"`, or `{ width, height, tolerance }`), `margins` (`top`, `bottom`, `left`, `right`, `mirrorMargins`, `tolerance`), and `pageNumbering` (`requiredFromZone`, `suppressedBeforeZone`, `location`: `"header"`/`"footer"`, `alignment`, `format`: `"decimal"`/`"lowerRoman"`). |
| `zoneMetrics` | Warn-only | Checks section length and forbidden content inside a custom or built-in zone. Fields: `zone` (required), `minParagraphs`, `maxParagraphs`, `minWords`, `maxWords`, `forbidElements` (`citation`, `table`, `image`, `equation`, `list`), `requireFollowedByZone`. |
| `documentStructure` | Partial (heading cleanup) | Checks required/ordered zones (`requiredZones`: `{ zone, required, ordered }`), heading numbering (`headingNumbering`: `progressiveDecimal`, `forbidTrailingDot`, `forbidSkippedLevels`, `maxDepth`, `unnumberedZones`), and `forbidTrailingPunctuationOnHeadings` (single characters like `["."]`). |
| `crossReference` | Partial (`consistentEmphasisInZone`) | Cross-checks across the whole document. Fields: `mode` (required): `"citationToBibliography"`, `"acronymFirstUse"`, or `"consistentEmphasisInZone"`. Optional: `zone`, `bibliographyZone`, `citationRegex`, `entryKeyRegex`, `includeOoxmlAndZoteroCitations` (default `true`), `allowlist`, `emphasisKinds` (`bold`, `italic`, `underline`). |

```json
"matcher": {
  "kind": "pageSetup",
  "paper": "A4",
  "margins": { "top": "2 cm", "bottom": "2 cm", "left": "2 cm", "right": "2 cm" }
}
```

---

## Automatic Fixes & Undo

- Right-click any blue underline on the page and choose **Correct <Rule> rule** to inspect the change before applying it, or pick **Don't check this** to ignore that single occurrence for the session.
- In **Compliance -> Overview**, **Correct All Safe** applies all unambiguous fixes in a safe order (page setup -> paragraph formatting -> inline formatting -> combined edits -> text replacements from the end of each paragraph backward so positions never shift).
- Every fix runs as a single undoable step (**Ctrl+Z**).
- Page-setup auto-fixes are intentionally blocked while **Track Changes** is turned on so page geometry is not altered unexpectedly during review.

---

## Bundled Language & Academic Packs

Rocx includes **18 language packs** (`en-US`, `en-GB`, `de-DE`, `fr-FR`, `es-ES`, `it-IT`, `pt-BR`, `nl-NL`, `pl-PL`, `ru-RU`, `tr-TR`, `id-ID`, `ar`, `he`, `hi`, `ja`, `ko`, `zh-CN`) plus **8 opt-in academic packs** (`enabledByDefault: false`):

| Pack ID | Language | Standard |
| --- | --- | --- |
| `abnt.academic-2023` | `pt-BR` | ABNT NBR 14724, NBR 10520:2023, NBR 6023, NBR 6028:2021 |
| `abnt.article-2023` | `pt-BR` | ABNT scientific article (extends `abnt.academic-2023`, 100–250 word abstract) |
| `apa.7th` | `en-US` | APA 7th Edition |
| `mla.9th` | `en-US` | MLA 9th Edition |
| `din.academic` | `de-DE` | DIN 5008 / DIN ISO 690 academic conventions |
| `nf.academic` | `fr-FR` | French academic / NF Z 44-005 conventions |
| `gost.732` | `ru-RU` | GOST 7.32 / 7.0.100 |
| `gbt.7714` | `zh-CN` | GB/T 7714-2015 |

See [`docs/examples/abnt-university-override.json`](examples/abnt-university-override.json) for an example of extending `abnt.academic-2023`.

---

## Desktop, Command-Line, Limits & Enterprise Management

- **Desktop (`Tools -> Proofing -> Compliance -> Settings`):** toggle the 5 domains (`Writing`, `Orthography`, `Typography`, `Layout`, `Structure`), turn packs (including opt-in academic packs) and individual rules on or off, export starter JSON with **Export JSON…**, install custom packs with **Import rule pack…**, open `<profile>/compliance/` with **Open Compliance Folder**, or delete user packs with **Remove selected pack**.
- **Command line (`rocx-cli compliance`):**
  - `rocx-cli compliance list [--json]`
  - `rocx-cli compliance export <pack-id> [--out <file>] [--json]`
  - `rocx-cli compliance validate <pack.json> [--sample-text <text>] [--sample-lang <tag>] [--json]`
  - `rocx-cli compliance check [<file> | --connect <host:port>] [--pack <path>]... [--enable-pack <id>]... [--domain <domain>] [--json]`
- **Resource limits:** Up to `512 KiB` per pack file, `256` rules, `32` custom zones, `64` user packs, `64` managed packs, `2,000` glossary/capitalization terms, `96` patterns (`1,024` bytes each), `16` `excludePatterns` per rule, and `50,000` paragraphs / `5,000` findings per document audit. See [`docs/document-limits.md`](document-limits.md) for the full table.
- **Enterprise IT policy:** Organizations can deploy read-only managed packs, lock them against user toggles (`lock_managed_compliance`), and block user pack install/removal (`block_user_compliance_packs`). Pack install/remove audit entries record only pack `id` and `language` metadata (never document content). For Android 13+ tablets, see [`docs/android-mdm.md`](android-mdm.md).
