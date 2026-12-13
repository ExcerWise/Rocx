//! Hard resource caps for Markdown, ODT, HWPX, PDF, TXT, RTF, HTML, and EPUB codecs.
//!
//! Every value is a fixed upper bound applied at the import/export trust boundary. File-supplied
//! numbers never raise these caps.

/// Maximum Markdown source size accepted on import (`64 MiB`).
pub const MAX_MARKDOWN_BYTES: usize = 64 * 1024 * 1024;
/// Maximum Plain Text (`.txt`) source or export size (`64 MiB`).
pub const MAX_TXT_BYTES: usize = 64 * 1024 * 1024;
/// Maximum Rich Text Format (`.rtf`) source or export size (`64 MiB`).
pub const MAX_RTF_BYTES: usize = 64 * 1024 * 1024;
/// Maximum RTF group nesting depth (`64`).
pub const MAX_RTF_NESTING_DEPTH: usize = 64;
/// Maximum RTF destination or table entries processed in one document (`32_768`).
pub const MAX_RTF_DESTINATIONS: usize = 32_768;
/// Maximum HTML source or export size (`64 MiB`).
pub const MAX_HTML_BYTES: usize = 64 * 1024 * 1024;
/// Maximum DOM nodes processed in one HTML document (`200_000`).
pub const MAX_HTML_NODES: usize = 200_000;
/// Maximum EPUB archive or uncompressed package size (`128 MiB`).
pub const MAX_EPUB_BYTES: usize = 128 * 1024 * 1024;
/// Maximum spine chapters processed in one EPUB document (`512`).
pub const MAX_EPUB_CHAPTERS: usize = 512;
/// Maximum PDF file size accepted on import (`128 MiB`).
pub const MAX_PDF_BYTES: usize = 128 * 1024 * 1024;
/// Maximum number of pages processed in one PDF (`2_000`).
pub const MAX_PDF_PAGES: usize = 2_000;
/// Maximum glyphs processed on one PDF page (`200_000`).
pub const MAX_PDF_GLYPHS_PER_PAGE: usize = 200_000;
/// Maximum vector paths processed on one PDF page (`250_000`).
pub const MAX_PDF_PATHS_PER_PAGE: usize = 250_000;
/// Maximum images processed in one PDF (`1_024`).
pub const MAX_PDF_IMAGES: usize = 1_024;
/// Maximum nesting depth of PDF form XObjects (`16`).
pub const MAX_PDF_FORM_DEPTH: usize = 16;
/// Maximum extracted text size from one PDF (`64 MiB`).
pub const MAX_PDF_TEXT_BYTES: usize = 64 * 1024 * 1024;
/// Maximum glyph outline extraction retries per font (`8`).
pub const MAX_FONT_OUTLINE_RETRIES: usize = 8;
/// Maximum decoded images held in the PDF export image cache (`512`).
pub const MAX_PDF_CACHED_IMAGES: usize = 512;
/// Maximum PDF outline (bookmark) nesting depth (`16`).
pub const MAX_PDF_OUTLINE_DEPTH: usize = 16;
/// Maximum stroke width written to an exported PDF, in points (`10_000.0`).
pub const MAX_PDF_EXPORT_STROKE_WIDTH_PT: f64 = 10_000.0;
/// Maximum PDF graphics-state save (`q`) nesting depth (`256`).
pub const MAX_PDF_STATE_DEPTH: usize = 256;
/// Maximum total grid cells (`rows * cols`) permitted when reconstructing one PDF table (`4_096`).
pub const MAX_PDF_TABLE_GRID: usize = 4_096;
/// Maximum OpenDocument Text (`.odt`) archive or uncompressed package size (`128 MiB`).
pub const MAX_ODT_BYTES: usize = 128 * 1024 * 1024;
/// Maximum style definitions parsed from one ODT package (`4_096`).
pub const MAX_ODT_STYLES: usize = 4_096;
/// Maximum embedded images processed in one ODT package (`1_024`).
pub const MAX_ODT_IMAGES: usize = 1_024;
/// Maximum columns permitted in one ODT table (`63`).
pub const MAX_ODT_TABLE_COLS: usize = 63;
/// Maximum rows permitted in one ODT table (`10_000`).
pub const MAX_ODT_TABLE_ROWS: usize = 10_000;
/// Maximum single `table:number-*-repeated` expansion permitted in ODT (`1_024`).
pub const MAX_ODT_REPEAT_COUNT: usize = 1_024;
/// Maximum `<text:s text:c="N"/>` space expansion permitted in ODT (`4_096`).
pub const MAX_ODT_SPACE_COUNT: usize = 4_096;
/// Maximum XML/structural nesting depth permitted during ODT translation (`32`).
pub const MAX_ODT_NESTING_DEPTH: usize = 32;
/// Maximum Flat OpenDocument Text (`.fodt`) source or export size (`128 MiB`).
pub const MAX_FODT_BYTES: usize = 128 * 1024 * 1024;
/// Maximum binary Word (`.doc`) source size (`128 MiB`).
pub const MAX_DOC_BYTES: usize = 128 * 1024 * 1024;
/// Maximum CFB sectors processed in one binary `.doc` container (`262_144`).
pub const MAX_DOC_SECTORS: usize = 262_144;
/// Maximum CFB directory entries scanned in one binary `.doc` container (`32_768`).
pub const MAX_DOC_DIR_ENTRIES: usize = 32_768;
/// Maximum piece-table entries processed in one binary `.doc` document (`200_000`).
pub const MAX_DOC_PIECES: usize = 200_000;
/// Maximum stylesheet entries processed in one binary `.doc` document (`4_096`).
pub const MAX_DOC_STYLES: usize = 4_096;
/// Maximum embedded images extracted from one binary `.doc` document (`1_024`).
pub const MAX_DOC_IMAGES: usize = 1_024;
/// Maximum columns permitted in one binary `.doc` table (`63`).
pub const MAX_DOC_TABLE_COLS: usize = 63;
/// Maximum rows permitted in one binary `.doc` table (`10_000`).
pub const MAX_DOC_TABLE_ROWS: usize = 10_000;
/// Maximum WordPerfect (`.wpd`) source size (`64 MiB`).
pub const MAX_WPD_BYTES: usize = 64 * 1024 * 1024;
/// Maximum prefix packets processed in one WordPerfect document (`16_384`).
pub const MAX_WPD_PACKETS: usize = 16_384;
/// Maximum nested packet/subdocument depth in WordPerfect (`64`).
pub const MAX_WPD_DEPTH: usize = 64;
/// Maximum columns permitted in one WordPerfect table (`63`).
pub const MAX_WPD_TABLE_COLS: usize = 63;
/// Maximum rows permitted in one WordPerfect table (`10_000`).
pub const MAX_WPD_TABLE_ROWS: usize = 10_000;
/// Maximum Hancom HWPX (`.hwpx`) archive or uncompressed package size (`128 MiB`).
pub const MAX_HWPX_BYTES: usize = 128 * 1024 * 1024;
/// Maximum section XML parts processed in one HWPX document (`256`).
pub const MAX_HWPX_SECTIONS: usize = 256;
/// Maximum style/character/paragraph property definitions parsed from one HWPX package (`4_096`).
pub const MAX_HWPX_STYLES: usize = 4_096;
/// Maximum embedded images processed in one HWPX package (`1_024`).
pub const MAX_HWPX_IMAGES: usize = 1_024;
/// Maximum columns permitted in one HWPX table (`63`).
pub const MAX_HWPX_TABLE_COLS: usize = 63;
/// Maximum rows permitted in one HWPX table (`10_000`).
pub const MAX_HWPX_TABLE_ROWS: usize = 10_000;
/// Maximum XML/structural nesting depth permitted during HWPX translation (`32`).
pub const MAX_HWPX_NESTING_DEPTH: usize = 32;
