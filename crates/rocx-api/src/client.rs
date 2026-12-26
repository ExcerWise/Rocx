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
use rocx_contracts::{CommandId, ResourceLimits, SecretCredential, ZoteroConfig};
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
        let (session_cfg, zotero) = build_session_config(config)?;
        let mut session = EditorSession::new_blank(session_cfg)?;
        apply_zotero_session_config(&mut session, zotero);
        Ok(Self {
            backend: DocxBackend::headless(session),
        })
    }

    /// Opens a `.docx`, `.dotx`, `.md`, `.odt`, or `.pdf` document at `path` inside `config.sandbox`.
    pub fn open(path: impl AsRef<Path>, config: ApiConfig) -> Result<Self, ApiError> {
        let template_open_mode = config.template_open_mode;
        let sandbox_policy = SandboxPolicy::for_tier(config.sandbox_tier)
            .with_skip_embedded_media(config.skip_embedded_media);
        let (session_cfg, zotero) = build_session_config(config)?;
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
        let mut session = EditorSession::from_sandboxed_import_with_bytes(
            sandboxed,
            bound_source,
            Some(bytes),
            session_cfg,
        )?;
        apply_zotero_session_config(&mut session, zotero);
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
        let (session_cfg, zotero) = build_session_config(config)?;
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
        let mut session = EditorSession::from_import_result(result, None, session_cfg)?;
        apply_zotero_session_config(&mut session, zotero);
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
        let (session_cfg, zotero) = build_session_config(config)?;
        let mut session = EditorSession::from_package(package, source_path, session_cfg)?;
        apply_zotero_session_config(&mut session, zotero);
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

struct ResolvedZoteroConfig {
    config: Option<ZoteroConfig>,
    api_key: Option<SecretCredential>,
    profile_dir: Option<PathBuf>,
}

fn apply_zotero_session_config(session: &mut EditorSession, zotero: ResolvedZoteroConfig) {
    if let Some(cfg) = zotero.config {
        session.set_zotero_config(cfg);
    }
    if zotero.api_key.is_some() {
        session.set_zotero_api_key(zotero.api_key);
    }
    if zotero.profile_dir.is_some() {
        session.set_zotero_profile_dir(zotero.profile_dir);
    }
}

fn build_session_config(
    config: ApiConfig,
) -> Result<(SessionConfig, ResolvedZoteroConfig), ApiError> {
    let version_store = resolve_api_version_store(&config)?;
    let zotero_api_key = config
        .zotero_api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(SecretCredential::new);
    let zotero = ResolvedZoteroConfig {
        config: config.zotero_config,
        api_key: zotero_api_key,
        profile_dir: config.zotero_profile_dir,
    };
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
    Ok((session_cfg, zotero))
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

use rocx_commands::sandbox::strip_verbatim_disk_prefix;

#[cfg(test)]
mod tests;
