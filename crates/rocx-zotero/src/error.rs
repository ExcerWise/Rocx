//! Error types returned by `rocx-zotero`.

use thiserror::Error;

/// Failures produced by Zotero HTTP clients, CSL-JSON parsing, or CSL style formatting.
#[derive(Debug, Error)]
pub enum ZoteroError {
    /// Endpoint, user ID, timeout, or style identifier failed validation.
    #[error("invalid Zotero configuration: {0}")]
    InvalidConfig(String),
    /// Operation was denied by `SessionPolicy::block_external_network` or air-gap policy.
    #[error("Zotero network access blocked by policy: {0}")]
    BlockedByPolicy(String),
    /// Zotero Desktop responded to `/connector/ping` but Local API returned `403`.
    #[error("Zotero Local API is disabled in Zotero Settings -> Advanced")]
    LocalApiDisabled,
    /// Zotero Desktop is not running or unreachable on the local loopback endpoint.
    #[error("Zotero Desktop is not running or unreachable: {0}")]
    NotRunning(String),
    /// Web API v3 rejected credentials (`401`/`403`).
    #[error("Zotero Web API authentication failed: {0}")]
    Unauthorized(String),
    /// Remote server rate-limited requests (`429`).
    #[error("Zotero API rate limit exceeded")]
    RateLimited,
    /// Transport or non-success HTTP status failure.
    #[error("Zotero HTTP error: {0}")]
    Http(String),
    /// Payload exceeded configured byte limit.
    #[error("Zotero payload exceeded size limit: {0}")]
    SizeLimit(String),
    /// Invalid JSON or CSL-JSON payload.
    #[error("failed to parse Zotero payload: {0}")]
    Parse(String),
    /// Invalid or unavailable CSL style/locale XML.
    #[error("CSL style error: {0}")]
    CslStyle(String),
    /// Local filesystem error (style directory / cache access).
    #[error("Zotero I/O error: {0}")]
    Io(String),
}
