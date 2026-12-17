use super::{Arc, DrawingBox, NodeId, PartId};

/// Anchored float placement record (populated in full by Task 8).
#[derive(Debug, Clone, PartialEq)]
pub struct AnchorPlacement {
    /// Anchor element `NodeId`.
    pub node_id: NodeId,
    /// Bounding box in page points.
    pub rect: kurbo::Rect,
    /// Behind document text (`behindDoc="1"`).
    pub behind_doc: bool,
    /// Overlap allowed (`allowOverlap="1"`).
    pub allow_overlap: bool,
    /// Tight/through wrap polygon vertices in page points.
    pub wrap_polygon_pt: Arc<[kurbo::Point]>,
    /// Optional drawing box payload.
    pub drawing: Option<Arc<DrawingBox>>,
}

/// Settled bookmark location across pages (used by `REF`, `PAGEREF`, `TOC`, and `INDEX \r`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookmarkPageLocation {
    /// Bookmark name (`w:bookmarkStart/@w:name`).
    pub name: String,
    /// Owning OPC part.
    pub part_id: PartId,
    /// Paragraph containing the bookmark start.
    pub paragraph_id: NodeId,
    /// Zero-based page index where the bookmark starts.
    pub page_index: usize,
    /// Settled formatted page number string (e.g., `"1"` or `"iv"`).
    pub display_page_number: String,
    /// Zero-based page index where the bookmark ends (`page_index` when closed on same page).
    pub end_page_index: usize,
    /// Settled formatted page number string where the bookmark ends.
    pub end_display_page_number: String,
    /// Heading outline level (`1..=9`) if inside a heading paragraph.
    pub outline_level: Option<u8>,
    /// Projected visible text spanned by the bookmark (or heading paragraph).
    pub text: String,
}

/// Collected TOC entry resolved during multi-pass settlement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectedTocEntry {
    /// One-based outline/TOC level (`1..=9`).
    pub level: u8,
    /// Optional heading list numbering prefix (e.g. `"1"`, `"1.1"`), omitted for unnumbered or bulleted headings.
    pub number_prefix: Option<String>,
    /// Visible entry title.
    pub title: String,
    /// Target bookmark anchor if available.
    pub bookmark: Option<String>,
    /// Zero-based target page index.
    pub page_index: usize,
    /// Settled display page number string.
    pub page_number: String,
    /// Owning paragraph `NodeId` of the target heading/`TC` entry.
    pub target_paragraph_id: NodeId,
    /// Optional `TC` entry identifier (`\f`).
    pub tc_identifier: Option<String>,
}

/// Collected caption entry from a paragraph containing a `SEQ <label>` field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectedCaptionEntry {
    /// Caption label (for example `"Figure"`, `"Table"`, `"Equation"`).
    pub label: String,
    /// Settled numeric sequence counter value from `SEQ <label>`.
    pub seq_value: u32,
    /// Full visible caption text.
    pub text: String,
    /// Optional bookmark anchor on the caption paragraph for cross-referencing / TOF links.
    pub bookmark: Option<String>,
    /// Zero-based target page index.
    pub page_index: usize,
    /// Settled display page number string.
    pub page_number: String,
    /// Owning paragraph `NodeId`.
    pub paragraph_id: NodeId,
}

/// Collected index entry from an `{ XE "..." }` field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectedIndexEntry {
    /// Raw or joined index entry text.
    pub text: String,
    /// Primary index term (level 1).
    pub main_entry: String,
    /// Optional subentry term (level 2).
    pub sub_entry: Option<String>,
    /// Optional sub-subentry term (level 3).
    pub sub_sub_entry: Option<String>,
    /// Optional cross-reference text (`\t "See ..."`).
    pub cross_ref_text: Option<String>,
    /// Optional bookmark name for page range (`\r "bm"`).
    pub range_bookmark: Option<String>,
    /// Bold page number flag (`\b`).
    pub bold_page: bool,
    /// Italic page number flag (`\i`).
    pub italic_page: bool,
    /// Optional index entry type filter (`\f`).
    pub entry_type: Option<String>,
    /// Zero-based page index where the `XE` field appears.
    pub page_index: usize,
    /// Settled display page number string.
    pub page_number: String,
    /// Owning paragraph `NodeId`.
    pub paragraph_id: NodeId,
}
