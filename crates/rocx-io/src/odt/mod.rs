//! OpenDocument Text (`.odt`) packaging, units, styles, import, export, save-loss inspection, and codec traits.

pub mod export;
pub mod fodt;
pub mod import;
pub mod loss;
pub mod package;
pub mod styles;
pub mod units;
mod zotero;

pub use fodt::{FodtCodec, export_document_to_fodt, import_fodt_to_package};
pub use loss::{OdtLossCategory, OdtSaveInspection, inspect_odt_save_loss};

use crate::{
    DocumentExporter, DocumentImporter, ExportArtifact, ExportContext, ExportOptions, FormatId,
    ImportOptions, ImportResult, IoError,
};

/// Lossy OpenDocument Text (`.odt`) importer and exporter.
#[derive(Debug, Clone, Copy, Default)]
pub struct OdtCodec;

impl DocumentImporter for OdtCodec {
    fn format(&self) -> FormatId {
        FormatId::Odt
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        import_odt_to_package(bytes, opts)
    }
}

impl DocumentExporter for OdtCodec {
    fn format(&self) -> FormatId {
        FormatId::Odt
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn export(
        &self,
        ctx: &ExportContext<'_>,
        opts: &ExportOptions,
    ) -> Result<ExportArtifact, IoError> {
        export_document_to_odt(ctx, opts)
    }
}

/// Decodes OpenDocument Text (`.odt`) `bytes` into a canonical OOXML package.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] on cancellation, [`IoError::InvalidInput`] on empty or
/// malformed ODT input, [`IoError::UnsupportedFormat`] for non-text ODF packages,
/// [`IoError::LimitExceeded`] when ODT limits are exceeded, or [`IoError::Store`] /
/// [`IoError::Engine`] on invalid/encrypted archives.
pub fn import_odt_to_package(bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
    import::import_odt_to_package(bytes, opts)
}

/// Encodes the canonical OOXML package in `ctx` into OpenDocument Text (`.odt`) bytes.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`] when cancelled, [`IoError::LimitExceeded`] when package or
/// media limits are exceeded, or [`IoError::Odt`] when serialization fails.
pub fn export_document_to_odt(
    ctx: &ExportContext<'_>,
    opts: &ExportOptions,
) -> Result<ExportArtifact, IoError> {
    export::export_document_to_odt(ctx, opts)
}

#[cfg(test)]
mod tests;
