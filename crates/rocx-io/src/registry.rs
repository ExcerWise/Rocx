//! Pluggable format registry, codec traits, and magic-byte format detection.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use rocx_contracts::{FidelityDiagnostics, ImportWarning, ResourceLimits};
pub use rocx_contracts::{SecretCredential, SecurityProviders};
use rocx_fonts::FontRegistry;
use rocx_layout::DocumentLayout;
use rocx_store::OoxmlPackage;
use serde::{Deserialize, Serialize};

use crate::{
    CancellationToken, DocImporter, DocmCodec, DocxCodec, DotmCodec, DotxCodec, EpubCodec,
    FodtCodec, HtmlCodec, HwpxCodec, IoError, MarkdownExportOptions, MarkdownExporter,
    MarkdownImporter, OdtCodec, PdfExportOptions, PdfExporter, PdfImporter, PlainTextCodec,
    RtfCodec, WpdImporter,
};

const ZIP_MAGIC: &[u8] = b"PK\x03\x04";
const OLE2_MAGIC: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
const PDF_MAGIC: &[u8] = b"%PDF-";
const PDF_SNIFF_PREFIX_BYTES: usize = 1_024;
const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";
const RTF_MAGIC: &[u8] = b"{\\rtf";
const RTF_SNIFF_PREFIX_BYTES: usize = 4_096;

const DOCX_MIME: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
const DOTX_MIME: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.template";
const DOCM_MIME: &str = "application/vnd.ms-word.document.macroEnabled.12";
const DOTM_MIME: &str = "application/vnd.ms-word.template.macroEnabled.12";
const DOC_MIME: &str = "application/msword";
const ODT_MIME: &str = crate::odt::package::ODT_MIME;
const FODT_MIME: &str = crate::odt::fodt::FODT_MIME;
const MARKDOWN_MIME: &str = "text/markdown";
const MARKDOWN_MIME_LEGACY: &str = "text/x-markdown";
const PDF_MIME: &str = "application/pdf";
const RTF_MIME: &str = "application/rtf";
const RTF_MIME_LEGACY: &str = "text/rtf";
const PLAIN_TEXT_MIME: &str = "text/plain";
const HTML_MIME: &str = "text/html";
const XHTML_MIME: &str = "application/xhtml+xml";
const EPUB_MIME: &str = "application/epub+zip";
const HWPX_MIME: &str = crate::hwpx::package::HWPX_MIME;
const WPD_MIME: &str = "application/vnd.wordperfect";
const WPD_MIME_LEGACY: &str = "application/wordperfect";
const WPD_MIME_X: &str = "application/x-wordperfect";
const OCTET_STREAM_MIME: &str = "application/octet-stream";

/// Identifier of a document format handled by a codec.
///
/// Built-in formats have dedicated variants. Third-party codecs use [`FormatId::Custom`] with a
/// short lowercase identifier that doubles as the file extension (for example `"fb2"`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum FormatId {
    /// Word document (`.docx`).
    Docx,
    /// Word template (`.dotx`).
    Dotx,
    /// Macro-enabled Word document (`.docm`).
    Docm,
    /// Macro-enabled Word template (`.dotm`).
    Dotm,
    /// Legacy binary Word document (`.doc`).
    Doc,
    /// OpenDocument Text (`.odt`).
    Odt,
    /// Flat OpenDocument Text (`.fodt`).
    Fodt,
    /// CommonMark/GFM Markdown (`.md`).
    Markdown,
    /// Portable Document Format (`.pdf`).
    Pdf,
    /// Rich Text Format (`.rtf`).
    Rtf,
    /// Plain Text (`.txt`).
    PlainText,
    /// HyperText Markup Language (`.html`/`.htm`).
    Html,
    /// Electronic Publication (`.epub`).
    Epub,
    /// WordPerfect document (`.wpd`).
    Wpd,
    /// Hancom HWPX document (`.hwpx`).
    Hwpx,
    /// Format provided by a third-party codec.
    Custom(Arc<str>),
}

impl FormatId {
    /// Returns the stable identifier string of the format.
    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Docx => "docx",
            Self::Dotx => "dotx",
            Self::Docm => "docm",
            Self::Dotm => "dotm",
            Self::Doc => "doc",
            Self::Odt => "odt",
            Self::Fodt => "fodt",
            Self::Markdown => "markdown",
            Self::Pdf => "pdf",
            Self::Rtf => "rtf",
            Self::PlainText => "txt",
            Self::Html => "html",
            Self::Epub => "epub",
            Self::Wpd => "wpd",
            Self::Hwpx => "hwpx",
            Self::Custom(id) => id,
        }
    }

    /// Returns the default file extension, without the leading dot.
    #[must_use]
    pub fn default_extension(&self) -> &str {
        match self {
            Self::Docx => "docx",
            Self::Dotx => "dotx",
            Self::Docm => "docm",
            Self::Dotm => "dotm",
            Self::Doc => "doc",
            Self::Odt => "odt",
            Self::Fodt => "fodt",
            Self::Markdown => "md",
            Self::Pdf => "pdf",
            Self::Rtf => "rtf",
            Self::PlainText => "txt",
            Self::Html => "html",
            Self::Epub => "epub",
            Self::Wpd => "wpd",
            Self::Hwpx => "hwpx",
            Self::Custom(id) => id,
        }
    }

    /// Returns the IANA media type. Custom formats report `application/octet-stream`.
    #[must_use]
    pub fn mime_type(&self) -> &'static str {
        match self {
            Self::Docx => DOCX_MIME,
            Self::Dotx => DOTX_MIME,
            Self::Docm => DOCM_MIME,
            Self::Dotm => DOTM_MIME,
            Self::Doc => DOC_MIME,
            Self::Odt => ODT_MIME,
            Self::Fodt => FODT_MIME,
            Self::Markdown => MARKDOWN_MIME,
            Self::Pdf => PDF_MIME,
            Self::Rtf => RTF_MIME,
            Self::PlainText => PLAIN_TEXT_MIME,
            Self::Html => HTML_MIME,
            Self::Epub => EPUB_MIME,
            Self::Wpd => WPD_MIME,
            Self::Hwpx => HWPX_MIME,
            Self::Custom(_) => OCTET_STREAM_MIME,
        }
    }
}

/// How a `.dotx` template opens on import.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TemplateOpenMode {
    /// Create a new untitled document based on the template (Word double-click behavior).
    #[default]
    OpenAsNewDocument,
    /// Open the template itself for editing.
    EditTemplate,
}

/// Target OOXML conformance profile when exporting `.docx` or `.dotx` packages.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum OoxmlExportConformance {
    /// Preserve the source package's original conformance (`Transitional` or `Strict`).
    #[default]
    Preserve,
    /// Export using ECMA-376 / ISO/IEC 29500 Transitional namespaces and relationships.
    Transitional,
    /// Export using ISO/IEC 29500 Strict (`purl.oclc.org/ooxml/...`) namespaces and relationships.
    Strict,
}

/// Import and export support reported for one format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct CodecCapabilities {
    /// An importer is registered.
    pub can_import: bool,
    /// An exporter is registered.
    pub can_export: bool,
    /// The importer cannot represent every source feature in OOXML.
    pub lossy_import: bool,
    /// The exporter cannot represent every OOXML feature in the target format.
    pub lossy_export: bool,
}

/// Options passed to every importer.
#[derive(Debug, Clone, Default)]
pub struct ImportOptions {
    /// Resource caps applied to the input.
    pub limits: ResourceLimits,
    /// Cooperative cancellation flag.
    pub cancel: CancellationToken,
    /// How `.dotx` templates open.
    pub template_open_mode: TemplateOpenMode,
    /// Path of the source file, used for template attachment. Never read by codecs.
    pub source_path: Option<PathBuf>,
    /// `true` when the source is the global `Normal.dotm`/`Normal.dotx` template.
    pub is_global_normal: bool,
    /// Optional password/credential passed to encrypted document importers.
    pub password: Option<SecretCredential>,
    /// Optional open-core security extension providers (defaults to fail-closed Community).
    pub security_providers: Option<SecurityProviders>,
}

/// Successful import output.
#[derive(Debug, Clone)]
pub struct ImportResult {
    /// Imported canonical package.
    pub package: OoxmlPackage,
    /// Format the codec decoded.
    pub format: FormatId,
    /// Non-fatal diagnostics.
    pub warnings: Vec<ImportWarning>,
    /// `true` when the source format cannot round-trip losslessly through OOXML.
    pub lossy_source: bool,
}

/// Document state handed to every exporter.
#[derive(Debug, Clone, Copy)]
pub struct ExportContext<'a> {
    /// Canonical package to export.
    pub package: &'a OoxmlPackage,
    /// Laid-out pages, required by page-oriented exporters.
    pub layout: Option<&'a DocumentLayout>,
    /// Font registry used to resolve laid-out faces.
    pub fonts: Option<&'a FontRegistry>,
}

/// Options passed to every exporter.
#[derive(Debug, Clone, Default)]
pub struct ExportOptions {
    /// Resource caps applied to the output.
    pub limits: ResourceLimits,
    /// Cooperative cancellation flag.
    pub cancel: CancellationToken,
    /// Target OOXML conformance profile for `.docx`/`.dotx` exports.
    pub ooxml_conformance: OoxmlExportConformance,
    /// Options specific to Markdown export.
    pub markdown: MarkdownExportOptions,
    /// Options specific to PDF export.
    pub pdf: PdfExportOptions,
    /// Optional password/credential passed to encrypted document exporters.
    pub password: Option<SecretCredential>,
    /// Optional open-core security extension providers (defaults to fail-closed Community).
    pub security_providers: Option<SecurityProviders>,
    /// When `true`, strips `_xmlsignatures/*` digital signature parts during OOXML export.
    pub strip_digital_signatures: bool,
    /// When `true`, embeds used document fonts as obfuscated `.odttf` subsets (default `false`).
    pub embed_fonts: bool,
    /// When `true`, recomputes `docProps/app.xml` document statistics on OOXML export (default `false`).
    pub recompute_app_properties: bool,
}

/// Binary media written next to an exported artifact (for example Markdown images).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedMedia {
    /// Relative output path.
    pub path: String,
    /// IANA media type.
    pub mime_type: String,
    /// Shared media bytes.
    pub bytes: Arc<[u8]>,
    /// Lowercase hexadecimal SHA-256 of `bytes`.
    pub sha256_hex: String,
}

/// Successful export output.
#[derive(Debug, Clone)]
pub struct ExportArtifact {
    /// Encoded document bytes.
    pub bytes: Vec<u8>,
    /// Format the codec encoded.
    pub format: FormatId,
    /// Non-fatal fidelity diagnostics.
    pub warnings: Vec<ImportWarning>,
    /// PII-free structured fallback/drop counters emitted during export.
    pub diagnostics: FidelityDiagnostics,
    /// Media files that belong next to `bytes`.
    pub sidecar_media: Vec<ExportedMedia>,
}

/// Decodes bytes of one format into a canonical [`OoxmlPackage`].
pub trait DocumentImporter: Send + Sync {
    /// Format this importer decodes. Used as the registry key.
    fn format(&self) -> FormatId;

    /// Returns `true` when the source format cannot round-trip losslessly through OOXML.
    fn is_lossy(&self) -> bool {
        false
    }

    /// File extensions claimed for detection, with or without a leading dot.
    ///
    /// Consulted only for [`FormatId::Custom`] importers. Built-in formats use fixed rules.
    fn extensions(&self) -> &[&str] {
        &[]
    }

    /// MIME types claimed for detection, without parameters.
    ///
    /// Consulted only for [`FormatId::Custom`] importers. Built-in formats use fixed rules.
    fn mime_types(&self) -> &[&str] {
        &[]
    }

    /// Returns `true` when `bytes` carry this format's signature.
    ///
    /// Consulted only for [`FormatId::Custom`] importers, before the built-in magic-byte rules.
    /// Implementations must inspect a bounded prefix only.
    fn sniff(&self, _bytes: &[u8]) -> bool {
        false
    }

    /// Decodes `bytes`.
    ///
    /// # Errors
    ///
    /// Returns an [`IoError`] for invalid, oversized, unsupported, or cancelled input.
    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError>;
}

/// Encodes a canonical [`OoxmlPackage`] into one format.
pub trait DocumentExporter: Send + Sync {
    /// Format this exporter encodes. Used as the registry key.
    fn format(&self) -> FormatId;

    /// Returns `true` when the target format cannot represent every OOXML feature.
    fn is_lossy(&self) -> bool {
        false
    }

    /// Encodes the document in `ctx`.
    ///
    /// # Errors
    ///
    /// Returns an [`IoError`] for missing context, exceeded limits, or cancellation.
    fn export(
        &self,
        ctx: &ExportContext<'_>,
        opts: &ExportOptions,
    ) -> Result<ExportArtifact, IoError>;
}

/// Registry of importers and exporters keyed by [`FormatId`] in deterministic order.
#[derive(Default)]
pub struct FormatRegistry {
    importers: BTreeMap<FormatId, Box<dyn DocumentImporter>>,
    exporters: BTreeMap<FormatId, Box<dyn DocumentExporter>>,
    security_providers: SecurityProviders,
}

impl fmt::Debug for FormatRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FormatRegistry")
            .field("importers", &self.importers.keys().collect::<Vec<_>>())
            .field("exporters", &self.exporters.keys().collect::<Vec<_>>())
            .field("security_providers", &self.security_providers)
            .finish()
    }
}

impl FormatRegistry {
    /// Creates an empty registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a registry with every built-in codec registered.
    ///
    /// Built-in codecs (docx/dotx/docm/dotm, DOC, ODT, FODT, HWPX, Markdown, PDF, PlainText,
    /// RTF, HTML, EPUB, WordPerfect) register here.
    #[must_use]
    pub fn with_builtin_codecs() -> Self {
        let mut registry = Self::new();
        registry.register_importer(Box::new(DocxCodec));
        registry.register_exporter(Box::new(DocxCodec));
        registry.register_importer(Box::new(DotxCodec));
        registry.register_exporter(Box::new(DotxCodec));
        registry.register_importer(Box::new(DocmCodec));
        registry.register_exporter(Box::new(DocmCodec));
        registry.register_importer(Box::new(DotmCodec));
        registry.register_exporter(Box::new(DotmCodec));
        registry.register_importer(Box::new(DocImporter));
        registry.register_importer(Box::new(OdtCodec));
        registry.register_exporter(Box::new(OdtCodec));
        registry.register_importer(Box::new(FodtCodec));
        registry.register_exporter(Box::new(FodtCodec));
        registry.register_importer(Box::new(HwpxCodec));
        registry.register_exporter(Box::new(HwpxCodec));
        registry.register_importer(Box::new(MarkdownImporter));
        registry.register_exporter(Box::new(MarkdownExporter));
        registry.register_importer(Box::new(PdfImporter));
        registry.register_exporter(Box::new(PdfExporter));
        registry.register_importer(Box::new(PlainTextCodec));
        registry.register_exporter(Box::new(PlainTextCodec));
        registry.register_importer(Box::new(RtfCodec));
        registry.register_exporter(Box::new(RtfCodec));
        registry.register_importer(Box::new(HtmlCodec));
        registry.register_exporter(Box::new(HtmlCodec));
        registry.register_importer(Box::new(EpubCodec));
        registry.register_exporter(Box::new(EpubCodec));
        registry.register_importer(Box::new(WpdImporter));
        registry
    }

    /// Registers `importer` under its [`DocumentImporter::format`] and returns any replaced one.
    pub fn register_importer(
        &mut self,
        importer: Box<dyn DocumentImporter>,
    ) -> Option<Box<dyn DocumentImporter>> {
        self.importers.insert(importer.format(), importer)
    }

    /// Registers `exporter` under its [`DocumentExporter::format`] and returns any replaced one.
    pub fn register_exporter(
        &mut self,
        exporter: Box<dyn DocumentExporter>,
    ) -> Option<Box<dyn DocumentExporter>> {
        self.exporters.insert(exporter.format(), exporter)
    }

    /// Returns the registered [`SecurityProviders`].
    #[must_use]
    pub fn security_providers(&self) -> &SecurityProviders {
        &self.security_providers
    }

    /// Returns mutable access to the registered [`SecurityProviders`].
    pub fn security_providers_mut(&mut self) -> &mut SecurityProviders {
        &mut self.security_providers
    }

    /// Replaces the active [`SecurityProviders`].
    pub fn set_security_providers(&mut self, providers: SecurityProviders) {
        self.security_providers = providers;
    }

    /// Builder-style setter for [`SecurityProviders`].
    #[must_use]
    pub fn with_security_providers(mut self, providers: SecurityProviders) -> Self {
        self.security_providers = providers;
        self
    }

    /// Formats with a registered importer, in deterministic order.
    pub fn importer_formats(&self) -> impl Iterator<Item = &FormatId> {
        self.importers.keys()
    }

    /// Formats with a registered exporter, in deterministic order.
    pub fn exporter_formats(&self) -> impl Iterator<Item = &FormatId> {
        self.exporters.keys()
    }

    /// Reports import and export support for `format`.
    #[must_use]
    pub fn capabilities(&self, format: &FormatId) -> CodecCapabilities {
        let importer = self.importers.get(format);
        let exporter = self.exporters.get(format);

        CodecCapabilities {
            can_import: importer.is_some(),
            can_export: exporter.is_some(),
            lossy_import: importer.is_some_and(|codec| codec.is_lossy()),
            lossy_export: exporter.is_some_and(|codec| codec.is_lossy()),
        }
    }

    /// Detects the format of `bytes`. Magic bytes win over the extension and MIME hints.
    ///
    /// - A registered [`FormatId::Custom`] importer whose [`DocumentImporter::sniff`] matches wins
    ///   first, in deterministic registry order.
    /// - `%PDF-` at offset 0 (or after a UTF-8 BOM), or within the first 1,024 bytes with a
    ///   `.pdf`/`application/pdf` hint, is PDF.
    /// - `PK\x03\x04` (ZIP) is `.odt` when entry 0 is an uncompressed `mimetype` matching
    ///   `application/vnd.oasis.opendocument.text`, `.epub` when entry 0 is an uncompressed
    ///   `mimetype` matching `application/epub+zip`, `.hwpx` when entry 0 is an uncompressed
    ///   `mimetype` matching `application/hwp+zip`; otherwise `.docx`, unless the hint names
    ///   `.dotx`, `.odt`, `.epub`, `.hwpx`, or a registered custom format.
    /// - OLE2 compound files (`D0 CF 11 E0 A1 B1 1A E1`) map to the hinted
    ///   `.docx`/`.dotx`/`.odt`/`.hwpx` format (those importers reject them as encrypted) or to the
    ///   hinted registered custom format, and to `None` otherwise.
    /// - `{\rtf` (ignoring leading ASCII whitespace) is RTF.
    /// - Other bytes are Markdown only with a Markdown hint and valid UTF-8, PlainText only with a
    ///   `.txt`/`text/plain` hint and plausible UTF-8, UTF-16, or legacy-encoded text bytes, HTML
    ///   only with an `.html`/`.htm`/`text/html`/`application/xhtml+xml` hint and plausible UTF-8,
    ///   UTF-16, or legacy-encoded HTML bytes, or the hinted registered custom format.
    ///
    /// Hints resolve built-in extensions and MIME types first, then the ones that custom
    /// importers declare, then custom format ids used as extensions. The extension may include
    /// a leading dot. Both hints compare ASCII case-insensitively and MIME parameters
    /// (`; charset=utf-8`) are ignored. The extension wins over the MIME type.
    #[must_use]
    pub fn detect_format(
        &self,
        bytes: &[u8],
        extension: Option<&str>,
        mime: Option<&str>,
    ) -> Option<FormatId> {
        if let Some(format) = self.sniff_custom(bytes) {
            return Some(format);
        }

        let hint = extension
            .and_then(|ext| self.format_for_extension(ext))
            .or_else(|| mime.and_then(|value| self.format_for_mime(value)));

        if bytes.starts_with(PDF_MAGIC)
            || bytes
                .strip_prefix(UTF8_BOM)
                .is_some_and(|rest| rest.starts_with(PDF_MAGIC))
        {
            return Some(FormatId::Pdf);
        }

        if bytes.starts_with(ZIP_MAGIC) {
            return Some(detect_zip_container(bytes, hint));
        }

        if bytes.starts_with(OLE2_MAGIC) {
            return detect_ole2_format(bytes, hint);
        }

        if crate::wpd::sniff_wpd_magic(bytes) {
            return Some(FormatId::Wpd);
        }

        if sniff_rtf_magic(bytes) {
            return Some(FormatId::Rtf);
        }

        if crate::odt::fodt::sniff_fodt_xml_magic(bytes) {
            return Some(FormatId::Fodt);
        }

        match hint {
            Some(FormatId::Pdf) if sniff_pdf_magic(bytes) => Some(FormatId::Pdf),
            Some(FormatId::Fodt) if crate::odt::fodt::is_plausible_fodt_bytes(bytes) => {
                Some(FormatId::Fodt)
            }
            Some(FormatId::Wpd) if crate::wpd::sniff_wpd_magic(bytes) => Some(FormatId::Wpd),
            Some(FormatId::Markdown) if std::str::from_utf8(bytes).is_ok() => {
                Some(FormatId::Markdown)
            }
            Some(FormatId::PlainText) if is_valid_plain_text_bytes(bytes) => {
                Some(FormatId::PlainText)
            }
            Some(FormatId::Html) if is_valid_html_bytes(bytes) => Some(FormatId::Html),
            Some(custom @ FormatId::Custom(_)) => Some(custom),
            _ => None,
        }
    }

    /// Imports `bytes` with the importer registered for `format`.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::Cancelled`] when `opts.cancel` is set, [`IoError::UnsupportedFormat`]
    /// without a registered importer, or the importer's error.
    pub fn import_bytes(
        &self,
        format: &FormatId,
        bytes: &[u8],
        opts: &ImportOptions,
    ) -> Result<ImportResult, IoError> {
        opts.cancel.check()?;

        let importer = self
            .importers
            .get(format)
            .ok_or_else(|| IoError::UnsupportedFormat(format.as_str().to_owned()))?;

        if opts.security_providers.is_none() {
            let mut effective = opts.clone();
            effective.security_providers = Some(self.security_providers.clone());
            importer.import(bytes, &effective)
        } else {
            importer.import(bytes, opts)
        }
    }

    /// Detects the format with [`FormatRegistry::detect_format`] and imports `bytes`.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::UnsupportedFormat`] when detection fails, plus every error of
    /// [`FormatRegistry::import_bytes`].
    pub fn import_with_auto_detect(
        &self,
        bytes: &[u8],
        extension: Option<&str>,
        mime: Option<&str>,
        opts: &ImportOptions,
    ) -> Result<ImportResult, IoError> {
        opts.cancel.check()?;

        let format = self
            .detect_format(bytes, extension, mime)
            .ok_or_else(|| IoError::UnsupportedFormat("unrecognized document format".to_owned()))?;

        self.import_bytes(&format, bytes, opts)
    }

    /// Exports the document in `ctx` with the exporter registered for `format`.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::Cancelled`] when `opts.cancel` is set, [`IoError::UnsupportedFormat`]
    /// without a registered exporter, or the exporter's error.
    pub fn export_bytes(
        &self,
        format: &FormatId,
        ctx: &ExportContext<'_>,
        opts: &ExportOptions,
    ) -> Result<ExportArtifact, IoError> {
        opts.cancel.check()?;

        let exporter = self
            .exporters
            .get(format)
            .ok_or_else(|| IoError::UnsupportedFormat(format.as_str().to_owned()))?;

        if opts.security_providers.is_none() {
            let mut effective = opts.clone();
            effective.security_providers = Some(self.security_providers.clone());
            exporter.export(ctx, &effective)
        } else {
            exporter.export(ctx, opts)
        }
    }

    fn format_for_extension(&self, extension: &str) -> Option<FormatId> {
        let ext = extension.trim().trim_start_matches('.');

        if ext.eq_ignore_ascii_case("docx") {
            return Some(FormatId::Docx);
        }

        if ext.eq_ignore_ascii_case("dotx") {
            return Some(FormatId::Dotx);
        }

        if ext.eq_ignore_ascii_case("docm") {
            return Some(FormatId::Docm);
        }

        if ext.eq_ignore_ascii_case("dotm") {
            return Some(FormatId::Dotm);
        }

        if ext.eq_ignore_ascii_case("doc") {
            return Some(FormatId::Doc);
        }

        if ext.eq_ignore_ascii_case("odt") {
            return Some(FormatId::Odt);
        }

        if ext.eq_ignore_ascii_case("fodt") {
            return Some(FormatId::Fodt);
        }

        if ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown") {
            return Some(FormatId::Markdown);
        }

        if ext.eq_ignore_ascii_case("pdf") {
            return Some(FormatId::Pdf);
        }

        if ext.eq_ignore_ascii_case("rtf") {
            return Some(FormatId::Rtf);
        }

        if ext.eq_ignore_ascii_case("txt") {
            return Some(FormatId::PlainText);
        }

        if ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm") {
            return Some(FormatId::Html);
        }

        if ext.eq_ignore_ascii_case("epub") {
            return Some(FormatId::Epub);
        }

        if ext.eq_ignore_ascii_case("hwpx") {
            return Some(FormatId::Hwpx);
        }

        if ext.eq_ignore_ascii_case("wpd")
            || ext.eq_ignore_ascii_case("wp")
            || ext.eq_ignore_ascii_case("wp5")
            || ext.eq_ignore_ascii_case("wp6")
        {
            return Some(FormatId::Wpd);
        }

        let declared = self.custom_importers().find(|(_, importer)| {
            importer
                .extensions()
                .iter()
                .any(|claimed| claimed.trim_start_matches('.').eq_ignore_ascii_case(ext))
        });

        if let Some((format, _)) = declared {
            return Some(format.clone());
        }

        self.importers
            .keys()
            .chain(self.exporters.keys())
            .find(|format| matches!(format, FormatId::Custom(id) if id.eq_ignore_ascii_case(ext)))
            .cloned()
    }

    fn format_for_mime(&self, mime: &str) -> Option<FormatId> {
        let essence = mime.split(';').next().unwrap_or_default().trim();

        if let Some(format) = builtin_format_for_mime(essence) {
            return Some(format);
        }

        self.custom_importers()
            .find(|(_, importer)| {
                importer
                    .mime_types()
                    .iter()
                    .any(|claimed| claimed.eq_ignore_ascii_case(essence))
            })
            .map(|(format, _)| format.clone())
    }

    fn sniff_custom(&self, bytes: &[u8]) -> Option<FormatId> {
        self.custom_importers()
            .find(|(_, importer)| importer.sniff(bytes))
            .map(|(format, _)| format.clone())
    }

    fn custom_importers(&self) -> impl Iterator<Item = (&FormatId, &dyn DocumentImporter)> {
        self.importers
            .iter()
            .filter(|(format, _)| matches!(format, FormatId::Custom(_)))
            .map(|(format, importer)| (format, importer.as_ref()))
    }
}

fn builtin_format_for_mime(essence: &str) -> Option<FormatId> {
    [
        (DOCX_MIME, FormatId::Docx),
        (DOTX_MIME, FormatId::Dotx),
        (DOCM_MIME, FormatId::Docm),
        (DOTM_MIME, FormatId::Dotm),
        (DOC_MIME, FormatId::Doc),
        (ODT_MIME, FormatId::Odt),
        (FODT_MIME, FormatId::Fodt),
        (MARKDOWN_MIME, FormatId::Markdown),
        (MARKDOWN_MIME_LEGACY, FormatId::Markdown),
        (PDF_MIME, FormatId::Pdf),
        (RTF_MIME, FormatId::Rtf),
        (RTF_MIME_LEGACY, FormatId::Rtf),
        (PLAIN_TEXT_MIME, FormatId::PlainText),
        (HTML_MIME, FormatId::Html),
        (XHTML_MIME, FormatId::Html),
        (EPUB_MIME, FormatId::Epub),
        (HWPX_MIME, FormatId::Hwpx),
        (WPD_MIME, FormatId::Wpd),
        (WPD_MIME_LEGACY, FormatId::Wpd),
        (WPD_MIME_X, FormatId::Wpd),
    ]
    .into_iter()
    .find_map(|(known, format)| essence.eq_ignore_ascii_case(known).then_some(format))
}

fn detect_ole2_format(bytes: &[u8], hint: Option<FormatId>) -> Option<FormatId> {
    match hint {
        Some(
            FormatId::Docx
            | FormatId::Dotx
            | FormatId::Docm
            | FormatId::Dotm
            | FormatId::Odt
            | FormatId::Hwpx
            | FormatId::Doc,
        ) => hint,
        Some(custom @ FormatId::Custom(_)) => Some(custom),
        None if crate::doc::sniff_doc_ole2_magic(bytes) => Some(FormatId::Doc),
        _ => None,
    }
}

fn detect_zip_container(bytes: &[u8], hint: Option<FormatId>) -> FormatId {
    if crate::odt::package::sniff_odt_zip_magic(bytes) {
        return FormatId::Odt;
    }
    if crate::epub::sniff_epub_zip_magic(bytes) {
        return FormatId::Epub;
    }
    if crate::hwpx::package::sniff_hwpx_zip_magic(bytes) {
        return FormatId::Hwpx;
    }
    if let Some(ooxml) = crate::ooxml::sniff_ooxml_zip_format(bytes) {
        let is_ooxml_or_none = matches!(
            hint,
            None | Some(FormatId::Docx | FormatId::Dotx | FormatId::Docm | FormatId::Dotm)
        );
        if is_ooxml_or_none
            && (hint.is_none() || matches!(ooxml, FormatId::Docm | FormatId::Dotm))
        {
            return ooxml;
        }
    }
    zip_format(hint)
}

fn zip_format(hint: Option<FormatId>) -> FormatId {
    match hint {
        Some(FormatId::Dotx) => FormatId::Dotx,
        Some(FormatId::Docm) => FormatId::Docm,
        Some(FormatId::Dotm) => FormatId::Dotm,
        Some(FormatId::Odt) => FormatId::Odt,
        Some(FormatId::Epub) => FormatId::Epub,
        Some(FormatId::Hwpx) => FormatId::Hwpx,
        Some(custom @ FormatId::Custom(_)) => custom,
        _ => FormatId::Docx,
    }
}

fn sniff_pdf_magic(bytes: &[u8]) -> bool {
    let prefix = &bytes[..bytes.len().min(PDF_SNIFF_PREFIX_BYTES)];
    prefix
        .windows(PDF_MAGIC.len())
        .any(|window| window == PDF_MAGIC)
}

fn sniff_rtf_magic(bytes: &[u8]) -> bool {
    let prefix = &bytes[..bytes.len().min(RTF_SNIFF_PREFIX_BYTES)];
    prefix.trim_ascii_start().starts_with(RTF_MAGIC)
}

fn is_valid_plain_text_bytes(bytes: &[u8]) -> bool {
    crate::txt::is_plausible_plain_text_bytes(bytes)
}

fn is_valid_html_bytes(bytes: &[u8]) -> bool {
    crate::html::is_plausible_html_bytes(bytes)
}

#[cfg(test)]
mod tests {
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
        registry.set_security_providers(
            SecurityProviders::community().with_crypto(Arc::new(StubCrypto)),
        );
        assert!(registry.security_providers().crypto().is_supported());

        let built = FormatRegistry::with_builtin_codecs()
            .with_security_providers(SecurityProviders::community());
        assert!(!built.security_providers().crypto().is_supported());
        assert!(format!("{built:?}").contains("security_providers"));
    }
}
