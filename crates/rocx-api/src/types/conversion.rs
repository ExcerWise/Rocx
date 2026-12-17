use super::{
    Deserialize, FidelityDiagnostics, FormatId, ImportWarning, MarkdownExportOptions, MarkupFilter,
    MarkupViewMode, Path, PathSandbox, ResourceLimits, RetryTier, Serialize, TemplateOpenMode,
};

/// Supported built-in document formats for export and headless conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConvertFormat {
    /// Word OOXML document (`.docx`).
    Docx,
    /// Word OOXML template (`.dotx`).
    Dotx,
    /// Macro-enabled Word OOXML document (`.docm`).
    Docm,
    /// Macro-enabled Word OOXML template (`.dotm`).
    Dotm,
    /// CommonMark / GitHub Flavored Markdown (`.md`, `.markdown`).
    #[serde(alias = "md")]
    Markdown,
    /// OpenDocument Text (`.odt`).
    Odt,
    /// Portable Document Format (`.pdf`).
    Pdf,
    /// Rich Text Format (`.rtf`).
    Rtf,
    /// Plain UTF-8 text (`.txt`).
    #[serde(
        rename = "txt",
        alias = "plainText",
        alias = "plaintext",
        alias = "plain_text",
        alias = "plain-text"
    )]
    PlainText,
    /// HyperText Markup Language (`.html`, `.htm`).
    #[serde(alias = "htm")]
    Html,
    /// Electronic Publication EPUB 3 (`.epub`).
    Epub,
    /// Legacy Microsoft Word binary (`.doc`, import-only).
    Doc,
    /// Flat OpenDocument Text (`.fodt`).
    Fodt,
    /// Hancom Hangul OWPML document (`.hwpx`).
    Hwpx,
    /// WordPerfect document (`.wpd`, import-only).
    #[serde(alias = "wp", alias = "wp5", alias = "wp6", alias = "wordperfect")]
    Wpd,
}

impl ConvertFormat {
    /// Infers a [`ConvertFormat`] from a file extension (case-insensitive, optional single
    /// leading `.`).
    #[must_use]
    pub fn from_extension(ext: &str) -> Option<Self> {
        let trimmed = ext.trim();
        let normalized = trimmed.strip_prefix('.').unwrap_or(trimmed);
        if normalized.eq_ignore_ascii_case("docx") {
            Some(Self::Docx)
        } else if normalized.eq_ignore_ascii_case("dotx") {
            Some(Self::Dotx)
        } else if normalized.eq_ignore_ascii_case("docm") {
            Some(Self::Docm)
        } else if normalized.eq_ignore_ascii_case("dotm") {
            Some(Self::Dotm)
        } else if normalized.eq_ignore_ascii_case("doc") {
            Some(Self::Doc)
        } else if normalized.eq_ignore_ascii_case("md")
            || normalized.eq_ignore_ascii_case("markdown")
        {
            Some(Self::Markdown)
        } else if normalized.eq_ignore_ascii_case("odt") {
            Some(Self::Odt)
        } else if normalized.eq_ignore_ascii_case("fodt") {
            Some(Self::Fodt)
        } else if normalized.eq_ignore_ascii_case("hwpx") {
            Some(Self::Hwpx)
        } else if normalized.eq_ignore_ascii_case("pdf") {
            Some(Self::Pdf)
        } else if normalized.eq_ignore_ascii_case("rtf") {
            Some(Self::Rtf)
        } else if normalized.eq_ignore_ascii_case("txt") {
            Some(Self::PlainText)
        } else if normalized.eq_ignore_ascii_case("html") || normalized.eq_ignore_ascii_case("htm")
        {
            Some(Self::Html)
        } else if normalized.eq_ignore_ascii_case("epub") {
            Some(Self::Epub)
        } else if normalized.eq_ignore_ascii_case("wpd")
            || normalized.eq_ignore_ascii_case("wp")
            || normalized.eq_ignore_ascii_case("wp5")
            || normalized.eq_ignore_ascii_case("wp6")
        {
            Some(Self::Wpd)
        } else {
            None
        }
    }

    /// Infers a [`ConvertFormat`] from `path`'s extension, if present and supported.
    #[must_use]
    pub fn from_path(path: &Path) -> Option<Self> {
        path.extension()
            .and_then(|s| s.to_str())
            .and_then(Self::from_extension)
    }

    /// Maps this format onto its corresponding [`FormatId`].
    #[must_use]
    pub const fn to_format_id(self) -> FormatId {
        match self {
            Self::Docx => FormatId::Docx,
            Self::Dotx => FormatId::Dotx,
            Self::Docm => FormatId::Docm,
            Self::Dotm => FormatId::Dotm,
            Self::Doc => FormatId::Doc,
            Self::Markdown => FormatId::Markdown,
            Self::Odt => FormatId::Odt,
            Self::Fodt => FormatId::Fodt,
            Self::Hwpx => FormatId::Hwpx,
            Self::Pdf => FormatId::Pdf,
            Self::Rtf => FormatId::Rtf,
            Self::PlainText => FormatId::PlainText,
            Self::Html => FormatId::Html,
            Self::Epub => FormatId::Epub,
            Self::Wpd => FormatId::Wpd,
        }
    }

    /// Returns the canonical lowercase format string accepted by `file.export` (`"docx"`,
    /// `"dotx"`, `"docm"`, `"dotm"`, `"doc"`, `"markdown"`, `"odt"`, `"fodt"`, `"hwpx"`, `"pdf"`,
    /// `"rtf"`, `"txt"`, `"html"`, `"epub"`, `"wpd"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Docx => "docx",
            Self::Dotx => "dotx",
            Self::Docm => "docm",
            Self::Dotm => "dotm",
            Self::Doc => "doc",
            Self::Markdown => "markdown",
            Self::Odt => "odt",
            Self::Fodt => "fodt",
            Self::Hwpx => "hwpx",
            Self::Pdf => "pdf",
            Self::Rtf => "rtf",
            Self::PlainText => "txt",
            Self::Html => "html",
            Self::Epub => "epub",
            Self::Wpd => "wpd",
        }
    }

    /// Returns the canonical lowercase file extension without a leading dot (`"docx"`, `"dotx"`,
    /// `"docm"`, `"dotm"`, `"doc"`, `"md"`, `"odt"`, `"fodt"`, `"hwpx"`, `"pdf"`, `"rtf"`, `"txt"`,
    /// `"html"`, `"epub"`, `"wpd"`).
    #[must_use]
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Docx => "docx",
            Self::Dotx => "dotx",
            Self::Docm => "docm",
            Self::Dotm => "dotm",
            Self::Doc => "doc",
            Self::Markdown => "md",
            Self::Odt => "odt",
            Self::Fodt => "fodt",
            Self::Hwpx => "hwpx",
            Self::Pdf => "pdf",
            Self::Rtf => "rtf",
            Self::PlainText => "txt",
            Self::Html => "html",
            Self::Epub => "epub",
            Self::Wpd => "wpd",
        }
    }
}

impl std::fmt::Display for ConvertFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Configuration options controlling headless conversion in [`crate::convert_bytes`] and
/// [`crate::convert_file`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvertOptions {
    /// Read/write path confinement policy enforced by [`crate::convert_file`].
    pub sandbox: PathSandbox,
    /// Resource bounds enforced across file reading, import, layout, and export.
    pub resource_limits: ResourceLimits,
    /// Revision markup view mode applied when laying out documents for PDF export.
    pub markup_mode: MarkupViewMode,
    /// Reviewer and category visibility filter applied when laying out documents for PDF export.
    pub markup_filter: MarkupFilter,
    /// Restricts font discovery to bundled metric-compatible fonts when `true` (`true` by
    /// default).
    pub bundled_fonts_only: bool,
    /// Policy governing how `.dotx` templates are opened (`OpenAsNewDocument` by default).
    pub template_open_mode: TemplateOpenMode,
    /// Options passed to the Markdown exporter when producing Markdown output.
    pub markdown_options: MarkdownExportOptions,
    /// Optional explicit PDF document author metadata override.
    pub pdf_author: Option<String>,
    /// Optional explicit PDF document title metadata override.
    pub pdf_title: Option<String>,
    /// Resource limit tier applied when importing documents via the OS sandbox worker.
    pub sandbox_tier: RetryTier,
    /// When `true`, skips decoding/loading embedded images, SVGs, and fonts inside the sandbox worker.
    pub skip_embedded_media: bool,
    /// Optional fallback page size when document sections omit `w:pgSz` (`None` uses Letter).
    pub default_paper_size: Option<rocx_contracts::PageSize>,
}

impl Default for ConvertOptions {
    fn default() -> Self {
        Self {
            sandbox: PathSandbox::unrestricted(),
            resource_limits: ResourceLimits::DEFAULT,
            markup_mode: MarkupViewMode::NoMarkup,
            markup_filter: MarkupFilter::default(),
            bundled_fonts_only: true,
            template_open_mode: TemplateOpenMode::OpenAsNewDocument,
            markdown_options: MarkdownExportOptions::default(),
            pdf_author: None,
            pdf_title: None,
            sandbox_tier: RetryTier::Standard,
            skip_embedded_media: false,
            default_paper_size: None,
        }
    }
}

/// Summary returned after converting bytes or a file via [`crate::convert_bytes`] or
/// [`crate::convert_file`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConvertReport {
    /// Source format decoded by the conversion pipeline.
    pub input_format: ConvertFormat,
    /// Target format produced by the conversion pipeline.
    pub output_format: ConvertFormat,
    /// Byte length of the serialized output artifact.
    pub bytes_written: usize,
    /// Laid-out page count when layout was built (`Some` for PDF, `None` otherwise).
    pub page_count: Option<usize>,
    /// Non-fatal diagnostics collected during import and export.
    pub warnings: Vec<ImportWarning>,
    /// PII-free fallback/downgrade diagnostic counters collected during conversion.
    #[serde(default, skip_serializing_if = "FidelityDiagnostics::is_empty")]
    pub diagnostics: FidelityDiagnostics,
}
