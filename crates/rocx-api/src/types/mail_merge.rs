use super::{BTreeMap, Deserialize, PathBuf, Serialize};

/// Preview snapshot returned inside [`MailMergeStateInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMergePreviewInfo {
    /// Column-keyed map for the currently previewed dataset row (`None` if preview is off).
    pub active_row: Option<BTreeMap<String, String>>,
    /// Up to 20 sample dataset rows for preview table rendering.
    pub sample_rows: Vec<Vec<String>>,
}

/// Complete offline Mail Merge session state returned by [`crate::DocxClient::mail_merge_state`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMergeStateInfo {
    /// Persisted `<w:mailMerge>` configuration in `word/settings.xml`, if present.
    pub settings: Option<rocx_store::MailMergeSettings>,
    /// `true` when an explicit local dataset is currently loaded in the session.
    pub has_dataset: bool,
    /// Origin dataset format (`Csv`, `Json`, or `InMemory`), if loaded.
    pub source_kind: Option<rocx_store::MailMergeDataSourceKind>,
    /// Sandbox-resolved source file path for file-backed CSV/JSON datasets, if any.
    pub source_path: Option<String>,
    /// Total row count of the loaded dataset.
    pub row_count: usize,
    /// Ordered column headers of the loaded dataset.
    pub columns: Vec<String>,
    /// Zero-based index of the currently previewed dataset record (`None` = preview off).
    pub preview_record_index: Option<usize>,
    /// `true` when a `SKIPIF` field evaluated to `true` on the active preview record.
    pub preview_skipped: bool,
    /// Active row and bounded sample rows when a dataset is loaded.
    pub preview: Option<MailMergePreviewInfo>,
}

/// Explicit local data source input accepted by [`crate::DocxClient::load_mail_merge_data_source`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MailMergeDataSourceInput {
    /// Load a bounded local CSV or JSON file validated by the session `PathSandbox`.
    File {
        /// Local filesystem path to a `.csv`, `.tsv`, or `.json` file.
        path: PathBuf,
        /// Optional explicit format override (`"csv"` or `"json"`).
        format: Option<String>,
        /// Optional explicit CSV delimiter (`','`, `';'`, or `'\t'`).
        delimiter: Option<String>,
    },
    /// Parse an explicit in-memory CSV or JSON string.
    Inline {
        /// Format identifier (`"csv"` or `"json"`).
        format: String,
        /// Bounded UTF-8 CSV or JSON payload.
        content: String,
        /// Optional explicit CSV delimiter (`','`, `';'`, or `'\t'`).
        delimiter: Option<String>,
    },
    /// Supply an explicit in-memory table of column headers and row cells.
    Table {
        /// Column header names.
        headers: Vec<String>,
        /// Data rows.
        rows: Vec<Vec<String>>,
    },
    /// Clear the active dataset and reset preview state.
    Clear,
}

/// Output artifact mode for [`crate::DocxClient::execute_mail_merge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MailMergeOutputMode {
    /// Stitch all non-skipped records into one `.docx` with Next Page section breaks.
    #[default]
    SingleDocx,
    /// Emit one standalone `.docx` file per non-skipped record.
    SeparateDocx,
    /// Export all non-skipped records to a single concatenated `.pdf`.
    SinglePdf,
    /// Emit one standalone `.pdf` file per non-skipped record.
    SeparatePdf,
}

impl MailMergeOutputMode {
    /// Returns the canonical command parameter string for this output mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SingleDocx => "singleDocx",
            Self::SeparateDocx => "separateDocx",
            Self::SinglePdf => "singlePdf",
            Self::SeparatePdf => "separatePdf",
        }
    }
}

/// Execution parameters passed to [`crate::DocxClient::execute_mail_merge`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMergeExecuteParams {
    /// Output materialization mode (`SingleDocx`, `SeparateDocx`, `SinglePdf`, or `SeparatePdf`).
    pub mode: MailMergeOutputMode,
    /// Target output file path (single modes) or output directory/stem (separate modes).
    pub output_path: PathBuf,
    /// Optional record limit cap (`<= 50_000`).
    pub limit: Option<usize>,
    /// Optional filename prefix used in `SeparateDocx` / `SeparatePdf` modes.
    pub prefix: Option<String>,
}

/// Result returned by [`crate::DocxClient::execute_mail_merge`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMergeExecuteResult {
    /// Mode identifier executed (`"singleDocx"`, `"separateDocx"`, `"singlePdf"`, or `"separatePdf"`).
    pub mode: String,
    /// Total dataset records inspected (after any `--limit` cap).
    pub total_records: usize,
    /// Number of non-skipped records emitted.
    pub merged_records: usize,
    /// Number of records skipped by `SKIPIF`.
    pub skipped_records: usize,
    /// Sandbox-validated output file paths written.
    pub output_paths: Vec<PathBuf>,
}

/// Parameters for inserting a Mail Merge field via [`crate::DocxClient::insert_mail_merge_field`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMergeFieldInsertParams {
    /// Field keyword (`"MERGEFIELD"`, `"ADDRESSBLOCK"`, `"GREETINGLINE"`, `"NEXT"`, `"NEXTIF"`, `"SKIPIF"`, `"MERGEREC"`, or `"MERGESEQ"`).
    pub kind: String,
    /// Column or mapped field name (required for `"MERGEFIELD"`).
    pub field_name: Option<String>,
    /// Optional `\b` prefix emitted only when the field value is non-empty.
    pub before: Option<String>,
    /// Optional `\f` suffix emitted only when the field value is non-empty.
    pub after: Option<String>,
    /// Optional `\m` mapped-field lookup priority flag for `"MERGEFIELD"`.
    pub mapped: bool,
    /// Optional `\v` vertical formatting flag for `"MERGEFIELD"`.
    pub vertical: bool,
    /// Optional `\e` fallback text for `"GREETINGLINE"`.
    pub fallback: Option<String>,
    /// Left operand for `"NEXTIF"` / `"SKIPIF"`.
    pub expr1: Option<String>,
    /// Comparison operator (`=`, `<>`, `<`, `<=`, `>`, `>=`) for `"NEXTIF"` / `"SKIPIF"`.
    pub op: Option<String>,
    /// Right operand for `"NEXTIF"` / `"SKIPIF"`.
    pub expr2: Option<String>,
}
