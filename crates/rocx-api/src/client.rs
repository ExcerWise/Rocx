//! Dual-mode [`DocxClient`] core lifecycle and unified command dispatch.

use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rocx_commands::sandbox::read_sandboxed_regular_file;
use rocx_commands::{
    CommandError, CommandOutcome, CommandRequest, ControlClient, EditorSession, PathSandbox,
    RemoteCanExecuteState, SessionConfig, SessionSnapshot,
};
use rocx_contracts::{CommandId, ResourceLimits};
use rocx_fonts::DiscoveryMode;
use rocx_io::{FormatId, FormatRegistry, ImportOptions, ImportResult, IoError, TemplateOpenMode};
use rocx_sandbox::{SandboxPolicy, SandboxedDocumentLoader, SandboxedImportResult};
use rocx_store::{
    OoxmlPackage, PackageKind, TemplatesConfig, apply_attached_template_on_open,
    load_or_default_normal_template, new_document_from_template,
};
use rocx_versioning::{VersionStore, VersionStoreConfig};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::backend::{DocxBackend, resolve_connect_key};
use crate::error::ApiError;
use crate::types::{ApiConfig, BackendKind, CommandInfo, CommandListEnvelope, ConnectOptions};

/// Synchronous dual-mode client driving either an in-process [`EditorSession`]
/// or a live `rocx` window over loopback TCP (`127.0.0.1`).
pub struct DocxClient {
    backend: DocxBackend,
}

impl std::fmt::Debug for DocxClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DocxClient")
            .field("backend_kind", &self.backend_kind())
            .finish_non_exhaustive()
    }
}

impl DocxClient {
    /// Creates an untitled blank document backed by an in-process [`EditorSession`].
    pub fn new_blank(config: ApiConfig) -> Result<Self, ApiError> {
        let session_cfg = build_session_config(config)?;
        let session = EditorSession::new_blank(session_cfg)?;
        Ok(Self {
            backend: DocxBackend::headless(session),
        })
    }

    /// Opens a `.docx`, `.dotx`, `.md`, `.odt`, or `.pdf` document at `path` inside `config.sandbox`.
    pub fn open(path: impl AsRef<Path>, config: ApiConfig) -> Result<Self, ApiError> {
        let template_open_mode = config.template_open_mode;
        let sandbox_policy = SandboxPolicy::for_tier(config.sandbox_tier)
            .with_skip_embedded_media(config.skip_embedded_media);
        let session_cfg = build_session_config(config)?;
        let limits = session_cfg.resource_limits;
        let (resolved, bytes) = read_sandboxed_regular_file(
            &session_cfg.sandbox,
            path.as_ref(),
            limits.max_package_bytes,
        )?;

        let registry = FormatRegistry::with_builtin_codecs();
        let ext = resolved.extension().and_then(|s| s.to_str());
        let opts = ImportOptions {
            limits,
            template_open_mode,
            source_path: Some(resolved.clone()),
            ..ImportOptions::default()
        };
        let format = registry
            .detect_format(&bytes, ext, None)
            .ok_or_else(|| CommandError::Io(IoError::UnsupportedFormat("unknown".to_owned())))?;
        let mut sandboxed = match format {
            FormatId::Custom(_) => {
                let import = registry
                    .import_bytes(&format, &bytes, &opts)
                    .map_err(CommandError::from)?;
                SandboxedImportResult {
                    import,
                    predecoded_media: Arc::new(Default::default()),
                    preprobed_media: Arc::new(Default::default()),
                    validated_embedded_fonts: Default::default(),
                }
            }
            builtin => SandboxedDocumentLoader::new()
                .import_bytes(builtin, &bytes, &opts, &sandbox_policy)
                .map_err(CommandError::from)?,
        };

        if sandboxed.import.package.package_kind().is_document() {
            let _ = apply_attached_template_on_open(
                &mut sandboxed.import.package,
                Path::new(""),
                &limits,
                false,
            )
            .map_err(|e| CommandError::Io(IoError::Store(e)))?;
        }

        let converted_dotx_to_doc =
            matches!(sandboxed.import.format, FormatId::Dotx | FormatId::Dotm)
                && sandboxed.import.package.package_kind() == PackageKind::Document;
        let bound_source = (!converted_dotx_to_doc).then_some(resolved);
        let session = EditorSession::from_sandboxed_import_with_bytes(
            sandboxed,
            bound_source,
            Some(bytes),
            session_cfg,
        )?;
        Ok(Self {
            backend: DocxBackend::headless(session),
        })
    }

    /// Creates a new untitled document from `template_path` or the default `Normal.dotx` template.
    pub fn open_from_template(
        template_path: Option<&Path>,
        config: ApiConfig,
    ) -> Result<Self, ApiError> {
        let sandbox_policy = SandboxPolicy::for_tier(config.sandbox_tier)
            .with_skip_embedded_media(config.skip_embedded_media);
        let session_cfg = build_session_config(config)?;
        let limits = session_cfg.resource_limits;
        let (doc_pkg, warnings) = match template_path {
            Some(raw_path) => load_new_document_from_template_path(
                &session_cfg.sandbox,
                raw_path,
                &limits,
                &sandbox_policy,
            )?,
            None => load_new_document_from_normal(&session_cfg.sandbox, &limits)?,
        };
        let result = ImportResult {
            package: doc_pkg,
            format: FormatId::Docx,
            warnings,
            lossy_source: false,
        };
        let session = EditorSession::from_import_result(result, None, session_cfg)?;
        Ok(Self {
            backend: DocxBackend::headless(session),
        })
    }

    /// Wraps an already parsed canonical [`OoxmlPackage`] in a headless [`DocxClient`].
    pub fn from_package(
        package: OoxmlPackage,
        source_path: Option<PathBuf>,
        config: ApiConfig,
    ) -> Result<Self, ApiError> {
        let session_cfg = build_session_config(config)?;
        let session = EditorSession::from_package(package, source_path, session_cfg)?;
        Ok(Self {
            backend: DocxBackend::headless(session),
        })
    }

    /// Connects to a live `rocx` loopback control server on `127.0.0.1` / `localhost`.
    pub fn connect(opts: ConnectOptions) -> Result<Self, ApiError> {
        if opts.port == 0 {
            return Err(ApiError::InvalidArgument(
                "control port must be non-zero".to_owned(),
            ));
        }
        let key_hex = resolve_connect_key(&opts)?;
        let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), opts.port);
        let client = ControlClient::connect_with_key(addr, &key_hex)?;
        Ok(Self::connect_with_client(addr, client))
    }

    /// Wraps an already connected and authenticated [`ControlClient`] at `addr`.
    #[must_use]
    pub fn connect_with_client(addr: SocketAddr, client: ControlClient) -> Self {
        Self {
            backend: DocxBackend::live(addr, client),
        }
    }

    /// Executes a [`CommandRequest`] against the active headless or live control backend.
    pub fn execute(&mut self, req: CommandRequest) -> Result<CommandOutcome, ApiError> {
        self.backend.execute(req)
    }

    /// Validates `command` and dispatches JSON `params` against the active backend.
    pub fn execute_json(
        &mut self,
        command: &str,
        params: Value,
    ) -> Result<CommandOutcome, ApiError> {
        let id = CommandId::new(command).map_err(CommandError::from)?;
        self.execute(CommandRequest::new(id, params))
    }

    /// Queries availability, toggle state, and localized disabled reason for `command`.
    pub fn can_execute(&mut self, command: &str) -> Result<RemoteCanExecuteState, ApiError> {
        let id = CommandId::new(command).map_err(CommandError::from)?;
        self.backend.can_execute(&id)
    }

    /// Captures a fresh [`SessionSnapshot`] from the active backend.
    pub fn snapshot(&mut self) -> Result<SessionSnapshot, ApiError> {
        self.backend.snapshot()
    }

    /// Lists registered commands sorted by ID, optionally filtered by `prefix`.
    pub fn list_commands(&mut self, prefix: Option<&str>) -> Result<Vec<CommandInfo>, ApiError> {
        let params = match prefix {
            Some(p) => json!({ "prefix": p }),
            None => json!({}),
        };
        let envelope: CommandListEnvelope = self.execute_typed("doc.listCommands", params)?;
        Ok(envelope.commands)
    }

    /// Returns whether this client operates in-process or over loopback control TCP.
    #[must_use]
    pub const fn backend_kind(&self) -> BackendKind {
        self.backend.kind()
    }

    /// Returns a reference to the underlying [`EditorSession`] in [`BackendKind::Headless`] mode,
    /// or `None` in [`BackendKind::LiveControl`] mode.
    #[must_use]
    pub fn session(&self) -> Option<&EditorSession> {
        self.backend.session()
    }

    pub(crate) fn execute_typed<T: DeserializeOwned>(
        &mut self,
        command: &str,
        params: Value,
    ) -> Result<T, ApiError> {
        let outcome = self.execute_json(command, params)?;
        Self::decode_data(command, outcome.data)
    }

    pub(crate) fn decode_data<T: DeserializeOwned>(
        context: &str,
        data: Value,
    ) -> Result<T, ApiError> {
        serde_json::from_value(data).map_err(|err| {
            ApiError::Command(CommandError::InternalError(format!(
                "unexpected `{context}` response payload: {err}"
            )))
        })
    }
}

fn build_session_config(config: ApiConfig) -> Result<SessionConfig, ApiError> {
    let version_store = resolve_api_version_store(&config)?;
    let mut session_cfg = SessionConfig {
        discovery_mode: if config.bundled_fonts_only {
            DiscoveryMode::BundledOnly
        } else {
            DiscoveryMode::BundledAndSystem
        },
        locale: config.locale,
        allow_autorecover: config.allow_autorecover,
        resource_limits: config.resource_limits,
        sandbox: config.sandbox,
        version_store,
        ..SessionConfig::default()
    };
    if let Some(author) = config.author {
        session_cfg.author = author;
    }
    Ok(session_cfg)
}

fn resolve_api_version_store(config: &ApiConfig) -> Result<Option<Arc<VersionStore>>, ApiError> {
    if let Some(store) = &config.version_store {
        return Ok(Some(Arc::clone(store)));
    }
    let Some(profile_dir) = config.version_profile_dir.as_deref() else {
        return Ok(None);
    };

    match std::fs::symlink_metadata(profile_dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(ApiError::Command(CommandError::SandboxViolation(format!(
                    "version profile directory `{}` must be a non-symlink directory",
                    profile_dir.display()
                ))));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(ApiError::Io(err)),
    }

    let versions_dir = profile_dir.join("versions");
    let _ = config
        .sandbox
        .resolve_write_path(&versions_dir.join(".sandbox-probe"))?;

    let store_cfg = VersionStoreConfig {
        versions_root: versions_dir,
        resource_limits: config.resource_limits,
        ..VersionStoreConfig::default()
    };
    let store = VersionStore::new(store_cfg).map_err(CommandError::from)?;
    Ok(Some(Arc::new(store)))
}

fn load_new_document_from_template_path(
    sandbox: &PathSandbox,
    raw_path: &Path,
    limits: &ResourceLimits,
    policy: &SandboxPolicy,
) -> Result<(OoxmlPackage, Vec<rocx_contracts::ImportWarning>), ApiError> {
    let (resolved, bytes) =
        read_sandboxed_regular_file(sandbox, raw_path, limits.max_package_bytes)?;
    let sandboxed = SandboxedDocumentLoader::new()
        .import_bytes(
            FormatId::Dotx,
            &bytes,
            &ImportOptions {
                limits: *limits,
                source_path: Some(resolved.clone()),
                template_open_mode: TemplateOpenMode::EditTemplate,
                ..ImportOptions::default()
            },
            policy,
        )
        .map_err(CommandError::from)?;
    let doc_pkg = new_document_from_template(&sandboxed.import.package, Some(&resolved), false)
        .map_err(|e| CommandError::Io(IoError::Store(e)))?;
    Ok((doc_pkg, sandboxed.import.warnings))
}

fn load_new_document_from_normal(
    sandbox: &PathSandbox,
    limits: &ResourceLimits,
) -> Result<(OoxmlPackage, Vec<rocx_contracts::ImportWarning>), ApiError> {
    let mut cfg = TemplatesConfig::default();
    if sandbox.is_confined() {
        cfg.templates_dir = cfg
            .templates_dir
            .take()
            .and_then(|dir| sandbox.resolve_read_dir(&dir).ok())
            .map(strip_verbatim_disk_prefix);
    }
    if let Some(dir) = &cfg.templates_dir {
        let candidate = dir.join(&cfg.normal_template_filename);
        if std::fs::symlink_metadata(&candidate).is_ok() {
            let _ = sandbox.resolve_read_path(&candidate)?;
        }
    }
    let (tpl_pkg, warnings) = load_or_default_normal_template(&cfg, limits)
        .map_err(|e| CommandError::Io(IoError::Store(e)))?;
    let doc_pkg = new_document_from_template(&tpl_pkg, None, true)
        .map_err(|e| CommandError::Io(IoError::Store(e)))?;
    Ok((doc_pkg, warnings))
}

fn strip_verbatim_disk_prefix(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if let Some(Component::Prefix(prefix)) = path.components().next()
            && matches!(prefix.kind(), Prefix::VerbatimDisk(_))
            && let Some(s) = path.to_str()
            && s.len() < 248
            && let Some(rest) = s.strip_prefix(r"\\?\")
        {
            return PathBuf::from(rest);
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::Duration;

    use rocx_commands::{
        CommandError, CommandRequest, ControlClient, ControlServer, ControlServerConfig,
        EditorSession, HostInbox, PathSandbox, QueuedDocumentHost, SessionConfig,
    };
    use rocx_contracts::{CommandId, ControlErrorCode};
    use rocx_io::TemplateOpenMode;
    use rocx_store::{OoxmlPackage, PackageKind, embedded_default_normal_dotx};
    use serde_json::json;

    use crate::{ApiConfig, ApiError, BackendKind, ConnectOptions, DocxClient};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rust_docx_api_client_{prefix}_{}_{}",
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
    fn headless_and_live_client_dispatch_unify_can_execute_and_snapshot() {
        let temp = TempDirGuard::new("dispatch");
        let allowed_dir = temp.path().join("allowed");
        let outside_dir = temp.path().join("outside");
        let profile_dir = temp.path().join("profile");
        std::fs::create_dir_all(&allowed_dir).expect("create allowed");
        std::fs::create_dir_all(&outside_dir).expect("create outside");
        std::fs::create_dir_all(&profile_dir).expect("create profile");

        let mut headless = DocxClient::new_blank(ApiConfig::default()).expect("new blank");
        assert_eq!(headless.backend_kind(), BackendKind::Headless);
        assert!(headless.session().is_some());

        let can_bold = headless.can_execute("text.bold").expect("can_execute bold");
        assert!(can_bold.enabled);
        assert!(!can_bold.active);

        let can_unknown = headless
            .can_execute("doc.doesNotExist")
            .expect("can_execute unknown");
        assert!(!can_unknown.enabled);
        assert_eq!(
            can_unknown.reason_key.as_deref(),
            Some("disabledReason.notWired")
        );

        let outcome = headless
            .execute_json("edit.insertText", json!({ "text": "Hello API" }))
            .expect("insert text");
        assert!(outcome.changed);
        assert_eq!(outcome.snapshot.word_count, 2);

        let snap = headless.snapshot().expect("headless snapshot");
        assert_eq!(snap.word_count, 2);

        let doc_cmds = headless
            .list_commands(Some("doc."))
            .expect("list doc commands");
        assert!(doc_cmds.iter().any(|c| c.id == "doc.getText"));
        assert!(doc_cmds.iter().any(|c| c.id == "doc.listCommands"));
        assert!(doc_cmds.windows(2).all(|w| w[0].id < w[1].id));

        verify_sandbox_open_and_templates(&allowed_dir, &outside_dir);
        verify_live_control_parity(
            &profile_dir,
            &can_bold,
            &can_unknown,
            snap.word_count,
            &doc_cmds,
        );
    }

    fn verify_sandbox_open_and_templates(allowed_dir: &Path, outside_dir: &Path) {
        let doc_bytes = OoxmlPackage::new_blank().to_bytes().expect("blank bytes");
        let allowed_doc = allowed_dir.join("sample.docx");
        let outside_doc = outside_dir.join("secret.docx");
        std::fs::write(&allowed_doc, &doc_bytes).expect("write allowed doc");
        std::fs::write(&outside_doc, &doc_bytes).expect("write outside doc");

        let sandbox_cfg = ApiConfig {
            sandbox: PathSandbox::confined(
                vec![allowed_dir.to_path_buf()],
                vec![allowed_dir.to_path_buf()],
            ),
            ..ApiConfig::default()
        };
        let denied = DocxClient::open(&outside_doc, sandbox_cfg.clone())
            .expect_err("outside path must fail sandbox");
        assert!(matches!(
            denied,
            ApiError::Command(CommandError::SandboxViolation(_))
        ));
        assert_eq!(denied.error_code(), ControlErrorCode::Rejected);

        let opened = DocxClient::open(&allowed_doc, sandbox_cfg.clone()).expect("open allowed");
        assert!(opened.session().is_some());
        assert_eq!(
            opened
                .session()
                .expect("headless session")
                .lifecycle()
                .source_path
                .as_deref(),
            Some(
                std::fs::canonicalize(&allowed_doc)
                    .expect("canon")
                    .as_path()
            )
        );

        let tpl_path = allowed_dir.join("corp.dotx");
        std::fs::write(
            &tpl_path,
            embedded_default_normal_dotx()
                .to_bytes()
                .expect("dotx bytes"),
        )
        .expect("write dotx");

        let from_dotx_open = DocxClient::open(
            &tpl_path,
            ApiConfig {
                template_open_mode: TemplateOpenMode::OpenAsNewDocument,
                ..sandbox_cfg.clone()
            },
        )
        .expect("open dotx as new doc");
        assert!(
            from_dotx_open
                .session()
                .expect("session")
                .requires_save_as()
        );
        assert_eq!(
            from_dotx_open
                .session()
                .expect("session")
                .package()
                .package_kind(),
            PackageKind::Document
        );

        let from_tpl =
            DocxClient::open_from_template(Some(&tpl_path), sandbox_cfg).expect("from template");
        assert!(from_tpl.session().expect("session").requires_save_as());

        let from_pkg =
            DocxClient::from_package(OoxmlPackage::new_blank(), None, ApiConfig::default())
                .expect("from_package");
        assert_eq!(from_pkg.backend_kind(), BackendKind::Headless);
    }

    fn verify_live_control_parity(
        profile_dir: &Path,
        can_bold: &rocx_commands::RemoteCanExecuteState,
        can_unknown: &rocx_commands::RemoteCanExecuteState,
        expected_words: usize,
        doc_cmds: &[crate::CommandInfo],
    ) {
        let (host_client, inbox) = QueuedDocumentHost::pair(16);
        let (running, pump) = spawn_pump(inbox);
        let mut server = ControlServer::start_with_client(
            ControlServerConfig {
                bind_host: "127.0.0.1".to_owned(),
                bind_port: 0,
                profile_dir: profile_dir.to_path_buf(),
                instance_id: "main".to_owned(),
                ..ControlServerConfig::default()
            },
            host_client,
        )
        .expect("start control server");
        let addr = server.local_addr();

        let mut live = DocxClient::connect(ConnectOptions {
            host: "127.0.0.1".to_owned(),
            port: addr.port(),
            profile_dir: Some(profile_dir.to_path_buf()),
            instance_id: Some("main".to_owned()),
            key_hex: None,
        })
        .expect("connect live");
        assert_eq!(live.backend_kind(), BackendKind::LiveControl { addr });
        assert!(live.session().is_none());

        assert_eq!(
            &live.can_execute("text.bold").expect("live can_execute"),
            can_bold
        );
        assert_eq!(
            &live
                .can_execute("doc.doesNotExist")
                .expect("live unknown can_execute"),
            can_unknown
        );

        let live_out = live
            .execute(CommandRequest::new(
                CommandId::new("edit.insertText").expect("cmd id"),
                json!({ "text": "Hello API" }),
            ))
            .expect("live execute");
        assert!(live_out.changed);
        assert_eq!(live_out.snapshot.word_count, expected_words);
        assert_eq!(
            live.snapshot().expect("live snapshot").word_count,
            expected_words
        );
        assert_eq!(
            live.list_commands(Some("doc.")).expect("live cmds"),
            doc_cmds
        );

        let raw_client =
            ControlClient::connect_from_profile(addr, profile_dir, "main").expect("raw client");
        let mut injected = DocxClient::connect_with_client(addr, raw_client);
        assert_eq!(injected.backend_kind(), BackendKind::LiveControl { addr });
        assert_eq!(
            injected.snapshot().expect("injected snapshot").word_count,
            expected_words
        );

        drop(live);
        drop(injected);
        running.store(false, Ordering::Release);
        server.stop();
        pump.join().expect("join pump");
    }

    #[test]
    fn open_modes_version_profile_dir_and_selection_info_contract() {
        use crate::SelectionInfo;

        let temp = TempDirGuard::new("modes");
        let work_dir = temp.path().join("work");
        let outside_dir = temp.path().join("outside");
        std::fs::create_dir_all(&work_dir).expect("create work dir");
        std::fs::create_dir_all(&outside_dir).expect("create outside dir");

        let mut client =
            DocxClient::open_from_template(None, ApiConfig::default()).expect("default normal");
        assert!(format!("{client:?}").contains("Headless"));
        client
            .execute_json("edit.insertText", json!({ "text": "Selection test" }))
            .expect("insert");
        let set_out = client
            .execute_json(
                "doc.setSelection",
                json!({ "paragraphIndex": 0, "anchorOffset": 0, "focusOffset": 9 }),
            )
            .expect("setSelection");
        let set_sel: SelectionInfo =
            serde_json::from_value(set_out.data).expect("SelectionInfo from doc.setSelection");
        assert!(!set_sel.is_collapsed);
        assert_eq!(set_sel.anchor_paragraph_index, Some(0));
        assert_eq!(set_sel.anchor_offset, 0);
        assert_eq!(set_sel.focus_offset, 9);
        assert_eq!(set_sel.selected_text, "");
        assert!(!set_sel.text_truncated);

        let get_out = client
            .execute_json("doc.getSelection", json!({}))
            .expect("getSelection");
        let get_sel: SelectionInfo =
            serde_json::from_value(get_out.data).expect("SelectionInfo from doc.getSelection");
        assert_eq!(get_sel.selected_text, "Selection");
        assert_eq!(get_sel.part_id.as_str(), "word/document.xml");

        verify_edit_template_lossy_and_size_limit(&work_dir);
        verify_version_profile_dir_gating(&work_dir, &outside_dir);

        let zero_port = DocxClient::connect(ConnectOptions {
            port: 0,
            key_hex: Some("0123456789abcdef".repeat(4)),
            ..ConnectOptions::default()
        })
        .expect_err("port 0 must fail");
        assert!(matches!(zero_port, ApiError::InvalidArgument(_)));

        let zero_port_no_disk = DocxClient::connect(ConnectOptions {
            port: 0,
            profile_dir: Some(outside_dir.join("missing_profile")),
            ..ConnectOptions::default()
        })
        .expect_err("port 0 must fail fast before inspecting profile_dir");
        assert!(matches!(zero_port_no_disk, ApiError::InvalidArgument(_)));
    }

    fn verify_edit_template_lossy_and_size_limit(work_dir: &Path) {
        use rocx_contracts::ResourceLimits;

        let tpl_path = work_dir.join("edit.dotx");
        std::fs::write(
            &tpl_path,
            embedded_default_normal_dotx()
                .to_bytes()
                .expect("dotx bytes"),
        )
        .expect("write dotx");
        let edit_tpl = DocxClient::open(
            &tpl_path,
            ApiConfig {
                template_open_mode: TemplateOpenMode::EditTemplate,
                ..ApiConfig::default()
            },
        )
        .expect("edit template");
        assert!(!edit_tpl.session().expect("session").requires_save_as());
        assert_eq!(
            edit_tpl
                .session()
                .expect("session")
                .package()
                .package_kind(),
            PackageKind::Template
        );

        let md_path = work_dir.join("notes.md");
        std::fs::write(&md_path, b"# Heading\n\nBody paragraph\n").expect("write md");
        let mut md_client = DocxClient::open(&md_path, ApiConfig::default()).expect("open md");
        assert!(!md_client.session().expect("session").requires_save_as());
        assert!(
            !md_client
                .session()
                .expect("session")
                .lifecycle()
                .lossy_source
        );
        assert_eq!(
            md_client
                .session()
                .expect("session")
                .lifecycle()
                .opened_format,
            rocx_io::FormatId::Markdown
        );
        assert_eq!(
            md_client
                .session()
                .expect("session")
                .lifecycle()
                .source_path
                .as_deref(),
            Some(md_path.as_path())
        );
        md_client.insert_text("Updated ").expect("edit md");
        let saved_md = md_client.save().expect("direct save md");
        assert_eq!(saved_md, md_path);

        verify_odt_native_open_save_and_export(work_dir);

        let pdf_path = work_dir.join("lossy.pdf");
        md_client
            .export_file(&pdf_path, Some(crate::ConvertFormat::Pdf))
            .expect("export pdf");
        let pdf_client = DocxClient::open(&pdf_path, ApiConfig::default()).expect("open pdf");
        assert!(pdf_client.session().expect("session").requires_save_as());
        assert!(
            pdf_client
                .session()
                .expect("session")
                .lifecycle()
                .lossy_source
        );

        let tiny_limits = ResourceLimits {
            max_package_bytes: 4,
            ..ResourceLimits::DEFAULT
        };
        let too_big = DocxClient::open(
            &md_path,
            ApiConfig {
                resource_limits: tiny_limits,
                ..ApiConfig::default()
            },
        )
        .expect_err("oversized file must be rejected");
        assert!(matches!(
            too_big,
            ApiError::Command(CommandError::Engine(
                rocx_contracts::EngineError::ResourceLimitExceeded(_)
            ))
        ));
    }

    fn verify_odt_native_open_save_and_export(work_dir: &Path) {
        let odt_path = work_dir.join("notes.odt");
        let mut seed = DocxClient::new_blank(ApiConfig::default()).expect("blank");
        seed.insert_text("Seed ODT paragraph").expect("insert");
        let exp = seed
            .export_file(&odt_path, Some(crate::ConvertFormat::Odt))
            .expect("export odt");
        assert!(exp.bytes > 0);
        assert!(
            seed.session()
                .expect("session")
                .lifecycle()
                .source_path
                .is_none()
        );

        let mut odt_client = DocxClient::open(&odt_path, ApiConfig::default()).expect("open odt");
        assert!(!odt_client.session().expect("session").requires_save_as());
        assert!(
            !odt_client
                .session()
                .expect("session")
                .lifecycle()
                .lossy_source
        );
        assert_eq!(
            odt_client
                .session()
                .expect("session")
                .lifecycle()
                .opened_format,
            rocx_io::FormatId::Odt
        );
        assert_eq!(
            odt_client
                .session()
                .expect("session")
                .lifecycle()
                .source_path
                .as_deref(),
            Some(odt_path.as_path())
        );

        odt_client.insert_text("Updated ").expect("edit odt");
        let saved_odt = odt_client.save().expect("direct save odt");
        assert_eq!(saved_odt, odt_path);

        let second_odt = work_dir.join("copy.odt");
        let saved_copy = odt_client.save_as(&second_odt).expect("save_as copy.odt");
        assert_eq!(saved_copy, second_odt);

        let exported_odt = work_dir.join("non_destructive.odt");
        let exp_rep = odt_client
            .export_file(&exported_odt, Some(crate::ConvertFormat::Odt))
            .expect("export_file odt");
        assert!(exp_rep.bytes > 0);
        assert_eq!(
            odt_client
                .session()
                .expect("session")
                .lifecycle()
                .source_path
                .as_deref(),
            Some(second_odt.as_path())
        );

        let out_docx = work_dir.join("keep_standard_from_odt.docx");
        let saved_docx = odt_client.save_as(&out_docx).expect("save_as out.docx");
        assert_eq!(saved_docx, out_docx);
        let docx_bytes = std::fs::read(&out_docx).expect("read out.docx");
        let zip =
            rocx_store::read_zip_bounded(&docx_bytes, &rocx_contracts::ResourceLimits::DEFAULT)
                .expect("read zip");
        for odf_entry in [
            "mimetype",
            "content.xml",
            "styles.xml",
            "meta.xml",
            "settings.xml",
            "META-INF/manifest.xml",
        ] {
            assert!(
                zip.get(odf_entry).is_none(),
                "Keep-Standard .docx must not contain ODF entry `{odf_entry}`"
            );
        }
    }

    fn verify_version_profile_dir_gating(work_dir: &Path, outside_dir: &Path) {
        let valid_profile = work_dir.join("prof");
        std::fs::create_dir_all(&valid_profile).expect("create prof");
        let versioned = DocxClient::new_blank(ApiConfig {
            sandbox: PathSandbox::confined(
                vec![work_dir.to_path_buf()],
                vec![work_dir.to_path_buf()],
            ),
            version_profile_dir: Some(valid_profile),
            ..ApiConfig::default()
        })
        .expect("confined valid version_profile_dir succeeds");
        assert!(
            versioned
                .session()
                .expect("session")
                .version_store()
                .is_some()
        );

        let outside_prof_err = DocxClient::new_blank(ApiConfig {
            sandbox: PathSandbox::confined(
                vec![work_dir.to_path_buf()],
                vec![work_dir.to_path_buf()],
            ),
            version_profile_dir: Some(outside_dir.to_path_buf()),
            ..ApiConfig::default()
        })
        .expect_err("out-of-sandbox version_profile_dir must fail");
        assert!(matches!(
            outside_prof_err,
            ApiError::Command(CommandError::SandboxViolation(_))
        ));

        let junc_prof = work_dir.join("junc_prof");
        #[cfg(windows)]
        let link_ok = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junc_prof.to_string_lossy(),
                &outside_dir.to_string_lossy(),
            ])
            .output()
            .is_ok_and(|out| out.status.success());
        #[cfg(unix)]
        let link_ok = std::os::unix::fs::symlink(outside_dir, &junc_prof).is_ok();
        assert!(link_ok, "junction/symlink setup");
        let sym_prof_err = DocxClient::new_blank(ApiConfig {
            version_profile_dir: Some(junc_prof),
            ..ApiConfig::default()
        })
        .expect_err("symlinked version_profile_dir must fail");
        assert!(matches!(
            sym_prof_err,
            ApiError::Command(CommandError::SandboxViolation(_))
        ));
    }
}
