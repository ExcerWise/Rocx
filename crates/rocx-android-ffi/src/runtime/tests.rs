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
                    spawn_workspace_path: None,
                    ..Default::default()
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
    let adapted_sink: Arc<dyn rocx_commands::AuditSink> =
        Arc::new(crate::policy_bridge::AndroidAuditSinkAdapter::new(
            Box::new(CaptureAuditSink(Arc::clone(&events))),
        ));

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
            managed_compliance_pack_paths: Vec::new(),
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
                spawn_workspace_path: None,
                ..Default::default()
            });
        }
        Err("unsupported".to_owned())
    }
}

#[cfg(feature = "pro")]
#[test]
fn signed_mobile_license_limits_actions_and_preserves_managed_policy_after_restart() {
    use rocx_pro_core::ProEditionHooks;
    use rocx_pro_policy::{Ed25519PrivateKey, LicenseClaims, sign_license_file};
    let dir = std::env::temp_dir().join(format!("rocx-mobile-{}", std::process::id()));
    let key = Ed25519PrivateKey::generate().unwrap();
    let start = || {
        let hooks = ProEditionHooks::from_license_startup()
            .with_license_path(dir.join("license.rocxlic"))
            .with_license_verifying_keys(vec![key.public_key()]);
        AndroidAppRuntime::new_with_hooks(
            dir.to_string_lossy().into_owned(),
            Box::new(InProcessTransport),
            None,
            Arc::new(hooks),
        )
        .unwrap()
    };
    let license = |expiry| {
        serde_json::to_vec(
            &sign_license_file(
                LicenseClaims {
                    schema_version: 1,
                    license_id: "ROCX-MOBILE-0001".into(),
                    customer: "Mobile".into(),
                    seats: 1,
                    modules: vec!["pro.enterprise-policy".into()],
                    issued_at_utc: "2025-01-01T00:00:00Z".into(),
                    expires_at_utc: expiry,
                    tier: None,
                },
                "test",
                &key,
            )
            .unwrap(),
        )
        .unwrap()
    };
    let runtime = start();
    assert!(
        runtime
            .install_license_bytes(license(Some("2025-02-01T00:00:00Z".into())))
            .is_err()
    );
    runtime.install_license_bytes(license(None)).unwrap();
    drop(runtime);
    std::fs::create_dir_all(dir.join("managed")).unwrap();
    std::fs::write(
        dir.join("managed/policy.json"),
        br#"{"disabledExportFormats":["html"]}"#,
    )
    .unwrap();
    let runtime = start();
    assert!(runtime.about_license_prompt().is_none());
    let doc = runtime.new_blank_document().unwrap();
    assert!(
        doc.state
            .lock()
            .unwrap()
            .session
            .policy()
            .is_export_format_blocked("html")
    );
    assert!(!runtime.formats.security_providers().crypto().is_supported());
    assert!(
        runtime
            .execute_ui_action(&doc, "pro.signing.sign_document".into(), "{}".into())
            .is_err()
    );
    let _ = std::fs::remove_dir_all(dir);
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

#[test]
fn apply_policy_loads_locked_managed_compliance_pack_and_blocks_user_install() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!(
        "rocx-android-rt-compliance-{}-{nanos}",
        std::process::id()
    ));
    let managed_path = dir.join("staged_corp.json");
    std::fs::create_dir_all(&dir).expect("mkdir");
    std::fs::write(
        &managed_path,
        r#"{
            "schemaVersion": 2,
            "id": "corp.mobile-locked",
            "language": "*",
            "mode": "additive",
            "version": "1.0.0",
            "rules": [{
                "id": "corp.mobile.ban",
                "domain": "writing",
                "title": "Ban foobar",
                "description": "Managed mobile ban.",
                "sourceRef": "Corp",
                "matcher": { "kind": "literal", "pattern": "foobar", "replacement": "baz" }
            }]
        }"#,
    )
    .expect("write managed pack");

    let runtime = AndroidAppRuntime::new_with_hooks(
        dir.to_string_lossy().into_owned(),
        Box::new(InProcessTransport),
        None,
        Arc::new(ReloadMockHooks),
    )
    .expect("runtime");
    runtime
        .apply_policy(AndroidPolicyConfig {
            lock_managed_compliance_packs: true,
            block_user_compliance_packs: true,
            managed_compliance_pack_paths: vec![managed_path.to_string_lossy().into_owned()],
            ..AndroidPolicyConfig::default()
        })
        .expect("apply policy");

    let doc = runtime.new_blank_document().expect("blank doc");
    assert!(
        doc.execute_command(
            "proof.installCompliancePack".to_owned(),
            serde_json::json!({ "path": managed_path.to_string_lossy() }).to_string(),
        )
        .is_err()
    );
    doc.execute_command(
        "proof.setComplianceConfig".to_owned(),
        r#"{"enabled":false}"#.to_owned(),
    )
    .expect("disable user compliance");
    doc.execute_command(
        "edit.insertText".to_owned(),
        r#"{"text":"Avoid foobar here."}"#.to_owned(),
    )
    .expect("insert text");
    let raw = doc
        .execute_command("proof.checkCompliance".to_owned(), "{}".to_owned())
        .expect("checkCompliance");
    assert!(raw.contains("corp.mobile.ban"));

    let _ = std::fs::remove_dir_all(&dir);
}
