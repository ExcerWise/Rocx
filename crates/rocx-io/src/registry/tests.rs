use rocx_contracts::ResourceLimits;
use rocx_store::OoxmlPackage;

use super::{
    CodecCapabilities, DocumentExporter, DocumentImporter, ExportArtifact, ExportContext,
    ExportOptions, FormatId, FormatRegistry, ImportOptions, ImportResult,
};
use crate::{CancellationToken, IoError};

const OLE2_MAGIC: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0x00, 0x00];
const ZIP_MAGIC: &[u8] = b"PK\x03\x04\x14\x00\x00\x00";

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

mod detect_format_docm;
