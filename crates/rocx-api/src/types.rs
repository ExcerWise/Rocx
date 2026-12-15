//! Shared configuration and compact DTO types for `rocx-api`.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rocx_commands::PathSandbox;
use rocx_contracts::{
    AuthorIdentity, CommandId, ControlErrorCode, ImportWarning, MarkupFilter, MarkupViewMode,
    MergeConflictPolicy, NodeId, PartId, ResourceLimits, RevisionChangeId, RevisionId,
    RevisionKind,
};
use rocx_i18n::Locale;
use rocx_io::{FormatId, MarkdownExportOptions, TemplateOpenMode};
use rocx_sandbox::RetryTier;
use rocx_store::StoryScope;
use rocx_versioning::{VersionKind, VersionStore};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use rocx_commands::{FindMatch, ReplaceReport, WordCountStats};
pub use rocx_contracts::{
    ComplianceConfig, ComplianceDomain, CompliancePackInfo, ComplianceRuleSummary,
    DictionaryPackInfo, DictionaryPackSource, FidelityDiagnosticEntry, FidelityDiagnosticKind,
    FidelityDiagnostics, HyphenationAcrossPageRule, HyphenationSettings, LanguageToolConfig,
    PrivacyAuditReport, PrivacyScrubOptions, PrivacyScrubReport, ProofRuleConfig, RedactionMark,
    RedactionPdfOptions, RedactionStyle, RedactionTarget, ThesaurusEntry, ThesaurusSense,
    WordSpacingControl,
};
pub use rocx_io::ExportLossReport;
pub use rocx_store::StyleKind;

const fn default_true() -> bool {
    true
}

pub(crate) mod camel_merge_conflict_policy {
    use rocx_contracts::MergeConflictPolicy;
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    pub(crate) fn serialize<S>(
        policy: &MergeConflictPolicy,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(policy.as_id_str())
    }

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<MergeConflictPolicy, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        MergeConflictPolicy::from_id_str(&raw)
            .ok_or_else(|| D::Error::custom(format!("unsupported conflictPolicy `{raw}`")))
    }
}

pub(crate) const fn markup_mode_str(mode: MarkupViewMode) -> &'static str {
    match mode {
        MarkupViewMode::AllMarkup => "allMarkup",
        MarkupViewMode::SimpleMarkup => "simpleMarkup",
        MarkupViewMode::NoMarkup => "noMarkup",
        MarkupViewMode::Original => "original",
    }
}

pub(crate) mod camel_markup_mode {
    use rocx_contracts::MarkupViewMode;
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    use super::markup_mode_str;

    pub(crate) fn serialize<S>(mode: &MarkupViewMode, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(markup_mode_str(*mode))
    }

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<MarkupViewMode, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        match raw.as_str() {
            "allMarkup" | "AllMarkup" => Ok(MarkupViewMode::AllMarkup),
            "simpleMarkup" | "SimpleMarkup" => Ok(MarkupViewMode::SimpleMarkup),
            "noMarkup" | "NoMarkup" => Ok(MarkupViewMode::NoMarkup),
            "original" | "Original" => Ok(MarkupViewMode::Original),
            other => Err(D::Error::custom(format!(
                "unsupported markupMode `{other}`"
            ))),
        }
    }
}

pub(crate) mod camel_revision_kind {
    use rocx_contracts::RevisionKind;
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    const fn as_camel(kind: RevisionKind) -> &'static str {
        match kind {
            RevisionKind::Insertion => "insertion",
            RevisionKind::Deletion => "deletion",
            RevisionKind::MoveFrom => "moveFrom",
            RevisionKind::MoveTo => "moveTo",
            RevisionKind::FormatChange => "formatChange",
            RevisionKind::ParagraphMarkInsert => "paragraphMarkInsert",
            RevisionKind::ParagraphMarkDelete => "paragraphMarkDelete",
            RevisionKind::TableRowInsert => "tableRowInsert",
            RevisionKind::TableRowDelete => "tableRowDelete",
            RevisionKind::TableCellMerge => "tableCellMerge",
            RevisionKind::TableCellInsert => "tableCellInsert",
            RevisionKind::TableCellDelete => "tableCellDelete",
            RevisionKind::NumberingChange => "numberingChange",
            RevisionKind::CustomXmlInsert => "customXmlInsert",
            RevisionKind::CustomXmlDelete => "customXmlDelete",
            RevisionKind::CustomXmlMoveFrom => "customXmlMoveFrom",
            RevisionKind::CustomXmlMoveTo => "customXmlMoveTo",
        }
    }

    pub(crate) fn serialize<S>(kind: &RevisionKind, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(as_camel(*kind))
    }

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<RevisionKind, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        match raw.as_str() {
            "insertion" | "Insertion" => Ok(RevisionKind::Insertion),
            "deletion" | "Deletion" => Ok(RevisionKind::Deletion),
            "moveFrom" | "MoveFrom" => Ok(RevisionKind::MoveFrom),
            "moveTo" | "MoveTo" => Ok(RevisionKind::MoveTo),
            "formatChange" | "FormatChange" => Ok(RevisionKind::FormatChange),
            "paragraphMarkInsert" | "ParagraphMarkInsert" => Ok(RevisionKind::ParagraphMarkInsert),
            "paragraphMarkDelete" | "ParagraphMarkDelete" => Ok(RevisionKind::ParagraphMarkDelete),
            "tableRowInsert" | "TableRowInsert" => Ok(RevisionKind::TableRowInsert),
            "tableRowDelete" | "TableRowDelete" => Ok(RevisionKind::TableRowDelete),
            "tableCellMerge" | "TableCellMerge" => Ok(RevisionKind::TableCellMerge),
            "tableCellInsert" | "TableCellInsert" => Ok(RevisionKind::TableCellInsert),
            "tableCellDelete" | "TableCellDelete" => Ok(RevisionKind::TableCellDelete),
            "numberingChange" | "NumberingChange" => Ok(RevisionKind::NumberingChange),
            "customXmlInsert" | "CustomXmlInsert" => Ok(RevisionKind::CustomXmlInsert),
            "customXmlDelete" | "CustomXmlDelete" => Ok(RevisionKind::CustomXmlDelete),
            "customXmlMoveFrom" | "CustomXmlMoveFrom" => Ok(RevisionKind::CustomXmlMoveFrom),
            "customXmlMoveTo" | "CustomXmlMoveTo" => Ok(RevisionKind::CustomXmlMoveTo),
            other => Err(D::Error::custom(format!(
                "unsupported revision kind `{other}`"
            ))),
        }
    }
}

pub(crate) mod camel_version_kind {
    use rocx_versioning::VersionKind;
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    const fn as_camel(kind: VersionKind) -> &'static str {
        match kind {
            VersionKind::AutoSave => "autoSave",
            VersionKind::Named => "named",
            VersionKind::PreRestore => "preRestore",
        }
    }

    pub(crate) fn serialize<S>(kind: &VersionKind, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(as_camel(*kind))
    }

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<VersionKind, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        match raw.as_str() {
            "autoSave" | "AutoSave" => Ok(VersionKind::AutoSave),
            "named" | "Named" => Ok(VersionKind::Named),
            "preRestore" | "PreRestore" => Ok(VersionKind::PreRestore),
            other => Err(D::Error::custom(format!(
                "unsupported version kind `{other}`"
            ))),
        }
    }
}

/// Execution target of a [`crate::DocxClient`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendKind {
    /// In-process synchronous headless [`rocx_commands::EditorSession`].
    Headless,
    /// Authenticated `127.0.0.1` loopback TCP connection to a live `rocx` window.
    LiveControl {
        /// Loopback socket address of the connected control server.
        addr: SocketAddr,
    },
}

/// Configuration for initializing a headless [`crate::DocxClient`].
#[derive(Debug, Clone)]
pub struct ApiConfig {
    /// Read/write path confinement policy enforced by filesystem operations.
    pub sandbox: PathSandbox,
    /// Resource bounds enforced across package import, layout, and command execution.
    pub resource_limits: ResourceLimits,
    /// Optional reviewer identity attached to newly authored tracked changes and comments.
    pub author: Option<AuthorIdentity>,
    /// Active UI localization catalog for disabled-reason and diagnostic strings.
    pub locale: Locale,
    /// Restricts font discovery to bundled metric-compatible fonts when `true`.
    pub bundled_fonts_only: bool,
    /// Optional pre-constructed local profile version history store.
    pub version_store: Option<Arc<VersionStore>>,
    /// Optional profile root directory whose `<profile>/versions` store is opened if
    /// `version_store` is `None`.
    pub version_profile_dir: Option<PathBuf>,
    /// Policy governing how `.dotx` templates open in [`crate::DocxClient::open`].
    pub template_open_mode: TemplateOpenMode,
    /// Enables crash AutoRecover metadata tracking for the session.
    pub allow_autorecover: bool,
    /// Resource limit tier applied when importing documents via the OS sandbox worker.
    pub sandbox_tier: RetryTier,
    /// When `true`, skips decoding/loading embedded images, SVGs, and fonts inside the sandbox worker.
    pub skip_embedded_media: bool,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            sandbox: PathSandbox::unrestricted(),
            resource_limits: ResourceLimits::DEFAULT,
            author: None,
            locale: Locale::En,
            bundled_fonts_only: true,
            version_store: None,
            version_profile_dir: None,
            template_open_mode: TemplateOpenMode::OpenAsNewDocument,
            allow_autorecover: false,
            sandbox_tier: RetryTier::Standard,
            skip_embedded_media: false,
        }
    }
}

/// Connection options for attaching a [`crate::DocxClient`] to a live `rocx` control server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectOptions {
    /// Loopback target host (`"127.0.0.1"` or `"localhost"` only; defaults to `"127.0.0.1"`).
    pub host: String,
    /// Loopback TCP port exposed by `rocx --control <port>`.
    pub port: u16,
    /// Optional window instance identifier selecting `control-key.<instance_id>`.
    pub instance_id: Option<String>,
    /// Optional profile directory containing `control-key.*` files (defaults to
    /// [`crate::default_profile_dir`]).
    pub profile_dir: Option<PathBuf>,
    /// Optional explicit 64-character lowercase hexadecimal control key overriding key-file lookup.
    pub key_hex: Option<String>,
}

impl Default for ConnectOptions {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_owned(),
            port: 0,
            instance_id: None,
            profile_dir: None,
            key_hex: None,
        }
    }
}

impl ConnectOptions {
    /// Creates loopback `127.0.0.1` connection options targeting `port` with auto-discovery.
    #[must_use]
    pub fn new(port: u16) -> Self {
        Self {
            port,
            ..Self::default()
        }
    }
}

/// Metadata describing a registered command returned by [`crate::DocxClient::list_commands`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandInfo {
    /// Canonical dot-delimited command identifier (for example `edit.insertText`).
    pub id: String,
    /// `true` when executing the command may mutate the canonical OOXML package.
    pub mutates_document: bool,
    /// `true` when Phase 1 blocks execution on `<w:trackRevisions/>` documents.
    pub blocks_under_track_revisions: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CommandListEnvelope {
    pub commands: Vec<CommandInfo>,
}

/// Compact snapshot of the active document selection (`<= 128` bytes on 64-bit).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectionInfo {
    /// Active story scope containing the selection.
    pub story: StoryScope,
    /// Owning OPC part path (`word/document.xml`, header, footer, or notes part).
    pub part_id: PartId,
    /// `true` when anchor and focus point to the same position with no selected range/cells.
    pub is_collapsed: bool,
    /// Anchor paragraph node identifier.
    pub anchor_paragraph_id: NodeId,
    /// Zero-based anchor paragraph ordinal within the active story, if resolvable.
    pub anchor_paragraph_index: Option<u32>,
    /// Anchor UTF-16 code-unit offset inside projected paragraph text.
    pub anchor_offset: u32,
    /// Focus paragraph node identifier.
    pub focus_paragraph_id: NodeId,
    /// Zero-based focus paragraph ordinal within the active story, if resolvable.
    pub focus_paragraph_index: Option<u32>,
    /// Focus UTF-16 code-unit offset inside projected paragraph text.
    pub focus_offset: u32,
    /// Projected plain text covered by the selection (empty when collapsed or unset).
    #[serde(default)]
    pub selected_text: String,
    /// `true` when `selected_text` exceeded query truncation limits.
    #[serde(default)]
    pub text_truncated: bool,
}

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

/// Parameters accepted by [`crate::DocxClient::get_text`] (`doc.getText`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextQueryOptions {
    /// Target story scope (`None` defaults to [`StoryScope::Body`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story: Option<StoryScope>,
    /// Maximum Unicode scalar characters to return (clamped to `MAX_QUERY_TEXT_CHARS`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_chars: Option<usize>,
}

/// Projected story plain text returned by [`crate::DocxClient::get_text`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentText {
    /// Projected story text joined by `\n` across visible paragraphs.
    pub text: String,
    /// Total Unicode scalar characters in the full visible story projection.
    pub total_chars: usize,
    /// Number of Unicode scalar characters included in `text`.
    pub returned_chars: usize,
    /// `true` when `text` was truncated by `max_chars` or response byte budget.
    pub truncated: bool,
    /// Active [`MarkupViewMode`] applied to the text projection.
    #[serde(with = "camel_markup_mode")]
    pub markup_mode: MarkupViewMode,
}

/// Parameters accepted by [`crate::DocxClient::get_paragraphs`] (`doc.getParagraphs`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParagraphQueryOptions {
    /// Target story scope (`None` defaults to [`StoryScope::Body`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story: Option<StoryScope>,
    /// Zero-based starting paragraph ordinal (`None` defaults to `0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<usize>,
    /// Maximum paragraphs to return per page (clamped to `MAX_QUERY_PARAGRAPHS`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// Include resolved per-run text and formatting metadata when `true`.
    #[serde(default)]
    pub include_runs: bool,
}

/// Resolved inline run text and formatting returned when `include_runs` is enabled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunInfo {
    /// Projected run text.
    pub text: String,
    /// Effective bold state.
    pub bold: bool,
    /// Effective italic state.
    pub italic: bool,
    /// Effective non-`none` underline state.
    pub underline: bool,
    /// Effective strikethrough state.
    pub strike: bool,
    /// Effective font family name, if resolved.
    pub font_family: Option<String>,
    /// Effective font size in points.
    pub font_size_pt: f64,
    /// Effective RGB hex color (`RRGGBB`), if explicitly resolved.
    pub color: Option<String>,
}

/// Bounded paragraph metadata and projected text returned inside [`ParagraphPage`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParagraphInfo {
    /// Zero-based ordinal within the target story's paragraph index.
    pub index: usize,
    /// Stable paragraph [`NodeId`].
    pub node_id: NodeId,
    /// `true` when the paragraph is visible under active markup mode and filter.
    pub visible: bool,
    /// Resolved paragraph style ID (`None` when `!visible` or unstyled).
    pub style_id: Option<String>,
    /// Resolved heading outline level `1..=9` (`None` for body text or when `!visible`).
    pub heading_level: Option<u8>,
    /// Effective numbering list ID (`w:numId`, `None` when unnumbered or `!visible`).
    pub list_num_id: Option<String>,
    /// Effective numbering indentation level `0..=8` (`None` when unnumbered or `!visible`).
    pub list_level: Option<u8>,
    /// Projected paragraph text (empty when `!visible`).
    pub text: String,
    /// UTF-16 code-unit length of `text`.
    pub utf16_len: usize,
    /// Optional resolved runs (`Some` only when `include_runs == true`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs: Option<Vec<RunInfo>>,
}

/// Paginated paragraph query result returned by [`crate::DocxClient::get_paragraphs`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParagraphPage {
    /// Returned paragraphs in document order.
    pub paragraphs: Vec<ParagraphInfo>,
    /// Total paragraphs indexed in the target story.
    pub total_paragraphs: usize,
    /// Effective starting ordinal offset.
    pub offset: usize,
    /// Effective page limit applied by the server.
    pub limit: usize,
    /// `true` when additional paragraphs remain or response byte caps truncated the page.
    pub truncated: bool,
}

/// Parameters accepted by [`crate::DocxClient::get_tables`] (`doc.getTables`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableQueryOptions {
    /// Zero-based starting table ordinal (`None` defaults to `0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<usize>,
    /// Maximum tables to return per page (clamped to `MAX_QUERY_TABLES`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
    /// Maximum cells emitted per table (clamped to `MAX_QUERY_TABLE_CELLS`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_cells_per_table: Option<usize>,
}

/// Projected summary of one table cell returned inside [`TableInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableCellInfo {
    /// Story paragraph ordinals contained directly within this cell.
    pub paragraph_indices: Vec<usize>,
    /// Projected plain text joined across visible paragraphs in this cell.
    pub text: String,
}

/// Projected structure and cell text of one body table returned inside [`TablePage`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TableInfo {
    /// Zero-based table ordinal within the main document body.
    pub index: usize,
    /// Stable table [`NodeId`].
    pub node_id: NodeId,
    /// Total `<w:tr>` rows in the table.
    pub row_count: usize,
    /// Effective grid column count.
    pub col_count: usize,
    /// Projected row-major cell grid (bounded by cell and byte caps).
    pub rows: Vec<Vec<TableCellInfo>>,
    /// `true` when cells were omitted or clipped due to cell or byte budgets.
    pub cells_truncated: bool,
}

/// Paginated table query result returned by [`crate::DocxClient::get_tables`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TablePage {
    /// Returned tables in document order.
    pub tables: Vec<TableInfo>,
    /// Total tables indexed in the main document body.
    pub total_tables: usize,
    /// Effective starting table ordinal offset.
    pub offset: usize,
    /// Effective page limit applied by the server.
    pub limit: usize,
    /// `true` when additional tables remain or cumulative cell/byte caps triggered truncation.
    pub truncated: bool,
}

/// One heading entry returned inside [`OutlineResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutlineEntry {
    /// Zero-based paragraph ordinal in the main body story.
    pub paragraph_index: usize,
    /// Stable heading paragraph [`NodeId`].
    pub node_id: NodeId,
    /// Heading outline level (`1..=9`).
    pub level: u8,
    /// Projected heading text.
    pub text: String,
}

/// Bounded document heading outline returned by [`crate::DocxClient::get_outline`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutlineResult {
    /// Heading entries in document order.
    pub entries: Vec<OutlineEntry>,
    /// Total visible headings present in the body story.
    pub total_entries: usize,
    /// `true` when `entries` was truncated by `max_entries` or response byte budget.
    pub truncated: bool,
}

/// Parameters accepted by [`crate::DocxClient::set_selection`] (`doc.setSelection`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetSelectionParams {
    /// Target story scope (`None` keeps the active selection's story).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story: Option<StoryScope>,
    /// Zero-based anchor paragraph ordinal (mutually exclusive with `node_id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paragraph_index: Option<usize>,
    /// Anchor paragraph [`NodeId`] (mutually exclusive with `paragraph_index`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<NodeId>,
    /// Anchor UTF-16 code-unit offset (clamped server-side to non-surrogate boundaries).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_offset: Option<u32>,
    /// Optional focus paragraph ordinal (mutually exclusive with `focus_node_id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_paragraph_index: Option<usize>,
    /// Optional focus paragraph [`NodeId`] (mutually exclusive with `focus_paragraph_index`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_node_id: Option<NodeId>,
    /// Optional focus UTF-16 code-unit offset (defaults to `anchor_offset` when collapsed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_offset: Option<u32>,
}

impl SetSelectionParams {
    /// Targets a collapsed caret at `offset` within `paragraph_index` of the active story.
    #[must_use]
    pub fn at_paragraph(paragraph_index: usize, offset: u32) -> Self {
        Self {
            paragraph_index: Some(paragraph_index),
            anchor_offset: Some(offset),
            ..Self::default()
        }
    }

    /// Targets a range within one `paragraph_index` from `anchor_offset` to `focus_offset`.
    #[must_use]
    pub fn range_in_paragraph(
        paragraph_index: usize,
        anchor_offset: u32,
        focus_offset: u32,
    ) -> Self {
        Self {
            paragraph_index: Some(paragraph_index),
            anchor_offset: Some(anchor_offset),
            focus_offset: Some(focus_offset),
            ..Self::default()
        }
    }
}

/// Parameters accepted by [`crate::DocxClient::find`] (`doc.find`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FindParams {
    /// Non-empty substring pattern to locate in the active story.
    pub query: String,
    /// Require case-sensitive matching when `true` (`false` by default).
    #[serde(default)]
    pub match_case: bool,
    /// Require UAX #29 whole-word boundaries when `true` (`false` by default).
    #[serde(default)]
    pub whole_word: bool,
    /// Wrap search past document end back to the first match (`true` by default).
    #[serde(default = "default_true")]
    pub wrap: bool,
    /// Select `current_match` automatically when found (`true` by default).
    #[serde(default = "default_true")]
    pub select_match: bool,
}

impl Default for FindParams {
    fn default() -> Self {
        Self {
            query: String::new(),
            match_case: false,
            whole_word: false,
            wrap: true,
            select_match: true,
        }
    }
}

impl FindParams {
    /// Creates default search parameters for `query` (`wrap = true`, `select_match = true`).
    #[must_use]
    pub fn new(query: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            ..Self::default()
        }
    }
}

/// Result returned by [`crate::DocxClient::find`] (`doc.find`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FindResult {
    /// Non-overlapping matches found in the active story (capped at `MAX_FIND_MATCHES`).
    pub matches: Vec<FindMatch>,
    /// Number of matches returned in `matches`.
    pub total_matches: usize,
    /// `true` when document matches exceeded `MAX_FIND_MATCHES`.
    pub truncated: bool,
    /// Next match at or after the selection prior to `find`, if any.
    pub current_match: Option<FindMatch>,
}

/// Aggregated structural, lifecycle, count, and outline summary returned by
/// [`crate::DocxClient::document_summary`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentSummary {
    /// Active recovery/session document identifier.
    pub document_id: String,
    /// Current monotonic package revision identifier.
    pub revision: RevisionId,
    /// `true` when uncommitted changes exist relative to the saved revision.
    pub dirty: bool,
    /// `true` when `save` must route to `save_as`.
    pub requires_save_as: bool,
    /// Bound native source path, if any.
    pub source_path: Option<PathBuf>,
    /// Format identifier string from which the document was opened.
    pub opened_format_id: String,
    /// `true` when opened from a lossy format (`.md` / `.pdf`).
    pub lossy_source: bool,
    /// `true` when `<w:trackRevisions/>` or `trackedChanges` protection is active.
    pub track_revisions: bool,
    /// Active layout and selection revision markup display mode.
    #[serde(with = "camel_markup_mode")]
    pub markup_mode: MarkupViewMode,
    /// Total laid-out pages (`0` before layout runs).
    pub page_count: usize,
    /// Total paragraphs indexed in the main body story.
    pub paragraph_count: usize,
    /// Total top-level tables indexed in the main body story.
    pub table_count: usize,
    /// Visible word, character, paragraph, and selection statistics.
    pub word_count: WordCountStats,
    /// Bounded heading outline for the main body story.
    pub outline: OutlineResult,
    /// `true` when undo is available.
    pub can_undo: bool,
    /// `true` when redo is available.
    pub can_redo: bool,
}

/// Parameters accepted by [`crate::DocxClient::replace`] and [`crate::DocxClient::replace_all`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplaceParams {
    /// Non-empty search substring to replace in the active story.
    pub query: String,
    /// Replacement string (must be valid XML 1.0 text without CR/LF line breaks).
    pub replacement: String,
    /// Require case-sensitive matching when `true` (`false` by default).
    #[serde(default)]
    pub match_case: bool,
    /// Require UAX #29 whole-word boundaries when `true` (`false` by default).
    #[serde(default)]
    pub whole_word: bool,
    /// Wrap search past document end back to the first match (`true` by default).
    #[serde(default = "default_true")]
    pub wrap: bool,
    /// Advance selection to the next match after single `replace` (`true` by default).
    #[serde(default = "default_true")]
    pub select_next: bool,
}

impl Default for ReplaceParams {
    fn default() -> Self {
        Self {
            query: String::new(),
            replacement: String::new(),
            match_case: false,
            whole_word: false,
            wrap: true,
            select_next: true,
        }
    }
}

impl ReplaceParams {
    /// Creates default replace parameters for `query` -> `replacement` (`wrap = true`,
    /// `select_next = true`).
    #[must_use]
    pub fn new(query: impl Into<String>, replacement: impl Into<String>) -> Self {
        Self {
            query: query.into(),
            replacement: replacement.into(),
            ..Self::default()
        }
    }
}

/// Horizontal paragraph alignment accepted by [`crate::DocxClient::set_alignment`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ParagraphAlign {
    /// Left alignment (`w:jc="left"`).
    Left,
    /// Center alignment (`w:jc="center"`).
    Center,
    /// Right alignment (`w:jc="right"`).
    Right,
    /// Justified alignment (`w:jc="both"`).
    #[serde(alias = "both")]
    Justify,
}

impl ParagraphAlign {
    /// Returns the alignment token expected by `paragraph.align`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Center => "center",
            Self::Right => "right",
            Self::Justify => "justify",
        }
    }
}

/// Summary metadata for a document style returned by [`crate::DocxClient::list_styles`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StyleEntry {
    /// Style category (`Paragraph`, `Character`, `Table`, or `Numbering`).
    pub kind: StyleKind,
    /// Unique style identifier (`w:styleId`).
    pub style_id: String,
    /// Human-readable display name (`w:name/@w:val`).
    pub name: String,
    /// `true` when this style is the default for its category (`w:default="1"`).
    pub is_default: bool,
    /// `true` when this style is a user-authored custom style (`w:customStyle="1"`).
    pub is_custom: bool,
    /// Parent style identifier (`w:basedOn/@w:val`), if any.
    pub based_on: Option<String>,
    /// Next-paragraph style identifier (`w:next/@w:val`), if any.
    pub next: Option<String>,
    /// Linked counterpart style identifier (`w:link/@w:val`), if any.
    pub link: Option<String>,
    /// Gallery sort priority (`w:uiPriority/@w:val`), if any.
    pub ui_priority: Option<u32>,
    /// `true` when displayed in the Quick Styles gallery (`w:qFormat`).
    pub quick_style: bool,
    /// `true` when hidden from primary gallery until used (`w:semiHidden`).
    pub semi_hidden: bool,
    /// `true` when automatically unhidden when applied (`w:unhideWhenUsed`).
    pub unhide_when_used: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct StyleListEnvelope {
    pub styles: Vec<StyleEntry>,
}

/// Classification of a proofing diagnostic returned by [`crate::DocxClient::check_spelling`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ProofCategory {
    /// Misspelled or unknown word.
    Spelling,
    /// Grammatical issue such as a repeated word.
    Grammar,
    /// Stylistic suggestion such as double spacing.
    Style,
    /// Writing, orthography, or typography compliance diagnostic.
    Compliance,
}

/// Severity level of a proofing diagnostic returned by [`crate::DocxClient::check_spelling`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ProofSeverity {
    /// Spelling or severe language error.
    Error,
    /// Grammar or structural warning.
    Warning,
    /// Optional style improvement.
    Suggestion,
}

/// Proofing diagnostic span returned by [`crate::DocxClient::check_spelling`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProofIssue {
    /// Target paragraph node identifier.
    pub paragraph_id: NodeId,
    /// Inclusive UTF-16 code-unit offset within the paragraph text.
    pub utf16_start: u32,
    /// Exclusive UTF-16 code-unit offset within the paragraph text.
    pub utf16_end: u32,
    /// Diagnostic category.
    pub category: ProofCategory,
    /// Diagnostic severity.
    pub severity: ProofSeverity,
    /// Stable rule or diagnostic code (for example `"spelling.unknown_word"`).
    pub code: String,
    /// Human-readable explanation suitable for tooltips or screen readers.
    pub message: String,
    /// Ordered replacement suggestions.
    pub suggestions: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ProofCheckEnvelope {
    pub spans: Vec<ProofIssue>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct DictionaryListEnvelope {
    pub packs: Vec<DictionaryPackInfo>,
}

/// Static descriptor for a built-in grammar or style rule returned inside [`GrammarConfigInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProofRuleInfo {
    /// Stable rule identifier (e.g. `"grammar.repeated_word"`).
    pub id: String,
    /// Diagnostic category produced by this rule.
    pub category: ProofCategory,
    /// Default diagnostic severity for spans emitted by this rule.
    pub default_severity: ProofSeverity,
    /// Localization key for the human-readable rule title.
    pub title_key: String,
    /// Localization key for the human-readable rule description.
    pub description_key: String,
}

/// Active grammar/style rule configuration, optional LanguageTool settings, and rule catalog
/// returned by [`crate::DocxClient::get_grammar_config`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GrammarConfigInfo {
    /// Active spell/grammar/style toggles and disabled rule identifiers.
    pub config: ProofRuleConfig,
    /// Active optional LanguageTool configuration.
    pub language_tool: LanguageToolConfig,
    /// Static metadata for all built-in grammar and style rules.
    pub rules: Vec<ProofRuleInfo>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ThesaurusLookupEnvelope {
    pub entry: Option<ThesaurusEntry>,
}

/// Summary counters returned inside [`ComplianceCheckReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceSummary {
    /// Total active compliance issues matching the query filters.
    pub total: usize,
    /// Count of writing issues.
    pub writing: usize,
    /// Count of orthography issues.
    pub orthography: usize,
    /// Count of typography issues.
    pub typography: usize,
    /// Number of session-ignored compliance occurrences.
    pub ignored_count: usize,
}

/// Single compliance diagnostic returned by [`crate::DocxClient::check_compliance`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceIssue {
    /// Target paragraph node identifier.
    pub paragraph_id: NodeId,
    /// Inclusive UTF-16 code-unit offset within the paragraph text.
    pub utf16_start: u32,
    /// Exclusive UTF-16 code-unit offset within the paragraph text.
    pub utf16_end: u32,
    /// Stable compliance rule identifier.
    pub rule_id: String,
    /// Human-readable rule title.
    pub rule_title: String,
    /// Compliance domain (`writing`, `orthography`, or `typography`).
    pub domain: ComplianceDomain,
    /// Normalized BCP-47 language tag of the owning package.
    pub language: String,
    /// Human-readable diagnostic explanation.
    pub message: String,
    /// Public style guide or W3C citation.
    pub source_ref: String,
    /// Deterministic context-anchored occurrence hash.
    pub occurrence_hash: u64,
    /// Whether batch "Correct All Safe" may apply this fix automatically.
    pub auto_fix_safe: bool,
    /// Current paragraph text slice covered by the violation.
    pub current_text: String,
    /// Up to 24 UTF-16 units before the offending slice.
    pub context_before: String,
    /// Up to 24 UTF-16 units after the offending slice.
    pub context_after: String,
    /// Ordered replacement suggestions.
    pub suggestions: Vec<String>,
}

/// Report returned by [`crate::DocxClient::check_compliance`] (`proof.checkCompliance`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceCheckReport {
    /// Active compliance diagnostics.
    pub issues: Vec<ComplianceIssue>,
    /// Detected document languages mapped to paragraph counts.
    pub detected_languages: BTreeMap<String, usize>,
    /// Aggregate summary counts.
    pub summary: ComplianceSummary,
}

/// Active compliance configuration, installed packages, and rule catalog returned by
/// [`crate::DocxClient::get_compliance_config`] (`proof.getComplianceConfig`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComplianceConfigInfo {
    /// Active compliance toggles and disabled rules.
    pub config: ComplianceConfig,
    /// Installed compliance packages.
    pub packs: Vec<CompliancePackInfo>,
    /// Rule catalog entries.
    pub rules: Vec<ComplianceRuleSummary>,
    /// Number of session-ignored compliance occurrences.
    pub ignored_occurrence_count: usize,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CompliancePackListEnvelope {
    pub packs: Vec<CompliancePackInfo>,
}

/// Result returned by [`crate::DocxClient::export_file`] (`file.export`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportReport {
    /// Resolved output file path written to disk.
    pub path: PathBuf,
    /// Number of exported bytes written to `path`.
    pub bytes: usize,
}

/// Result returned by [`crate::DocxClient::save_with_report`] and
/// [`crate::DocxClient::save_as_with_report`] (`file.save` / `file.saveAs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveReport {
    /// Resolved output file path written to disk.
    pub path: PathBuf,
    /// Feature categories stripped when saving directly to `.md` or `.odt`.
    #[serde(default)]
    pub stripped_categories: Vec<String>,
    /// `true` when saving to `.md` triggered post-save re-import synchronization.
    #[serde(default)]
    pub synced_from_markdown: bool,
    /// `true` when saving to `.odt` triggered post-save re-import synchronization.
    #[serde(default)]
    pub synced_from_odt: bool,
}

/// Single tracked-revision element atom returned inside [`ChangeGroupInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeAtomInfo {
    /// OOXML `w:id` attribute value for this revision marker.
    pub revision_id: String,
    /// Story OPC part containing this revision element.
    pub part_id: PartId,
    /// Element [`NodeId`] of the revision marker or wrapper.
    pub node_id: NodeId,
    /// Enclosing `<w:p>` [`NodeId`], if this atom resides inside a paragraph.
    pub paragraph_id: Option<NodeId>,
    /// Semantic classification of this revision atom.
    #[serde(with = "camel_revision_kind")]
    pub kind: RevisionKind,
    /// Revision author display name (`w:author`).
    pub author: String,
    /// Optional ISO-8601 UTC timestamp (`w:date`).
    pub date: Option<String>,
    /// Compact plain-text summary of the revised span or property change.
    pub summary_text: String,
    /// `true` when an enclosing or contained content control locks this revision.
    pub locked: bool,
}

/// Atomic group of tracked changes returned inside [`ChangeInventoryResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeGroupInfo {
    /// Deterministic group identifier usable with [`crate::DocxClient::accept_change`] and
    /// [`crate::DocxClient::reject_change`].
    pub group_id: RevisionChangeId,
    /// Primary semantic classification for the change group.
    #[serde(with = "camel_revision_kind")]
    pub kind: RevisionKind,
    /// Primary author display name (`w:author`).
    pub author: String,
    /// Optional ISO-8601 UTC timestamp (`w:date`).
    pub date: Option<String>,
    /// Story OPC part containing the primary atom.
    pub primary_part_id: PartId,
    /// Element [`NodeId`] of the primary atom.
    pub primary_node_id: NodeId,
    /// Enclosing `<w:p>` [`NodeId`] of the first paragraph-scoped atom, if any.
    pub paragraph_id: Option<NodeId>,
    /// Sorted set of OOXML `w:id` strings resolved atomically with this group.
    pub revision_ids: BTreeSet<String>,
    /// Compact summary snippet for the primary atom.
    pub summary_text: String,
    /// `true` if any atom in this group is locked by a content control.
    pub locked: bool,
    /// `true` when at least one atom in this group is visible under the active [`rocx_contracts::MarkupFilter`].
    pub visible: bool,
    /// Deterministic reviewer palette index (`0..8`).
    pub author_color: u8,
    /// Ordered member revision atoms belonging to this group.
    pub atoms: Vec<ChangeAtomInfo>,
}

/// Document-wide tracked-change inventory returned by [`crate::DocxClient::list_changes`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeInventoryResult {
    /// Atomic tracked-change groups in deterministic reading order.
    pub changes: Vec<ChangeGroupInfo>,
    /// Sorted unique reviewer names present across scanned revisions.
    pub reviewers: Vec<String>,
    /// Deterministic `0..8` reviewer palette slot index keyed by author name.
    pub author_colors: BTreeMap<String, u8>,
    /// Currently selected active change group identifier, if any.
    pub active_change_id: Option<RevisionChangeId>,
}

/// Summary counts returned by [`crate::DocxClient::accept_change`] and
/// [`crate::DocxClient::reject_change`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeResolutionResult {
    /// Number of atomic change groups resolved by the operation.
    pub resolved_groups: usize,
    /// Number of visible change groups skipped because content controls locked them.
    pub skipped_locked: usize,
    /// Number of change groups skipped due to the active [`rocx_contracts::MarkupFilter`].
    pub skipped_filtered: usize,
    /// Active change group identifier remaining selected after resolution, if any.
    pub active_change_id: Option<RevisionChangeId>,
}

/// Single comment entry within a [`CommentThreadInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommentEntryInfo {
    /// OOXML comment identifier (`w:id`).
    pub id: String,
    /// Optional 8-hex uppercase `w14:paraId` linking replies and resolution state.
    pub para_id: Option<String>,
    /// Comment author display name (`w:author`).
    pub author: String,
    /// Optional author initials (`w:initials`).
    pub initials: Option<String>,
    /// Optional ISO-8601 UTC timestamp (`w:date`).
    pub date: Option<String>,
    /// Plain-text comment body.
    pub text: String,
}

/// Threaded WordprocessingML comment returned by [`crate::DocxClient::list_comments`] and
/// [`crate::DocxClient::create_comment`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommentThreadInfo {
    /// Root comment starting this thread.
    pub root: CommentEntryInfo,
    /// Ordered replies belonging to this thread.
    pub replies: Vec<CommentEntryInfo>,
    /// `true` when the thread is marked resolved (`w15:done="1"`).
    pub done: bool,
    /// Story OPC part anchoring this comment range, if present.
    pub anchored_part: Option<PartId>,
    /// Zero-based laid-out page index where the root anchor appears, if laid out.
    pub anchor_page: Option<usize>,
    /// Vertical anchor coordinate in page points, if laid out.
    pub anchor_y_pt: Option<f64>,
    /// Deterministic reviewer palette index (`0..8`) for the root author.
    pub author_color: u8,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CommentThreadListEnvelope {
    pub threads: Vec<CommentThreadInfo>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CreateCommentEnvelope {
    pub comment_id: String,
}

/// Options controlling document comparison in [`crate::DocxClient::compare_documents`] and
/// [`crate::DocxClient::compare_version_with_current`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareOptions {
    /// Optional reviewer display name recorded on emitted comparison revisions (`None` uses the
    /// active session author).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Emit `<w:rPrChange>`, `<w:pPrChange>`, and table property revisions (`true` by default).
    #[serde(default = "default_true")]
    pub compare_formatting: bool,
    /// Align tables row-by-row and cell-by-cell (`true` by default).
    #[serde(default = "default_true")]
    pub compare_tables: bool,
    /// Compare matched header and footer stories (`true` by default).
    #[serde(default = "default_true")]
    pub compare_headers_footers: bool,
    /// Compare matched footnote and endnote stories (`true` by default).
    #[serde(default = "default_true")]
    pub compare_notes: bool,
}

impl Default for CompareOptions {
    fn default() -> Self {
        Self {
            author: None,
            compare_formatting: true,
            compare_tables: true,
            compare_headers_footers: true,
            compare_notes: true,
        }
    }
}

impl CompareOptions {
    /// Sets the reviewer attribution name recorded on emitted comparison redlines.
    #[must_use]
    pub fn with_author(mut self, author: impl Into<String>) -> Self {
        self.author = Some(author.into());
        self
    }

    /// Sets the reviewer attribution name from an [`AuthorIdentity`].
    #[must_use]
    pub fn with_author_identity(mut self, author: &AuthorIdentity) -> Self {
        self.author = Some(author.name.clone());
        self
    }
}

/// Parameters accepted by [`crate::DocxClient::compare_documents`] (`compare.documents`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareDocumentsParams {
    /// Path to the baseline/original `.docx` file (validated against `PathSandbox` read roots).
    pub original_path: PathBuf,
    /// Path to the modified/revised `.docx` file (validated against `PathSandbox` read roots).
    pub revised_path: PathBuf,
    /// Optional path where the redlined comparison `.docx` is written (validated against
    /// `PathSandbox` write roots).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_path: Option<PathBuf>,
    /// Granularity and attribution options applied during comparison.
    #[serde(flatten)]
    pub options: CompareOptions,
}

impl CompareDocumentsParams {
    /// Constructs comparison parameters for `original_path` and `revised_path` with default
    /// [`CompareOptions`] and no disk output path.
    #[must_use]
    pub fn new(original_path: impl Into<PathBuf>, revised_path: impl Into<PathBuf>) -> Self {
        Self {
            original_path: original_path.into(),
            revised_path: revised_path.into(),
            output_path: None,
            options: CompareOptions::default(),
        }
    }

    /// Sets the output path where the redlined comparison `.docx` will be written.
    #[must_use]
    pub fn with_output_path(mut self, output_path: impl Into<PathBuf>) -> Self {
        self.output_path = Some(output_path.into());
        self
    }

    /// Replaces the comparison granularity and attribution [`CompareOptions`].
    #[must_use]
    pub fn with_options(mut self, options: CompareOptions) -> Self {
        self.options = options;
        self
    }
}

/// Comparison statistics and optional output path returned by
/// [`crate::DocxClient::compare_documents`] and [`crate::DocxClient::compare_version_with_current`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompareResult {
    /// Number of whole blocks wrapped in `<w:ins>`.
    pub inserted_blocks: usize,
    /// Number of whole blocks wrapped in `<w:del>`.
    pub deleted_blocks: usize,
    /// Number of matched paragraphs containing inline text or property revisions.
    pub modified_paragraphs: usize,
    /// Number of matched tables containing row, cell, or property revisions.
    pub modified_tables: usize,
    /// Number of property change revisions emitted.
    pub formatting_changes: usize,
    /// Number of diffs that fell back to whole-block replace after hitting resource bounds.
    pub fallback_whole_block_diffs: usize,
    /// `true` when zero structural, inline, or formatting differences were found.
    pub identical: bool,
    /// Resolved output path written to disk when `output_path` was supplied, otherwise `None`.
    pub output_path: Option<PathBuf>,
}

/// Parameters accepted by [`crate::DocxClient::merge_documents`] (`compare.merge3Way`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeDocumentsParams {
    /// Path to the common ancestor/base `.docx` file (validated against `PathSandbox` read roots).
    pub base_path: PathBuf,
    /// Path to our modified `.docx` file (validated against `PathSandbox` read roots).
    pub ours_path: PathBuf,
    /// Path to their modified `.docx` file (validated against `PathSandbox` read roots).
    pub theirs_path: PathBuf,
    /// Optional path where the merged `.docx` is written (validated against `PathSandbox` write
    /// roots).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_path: Option<PathBuf>,
    /// Policy controlling how overlapping conflicting edits are resolved.
    #[serde(default, with = "camel_merge_conflict_policy")]
    pub conflict_policy: MergeConflictPolicy,
    /// Optional reviewer display name recorded on edits from `ours_path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ours_author: Option<String>,
    /// Optional reviewer display name recorded on edits from `theirs_path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theirs_author: Option<String>,
    /// Emit `<w:rPrChange>`, `<w:pPrChange>`, and table property revisions (`true` by default).
    #[serde(default = "default_true")]
    pub compare_formatting: bool,
    /// Align tables row-by-row and cell-by-cell (`true` by default).
    #[serde(default = "default_true")]
    pub compare_tables: bool,
    /// Compare matched header and footer stories (`true` by default).
    #[serde(default = "default_true")]
    pub compare_headers_footers: bool,
    /// Compare matched footnote and endnote stories (`true` by default).
    #[serde(default = "default_true")]
    pub compare_notes: bool,
    /// Merge threaded comments from both branches (`true` by default).
    #[serde(default = "default_true")]
    pub merge_comments: bool,
    /// Optional override requesting base64-encoded merged `.docx` bytes in [`MergeResult::docx_base64`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_base64: Option<bool>,
    /// Replace the active editor session with the merged document in `AllMarkup` preview (`false`
    /// by default).
    #[serde(default)]
    pub activate_preview: bool,
}

impl Default for MergeDocumentsParams {
    fn default() -> Self {
        Self {
            base_path: PathBuf::new(),
            ours_path: PathBuf::new(),
            theirs_path: PathBuf::new(),
            output_path: None,
            conflict_policy: MergeConflictPolicy::KeepBothAsTracked,
            ours_author: None,
            theirs_author: None,
            compare_formatting: true,
            compare_tables: true,
            compare_headers_footers: true,
            compare_notes: true,
            merge_comments: true,
            return_base64: None,
            activate_preview: false,
        }
    }
}

impl MergeDocumentsParams {
    /// Constructs 3-way merge parameters for `base_path`, `ours_path`, and `theirs_path`.
    #[must_use]
    pub fn new(
        base_path: impl Into<PathBuf>,
        ours_path: impl Into<PathBuf>,
        theirs_path: impl Into<PathBuf>,
    ) -> Self {
        Self {
            base_path: base_path.into(),
            ours_path: ours_path.into(),
            theirs_path: theirs_path.into(),
            ..Self::default()
        }
    }

    /// Sets the output path where the merged `.docx` will be written.
    #[must_use]
    pub fn with_output_path(mut self, output_path: impl Into<PathBuf>) -> Self {
        self.output_path = Some(output_path.into());
        self
    }

    /// Sets the [`MergeConflictPolicy`] used for overlapping edits.
    #[must_use]
    pub const fn with_conflict_policy(mut self, policy: MergeConflictPolicy) -> Self {
        self.conflict_policy = policy;
        self
    }

    /// Sets the reviewer attribution name recorded on edits from `ours_path`.
    #[must_use]
    pub fn with_ours_author(mut self, author: impl Into<String>) -> Self {
        self.ours_author = Some(author.into());
        self
    }

    /// Sets the reviewer attribution name recorded on edits from `theirs_path`.
    #[must_use]
    pub fn with_theirs_author(mut self, author: impl Into<String>) -> Self {
        self.theirs_author = Some(author.into());
        self
    }

    /// Controls whether merged `.docx` bytes are returned base64-encoded.
    #[must_use]
    pub const fn with_return_base64(mut self, return_base64: bool) -> Self {
        self.return_base64 = Some(return_base64);
        self
    }

    /// Controls whether the merged package replaces the active session in `AllMarkup` mode.
    #[must_use]
    pub const fn with_activate_preview(mut self, activate_preview: bool) -> Self {
        self.activate_preview = activate_preview;
        self
    }
}

/// Statistics and output metadata returned by [`crate::DocxClient::merge_documents`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeResult {
    /// Whole blocks inserted exclusively by `ours`.
    pub ours_inserted_blocks: usize,
    /// Whole blocks inserted exclusively by `theirs`.
    pub theirs_inserted_blocks: usize,
    /// Whole blocks deleted exclusively by `ours`.
    pub ours_deleted_blocks: usize,
    /// Whole blocks deleted exclusively by `theirs`.
    pub theirs_deleted_blocks: usize,
    /// Matched paragraphs containing inline text or property revisions.
    pub modified_paragraphs: usize,
    /// Matched tables containing row, cell, or property revisions.
    pub modified_tables: usize,
    /// Number of conflicting regions encountered during merge.
    pub conflict_count: usize,
    /// Number of comment threads merged from both branches.
    pub merged_comments: usize,
    /// Conflict resolution policy applied during merge.
    #[serde(with = "camel_merge_conflict_policy")]
    pub conflict_policy: MergeConflictPolicy,
    /// Resolved output path written to disk when `output_path` was supplied, otherwise `None`.
    pub output_path: Option<PathBuf>,
    /// Optional base64-encoded merged `.docx` package bytes.
    pub docx_base64: Option<String>,
    /// `true` when the merged document replaced the active session preview.
    pub activated_preview: bool,
}

/// Metadata describing a local profile version snapshot returned by version history operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionEntryInfo {
    /// Unique identifier for this version entry within the document manifest.
    pub version_id: String,
    /// Lowercase 64-character SHA-256 hex digest of the stored `.docx` snapshot blob.
    pub sha256_hex: String,
    /// Exact byte length of the stored `.docx` snapshot blob.
    pub byte_len: u64,
    /// Classification of how this version snapshot was recorded.
    #[serde(with = "camel_version_kind")]
    pub kind: VersionKind,
    /// `true` when this snapshot is pinned against automatic FIFO eviction.
    pub pinned: bool,
    /// Optional human-readable version label.
    pub label: Option<String>,
    /// Author display name recorded with this snapshot.
    pub author: String,
    /// Creation timestamp in Unix epoch seconds.
    pub created_epoch_secs: i64,
}

/// Local profile version history listing returned by [`crate::DocxClient::list_versions`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionListResult {
    /// Deterministic document key owning this manifest under `<profile>/versions/<docKey>/`.
    pub doc_key: String,
    /// Recorded version snapshots ordered newest-first per manifest.
    pub versions: Vec<VersionEntryInfo>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SaveVersionEnvelope {
    pub version: VersionEntryInfo,
}

/// Result returned by [`crate::DocxClient::restore_version_as_copy`] (`version.restoreAsCopy`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreAsCopyResult {
    /// Restored snapshot identifier.
    pub version_id: String,
    /// Byte length of the restored `.docx` package.
    pub byte_len: usize,
    /// Resolved disk path written when `output_path` was provided, otherwise `None`.
    pub output_path: Option<PathBuf>,
}

/// Result returned by [`crate::DocxClient::restore_version_into_current`]
/// (`version.restoreIntoCurrent`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionRestoreResult {
    /// Snapshot identifier restored into the active session.
    pub version_id: String,
    /// Automatic [`VersionKind::PreRestore`] safety snapshot captured before replacing the active
    /// document, if created.
    pub safety_snapshot: Option<VersionEntryInfo>,
}

/// Parsed and validated JSON batch command script (`version == 1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScriptFile {
    /// Script schema version (must equal [`crate::SCRIPT_SCHEMA_VERSION`]).
    pub version: u32,
    /// Optional human-readable description of the batch script.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Ordered command steps executed sequentially (`1..=MAX_SCRIPT_STEPS`).
    pub steps: Vec<ScriptStep>,
}

/// Single command step within a [`ScriptFile`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScriptStep {
    /// Optional caller-supplied step label echoed in [`ScriptStepResult`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Canonical dot-delimited command identifier (for example `edit.insertText`).
    pub command: CommandId,
    /// JSON parameter object or `null` passed to `command` (nesting depth `<= 32`).
    #[serde(default)]
    pub params: Value,
}

/// Execution options controlling [`crate::run_script`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScriptRunOptions {
    /// Stops on the first failed or dry-run-blocked step and marks remaining steps
    /// [`ScriptStepStatus::Skipped`] when `true` (`true` by default).
    pub stop_on_error: bool,
    /// Evaluates command availability via `can_execute` without mutating the document when `true`
    /// (`false` by default).
    pub dry_run: bool,
    /// Optional prefix used to construct monotonic control `request_id` tokens
    /// (`<prefix>-step-<idx>`) on non-idempotent steps.
    ///
    /// [`ScriptRunOptions::default()`] eagerly generates one unique `request_id_prefix` per
    /// struct instance. Callers reusing one `ScriptRunOptions` across multiple live
    /// [`crate::run_script`] invocations on the same `ControlServer` should set
    /// `request_id_prefix: None` (so a fresh prefix is generated each call) or construct a fresh
    /// `ScriptRunOptions::default()` per run, unless intentionally testing replay deduplication.
    pub request_id_prefix: Option<String>,
}

impl Default for ScriptRunOptions {
    fn default() -> Self {
        Self {
            stop_on_error: true,
            dry_run: false,
            request_id_prefix: Some(crate::script::next_script_run_prefix()),
        }
    }
}

/// Per-step execution or dry-run status reported inside [`ScriptStepResult`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScriptStepStatus {
    /// Command executed cleanly against the document backend.
    Executed,
    /// Dry-run availability check succeeded (`enabled == true`); zero mutations performed.
    DryRunAllowed,
    /// Dry-run availability check reported the command disabled (`enabled == false`).
    DryRunBlocked,
    /// Step failed due to unknown command, invalid parameters, rejection, or transport failure.
    Failed,
    /// Step was skipped because an earlier step failed/blocked while `stop_on_error` was `true`.
    Skipped,
}

/// Per-step execution or dry-run record included in [`ScriptRunReport`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptStepResult {
    /// Zero-based index of this step in [`ScriptFile::steps`].
    pub step_index: usize,
    /// Optional correlation identifier copied from [`ScriptStep::id`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Command identifier executed or validated for this step.
    pub command: CommandId,
    /// Outcome status for this step.
    pub status: ScriptStepStatus,
    /// Monotonic control `request_id` attached to non-idempotent live steps
    /// (`<prefix>-step-<idx>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// Package revision after execution when [`ScriptStepStatus::Executed`], otherwise `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<RevisionId>,
    /// `true` when an executed command committed a document mutation.
    #[serde(default)]
    pub changed: bool,
    /// Command-specific JSON result payload when [`ScriptStepStatus::Executed`], otherwise `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    /// Stable [`ControlErrorCode`] when failed or dry-run-blocked, otherwise `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<ControlErrorCode>,
    /// Human-readable error or disabled reason when failed or dry-run-blocked, otherwise `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Optional `rocx-i18n` disabled-reason key when command gating blocked execution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_key: Option<String>,
}

/// Aggregate execution summary returned by [`crate::run_script`].
///
/// Always satisfies `succeeded + failed + skipped == total_steps`. In live runs (`dry_run == false`),
/// `executed == succeeded + failed`; in dry-run validation (`dry_run == true`), `executed == 0`,
/// `succeeded` counts [`ScriptStepStatus::DryRunAllowed`], and `failed` counts
/// [`ScriptStepStatus::DryRunBlocked`] plus [`ScriptStepStatus::Failed`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptRunReport {
    /// Total number of steps in [`ScriptFile::steps`].
    pub total_steps: usize,
    /// Number of steps dispatched via command execution (`0` when `dry_run == true`).
    pub executed: usize,
    /// Number of steps that succeeded (`Executed` in live mode; `DryRunAllowed` in dry-run mode).
    pub succeeded: usize,
    /// Number of steps that failed or were blocked (`Failed` in live mode; `DryRunBlocked` plus
    /// `Failed` in dry-run mode).
    pub failed: usize,
    /// Number of trailing steps skipped after an error under `stop_on_error: true`.
    pub skipped: usize,
    /// `true` when executed in non-mutating dry-run mode.
    pub dry_run: bool,
    /// Ordered per-step outcomes matching [`ScriptFile::steps`].
    pub results: Vec<ScriptStepResult>,
}

/// Page-coordinate bounding rectangle for [`RedactionTarget::PageRect`] (`redact.addRect`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RedactionPageRect {
    /// Zero-based page index where the redaction rectangle is placed.
    pub page_index: usize,
    /// Horizontal offset from the left page edge, in points.
    pub x_pt: f64,
    /// Vertical offset from the top page edge, in points.
    pub y_pt: f64,
    /// Rectangle width in points.
    pub width_pt: f64,
    /// Rectangle height in points.
    pub height_pt: f64,
}

/// Result returned by [`crate::DocxClient::apply_redactions_to_document`] (`redact.applyToDocument`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyRedactionsResult {
    /// Number of redaction mutations applied to document nodes.
    pub applied_count: usize,
    /// Number of page-coordinate rectangle marks skipped during in-place text/node redaction.
    pub skipped_rects: usize,
    /// Number of targeted node marks skipped because they could not be removed.
    pub skipped_nodes: usize,
    /// Identifiers of nodes that could not be removed during application.
    pub unremovable_nodes: Vec<u64>,
}

/// Paper source tray metadata reported by [`crate::DocxClient::list_printers`] (`print.listPrinters`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintTrayInfo {
    /// Platform tray identifier or name.
    pub id: String,
    /// Human-readable tray display label.
    pub display_name: String,
}

/// Discovered printer capability summary returned by [`crate::DocxClient::list_printers`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrinterInfo {
    /// Printer queue or virtual destination name.
    pub name: String,
    /// Whether this entry is the OS default printer.
    pub is_default: bool,
    /// Whether the printer supports duplex printing.
    pub supports_duplex: bool,
    /// Whether the printer supports color output.
    pub supports_color: bool,
    /// Discovered paper trays supported by this printer.
    pub trays: Vec<PrintTrayInfo>,
}

/// Request parameters for [`crate::DocxClient::plan_print_job`] (`print.planJob`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintJobPlanParams {
    /// Target printer queue name, or `None` for the default destination.
    pub printer_name: Option<String>,
    /// Optional paper tray identifier.
    pub tray: Option<String>,
    /// Duplex mode (`"simplex"`, `"longEdge"`, or `"shortEdge"`).
    pub duplex: Option<String>,
    /// Color mode (`"color"`, `"grayscale"`, or `"blackTextOnly"`).
    pub color_mode: Option<String>,
    /// Comments mode (`"none"`, `"inMargins"`, or `"endOfDocument"`).
    pub comments_mode: Option<String>,
    /// Page range specification (for example `"1-3,5"`).
    pub range_spec: Option<String>,
    /// Page parity filter (`"all"`, `"oddOnly"`, or `"evenOnly"`).
    pub parity: Option<String>,
    /// Number of copies (`1..=999`).
    pub copies: Option<u32>,
    /// Whether multi-copy output is collated.
    pub collate: Option<bool>,
    /// Sheet imposition specification (preset name or structured JSON object).
    pub imposition: Option<Value>,
}

/// Validated print job plan returned by [`crate::DocxClient::plan_print_job`] (`print.planJob`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrintJobPlanResult {
    /// Whether the planned job configuration is valid.
    pub valid: bool,
    /// Total number of pages in the active document layout.
    pub total_document_pages: usize,
    /// Ordered 1-based page numbers scheduled for printing.
    pub planned_pages: Vec<usize>,
    /// Total count of logical document pages scheduled (`planned_pages.len()`).
    pub planned_page_count: usize,
    /// Number of physical output sheets required after imposition.
    pub sheet_count: usize,
    /// Resolved target printer name, if specified.
    pub printer_name: Option<String>,
    /// Resolved paper tray identifier, if specified.
    pub tray: Option<String>,
    /// Resolved duplex mode identifier.
    pub duplex: String,
    /// Resolved color mode identifier.
    pub color_mode: String,
    /// Resolved comments mode identifier.
    pub comments_mode: String,
    /// Resolved page range specification string, if specified.
    pub range_spec: Option<String>,
    /// Resolved parity filter identifier.
    pub parity: String,
    /// Copy count for the print job.
    pub copies: u32,
    /// Whether copies are collated.
    pub collate: bool,
    /// Resolved imposition mode label.
    pub imposition: String,
}

/// Preview snapshot returned inside [`MailMergeStateInfo`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMergePreviewInfo {
    /// Column-keyed map for the currently previewed dataset row (`None` if preview is off).
    pub active_row: Option<BTreeMap<String, String>>,
    /// Up to 20 sample dataset rows for preview table rendering.
    pub sample_rows: Vec<Vec<String>>,
}

/// Complete offline Mail Merge session state returned by [`crate::DocxClient::mail_merge_state`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMergeStateInfo {
    /// Persisted `<w:mailMerge>` configuration in `word/settings.xml`, if present.
    pub settings: Option<rocx_store::MailMergeSettings>,
    /// `true` when an explicit local dataset is currently loaded in the session.
    pub has_dataset: bool,
    /// Origin dataset format (`Csv`, `Json`, or `InMemory`), if loaded.
    pub source_kind: Option<rocx_store::MailMergeDataSourceKind>,
    /// Sandbox-resolved source file path for file-backed CSV/JSON datasets, if any.
    pub source_path: Option<String>,
    /// Total row count of the loaded dataset.
    pub row_count: usize,
    /// Ordered column headers of the loaded dataset.
    pub columns: Vec<String>,
    /// Zero-based index of the currently previewed dataset record (`None` = preview off).
    pub preview_record_index: Option<usize>,
    /// `true` when a `SKIPIF` field evaluated to `true` on the active preview record.
    pub preview_skipped: bool,
    /// Active row and bounded sample rows when a dataset is loaded.
    pub preview: Option<MailMergePreviewInfo>,
}

/// Explicit local data source input accepted by [`crate::DocxClient::load_mail_merge_data_source`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MailMergeDataSourceInput {
    /// Load a bounded local CSV or JSON file validated by the session `PathSandbox`.
    File {
        /// Local filesystem path to a `.csv`, `.tsv`, or `.json` file.
        path: PathBuf,
        /// Optional explicit format override (`"csv"` or `"json"`).
        format: Option<String>,
        /// Optional explicit CSV delimiter (`','`, `';'`, or `'\t'`).
        delimiter: Option<String>,
    },
    /// Parse an explicit in-memory CSV or JSON string.
    Inline {
        /// Format identifier (`"csv"` or `"json"`).
        format: String,
        /// Bounded UTF-8 CSV or JSON payload.
        content: String,
        /// Optional explicit CSV delimiter (`','`, `';'`, or `'\t'`).
        delimiter: Option<String>,
    },
    /// Supply an explicit in-memory table of column headers and row cells.
    Table {
        /// Column header names.
        headers: Vec<String>,
        /// Data rows.
        rows: Vec<Vec<String>>,
    },
    /// Clear the active dataset and reset preview state.
    Clear,
}

/// Output artifact mode for [`crate::DocxClient::execute_mail_merge`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MailMergeOutputMode {
    /// Stitch all non-skipped records into one `.docx` with Next Page section breaks.
    #[default]
    SingleDocx,
    /// Emit one standalone `.docx` file per non-skipped record.
    SeparateDocx,
    /// Export all non-skipped records to a single concatenated `.pdf`.
    SinglePdf,
    /// Emit one standalone `.pdf` file per non-skipped record.
    SeparatePdf,
}

impl MailMergeOutputMode {
    /// Returns the canonical command parameter string for this output mode.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SingleDocx => "singleDocx",
            Self::SeparateDocx => "separateDocx",
            Self::SinglePdf => "singlePdf",
            Self::SeparatePdf => "separatePdf",
        }
    }
}

/// Execution parameters passed to [`crate::DocxClient::execute_mail_merge`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMergeExecuteParams {
    /// Output materialization mode (`SingleDocx`, `SeparateDocx`, `SinglePdf`, or `SeparatePdf`).
    pub mode: MailMergeOutputMode,
    /// Target output file path (single modes) or output directory/stem (separate modes).
    pub output_path: PathBuf,
    /// Optional record limit cap (`<= 50_000`).
    pub limit: Option<usize>,
    /// Optional filename prefix used in `SeparateDocx` / `SeparatePdf` modes.
    pub prefix: Option<String>,
}

/// Result returned by [`crate::DocxClient::execute_mail_merge`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMergeExecuteResult {
    /// Mode identifier executed (`"singleDocx"`, `"separateDocx"`, `"singlePdf"`, or `"separatePdf"`).
    pub mode: String,
    /// Total dataset records inspected (after any `--limit` cap).
    pub total_records: usize,
    /// Number of non-skipped records emitted.
    pub merged_records: usize,
    /// Number of records skipped by `SKIPIF`.
    pub skipped_records: usize,
    /// Sandbox-validated output file paths written.
    pub output_paths: Vec<PathBuf>,
}

/// Parameters for inserting a Mail Merge field via [`crate::DocxClient::insert_mail_merge_field`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailMergeFieldInsertParams {
    /// Field keyword (`"MERGEFIELD"`, `"ADDRESSBLOCK"`, `"GREETINGLINE"`, `"NEXT"`, `"NEXTIF"`, `"SKIPIF"`, `"MERGEREC"`, or `"MERGESEQ"`).
    pub kind: String,
    /// Column or mapped field name (required for `"MERGEFIELD"`).
    pub field_name: Option<String>,
    /// Optional `\b` prefix emitted only when the field value is non-empty.
    pub before: Option<String>,
    /// Optional `\f` suffix emitted only when the field value is non-empty.
    pub after: Option<String>,
    /// Optional `\m` mapped-field lookup priority flag for `"MERGEFIELD"`.
    pub mapped: bool,
    /// Optional `\v` vertical formatting flag for `"MERGEFIELD"`.
    pub vertical: bool,
    /// Optional `\e` fallback text for `"GREETINGLINE"`.
    pub fallback: Option<String>,
    /// Left operand for `"NEXTIF"` / `"SKIPIF"`.
    pub expr1: Option<String>,
    /// Comparison operator (`=`, `<>`, `<`, `<=`, `>`, `>=`) for `"NEXTIF"` / `"SKIPIF"`.
    pub op: Option<String>,
    /// Right operand for `"NEXTIF"` / `"SKIPIF"`.
    pub expr2: Option<String>,
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rocx_io::FormatId;
    use serde_json::json;

    use super::{ConvertFormat, SaveReport};

    #[test]
    fn convert_format_supports_odt_variants_and_round_trip() {
        assert_eq!(
            ConvertFormat::from_extension("odt"),
            Some(ConvertFormat::Odt)
        );
        assert_eq!(
            ConvertFormat::from_extension(" .ODT "),
            Some(ConvertFormat::Odt)
        );
        assert_eq!(ConvertFormat::from_extension("..odt"), None);
        assert_eq!(
            ConvertFormat::from_path(Path::new("draft.odt")),
            Some(ConvertFormat::Odt)
        );
        assert_eq!(ConvertFormat::Odt.to_format_id(), FormatId::Odt);
        assert_eq!(ConvertFormat::Odt.as_str(), "odt");
        assert_eq!(ConvertFormat::Odt.extension(), "odt");
        assert_eq!(ConvertFormat::Odt.to_string(), "odt");
        assert_eq!(ConvertFormat::Markdown.extension(), "md");
        assert_eq!(ConvertFormat::Markdown.to_string(), "markdown");

        let serialized = serde_json::to_value(ConvertFormat::Odt).expect("serialize ConvertFormat");
        assert_eq!(serialized, json!("odt"));
        let deserialized: ConvertFormat =
            serde_json::from_value(json!("odt")).expect("deserialize ConvertFormat");
        assert_eq!(deserialized, ConvertFormat::Odt);
    }

    #[test]
    fn convert_format_supports_hwpx_variants_and_round_trip() {
        assert_eq!(
            ConvertFormat::from_extension("hwpx"),
            Some(ConvertFormat::Hwpx)
        );
        assert_eq!(
            ConvertFormat::from_extension(" .HWPX "),
            Some(ConvertFormat::Hwpx)
        );
        assert_eq!(ConvertFormat::from_extension("..hwpx"), None);
        assert_eq!(
            ConvertFormat::from_path(Path::new("report.hwpx")),
            Some(ConvertFormat::Hwpx)
        );
        assert_eq!(ConvertFormat::Hwpx.to_format_id(), FormatId::Hwpx);
        assert_eq!(ConvertFormat::Hwpx.as_str(), "hwpx");
        assert_eq!(ConvertFormat::Hwpx.extension(), "hwpx");
        assert_eq!(ConvertFormat::Hwpx.to_string(), "hwpx");

        let serialized = serde_json::to_value(ConvertFormat::Hwpx).expect("serialize Hwpx");
        assert_eq!(serialized, json!("hwpx"));
        let deserialized: ConvertFormat =
            serde_json::from_value(json!("hwpx")).expect("deserialize Hwpx");
        assert_eq!(deserialized, ConvertFormat::Hwpx);
    }

    #[test]
    fn save_report_preserves_odt_and_markdown_sync_fields() {
        let payload = json!({
            "path": "notes.odt",
            "strippedCategories": ["mathEquations"],
            "syncedFromMarkdown": false,
            "syncedFromOdt": true
        });
        let parsed: SaveReport = serde_json::from_value(payload).expect("deserialize SaveReport");
        assert_eq!(parsed.path, Path::new("notes.odt"));
        assert_eq!(parsed.stripped_categories, vec!["mathEquations"]);
        assert!(!parsed.synced_from_markdown);
        assert!(parsed.synced_from_odt);

        let roundtrip = serde_json::to_value(&parsed).expect("serialize SaveReport");
        assert_eq!(roundtrip["syncedFromOdt"], json!(true));
        assert_eq!(roundtrip["syncedFromMarkdown"], json!(false));
        assert_eq!(roundtrip["strippedCategories"], json!(["mathEquations"]));
    }
}
