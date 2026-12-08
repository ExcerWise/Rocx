//! Resource and security caps enforced across Layer 4 command, clipboard, search, and control layers.

/// Maximum total byte payload accepted by clipboard export/import codecs (`16 MiB`).
pub const MAX_CLIPBOARD_BYTES: usize = 16 * 1024 * 1024;
/// Maximum HTML element nesting depth accepted when parsing clipboard HTML (`64`).
pub const MAX_CLIPBOARD_HTML_DEPTH: usize = 64;
/// Maximum HTML/OOXML nodes accepted in a single clipboard paste (`50_000`).
pub const MAX_CLIPBOARD_NODES: usize = 50_000;
/// Maximum decoded or encoded raster image payload size on the clipboard (`16 MiB`).
pub const MAX_CLIPBOARD_IMAGE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum number of matches retained by a single `find_all` query (`10_000`).
pub const MAX_FIND_MATCHES: usize = 10_000;
/// Maximum UTF-8 byte length of a find/replace search pattern (`8 KiB`).
pub const MAX_FIND_PATTERN_BYTES: usize = 8_192;
/// Maximum concurrent loopback control connections accepted (`16`).
pub const MAX_CONTROL_CONNECTIONS: usize = 16;
/// Maximum number of mutating `request_id` values retained for replay protection (`1_024`).
pub const MAX_SEEN_REQUEST_IDS: usize = 1_024;
/// Maximum UTF-8 byte length permitted for a control `request_id` token (`128`).
pub const MAX_REQUEST_ID_BYTES: usize = 128;
/// Default bounded channel capacity for [`crate::host::QueuedDocumentHost`] (`64`).
pub const DEFAULT_HOST_QUEUE_CAPACITY: usize = 64;
/// Maximum bounded channel capacity permitted for [`crate::host::QueuedDocumentHost`] (`1_024`).
pub const MAX_HOST_QUEUE_CAPACITY: usize = 1_024;
/// Maximum queued host requests drained per main-thread tick (`64`).
pub const MAX_DRAIN_PER_TICK: usize = 64;
/// Maximum JSON nesting depth accepted in command parameters (`32`).
pub const MAX_COMMAND_PARAMS_DEPTH: usize = 32;
/// Minimum viewport zoom factor (`20%`).
pub const MIN_ZOOM: f64 = 0.20;
/// Maximum viewport zoom factor (`600%`).
pub const MAX_ZOOM: f64 = 6.0;
/// Default viewport zoom factor (`100%`).
pub const DEFAULT_ZOOM: f64 = 1.0;
/// Default Unicode scalar character cap returned by `doc.getText` (`65_536`).
pub const DEFAULT_QUERY_TEXT_CHARS: usize = 65_536;
/// Hard Unicode scalar character cap enforced by `doc.getText` (`262_144`).
pub const MAX_QUERY_TEXT_CHARS: usize = 262_144;
/// Default page size returned by `doc.getParagraphs` (`50`).
pub const DEFAULT_QUERY_PARAGRAPHS: usize = 50;
/// Hard maximum page size enforced by `doc.getParagraphs` (`200`).
pub const MAX_QUERY_PARAGRAPHS: usize = 200;
/// Default page size returned by `doc.getTables` (`20`).
pub const DEFAULT_QUERY_TABLES: usize = 20;
/// Hard maximum page size enforced by `doc.getTables` (`50`).
pub const MAX_QUERY_TABLES: usize = 50;
/// Default per-table cell cap returned by `doc.getTables` (`500`).
pub const DEFAULT_QUERY_TABLE_CELLS: usize = 500;
/// Hard per-table cell cap enforced by `doc.getTables` (`2_000`).
pub const MAX_QUERY_TABLE_CELLS: usize = 2_000;
/// Default entry cap returned by `doc.getOutline` (`200`).
pub const DEFAULT_QUERY_OUTLINE_ENTRIES: usize = 200;
/// Hard entry cap enforced by `doc.getOutline` (`500`).
pub const MAX_QUERY_OUTLINE_ENTRIES: usize = 500;
/// Hard Unicode scalar cap for `selectedText` returned by `doc.getSelection` (`65_536`).
pub const MAX_SELECTED_TEXT_CHARS: usize = 65_536;
/// Hard serialized JSON response byte cap enforced across `doc.*` query commands (`512 KiB`),
/// leaving ample headroom below the `1 MiB` loopback control line frame limit.
pub const MAX_QUERY_RESPONSE_BYTES: usize = 524_288;
/// Maximum number of redaction marks retained per session (`2_048`).
pub const MAX_REDACTION_MARKS: usize = 2_048;
