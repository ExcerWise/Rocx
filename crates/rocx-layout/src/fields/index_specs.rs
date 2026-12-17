use super::BTreeMap;

/// Parsed `TOC` field switches (`\o`, `\h`, `\u`, `\z`, `\n`, `\t`, `\f`, `\c`, `\a`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocSpec {
    pub outline_range: Option<(u8, u8)>,
    pub use_outline_levels: bool,
    pub hyperlinked: bool,
    pub hide_tab_in_web: bool,
    pub omit_page_levels: Option<(u8, u8)>,
    pub custom_styles: BTreeMap<String, u8>,
    pub include_tc: bool,
    pub tc_identifier: Option<String>,
    pub caption_label: Option<String>,
    pub include_caption_label_and_number: bool,
}

impl Default for TocSpec {
    fn default() -> Self {
        Self {
            outline_range: Some((1, 3)),
            use_outline_levels: true,
            hyperlinked: false,
            hide_tab_in_web: false,
            omit_page_levels: None,
            custom_styles: BTreeMap::new(),
            include_tc: false,
            tc_identifier: None,
            caption_label: None,
            include_caption_label_and_number: true,
        }
    }
}

/// Span of paragraphs in story blocks owned by a single `TOC` field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TocRegion {
    pub start_para_idx: usize,
    pub end_para_idx: usize,
    pub spec: TocSpec,
}

/// Parsed `INDEX` field switches (`\c`, `\h`, `\e`, `\r`, `\f`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexSpec {
    /// Column count (`\c 1..=4`, default `1`).
    pub columns: u8,
    /// Optional alphabetical heading template (`\h "A"`).
    pub heading_template: Option<String>,
    /// Separator string between entry text and page numbers (`\e`, default `", "`).
    pub separator: String,
    /// Run-in subentries (`\r`, default `false`).
    pub run_in: bool,
    /// Optional `XE` entry type filter (`\f`).
    pub entry_type: Option<String>,
}

impl Default for IndexSpec {
    fn default() -> Self {
        Self {
            columns: 1,
            heading_template: None,
            separator: ", ".to_owned(),
            run_in: false,
            entry_type: None,
        }
    }
}

/// Collected `XE` field payload propagated from inline field evaluation to settlement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CollectedXeField {
    pub(crate) text: String,
    pub(crate) main_entry: String,
    pub(crate) sub_entry: Option<String>,
    pub(crate) sub_sub_entry: Option<String>,
    pub(crate) cross_ref_text: Option<String>,
    pub(crate) range_bookmark: Option<String>,
    pub(crate) bold_page: bool,
    pub(crate) italic_page: bool,
    pub(crate) entry_type: Option<String>,
}

/// One formatted page reference or collapsed range inside a [`CompiledIndexEntry`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledIndexPageRef {
    /// Formatted page or range text (for example `"3"`, `"3–5"`, or `"iv"`).
    pub text: String,
    /// Bold page formatting flag (`\b`).
    pub bold: bool,
    /// Italic page formatting flag (`\i`).
    pub italic: bool,
}

/// One compiled entry row (level `1..=3`) inside a [`CompiledIndexGroup`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledIndexEntry {
    /// Indentation level (`1` = main, `2` = subentry, `3` = sub-subentry).
    pub level: u8,
    /// Display entry label for this level.
    pub text: String,
    /// Sorted, deduplicated, and range-collapsed page references.
    pub page_refs: Vec<CompiledIndexPageRef>,
    /// Comma-joined formatted page numbers/ranges (e.g. `"1, 3–5"`).
    pub pages_text: String,
    /// Preserved `\t "See ..."` cross-reference text, if present.
    pub cross_ref_text: Option<String>,
    /// True if any page reference for this entry is bold (`\b`).
    pub bold_page: bool,
    /// True if any page reference for this entry is italic (`\i`).
    pub italic_page: bool,
    /// Sorted child subentries (`level + 1`).
    pub sub_entries: Vec<CompiledIndexEntry>,
}

/// Alphabetical letter group (`#` or `A..Z`) produced by [`build_alphabetical_index_entries`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledIndexGroup {
    /// Leading group heading (`"A"`..`"Z"` or `"#"`).
    pub heading: String,
    /// Sorted level-1 entries inside this group.
    pub entries: Vec<CompiledIndexEntry>,
}
