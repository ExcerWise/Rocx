use rocx_contracts::ResourceLimits;
use rocx_store::OoxmlPackage;

use super::{
    CodecCapabilities, DocumentExporter, DocumentImporter, ExportArtifact, ExportContext,
    ExportOptions, FormatId, FormatRegistry, ImportOptions, ImportResult,
};
use crate::{CancellationToken, IoError};

const OLE2_MAGIC: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0x00, 0x00];
const ZIP_MAGIC: &[u8] = b"PK\x03\x04\x14\x00\x00\x00";

#[test]
fn detect_format_handles_docm_and_dotm_hints_and_ole2() {
    let registry = FormatRegistry::new();
    assert_eq!(
        registry.detect_format(ZIP_MAGIC, Some(".DOCM"), None),
        Some(FormatId::Docm)
    );
    assert_eq!(
        registry.detect_format(ZIP_MAGIC, Some(".DOTM"), None),
        Some(FormatId::Dotm)
    );
    assert_eq!(
        registry.detect_format(
            ZIP_MAGIC,
            None,
            Some("application/vnd.ms-word.document.macroEnabled.12")
        ),
        Some(FormatId::Docm)
    );
    assert_eq!(
        registry.detect_format(
            ZIP_MAGIC,
            None,
            Some("application/vnd.ms-word.template.macroEnabled.12")
        ),
        Some(FormatId::Dotm)
    );
    assert_eq!(
        registry.detect_format(OLE2_MAGIC, Some("docm"), None),
        Some(FormatId::Docm)
    );
    assert_eq!(
        registry.detect_format(OLE2_MAGIC, Some("dotm"), None),
        Some(FormatId::Dotm)
    );
}

#[test]
fn detect_format_prefers_magic_bytes_and_handles_ole2() {
    let registry = FormatRegistry::new();

    assert_eq!(
        registry.detect_format(ZIP_MAGIC, None, None),
        Some(FormatId::Docx)
    );
    assert_eq!(
        registry.detect_format(ZIP_MAGIC, Some(".DOTX"), None),
        Some(FormatId::Dotx)
    );
    assert_eq!(
        registry.detect_format(
            ZIP_MAGIC,
            None,
            Some("application/vnd.openxmlformats-officedocument.wordprocessingml.template")
        ),
        Some(FormatId::Dotx)
    );
    assert_eq!(
        registry.detect_format(ZIP_MAGIC, Some("md"), Some("text/markdown")),
        Some(FormatId::Docx),
        "ZIP magic wins over a Markdown hint"
    );

    assert_eq!(
        registry.detect_format(OLE2_MAGIC, Some("docx"), None),
        Some(FormatId::Docx),
        "OLE2 with a docx hint routes to the Docx importer for encrypted rejection"
    );
    assert_eq!(
        registry.detect_format(
            OLE2_MAGIC,
            None,
            Some("application/vnd.openxmlformats-officedocument.wordprocessingml.template")
        ),
        Some(FormatId::Dotx)
    );
    assert_eq!(
        registry.detect_format(OLE2_MAGIC, Some("odt"), None),
        Some(FormatId::Odt),
        "OLE2 with an odt hint routes to the Odt importer for encrypted rejection"
    );
    assert_eq!(
        registry.detect_format(OLE2_MAGIC, None, Some(super::ODT_MIME)),
        Some(FormatId::Odt)
    );
    assert_eq!(registry.detect_format(OLE2_MAGIC, None, None), None);
    assert_eq!(registry.detect_format(OLE2_MAGIC, Some("md"), None), None);
    assert_eq!(registry.detect_format(OLE2_MAGIC, Some("pdf"), None), None);

    assert_eq!(
        registry.detect_format(b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n", None, None),
        Some(FormatId::Pdf)
    );
    assert_eq!(
        registry.detect_format(b"%PDF-1.7\n", Some("docx"), None),
        Some(FormatId::Pdf),
        "PDF magic wins over a docx hint"
    );
    assert_eq!(
        registry.detect_format(b"\xEF\xBB\xBF%PDF-1.7\n", None, None),
        Some(FormatId::Pdf),
        "UTF-8 BOM before PDF magic is accepted"
    );
    let mut junk_pdf = vec![b'%'; 128];
    junk_pdf.extend_from_slice(b"%PDF-1.5\n");
    assert_eq!(
        registry.detect_format(&junk_pdf, Some("pdf"), None),
        Some(FormatId::Pdf),
        "leading header junk within 1024 bytes is accepted with a pdf hint"
    );
    let mut too_far_pdf = vec![b' '; 1_024];
    too_far_pdf.extend_from_slice(b"%PDF-1.5\n");
    assert_eq!(
        registry.detect_format(&too_far_pdf, Some("pdf"), None),
        None,
        "PDF magic beyond 1024-byte prefix is rejected"
    );

    let markdown = "# Title\n\nSome *text* \u{2014} caf\u{e9}.\n".as_bytes();
    assert_eq!(
        registry.detect_format(markdown, Some("md"), None),
        Some(FormatId::Markdown)
    );
    assert_eq!(
        registry.detect_format(markdown, Some("Markdown"), None),
        Some(FormatId::Markdown)
    );
    assert_eq!(
        registry.detect_format(markdown, None, Some("Text/Markdown; charset=utf-8")),
        Some(FormatId::Markdown)
    );
    assert_eq!(registry.detect_format(markdown, None, None), None);
    assert_eq!(registry.detect_format(markdown, Some("pdf"), None), None);
    assert_eq!(
        registry.detect_format(&[0xFF, 0xFE, 0x00, 0x23], Some("md"), None),
        None,
        "non-UTF-8 bytes are never Markdown"
    );
    assert_eq!(
        registry.detect_format(&[], Some("md"), None),
        Some(FormatId::Markdown)
    );
    assert_eq!(registry.detect_format(&[], None, None), None);
}

#[test]
fn detect_format_sniffs_rtf_and_validates_txt_html_hints() {
    let registry = FormatRegistry::new();

    assert_eq!(
        registry.detect_format(b"{\\rtf1\\ansi Hello}", None, None),
        Some(FormatId::Rtf)
    );
    assert_eq!(
        registry.detect_format(b"  \r\n\t{\\rtf1\\ansi Hello}", Some("txt"), None),
        Some(FormatId::Rtf),
        "RTF prefix wins over txt extension hint"
    );
    assert_eq!(
        registry.detect_format(b"plain text without rtf header", Some("rtf"), None),
        None
    );

    assert_eq!(
        registry.detect_format(b"Hello UTF-8", Some("txt"), None),
        Some(FormatId::PlainText)
    );
    assert_eq!(
        registry.detect_format(b"Hello MIME", None, Some("text/plain; charset=utf-8")),
        Some(FormatId::PlainText)
    );
    assert_eq!(
        registry.detect_format(&[0xFF, 0xFE, b'H', 0x00], Some(".TXT"), None),
        Some(FormatId::PlainText)
    );
    assert_eq!(
        registry.detect_format(&[0xFE, 0xFF, 0x00, b'H'], Some("txt"), None),
        Some(FormatId::PlainText)
    );
    assert_eq!(
        registry.detect_format(&[0x80, 0x81, 0xFF], Some("txt"), None),
        None
    );

    assert_eq!(
        registry.detect_format(
            b"<!DOCTYPE html><html><body>Hi</body></html>",
            Some("html"),
            None
        ),
        Some(FormatId::Html)
    );
    assert_eq!(
        registry.detect_format(b"<p>Hi</p>", Some(".HTM"), None),
        Some(FormatId::Html)
    );
    assert_eq!(
        registry.detect_format(b"<html></html>", None, Some("Text/HTML; charset=utf-8")),
        Some(FormatId::Html)
    );
    assert_eq!(
        registry.detect_format(&[0xFF, 0xFE, 0x3C, 0x00], Some("html"), None),
        Some(FormatId::Html),
        "UTF-16LE BOM HTML is accepted"
    );
    assert_eq!(
        registry.detect_format(b"Hello \x93win1252\x94", Some("txt"), None),
        Some(FormatId::PlainText)
    );
    assert_eq!(
        registry.detect_format(
            b"<html><meta charset=\"windows-1251\"><p>\xCF\xF0\xE8\xE2\xE5\xF2</p></html>",
            Some("html"),
            None
        ),
        Some(FormatId::Html)
    );
    assert_eq!(
        registry.detect_format(&[0x80, 0x81, 0xFF], Some("html"), None),
        None
    );
}

#[test]
fn builtin_registry_supports_txt_and_rtf_round_trip() {
    let registry = FormatRegistry::with_builtin_codecs();
    for fmt in [FormatId::PlainText, FormatId::Rtf] {
        let caps = registry.capabilities(&fmt);
        assert!(caps.can_import);
        assert!(caps.can_export);
        assert!(caps.lossy_import);
        assert!(caps.lossy_export);
    }

    let pkg = OoxmlPackage::new_blank();
    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let rtf_art = registry
        .export_bytes(&FormatId::Rtf, &ctx, &ExportOptions::default())
        .expect("export rtf");
    assert_eq!(
        registry.detect_format(&rtf_art.bytes, None, None),
        Some(FormatId::Rtf)
    );
    let rtf_in = registry
        .import_with_auto_detect(&rtf_art.bytes, None, None, &ImportOptions::default())
        .expect("import rtf");
    assert_eq!(rtf_in.format, FormatId::Rtf);

    let txt_art = registry
        .export_bytes(&FormatId::PlainText, &ctx, &ExportOptions::default())
        .expect("export txt");
    let txt_in = registry
        .import_with_auto_detect(&txt_art.bytes, Some("txt"), None, &ImportOptions::default())
        .expect("import txt");
    assert_eq!(txt_in.format, FormatId::PlainText);
}

#[test]
fn format_id_metadata_is_stable() {
    assert_eq!(FormatId::Docx.as_str(), "docx");
    assert_eq!(FormatId::Dotx.default_extension(), "dotx");
    assert_eq!(FormatId::Odt.as_str(), "odt");
    assert_eq!(FormatId::Odt.default_extension(), "odt");
    assert_eq!(
        FormatId::Odt.mime_type(),
        "application/vnd.oasis.opendocument.text"
    );
    assert_eq!(FormatId::Markdown.default_extension(), "md");
    assert_eq!(FormatId::Pdf.mime_type(), "application/pdf");
    assert_eq!(FormatId::Rtf.as_str(), "rtf");
    assert_eq!(FormatId::Rtf.default_extension(), "rtf");
    assert_eq!(FormatId::Rtf.mime_type(), "application/rtf");
    assert_eq!(FormatId::PlainText.as_str(), "txt");
    assert_eq!(FormatId::PlainText.default_extension(), "txt");
    assert_eq!(FormatId::PlainText.mime_type(), "text/plain");
    assert_eq!(FormatId::Html.as_str(), "html");
    assert_eq!(FormatId::Html.default_extension(), "html");
    assert_eq!(FormatId::Html.mime_type(), "text/html");
    assert_eq!(FormatId::Epub.as_str(), "epub");
    assert_eq!(FormatId::Epub.default_extension(), "epub");
    assert_eq!(FormatId::Epub.mime_type(), "application/epub+zip");
    assert_eq!(
        FormatId::Docx.mime_type(),
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    );
    let fb2 = FormatId::Custom("fb2".into());
    assert_eq!(fb2.as_str(), "fb2");
    assert_eq!(fb2.default_extension(), "fb2");
    assert_eq!(fb2.mime_type(), "application/octet-stream");
    assert!(FormatId::Docx < FormatId::Custom("a".into()));
}

#[test]
fn builtin_odt_detection_sniffs_zip_magic_and_falls_back_to_hints() {
    let registry = FormatRegistry::new();
    let odt_zip = crate::odt::package::write_odt_zip(
        &[crate::odt::package::OdtWriteEntry {
            path: "content.xml",
            bytes: b"<office:document-content/>",
            media_type: "text/xml",
        }],
        &ResourceLimits::DEFAULT,
        &CancellationToken::new(),
    )
    .expect("write odt zip");

    assert_eq!(
        registry.detect_format(&odt_zip, None, None),
        Some(FormatId::Odt),
        "entry-0 uncompressed mimetype identifies ODT without hints"
    );
    assert_eq!(
        registry.detect_format(&odt_zip, Some("docx"), None),
        Some(FormatId::Odt),
        "ODT magic signature wins over a docx extension hint"
    );
    assert_eq!(
        registry.detect_format(ZIP_MAGIC, Some("odt"), None),
        Some(FormatId::Odt)
    );
    assert_eq!(
        registry.detect_format(ZIP_MAGIC, Some(".ODT"), None),
        Some(FormatId::Odt)
    );
    assert_eq!(
        registry.detect_format(
            ZIP_MAGIC,
            None,
            Some("Application/Vnd.Oasis.Opendocument.Text; charset=utf-8")
        ),
        Some(FormatId::Odt)
    );
    assert_eq!(
        registry.detect_format(b"plain text", Some("odt"), None),
        None,
        "non-ZIP payload is never ODT"
    );
}

#[test]
fn hwpx_format_id_metadata_is_stable() {
    assert_eq!(FormatId::Hwpx.as_str(), "hwpx");
    assert_eq!(FormatId::Hwpx.default_extension(), "hwpx");
    assert_eq!(FormatId::Hwpx.mime_type(), "application/hwp+zip");
}

#[test]
fn builtin_hwpx_detection_sniffs_zip_magic_and_falls_back_to_hints() {
    use std::io::{Cursor, Write as _};
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    let registry = FormatRegistry::new();
    let hwpx_zip = crate::hwpx::package::write_hwpx_zip(
        &[
            crate::hwpx::package::HwpxWriteEntry {
                path: "Contents/header.xml",
                bytes: b"<hh:head/>",
                media_type: "application/xml",
            },
            crate::hwpx::package::HwpxWriteEntry {
                path: "Contents/section0.xml",
                bytes: b"<hs:sec/>",
                media_type: "application/xml",
            },
        ],
        &ResourceLimits::DEFAULT,
        &CancellationToken::new(),
    )
    .expect("write hwpx zip");

    assert_eq!(
        registry.detect_format(&hwpx_zip, None, None),
        Some(FormatId::Hwpx),
        "entry-0 uncompressed mimetype identifies HWPX without hints"
    );
    assert_eq!(
        registry.detect_format(&hwpx_zip, Some("docx"), None),
        Some(FormatId::Hwpx),
        "HWPX magic signature wins over a docx extension hint"
    );

    // Deflated mimetype HWPX with .hwpx extension or MIME hint detects as Hwpx
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        writer.start_file("mimetype", opts).expect("start_file");
        writer
            .write_all(crate::hwpx::package::HWPX_MIME.as_bytes())
            .expect("write_all");
        writer
            .start_file("Contents/header.xml", opts)
            .expect("start_file");
        writer.write_all(b"<hh:head/>").expect("write_all");
        writer.finish().expect("finish");
    }
    let deflated_hwpx = cursor.into_inner();

    assert_eq!(
        registry.detect_format(&deflated_hwpx, Some(".HWPX"), None),
        Some(FormatId::Hwpx)
    );
    assert_eq!(
        registry.detect_format(
            &deflated_hwpx,
            None,
            Some("Application/Hwp+Zip; charset=utf-8")
        ),
        Some(FormatId::Hwpx)
    );
    assert_eq!(
        registry.detect_format(&deflated_hwpx, None, None),
        Some(FormatId::Docx),
        "ZIP with deflated mimetype and no HWPX hint falls back to Docx"
    );
    assert_eq!(
        registry.detect_format(b"plain text", Some("hwpx"), None),
        None,
        "non-ZIP payload is never HWPX"
    );
    assert_eq!(
        registry.detect_format(OLE2_MAGIC, Some("hwpx"), None),
        Some(FormatId::Hwpx),
        "OLE2 with an hwpx hint routes to the Hwpx importer for encrypted rejection"
    );
    assert_eq!(
        registry.detect_format(OLE2_MAGIC, None, Some(super::HWPX_MIME)),
        Some(FormatId::Hwpx)
    );
}

#[test]
fn cancellation_token_aborts_cleanly() {
    let token = CancellationToken::new();
    let shared = token.clone();

    assert!(!token.is_cancelled());
    assert_eq!(token.check(), Ok(()));

    shared.cancel();

    assert!(token.is_cancelled());
    assert_eq!(token.check(), Err(IoError::Cancelled));

    let registry = FormatRegistry::new();
    let opts = ImportOptions {
        cancel: token,
        ..ImportOptions::default()
    };
    let err = registry
        .import_bytes(&FormatId::Docx, b"PK\x03\x04", &opts)
        .expect_err("cancelled token aborts before importer lookup");
    assert_eq!(err, IoError::Cancelled);
}

struct Fb2Codec;

impl DocumentImporter for Fb2Codec {
    fn format(&self) -> FormatId {
        FormatId::Custom("fb2".into())
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        opts.cancel.check()?;

        if !bytes.starts_with(b"FB2") {
            return Err(IoError::InvalidInput("not a synthetic fb2".to_owned()));
        }

        Ok(ImportResult {
            package: OoxmlPackage::new_blank(),
            format: DocumentImporter::format(self),
            warnings: Vec::new(),
            lossy_source: true,
        })
    }
}

impl DocumentExporter for Fb2Codec {
    fn format(&self) -> FormatId {
        FormatId::Custom("fb2".into())
    }

    fn export(
        &self,
        ctx: &ExportContext<'_>,
        opts: &ExportOptions,
    ) -> Result<ExportArtifact, IoError> {
        opts.cancel.check()?;

        let mut bytes = b"FB2".to_vec();
        bytes.extend_from_slice(&ctx.package.to_bytes()?);

        Ok(ExportArtifact {
            bytes,
            format: DocumentExporter::format(self),
            warnings: Vec::new(),
            diagnostics: rocx_contracts::FidelityDiagnostics::new(),
            sidecar_media: Vec::new(),
        })
    }
}

#[test]
fn custom_importer_and_exporter_plug_into_registry() {
    let fb2 = FormatId::Custom("fb2".into());
    let mut registry = FormatRegistry::new();

    assert_eq!(registry.capabilities(&fb2), CodecCapabilities::default());
    assert!(matches!(
        registry.import_bytes(&fb2, b"FB2", &ImportOptions::default()),
        Err(IoError::UnsupportedFormat(name)) if name == "fb2"
    ));

    registry.register_importer(Box::new(Fb2Codec));
    registry.register_exporter(Box::new(Fb2Codec));

    assert_eq!(
        registry.capabilities(&fb2),
        CodecCapabilities {
            can_import: true,
            can_export: true,
            lossy_import: true,
            lossy_export: false,
        }
    );
    assert_eq!(registry.importer_formats().collect::<Vec<_>>(), vec![&fb2]);
    assert_eq!(registry.exporter_formats().collect::<Vec<_>>(), vec![&fb2]);

    let package = OoxmlPackage::new_blank();
    let ctx = ExportContext {
        package: &package,
        layout: None,
        fonts: None,
    };
    let artifact = registry
        .export_bytes(&fb2, &ctx, &ExportOptions::default())
        .expect("custom exporter runs");
    assert_eq!(artifact.format, fb2);
    assert!(artifact.bytes.starts_with(b"FB2"));

    assert_eq!(
        registry.detect_format(&artifact.bytes, Some("FB2"), None),
        Some(fb2.clone()),
        "registered custom extension is detected"
    );
    let imported = registry
        .import_with_auto_detect(
            &artifact.bytes,
            Some("fb2"),
            None,
            &ImportOptions::default(),
        )
        .expect("auto-detected custom import");
    assert_eq!(imported.format, fb2);
    assert!(imported.lossy_source);

    assert!(matches!(
        registry.import_with_auto_detect(b"???", None, None, &ImportOptions::default()),
        Err(IoError::UnsupportedFormat(_))
    ));
    assert!(matches!(
        registry.export_bytes(&FormatId::Pdf, &ctx, &ExportOptions::default()),
        Err(IoError::UnsupportedFormat(name)) if name == "pdf"
    ));
}

/// Importer that declares detection metadata: extensions, MIME types, and a byte signature.
struct SniffingImporter {
    id: &'static str,
    extensions: &'static [&'static str],
    mime_types: &'static [&'static str],
    signature: Option<(usize, &'static [u8])>,
}

impl DocumentImporter for SniffingImporter {
    fn format(&self) -> FormatId {
        FormatId::Custom(self.id.into())
    }

    fn extensions(&self) -> &[&str] {
        self.extensions
    }

    fn mime_types(&self) -> &[&str] {
        self.mime_types
    }

    fn sniff(&self, bytes: &[u8]) -> bool {
        self.signature.is_some_and(|(offset, expected)| {
            bytes.get(offset..offset + expected.len()) == Some(expected)
        })
    }

    fn import(&self, _bytes: &[u8], _opts: &ImportOptions) -> Result<ImportResult, IoError> {
        Ok(ImportResult {
            package: OoxmlPackage::new_blank(),
            format: self.format(),
            warnings: Vec::new(),
            lossy_source: true,
        })
    }
}

const FB2_MIME: &str = "application/x-fictionbook+xml";

fn fb2_importer() -> SniffingImporter {
    SniffingImporter {
        id: "fb2",
        extensions: &["fb2", ".fbz"],
        mime_types: &[FB2_MIME],
        signature: Some((30, b"mimetypeapplication/x-fictionbook+xml")),
    }
}

fn fb2_bytes() -> Vec<u8> {
    let mut bytes = ZIP_MAGIC.to_vec();
    bytes.resize(30, 0);
    bytes.extend_from_slice(b"mimetype");
    bytes.extend_from_slice(FB2_MIME.as_bytes());
    bytes
}

#[test]
fn custom_zip_codec_wins_detection_by_signature_mime_and_extension() {
    let fb2 = FormatId::Custom("fb2".into());
    let mut registry = FormatRegistry::new();

    assert_eq!(
        registry.detect_format(&fb2_bytes(), None, None),
        Some(FormatId::Docx),
        "without the codec, any ZIP is docx"
    );

    registry.register_importer(Box::new(fb2_importer()));

    assert_eq!(
        registry.detect_format(&fb2_bytes(), None, None),
        Some(fb2.clone()),
        "signature wins over the built-in ZIP rule"
    );
    assert_eq!(
        registry.detect_format(&fb2_bytes(), Some("docx"), None),
        Some(fb2.clone()),
        "a matching signature wins over a docx hint"
    );
    assert_eq!(
        registry.detect_format(ZIP_MAGIC, None, Some("Application/X-FictionBook+Xml; x=1")),
        Some(fb2.clone()),
        "declared MIME type routes a plain ZIP to the codec"
    );
    assert_eq!(
        registry.detect_format(ZIP_MAGIC, None, None),
        Some(FormatId::Docx),
        "a ZIP without the signature or a hint stays docx"
    );
    assert_eq!(
        registry.detect_format(ZIP_MAGIC, Some("dotx"), Some(FB2_MIME)),
        Some(FormatId::Dotx),
        "the built-in extension still wins over a custom MIME type"
    );
}

#[test]
fn custom_codec_claims_several_extensions() {
    let fb2 = FormatId::Custom("fb2".into());
    let mut registry = FormatRegistry::new();
    registry.register_importer(Box::new(fb2_importer()));

    for ext in ["fb2", ".FB2", "fbz", ".Fbz"] {
        assert_eq!(
            registry.detect_format(ZIP_MAGIC, Some(ext), None),
            Some(fb2.clone()),
            "extension {ext} routes to the fb2 codec"
        );
    }

    assert_eq!(
        registry.detect_format(ZIP_MAGIC, Some("docx"), None),
        Some(FormatId::Docx)
    );
}

#[test]
fn custom_ole2_codec_is_detected_by_its_extension_hint() {
    let custom_ole2 = FormatId::Custom("pub".into());
    let mut registry = FormatRegistry::new();
    registry.register_importer(Box::new(SniffingImporter {
        id: "pub",
        extensions: &["pub", "puz"],
        mime_types: &["application/vnd.ms-publisher"],
        signature: None,
    }));

    assert_eq!(
        registry.detect_format(OLE2_MAGIC, Some("pub"), None),
        Some(custom_ole2.clone())
    );
    assert_eq!(
        registry.detect_format(OLE2_MAGIC, Some(".PUZ"), None),
        Some(custom_ole2.clone())
    );
    assert_eq!(
        registry.detect_format(OLE2_MAGIC, None, Some("application/vnd.ms-publisher")),
        Some(custom_ole2)
    );
    assert_eq!(
        registry.detect_format(OLE2_MAGIC, Some("doc"), None),
        Some(FormatId::Doc),
        "built-in binary .doc routing wins"
    );
    assert_eq!(
        registry.detect_format(OLE2_MAGIC, None, Some("application/msword")),
        Some(FormatId::Doc)
    );
    assert_eq!(
        registry.detect_format(OLE2_MAGIC, Some("docx"), None),
        Some(FormatId::Docx),
        "built-in encrypted docx routing is unchanged"
    );
    assert_eq!(registry.detect_format(OLE2_MAGIC, None, None), None);
    assert_eq!(registry.detect_format(OLE2_MAGIC, Some("md"), None), None);
}

#[test]
fn builtin_registry_exports_and_imports_odt_package() {
    let registry = FormatRegistry::with_builtin_codecs();
    let caps = registry.capabilities(&FormatId::Odt);
    assert!(caps.can_import);
    assert!(caps.can_export);
    assert!(caps.lossy_import);
    assert!(caps.lossy_export);

    let pkg = OoxmlPackage::new_blank();
    let artifact = registry
        .export_bytes(
            &FormatId::Odt,
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("registry export odt");
    assert_eq!(artifact.format, FormatId::Odt);

    assert_eq!(
        registry.detect_format(&artifact.bytes, None, None),
        Some(FormatId::Odt)
    );
    let imported = registry
        .import_bytes(&FormatId::Odt, &artifact.bytes, &ImportOptions::default())
        .expect("registry import odt");
    assert_eq!(imported.format, FormatId::Odt);
    assert!(imported.lossy_source);
}

#[test]
fn builtin_registry_exports_and_imports_hwpx_package() {
    let registry = FormatRegistry::with_builtin_codecs();
    let caps = registry.capabilities(&FormatId::Hwpx);
    assert!(caps.can_import);
    assert!(caps.can_export);
    assert!(caps.lossy_import);
    assert!(caps.lossy_export);

    let pkg = OoxmlPackage::new_blank();
    let artifact = registry
        .export_bytes(
            &FormatId::Hwpx,
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("registry export hwpx");
    assert_eq!(artifact.format, FormatId::Hwpx);
    assert_eq!(
        registry.detect_format(&artifact.bytes, None, None),
        Some(FormatId::Hwpx)
    );

    let imported = registry
        .import_bytes(&FormatId::Hwpx, &artifact.bytes, &ImportOptions::default())
        .expect("registry import hwpx");
    assert_eq!(imported.format, FormatId::Hwpx);
    assert!(imported.lossy_source);
}

#[test]
fn html_and_epub_round_trip_chapters_tables_lists_and_embedded_images() {
    use rocx_contracts::PartId;
    use rocx_store::{
        WML_NS, ensure_raw_part, project_final_paragraph_text, write_zip_deterministic,
    };

    let png_2x2 = {
        use image::codecs::png::PngEncoder;
        use image::{ExtendedColorType, ImageEncoder as _};
        let mut out = Vec::new();
        let pixels = [
            255u8, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ];
        PngEncoder::new(&mut out)
            .write_image(&pixels, 2, 2, ExtendedColorType::Rgba8)
            .expect("encode 2x2 png");
        out
    };

    let registry = FormatRegistry::with_builtin_codecs();
    for fmt in [FormatId::Html, FormatId::Epub] {
        let caps = registry.capabilities(&fmt);
        assert!(caps.can_import);
        assert!(caps.can_export);
        assert!(caps.lossy_import);
        assert!(caps.lossy_export);
    }

    let ct = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/word/numbering.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"/></Types>"#;
    let root_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#;
    let doc_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/numbering" Target="numbering.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink" Target="https://example.com" TargetMode="External"/><Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/tiny.png"/></Relationships>"#;
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style></w:styles>"#
    );
    let numbering = format!(
        r#"<w:numbering xmlns:w="{WML_NS}"><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/><w:lvlText w:val="•"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter A</w:t></w:r></w:p>
                <w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>Item 1</w:t></w:r></w:p>
                <w:p><w:hyperlink r:id="rId3"><w:r><w:t>Site</w:t></w:r></w:hyperlink></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="3000"/><w:gridCol w:w="3000"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>C1</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>C2</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter B</w:t></w:r></w:p>
                <w:p><w:r><w:drawing><wp:inline><wp:extent cx="19050" cy="19050"/><wp:docPr id="1" name="Pic"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="1" name="Pic"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId4"/></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="19050" cy="19050"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
                <w:sectPr/>
            </w:body></w:document>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/numbering.xml".to_owned(), numbering.as_bytes()),
        ("word/media/tiny.png".to_owned(), png_2x2.as_slice()),
    ])
    .expect("write docx");
    let mut pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("parse")
        .0;
    let _ = ensure_raw_part(
        &mut pkg,
        PartId::new("word/media/tiny.png").expect("id"),
        "image/png",
        png_2x2.clone(),
    );

    let ctx = ExportContext {
        package: &pkg,
        layout: None,
        fonts: None,
    };
    let html_art = registry
        .export_bytes(&FormatId::Html, &ctx, &ExportOptions::default())
        .expect("export html");
    let epub_art_a = registry
        .export_bytes(&FormatId::Epub, &ctx, &ExportOptions::default())
        .expect("export epub a");
    let epub_art_b = registry
        .export_bytes(&FormatId::Epub, &ctx, &ExportOptions::default())
        .expect("export epub b");
    assert_eq!(epub_art_a.bytes, epub_art_b.bytes);

    assert_eq!(
        registry.detect_format(&epub_art_a.bytes, None, None),
        Some(FormatId::Epub),
        "detect_format must sniff EPUB entry-0 mimetype without hints"
    );
    assert_eq!(
        registry.detect_format(&epub_art_a.bytes, Some("docx"), None),
        Some(FormatId::Epub),
        "EPUB magic wins over docx hint"
    );
    assert_eq!(
        registry.detect_format(ZIP_MAGIC, Some("epub"), None),
        Some(FormatId::Epub)
    );
    assert_eq!(
        registry.detect_format(&html_art.bytes, Some("htm"), None),
        Some(FormatId::Html)
    );

    for (fmt, payload, ext) in [
        (FormatId::Html, &html_art.bytes, Some("html")),
        (FormatId::Epub, &epub_art_a.bytes, None),
    ] {
        let imported = registry
            .import_with_auto_detect(payload, ext, None, &ImportOptions::default())
            .expect("re-import");
        assert_eq!(imported.format, fmt);
        assert!(
            imported
                .package
                .raw_parts()
                .iter()
                .any(|(id, b)| id.as_str().starts_with("word/media/") && b == &png_2x2)
        );
        let texts: Vec<String> = imported
            .package
            .main_part()
            .root
            .children
            .iter()
            .filter_map(|n| n.as_element())
            .flat_map(|b| b.children.iter())
            .filter_map(|n| n.as_element())
            .filter(|e| e.is_wml("p"))
            .map(|p| project_final_paragraph_text(p))
            .collect();
        assert!(texts.iter().any(|t| t.contains("Chapter A")));
        assert!(texts.iter().any(|t| t.contains("Chapter B")));
        assert!(texts.iter().any(|t| t.contains("Item 1")));
    }
}

#[test]
fn html_and_epub_reject_xss_remote_fetch_encryption_and_zip_traversal() {
    use std::io::{Cursor, Write as _};
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    let registry = FormatRegistry::with_builtin_codecs();

    let html = br#"<html><body><script>alert(1)</script><p onload="x()">Ok <a href="javascript:alert(2)">Bad</a><img src="https://evil.test/x.png" alt="Blocked"/></p></body></html>"#;
    let res = registry
        .import_with_auto_detect(html, Some("html"), None, &ImportOptions::default())
        .expect("sanitized html");
    assert!(!res.warnings.is_empty());
    assert!(res.package.raw_parts().is_empty());
    assert!(res.package.relationships().external_targets().is_empty());

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut zw = ZipWriter::new(&mut cursor);
        let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let defl = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        zw.start_file("mimetype", stored).unwrap();
        zw.write_all(b"application/epub+zip").unwrap();
        zw.start_file("META-INF/encryption.xml", defl).unwrap();
        zw.write_all(b"<encryption/>").unwrap();
        zw.start_file("META-INF/container.xml", defl).unwrap();
        zw.write_all(b"<container/>").unwrap();
        zw.finish().unwrap();
    }
    let enc_err = registry
        .import_with_auto_detect(&cursor.into_inner(), None, None, &ImportOptions::default())
        .expect_err("encrypted epub must fail");
    assert!(enc_err.is_encrypted_document());
}

#[test]
fn secret_credential_redacts_debug_and_defaults_to_none() {
    use super::SecretCredential;

    let cred = SecretCredential::new("S3cr3t-P@ssphrase!");
    assert_eq!(cred.as_str(), "S3cr3t-P@ssphrase!");
    assert!(!cred.is_empty());
    assert!(SecretCredential::new("").is_empty());

    let dbg = format!("{cred:?}");
    assert_eq!(dbg, "SecretCredential(<redacted>)");
    assert!(!dbg.contains("S3cr3t"));

    assert!(ImportOptions::default().password.is_none());
    assert!(ExportOptions::default().password.is_none());
    assert!(ImportOptions::default().security_providers.is_none());
    assert!(ExportOptions::default().security_providers.is_none());
    assert!(!ExportOptions::default().strip_digital_signatures);
}

#[test]
fn format_registry_exposes_and_updates_security_providers() {
    use std::sync::Arc;

    use rocx_contracts::{EngineError, OoxmlCryptoProvider, ResourceLimits};

    use super::{FormatRegistry, SecretCredential, SecurityProviders};

    struct StubCrypto;
    impl OoxmlCryptoProvider for StubCrypto {
        fn is_encrypted_container(&self, _bytes: &[u8]) -> bool {
            false
        }

        fn decrypt_package(
            &self,
            bytes: &[u8],
            _credential: &SecretCredential,
            _limits: &ResourceLimits,
        ) -> Result<Vec<u8>, EngineError> {
            Ok(bytes.to_vec())
        }

        fn encrypt_package(
            &self,
            package_bytes: &[u8],
            _credential: &SecretCredential,
            _limits: &ResourceLimits,
        ) -> Result<Vec<u8>, EngineError> {
            Ok(package_bytes.to_vec())
        }
    }

    let mut registry = FormatRegistry::new();
    assert!(!registry.security_providers().crypto().is_supported());
    registry
        .set_security_providers(SecurityProviders::community().with_crypto(Arc::new(StubCrypto)));
    assert!(registry.security_providers().crypto().is_supported());

    let built = FormatRegistry::with_builtin_codecs()
        .with_security_providers(SecurityProviders::community());
    assert!(!built.security_providers().crypto().is_supported());
    assert!(format!("{built:?}").contains("security_providers"));
}
