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

/// Single horizontal border edge recovered from PDF rules.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DocBorder {
    /// Stroke or filled rule thickness in points.
    pub thickness_pt: f64,
    /// sRGB border color.
    pub color: Rgba8,
}

/// Inferred page margins in points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DocPageMargins {
    /// Top margin in points.
    pub top: f64,
    /// Right margin in points.
    pub right: f64,
    /// Bottom margin in points.
    pub bottom: f64,
    /// Left margin in points.
    pub left: f64,
}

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
    /// Underline flag recovered from thin horizontal rules below text.
    pub underline: bool,
    /// `true` when sourced from an invisible (`3 Tr` / zero-opacity) searchable OCR layer.
    pub hidden: bool,
    /// sRGB color.
    pub color: Rgba8,
}

/// Reconstructed logical paragraph block.
#[derive(Debug, Clone, PartialEq)]
pub struct DocParagraph {
    /// Word heading level (`1..=6`) when classified as a heading.
    pub heading_level: Option<u8>,
    /// `true` when this paragraph represents a preserved invisible PDF OCR layer (`PdfOcrLayer`).
    pub is_ocr_layer: bool,
    /// Ordered inline runs.
    pub runs: Vec<DocRun>,
    /// Optional paragraph alignment (`"center"`, `"right"`, or `"both"`).
    pub align: Option<&'static str>,
    /// Left indent in points relative to page margin.
    pub indent_left_pt: f64,
    /// Hanging indent in points (`w:ind/@w:hanging`).
    pub indent_hanging_pt: f64,
    /// First-line indent in points (`w:ind/@w:firstLine`).
    pub indent_first_line_pt: f64,
    /// Exact/atLeast line spacing baseline pitch in points when detected.
    pub line_spacing_pt: Option<f64>,
    /// Approximate spacing before paragraph in points.
    pub space_before_pt: f64,
    /// Approximate spacing after paragraph in points.
    pub space_after_pt: f64,
    /// Optional top border edge recovered from a horizontal PDF rule.
    pub top_border: Option<DocBorder>,
    /// Optional bottom border edge recovered from a horizontal PDF rule.
    pub bottom_border: Option<DocBorder>,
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
    /// Optional cell top border recovered from standalone horizontal rules.
    pub top_border: Option<DocBorder>,
    /// Optional cell bottom border recovered from standalone horizontal rules.
    pub bottom_border: Option<DocBorder>,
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
    /// Left indent relative to page content margin in points.
    pub indent_left_pt: f64,
    /// Ordered column widths in page points.
    pub col_widths_pt: Vec<f64>,
    /// Ordered rows.
    pub rows: Vec<DocTableRow>,
}

/// Per-section page geometry for mixed-size / mixed-orientation PDFs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DocSectionProps {
    /// Page width in points.
    pub page_width_pt: f64,
    /// Page height in points.
    pub page_height_pt: f64,
    /// Inferred page margins in points when content bounds are available.
    pub margins_pt: Option<DocPageMargins>,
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
    /// Section break carrying the geometry of the following section.
    SectionBreak(DocSectionProps),
}

/// Reconstructed document model ready for OOXML packaging.
#[derive(Debug, Clone)]
pub struct StructuredDocument {
    /// First page width in points (fallback US Letter `612.0`).
    pub page_width_pt: f64,
    /// First page height in points (fallback US Letter `792.0`).
    pub page_height_pt: f64,
    /// Inferred page margins in points when content bounds are available.
    pub margins_pt: Option<DocPageMargins>,
    /// Ordered blocks across all pages.
    pub blocks: Vec<DocBlock>,
    /// Non-fatal diagnostics (including no-OCR warnings on scanned/image-only pages).
    pub warnings: Vec<ImportWarning>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct IndexedSpan<'a> {
    pub(crate) orig_idx: usize,
    pub(crate) span: &'a ExtractedGlyphSpan,
    pub(crate) underlined: bool,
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
    starts_with_list_marker: bool,
    list_marker_body_x0: Option<f64>,
    list_marker_has_tab_gap: bool,
    marker_byte_len: usize,
    max_word_gap_ratio: f64,
    ends_with_explicit_space: bool,
    is_rtl: bool,
    rtl_alt: Option<(Vec<DocRun>, bool)>,
    runs: Vec<DocRun>,
}

#[derive(Debug, Clone)]
struct RegionLines {
    col_x0: f64,
    col_x1: f64,
    lines: Vec<TextLine>,
}

#[derive(Debug, Clone)]
struct PendingParagraph {
    y0: f64,
    x0: f64,
    x1: f64,
    first_line_x1: f64,
    first_baseline_y: f64,
    last_baseline_y: f64,
    line_count: usize,
    dominant_font_size: f64,
    char_count: usize,
    all_bold: bool,
    text_preview: String,
    runs: Vec<DocRun>,
    align: Option<&'static str>,
    indent_left_pt: f64,
    indent_hanging_pt: f64,
    indent_first_line_pt: f64,
    line_spacing_pt: Option<f64>,
    space_before_pt: f64,
    space_after_pt: f64,
    top_border: Option<DocBorder>,
    bottom_border: Option<DocBorder>,
    page_col_x1: f64,
}

#[derive(Debug, Clone)]
struct PositionedBlock {
    page_index: usize,
    region_idx: usize,
    y0: f64,
    x0: f64,
    x1: f64,
    block: PendingBlockKind,
}

#[derive(Debug, Clone)]
enum PendingBlockKind {
    Paragraph(PendingParagraph),
    Image(DocImage),
    Table(DocTable),
}

mod bidi_line;
pub(crate) use self::bidi_line::is_rtl_runs;

mod page_blocks;
#[cfg(test)]
use self::page_blocks::assign_box_region;
pub use self::page_blocks::reconstruct_document;
pub(super) use self::page_blocks::reconstruct_with_marks;
pub(crate) use self::page_blocks::{
    MAX_PDF_SECTIONS, group_page_section_ranges, has_mixed_page_sizes,
};

mod finalize_paragraph;
pub(super) use self::finalize_paragraph::append_span_to_runs;
use self::finalize_paragraph::{
    classify_heading, cluster_spans_into_lines, collect_heading_tiers, is_heading_candidate,
    merge_region_lines_into_paragraphs,
};
pub(crate) use self::finalize_paragraph::{
    cluster_indexed_spans_into_baseline_lines, empty_doc_paragraph, is_no_space_boundary,
    reconstruct_cell_paragraphs,
};

struct RegionSplitCtx<'a> {
    page_width_pt: f64,
    page_height_pt: f64,
    col_x0: f64,
    col_x1: f64,
    body_font_size: f64,
    allow_whitespace_tables: bool,
    cancel: &'a CancellationToken,
}

#[cfg(test)]
mod tests;
