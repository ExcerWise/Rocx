//! Shared Zotero reference manager configuration, CSL citation cluster, styled run, and DTO contracts.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::errors::EngineError;

/// Maximum UTF-8 byte length permitted for an `ADDIN ZOTERO_*` JSON payload (`256 KiB`).
pub const MAX_ZOTERO_FIELD_JSON_BYTES: usize = 256 * 1024;
/// Maximum number of Zotero citations scanned or formatted in a single document.
pub const MAX_ZOTERO_CITATIONS_PER_DOC: usize = 5_000;
/// Maximum number of items permitted inside a single Zotero citation cluster.
pub const MAX_ZOTERO_ITEMS_PER_CLUSTER: usize = 64;
/// Maximum UTF-8 byte length permitted for a `.csl` style or locale XML file (`1 MiB`).
pub const MAX_ZOTERO_CSL_BYTES: usize = 1024 * 1024;
/// Maximum HTTP response body size accepted from Local or Web Zotero APIs (`8 MiB`).
pub const MAX_ZOTERO_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
/// Maximum UTF-16 code units stored in each `ZOTERO_PREF_<N>` custom document property.
pub const MAX_ZOTERO_PREF_CHUNK_CHARS: usize = 255;
/// Maximum UTF-8 byte length for a Zotero endpoint URL string.
pub const MAX_ZOTERO_ENDPOINT_BYTES: usize = 512;
/// Maximum UTF-8 byte length for reassembled `ZOTERO_PREF_*` XML data (`64 KiB`).
pub const MAX_ZOTERO_PREF_XML_BYTES: usize = 64 * 1024;

/// Default Zotero Desktop loopback HTTP API base URL.
pub const ZOTERO_DEFAULT_LOCAL_ENDPOINT: &str = "http://127.0.0.1:23119";
/// Official Zotero Web API v3 base URL (HTTPS only).
pub const ZOTERO_WEB_API_BASE_URL: &str = "https://api.zotero.org";
/// Default CSL style URI assigned to newly initialized Zotero documents.
pub const ZOTERO_DEFAULT_STYLE_ID: &str = "http://www.zotero.org/styles/apa";
/// Default CSL locale tag assigned to newly initialized Zotero documents.
pub const ZOTERO_DEFAULT_LOCALE: &str = "en-US";
/// Default CSL citation JSON schema URL written into `ADDIN ZOTERO_ITEM` payloads.
pub const ZOTERO_CSL_CITATION_SCHEMA: &str =
    "https://github.com/citation-style-language/schema/raw/master/csl-citation.json";
/// Minimum permitted HTTP timeout in milliseconds.
pub const ZOTERO_MIN_TIMEOUT_MS: u32 = 500;
/// Maximum permitted HTTP timeout in milliseconds.
pub const ZOTERO_MAX_TIMEOUT_MS: u32 = 30_000;
/// Default HTTP timeout in milliseconds.
pub const ZOTERO_DEFAULT_TIMEOUT_MS: u32 = 5_000;

/// Zotero backend connection mode (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum ZoteroConnectionMode {
    /// Local Zotero Desktop HTTP server on `127.0.0.1:23119` (offline, no API key).
    #[default]
    Local = 0,
    /// Official Zotero Web API v3 (`https://api.zotero.org`, HTTPS + API key).
    WebApi = 1,
    /// Try Local Desktop API first; fall back to Web API v3 if unreachable and configured.
    Auto = 2,
}

impl ZoteroConnectionMode {
    /// All supported connection modes in deterministic order.
    pub const ALL: [Self; 3] = [Self::Local, Self::WebApi, Self::Auto];

    /// Returns the canonical camelCase identifier string.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::WebApi => "webApi",
            Self::Auto => "auto",
        }
    }

    /// Parses a connection mode identifier (case-insensitive).
    #[must_use]
    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "local" => Some(Self::Local),
            "webapi" | "web_api" | "web-api" | "web" => Some(Self::WebApi),
            "auto" => Some(Self::Auto),
            _ => None,
        }
    }
}

/// Note container kind used for note-class CSL styles (such as Chicago Full Note).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum ZoteroNoteType {
    /// Insert note-style citations as Word footnotes (`word/footnotes.xml`).
    #[default]
    Footnotes = 0,
    /// Insert note-style citations as Word endnotes (`word/endnotes.xml`).
    Endnotes = 1,
}

impl ZoteroNoteType {
    /// Returns the numeric value stored in Zotero's `noteType` XML preference (`0` = footnotes, `1` = endnotes).
    #[must_use]
    pub const fn as_pref_code(self) -> u8 {
        self as u8
    }

    /// Parses Zotero's numeric or string `noteType` preference token.
    #[must_use]
    pub fn from_pref_value(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "1" | "endnotes" | "endnote" => Self::Endnotes,
            _ => Self::Footnotes,
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_data_version() -> u32 {
    3
}

fn default_local_endpoint() -> String {
    ZOTERO_DEFAULT_LOCAL_ENDPOINT.to_owned()
}

fn default_style_id() -> String {
    ZOTERO_DEFAULT_STYLE_ID.to_owned()
}

fn default_locale() -> String {
    ZOTERO_DEFAULT_LOCALE.to_owned()
}

fn default_timeout_ms() -> u32 {
    ZOTERO_DEFAULT_TIMEOUT_MS
}

fn default_field_type() -> String {
    "Field".to_owned()
}

fn default_citation_schema() -> String {
    ZOTERO_CSL_CITATION_SCHEMA.to_owned()
}

/// Non-secret user/application configuration for direct Zotero integration.
///
/// The optional Zotero Web API key is strictly excluded from this struct and MUST be stored
/// separately inside a zeroizing [`crate::SecretCredential`] backed by owner-only OS storage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ZoteroConfig {
    /// Master toggle enabling Zotero reference manager integration.
    pub enabled: bool,
    /// Selected Zotero backend mode.
    pub mode: ZoteroConnectionMode,
    /// Local Zotero Desktop HTTP endpoint (loopback by default).
    #[serde(default = "default_local_endpoint")]
    pub local_endpoint: String,
    /// Explicit opt-in allowing non-loopback `http://` hosts for `local_endpoint`.
    pub allow_remote_local: bool,
    /// Numeric Zotero Web API user ID (empty when unused).
    pub web_user_id: String,
    /// Optional path override to the local Zotero Data Directory (for `.csl` style discovery).
    pub zotero_data_dir: Option<String>,
    /// Default CSL style URI/ID for new documents.
    #[serde(default = "default_style_id")]
    pub default_style_id: String,
    /// Default CSL locale tag for new documents (e.g. `"en-US"`).
    #[serde(default = "default_locale")]
    pub default_locale: String,
    /// Request connect/read timeout in milliseconds (`500..=30_000`).
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u32,
    /// Automatically reformat citations and bibliography after inserting or editing a citation.
    #[serde(default = "default_true")]
    pub auto_refresh_on_insert: bool,
}

impl Default for ZoteroConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: ZoteroConnectionMode::Local,
            local_endpoint: ZOTERO_DEFAULT_LOCAL_ENDPOINT.to_owned(),
            allow_remote_local: false,
            web_user_id: String::new(),
            zotero_data_dir: None,
            default_style_id: ZOTERO_DEFAULT_STYLE_ID.to_owned(),
            default_locale: ZOTERO_DEFAULT_LOCALE.to_owned(),
            timeout_ms: ZOTERO_DEFAULT_TIMEOUT_MS,
            auto_refresh_on_insert: true,
        }
    }
}

impl ZoteroConfig {
    /// Validates timeout bounds, endpoint URL syntax, host presence, and `web_user_id` format.
    pub fn validate(&self) -> Result<(), EngineError> {
        if !(ZOTERO_MIN_TIMEOUT_MS..=ZOTERO_MAX_TIMEOUT_MS).contains(&self.timeout_ms) {
            return Err(EngineError::InvalidDimension(format!(
                "Zotero timeout_ms {} must be in {}..={}",
                self.timeout_ms, ZOTERO_MIN_TIMEOUT_MS, ZOTERO_MAX_TIMEOUT_MS
            )));
        }

        validate_zotero_local_endpoint(&self.local_endpoint)?;

        let user_id = self.web_user_id.trim();

        if !user_id.is_empty() && !user_id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(EngineError::InvalidIdentifier(
                "Zotero web_user_id must contain only ASCII digits".to_owned(),
            ));
        }

        if self.default_style_id.len() > MAX_ZOTERO_ENDPOINT_BYTES {
            return Err(EngineError::ResourceLimitExceeded(
                "Zotero default_style_id exceeds maximum length".to_owned(),
            ));
        }

        if self.default_locale.len() > 64 {
            return Err(EngineError::ResourceLimitExceeded(
                "Zotero default_locale exceeds maximum length".to_owned(),
            ));
        }

        Ok(())
    }
}

/// Validates that `endpoint` uses `http://`, stays bounded, has a host, and lacks control chars.
pub fn validate_zotero_local_endpoint(endpoint: &str) -> Result<(), EngineError> {
    if endpoint.len() > MAX_ZOTERO_ENDPOINT_BYTES {
        return Err(EngineError::ResourceLimitExceeded(format!(
            "Zotero endpoint ({} bytes) exceeds {} bytes",
            endpoint.len(),
            MAX_ZOTERO_ENDPOINT_BYTES
        )));
    }

    if endpoint
        .chars()
        .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(EngineError::SecurityViolation(
            "Zotero endpoint cannot contain whitespace or control characters".to_owned(),
        ));
    }

    let Some(rest) = endpoint.strip_prefix("http://") else {
        return Err(EngineError::SecurityViolation(
            "Zotero local endpoint must use the http:// scheme".to_owned(),
        ));
    };

    if rest.is_empty() || rest.starts_with(['/', '\\', ':', '@', '?', '#']) {
        return Err(EngineError::SecurityViolation(
            "Zotero local endpoint must include a host".to_owned(),
        ));
    }

    Ok(())
}

/// Document-level Zotero citation preferences persisted in `docProps/custom.xml` (`ZOTERO_PREF_*`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ZoteroDocumentPrefs {
    /// Zotero preference schema version (typically `3`).
    #[serde(default = "default_data_version")]
    pub data_version: u32,
    /// Originating Zotero or Rocx version string written to `zotero-version`.
    pub zotero_version: String,
    /// Random session identifier bound to this document (`<session id="..."/>`).
    pub session_id: String,
    /// Active CSL style URI or identifier (`<style id="..."/>`).
    #[serde(default = "default_style_id")]
    pub style_id: String,
    /// Active CSL formatting locale (`<style locale="..."/>`).
    #[serde(default = "default_locale")]
    pub locale: String,
    /// Whether the document tracks an active bibliography (`hasBibliography="1"`).
    pub has_bibliography: bool,
    /// Field encoding mode (`"Field"` for `.docx`, `"ReferenceMark"` for `.odt`).
    #[serde(default = "default_field_type")]
    pub field_type: String,
    /// Footnotes vs endnotes placement for note-class CSL styles.
    pub note_type: ZoteroNoteType,
    /// Whether automatic journal title abbreviation is enabled.
    pub automatic_journal_abbreviations: bool,
}

impl Default for ZoteroDocumentPrefs {
    fn default() -> Self {
        Self {
            data_version: 3,
            zotero_version: "7.0".to_owned(),
            session_id: String::new(),
            style_id: ZOTERO_DEFAULT_STYLE_ID.to_owned(),
            locale: ZOTERO_DEFAULT_LOCALE.to_owned(),
            has_bibliography: false,
            field_type: "Field".to_owned(),
            note_type: ZoteroNoteType::Footnotes,
            automatic_journal_abbreviations: false,
        }
    }
}

/// Standard CSL 1.0.2 citation locator labels (`1` byte).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum ZoteroLocatorLabel {
    /// Page number(s).
    #[default]
    Page = 0,
    /// Book subdivision.
    Book = 1,
    /// Chapter.
    Chapter = 2,
    /// Column.
    Column = 3,
    /// Figure.
    Figure = 4,
    /// Folio.
    Folio = 5,
    /// Issue.
    Issue = 6,
    /// Line.
    Line = 7,
    /// Note.
    Note = 8,
    /// Opus.
    Opus = 9,
    /// Part.
    Part = 10,
    /// Paragraph.
    Paragraph = 11,
    /// Section.
    Section = 12,
    /// Sub verbo (`s.v.`).
    SubVerbo = 13,
    /// Verse.
    Verse = 14,
    /// Volume.
    Volume = 15,
}

impl ZoteroLocatorLabel {
    /// All 16 standard CSL locator labels in display order.
    pub const ALL: [Self; 16] = [
        Self::Page,
        Self::Book,
        Self::Chapter,
        Self::Column,
        Self::Figure,
        Self::Folio,
        Self::Issue,
        Self::Line,
        Self::Note,
        Self::Opus,
        Self::Part,
        Self::Paragraph,
        Self::Section,
        Self::SubVerbo,
        Self::Verse,
        Self::Volume,
    ];

    /// Canonical CSL locator string token.
    #[must_use]
    pub const fn as_csl_str(self) -> &'static str {
        match self {
            Self::Page => "page",
            Self::Book => "book",
            Self::Chapter => "chapter",
            Self::Column => "column",
            Self::Figure => "figure",
            Self::Folio => "folio",
            Self::Issue => "issue",
            Self::Line => "line",
            Self::Note => "note",
            Self::Opus => "opus",
            Self::Part => "part",
            Self::Paragraph => "paragraph",
            Self::Section => "section",
            Self::SubVerbo => "sub verbo",
            Self::Verse => "verse",
            Self::Volume => "volume",
        }
    }

    /// Parses a CSL locator token (case-insensitive).
    #[must_use]
    pub fn from_csl_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "page" | "p" | "pp" => Some(Self::Page),
            "book" | "bk" => Some(Self::Book),
            "chapter" | "chap" | "ch" => Some(Self::Chapter),
            "column" | "col" => Some(Self::Column),
            "figure" | "fig" => Some(Self::Figure),
            "folio" | "fol" => Some(Self::Folio),
            "issue" | "no" => Some(Self::Issue),
            "line" | "l" => Some(Self::Line),
            "note" | "n" => Some(Self::Note),
            "opus" | "op" => Some(Self::Opus),
            "part" | "pt" => Some(Self::Part),
            "paragraph" | "para" => Some(Self::Paragraph),
            "section" | "sec" => Some(Self::Section),
            "sub verbo" | "sub-verbo" | "subverbo" | "sv" => Some(Self::SubVerbo),
            "verse" | "v" => Some(Self::Verse),
            "volume" | "vol" => Some(Self::Volume),
            _ => None,
        }
    }
}

/// One cited reference entry inside a [`ZoteroCitationCluster`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ZoteroCitationItem {
    /// Local integer or string identifier assigned by Zotero.
    pub id: Value,
    /// Canonical Zotero item URIs (`http://zotero.org/users/.../items/...`).
    pub uris: Vec<String>,
    /// Embedded CSL-JSON item metadata object for offline/co-author fidelity.
    pub item_data: Value,
    /// Optional locator value (e.g. `"42-45"`).
    pub locator: Option<String>,
    /// Optional CSL locator label (defaults to `page` when `locator` is set).
    pub label: Option<ZoteroLocatorLabel>,
    /// Optional text prepended inside the citation cluster (e.g. `"see "`).
    pub prefix: Option<String>,
    /// Optional text appended after the item citation.
    pub suffix: Option<String>,
    /// Suppress author name for narrative citations (`Smith (2024)`).
    pub suppress_author: bool,
}

/// Complete `ADDIN ZOTERO_ITEM CSL_CITATION` cluster payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ZoteroCitationCluster {
    /// Unique alphanumeric cluster identifier generated for this insertion.
    pub citation_id: String,
    /// Footnote/endnote index (`0` for in-text citations, `>= 1` for note citations).
    pub note_index: u32,
    /// Formatted HTML representation written into `properties.formattedCitation`.
    pub formatted_citation: String,
    /// Plain-text representation written into `properties.plainCitation`.
    pub plain_citation: String,
    /// Whether Zotero should preserve manual ordering instead of style sorting.
    pub unsorted: bool,
    /// Ordered cited items inside this cluster (`<= MAX_ZOTERO_ITEMS_PER_CLUSTER`).
    pub citation_items: Vec<ZoteroCitationItem>,
    /// CSL citation JSON schema URL.
    #[serde(default = "default_citation_schema")]
    pub schema: String,
}

impl Default for ZoteroCitationCluster {
    fn default() -> Self {
        Self {
            citation_id: String::new(),
            note_index: 0,
            formatted_citation: String::new(),
            plain_citation: String::new(),
            unsorted: false,
            citation_items: Vec::new(),
            schema: ZOTERO_CSL_CITATION_SCHEMA.to_owned(),
        }
    }
}

/// JSON options embedded in an `ADDIN ZOTERO_BIBL {...} CSL_BIBLIOGRAPHY` field.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ZoteroBibOptions {
    /// Uncited item URI groups forced into the bibliography.
    pub uncited: Vec<Vec<String>>,
    /// Cited item URI groups explicitly omitted from the bibliography.
    pub omitted: Vec<Vec<String>>,
    /// User-edited bibliography entry overrides.
    pub custom: Vec<Value>,
}

/// One formatted rich-text run emitted by the CSL formatter for OOXML field results.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ZoteroStyledRun {
    /// Run display text.
    pub text: String,
    /// Bold styling (`<w:b/>`).
    pub bold: bool,
    /// Italic styling (`<w:i/>`).
    pub italic: bool,
    /// Single underline (`<w:u w:val="single"/>`).
    pub underline: bool,
    /// Superscript alignment (`<w:vertAlign w:val="superscript"/>`).
    pub superscript: bool,
    /// Subscript alignment (`<w:vertAlign w:val="subscript"/>`).
    pub subscript: bool,
    /// Small caps styling (`<w:smallCaps/>`).
    pub small_caps: bool,
    /// Optional validated external hyperlink URL wrapped in `<w:hyperlink>`.
    pub hyperlink_url: Option<String>,
}

impl ZoteroStyledRun {
    /// Constructs a plain unformatted run containing `text`.
    #[must_use]
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }
}

/// One formatted paragraph inside a Zotero bibliography result block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ZoteroStyledParagraph {
    /// Ordered rich-text runs comprising the paragraph.
    pub runs: Vec<ZoteroStyledRun>,
    /// Optional OOXML paragraph style identifier (defaults to `"Bibliography"`).
    pub style_id: Option<String>,
    /// Optional hanging indent width in twips (for example `720` = `0.5 in`).
    pub hanging_indent_twips: Option<i32>,
}

impl Default for ZoteroStyledParagraph {
    fn default() -> Self {
        Self {
            runs: Vec::new(),
            style_id: Some("Bibliography".to_owned()),
            hanging_indent_twips: Some(720),
        }
    }
}

/// Lightweight search/list projection of a Zotero item for picker UIs and CLI output.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ZoteroItemSummary {
    /// Zotero 8-character item key.
    pub key: String,
    /// Permanent Zotero URI (`http://zotero.org/.../items/<key>`).
    pub uri: String,
    /// Zotero/CSL item type (e.g. `"article-journal"`, `"book"`).
    pub item_type: String,
    /// Item title.
    pub title: String,
    /// Formatted creator summary (e.g. `"Knuth, D."` or `"Smith et al."`).
    pub creators_display: String,
    /// Publication year string.
    pub year: String,
    /// Optional journal/container or publisher name.
    pub container_title: String,
    /// Optional DOI string.
    pub doi: Option<String>,
    /// Full CSL-JSON object ready for embedding inside `ADDIN ZOTERO_ITEM`.
    pub csl_json: Value,
    /// `true` when loaded from the active document's embedded citation cache.
    pub from_document_cache: bool,
}

/// Zotero collection summary entry.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ZoteroCollectionSummary {
    /// Zotero collection key.
    pub key: String,
    /// Collection display name.
    pub name: String,
    /// Optional parent collection key.
    pub parent_key: Option<String>,
    /// Approximate item count inside the collection (if provided by server).
    pub item_count: Option<u32>,
}

/// Zotero group library summary entry.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ZoteroGroupSummary {
    /// Numeric group library ID as string.
    pub id: String,
    /// Group display name.
    pub name: String,
    /// Group library type (e.g. `"PublicOpen"`, `"Private"`).
    pub group_type: String,
}

/// Diagnostic connectivity state returned by [`ZoteroConnectionStatus`].
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum ZoteroConnectionState {
    /// Connected to Zotero Desktop Local API on loopback.
    ConnectedLocal = 0,
    /// Zotero Desktop is running (`/connector/ping` responded) but Local API returned `403`.
    LocalApiDisabled = 1,
    /// No Zotero Desktop process responded on the configured local endpoint.
    #[default]
    ZoteroNotRunning = 2,
    /// Connected to Zotero Web API v3 (`https://api.zotero.org`).
    ConnectedWebApi = 3,
    /// Web API v3 rejected the API key or user ID (`401`/`403`).
    WebApiAuthFailed = 4,
    /// Connection was blocked by `SessionPolicy::block_external_network` or air-gapped policy.
    BlockedByPolicy = 5,
    /// Network or endpoint error prevented connecting.
    OfflineError = 6,
}

/// Detailed diagnostic response produced by a Zotero connection probe.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ZoteroConnectionStatus {
    /// High-level state classification.
    pub state: ZoteroConnectionState,
    /// Backend endpoint probed (never includes API keys).
    pub endpoint: String,
    /// Detected Zotero server version string when available.
    pub server_version: Option<String>,
    /// Optional human-readable diagnostic message.
    pub message: Option<String>,
}

/// Summary of one `ADDIN ZOTERO_ITEM` citation found in an open document.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ZoteroDocumentCitationInfo {
    /// Story label (`"body"`, `"footnote"`, `"endnote"`, `"header"`, `"footer"`).
    pub story: String,
    /// Part path inside the OPC package.
    pub part_path: String,
    /// Enclosing paragraph node ID.
    pub paragraph_id: u64,
    /// Node ID of the citation field's opening `<w:fldChar w:fldCharType="begin"/>`.
    pub begin_fld_char_id: u64,
    /// Parsed citation cluster payload.
    pub cluster: ZoteroCitationCluster,
}

#[cfg(test)]
mod tests;
