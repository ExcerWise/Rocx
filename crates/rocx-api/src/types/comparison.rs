use super::{
    AuthorIdentity, Deserialize, MergeConflictPolicy, PathBuf, Serialize,
    camel_merge_conflict_policy, default_true,
};

/// Options controlling document comparison in [`crate::DocxClient::compare_documents`] and
/// [`crate::DocxClient::compare_version_with_current`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareOptions {
    /// Optional reviewer display name recorded on emitted comparison revisions (`None` uses the
    /// active session author).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Emit `<w:rPrChange>`, `<w:pPrChange>`, and table property revisions (`true` by default).
    #[serde(default = "default_true")]
    pub compare_formatting: bool,
    /// Align tables row-by-row and cell-by-cell (`true` by default).
    #[serde(default = "default_true")]
    pub compare_tables: bool,
    /// Compare matched header and footer stories (`true` by default).
    #[serde(default = "default_true")]
    pub compare_headers_footers: bool,
    /// Compare matched footnote and endnote stories (`true` by default).
    #[serde(default = "default_true")]
    pub compare_notes: bool,
}

impl Default for CompareOptions {
    fn default() -> Self {
        Self {
            author: None,
            compare_formatting: true,
            compare_tables: true,
            compare_headers_footers: true,
            compare_notes: true,
        }
    }
}

impl CompareOptions {
    /// Sets the reviewer attribution name recorded on emitted comparison redlines.
    #[must_use]
    pub fn with_author(mut self, author: impl Into<String>) -> Self {
        self.author = Some(author.into());
        self
    }

    /// Sets the reviewer attribution name from an [`AuthorIdentity`].
    #[must_use]
    pub fn with_author_identity(mut self, author: &AuthorIdentity) -> Self {
        self.author = Some(author.name.clone());
        self
    }
}

/// Parameters accepted by [`crate::DocxClient::compare_documents`] (`compare.documents`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareDocumentsParams {
    /// Path to the baseline/original `.docx` file (validated against `PathSandbox` read roots).
    pub original_path: PathBuf,
    /// Path to the modified/revised `.docx` file (validated against `PathSandbox` read roots).
    pub revised_path: PathBuf,
    /// Optional path where the redlined comparison `.docx` is written (validated against
    /// `PathSandbox` write roots).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_path: Option<PathBuf>,
    /// Granularity and attribution options applied during comparison.
    #[serde(flatten)]
    pub options: CompareOptions,
}

impl CompareDocumentsParams {
    /// Constructs comparison parameters for `original_path` and `revised_path` with default
    /// [`CompareOptions`] and no disk output path.
    #[must_use]
    pub fn new(original_path: impl Into<PathBuf>, revised_path: impl Into<PathBuf>) -> Self {
        Self {
            original_path: original_path.into(),
            revised_path: revised_path.into(),
            output_path: None,
            options: CompareOptions::default(),
        }
    }

    /// Sets the output path where the redlined comparison `.docx` will be written.
    #[must_use]
    pub fn with_output_path(mut self, output_path: impl Into<PathBuf>) -> Self {
        self.output_path = Some(output_path.into());
        self
    }

    /// Replaces the comparison granularity and attribution [`CompareOptions`].
    #[must_use]
    pub fn with_options(mut self, options: CompareOptions) -> Self {
        self.options = options;
        self
    }
}

/// Comparison statistics and optional output path returned by
/// [`crate::DocxClient::compare_documents`] and [`crate::DocxClient::compare_version_with_current`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareResult {
    /// Number of whole blocks wrapped in `<w:ins>`.
    pub inserted_blocks: usize,
    /// Number of whole blocks wrapped in `<w:del>`.
    pub deleted_blocks: usize,
    /// Number of matched paragraphs containing inline text or property revisions.
    pub modified_paragraphs: usize,
    /// Number of matched tables containing row, cell, or property revisions.
    pub modified_tables: usize,
    /// Number of property change revisions emitted.
    pub formatting_changes: usize,
    /// Number of diffs that fell back to whole-block replace after hitting resource bounds.
    pub fallback_whole_block_diffs: usize,
    /// `true` when zero structural, inline, or formatting differences were found.
    pub identical: bool,
    /// Resolved output path written to disk when `output_path` was supplied, otherwise `None`.
    pub output_path: Option<PathBuf>,
}

/// Parameters accepted by [`crate::DocxClient::merge_documents`] (`compare.merge3Way`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeDocumentsParams {
    /// Path to the common ancestor/base `.docx` file (validated against `PathSandbox` read roots).
    pub base_path: PathBuf,
    /// Path to our modified `.docx` file (validated against `PathSandbox` read roots).
    pub ours_path: PathBuf,
    /// Path to their modified `.docx` file (validated against `PathSandbox` read roots).
    pub theirs_path: PathBuf,
    /// Optional path where the merged `.docx` is written (validated against `PathSandbox` write
    /// roots).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_path: Option<PathBuf>,
    /// Policy controlling how overlapping conflicting edits are resolved.
    #[serde(default, with = "camel_merge_conflict_policy")]
    pub conflict_policy: MergeConflictPolicy,
    /// Optional reviewer display name recorded on edits from `ours_path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ours_author: Option<String>,
    /// Optional reviewer display name recorded on edits from `theirs_path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theirs_author: Option<String>,
    /// Emit `<w:rPrChange>`, `<w:pPrChange>`, and table property revisions (`true` by default).
    #[serde(default = "default_true")]
    pub compare_formatting: bool,
    /// Align tables row-by-row and cell-by-cell (`true` by default).
    #[serde(default = "default_true")]
    pub compare_tables: bool,
    /// Compare matched header and footer stories (`true` by default).
    #[serde(default = "default_true")]
    pub compare_headers_footers: bool,
    /// Compare matched footnote and endnote stories (`true` by default).
    #[serde(default = "default_true")]
    pub compare_notes: bool,
    /// Merge threaded comments from both branches (`true` by default).
    #[serde(default = "default_true")]
    pub merge_comments: bool,
    /// Optional override requesting base64-encoded merged `.docx` bytes in [`MergeResult::docx_base64`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_base64: Option<bool>,
    /// Replace the active editor session with the merged document in `AllMarkup` preview (`false`
    /// by default).
    #[serde(default)]
    pub activate_preview: bool,
}

impl Default for MergeDocumentsParams {
    fn default() -> Self {
        Self {
            base_path: PathBuf::new(),
            ours_path: PathBuf::new(),
            theirs_path: PathBuf::new(),
            output_path: None,
            conflict_policy: MergeConflictPolicy::KeepBothAsTracked,
            ours_author: None,
            theirs_author: None,
            compare_formatting: true,
            compare_tables: true,
            compare_headers_footers: true,
            compare_notes: true,
            merge_comments: true,
            return_base64: None,
            activate_preview: false,
        }
    }
}

impl MergeDocumentsParams {
    /// Constructs 3-way merge parameters for `base_path`, `ours_path`, and `theirs_path`.
    #[must_use]
    pub fn new(
        base_path: impl Into<PathBuf>,
        ours_path: impl Into<PathBuf>,
        theirs_path: impl Into<PathBuf>,
    ) -> Self {
        Self {
            base_path: base_path.into(),
            ours_path: ours_path.into(),
            theirs_path: theirs_path.into(),
            ..Self::default()
        }
    }

    /// Sets the output path where the merged `.docx` will be written.
    #[must_use]
    pub fn with_output_path(mut self, output_path: impl Into<PathBuf>) -> Self {
        self.output_path = Some(output_path.into());
        self
    }

    /// Sets the [`MergeConflictPolicy`] used for overlapping edits.
    #[must_use]
    pub const fn with_conflict_policy(mut self, policy: MergeConflictPolicy) -> Self {
        self.conflict_policy = policy;
        self
    }

    /// Sets the reviewer attribution name recorded on edits from `ours_path`.
    #[must_use]
    pub fn with_ours_author(mut self, author: impl Into<String>) -> Self {
        self.ours_author = Some(author.into());
        self
    }

    /// Sets the reviewer attribution name recorded on edits from `theirs_path`.
    #[must_use]
    pub fn with_theirs_author(mut self, author: impl Into<String>) -> Self {
        self.theirs_author = Some(author.into());
        self
    }

    /// Controls whether merged `.docx` bytes are returned base64-encoded.
    #[must_use]
    pub const fn with_return_base64(mut self, return_base64: bool) -> Self {
        self.return_base64 = Some(return_base64);
        self
    }

    /// Controls whether the merged package replaces the active session in `AllMarkup` mode.
    #[must_use]
    pub const fn with_activate_preview(mut self, activate_preview: bool) -> Self {
        self.activate_preview = activate_preview;
        self
    }
}

/// Statistics and output metadata returned by [`crate::DocxClient::merge_documents`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeResult {
    /// Whole blocks inserted exclusively by `ours`.
    pub ours_inserted_blocks: usize,
    /// Whole blocks inserted exclusively by `theirs`.
    pub theirs_inserted_blocks: usize,
    /// Whole blocks deleted exclusively by `ours`.
    pub ours_deleted_blocks: usize,
    /// Whole blocks deleted exclusively by `theirs`.
    pub theirs_deleted_blocks: usize,
    /// Matched paragraphs containing inline text or property revisions.
    pub modified_paragraphs: usize,
    /// Matched tables containing row, cell, or property revisions.
    pub modified_tables: usize,
    /// Number of conflicting regions encountered during merge.
    pub conflict_count: usize,
    /// Number of comment threads merged from both branches.
    pub merged_comments: usize,
    /// Conflict resolution policy applied during merge.
    #[serde(with = "camel_merge_conflict_policy")]
    pub conflict_policy: MergeConflictPolicy,
    /// Resolved output path written to disk when `output_path` was supplied, otherwise `None`.
    pub output_path: Option<PathBuf>,
    /// Optional base64-encoded merged `.docx` package bytes.
    pub docx_base64: Option<String>,
    /// `true` when the merged document replaced the active session preview.
    pub activated_preview: bool,
}
