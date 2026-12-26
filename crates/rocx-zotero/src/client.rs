//! Unified Zotero Desktop Local API and Web API v3 REST client.

use std::collections::BTreeMap;

use rocx_contracts::{
    MAX_ZOTERO_RESPONSE_BYTES, SecretCredential, ZOTERO_WEB_API_BASE_URL, ZoteroCollectionSummary,
    ZoteroConfig, ZoteroConnectionMode, ZoteroConnectionState, ZoteroConnectionStatus,
    ZoteroGroupSummary, ZoteroItemSummary,
};
use serde_json::Value;

use crate::csl_json::{
    parse_csljson_map, parse_zotero_collections, parse_zotero_groups, parse_zotero_items_response,
};
use crate::error::ZoteroError;
use crate::transport::{ZoteroHttpRequest, ZoteroTransport, normalize_local_base};

const ITEM_KEY_BATCH_SIZE: usize = 50;

/// Library target scope for search and refresh requests.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ZoteroLibraryScope {
    /// Current user's personal library (`users/0` locally, `users/<web_user_id>` on Web API).
    #[default]
    MyLibrary,
    /// Shared group library (`groups/<group_id>`).
    Group(String),
}

/// Search parameters accepted by [`ZoteroClient::search_items`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZoteroSearchQuery {
    /// Free-text query (`q`).
    pub query: String,
    /// Search scope (`titleCreatorYear` or `everything`).
    pub everything: bool,
    /// Optional collection filter key.
    pub collection_key: Option<String>,
    /// Target library scope (My Library or Group).
    pub library: ZoteroLibraryScope,
    /// Zero-based pagination offset.
    pub start: usize,
    /// Maximum items returned (`1..=100`).
    pub limit: usize,
}

impl Default for ZoteroSearchQuery {
    fn default() -> Self {
        Self {
            query: String::new(),
            everything: false,
            collection_key: None,
            library: ZoteroLibraryScope::MyLibrary,
            start: 0,
            limit: 25,
        }
    }
}

/// Client speaking official Zotero Local HTTP API (`127.0.0.1:23119`) and Web API v3.
pub struct ZoteroClient<T: ZoteroTransport> {
    config: ZoteroConfig,
    api_key: Option<SecretCredential>,
    block_external_network: bool,
    transport: T,
}

impl<T: ZoteroTransport> ZoteroClient<T> {
    /// Constructs a new client backed by `transport`.
    #[must_use]
    pub fn new(
        config: ZoteroConfig,
        api_key: Option<SecretCredential>,
        block_external_network: bool,
        transport: T,
    ) -> Self {
        Self {
            config,
            api_key,
            block_external_network,
            transport,
        }
    }

    fn base_headers(&self, is_local: bool) -> Vec<(String, String)> {
        let mut headers = vec![("Zotero-API-Version".to_owned(), "3".to_owned())];

        if is_local {
            headers.push(("Zotero-Allowed-Request".to_owned(), "1".to_owned()));
        } else if let Some(ref key) = self.api_key
            && !key.is_empty()
        {
            headers.push(("Zotero-API-Key".to_owned(), key.as_str().to_owned()));
        }

        headers
    }

    fn build_req(&self, url: String, is_local: bool) -> ZoteroHttpRequest {
        ZoteroHttpRequest {
            url,
            headers: self.base_headers(is_local),
            timeout_ms: self.config.timeout_ms,
            max_bytes: MAX_ZOTERO_RESPONSE_BYTES,
            is_local,
            allow_remote_local: self.config.allow_remote_local,
            block_external_network: self.block_external_network,
        }
    }

    fn use_local_backend(&self) -> bool {
        match self.config.mode {
            ZoteroConnectionMode::Local => true,
            ZoteroConnectionMode::WebApi => false,
            ZoteroConnectionMode::Auto => true,
        }
    }

    fn library_prefix(
        &self,
        scope: &ZoteroLibraryScope,
        is_local: bool,
    ) -> Result<String, ZoteroError> {
        match scope {
            ZoteroLibraryScope::MyLibrary => {
                if is_local {
                    Ok(format!(
                        "{}/api/users/0",
                        normalize_local_base(&self.config)
                    ))
                } else {
                    let uid = self.config.web_user_id.trim();

                    if uid.is_empty() || !uid.bytes().all(|b| b.is_ascii_digit()) {
                        return Err(ZoteroError::InvalidConfig(
                            "numeric Zotero web_user_id is required for Web API access".to_owned(),
                        ));
                    }

                    Ok(format!("{ZOTERO_WEB_API_BASE_URL}/users/{uid}"))
                }
            }
            ZoteroLibraryScope::Group(gid) => {
                let clean = gid.trim();

                if clean.is_empty() || !clean.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(ZoteroError::InvalidConfig(
                        "Zotero group ID must contain only ASCII digits".to_owned(),
                    ));
                }

                if is_local {
                    Ok(format!(
                        "{}/api/groups/{clean}",
                        normalize_local_base(&self.config)
                    ))
                } else {
                    Ok(format!("{ZOTERO_WEB_API_BASE_URL}/groups/{clean}"))
                }
            }
        }
    }

    fn probe_local(&self) -> ZoteroConnectionStatus {
        let base = normalize_local_base(&self.config);
        let ping_url = format!("{base}/connector/ping");
        let ping_res = self.transport.get(&self.build_req(ping_url, true));
        let ping_version = match ping_res {
            Ok(resp) if (200..300).contains(&resp.status) => resp.server_version,
            Ok(resp) => {
                return ZoteroConnectionStatus {
                    state: ZoteroConnectionState::OfflineError,
                    endpoint: base,
                    server_version: resp.server_version,
                    message: Some(format!("unexpected ping status {}", resp.status)),
                };
            }
            Err(ZoteroError::BlockedByPolicy(msg)) => {
                return ZoteroConnectionStatus {
                    state: ZoteroConnectionState::BlockedByPolicy,
                    endpoint: base,
                    server_version: None,
                    message: Some(msg),
                };
            }
            Err(ZoteroError::NotRunning(msg)) | Err(ZoteroError::Http(msg)) => {
                return ZoteroConnectionStatus {
                    state: ZoteroConnectionState::ZoteroNotRunning,
                    endpoint: base,
                    server_version: None,
                    message: Some(msg),
                };
            }
            Err(err) => {
                return ZoteroConnectionStatus {
                    state: ZoteroConnectionState::OfflineError,
                    endpoint: base,
                    server_version: None,
                    message: Some(err.to_string()),
                };
            }
        };

        let api_url = format!("{base}/api/users/0/items/top?limit=1");

        match self.transport.get(&self.build_req(api_url, true)) {
            Ok(resp) if (200..300).contains(&resp.status) => ZoteroConnectionStatus {
                state: ZoteroConnectionState::ConnectedLocal,
                endpoint: base,
                server_version: resp.server_version.or(ping_version),
                message: None,
            },
            Ok(resp) if resp.status == 403 => ZoteroConnectionStatus {
                state: ZoteroConnectionState::LocalApiDisabled,
                endpoint: base,
                server_version: resp.server_version.or(ping_version),
                message: Some(
                    "Enable \"Allow other applications on this computer to communicate with Zotero\" in Zotero Settings -> Advanced."
                        .to_owned(),
                ),
            },
            Ok(resp) => ZoteroConnectionStatus {
                state: ZoteroConnectionState::OfflineError,
                endpoint: base,
                server_version: resp.server_version.or(ping_version),
                message: Some(format!("Zotero Local API returned HTTP {}", resp.status)),
            },
            Err(err) => ZoteroConnectionStatus {
                state: ZoteroConnectionState::OfflineError,
                endpoint: base,
                server_version: ping_version,
                message: Some(err.to_string()),
            },
        }
    }

    fn probe_web(&self) -> ZoteroConnectionStatus {
        let base = ZOTERO_WEB_API_BASE_URL.to_owned();

        if self.block_external_network {
            return ZoteroConnectionStatus {
                state: ZoteroConnectionState::BlockedByPolicy,
                endpoint: base,
                server_version: None,
                message: Some("External network access is blocked by session policy.".to_owned()),
            };
        }

        let prefix = match self.library_prefix(&ZoteroLibraryScope::MyLibrary, false) {
            Ok(p) => p,
            Err(err) => {
                return ZoteroConnectionStatus {
                    state: ZoteroConnectionState::WebApiAuthFailed,
                    endpoint: base,
                    server_version: None,
                    message: Some(err.to_string()),
                };
            }
        };
        let url = format!("{prefix}/items/top?limit=1");

        match self.transport.get(&self.build_req(url, false)) {
            Ok(resp) if (200..300).contains(&resp.status) => ZoteroConnectionStatus {
                state: ZoteroConnectionState::ConnectedWebApi,
                endpoint: base,
                server_version: resp.server_version,
                message: None,
            },
            Ok(resp) if matches!(resp.status, 401 | 403) => ZoteroConnectionStatus {
                state: ZoteroConnectionState::WebApiAuthFailed,
                endpoint: base,
                server_version: resp.server_version,
                message: Some(format!(
                    "Zotero Web API rejected credentials (HTTP {})",
                    resp.status
                )),
            },
            Ok(resp) => ZoteroConnectionStatus {
                state: ZoteroConnectionState::OfflineError,
                endpoint: base,
                server_version: resp.server_version,
                message: Some(format!("Zotero Web API returned HTTP {}", resp.status)),
            },
            Err(err) => ZoteroConnectionStatus {
                state: ZoteroConnectionState::OfflineError,
                endpoint: base,
                server_version: None,
                message: Some(err.to_string()),
            },
        }
    }

    /// Probes the active Zotero backend and returns actionable connection diagnostics.
    #[must_use]
    pub fn probe_status(&self) -> ZoteroConnectionStatus {
        match self.config.mode {
            ZoteroConnectionMode::Local => self.probe_local(),
            ZoteroConnectionMode::WebApi => self.probe_web(),
            ZoteroConnectionMode::Auto => {
                let local = self.probe_local();

                if local.state == ZoteroConnectionState::ZoteroNotRunning
                    && !self.block_external_network
                    && !self.config.web_user_id.trim().is_empty()
                {
                    return self.probe_web();
                }

                local
            }
        }
    }

    fn resolve_active_backend(&self) -> bool {
        if self.config.mode == ZoteroConnectionMode::Auto {
            let local = self.probe_local();

            if local.state == ZoteroConnectionState::ZoteroNotRunning
                && !self.block_external_network
                && !self.config.web_user_id.trim().is_empty()
            {
                return false;
            }

            return true;
        }

        self.use_local_backend()
    }

    fn map_http_status(
        resp: &crate::transport::ZoteroHttpResponse,
        is_local: bool,
    ) -> Result<(), ZoteroError> {
        if (200..300).contains(&resp.status) {
            return Ok(());
        }

        if is_local && resp.status == 403 {
            return Err(ZoteroError::LocalApiDisabled);
        }

        if !is_local && matches!(resp.status, 401 | 403) {
            return Err(ZoteroError::Unauthorized(format!("HTTP {}", resp.status)));
        }

        if resp.status == 429 {
            return Err(ZoteroError::RateLimited);
        }

        Err(ZoteroError::Http(format!("HTTP {}", resp.status)))
    }

    /// Searches top-level items in the configured Zotero library/collection/group.
    pub fn search_items(
        &self,
        query: &ZoteroSearchQuery,
    ) -> Result<Vec<ZoteroItemSummary>, ZoteroError> {
        let is_local = self.resolve_active_backend();
        let prefix = self.library_prefix(&query.library, is_local)?;
        let path = if let Some(ref coll) = query.collection_key
            && !coll.trim().is_empty()
        {
            format!(
                "{prefix}/collections/{}/items/top",
                encode_query_segment(coll.trim())
            )
        } else {
            format!("{prefix}/items/top")
        };
        let limit = query.limit.clamp(1, 100);
        let qmode = if query.everything {
            "everything"
        } else {
            "titleCreatorYear"
        };
        let mut url = format!(
            "{path}?format=json&include=data,csljson&limit={limit}&start={}&qmode={qmode}",
            query.start
        );

        if !query.query.trim().is_empty() {
            url.push_str("&q=");
            url.push_str(&encode_query_value(query.query.trim()));
        }

        let resp = self.transport.get(&self.build_req(url, is_local))?;
        Self::map_http_status(&resp, is_local)?;
        parse_zotero_items_response(&resp.body)
    }

    /// Lists collections in My Library or a specific group library.
    pub fn list_collections(
        &self,
        group_id: Option<&str>,
    ) -> Result<Vec<ZoteroCollectionSummary>, ZoteroError> {
        let is_local = self.resolve_active_backend();
        let scope = group_id
            .filter(|s| !s.trim().is_empty())
            .map_or(ZoteroLibraryScope::MyLibrary, |g| {
                ZoteroLibraryScope::Group(g.to_owned())
            });
        let prefix = self.library_prefix(&scope, is_local)?;
        let url = format!("{prefix}/collections?limit=100");
        let resp = self.transport.get(&self.build_req(url, is_local))?;
        Self::map_http_status(&resp, is_local)?;
        parse_zotero_collections(&resp.body)
    }

    /// Lists group libraries accessible to the current user.
    pub fn list_groups(&self) -> Result<Vec<ZoteroGroupSummary>, ZoteroError> {
        let is_local = self.resolve_active_backend();
        let prefix = self.library_prefix(&ZoteroLibraryScope::MyLibrary, is_local)?;
        let url = format!("{prefix}/groups");
        let resp = self.transport.get(&self.build_req(url, is_local))?;
        Self::map_http_status(&resp, is_local)?;
        parse_zotero_groups(&resp.body)
    }

    /// Batch-fetches fresh CSL-JSON items by Zotero item keys (up to 50 keys per request).
    pub fn fetch_items_by_keys(
        &self,
        library: &ZoteroLibraryScope,
        keys: &[String],
    ) -> Result<BTreeMap<String, Value>, ZoteroError> {
        if keys.is_empty() {
            return Ok(BTreeMap::new());
        }

        let is_local = self.resolve_active_backend();
        let prefix = self.library_prefix(library, is_local)?;
        let mut combined = BTreeMap::new();

        for chunk in keys.chunks(ITEM_KEY_BATCH_SIZE) {
            let joined = chunk
                .iter()
                .map(|k| encode_query_segment(k.trim()))
                .collect::<Vec<_>>()
                .join(",");
            let url = format!("{prefix}/items?itemKey={joined}&format=csljson");
            let resp = self.transport.get(&self.build_req(url, is_local))?;
            Self::map_http_status(&resp, is_local)?;

            for (k, v) in parse_csljson_map(&resp.body)? {
                combined.insert(k, v);
            }
        }

        Ok(combined)
    }

    /// Fetches pre-formatted HTML bibliography entries from Zotero as a fallback when no local `.csl` is cached.
    pub fn fetch_server_formatted_bib(
        &self,
        library: &ZoteroLibraryScope,
        keys: &[String],
        style_slug: &str,
        locale: &str,
    ) -> Result<String, ZoteroError> {
        if keys.is_empty() {
            return Ok(String::new());
        }

        let is_local = self.resolve_active_backend();
        let prefix = self.library_prefix(library, is_local)?;
        let joined = keys
            .iter()
            .take(ITEM_KEY_BATCH_SIZE)
            .map(|k| encode_query_segment(k.trim()))
            .collect::<Vec<_>>()
            .join(",");
        let url = format!(
            "{prefix}/items?itemKey={joined}&format=bib&style={}&locale={}",
            encode_query_value(style_slug),
            encode_query_value(locale)
        );
        let resp = self.transport.get(&self.build_req(url, is_local))?;
        Self::map_http_status(&resp, is_local)?;

        String::from_utf8(resp.body)
            .map_err(|err| ZoteroError::Parse(format!("invalid UTF-8 bibliography HTML: {err}")))
    }

    /// Extracts an 8-character/alphanumeric Zotero item key from a Zotero item URI.
    #[must_use]
    pub fn extract_item_key_from_uri(uri: &str) -> Option<String> {
        let (_, tail) = uri.rsplit_once("/items/")?;
        let key = tail.split(['?', '#', '/']).next()?.trim();

        (!key.is_empty()
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
        .then(|| key.to_owned())
    }
}

fn encode_query_segment(raw: &str) -> String {
    raw.bytes()
        .filter(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        .map(char::from)
        .collect()
}

fn encode_query_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());

    for b in raw.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(b));
            }
            b' ' => out.push('+'),
            other => {
                let hi = HEX_CHARS[(other >> 4) as usize];
                let lo = HEX_CHARS[(other & 0x0F) as usize];
                out.push('%');
                out.push(char::from(hi));
                out.push(char::from(lo));
            }
        }
    }

    out
}

const HEX_CHARS: &[u8; 16] = b"0123456789ABCDEF";
