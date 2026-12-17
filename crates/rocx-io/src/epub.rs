//! Pure-Rust bounded EPUB 2/3 OCF (`.epub`) importer and EPUB 3 exporter.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{Cursor, Write as _};
use std::sync::Arc;

use rocx_contracts::{EngineError, ImportWarning, ImportWarningKind, PartId, ResourceLimits};
use rocx_layout::{MAX_IMAGE_BYTES, PackageMetadata};
use rocx_store::{
    OoxmlPackage, RawXmlElement, RawXmlNode, StoreError, WarningCollector, is_ole2_compound_binary,
    normalize_part_name, part_name_key, read_xml_bounded, read_zip_bounded,
    resolve_internal_target,
};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, System, ZipWriter};

use crate::html::{
    HtmlBlock, HtmlDocAst, HtmlExportBundle, HtmlExportChapter, HtmlInline, HtmlListDef, HtmlPara,
    HtmlParseBudget, HtmlResolvedImage, build_ooxml_zip_from_html_ast, escape_clean_xml,
    escape_clean_xml_attr, export_package_to_html_bundle, parse_xhtml_fragment_with_budget,
    shared_css_rules,
};
use crate::limits::{MAX_EPUB_BYTES, MAX_EPUB_CHAPTERS};
use crate::{
    CancellationToken, DocumentExporter, DocumentImporter, ExportArtifact, ExportContext,
    ExportOptions, FormatId, ImportOptions, ImportResult, IoError,
};

const EPUB_MIME: &str = "application/epub+zip";
const OPF_MEDIA_TYPE: &str = "application/oebps-package+xml";
const CONTAINER_NS: &str = "urn:oasis:names:tc:opendocument:xmlns:container";
const OPF_NS: &str = "http://www.idpf.org/2007/opf";
const DC_NS: &str = "http://purl.org/dc/elements/1.1/";
const XHTML_NS: &str = "http://www.w3.org/1999/xhtml";
const EPUB_OPS_NS: &str = "http://www.idpf.org/2007/ops";

const ZIP_LOCAL_HEADER_FIXED_LEN: usize = 30;
const MAX_SNIFF_EXTRA_LEN: usize = 1_024;
const MIMETYPE_NAME: &[u8] = b"mimetype";

/// Lossy EPUB 2/3 (`.epub`) OCF codec.
#[derive(Debug, Clone, Copy, Default)]
pub struct EpubCodec;

impl DocumentImporter for EpubCodec {
    fn format(&self) -> FormatId {
        FormatId::Epub
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        import_epub_to_package(bytes, opts)
    }
}

impl DocumentExporter for EpubCodec {
    fn format(&self) -> FormatId {
        FormatId::Epub
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn export(
        &self,
        ctx: &ExportContext<'_>,
        opts: &ExportOptions,
    ) -> Result<ExportArtifact, IoError> {
        export_document_to_epub(ctx, opts)
    }
}

mod ocf_epub_zip;
pub(crate) use self::ocf_epub_zip::sniff_epub_zip_magic;
pub use self::ocf_epub_zip::{export_document_to_epub, import_epub_to_package};
#[cfg(test)]
use self::ocf_epub_zip::{
    parse_and_merge_chapters, render_epub_chapter_xhtml, render_epub_nav_xhtml,
};

// ---------------------------------------------------------------------------
// EPUB OCF Container & OPF Package Parsing
// ---------------------------------------------------------------------------

struct OpfManifestItem {
    part_id: PartId,
    is_nav: bool,
}

struct OpfSpineItem {
    idref: String,
    linear: bool,
}

struct ParsedOpf {
    title: Option<String>,
    author: Option<String>,
    lang: Option<String>,
    manifest: BTreeMap<String, OpfManifestItem>,
    spine: Vec<OpfSpineItem>,
}

#[cfg(test)]
mod tests;
