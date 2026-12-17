//! Reading-order, column, paragraph, heading, and image reconstruction from extracted PDF primitives.

use std::collections::BTreeMap;

use rocx_contracts::{ImportWarning, ImportWarningKind};
use rocx_paint_ir::Rgba8;

use crate::pdf_import::collector::{ExtractedGlyphSpan, ExtractedPage};
use crate::pdf_import::tables::{
    BORDERLESS_ALIGN_TOL_PT, detect_ruled_tables, detect_whitespace_tables_in_lines,
};
use crate::{CancellationToken, IoError};

const MAX_XY_CUT_DEPTH: usize = 16;
const MIN_COLUMN_GUTTER_PT: f64 = 14.0;
const BASELINE_CLUSTER_RATIO: f64 = 0.35;
const WORD_SPACE_GAP_RATIO: f64 = 0.22;
const MAX_HEADING_CHARS: usize = 240;
const MAX_HEADING_LINES: usize = 3;

/// Styled inline text run inside a reconstructed paragraph.
#[derive(Debug, Clone, PartialEq)]
pub struct DocRun {
    /// UTF-8 run text.
    pub text: String,
    /// Normalized font family name.
    pub font_family: String,
    /// Font size in points.
    pub font_size_pt: f64,
    /// Bold flag.
    pub bold: bool,
    /// Italic flag.
    pub italic: bool,
    /// sRGB color.
    pub color: Rgba8,
}

/// Reconstructed logical paragraph block.
#[derive(Debug, Clone, PartialEq)]
pub struct DocParagraph {
    /// Word heading level (`1..=6`) when classified as a heading.
    pub heading_level: Option<u8>,
    /// Ordered inline runs.
    pub runs: Vec<DocRun>,
    /// Optional paragraph alignment (`"center"` or `"right"`).
    pub align: Option<&'static str>,
    /// Left indent in points relative to page margin.
    pub indent_left_pt: f64,
    /// Approximate spacing after paragraph in points.
    pub space_after_pt: f64,
}

/// Reconstructed embedded raster image block.
#[derive(Debug, Clone, PartialEq)]
pub struct DocImage {
    /// Placed width on page in points.
    pub width_pt: f64,
    /// Placed height on page in points.
    pub height_pt: f64,
    /// Decoded pixel width.
    pub width_px: u32,
    /// Decoded pixel height.
    pub height_px: u32,
    /// Encoded PNG bytes.
    pub png_bytes: Vec<u8>,
}

/// Vertical merge role of a reconstructed table cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocTableVMerge {
    /// First row of a vertical merge (`<w:vMerge w:val="restart"/>`).
    Restart,
    /// Continuation row of a vertical merge (`<w:vMerge/>`).
    Continue,
}

/// Reconstructed cell inside a [`DocTableRow`].
#[derive(Debug, Clone, PartialEq)]
pub struct DocTableCell {
    /// Horizontal span in grid columns (`>= 1`).
    pub col_span: usize,
    /// Vertical merge role when part of a vertical span.
    pub v_merge: Option<DocTableVMerge>,
    /// Ordered paragraphs inside the cell (empty for `Continue` cells).
    pub paragraphs: Vec<DocParagraph>,
}

/// Reconstructed row inside a [`DocTable`].
#[derive(Debug, Clone, PartialEq)]
pub struct DocTableRow {
    /// Ordered cells covering every grid column.
    pub cells: Vec<DocTableCell>,
}

/// Reconstructed line-ruled or whitespace-aligned table block.
#[derive(Debug, Clone, PartialEq)]
pub struct DocTable {
    /// `true` when reconstructed from intersecting PDF rules (`single` borders).
    pub ruled: bool,
    /// Dominant border color when `ruled` is `true`.
    pub border_color: Rgba8,
    /// Ordered column widths in page points.
    pub col_widths_pt: Vec<f64>,
    /// Ordered rows.
    pub rows: Vec<DocTableRow>,
}

/// Logical document block emitted by structural reconstruction.
#[derive(Debug, Clone, PartialEq)]
pub enum DocBlock {
    /// Text paragraph or heading.
    Paragraph(DocParagraph),
    /// Embedded raster image.
    Image(DocImage),
    /// Reconstructed table.
    Table(DocTable),
}

/// Reconstructed document model ready for OOXML packaging.
#[derive(Debug, Clone)]
pub struct StructuredDocument {
    /// First page width in points (fallback US Letter `612.0`).
    pub page_width_pt: f64,
    /// First page height in points (fallback US Letter `792.0`).
    pub page_height_pt: f64,
    /// Ordered blocks across all pages.
    pub blocks: Vec<DocBlock>,
    /// Non-fatal diagnostics (including no-OCR warnings on scanned/image-only pages).
    pub warnings: Vec<ImportWarning>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct IndexedSpan<'a> {
    pub(crate) orig_idx: usize,
    pub(crate) span: &'a ExtractedGlyphSpan,
}

#[derive(Debug, Clone)]
pub(crate) struct LineChunk {
    pub(crate) x0: f64,
    pub(crate) y0: f64,
    pub(crate) x1: f64,
    pub(crate) y1: f64,
    pub(crate) baseline_y: f64,
    pub(crate) dominant_font_size: f64,
    pub(crate) runs: Vec<DocRun>,
    pub(crate) orig_indices: Vec<usize>,
}

#[derive(Debug, Clone)]
pub(crate) struct BaselineLine {
    pub(crate) x0: f64,
    pub(crate) y0: f64,
    pub(crate) x1: f64,
    pub(crate) y1: f64,
    pub(crate) baseline_y: f64,
    pub(crate) dominant_font_size: f64,
    pub(crate) chunks: Vec<LineChunk>,
}

#[derive(Debug, Clone)]
struct RegionBox {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

#[derive(Debug, Clone)]
enum PageRegionKind {
    Lines(RegionLines),
    Table(DocTable),
}

#[derive(Debug, Clone)]
struct PageRegionOutput {
    bounds: RegionBox,
    kind: PageRegionKind,
}

#[derive(Debug, Clone)]
struct TextLine {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    baseline_y: f64,
    dominant_font_size: f64,
    first_word_width: f64,
    all_bold: bool,
    char_count: usize,
    runs: Vec<DocRun>,
}

#[derive(Debug, Clone)]
struct RegionLines {
    x0: f64,
    x1: f64,
    lines: Vec<TextLine>,
}

#[derive(Debug, Clone)]
struct PendingParagraph {
    y0: f64,
    x0: f64,
    x1: f64,
    line_count: usize,
    dominant_font_size: f64,
    char_count: usize,
    all_bold: bool,
    text_preview: String,
    runs: Vec<DocRun>,
    align: Option<&'static str>,
    space_after_pt: f64,
}

#[derive(Debug, Clone)]
struct PositionedBlock {
    page_index: usize,
    region_idx: usize,
    y0: f64,
    x0: f64,
    block: PendingBlockKind,
}

#[derive(Debug, Clone)]
enum PendingBlockKind {
    Paragraph(PendingParagraph),
    Image(DocImage),
    Table(DocTable),
}

mod page_blocks;
#[cfg(test)]
use self::page_blocks::assign_box_region;
pub use self::page_blocks::reconstruct_document;

mod finalize_paragraph;
use self::finalize_paragraph::{
    classify_heading, cluster_spans_into_lines, collect_heading_tiers,
    merge_region_lines_into_paragraphs,
};
pub(crate) use self::finalize_paragraph::{
    cluster_indexed_spans_into_baseline_lines, empty_doc_paragraph, reconstruct_cell_paragraphs,
};

struct RegionSplitCtx<'a> {
    page_width_pt: f64,
    page_height_pt: f64,
    body_font_size: f64,
    allow_whitespace_tables: bool,
    cancel: &'a CancellationToken,
}

#[cfg(test)]
mod tests;
