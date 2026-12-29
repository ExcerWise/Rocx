use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use rocx_commands::{CommandRequest, EditorSession};
use rocx_contracts::{
    CommandId, EditionInfo, EngineError, OoxmlCryptoProvider, ResourceLimits, SecretCredential,
    SecurityProviders,
};
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_io::FormatRegistry;

use super::{
    CommunityHooks, DesktopAppConfig, EditionHooks, build_format_registry_with_hooks,
    prepare_startup_with_hooks, prepare_startup_with_runtime, run_headless_probe,
};
use crate::cli::CliArgs;
use crate::profile::{ProfilePaths, ProfilePathsDesktopExt as _};
use crate::state::{ActiveDialog, DocumentWindowState, PendingLifecycleAction};

struct RecordingProCrypto;

impl OoxmlCryptoProvider for RecordingProCrypto {
    fn is_supported(&self) -> bool {
        true
    }

    fn is_encrypted_container(&self, _bytes: &[u8]) -> bool {
        false
    }

    fn decrypt_package(
        &self,
        _bytes: &[u8],
        _credential: &SecretCredential,
        _limits: &ResourceLimits,
    ) -> Result<Vec<u8>, EngineError> {
        Err(EngineError::EncryptedDocumentUnsupported)
    }

    fn encrypt_package(
        &self,
        _package_bytes: &[u8],
        _credential: &SecretCredential,
        _limits: &ResourceLimits,
    ) -> Result<Vec<u8>, EngineError> {
        Err(EngineError::EncryptedDocumentUnsupported)
    }
}

struct RecordingHooks {
    events: Arc<Mutex<Vec<&'static str>>>,
    fail_startup: bool,
}

impl EditionHooks for RecordingHooks {
    fn edition(&self) -> EditionInfo {
        EditionInfo {
            id: "pro",
            display_name: "Rocx Pro",
            binary_name: "rocx-pro",
            cli_name: "rocx-pro-cli",
            profile_dir_name: "Rocx",
            capabilities: &["pro.core"],
        }
    }

    fn on_startup(&self, _profile: &ProfilePaths) -> Result<(), String> {
        self.events.lock().unwrap().push("on_startup");
        if self.fail_startup {
            return Err("license check failed".to_owned());
        }
        Ok(())
    }

    fn register_fonts(&self, _registry: &mut FontRegistry) {
        self.events.lock().unwrap().push("register_fonts");
    }

    fn configure_formats(&self, _registry: &mut FormatRegistry) {
        self.events.lock().unwrap().push("configure_formats");
    }

    fn configure_security_providers(&self, providers: &mut SecurityProviders) {
        self.events
            .lock()
            .unwrap()
            .push("configure_security_providers");
        providers.crypto = Arc::new(RecordingProCrypto);
    }

    fn configure_sandbox_loader(&self, loader: &mut rocx_sandbox::SandboxedDocumentLoader) {
        self.events.lock().unwrap().push("configure_sandbox_loader");
        let mut updated = rocx_sandbox::SandboxedDocumentLoader::with_worker_exe(
            std::path::PathBuf::from("hooked-worker.exe"),
        );
        std::mem::swap(loader, &mut updated);
    }

    fn configure_session(&self, _session: &mut EditorSession) {
        self.events.lock().unwrap().push("configure_session");
    }
}

#[test]
fn startup_failure_never_leaves_control_key_and_close_guard_gates_dirty_quit() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-launcher-init-{nanos}"));
    let profile = ProfilePaths::from_root(root.clone());
    let settings = profile.ensure_initialized().unwrap();

    let cli = CliArgs {
        open_path: Some(root.join("missing.docx")),
        control_port: Some(41_234),
        control_instance: Some("main-fail-test".to_owned()),
        ..CliArgs::default()
    };
    let err = prepare_startup_with_runtime(
        &cli,
        &profile,
        &settings,
        Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)),
    )
    .err()
    .expect("missing open_path must fail startup");
    assert!(err.contains("failed to open startup session"));
    assert!(!profile.root().join("control-key.main-fail-test").exists());

    let ok_cli = CliArgs {
        control_port: Some(0),
        control_instance: Some("main-ok-test".to_owned()),
        ..CliArgs::default()
    };
    let (startup, runtime) = prepare_startup_with_runtime(
        &ok_cli,
        &profile,
        &settings,
        Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)),
    )
    .unwrap();
    assert!(profile.root().join("control-key.main-ok-test").exists());

    let mut win_state = DocumentWindowState::from_startup(
        startup.session,
        profile.clone(),
        settings,
        startup.template_update,
        startup.sandbox_active,
    );
    assert!(win_state.request_window_close());
    win_state
        .session
        .execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            serde_json::json!({ "text": "Unsaved" }),
        ))
        .unwrap();
    assert!(!win_state.request_window_close());
    assert_eq!(
        win_state.chrome.active_dialog,
        ActiveDialog::UnsavedChangesPrompt
    );
    assert_eq!(
        win_state.pending_lifecycle_action,
        Some(PendingLifecycleAction::CloseWindow)
    );

    drop(win_state);
    drop(runtime);
    assert!(!profile.root().join("control-key.main-ok-test").exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn custom_edition_hooks_run_in_order_and_abort_before_control_key_on_failure() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-launcher-hooks-{nanos}"));
    let profile = ProfilePaths::from_root(root.clone());
    let settings = profile.ensure_initialized().unwrap();

    let community_cfg = DesktopAppConfig::community("0.1.0");
    assert_eq!(community_cfg.edition(), EditionInfo::COMMUNITY);
    let community_hooks = CommunityHooks;
    assert!(community_hooks.on_startup(&profile).is_ok());

    let events = Arc::new(Mutex::new(Vec::new()));
    let hooks = RecordingHooks {
        events: Arc::clone(&events),
        fail_startup: false,
    };
    let cli = CliArgs {
        control_port: Some(0),
        control_instance: Some("hooks-ok".to_owned()),
        ..CliArgs::default()
    };
    let (startup, runtime) = prepare_startup_with_hooks(
        &cli,
        &profile,
        &settings,
        FontRegistry::new(DiscoveryMode::BundledOnly),
        &hooks,
    )
    .expect("custom hooks succeed");
    assert_eq!(
        *events.lock().unwrap(),
        vec![
            "on_startup",
            "register_fonts",
            "configure_formats",
            "configure_security_providers",
            "configure_sandbox_loader",
            "configure_session",
        ]
    );
    assert!(startup.session.security_providers().crypto().is_supported());
    assert!(
        build_format_registry_with_hooks(&hooks)
            .security_providers()
            .crypto()
            .is_supported()
    );
    assert!(format!("{:?}", startup.session.sandbox_loader()).contains("hooked-worker.exe"));
    let state = DocumentWindowState::from_startup(
        startup.session,
        profile.clone(),
        settings.clone(),
        startup.template_update,
        startup.sandbox_active,
    )
    .with_edition(hooks.edition());
    assert_eq!(state.window_title(), "Untitled — Rocx Pro");
    drop(state);
    drop(runtime);

    let failing_events = Arc::new(Mutex::new(Vec::new()));
    let failing_hooks = RecordingHooks {
        events: Arc::clone(&failing_events),
        fail_startup: true,
    };
    let fail_cli = CliArgs {
        control_port: Some(41_235),
        control_instance: Some("hooks-fail".to_owned()),
        ..CliArgs::default()
    };
    let err = prepare_startup_with_hooks(
        &fail_cli,
        &profile,
        &settings,
        FontRegistry::new(DiscoveryMode::BundledOnly),
        &failing_hooks,
    )
    .err()
    .expect("failing on_startup must abort");
    assert_eq!(err, "license check failed");
    assert_eq!(*failing_events.lock().unwrap(), vec!["on_startup"]);
    assert!(!profile.root().join("control-key.hooks-fail").exists());

    let probe_events = Arc::new(Mutex::new(Vec::new()));
    let probe_hooks = RecordingHooks {
        events: Arc::clone(&probe_events),
        fail_startup: false,
    };
    let pro_cfg = DesktopAppConfig::with_hooks("0.1.0", Arc::new(probe_hooks));
    assert_eq!(pro_cfg.edition().id, "pro");
    run_headless_probe(
        &CliArgs::default(),
        profile,
        settings,
        Arc::clone(&pro_cfg.hooks),
        pro_cfg.edition(),
    )
    .expect("headless probe with hooks");
    assert_eq!(
        *probe_events.lock().unwrap(),
        vec![
            "on_startup",
            "register_fonts",
            "configure_formats",
            "configure_security_providers",
            "configure_sandbox_loader",
            "configure_session",
        ]
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn decode_open_urls_batch_and_sdi_specs_filter_and_preserve_context() {
    let urls = vec![
        "file:///tmp/Letter%20One.docx".to_owned(),
        "file:///tmp/Letter%20One.docx".to_owned(),
        "https://ignored.example.com/doc.docx".to_owned(),
        "file:///bad%00.docx".to_owned(),
        "/plain/path.odt".to_owned(),
    ];
    let paths = super::decode_open_urls_batch(&urls);
    assert_eq!(
        paths,
        vec![
            std::path::PathBuf::from("/tmp/Letter One.docx"),
            std::path::PathBuf::from("/plain/path.odt"),
        ]
    );

    let base = super::SdiLaunchSpec {
        profile_dir: std::path::PathBuf::from("/tmp/prof"),
        workspace: Some(std::path::PathBuf::from("/tmp/client.workspace")),
        open_path: None,
        open_as_copy: None,
        new_from_template: Some(std::path::PathBuf::from("/tmp/tpl.dotx")),
        edit_template: true,
        locale: Some(rocx_i18n::Locale::De),
        chrome_mode: Some(rocx_commands::ChromeMode::ClassicMenus),
        confined: true,
        read_roots: vec![std::path::PathBuf::from("/tmp/ro")],
        write_roots: Vec::new(),
    };
    let specs = super::sdi_specs_for_paths(&base, &paths);
    assert_eq!(specs.len(), 2);
    assert_eq!(
        specs[0].workspace,
        Some(std::path::PathBuf::from("/tmp/client.workspace"))
    );
    assert_eq!(
        specs[0].open_path,
        Some(std::path::PathBuf::from("/tmp/Letter One.docx"))
    );
    assert_eq!(specs[0].new_from_template, None);
    assert!(!specs[0].edit_template);
    assert_eq!(specs[0].locale, Some(rocx_i18n::Locale::De));
    assert!(specs[0].confined);
}

#[test]
fn resolve_workspace_sandbox_autorecover_and_prepare_new_doc_error_paths() {
    use rocx_app_core::edition::EditionWorkspaceContext;
    use std::path::{Path, PathBuf};

    struct WorkspaceHooks {
        ws_result: fn(&ProfilePaths, &Path) -> Result<Option<EditionWorkspaceContext>, String>,
        fail_prepare_new: bool,
    }

    impl EditionHooks for WorkspaceHooks {
        fn resolve_workspace_startup(
            &self,
            profile: &ProfilePaths,
            workspace_path: &Path,
        ) -> Result<Option<EditionWorkspaceContext>, String> {
            (self.ws_result)(profile, workspace_path)
        }

        fn prepare_new_document(&self, _session: &mut EditorSession) -> Result<(), String> {
            if self.fail_prepare_new {
                Err("template init rejected".to_owned())
            } else {
                Ok(())
            }
        }
    }

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("rocx-launcher-ws-{nanos}"));
    let profile = ProfilePaths::from_root(root.clone());
    let settings = profile.ensure_initialized().unwrap();

    // 1. CommunityHooks returns Ok(None) with informational notice.
    let cli_ws = CliArgs {
        workspace: Some(root.join("client.workspace").into_boxed_path()),
        ..CliArgs::default()
    };
    let (_, active_none, notice_none) =
        super::resolve_workspace_for_launch(&cli_ws, &profile, &settings, &CommunityHooks);
    assert!(active_none.is_none());
    assert!(matches!(
        notice_none.as_ref(),
        Some((crate::state::StatusBannerKind::Warning, msg)) if msg.contains("not supported")
    ));

    // 2. Hook returning Ok(Some(ctx)) merges overrides and populates ActiveWorkspaceState.
    let ok_hooks = WorkspaceHooks {
        ws_result: |prof, path| {
            Ok(Some(EditionWorkspaceContext {
                workspace_path: path.to_path_buf(),
                workspace_id: "ws-01".to_owned(),
                display_name: "Client A".to_owned(),
                thumbnails_dir: prof.root().join("thumbs"),
                settings_overrides: serde_json::Map::new(),
                document_library: None,
            }))
        },
        fail_prepare_new: false,
    };
    let (_, active_some, notice_some) =
        super::resolve_workspace_for_launch(&cli_ws, &profile, &settings, &ok_hooks);
    assert_eq!(
        active_some.as_ref().map(|w| w.display_name.as_str()),
        Some("Client A")
    );
    assert!(notice_some.is_none());

    // 3. Hook returning Err surfaces fallback warning notice.
    let err_hooks = WorkspaceHooks {
        ws_result: |_, _| Err("corrupt workspace manifest".to_owned()),
        fail_prepare_new: true,
    };
    let (_, active_err, notice_err) =
        super::resolve_workspace_for_launch(&cli_ws, &profile, &settings, &err_hooks);
    assert!(active_err.is_none());
    assert!(matches!(
        notice_err.as_ref(),
        Some((crate::state::StatusBannerKind::Error, msg)) if msg.contains("corrupt workspace manifest")
    ));

    // 4. Confined CLI outside recovery dir disables AutoRecover cleanly.
    let confined_cli = CliArgs {
        automation_confined: true,
        automation_read_roots: vec![PathBuf::from(&root).join("isolated-only")],
        ..CliArgs::default()
    };
    assert!(!super::is_autorecover_allowed(&confined_cli, &profile));
    assert!(super::init_recovery_runtime(&confined_cli, &profile).is_none());

    // 5. Failing prepare_new_document aborts startup cleanly.
    let err = prepare_startup_with_hooks(
        &CliArgs::default(),
        &profile,
        &settings,
        FontRegistry::new(DiscoveryMode::BundledOnly),
        &err_hooks,
    )
    .err()
    .expect("prepare_new_document failure must abort startup");
    assert_eq!(err, "template init rejected");

    // 6. Headless probe with active workspace succeeds cleanly.
    let ok_hooks_arc: Arc<dyn EditionHooks> = Arc::new(ok_hooks);
    run_headless_probe(
        &cli_ws,
        profile,
        settings,
        ok_hooks_arc,
        EditionInfo::COMMUNITY,
    )
    .expect("headless probe with workspace");

    let _ = std::fs::remove_dir_all(&root);
}
