use super::{Deserialize, PathBuf, Serialize};

/// Result returned by [`crate::DocxClient::export_file`] (`file.export`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportReport {
    /// Resolved output file path written to disk.
    pub path: PathBuf,
    /// Number of exported bytes written to `path`.
    pub bytes: usize,
}

/// Result returned by [`crate::DocxClient::save_with_report`] and
/// [`crate::DocxClient::save_as_with_report`] (`file.save` / `file.saveAs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveReport {
    /// Resolved output file path written to disk.
    pub path: PathBuf,
    /// Feature categories stripped when saving directly to `.md` or `.odt`.
    #[serde(default)]
    pub stripped_categories: Vec<String>,
    /// `true` when saving to `.md` triggered post-save re-import synchronization.
    #[serde(default)]
    pub synced_from_markdown: bool,
    /// `true` when saving to `.odt` triggered post-save re-import synchronization.
    #[serde(default)]
    pub synced_from_odt: bool,
}
