//! UniFFI application runtime entrypoint managing profile, codecs, fonts, sandbox, and policies.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rocx_app_core::edition::{EditionActionContext, EditionHooks};
use rocx_app_core::profile::ProfilePaths;
use rocx_commands::{
    AuditEvent, AuditEventKind, AuditSink, EditorSession, PathSandbox, SessionConfig, SessionPolicy,
};
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_i18n::Locale;
use rocx_io::FormatRegistry;
use rocx_sandbox::{SandboxPolicy, SandboxedDocumentLoader};

use crate::document::AndroidDocumentHandle;
use crate::edition_bridge::{
    AndroidEditionActionDescriptor, AndroidEditionActionOutcome, AndroidEditionLicensePrompt,
    build_edition_hooks, convert_action_descriptor, convert_license_prompt,
    parse_action_values_json,
};
use crate::error::AndroidFfiError;
use crate::policy_bridge::{AndroidAuditSink, AndroidAuditSinkAdapter, AndroidPolicyConfig};
use crate::proofing_recovery_bridge::{
    AndroidProofPackSpec, AndroidRecoverableDraft, available_font_families,
    discard_recoverable_draft, list_recoverable_drafts, proofing_pack_catalog,
    restore_recoverable_draft,
};
use crate::sandbox_bridge::{AndroidSandboxTransport, AndroidSandboxTransportAdapter};

/// Metadata describing the active `Rocx` edition compiled into the Android runtime.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidEditionInfo {
    /// Machine-readable edition identifier (`"community"` or `"pro"`).
    pub id: String,
    /// User-facing edition display name.
    pub display_name: String,
    /// Enabled capability flags for this edition build.
    pub capabilities: Vec<String>,
    /// `true` when running the Community edition.
    pub is_community: bool,
}

/// Compact edition status badge for display in the Android status bar.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidEditionBadge {
    /// Stable badge identifier.
    pub id: String,
    /// Concise badge text.
    pub label: String,
    /// Detailed tooltip or description text.
    pub tooltip: String,
    /// Optional edition UI action identifier.
    pub action_id: Option<String>,
}

struct RuntimeMutableState {
    policy: SessionPolicy,
    audit_sink: Option<Arc<dyn AuditSink>>,
}

/// Top-level Android runtime owning shared font/codec registries, sandbox transport, and policy state.
#[derive(uniffi::Object)]
pub struct AndroidAppRuntime {
    profile: ProfilePaths,
    hooks: Arc<dyn EditionHooks>,
    fonts: Arc<FontRegistry>,
    formats: Arc<FormatRegistry>,
    loader: Arc<SandboxedDocumentLoader>,
    state: Mutex<RuntimeMutableState>,
}

#[uniffi::export]
impl AndroidAppRuntime {
    /// Initializes the Android `Rocx` runtime rooted at `files_dir` with a Kotlin sandbox transport
    /// and optional enterprise audit sink.
    #[uniffi::constructor]
    pub fn new(
        files_dir: String,
        transport: Box<dyn AndroidSandboxTransport>,
        audit_sink: Option<Box<dyn AndroidAuditSink>>,
    ) -> Result<Self, AndroidFfiError> {
        Self::new_with_hooks(files_dir, transport, audit_sink, build_edition_hooks())
    }

    /// Returns identity and capability metadata for the compiled `Rocx` edition.
    pub fn edition_info(&self) -> AndroidEditionInfo {
        let ed = self.hooks.edition();
        AndroidEditionInfo {
            id: ed.id.to_owned(),
            display_name: ed.display_name.to_owned(),
            capabilities: ed.capabilities.iter().map(|c| (*c).to_owned()).collect(),
            is_community: ed.is_community(),
        }
    }

    /// Updates the runtime enterprise [`SessionPolicy`] applied to subsequently created/opened documents.
    pub fn apply_policy(&self, policy: AndroidPolicyConfig) -> Result<(), AndroidFfiError> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| AndroidFfiError::internal("runtime state mutex poisoned"))?;
        guard.policy = policy.to_session_policy();
        Ok(())
    }

    /// Creates a fresh blank `.docx` document session configured with runtime registries and policy.
    pub fn new_blank_document(&self) -> Result<Arc<AndroidDocumentHandle>, AndroidFfiError> {
        let cfg = self.build_session_config();
        let mut session = EditorSession::new_blank(cfg)?;
        self.apply_runtime_policies(&mut session)?;
        Ok(Arc::new(AndroidDocumentHandle::new(session)))
    }

    /// Imports untrusted document `bytes` through the confined [`AndroidSandboxTransport`].
    pub fn open_document_bytes(
        &self,
        bytes: Vec<u8>,
        display_name: Option<String>,
        extension_hint: Option<String>,
        elevated: bool,
        skip_embedded_media: bool,
    ) -> Result<Arc<AndroidDocumentHandle>, AndroidFfiError> {
        let cfg = self.build_session_config();
        let mut session = EditorSession::new_blank(cfg)?;
        self.apply_runtime_policies(&mut session)?;

        let mut policy = if elevated {
            SandboxPolicy::elevated()
        } else {
            SandboxPolicy::standard()
        };
        policy.skip_embedded_media = skip_embedded_media;

        session.open_bytes_with_policy(
            &bytes,
            display_name.as_deref(),
            extension_hint.as_deref(),
            &policy,
        )?;
        Ok(Arc::new(AndroidDocumentHandle::new(session)))
    }

    /// Lists all supported document import extensions in deterministic sorted order.
    pub fn supported_import_extensions(&self) -> Vec<String> {
        let set: BTreeSet<String> = self
            .formats
            .importer_formats()
            .map(|fmt| fmt.default_extension().to_owned())
            .collect();
        set.into_iter().collect()
    }

    /// Lists all supported BCP-47 locale tags built into `rocx-i18n`.
    pub fn supported_locales(&self) -> Vec<String> {
        Locale::ALL
            .iter()
            .map(|loc| loc.bcp47_tag().to_owned())
            .collect()
    }

    /// Validates and installs raw license bytes into the runtime profile directory.
    pub fn install_license_bytes(&self, bytes: Vec<u8>) -> Result<String, AndroidFfiError> {
        self.hooks
            .install_license_bytes(&self.profile, &bytes)
            .map_err(|detail| AndroidFfiError::InvalidInput { detail })
    }

    /// Returns edition-specific informational lines for the About screen.
    pub fn about_info_lines(&self) -> Vec<String> {
        self.hooks.about_info_lines(&self.profile)
    }

    /// Returns an optional license import prompt for the About screen when unlicensed.
    pub fn about_license_prompt(&self) -> Option<AndroidEditionLicensePrompt> {
        self.hooks
            .about_license_prompt(&self.profile)
            .map(convert_license_prompt)
    }

    /// Returns interactive edition UI action descriptors available for `doc`.
    pub fn ui_actions(
        &self,
        doc: &AndroidDocumentHandle,
    ) -> Result<Vec<AndroidEditionActionDescriptor>, AndroidFfiError> {
        let guard = doc
            .state
            .lock()
            .map_err(|_| AndroidFfiError::internal("document handle mutex poisoned"))?;
        Ok(self
            .hooks
            .ui_actions(&guard.session, &self.profile)
            .into_iter()
            .map(convert_action_descriptor)
            .collect())
    }

    /// Executes an edition UI action against `doc` with JSON-encoded field values.
    pub fn execute_ui_action(
        &self,
        doc: &AndroidDocumentHandle,
        action_id: String,
        values_json: String,
    ) -> Result<AndroidEditionActionOutcome, AndroidFfiError> {
        let trimmed_id = action_id.trim();
        if trimmed_id.is_empty() {
            return Err(AndroidFfiError::invalid_input(
                "action_id must not be empty",
            ));
        }
        let values = parse_action_values_json(&values_json)?;
        let mut doc_guard = doc
            .state
            .lock()
            .map_err(|_| AndroidFfiError::internal("document handle mutex poisoned"))?;
        let rev_before = doc_guard.session.snapshot().revision;
        let session_audited = doc_guard.session.policy().require_audit_logging;

        let outcome = self
            .hooks
            .execute_ui_action(
                trimmed_id,
                EditionActionContext {
                    session: &mut doc_guard.session,
                    profile: &self.profile,
                    values: &values,
                },
            )
            .map_err(map_edition_action_error)?;

        let reloaded_document = if let Some(bytes) = outcome.updated_docx_bytes {
            let display_name = doc_guard.session.lifecycle().display_name.clone();
            doc_guard.session.open_bytes_with_policy(
                &bytes,
                display_name.as_deref(),
                Some("docx"),
                &SandboxPolicy::standard(),
            )?;
            doc_guard.invalidate_caches();
            true
        } else {
            if doc_guard.session.snapshot().revision != rev_before {
                doc_guard.invalidate_caches();
            }
            false
        };

        if !session_audited {
            self.emit_runtime_audit_if_required(
                doc_guard.session.document_id().as_str(),
                trimmed_id,
                &outcome.status_message,
            )?;
        }

        Ok(AndroidEditionActionOutcome {
            status_message: outcome.status_message,
            details: outcome.details,
            reloaded_document,
        })
    }

    /// Returns status-bar badges contributed by the active edition hooks for `doc`.
    pub fn status_badges(
        &self,
        doc: Arc<AndroidDocumentHandle>,
    ) -> Result<Vec<AndroidEditionBadge>, AndroidFfiError> {
        let guard = doc
            .state
            .lock()
            .map_err(|_| AndroidFfiError::internal("document handle mutex poisoned"))?;
        Ok(self
            .hooks
            .status_badges(&guard.session, &self.profile)
            .into_iter()
            .map(|badge| AndroidEditionBadge {
                id: badge.id,
                label: badge.label,
                tooltip: badge.tooltip,
                action_id: badge.action_id,
            })
            .collect())
    }

    /// Returns the curated downloadable Hunspell dictionary and MyThes thesaurus catalog.
    pub fn proofing_pack_catalog(&self) -> Vec<AndroidProofPackSpec> {
        proofing_pack_catalog()
    }

    /// Returns deterministic available font family names resolved by this runtime's [`FontRegistry`].
    pub fn available_font_families(&self) -> Vec<String> {
        available_font_families(&self.fonts)
    }

    /// Scans `recovery_dir` and returns verified newest-first AutoRecover drafts.
    pub fn list_recoverable_drafts(
        &self,
        recovery_dir: String,
    ) -> Result<Vec<AndroidRecoverableDraft>, AndroidFfiError> {
        list_recoverable_drafts(&recovery_dir)
    }

    /// Restores the verified AutoRecover draft for `document_id` into a live [`AndroidDocumentHandle`].
    pub fn restore_recoverable_draft(
        &self,
        recovery_dir: String,
        document_id: String,
    ) -> Result<Arc<AndroidDocumentHandle>, AndroidFfiError> {
        let restored = restore_recoverable_draft(&recovery_dir, &document_id)?;
        let cfg = self.build_session_config();
        let mut session = EditorSession::from_package(restored.package, None, cfg)?;
        session.lifecycle_mut().display_name = restored.meta.source_name.map(Into::into);
        self.apply_runtime_policies(&mut session)?;
        Ok(Arc::new(AndroidDocumentHandle::new(session)))
    }

    /// Discards all AutoRecover snapshots and lock state for `document_id` inside `recovery_dir`.
    pub fn discard_recoverable_draft(
        &self,
        recovery_dir: String,
        document_id: String,
    ) -> Result<(), AndroidFfiError> {
        discard_recoverable_draft(&recovery_dir, &document_id)
    }
}

impl AndroidAppRuntime {
    pub(crate) fn new_with_hooks(
        files_dir: String,
        transport: Box<dyn AndroidSandboxTransport>,
        audit_sink: Option<Box<dyn AndroidAuditSink>>,
        hooks: Arc<dyn EditionHooks>,
    ) -> Result<Self, AndroidFfiError> {
        let trimmed_dir = files_dir.trim();
        if trimmed_dir.is_empty() {
            return Err(AndroidFfiError::invalid_input(
                "files_dir must not be empty",
            ));
        }

        let profile = ProfilePaths::from_root(PathBuf::from(trimmed_dir));
        profile.ensure_dirs_and_templates()?;

        hooks
            .on_startup(&profile)
            .map_err(AndroidFfiError::internal)?;

        let mut fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        hooks.register_fonts(&mut fonts);

        let mut formats = FormatRegistry::with_builtin_codecs();
        hooks.configure_formats(&mut formats);
        hooks.configure_security_providers(formats.security_providers_mut());

        let transport_adapter = Arc::new(AndroidSandboxTransportAdapter::new(transport));
        let mut loader = SandboxedDocumentLoader::with_transport(transport_adapter);
        hooks.configure_sandbox_loader(&mut loader);

        let adapted_sink: Option<Arc<dyn AuditSink>> =
            audit_sink.map(|sink| Arc::new(AndroidAuditSinkAdapter::new(sink)) as Arc<dyn AuditSink>);

        Ok(Self {
            profile,
            hooks,
            fonts: Arc::new(fonts),
            formats: Arc::new(formats),
            loader: Arc::new(loader),
            state: Mutex::new(RuntimeMutableState {
                policy: SessionPolicy::default(),
                audit_sink: adapted_sink,
            }),
        })
    }

    fn build_session_config(&self) -> SessionConfig {
        let root = self.profile.root().to_path_buf();
        SessionConfig {
            font_registry: Some(Arc::clone(&self.fonts)),
            format_registry: Some(Arc::clone(&self.formats)),
            sandbox_loader: Some(Arc::clone(&self.loader)),
            sandbox: PathSandbox::confined(vec![root.clone()], vec![root]),
            ..SessionConfig::default()
        }
    }

    fn apply_runtime_policies(&self, session: &mut EditorSession) -> Result<(), AndroidFfiError> {
        self.hooks.configure_session(session);
        let guard = self
            .state
            .lock()
            .map_err(|_| AndroidFfiError::internal("runtime state mutex poisoned"))?;
        session.set_policy(guard.policy.clone());
        session.set_audit_sink(guard.audit_sink.clone());
        Ok(())
    }

    fn emit_runtime_audit_if_required(
        &self,
        document_id: &str,
        action_id: &str,
        detail: &str,
    ) -> Result<(), AndroidFfiError> {
        let guard = self
            .state
            .lock()
            .map_err(|_| AndroidFfiError::internal("runtime state mutex poisoned"))?;
        if guard.policy.require_audit_logging
            && let Some(sink) = &guard.audit_sink
        {
            sink.record(&AuditEvent {
                kind: AuditEventKind::Custom(action_id.to_owned()),
                document_id: document_id.to_owned(),
                detail: detail.to_owned(),
            });
        }
        Ok(())
    }
}

fn map_edition_action_error(detail: String) -> AndroidFfiError {
    if detail.starts_with("policy blocked:") || detail.contains("blocked by session policy") {
        AndroidFfiError::PolicyBlocked { detail }
    } else if detail.starts_with("unknown ") || detail.contains("not supported") {
        AndroidFfiError::InvalidInput { detail }
    } else {
        AndroidFfiError::CommandFailed { detail }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::{SystemTime, UNIX_EPOCH};

    use rocx_app_core::edition::{EditionActionContext, EditionActionOutcome, EditionHooks};
    use rocx_app_core::profile::ProfilePaths;
    use rocx_commands::{EditorSession, SessionConfig, SessionPolicy};
    use rocx_fonts::{DiscoveryMode, FontRegistry};
    use rocx_io::{FormatId, FormatRegistry};
    use rocx_sandbox::SandboxedDocumentLoader;

    use super::{AndroidAppRuntime, RuntimeMutableState};
    use crate::error::AndroidFfiError;
    use crate::policy_bridge::{AndroidAuditRecord, AndroidAuditSink, AndroidPolicyConfig};
    use crate::sandbox_bridge::{
        AndroidSandboxTransport, AndroidSandboxTransportAdapter, execute_worker_frame_bytes,
    };

    struct InProcessTransport;
    impl AndroidSandboxTransport for InProcessTransport {
        fn execute_request(
            &self,
            request_frame: Vec<u8>,
            _extra_args: Vec<String>,
            _wall_timeout_ms: u64,
            _max_memory_bytes: u64,
            _max_response_bytes: u64,
        ) -> Result<Vec<u8>, AndroidFfiError> {
            execute_worker_frame_bytes(&request_frame).map_err(AndroidFfiError::invalid_input)
        }
    }

    struct CaptureAuditSink(Arc<Mutex<Vec<AndroidAuditRecord>>>);
    impl AndroidAuditSink for CaptureAuditSink {
        fn record(&self, event: AndroidAuditRecord) {
            self.0.lock().expect("lock").push(event);
        }
    }

    struct ReloadMockHooks;
    impl EditionHooks for ReloadMockHooks {
        fn execute_ui_action(
            &self,
            action_id: &str,
            _ctx: EditionActionContext<'_>,
        ) -> Result<EditionActionOutcome, String> {
            match action_id {
                "mock.reload" => {
                    let mut blank = EditorSession::new_blank(SessionConfig::default())
                        .map_err(|e| e.to_string())?;
                    blank
                        .execute_command(rocx_commands::CommandRequest::new(
                            rocx_contracts::CommandId::new("edit.insertText")
                                .map_err(|e| e.to_string())?,
                            serde_json::json!({"text": "Reloaded Via Hook"}),
                        ))
                        .map_err(|e| e.to_string())?;
                    let bytes = blank
                        .save_to_bytes(FormatId::Docx)
                        .map_err(|e| e.to_string())?;
                    Ok(EditionActionOutcome {
                        status_message: "Reloaded".to_owned(),
                        details: vec!["ok".to_owned()],
                        updated_docx_bytes: Some(bytes),
                    })
                }
                _ => Err("policy blocked: mock denial".to_owned()),
            }
        }
    }

    #[test]
    fn execute_ui_action_reloads_updated_docx_and_logs_runtime_audit() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "rocx-android-rt-reload-{}-{nanos}",
            std::process::id()
        ));
        let profile = ProfilePaths::from_root(dir.clone());
        profile.ensure_dirs_and_templates().expect("profile");

        let events = Arc::new(Mutex::new(Vec::new()));
        let adapted_sink: Arc<dyn rocx_commands::AuditSink> = Arc::new(
            crate::policy_bridge::AndroidAuditSinkAdapter::new(Box::new(CaptureAuditSink(
                Arc::clone(&events),
            ))),
        );

        let runtime = AndroidAppRuntime {
            profile,
            hooks: Arc::new(ReloadMockHooks),
            fonts: Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)),
            formats: Arc::new(FormatRegistry::with_builtin_codecs()),
            loader: Arc::new(SandboxedDocumentLoader::with_transport(Arc::new(
                AndroidSandboxTransportAdapter::new(Box::new(InProcessTransport)),
            ))),
            state: Mutex::new(RuntimeMutableState {
                policy: SessionPolicy::default(),
                audit_sink: Some(adapted_sink),
            }),
        };

        let doc = runtime.new_blank_document().expect("doc");
        // Enable audit logging AFTER doc creation to verify runtime fallback audit emission.
        runtime
            .apply_policy(AndroidPolicyConfig {
                require_audit_logging: true,
                ..AndroidPolicyConfig::default()
            })
            .expect("apply policy");

        let err = runtime
            .execute_ui_action(&doc, "mock.blocked".to_owned(), "{}".to_owned())
            .expect_err("policy blocked");
        assert!(matches!(err, AndroidFfiError::PolicyBlocked { .. }));

        let outcome = runtime
            .execute_ui_action(&doc, "mock.reload".to_owned(), String::new())
            .expect("reload succeeds");
        assert!(outcome.reloaded_document);
        assert_eq!(
            doc.active_paragraph_text().expect("text").as_deref(),
            Some("Reloaded Via Hook")
        );

        let captured = events.lock().expect("lock");
        assert_eq!(captured.len(), 1);
        assert_eq!(captured[0].kind, "mock.reload");

        let _ = std::fs::remove_dir_all(&dir);
    }

    struct SecurityHookCrypto;
    impl rocx_contracts::OoxmlCryptoProvider for SecurityHookCrypto {
        fn is_supported(&self) -> bool {
            true
        }

        fn is_encrypted_container(&self, _bytes: &[u8]) -> bool {
            false
        }

        fn decrypt_package(
            &self,
            _bytes: &[u8],
            _credential: &rocx_contracts::SecretCredential,
            _limits: &rocx_contracts::ResourceLimits,
        ) -> Result<Vec<u8>, rocx_contracts::EngineError> {
            Err(rocx_contracts::EngineError::EncryptedDocumentUnsupported)
        }

        fn encrypt_package(
            &self,
            _package_bytes: &[u8],
            _credential: &rocx_contracts::SecretCredential,
            _limits: &rocx_contracts::ResourceLimits,
        ) -> Result<Vec<u8>, rocx_contracts::EngineError> {
            Err(rocx_contracts::EngineError::EncryptedDocumentUnsupported)
        }
    }

    struct SecurityWiringHooks;
    impl EditionHooks for SecurityWiringHooks {
        fn configure_security_providers(&self, providers: &mut rocx_contracts::SecurityProviders) {
            providers.crypto = Arc::new(SecurityHookCrypto);
        }

        fn execute_ui_action(
            &self,
            action_id: &str,
            ctx: EditionActionContext<'_>,
        ) -> Result<EditionActionOutcome, String> {
            if action_id == "check.security" {
                return Ok(EditionActionOutcome {
                    status_message: ctx
                        .session
                        .security_providers()
                        .crypto()
                        .is_supported()
                        .to_string(),
                    details: Vec::new(),
                    updated_docx_bytes: None,
                });
            }
            Err("unsupported".to_owned())
        }
    }

    #[test]
    fn runtime_startup_invokes_configure_security_providers_and_propagates_to_sessions() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!(
            "rocx-android-rt-security-{}-{nanos}",
            std::process::id()
        ));

        let runtime = AndroidAppRuntime::new_with_hooks(
            dir.to_string_lossy().into_owned(),
            Box::new(InProcessTransport),
            None,
            Arc::new(SecurityWiringHooks),
        )
        .expect("runtime init");
        assert!(runtime.formats.security_providers().crypto().is_supported());

        let doc = runtime.new_blank_document().expect("blank doc");
        let outcome = runtime
            .execute_ui_action(&doc, "check.security".to_owned(), String::new())
            .expect("action");
        assert_eq!(outcome.status_message, "true");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
