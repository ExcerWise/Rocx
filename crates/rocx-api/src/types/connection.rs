use super::{
    Arc, AuthorIdentity, Deserialize, Locale, NodeId, PartId, PathBuf, PathSandbox, ResourceLimits,
    RetryTier, Serialize, SocketAddr, StoryScope, TemplateOpenMode, VersionStore,
};
use rocx_contracts::ZoteroConfig;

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
#[derive(Clone)]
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
    /// Optional non-secret Zotero integration configuration.
    pub zotero_config: Option<ZoteroConfig>,
    /// Optional Zotero Web API v3 key (never serialized or printed in `Debug`).
    pub zotero_api_key: Option<String>,
    /// Optional profile directory holding cached CSL styles (`<profile>/csl/`).
    pub zotero_profile_dir: Option<PathBuf>,
}

impl std::fmt::Debug for ApiConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiConfig")
            .field("sandbox", &self.sandbox)
            .field("resource_limits", &self.resource_limits)
            .field("author", &self.author)
            .field("locale", &self.locale)
            .field("bundled_fonts_only", &self.bundled_fonts_only)
            .field("version_store", &self.version_store.is_some())
            .field("version_profile_dir", &self.version_profile_dir)
            .field("template_open_mode", &self.template_open_mode)
            .field("allow_autorecover", &self.allow_autorecover)
            .field("sandbox_tier", &self.sandbox_tier)
            .field("skip_embedded_media", &self.skip_embedded_media)
            .field("zotero_config", &self.zotero_config)
            .field(
                "zotero_api_key",
                &self.zotero_api_key.as_ref().map(|_| "[REDACTED]"),
            )
            .field("zotero_profile_dir", &self.zotero_profile_dir)
            .finish()
    }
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
            zotero_config: None,
            zotero_api_key: None,
            zotero_profile_dir: None,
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
