use super::{
    Deserialize, FindMatch, MarkupViewMode, NodeId, OutlineResult, PathBuf, RevisionId, Serialize,
    StoryScope, StyleKind, WordCountStats, camel_markup_mode, default_true,
};

/// Parameters accepted by [`crate::DocxClient::set_selection`] (`doc.setSelection`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetSelectionParams {
    /// Target story scope (`None` keeps the active selection's story).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story: Option<StoryScope>,
    /// Zero-based anchor paragraph ordinal (mutually exclusive with `node_id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paragraph_index: Option<usize>,
    /// Anchor paragraph [`NodeId`] (mutually exclusive with `paragraph_index`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<NodeId>,
    /// Anchor UTF-16 code-unit offset (clamped server-side to non-surrogate boundaries).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_offset: Option<u32>,
    /// Optional focus paragraph ordinal (mutually exclusive with `focus_node_id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_paragraph_index: Option<usize>,
    /// Optional focus paragraph [`NodeId`] (mutually exclusive with `focus_paragraph_index`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_node_id: Option<NodeId>,
    /// Optional focus UTF-16 code-unit offset (defaults to `anchor_offset` when collapsed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_offset: Option<u32>,
}

impl SetSelectionParams {
    /// Targets a collapsed caret at `offset` within `paragraph_index` of the active story.
    #[must_use]
    pub fn at_paragraph(paragraph_index: usize, offset: u32) -> Self {
        Self {
            paragraph_index: Some(paragraph_index),
            anchor_offset: Some(offset),
            ..Self::default()
        }
    }

    /// Targets a range within one `paragraph_index` from `anchor_offset` to `focus_offset`.
    #[must_use]
    pub fn range_in_paragraph(
        paragraph_index: usize,
        anchor_offset: u32,
        focus_offset: u32,
    ) -> Self {
        Self {
            paragraph_index: Some(paragraph_index),
            anchor_offset: Some(anchor_offset),
            focus_offset: Some(focus_offset),
            ..Self::default()
        }
    }
}

/// Parameters accepted by [`crate::DocxClient::find`] (`doc.find`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FindParams {
    /// Non-empty substring pattern to locate in the active story.
    pub query: String,
    /// Require case-sensitive matching when `true` (`false` by default).
    #[serde(default)]
    pub match_case: bool,
    /// Require UAX #29 whole-word boundaries when `true` (`false` by default).
    #[serde(default)]
    pub whole_word: bool,
    /// Wrap search past document end back to the first match (`true` by default).
    #[serde(default = "default_true")]
    pub wrap: bool,
    /// Select `current_match` automatically when found (`true` by default).
    #[serde(default = "default_true")]
    pub select_match: bool,
}

impl Default for FindParams {
    fn default() -> Self {
        Self {
            query: String::new(),
            match_case: false,
            whole_word: false,
            wrap: true,
            select_match: true,
        }
    }
}

impl FindParams {
    /// Creates default search parameters for `query` (`wrap = true`, `select_match = true`).
    #[must_use]
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            ..Self::default()
        }
    }
}

/// Result returned by [`crate::DocxClient::find`] (`doc.find`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FindResult {
    /// Non-overlapping matches found in the active story (capped at `MAX_FIND_MATCHES`).
    pub matches: Vec<FindMatch>,
    /// Number of matches returned in `matches`.
    pub total_matches: usize,
    /// `true` when document matches exceeded `MAX_FIND_MATCHES`.
    pub truncated: bool,
    /// Next match at or after the selection prior to `find`, if any.
    pub current_match: Option<FindMatch>,
}

/// Aggregated structural, lifecycle, count, and outline summary returned by
/// [`crate::DocxClient::document_summary`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentSummary {
    /// Active recovery/session document identifier.
    pub document_id: String,
    /// Current monotonic package revision identifier.
    pub revision: RevisionId,
    /// `true` when uncommitted changes exist relative to the saved revision.
    pub dirty: bool,
    /// `true` when `save` must route to `save_as`.
    pub requires_save_as: bool,
    /// Bound native source path, if any.
    pub source_path: Option<PathBuf>,
    /// Format identifier string from which the document was opened.
    pub opened_format_id: String,
    /// `true` when opened from a lossy format (`.md` / `.pdf`).
    pub lossy_source: bool,
    /// `true` when `<w:trackRevisions/>` or `trackedChanges` protection is active.
    pub track_revisions: bool,
    /// Active layout and selection revision markup display mode.
    #[serde(with = "camel_markup_mode")]
    pub markup_mode: MarkupViewMode,
    /// Total laid-out pages (`0` before layout runs).
    pub page_count: usize,
    /// Total paragraphs indexed in the main body story.
    pub paragraph_count: usize,
    /// Total top-level tables indexed in the main body story.
    pub table_count: usize,
    /// Visible word, character, paragraph, and selection statistics.
    pub word_count: WordCountStats,
    /// Bounded heading outline for the main body story.
    pub outline: OutlineResult,
    /// `true` when undo is available.
    pub can_undo: bool,
    /// `true` when redo is available.
    pub can_redo: bool,
}

/// Parameters accepted by [`crate::DocxClient::replace`] and [`crate::DocxClient::replace_all`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplaceParams {
    /// Non-empty search substring to replace in the active story.
    pub query: String,
    /// Replacement string (must be valid XML 1.0 text without CR/LF line breaks).
    pub replacement: String,
    /// Require case-sensitive matching when `true` (`false` by default).
    #[serde(default)]
    pub match_case: bool,
    /// Require UAX #29 whole-word boundaries when `true` (`false` by default).
    #[serde(default)]
    pub whole_word: bool,
    /// Wrap search past document end back to the first match (`true` by default).
    #[serde(default = "default_true")]
    pub wrap: bool,
    /// Advance selection to the next match after single `replace` (`true` by default).
    #[serde(default = "default_true")]
    pub select_next: bool,
}

impl Default for ReplaceParams {
    fn default() -> Self {
        Self {
            query: String::new(),
            replacement: String::new(),
            match_case: false,
            whole_word: false,
            wrap: true,
            select_next: true,
        }
    }
}

impl ReplaceParams {
    /// Creates default replace parameters for `query` -> `replacement` (`wrap = true`,
    /// `select_next = true`).
    #[must_use]
    pub fn new(query: impl Into<String>, replacement: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            replacement: replacement.into(),
            ..Self::default()
        }
    }
}

/// Horizontal paragraph alignment accepted by [`crate::DocxClient::set_alignment`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ParagraphAlign {
    /// Left alignment (`w:jc="left"`).
    Left,
    /// Center alignment (`w:jc="center"`).
    Center,
    /// Right alignment (`w:jc="right"`).
    Right,
    /// Justified alignment (`w:jc="both"`).
    #[serde(alias = "both")]
    Justify,
}

impl ParagraphAlign {
    /// Returns the alignment token expected by `paragraph.align`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
            Self::Justify => "justify",
        }
    }
}

/// Summary metadata for a document style returned by [`crate::DocxClient::list_styles`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyleEntry {
    /// Style category (`Paragraph`, `Character`, `Table`, or `Numbering`).
    pub kind: StyleKind,
    /// Unique style identifier (`w:styleId`).
    pub style_id: String,
    /// Human-readable display name (`w:name/@w:val`).
    pub name: String,
    /// `true` when this style is the default for its category (`w:default="1"`).
    pub is_default: bool,
    /// `true` when this style is a user-authored custom style (`w:customStyle="1"`).
    pub is_custom: bool,
    /// Parent style identifier (`w:basedOn/@w:val`), if any.
    pub based_on: Option<String>,
    /// Next-paragraph style identifier (`w:next/@w:val`), if any.
    pub next: Option<String>,
    /// Linked counterpart style identifier (`w:link/@w:val`), if any.
    pub link: Option<String>,
    /// Gallery sort priority (`w:uiPriority/@w:val`), if any.
    pub ui_priority: Option<u32>,
    /// `true` when displayed in the Quick Styles gallery (`w:qFormat`).
    pub quick_style: bool,
    /// `true` when hidden from primary gallery until used (`w:semiHidden`).
    pub semi_hidden: bool,
    /// `true` when automatically unhidden when applied (`w:unhideWhenUsed`).
    pub unhide_when_used: bool,
}
