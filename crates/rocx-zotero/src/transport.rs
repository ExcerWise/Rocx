//! Mockable HTTP transport and hardened `ureq` implementation with strict SSRF and size guards.

use std::io::Read;
use std::net::{IpAddr, ToSocketAddrs};
use std::time::Duration;

use rocx_contracts::{
    MAX_ZOTERO_RESPONSE_BYTES, ZOTERO_WEB_API_BASE_URL, ZoteroConfig,
    validate_zotero_local_endpoint,
};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use crate::error::ZoteroError;

/// Outbound HTTP GET request issued by [`crate::ZoteroClient`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoteroHttpRequest {
    /// Absolute target URL (`http://` loopback for Local, `https://api.zotero.org/...` for Web).
    pub url: String,
    /// Request headers (`(name, value)`). API keys are redacted in logs/errors.
    pub headers: Vec<(String, String)>,
    /// Per-request timeout in milliseconds.
    pub timeout_ms: u32,
    /// Hard response body upper bound in bytes.
    pub max_bytes: usize,
    /// `true` when targeting the local loopback API (disallows non-loopback unless `allow_remote_local`).
    pub is_local: bool,
    /// Explicit opt-in allowing non-loopback local endpoints.
    pub allow_remote_local: bool,
    /// When `true`, any non-loopback target is rejected immediately without DNS/socket access.
    pub block_external_network: bool,
}

/// Raw HTTP response returned by a [`ZoteroTransport`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoteroHttpResponse {
    /// HTTP status code (e.g. `200`, `403`, `401`).
    pub status: u16,
    /// Response body bytes (guaranteed `<= max_bytes`).
    pub body: Vec<u8>,
    /// Optional `Zotero-Server-Version` or `Server` header value.
    pub server_version: Option<String>,
}

/// Transport abstraction allowing deterministic offline unit tests without sockets.
pub trait ZoteroTransport: Send + Sync {
    /// Executes a bounded HTTP GET request.
    fn get(&self, req: &ZoteroHttpRequest) -> Result<ZoteroHttpResponse, ZoteroError>;
}

/// Production `ureq` HTTP/HTTPS transport (`rustls` + `platform-verifier`, zero redirects).
pub struct UreqZoteroTransport {
    tls_config: TlsConfig,
}

impl Default for UreqZoteroTransport {
    fn default() -> Self {
        Self::new()
    }
}

impl UreqZoteroTransport {
    /// Constructs a hardened [`UreqZoteroTransport`].
    #[must_use]
    pub fn new() -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let tls_config = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .root_certs(RootCerts::PlatformVerifier)
            .build();

        Self { tls_config }
    }

    fn build_agent(&self, timeout_ms: u32) -> ureq::Agent {
        let timeout = Duration::from_millis(u64::from(timeout_ms));

        ureq::Agent::config_builder()
            .tls_config(self.tls_config.clone())
            .timeout_connect(Some(timeout))
            .timeout_per_read(Some(timeout))
            .timeout_global(Some(timeout.saturating_mul(2)))
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(true)
            .build()
            .into()
    }
}

fn split_authority_host_port(url: &str, default_port: u16) -> Option<(String, u16)> {
    let after_scheme = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))?;
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(after_scheme);

    if authority.is_empty() || authority.contains('@') {
        return None;
    }

    if let Some(rest) = authority.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        let port = if let Some(p) = tail.strip_prefix(':') {
            p.parse::<u16>().ok()?
        } else if tail.is_empty() {
            default_port
        } else {
            return None;
        };

        return Some((host.to_owned(), port));
    }

    if let Some((host, p)) = authority.rsplit_once(':') {
        let port = p.parse::<u16>().ok()?;

        return Some((host.to_owned(), port));
    }

    Some((authority.to_owned(), default_port))
}

fn is_loopback_host_literal(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }

    host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Validates SSRF/policy constraints for a [`ZoteroHttpRequest`] before any socket connection.
pub fn validate_request_target(req: &ZoteroHttpRequest) -> Result<(), ZoteroError> {
    if req.is_local {
        validate_zotero_local_endpoint(&req.url)
            .map_err(|e| ZoteroError::InvalidConfig(e.to_string()))?;
        let (host, port) = split_authority_host_port(&req.url, 80)
            .ok_or_else(|| ZoteroError::InvalidConfig("malformed local Zotero host".to_owned()))?;
        let is_loopback = is_loopback_host_literal(&host);

        if !is_loopback {
            if req.block_external_network {
                return Err(ZoteroError::BlockedByPolicy(
                    "non-loopback Zotero endpoint blocked by external network policy".to_owned(),
                ));
            }
            if !req.allow_remote_local {
                return Err(ZoteroError::InvalidConfig(
                    "non-loopback local Zotero endpoint requires explicit allow_remote_local opt-in"
                        .to_owned(),
                ));
            }
        } else if !host.eq_ignore_ascii_case("127.0.0.1") && host != "::1" {
            // Confirm localhost resolves strictly to loopback addresses (prevents DNS rebinding).
            if let Ok(addrs) = (host.as_str(), port).to_socket_addrs() {
                for addr in addrs {
                    if !addr.ip().is_loopback() {
                        return Err(ZoteroError::InvalidConfig(
                            "local Zotero hostname resolved to a non-loopback address".to_owned(),
                        ));
                    }
                }
            }
        }

        return Ok(());
    }

    if req.block_external_network {
        return Err(ZoteroError::BlockedByPolicy(
            "external Zotero HTTPS requests are disabled by session policy".to_owned(),
        ));
    }

    let allowed_web = req.url.starts_with(ZOTERO_WEB_API_BASE_URL)
        && req
            .url
            .as_bytes()
            .get(ZOTERO_WEB_API_BASE_URL.len())
            .is_some_and(|&b| b == b'/');
    let allowed_style = req.url.starts_with("https://www.zotero.org/styles/");

    if !allowed_web && !allowed_style {
        return Err(ZoteroError::InvalidConfig(
            "remote Zotero URL must target api.zotero.org or www.zotero.org/styles".to_owned(),
        ));
    }

    Ok(())
}

/// Normalizes a configured local endpoint base URL (trimming trailing slashes).
#[must_use]
pub fn normalize_local_base(cfg: &ZoteroConfig) -> String {
    cfg.local_endpoint.trim().trim_end_matches('/').to_owned()
}

fn read_bounded_body(
    body: &mut ureq::Body,
    max_bytes: usize,
) -> Result<Vec<u8>, ZoteroError> {
    let limit = max_bytes.min(MAX_ZOTERO_RESPONSE_BYTES);
    let cap = u64::try_from(limit.saturating_add(1)).unwrap_or(u64::MAX);
    let mut out = Vec::new();

    body.as_reader()
        .take(cap)
        .read_to_end(&mut out)
        .map_err(|err| ZoteroError::Http(format!("failed reading Zotero response: {err}")))?;

    if out.len() > limit {
        return Err(ZoteroError::SizeLimit(format!(
            "Zotero response exceeded {limit} bytes"
        )));
    }

    Ok(out)
}

fn classify_ureq_error(err: &ureq::Error, is_local: bool) -> ZoteroError {
    let msg = err.to_string();

    if is_local
        && (msg.contains("Connection refused")
            || msg.contains("os error 10061")
            || msg.contains("timed out")
            || msg.contains("No connection could be made"))
    {
        return ZoteroError::NotRunning(msg);
    }

    ZoteroError::Http(msg)
}

impl ZoteroTransport for UreqZoteroTransport {
    fn get(&self, req: &ZoteroHttpRequest) -> Result<ZoteroHttpResponse, ZoteroError> {
        validate_request_target(req)?;

        let agent = self.build_agent(req.timeout_ms);
        let mut builder = agent
            .get(&req.url)
            .header("User-Agent", concat!("Rocx/", env!("CARGO_PKG_VERSION")));

        for (k, v) in &req.headers {
            builder = builder.header(k.as_str(), v.as_str());
        }

        let mut response = builder
            .call()
            .map_err(|err| classify_ureq_error(&err, req.is_local))?;
        let status = response.status().as_u16();
        let server_version = response
            .headers()
            .get("Zotero-Server-Version")
            .or_else(|| response.headers().get("Server"))
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned);
        let body = read_bounded_body(response.body_mut(), req.max_bytes)?;

        Ok(ZoteroHttpResponse {
            status,
            body,
            server_version,
        })
    }
}
