//! Proofing pack catalog, bundled/metric-twin font enumeration, and AutoRecover draft lifecycle.

use rocx_fonts::{FontRegistry, FontResolveQuery, FontWeight};
use rocx_proof::{
    EXTENDED_PACK_CATALOG, MAX_DICTIONARY_BYTES, MAX_THESAURUS_RAW_IMPORT_BYTES, PackFileRole,
};
use rocx_recovery::{DocumentId, RecoveryRestoreResult, RecoveryStore};

use crate::error::AndroidFfiError;

const CANDIDATE_FONT_FAMILIES: &[&str] = &[
    "Calibri",
    "Cambria",
    "Times New Roman",
    "Arial",
    "Courier New",
    "Century Gothic",
    "Segoe UI",
    "Carlito",
    "Caladea",
    "Liberation Sans",
    "Liberation Serif",
    "Liberation Mono",
    "Selawik",
    "TeX Gyre Adventor",
];

/// Downloadable file entry inside an [`AndroidProofPackSpec`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidProofPackFile {
    /// Suggested local filename for cache storage inside app files directory.
    pub filename: String,
    /// Pinned HTTPS download URL on `raw.githubusercontent.com`.
    pub url: String,
    /// Expected lowercase SHA-256 hex digest for integrity verification.
    pub sha256_hex: String,
    /// Hard maximum download byte cap enforced before reading response body.
    pub max_bytes: u64,
}

/// Curated downloadable dictionary or thesaurus pack metadata from `rocx-proof`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidProofPackSpec {
    /// Stable catalog identifier (for example `"dict-de-DE"`).
    pub id: String,
    /// Canonical BCP-47 language tag (for example `"de-DE"`).
    pub language_tag: String,
    /// User-facing English display name.
    pub display_name: String,
    /// Approximate download size in KiB.
    pub approx_kb: u32,
    /// Pinned upstream files belonging to this pack.
    pub files: Vec<AndroidProofPackFile>,
}

/// Recoverable AutoRecover draft discovered in the recovery storage directory.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidRecoverableDraft {
    /// Validated recovery document identifier (`[A-Za-z0-9_-]{1,64}`).
    pub document_id: String,
    /// Optional original document display name.
    pub display_name: Option<String>,
    /// Monotonic document revision captured in the newest verified snapshot.
    pub revision: u64,
    /// Monotonic snapshot generation number.
    pub generation: u64,
    /// Unix epoch timestamp in seconds when the snapshot was written.
    pub saved_at_epoch_secs: u64,
}

pub(crate) fn proofing_pack_catalog() -> Vec<AndroidProofPackSpec> {
    EXTENDED_PACK_CATALOG
        .iter()
        .map(|spec| {
            let files = spec
                .files
                .iter()
                .map(|file| {
                    let (filename, max_bytes) = match file.role {
                        PackFileRole::Aff => (
                            format!("{}.aff", spec.language),
                            MAX_DICTIONARY_BYTES as u64,
                        ),
                        PackFileRole::Dic => (
                            format!("{}.dic", spec.language),
                            MAX_DICTIONARY_BYTES as u64,
                        ),
                        PackFileRole::BundleZip => {
                            (format!("{}.zip", spec.id), MAX_DICTIONARY_BYTES as u64)
                        }
                        PackFileRole::ThesaurusDat => (
                            format!("th_{}.dat", spec.language),
                            MAX_THESAURUS_RAW_IMPORT_BYTES as u64,
                        ),
                    };
                    AndroidProofPackFile {
                        filename,
                        url: file.url.to_owned(),
                        sha256_hex: file.sha256.to_owned(),
                        max_bytes,
                    }
                })
                .collect();
            AndroidProofPackSpec {
                id: spec.id.to_owned(),
                language_tag: spec.language.to_owned(),
                display_name: spec.display_name.to_owned(),
                approx_kb: spec.approx_size_kb,
                files,
            }
        })
        .collect()
}

pub(crate) fn available_font_families(fonts: &FontRegistry) -> Vec<String> {
    CANDIDATE_FONT_FAMILIES
        .iter()
        .filter(|&&family| {
            fonts
                .resolve(&FontResolveQuery {
                    family,
                    weight: FontWeight::NORMAL,
                    italic: false,
                    fallback_chain: &[],
                })
                .is_some()
        })
        .map(|&family| family.to_owned())
        .collect()
}

pub(crate) fn list_recoverable_drafts(
    recovery_dir: &str,
) -> Result<Vec<AndroidRecoverableDraft>, AndroidFfiError> {
    let store = open_recovery_store(recovery_dir)?;
    let drafts = store.scan_recoverable()?;
    Ok(drafts
        .into_iter()
        .map(|d| AndroidRecoverableDraft {
            document_id: d.doc_id.as_str().to_owned(),
            display_name: d.meta.source_name.map(Into::into),
            revision: d.meta.revision,
            generation: d.meta.generation,
            saved_at_epoch_secs: d.meta.timestamp_epoch_secs,
        })
        .collect())
}

pub(crate) fn restore_recoverable_draft(
    recovery_dir: &str,
    document_id: &str,
) -> Result<RecoveryRestoreResult, AndroidFfiError> {
    let store = open_recovery_store(recovery_dir)?;
    let doc_id = parse_document_id(document_id)?;
    Ok(store.restore_draft(&doc_id)?)
}

pub(crate) fn discard_recoverable_draft(
    recovery_dir: &str,
    document_id: &str,
) -> Result<(), AndroidFfiError> {
    let store = open_recovery_store(recovery_dir)?;
    let doc_id = parse_document_id(document_id)?;
    Ok(store.discard_document(&doc_id)?)
}

fn open_recovery_store(recovery_dir: &str) -> Result<RecoveryStore, AndroidFfiError> {
    let trimmed = recovery_dir.trim();
    if trimmed.is_empty() {
        return Err(AndroidFfiError::invalid_input(
            "recovery_dir must not be empty",
        ));
    }
    Ok(RecoveryStore::with_defaults(trimmed)?)
}

fn parse_document_id(document_id: &str) -> Result<DocumentId, AndroidFfiError> {
    let trimmed = document_id.trim();
    DocumentId::new(trimmed).map_err(|err| AndroidFfiError::invalid_input(err.to_string()))
}

#[cfg(test)]
mod tests;
