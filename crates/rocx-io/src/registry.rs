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

// File pickers, folder discovery and import hints must agree on every alias.
macro_rules! document_extensions {
    ($($kind:ident => [$($ext:literal),+]),+ $(,)?) => {
        /// Supported built-in document extensions without leading dots.
        pub const DOCUMENT_EXTENSIONS: &[&str] = &[$($($ext),+),+];

        fn builtin_format_for_extension(ext: &str) -> Option<FormatId> {
            $(if $(ext.eq_ignore_ascii_case($ext))||+ {
                return Some(FormatId::$kind);
            })+
            None
        }
    };
}

document_extensions! {
    Docx => ["docx"],
    Dotx => ["dotx"],
    Docm => ["docm"],
    Dotm => ["dotm"],
    Doc => ["doc"],
    Odt => ["odt"],
    Fodt => ["fodt"],
    Markdown => ["md", "markdown"],
    Pdf => ["pdf"],
    Rtf => ["rtf"],
    PlainText => ["txt"],
    Html => ["html", "htm"],
    Epub => ["epub"],
    Hwpx => ["hwpx"],
    Wpd => ["wpd", "wp", "wp5", "wp6"],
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
            Some(FormatId::Doc) if sniff_html_doc_magic(bytes) && is_valid_html_bytes(bytes) => {
                Some(FormatId::Html)
            }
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

        if let Some(format) = builtin_format_for_extension(ext) {
            return Some(format);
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

fn sniff_html_doc_magic(bytes: &[u8]) -> bool {
    let mut ascii_buf = [0u8; 64];
    let candidate = if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        decode_utf16_ascii_prefix(rest, true, &mut ascii_buf)
    } else if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        decode_utf16_ascii_prefix(rest, false, &mut ascii_buf)
    } else {
        bytes.strip_prefix(UTF8_BOM).unwrap_or(bytes)
    };
    let trimmed = candidate.trim_ascii_start();
    let starts_ci = |prefix: &[u8]| {
        trimmed.len() >= prefix.len() && trimmed[..prefix.len()].eq_ignore_ascii_case(prefix)
    };
    if starts_ci(b"<!doctype html") {
        return trimmed
            .get(b"<!doctype html".len())
            .is_none_or(|b| b.is_ascii_whitespace() || *b == b'>');
    }
    if starts_ci(b"<html") {
        return trimmed
            .get(b"<html".len())
            .is_none_or(|b| b.is_ascii_whitespace() || *b == b'>');
    }
    false
}

fn decode_utf16_ascii_prefix<'a>(bytes: &[u8], le: bool, out: &'a mut [u8; 64]) -> &'a [u8] {
    let mut len = 0usize;
    for pair in bytes.chunks_exact(2) {
        if len >= out.len() {
            break;
        }
        let unit = if le {
            u16::from_le_bytes([pair[0], pair[1]])
        } else {
            u16::from_be_bytes([pair[0], pair[1]])
        };
        if unit > 0x7F {
            break;
        }
        out[len] = unit as u8;
        len += 1;
    }
    &out[..len]
}

#[cfg(test)]
mod tests;
