//! Flat OpenDocument Text (`.fodt`) single-XML codec reusing the core ODF importer/exporter.

use rocx_contracts::EngineError;
use rocx_store::{WarningCollector, is_ole2_compound_binary, read_xml_bounded};

use crate::limits::MAX_FODT_BYTES;
use crate::odt::export::export_document_to_fodt_impl;
use crate::odt::import::{build_core_properties_xml_from_doc_root, import_odf_roots};
use crate::odt::package::{ODF_OFFICE_NS, ODT_MIME, OdtRawArchive, map_store_error};
use crate::{
    DocumentExporter, DocumentImporter, ExportArtifact, ExportContext, ExportOptions, FormatId,
    ImportOptions, ImportResult, IoError,
};

/// OASIS Flat OpenDocument Text MIME type.
pub const FODT_MIME: &str = "application/vnd.oasis.opendocument.text-flat-xml";

const FODT_SNIFF_PREFIX_BYTES: usize = 4_096;
const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

/// Lossy Flat OpenDocument Text (`.fodt`) importer and exporter.
#[derive(Debug, Clone, Copy, Default)]
pub struct FodtCodec;

impl DocumentImporter for FodtCodec {
    fn format(&self) -> FormatId {
        FormatId::Fodt
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        import_fodt_to_package(bytes, opts)
    }
}

impl DocumentExporter for FodtCodec {
    fn format(&self) -> FormatId {
        FormatId::Fodt
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn export(
        &self,
        ctx: &ExportContext<'_>,
        opts: &ExportOptions,
    ) -> Result<ExportArtifact, IoError> {
        export_document_to_fodt(ctx, opts)
    }
}

/// Returns `true` when `bytes` begins with an ODF Flat XML text document signature.
#[must_use]
pub fn sniff_fodt_xml_magic(bytes: &[u8]) -> bool {
    let stripped = bytes.strip_prefix(UTF8_BOM).unwrap_or(bytes);
    let prefix = &stripped[..stripped.len().min(FODT_SNIFF_PREFIX_BYTES)];
    let Ok(head) = std::str::from_utf8(prefix) else {
        return false;
    };
    let trimmed = head.trim_start();
    if !trimmed.starts_with('<') {
        return false;
    }
    head.contains(ODF_OFFICE_NS)
        && (head.contains(r#"office:mimetype="application/vnd.oasis.opendocument.text""#)
            || head.contains(r#"office:mimetype='application/vnd.oasis.opendocument.text'"#))
}

/// Returns `true` when `bytes` looks like a Flat ODF text XML file (used with a `.fodt` hint).
#[must_use]
pub fn is_plausible_fodt_bytes(bytes: &[u8]) -> bool {
    let stripped = bytes.strip_prefix(UTF8_BOM).unwrap_or(bytes);
    let prefix = &stripped[..stripped.len().min(FODT_SNIFF_PREFIX_BYTES)];
    let Ok(head) = std::str::from_utf8(prefix) else {
        return false;
    };
    let trimmed = head.trim_start();
    if !trimmed.starts_with('<') {
        return false;
    }
    if !head.contains(ODF_OFFICE_NS)
        || !(head.contains("<office:document") || head.contains("<document"))
    {
        return false;
    }
    if let Some(pos) = head.find("office:mimetype=") {
        let rest = &head[pos + "office:mimetype=".len()..];
        let quote = rest.chars().next();
        if let Some(q @ ('"' | '\'')) = quote {
            let inner = &rest[1..];
            if let Some(end) = inner.find(q) {
                return &inner[..end] == ODT_MIME;
            }
        }
    }
    true
}

/// Decodes Flat OpenDocument Text (`.fodt`) `bytes` into a canonical OOXML package.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`], [`IoError::InvalidInput`], [`IoError::LimitExceeded`],
/// [`IoError::UnsupportedFormat`], [`IoError::Engine`], or [`IoError::Store`].
pub fn import_fodt_to_package(bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
    opts.cancel.check()?;
    if bytes.is_empty() {
        return Err(IoError::InvalidInput(
            "FODT input bytes are empty".to_owned(),
        ));
    }
    let max_bytes = opts.limits.max_package_bytes.min(MAX_FODT_BYTES);
    if bytes.len() > max_bytes {
        return Err(IoError::LimitExceeded(format!(
            "FODT input size {} exceeds cap {max_bytes}",
            bytes.len()
        )));
    }
    if is_ole2_compound_binary(bytes) {
        return Err(IoError::Engine(EngineError::EncryptedDocumentUnsupported));
    }
    if bytes.starts_with(b"PK\x03\x04") {
        return Err(IoError::UnsupportedFormat(
            "FODT input is a ZIP container rather than Flat XML".to_owned(),
        ));
    }

    let doc_root = read_xml_bounded(bytes, &opts.limits).map_err(map_store_error)?;
    if doc_root.namespace.as_str() != ODF_OFFICE_NS || doc_root.local_name.as_ref() != "document" {
        return Err(IoError::UnsupportedFormat(format!(
            "unexpected FODT root <{}>",
            doc_root.local_name
        )));
    }
    if let Some(mime) = doc_root.attributes.iter().find(|a| {
        a.local_name.as_ref() == "mimetype"
            && (a.namespace.as_str() == ODF_OFFICE_NS
                || a.namespace == rocx_store::XmlNamespace::None)
    }) {
        let trimmed = mime.value.trim();
        if !trimmed.is_empty() && trimmed != ODT_MIME {
            return Err(IoError::UnsupportedFormat(format!(
                "expected FODT text mimetype `{ODT_MIME}`, found `{trimmed}`"
            )));
        }
    }

    let meta_xml = build_core_properties_xml_from_doc_root(&doc_root)?;
    let archive = OdtRawArchive::default();
    let warnings = WarningCollector::new(opts.limits.max_warnings);

    import_odf_roots(
        &doc_root,
        None,
        meta_xml,
        &archive,
        FormatId::Fodt,
        opts,
        warnings,
    )
}

/// Encodes the canonical OOXML package in `ctx` into Flat OpenDocument Text (`.fodt`) bytes.
///
/// # Errors
///
/// Returns [`IoError::Cancelled`], [`IoError::LimitExceeded`], or [`IoError::Odt`].
pub fn export_document_to_fodt(
    ctx: &ExportContext<'_>,
    opts: &ExportOptions,
) -> Result<ExportArtifact, IoError> {
    export_document_to_fodt_impl(ctx, opts)
}

#[cfg(test)]
mod tests;
