//! Hancom HWPX (KS X 6101 / OWPML) container, header tables, importer, exporter, loss scanner,
//! limits, and unit conversions.

pub mod export;
pub mod header;
pub mod import;
pub mod loss;
pub mod package;
pub mod units;

pub use export::export_document_to_hwpx;
pub use import::import_hwpx_to_package;
pub use loss::{HwpxLossCategory, HwpxSaveInspection, inspect_hwpx_save_loss};

use crate::{
    DocumentExporter, DocumentImporter, ExportArtifact, ExportContext, ExportOptions, FormatId,
    ImportOptions, ImportResult, IoError,
};

/// Hancom HWPX (KS X 6101 / OWPML) document importer and exporter codec.
#[derive(Debug, Clone, Copy, Default)]
pub struct HwpxCodec;

impl DocumentImporter for HwpxCodec {
    fn format(&self) -> FormatId {
        FormatId::Hwpx
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        import_hwpx_to_package(bytes, opts)
    }
}

impl DocumentExporter for HwpxCodec {
    fn format(&self) -> FormatId {
        FormatId::Hwpx
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn export(
        &self,
        ctx: &ExportContext<'_>,
        opts: &ExportOptions,
    ) -> Result<ExportArtifact, IoError> {
        export_document_to_hwpx(ctx, opts)
    }
}
