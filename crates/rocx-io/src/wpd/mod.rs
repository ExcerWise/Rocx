//! Pure-Rust bounded WordPerfect (`.wpd`, WP 5.x and 6/7/8/9/X) importer.

pub mod builder;
pub mod charset;
pub mod wp5;
pub mod wp6;

use rocx_contracts::EngineError;
use rocx_store::WarningCollector;

use crate::limits::MAX_WPD_BYTES;
use crate::wpd::builder::build_ooxml_from_wpd;
use crate::wpd::wp5::parse_wp5;
use crate::wpd::wp6::parse_wp6;
use crate::{DocumentImporter, FormatId, ImportOptions, ImportResult, IoError};

const WPD_MAGIC: &[u8; 4] = b"\xFFWPC";

/// Lossy WordPerfect (`.wpd`) importer supporting WP 5.x and 6/7/8/9/X documents.
#[derive(Debug, Clone, Copy, Default)]
pub struct WpdImporter;

impl DocumentImporter for WpdImporter {
    fn format(&self) -> FormatId {
        FormatId::Wpd
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        import_wpd_to_package(bytes, opts)
    }
}

/// Returns `true` when `bytes` begins with the WordPerfect (`\xFFWPC` + product=1 + type=10) header.
#[must_use]
pub fn sniff_wpd_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 16 && &bytes[0..4] == WPD_MAGIC && bytes[8] == 1 && bytes[9] == 10
}

/// Decodes WordPerfect (`.wpd`) `bytes` into a canonical [`ImportResult`].
///
/// # Errors
///
/// Returns [`IoError::Cancelled`], [`IoError::InvalidInput`], [`IoError::LimitExceeded`],
/// [`IoError::Engine`] (`EncryptedDocumentUnsupported`), [`IoError::UnsupportedFormat`], or
/// [`IoError::Wpd`].
pub fn import_wpd_to_package(bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
    opts.cancel.check()?;
    if bytes.is_empty() {
        return Err(IoError::InvalidInput(
            "WordPerfect input bytes are empty".to_owned(),
        ));
    }
    let cap = opts.limits.max_package_bytes.min(MAX_WPD_BYTES);
    if bytes.len() > cap {
        return Err(IoError::LimitExceeded(format!(
            "WordPerfect input size {} exceeds cap {cap}",
            bytes.len()
        )));
    }
    if bytes.len() < 16 || &bytes[0..4] != WPD_MAGIC {
        return Err(IoError::UnsupportedFormat(
            "missing WordPerfect \\xFFWPC header".to_owned(),
        ));
    }
    if bytes[8] != 1 || bytes[9] != 10 {
        return Err(IoError::UnsupportedFormat(format!(
            "unsupported WordPerfect product/file type ({}, {})",
            bytes[8], bytes[9]
        )));
    }
    let encryption_key = u16::from_le_bytes([bytes[12], bytes[13]]);
    if encryption_key != 0 {
        return Err(IoError::Engine(EngineError::EncryptedDocumentUnsupported));
    }

    let doc_offset = usize::try_from(u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]))
        .map_err(|_| IoError::Wpd("WordPerfect document offset overflow".to_owned()))?;
    if doc_offset < 16 || doc_offset > bytes.len() {
        return Err(IoError::Wpd(format!(
            "WordPerfect document offset {doc_offset} out of bounds ({})",
            bytes.len()
        )));
    }

    let major = bytes[10];
    let ast = match major {
        0 => parse_wp5(bytes, doc_offset)?,
        2 => parse_wp6(bytes, doc_offset)?,
        other => {
            return Err(IoError::UnsupportedFormat(format!(
                "unsupported WordPerfect major version {other}"
            )));
        }
    };

    let mut warnings = WarningCollector::new(opts.limits.max_warnings);
    let package = build_ooxml_from_wpd(&ast, &opts.limits, &mut warnings)?;

    Ok(ImportResult {
        package,
        format: FormatId::Wpd,
        warnings: warnings.into_warnings(),
        lossy_source: true,
    })
}

#[cfg(test)]
mod tests;
