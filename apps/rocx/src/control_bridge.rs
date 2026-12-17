#![forbid(unsafe_code)]

//! Authenticated `127.0.0.1` TCP control server bridge and non-secret UI status formatter.

use std::fmt;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use rocx_commands::{
    ControlServer, ControlServerConfig, EditorSession, HostInbox, QueuedDocumentHost,
};
use rocx_versioning::VersionKind;
use thiserror::Error;

use crate::cli::validate_control_instance_id;
use crate::limits::MAX_HOST_DRAIN_PER_TICK;

/// Errors raised while binding or managing the `--control` TCP server bridge.
#[derive(Debug, Error)]
pub enum ControlBridgeError {
    #[error("invalid control instance id: {0}")]
    InvalidInstanceId(String),
    #[error("control server failed: {0}")]
    Server(String),
}

/// Active `127.0.0.1` loopback control server paired with its main-thread `HostInbox`.
pub struct ControlBridge {
    server: ControlServer,
    inbox: HostInbox,
    port: u16,
    instance_id: String,
    key_path: PathBuf,
    local_addr: SocketAddr,
    last_version_digest: Option<(String, u64)>,
}

pub(crate) struct VersionDigestFields<'a> {
    pub(crate) version_id: &'a str,
    pub(crate) byte_len: u64,
    pub(crate) kind: VersionKind,
    pub(crate) pinned: bool,
    pub(crate) label: Option<&'a str>,
    pub(crate) author: &'a str,
    pub(crate) created_epoch_secs: i64,
}

impl fmt::Debug for ControlBridge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ControlBridge")
            .field("local_addr", &self.local_addr)
            .field("instance_id", &self.instance_id)
            .field("key_path", &self.key_path)
            .finish_non_exhaustive()
    }
}

impl ControlBridge {
    /// Starts an authenticated loopback `ControlServer` bound strictly on `127.0.0.1:<port>`.
    pub fn start(
        profile_dir: PathBuf,
        port: u16,
        instance_id: String,
    ) -> Result<Self, ControlBridgeError> {
        validate_control_instance_id(&instance_id)
            .map_err(|err| ControlBridgeError::InvalidInstanceId(err.to_string()))?;

        let host = QueuedDocumentHost::with_default_capacity();
        let (client, inbox) = host.into_parts();
        let inbox = inbox.with_max_drain_per_tick(MAX_HOST_DRAIN_PER_TICK);

        let config = ControlServerConfig {
            bind_host: "127.0.0.1".to_owned(),
            bind_port: port,
            profile_dir,
            instance_id: instance_id.clone(),
            ..ControlServerConfig::default()
        };
        let server = ControlServer::start_with_client(config, client)
            .map_err(|err| ControlBridgeError::Server(err.to_string()))?;

        let local_addr = server.local_addr();
        let key_path = server.key_path().to_path_buf();

        Ok(Self {
            server,
            inbox,
            port: local_addr.port(),
            instance_id,
            key_path,
            local_addr,
            last_version_digest: None,
        })
    }

    #[must_use]
    pub const fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    #[must_use]
    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    #[must_use]
    pub fn key_path(&self) -> &Path {
        &self.key_path
    }

    /// Drains queued control commands onto `session` on the GPUI foreground thread.
    pub fn drain_pending(&mut self, session: &mut EditorSession) -> usize {
        self.inbox.drain_on_main_thread(session)
    }

    pub(crate) fn record_version_digest(&mut self, doc_key: String, digest: u64) {
        self.last_version_digest = Some((doc_key, digest));
    }

    pub(crate) fn check_version_store_changed(&mut self, session: &EditorSession) -> bool {
        let Some(store) = session.version_store() else {
            return self.last_version_digest.take().is_some();
        };
        let Ok(doc_key) = session.version_doc_key() else {
            return false;
        };
        let Ok(entries) = store.list_versions(&doc_key) else {
            return false;
        };
        let key_str = doc_key.as_str().to_owned();
        let digest = digest_version_metadata(
            &key_str,
            entries.iter().map(|entry| VersionDigestFields {
                version_id: entry.version_id.as_ref(),
                byte_len: entry.byte_len,
                kind: entry.kind,
                pinned: entry.pinned,
                label: entry.label.as_deref(),
                author: entry.author.as_ref(),
                created_epoch_secs: entry.created_epoch_secs,
            }),
        );
        let changed = match self.last_version_digest.as_ref() {
            Some((prev_key, prev_digest)) if prev_key == &key_str => *prev_digest != digest,
            Some(_) => true,
            None => !entries.is_empty(),
        };
        self.last_version_digest = Some((key_str, digest));
        changed
    }

    /// Returns non-secret UI badge text (never reads or exposes `control-key.<instance_id>`).
    #[must_use]
    pub fn control_badge_text(&self) -> String {
        format!("Control: {} ({})", self.local_addr, self.instance_id)
    }

    #[must_use]
    pub const fn port(&self) -> u16 {
        self.port
    }

    /// Performs an orderly shutdown, removing the `control-key.<instance_id>` secret file.
    pub fn shutdown(&mut self) {
        self.server.stop();
    }
}

pub(crate) fn digest_version_metadata<'a, I>(doc_key: &str, items: I) -> u64
where
    I: IntoIterator<Item = VersionDigestFields<'a>>,
{
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    hash = fnv_str(hash, doc_key);
    for item in items {
        hash = fnv_u8(hash, 0xff);
        hash = fnv_str(hash, item.version_id);
        hash = fnv_bytes(hash, &item.byte_len.to_le_bytes());
        hash = fnv_u8(hash, item.kind as u8);
        hash = fnv_u8(hash, u8::from(item.pinned));
        if let Some(label) = item.label {
            hash = fnv_u8(hash, 1);
            hash = fnv_str(hash, label);
        } else {
            hash = fnv_u8(hash, 0);
        }
        hash = fnv_str(hash, item.author);
        hash = fnv_bytes(hash, &item.created_epoch_secs.to_le_bytes());
    }
    hash
}

fn fnv_u8(mut hash: u64, byte: u8) -> u64 {
    hash ^= u64::from(byte);
    hash.wrapping_mul(0x0100_0000_01b3)
}

fn fnv_bytes(mut hash: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        hash = fnv_u8(hash, b);
    }
    hash
}

fn fnv_str(hash: u64, text: &str) -> u64 {
    let bytes = text.as_bytes();
    let hash = fnv_bytes(hash, &(bytes.len() as u64).to_le_bytes());
    fnv_bytes(hash, bytes)
}

/// Derives a validated control instance id from `--control-instance` or the current process PID.
pub fn resolve_control_instance_id(
    cli_instance: Option<&str>,
) -> Result<String, ControlBridgeError> {
    let raw = cli_instance
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| format!("pid-{}", std::process::id()), ToOwned::to_owned);
    validate_control_instance_id(&raw)
        .map_err(|err| ControlBridgeError::InvalidInstanceId(err.to_string()))?;
    Ok(raw)
}

#[cfg(test)]
mod tests;
