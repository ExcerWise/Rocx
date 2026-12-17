use super::{Deserialize, PathBuf, Serialize, VersionKind, camel_version_kind};

/// Metadata describing a local profile version snapshot returned by version history operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionEntryInfo {
    /// Unique identifier for this version entry within the document manifest.
    pub version_id: String,
    /// Lowercase 64-character SHA-256 hex digest of the stored `.docx` snapshot blob.
    pub sha256_hex: String,
    /// Exact byte length of the stored `.docx` snapshot blob.
    pub byte_len: u64,
    /// Classification of how this version snapshot was recorded.
    #[serde(with = "camel_version_kind")]
    pub kind: VersionKind,
    /// `true` when this snapshot is pinned against automatic FIFO eviction.
    pub pinned: bool,
    /// Optional human-readable version label.
    pub label: Option<String>,
    /// Author display name recorded with this snapshot.
    pub author: String,
    /// Creation timestamp in Unix epoch seconds.
    pub created_epoch_secs: i64,
}

/// Local profile version history listing returned by [`crate::DocxClient::list_versions`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionListResult {
    /// Deterministic document key owning this manifest under `<profile>/versions/<docKey>/`.
    pub doc_key: String,
    /// Recorded version snapshots ordered newest-first per manifest.
    pub versions: Vec<VersionEntryInfo>,
}

/// Result returned by [`crate::DocxClient::restore_version_as_copy`] (`version.restoreAsCopy`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreAsCopyResult {
    /// Restored snapshot identifier.
    pub version_id: String,
    /// Byte length of the restored `.docx` package.
    pub byte_len: usize,
    /// Resolved disk path written when `output_path` was provided, otherwise `None`.
    pub output_path: Option<PathBuf>,
}

/// Result returned by [`crate::DocxClient::restore_version_into_current`]
/// (`version.restoreIntoCurrent`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionRestoreResult {
    /// Snapshot identifier restored into the active session.
    pub version_id: String,
    /// Automatic [`VersionKind::PreRestore`] safety snapshot captured before replacing the active
    /// document, if created.
    pub safety_snapshot: Option<VersionEntryInfo>,
}
