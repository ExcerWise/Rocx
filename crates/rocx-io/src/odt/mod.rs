//! OpenDocument Text (`.odt`) packaging, units, styles, import, export, save-loss inspection, and codec traits.

pub mod export;
pub mod fodt;
pub mod import;
pub mod loss;
pub mod package;
pub mod styles;
pub mod units;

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
mod tests {
    use rocx_contracts::ResourceLimits;
    use rocx_store::OoxmlPackage;

    use super::package::{
        ODF_OFFICE_NS, ODF_TEXT_NS, OdtWriteEntry, sniff_odt_zip_magic, write_odt_zip,
    };
    use super::{OdtCodec, export_document_to_odt, import_odt_to_package};
    use crate::{
        CancellationToken, DocumentExporter, DocumentImporter, ExportContext, ExportOptions,
        FormatId, ImportOptions, IoError,
    };

    #[test]
    fn odt_codec_metadata_and_export_roundtrip_behave_consistently() {
        assert_eq!(DocumentImporter::format(&OdtCodec), FormatId::Odt);
        assert!(DocumentImporter::is_lossy(&OdtCodec));
        assert_eq!(DocumentExporter::format(&OdtCodec), FormatId::Odt);
        assert!(DocumentExporter::is_lossy(&OdtCodec));

        let pkg = OoxmlPackage::new_blank();
        let ctx = ExportContext {
            package: &pkg,
            layout: None,
            fonts: None,
        };
        assert!(matches!(
            DocumentImporter::import(&OdtCodec, b"", &ImportOptions::default()),
            Err(IoError::InvalidInput(_))
        ));
        let exported =
            DocumentExporter::export(&OdtCodec, &ctx, &ExportOptions::default()).expect("export");
        assert_eq!(exported.format, FormatId::Odt);
        assert!(sniff_odt_zip_magic(&exported.bytes));
        let roundtrip =
            DocumentImporter::import(&OdtCodec, &exported.bytes, &ImportOptions::default())
                .expect("reimport");
        assert_eq!(roundtrip.format, FormatId::Odt);
        assert!(roundtrip.lossy_source);

        let content = format!(
            r#"<office:document-content xmlns:office="{ODF_OFFICE_NS}" xmlns:text="{ODF_TEXT_NS}"><office:body><office:text><text:p>Hello ODT</text:p></office:text></office:body></office:document-content>"#
        );
        let odt_bytes = write_odt_zip(
            &[OdtWriteEntry {
                path: "content.xml",
                bytes: content.as_bytes(),
                media_type: "text/xml",
            }],
            &ResourceLimits::DEFAULT,
            &CancellationToken::new(),
        )
        .expect("build odt");
        let imported = DocumentImporter::import(&OdtCodec, &odt_bytes, &ImportOptions::default())
            .expect("import minimal odt");
        assert_eq!(imported.format, FormatId::Odt);
        assert!(imported.lossy_source);

        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert_eq!(
            import_odt_to_package(
                b"",
                &ImportOptions {
                    cancel: cancelled.clone(),
                    ..ImportOptions::default()
                }
            )
            .unwrap_err(),
            IoError::Cancelled
        );
        assert_eq!(
            export_document_to_odt(
                &ctx,
                &ExportOptions {
                    cancel: cancelled,
                    ..ExportOptions::default()
                }
            )
            .unwrap_err(),
            IoError::Cancelled
        );
    }
}
