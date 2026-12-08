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
mod tests {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::Duration;

    use rocx_commands::{
        ControlServer, ControlServerConfig, EditorSession, HostInbox, QueuedDocumentHost,
        SessionConfig,
    };
    use rocx_control_key::{ControlKeyError, ControlKeyGuard};

    use super::{default_profile_dir, default_profile_dir_with_env, resolve_connect_key};
    use crate::{ApiError, BackendKind, ConnectOptions, DocxClient};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rust_docx_api_backend_{prefix}_{}_{}",
                std::process::id(),
                seq
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn spawn_pump(mut inbox: HostInbox) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
        let running = Arc::new(AtomicBool::new(true));
        let flag = Arc::clone(&running);
        let handle = std::thread::spawn(move || {
            let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
            while flag.load(Ordering::Acquire) {
                if inbox.drain_on_main_thread(&mut session) == 0 {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        });
        (running, handle)
    }

    #[test]
    fn connect_key_resolution_enforces_loopback_and_fail_closed_discovery() {
        let temp = TempDirGuard::new("discovery");
        let profile_dir = temp.path().join("profile");
        let outside_dir = temp.path().join("outside");
        std::fs::create_dir_all(&profile_dir).expect("create profile dir");
        std::fs::create_dir_all(&outside_dir).expect("create outside dir");

        // Rejects non-127.0.0.1 / non-localhost hosts before touching key files.
        for bad_host in ["0.0.0.0", "::1", "127.0.0.2", "192.168.1.10", ""] {
            let err = resolve_connect_key(&ConnectOptions {
                host: bad_host.to_owned(),
                port: 7981,
                key_hex: Some("a".repeat(64)),
                ..ConnectOptions::default()
            })
            .expect_err("non-loopback host must be rejected");
            assert!(matches!(
                err,
                ApiError::ControlKey(ControlKeyError::DisallowedHost(_))
            ));
        }

        // Allows 127.0.0.1 and localhost with explicit 64-hex key, rejects malformed explicit keys.
        let valid_hex = "0123456789abcdef".repeat(4);
        for host in ["127.0.0.1", "localhost"] {
            let key = resolve_connect_key(&ConnectOptions {
                host: host.to_owned(),
                port: 7981,
                key_hex: Some(valid_hex.clone()),
                ..ConnectOptions::default()
            })
            .expect("explicit valid hex key must succeed");
            assert_eq!(key, valid_hex);
        }
        for bad_hex in ["short", &"A".repeat(64), &"z".repeat(64)] {
            let err = resolve_connect_key(&ConnectOptions {
                port: 7981,
                key_hex: Some(bad_hex.to_owned()),
                ..ConnectOptions::default()
            })
            .expect_err("malformed explicit key_hex must fail");
            assert!(matches!(err, ApiError::InvalidArgument(_)));
        }

        // 0 keys in profile_dir -> NoControlInstance.
        let empty_err = resolve_connect_key(&ConnectOptions {
            port: 7981,
            profile_dir: Some(profile_dir.clone()),
            ..ConnectOptions::default()
        })
        .expect_err("0 keys must fail closed");
        assert!(matches!(
            empty_err,
            ApiError::NoControlInstance { profile_dir: ref dir } if dir == &profile_dir
        ));

        // Symlinked/junctioned key entry rejected when requested via explicit instance_id.
        let junc_link = profile_dir.join("control-key.sym_inst");
        #[cfg(windows)]
        let link_ok = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junc_link.to_string_lossy(),
                &outside_dir.to_string_lossy(),
            ])
            .output()
            .is_ok_and(|out| out.status.success());
        #[cfg(unix)]
        let link_ok = std::os::unix::fs::symlink(&outside_dir, &junc_link).is_ok();
        assert!(link_ok, "symlink/junction setup must succeed");

        let sym_err = resolve_connect_key(&ConnectOptions {
            port: 7981,
            profile_dir: Some(profile_dir.clone()),
            instance_id: Some("sym_inst".to_owned()),
            ..ConnectOptions::default()
        })
        .expect_err("explicit symlinked instance_id must fail");
        assert!(matches!(
            sym_err,
            ApiError::ControlKey(ControlKeyError::Io(_))
        ));

        // 2 valid keys -> AmbiguousControlInstance with sorted instance IDs.
        let guard_zeta = ControlKeyGuard::create(&profile_dir, "zeta-2").expect("create zeta");
        let guard_alpha = ControlKeyGuard::create(&profile_dir, "alpha-1").expect("create alpha");
        let ambig_err = resolve_connect_key(&ConnectOptions {
            port: 7981,
            profile_dir: Some(profile_dir.clone()),
            ..ConnectOptions::default()
        })
        .expect_err("2 keys must fail with AmbiguousControlInstance");
        assert!(matches!(
            ambig_err,
            ApiError::AmbiguousControlInstance {
                profile_dir: ref dir,
                ref instances,
            } if dir == &profile_dir && instances == &vec!["alpha-1".to_owned(), "zeta-2".to_owned()]
        ));

        // Dropping alpha leaves 1 valid key -> resolves cleanly.
        drop(guard_alpha);
        let single = resolve_connect_key(&ConnectOptions {
            port: 7981,
            profile_dir: Some(profile_dir.clone()),
            ..ConnectOptions::default()
        })
        .expect("single valid key must resolve");
        assert_eq!(single, guard_zeta.key_hex());
        drop(guard_zeta);

        // Live ControlServer auto-discovery + authentication via DocxClient::connect.
        let (host_client, inbox) = QueuedDocumentHost::pair(16);
        let (running, pump) = spawn_pump(inbox);
        let mut server = ControlServer::start_with_client(
            ControlServerConfig {
                bind_host: "127.0.0.1".to_owned(),
                bind_port: 0,
                profile_dir: profile_dir.clone(),
                instance_id: "live-win".to_owned(),
                ..ControlServerConfig::default()
            },
            host_client,
        )
        .expect("start control server");

        let mut client = DocxClient::connect(ConnectOptions {
            host: "localhost".to_owned(),
            port: server.local_addr().port(),
            profile_dir: Some(profile_dir),
            instance_id: None,
            key_hex: None,
        })
        .expect("auto-discover and authenticate over live ControlServer");

        assert_eq!(
            client.backend_kind(),
            BackendKind::LiveControl {
                addr: server.local_addr()
            }
        );
        let snap = client.snapshot().expect("live snapshot");
        assert_eq!(snap.word_count, 0);

        drop(client);
        running.store(false, Ordering::Release);
        server.stop();
        pump.join().expect("join pump");

        // Default profile dir resolves cleanly on host OS.
        let default_dir = default_profile_dir().expect("default profile dir");
        assert!(default_dir.ends_with("Rocx"));
    }

    #[test]
    fn default_profile_dir_with_env_follows_desktop_precedence() {
        assert!(default_profile_dir_with_env(|_| None).is_err());
        assert!(default_profile_dir_with_env(|_| Some(OsString::new())).is_err());

        #[cfg(target_os = "windows")]
        {
            let from_appdata = default_profile_dir_with_env(|k| match k {
                "APPDATA" => Some(OsString::from(r"C:\Users\alice\AppData\Roaming")),
                "USERPROFILE" => Some(OsString::from(r"C:\Users\ignored")),
                _ => None,
            })
            .expect("APPDATA resolves");
            assert_eq!(
                from_appdata,
                PathBuf::from(r"C:\Users\alice\AppData\Roaming\Rocx")
            );

            let from_userprofile = default_profile_dir_with_env(|k| match k {
                "APPDATA" => Some(OsString::new()),
                "USERPROFILE" => Some(OsString::from(r"C:\Users\alice")),
                _ => None,
            })
            .expect("USERPROFILE fallback resolves");
            assert_eq!(
                from_userprofile,
                PathBuf::from(r"C:\Users\alice\AppData\Roaming\Rocx")
            );
        }

        #[cfg(target_os = "macos")]
        {
            let mac = default_profile_dir_with_env(|k| {
                (k == "HOME").then(|| OsString::from("/Users/alice"))
            })
            .expect("HOME resolves");
            assert_eq!(
                mac,
                PathBuf::from("/Users/alice/Library/Application Support/Rocx")
            );
        }

        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            let xdg = default_profile_dir_with_env(|k| match k {
                "XDG_DATA_HOME" => Some(OsString::from("/home/alice/.xdg-data")),
                "HOME" => Some(OsString::from("/home/ignored")),
                _ => None,
            })
            .expect("XDG_DATA_HOME resolves");
            assert_eq!(xdg, PathBuf::from("/home/alice/.xdg-data/Rocx"));

            let home_fallback = default_profile_dir_with_env(|k| match k {
                "XDG_DATA_HOME" => Some(OsString::new()),
                "HOME" => Some(OsString::from("/home/alice")),
                _ => None,
            })
            .expect("HOME fallback resolves");
            assert_eq!(
                home_fallback,
                PathBuf::from("/home/alice/.local/share/Rocx")
            );
        }
    }
}
