# Document Size & Resource Limits

Rocx enforces deterministic size, structural, and sandbox limits to protect memory, keep layout responsive, and guard against malformed or adversarial files. Limits apply per opened or converted document across desktop, Android 13+ tablets, `rocx-cli`, and `rocx-api`.

## OOXML Package & Structure (`.docx` / `.dotx`)

| Scope | Limit | Constant / Field |
| --- | --- | --- |
| Uncompressed package size | `512 MiB` | `ResourceLimits::max_package_bytes` |
| Single OPC part size | `256 MiB` | `ResourceLimits::max_part_bytes` |
| ZIP entries per package | `10,000` | `ResourceLimits::max_package_entries` |
| Modeled XML parts per package | `4,096` | `MAX_XML_PARTS` |
| XML nodes per part / package | `2,000,000` (`Standard` default) / `5,000,000` (`Elevated`) | `ResourceLimits::DEFAULT` / `ResourceLimits::ELEVATED` (`max_xml_nodes`) |
| XML element nesting depth | `256` levels | `ResourceLimits::max_xml_depth` |
| Total document text | `50,000,000` chars | `ResourceLimits::max_text_chars` |
| ZIP inflation ratio guard | `100:1` above `64 KiB` | `max_inflate_ratio` / `inflate_ratio_floor_bytes` |
| Embedded packages | `32` packages, `4` nesting levels | `max_embedded_packages` / `max_embedded_depth` |
| Master Document aggregate size | `64 MiB` (in-memory `Expand` / `Compile Book`) | `MAX_MASTER_AGGREGATE_BYTES` |
| Master Document subdocuments | `64` chapters | `MAX_MASTER_SUBDOCS` |
| Master Document target path | `1,024` UTF-8 bytes | `MAX_SUBDOC_TARGET_LEN` |
| Master Document nesting depth | `1` level (no nested subdocuments) | `verify_no_nested_subdoc_cycle` |

## Format-Specific Import Limits

| Format | Max Input Size | Additional Structural Limits |
| --- | --- | --- |
| `.doc` (Word 97–2003 / 6.0–95) | `128 MiB` | Up to `1,024` embedded images (encrypted files rejected) |
| `.odt` (OpenDocument Text) | `128 MiB` | Up to `1,024` images, `32` nesting levels |
| `.fodt` (Flat OpenDocument) | `128 MiB` | Shares OOXML package/node caps on import |
| `.epub` (EPUB 3) | `128 MiB` | Shares ZIP inflation and XML depth caps |
| `.pdf` (PDF import) | `128 MiB` | `64 MiB` extracted text, `1,024` images, `512` cached images, `16` form/outline depth, `256` graphics state depth |
| `.rtf` (Rich Text Format) | `64 MiB` | `64` group nesting levels, shared `2,000,000` node cap |
| `.html` / `.htm` | `64 MiB` | `200,000` DOM nodes |
| `.md` / `.markdown` (GFM) | `64 MiB` | `200,000` elements, `50,000` list items, `100,000` table cells |
| `.txt` (Plain Text) | `64 MiB` | Line budget capped at `500,000` (`max_xml_nodes / 4`) |
| `.wpd` / `.wp` (WordPerfect) | `64 MiB` | `64` nesting levels |

## Embedded Media, Fonts & Objects

| Asset Type | Limit | Notes |
| --- | --- | --- |
| Raster image (`.png`, `.jpg`, `.gif`, `.bmp`, `.webp`, `.jxl`) | `64 MiB` encoded, `16,384 × 16,384 px`, `16,777,216` total pixels | Decoded allocation capped at `64 MiB` RGBA8 per image |
| Embedded SVG | `8 MiB`, `50,000` XML nodes | External URI references stripped offline |
| Pre-decoded media display cache (per open) | `384 MiB` aggregate | Assets beyond the display cache cap emit a `Loss` warning, remain validated, probed for layout dimensions, and preserved losslessly in `.docx` |
| Embedded font (`.ttf`, `.otf`, `.odttf`) | `32 MiB` per font part |Validated offline inside the sandbox worker |
| Embedded OLE / Office object | `16 MiB` per object | Executable extensions and binaries stripped automatically |

## Layout, Editing, Versioning & Automation

| Feature | Limit |
| --- | --- |
| Nested tables | `8` levels |
| Header / footer parts | `1,024` |
| Style inheritance chain | `32` levels |
| Field expansion depth | `16` levels |
| Table formula nesting / AST | `16` levels / `256` nodes |
| OMML equations / LaTeX input | `64` depth & `16,384` nodes (OMML); `32` depth & `1,024` nodes (LaTeX) |
| Linked / nested shape text boxes | `4` levels |
| SmartArt diagrams | `64` nodes / `6` depth levels |
| Clipboard paste | `16 MiB` payload or image, `50,000` nodes, `64` HTML depth |
| Comments | `64 KiB` per comment, `32` reply thread levels |
| Local Version History | `128 MiB` per snapshot, `2 GiB` total profile cap |
| AutoRecover | `256 MiB` per snapshot, `2 GiB` total profile cap |
| CLI / Automation scripts & IPC | `1 MiB` JSON script or control line, `512 KiB` query response, `1,000` retained warnings |

## Master Document Word-Parity & Security Boundaries

Rocx implements Microsoft Word-parity Master Document workflows while enforcing strict offline, sandboxed security boundaries:

### OOXML Conformance & Live Editing Workflow

1. **ECMA-376 `<w:subDoc>` conformance & legacy compatibility:** Authored and collapsed master documents store paragraph-wrapped `<w:p><w:subDoc r:id="..."/></w:p>` links backed by `External` `REL_TYPE_SUBDOCUMENT` relationships in `word/_rels/document.xml.rels`. Legacy bare `<w:subDoc r:id="..."/>` elements directly inside `<w:body>` are also read and collapsed cleanly.
2. **Live `Expand` / `Collapse` & non-destructive save:** `Expand` (`master.expandSubDocuments`) merges linked chapters in-place into the active editor session with unified pagination, Table of Contents, dynamic fields (`PAGE`, `NUMPAGES`, `REF`, `STYLEREF`), Find & Replace, and PDF / Markdown export. Cross-boundary paragraph joins or block moves across subdocuments are prevented. Saving (`file.save` / `Save As` `.docx`/`.dotx`) or `Collapse` (`master.collapseSubDocuments`) atomically writes dirty unlocked chapters back to their `.docx` files on disk while keeping `<w:subDoc r:id="..."/>` links intact inside the master `.docx`.
3. **Per-subdocument `Lock` / `Unlock` & OS read-only enforcement:** `Lock` / `Unlock` (`master.setSubDocumentLock`) blocks in-place edits on finalized chapters, optionally synchronizes OS read-only file permissions (`syncFileReadOnly`), and automatically locks chapters that are OS read-only or protected in their source `.docx`.
4. **Authoring & assembly actions:**
   - `Create` (`master.createSubDocument`): extracts selected body blocks or the current heading subtree into a new `.docx` subdocument inheriting the master's styles and theme.
   - `Insert` (`master.insertSubDocument`): attaches an existing `.docx` subdocument at the current cursor/selection (`atSelection`) or after a specified block (`insertAfterBlockId`).
   - `Unlink` (`master.unlinkSubDocument`): merges a linked subdocument permanently inline into the master document (with optional next-page section breaks).
   - `Merge` (`master.mergeSubDocuments`): combines two or more contiguous subdocuments into the first chapter `.docx` and removes redundant links.
   - `Split` (`master.splitSubDocument`): splits an expanded, unlocked subdocument at an interior heading or block into two chapter `.docx` files.
   - `Compile Book` (`master.compileBook`): assembles a standalone unified `.docx` book across all chapters while remapping conflicting styles, numbering, bookmarks, notes, comments, charts, and diagrams.
   - `Convert to Master Document` (`master.convertToMaster`): non-destructively partitions an existing monolithic document into a new Master Document and prefixed, headline-derived subdocument `.docx` files within per-package `ResourceLimits::DEFAULT` bounds while preserving tracked changes, revision settings, `word/people.xml`, and threaded comments.

### Intentional Security Boundaries (vs. Legacy Word)

1. **No auto-fetch on passive open:** Opening a master `.docx` inspects `<w:subDoc>` relationships in memory without reading external files or network locations until the user explicitly triggers `Expand`, `Compile Book`, or opens a chapter.
2. **`PathSandbox` confinement:** Every read and write to a linked chapter `.docx` is validated against the active `PathSandbox` roots; directory escapes, symlink escapes, and reserved DOS device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`) are rejected.
3. **Local URI resolution only (no remote UNC/network targets):** Resolves relative paths, `%XX` percent-encoded filenames (such as `%20`), and local `file:///` (`localhost`) URIs; remote UNC shares (`\\server\share`), non-local hosts, and HTTP/HTTPS/SMB or other network URI schemes are rejected.
4. **Scale & depth-1 recursion limits:** Bounded to `MAX_MASTER_SUBDOCS` (`64` chapters), `MAX_MASTER_AGGREGATE_BYTES` (`64 MiB` aggregate expanded payload for in-memory `Expand` / `Compile Book`), `MAX_SUBDOC_TARGET_LEN` (`1,024` UTF-8 bytes per target), and a strict depth-1 recursion limit (nested subdocuments and cyclic self/ancestor references are rejected). Converting a larger document (`Tools -> Convert to Master Document…`) splits oversized source files into smaller subdocuments that each fit within per-package `ResourceLimits::DEFAULT` bounds.

## Mail Merge Datasources & Security Boundaries

- Supported local sources: RFC 4180 CSV/TSV/TXT, JSON (array of flat objects or single flat object), and Excel `.xlsx` workbooks (parsed in pure Rust with worksheet selection, bounded XML depth/nodes, and ZIP inflation-ratio guards).
- Bounds: up to `50,000` rows, `256` columns, `32 KiB` per cell, and `32 MiB` source payload (`ResourceLimits`).
- ODBC support is guarded by the opt-in `odbc` Cargo feature (`--features odbc`, disabled by default), read-only `SELECT`-only query validation (`<= 4,096` bytes, rejecting DDL/DML and comments), and `SessionPolicy::block_external_network`. Stored `<w:mailMerge>` metadata in opened `.docx` files never triggers automatic database connections.

## Zotero Reference Manager Limits

Direct Zotero integration supports both the Zotero 7/8 Local Desktop HTTP API (`http://127.0.0.1:23119/api/...`) and Zotero Web API v3 (`https://api.zotero.org/...`) while enforcing strict bounds, offline document-cache fallback, and sandbox isolation (`rocx-sandbox-worker` never links `rocx-zotero` or `ureq`).

| Scope | Limit | Constant |
| --- | --- | --- |
| `ADDIN ZOTERO_*` field JSON payload | `256 KiB` | `MAX_ZOTERO_FIELD_JSON_BYTES` |
| Citations per document | `5,000` | `MAX_ZOTERO_CITATIONS_PER_DOC` |
| Items per citation cluster | `64` | `MAX_ZOTERO_ITEMS_PER_CLUSTER` |
| `.csl` style or locale XML file | `1 MiB` | `MAX_ZOTERO_CSL_BYTES` |
| Local or Web API HTTP response body | `8 MiB` | `MAX_ZOTERO_RESPONSE_BYTES` |
| `ZOTERO_PREF_<N>` property chunk | `255` UTF-16 code units | `MAX_ZOTERO_PREF_CHUNK_CHARS` |
| Reassembled `ZOTERO_PREF_*` XML data | `64 KiB` | `MAX_ZOTERO_PREF_XML_BYTES` |
| Configured endpoint URL | `512` UTF-8 bytes | `MAX_ZOTERO_ENDPOINT_BYTES` |
| HTTP request timeout | `500–30,000 ms` (default `5,000 ms`) | `ZOTERO_MIN_TIMEOUT_MS` / `ZOTERO_MAX_TIMEOUT_MS` / `ZOTERO_DEFAULT_TIMEOUT_MS` |

- API keys are stored only in owner-only `<profile>/zotero.key` on desktop (`0600` on Unix) or Android Keystore (`AES-256-GCM`) on Android 13+ tablets, or supplied via `ROCX_ZOTERO_API_KEY` for `rocx-cli`. Keys are never written to `settings.json`, `.workspace`, `.docx`, `.odt`, session snapshots, or audit logs.
- `SessionPolicy::block_external_network` blocks Zotero Web API v3 traffic and non-loopback local endpoints (`BlockedByPolicy`), while embedded `itemData` refreshes remain available offline.

## Compliance Rule Packs & Auditing

Compliance packs (v1/v2 JSON) and document-level auditing enforce strict bounded linear-time execution and memory limits across desktop, CLI, and Android:

| Scope | Limit | Constant |
| --- | --- | --- |
| Single compliance pack JSON payload | `512 KiB` | `MAX_COMPLIANCE_PACK_BYTES` |
| Rules per compliance pack | `256` | `MAX_COMPLIANCE_RULES_PER_PACK` |
| Installed user compliance packs | `64` | `MAX_INSTALLED_COMPLIANCE_PACKS` |
| Read-only IT-managed compliance packs | `64` | `MAX_MANAGED_COMPLIANCE_PACKS` |
| Custom declarative zones per pack | `32` | `MAX_COMPLIANCE_ZONES_PER_PACK` |
| Aggregate `terminology` + `capitalization` terms per pack | `2,000` | `MAX_COMPLIANCE_TERMS_PER_PACK` |
| Regex pattern UTF-8 byte length | `1,024` bytes | `MAX_COMPLIANCE_REGEX_PATTERN_BYTES` |
| Compiled regular expressions per pack | `96` | `MAX_COMPLIANCE_REGEX_PER_PACK` |
| Compiled regex NFA / DFA size | `256 KiB` each | `MAX_COMPLIANCE_REGEX_COMPILE_BYTES` / `MAX_COMPLIANCE_REGEX_DFA_BYTES` |
| Matches per rule per paragraph | `128` | `MAX_COMPLIANCE_MATCHES_PER_RULE_PARAGRAPH` |
| `excludePatterns` entries per rule | `16` | `MAX_COMPLIANCE_EXCLUDE_PATTERNS_PER_RULE` |
| Paragraphs scanned in document-level audit | `50,000` | `MAX_DOCUMENT_COMPLIANCE_PARAGRAPHS` |
| Total diagnostics returned by document-level audit | `5,000` | `MAX_DOCUMENT_COMPLIANCE_ISSUES` |
| Session-ignored compliance occurrences | `4,096` | `MAX_IGNORED_COMPLIANCE_OCCURRENCES` |
| Disabled / enabled compliance rule IDs | `512` each | `MAX_DISABLED_COMPLIANCE_RULES` / `MAX_ENABLED_COMPLIANCE_RULES` |
| Disabled / enabled compliance pack IDs | `128` each | `MAX_DISABLED_COMPLIANCE_PACKS` / `MAX_ENABLED_COMPLIANCE_PACKS` |

- Regexes execute via a linear-time finite automaton with zero backtracking.
- Android MDM URI staging caps incoming downloads at `1 MiB` before the `512 KiB` compile-time check.

## Sandboxed Loader Resource Tiers

All untrusted files are parsed inside an isolated `rocx-sandbox-worker` process before loading into memory:

| Mode / Tier | Wall & CPU Timeout | Worker Memory Cap | Max XML Nodes | Max IPC Request / Response | How to Select |
| --- | --- | --- | --- | --- | --- |
| `Standard` (default) | `15 s` | `1 GiB` | `2,000,000` (`ResourceLimits::DEFAULT`) | `256 MiB` / `512 MiB` | Default on desktop and `rocx-cli` |
| `Elevated` | `60 s` | `2 GiB` | `5,000,000` (`ResourceLimits::ELEVATED`) | `512 MiB` / `1 GiB` | User-confirmed desktop retry prompt or `--sandbox-tier elevated` |
| Safe recovery | Tier-dependent | Tier-dependent | Tier-dependent | Tier-dependent | Desktop recovery prompt or `--skip-embedded-media` (skips image/SVG/font decoding) |

### Android 13+ Tablet Resource & Sandbox Limits

On Android 13+ tablets and large screens (`smallestScreenWidthDp >= 600`, ChromeOS, Samsung DeX, and foldables), untrusted files are decoded inside `dev.rocx.sandbox.IsolatedSandboxService` (`android:isolatedProcess="true"`) over bounded `RXSB` v1 pipe / `SharedMemory` IPC (`IIsolatedSandbox`), while page rasterization uses a bounded `AndroidBitmap` LRU tile cache:

| Policy / Subsystem | Limit / Budget | Constant / Implementation | Notes |
| --- | --- | --- | --- |
| `SandboxPolicy::tablet_standard()` | `384 MiB` RAM, `15 s` wall &amp; CPU timeout, `96 MiB` IPC request / `192 MiB` IPC response, `16` open files | `rocx_sandbox::SandboxPolicy::tablet_standard` | Default isolated import budget for Android tablets |
| `SandboxPolicy::tablet_elevated()` | `768 MiB` RAM, `45 s` wall &amp; CPU timeout, `192 MiB` IPC request / `384 MiB` IPC response, `16` open files | `rocx_sandbox::SandboxPolicy::tablet_elevated` | User-confirmed retry tier for large or complex documents |
| `AndroidBitmap` LRU tile cache | `64 MiB` (`512 × 512 px` `ARGB_8888` tiles) | `TilePlanner::DEFAULT_CACHE_BUDGET_BYTES` / `TileManager` | Evicts least-recently-used page tiles once aggregate bitmap allocation reaches `64 MiB` |
| `onTrimMemory` cache eviction | Halves budget on `TRIM_MEMORY_RUNNING_MODERATE`, `RUNNING_LOW`, `BACKGROUND`, `MODERATE`; trims to `0 B` on `TRIM_MEMORY_UI_HIDDEN`, `RUNNING_CRITICAL`, `COMPLETE` | `TileManager::onTrimMemory` / `TilePlanner::targetBytesForTrimLevel` | Simultaneously trims the Kotlin `Bitmap` LRU cache and the native CPU tile cache via `trimTileCache` |
| `isolatedProcess` confinement | Zero storage/network permissions; `RXSB` v1 framed `ParcelFileDescriptor` pipe or `SharedMemory` (`> 1 MiB`) | `IsolatedSandboxService` (`android:isolatedProcess="true"`) | No filesystem, SAF URI, or outbound socket access from the parser worker process |

## Desktop Document Library

The library scans up to 64 configured roots in the background. Folder counts include supported documents in all accessible subfolders, including hidden cards. Search and collapse leave those totals unchanged. The scanner skips symbolic links, Windows directory junctions, dot-prefixed entries and temporary Office lock files.

Filename and File Contents searches start 500 ms after the last edit, including regular expressions. Clearing the search restores the unfiltered list immediately. If configured folders overlap, File Contents search counts and checks each document path once. A match can appear under each folder that includes it.

Removing a discovered subfolder excludes its subtree from that root only. Add it again to restore it. Rocx removes confirmed missing roots and recent files, including pinned files. A permission error or an unavailable drive leaves the entry in place.

Drag documents to a folder heading to move them, or hold Ctrl at drop to copy. Each window remembers up to 32 successful batches while open. Ctrl+Z in the library retries any conflicts left by the last undo. Rocx skips existing destinations and checks file metadata and a SHA-256 digest before undoing a transfer. Closing the window clears the history.

The library uses the same document extensions as **Open**, including `.docm`, `.dotm`, `.wp5` and `.wp6`. There is no fixed document count or folder depth cutoff. Path storage grows with the collection. Rocx builds cards for the visible rows, renders up to four previews concurrently and keeps up to 128 library previews in memory. A file can appear in the library even when its size or contents prevent preview generation or content search.

## Handling Very Large Documents

1. **Retry with `Elevated` tier:** When a large or image-heavy `.docx` exceeds the default `15 s` / `1 GiB` / `2,000,000`-node `Standard` (`ResourceLimits::DEFAULT`) sandbox budget, confirm the desktop retry prompt or run `rocx-cli --sandbox-tier elevated` to raise the budget to `60 s` / `2 GiB` / `5,000,000` XML nodes (`ResourceLimits::ELEVATED`).
2. **Open in Safe Recovery Mode:** If embedded media causes a timeout or allocation failure, use the Safe Recovery option or `--skip-embedded-media` to extract text and document structure cleanly.
3. **Split multi-chapter manuscripts:** Use `Tools -> Convert to Master Document…` (`References -> Convert to Master Document…`) or accept the large structured document prompt to non-destructively split oversized manuscripts into modular subdocuments within per-package `ResourceLimits::DEFAULT` limits (up to `64` chapters; `MAX_MASTER_AGGREGATE_BYTES` `64 MiB` applies when expanding all chapters in memory via `Expand` or `Compile Book`).
