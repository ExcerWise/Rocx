use rocx_contracts::ResourceLimits;
use rocx_store::OoxmlPackage;

use super::package::{
    ODF_OFFICE_NS, ODF_TEXT_NS, OdtWriteEntry, sniff_odt_zip_magic, write_odt_zip,
};
use super::{OdtCodec, export_document_to_odt, import_odt_to_package};
use crate::{
    CancellationToken, DocumentExporter, DocumentImporter, ExportContext, ExportOptions, FormatId,
    ImportOptions, IoError,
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
    let roundtrip = DocumentImporter::import(&OdtCodec, &exported.bytes, &ImportOptions::default())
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
