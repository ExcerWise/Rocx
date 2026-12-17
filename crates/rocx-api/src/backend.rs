//! Dual-mode backend abstraction and fail-closed loopback control discovery.

use std::ffi::OsString;
use std::net::SocketAddr;
use std::path::PathBuf;

use rocx_commands::{
    CommandOutcome, CommandRequest, ControlClient, DocumentHost, EditorSession,
    HeadlessDocumentHost, RemoteCanExecuteState, SessionSnapshot,
};
use rocx_contracts::CommandId;
use rocx_control_key::{list_control_instances, read_control_key, validate_control_target};

use crate::error::ApiError;
use crate::types::{BackendKind, ConnectOptions};

const CONTROL_KEY_HEX_LEN: usize = 64;

pub(crate) enum DocxBackend {
    Headless(Box<HeadlessDocumentHost>),
    LiveControl {
        client: Box<ControlClient>,
        addr: SocketAddr,
    },
}

impl DocxBackend {
    pub(crate) fn headless(session: EditorSession) -> Self {
        Self::Headless(Box::new(HeadlessDocumentHost::new(session)))
    }

    pub(crate) fn live(addr: SocketAddr, client: ControlClient) -> Self {
        Self::LiveControl {
            client: Box::new(client),
            addr,
        }
    }

    pub(crate) const fn kind(&self) -> BackendKind {
        match self {
            Self::Headless(_) => BackendKind::Headless,
            Self::LiveControl { addr, .. } => BackendKind::LiveControl { addr: *addr },
        }
    }

    pub(crate) fn session(&self) -> Option<&EditorSession> {
        match self {
            Self::Headless(host) => Some(host.session()),
            Self::LiveControl { .. } => None,
        }
    }

    pub(crate) fn execute(&mut self, req: CommandRequest) -> Result<CommandOutcome, ApiError> {
        match self {
            Self::Headless(host) => Ok(host.execute(req)?),
            Self::LiveControl { client, .. } => Ok(client.execute(req)?),
        }
    }

    pub(crate) fn can_execute(
        &mut self,
        command: &CommandId,
    ) -> Result<RemoteCanExecuteState, ApiError> {
        match self {
            Self::Headless(host) => {
                let state = host.can_execute(command)?;
                Ok(RemoteCanExecuteState {
                    enabled: state.enabled,
                    active: state.active,
                    reason_key: state.reason_key.map(str::to_owned),
                    reason: state.reason,
                })
            }
            Self::LiveControl { client, .. } => Ok(client.can_execute(command)?),
        }
    }

    pub(crate) fn snapshot(&mut self) -> Result<SessionSnapshot, ApiError> {
        match self {
            Self::Headless(host) => Ok(host.snapshot()),
            Self::LiveControl { client, .. } => Ok(client.snapshot()?),
        }
    }
}

/// Resolves the platform-standard per-user `Rocx` profile directory.
///
/// Matches the desktop application (`%APPDATA%\Rocx` on Windows,
/// `~/Library/Application Support/Rocx` on macOS, and
/// `$XDG_DATA_HOME/Rocx` / `~/.local/share/Rocx` on other Unix platforms).
pub fn default_profile_dir() -> Result<PathBuf, ApiError> {
    default_profile_dir_with_env(|key| std::env::var_os(key))
}

fn default_profile_dir_with_env<F>(mut read_env: F) -> Result<PathBuf, ApiError>
where
    F: FnMut(&str) -> Option<OsString>,
{
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = read_env("APPDATA").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(appdata).join("Rocx"));
        }
        if let Some(home) = read_env("USERPROFILE").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(home)
                .join("AppData")
                .join("Roaming")
                .join("Rocx"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = read_env("HOME").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("Rocx"));
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Some(xdg) = read_env("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(xdg).join("Rocx"));
        }
        if let Some(home) = read_env("HOME").filter(|v| !v.is_empty()) {
            return Ok(PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("Rocx"));
        }
    }
    Err(ApiError::InvalidArgument(
        "unable to resolve default Rocx profile directory from environment".to_owned(),
    ))
}

/// Validates loopback host policy and resolves the 64-character hex key for [`ConnectOptions`].
///
/// When `opts.key_hex` is absent and `opts.instance_id` is omitted, discovery succeeds only if
/// exactly one non-symlink `control-key.<instance_id>` file exists in the resolved profile
/// directory; `0` instances fail with [`ApiError::NoControlInstance`] and `>= 2` instances fail
/// with [`ApiError::AmbiguousControlInstance`].
pub fn resolve_connect_key(opts: &ConnectOptions) -> Result<String, ApiError> {
    validate_control_target(&opts.host)?;
    if let Some(raw_key) = opts.key_hex.as_deref() {
        return validate_explicit_hex_key(raw_key);
    }

    let profile_dir = match &opts.profile_dir {
        Some(dir) => dir.clone(),
        None => default_profile_dir()?,
    };
    if let Some(instance_id) = opts.instance_id.as_deref() {
        return Ok(read_control_key(&profile_dir, instance_id)?);
    }

    let instances = list_control_instances(&profile_dir)?;
    match instances.as_slice() {
        [] => Err(ApiError::NoControlInstance { profile_dir }),
        [single] => Ok(read_control_key(&profile_dir, single)?),
        _ => Err(ApiError::AmbiguousControlInstance {
            profile_dir,
            instances,
        }),
    }
}

fn validate_explicit_hex_key(raw: &str) -> Result<String, ApiError> {
    let valid = raw.len() == CONTROL_KEY_HEX_LEN
        && raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !valid {
        return Err(ApiError::InvalidArgument(
            "control key_hex must contain 64 lowercase hexadecimal digits".to_owned(),
        ));
    }
    Ok(raw.to_owned())
}

#[cfg(test)]
mod tests;
