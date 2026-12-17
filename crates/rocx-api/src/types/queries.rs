use super::{Deserialize, MarkupViewMode, NodeId, Serialize, StoryScope, camel_markup_mode};

/// Parameters accepted by [`crate::DocxClient::get_text`] (`doc.getText`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextQueryOptions {
    /// Target story scope (`None` defaults to [`StoryScope::Body`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story: Option<StoryScope>,
    /// Maximum Unicode scalar characters to return (clamped to `MAX_QUERY_TEXT_CHARS`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_chars: Option<usize>,
}

/// Projected story plain text returned by [`crate::DocxClient::get_text`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentText {
    /// Projected story text joined by `\n` across visible paragraphs.
    pub text: String,
    /// Total Unicode scalar characters in the full visible story projection.
    pub total_chars: usize,
    /// Number of Unicode scalar characters included in `text`.
    pub returned_chars: usize,
    /// `true` when `text` was truncated by `max_chars` or response byte budget.
    pub truncated: bool,
    /// Active [`MarkupViewMode`] applied to the text projection.
    #[serde(with = "camel_markup_mode")]
    pub markup_mode: MarkupViewMode,
}

/// Parameters accepted by [`crate::DocxClient::get_paragraphs`] (`doc.getParagraphs`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParagraphQueryOptions {
    /// Target story scope (`None` defaults to [`StoryScope::Body`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story: Option<StoryScope>,
    /// Zero-based starting paragraph ordinal (`None` defaults to `0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<usize>,
    /// Maximum paragraphs to return per page (clamped to `MAX_QUERY_PARAGRAPHS`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// Include resolved per-run text and formatting metadata when `true`.
    #[serde(default)]
    pub include_runs: bool,
}

/// Resolved inline run text and formatting returned when `include_runs` is enabled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunInfo {
    /// Projected run text.
    pub text: String,
    /// Effective bold state.
    pub bold: bool,
    /// Effective italic state.
    pub italic: bool,
    /// Effective non-`none` underline state.
    pub underline: bool,
    /// Effective strikethrough state.
    pub strike: bool,
    /// Effective font family name, if resolved.
    pub font_family: Option<String>,
    /// Effective font size in points.
    pub font_size_pt: f64,
    /// Effective RGB hex color (`RRGGBB`), if explicitly resolved.
    pub color: Option<String>,
}

/// Bounded paragraph metadata and projected text returned inside [`ParagraphPage`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParagraphInfo {
    /// Zero-based ordinal within the target story's paragraph index.
    pub index: usize,
    /// Stable paragraph [`NodeId`].
    pub node_id: NodeId,
    /// `true` when the paragraph is visible under active markup mode and filter.
    pub visible: bool,
    /// Resolved paragraph style ID (`None` when `!visible` or unstyled).
    pub style_id: Option<String>,
    /// Resolved heading outline level `1..=9` (`None` for body text or when `!visible`).
    pub heading_level: Option<u8>,
    /// Effective numbering list ID (`w:numId`, `None` when unnumbered or `!visible`).
    pub list_num_id: Option<String>,
    /// Effective numbering indentation level `0..=8` (`None` when unnumbered or `!visible`).
    pub list_level: Option<u8>,
    /// Projected paragraph text (empty when `!visible`).
    pub text: String,
    /// UTF-16 code-unit length of `text`.
    pub utf16_len: usize,
    /// Optional resolved runs (`Some` only when `include_runs == true`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs: Option<Vec<RunInfo>>,
}

/// Paginated paragraph query result returned by [`crate::DocxClient::get_paragraphs`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParagraphPage {
    /// Returned paragraphs in document order.
    pub paragraphs: Vec<ParagraphInfo>,
    /// Total paragraphs indexed in the target story.
    pub total_paragraphs: usize,
    /// Effective starting ordinal offset.
    pub offset: usize,
    /// Effective page limit applied by the server.
    pub limit: usize,
    /// `true` when additional paragraphs remain or response byte caps truncated the page.
    pub truncated: bool,
}

/// Parameters accepted by [`crate::DocxClient::get_tables`] (`doc.getTables`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableQueryOptions {
    /// Zero-based starting table ordinal (`None` defaults to `0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<usize>,
    /// Maximum tables to return per page (clamped to `MAX_QUERY_TABLES`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// Maximum cells emitted per table (clamped to `MAX_QUERY_TABLE_CELLS`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cells_per_table: Option<usize>,
}

/// Projected summary of one table cell returned inside [`TableInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableCellInfo {
    /// Story paragraph ordinals contained directly within this cell.
    pub paragraph_indices: Vec<usize>,
    /// Projected plain text joined across visible paragraphs in this cell.
    pub text: String,
}

/// Projected structure and cell text of one body table returned inside [`TablePage`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableInfo {
    /// Zero-based table ordinal within the main document body.
    pub index: usize,
    /// Stable table [`NodeId`].
    pub node_id: NodeId,
    /// Total `<w:tr>` rows in the table.
    pub row_count: usize,
    /// Effective grid column count.
    pub col_count: usize,
    /// Projected row-major cell grid (bounded by cell and byte caps).
    pub rows: Vec<Vec<TableCellInfo>>,
    /// `true` when cells were omitted or clipped due to cell or byte budgets.
    pub cells_truncated: bool,
}

/// Paginated table query result returned by [`crate::DocxClient::get_tables`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TablePage {
    /// Returned tables in document order.
    pub tables: Vec<TableInfo>,
    /// Total tables indexed in the main document body.
    pub total_tables: usize,
    /// Effective starting table ordinal offset.
    pub offset: usize,
    /// Effective page limit applied by the server.
    pub limit: usize,
    /// `true` when additional tables remain or cumulative cell/byte caps triggered truncation.
    pub truncated: bool,
}

/// One heading entry returned inside [`OutlineResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutlineEntry {
    /// Zero-based paragraph ordinal in the main body story.
    pub paragraph_index: usize,
    /// Stable heading paragraph [`NodeId`].
    pub node_id: NodeId,
    /// Heading outline level (`1..=9`).
    pub level: u8,
    /// Projected heading text.
    pub text: String,
}

/// Bounded document heading outline returned by [`crate::DocxClient::get_outline`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutlineResult {
    /// Heading entries in document order.
    pub entries: Vec<OutlineEntry>,
    /// Total visible headings present in the body story.
    pub total_entries: usize,
    /// `true` when `entries` was truncated by `max_entries` or response byte budget.
    pub truncated: bool,
}
