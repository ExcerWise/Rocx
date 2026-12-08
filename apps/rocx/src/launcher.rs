#![forbid(unsafe_code)]

//! Configurable desktop application launcher and open-core edition extension hooks.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::LayoutDirection;
use gpui_kit::{
    App, AppContext as _, Bounds, KeyBinding, TitlebarOptions, Window, WindowBounds, WindowOptions,
    actions, px, size,
};
use rocx_commands::EditorSession;
use rocx_contracts::EditionInfo;
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_io::FormatRegistry;
use rocx_sandbox::SandboxedDocumentLoader;

use crate::branding::RocxAssets;
use crate::cli::{CliArgs, decode_file_uri, parse_cli_args};
use crate::control_bridge::{ControlBridge, resolve_control_instance_id};
use crate::limits::{DEFAULT_WINDOW_HEIGHT_PX, DEFAULT_WINDOW_WIDTH_PX, MAX_CLI_ARGS};
use crate::native_io::{SdiLaunchSpec, sdi_spec_from_state, spawn_sdi_window};
use crate::profile::{
    DesktopSettings, ProfilePaths, StartupLoadResult, build_startup_sandbox,
    load_startup_session_with_registries,
};
use crate::recovery_bridge::{RecoveryCoordinator, recovery_dir_allowed_by_sandbox};
use crate::state::DocumentWindowState;
use crate::ui::splash::open_splash_and_handoff;
use crate::ui::{AppWorkspaceView, WorkspaceRuntime, request_close_all_windows_or_quit};

actions!(rocx_app, [Quit]);

/// High-level grouping for optional edition-supplied Backstage or menu actions.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EditionActionCategory {
    /// Specialized document export or compliance conversion.
    Export = 0,
    /// Encryption, digital signatures, or credential verification.
    Security = 1,
    /// Enterprise policy, governance, or classification actions.
    Governance = 2,
}

/// Selectable choice item for [`EditionFieldKind::Select`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionSelectOption {
    /// Internal option value stored in the submitted field map.
    pub value: String,
    /// User-facing option label displayed in the selector button.
    pub label: String,
}

/// Visual control variant for an [`EditionActionField`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditionFieldKind {
    /// Single-line text entry field.
    Text,
    /// Single-line secret/passphrase entry field.
    Secret,
    /// Boolean toggle checkbox (`"true"` / `"false"`).
    Checkbox,
    /// Fixed set of mutually exclusive choices.
    Select {
        /// Available options for this field.
        options: Vec<EditionSelectOption>,
    },
}

/// Single form field rendered in an edition-supplied action dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionActionField {
    /// Field key passed back in [`EditionActionContext::values`].
    pub id: String,
    /// Human-readable label displayed next to the control.
    pub label: String,
    /// Placeholder hint shown when a text field is empty.
    pub placeholder: String,
    /// Field widget kind.
    pub kind: EditionFieldKind,
    /// Initial value seeded when opening the dialog.
    pub default_value: String,
    /// Whether non-empty input is required before execution.
    pub required: bool,
}

/// Metadata describing an interactive edition-supplied desktop action.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionActionDescriptor {
    /// Stable identifier passed to [`EditionHooks::execute_ui_action`].
    pub id: String,
    /// User-facing action title shown in Backstage and dialog header.
    pub label: String,
    /// Short explanatory summary shown inside the action dialog.
    pub description: String,
    /// Logical category used for rail ordering and iconography.
    pub category: EditionActionCategory,
    /// Primary submit button label (for example `"Export"` or `"Apply"`).
    pub submit_label: String,
    /// Parameter fields rendered inside the modal dialog.
    pub fields: Vec<EditionActionField>,
}

/// Compact indicator chip contributed to the desktop status bar by [`EditionHooks`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionStatusBadge {
    /// Stable element identifier suffix for UI rendering.
    pub id: String,
    /// Concise status bar label text.
    pub label: String,
    /// Hover tooltip text.
    pub tooltip: String,
    /// Optional [`EditionActionDescriptor::id`] opened when clicking the badge.
    pub action_id: Option<String>,
}

/// Mutable execution context passed to [`EditionHooks::execute_ui_action`].
pub struct EditionActionContext<'a> {
    /// Active editor session for the focused window.
    pub session: &'a mut EditorSession,
    /// Resolved application profile paths.
    pub profile: &'a ProfilePaths,
    /// Submitted field values keyed by [`EditionActionField::id`].
    pub values: &'a BTreeMap<String, String>,
}

/// Callback invoked when clicking an edition-supplied UI action button or status badge.
pub type EditionActionDispatcher = Rc<dyn Fn(String, &mut Window, &mut App)>;

/// Result returned by [`EditionHooks::execute_ui_action`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EditionActionOutcome {
    /// Concise summary message shown in the modal result box and status banner.
    pub status_message: String,
    /// Additional diagnostic or verification detail lines shown inside the modal dialog.
    pub details: Vec<String>,
    /// Optional updated `.docx`/`.dotx` package bytes to reload into the active session.
    pub updated_docx_bytes: Option<Vec<u8>>,
}

/// Optional activation prompt descriptor returned by [`EditionHooks::about_license_prompt`]
/// when the edition supports importing a license artifact from the About dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditionLicensePrompt {
    /// Button label shown in the About dialog (for example `"I have a license..."`).
    pub button_label: String,
    /// Native file picker title (for example `"Select License File (.rocxlic)"`).
    pub file_dialog_title: String,
    /// Optional explanatory hint shown above the button (for example invalid or expired license).
    pub status_hint: Option<String>,
}

/// Extension hooks allowing derivative editions (such as `Rocx Pro`) to customize startup,
/// fonts, codecs, session policies, and optional desktop UI actions without forking the core app.
pub trait EditionHooks: Send + Sync + 'static {
    /// Returns metadata describing this edition's identity and enabled capabilities.
    fn edition(&self) -> EditionInfo {
        EditionInfo::COMMUNITY
    }

    /// Returns optional edition-specific lines displayed below the version info in the About dialog
    /// (empty for default Community builds).
    fn about_info_lines(&self, _profile: &ProfilePaths) -> Vec<String> {
        Vec::new()
    }

    /// Returns an optional license import prompt displayed in the About dialog when no valid
    /// license is active (`None` for Community builds or already-licensed builds).
    fn about_license_prompt(&self, _profile: &ProfilePaths) -> Option<EditionLicensePrompt> {
        None
    }

    /// Validates and installs raw license file contents into the writable application profile
    /// folder, returning a user-facing confirmation message on success.
    fn install_license_bytes(&self, _profile: &ProfilePaths, _bytes: &[u8]) -> Result<String, String> {
        Err("license import is not supported in this build".to_owned())
    }

    /// Reads, validates, and copies a selected license file into the writable application profile
    /// folder, returning a user-facing confirmation message on success.
    fn install_license_file(
        &self,
        _profile: &ProfilePaths,
        _source_path: &Path,
    ) -> Result<String, String> {
        Err("license import is not supported in this build".to_owned())
    }

    /// Runs early startup validation or initialization against the resolved user profile.
    fn on_startup(&self, _profile: &ProfilePaths) -> Result<(), String> {
        Ok(())
    }

    /// Registers additional bundled or licensed font faces before startup document layout runs.
    fn register_fonts(&self, _registry: &mut FontRegistry) {}

    /// Registers additional document importers or exporters on the session's [`FormatRegistry`].
    fn configure_formats(&self, _registry: &mut FormatRegistry) {}

    /// Configures the [`SandboxedDocumentLoader`] used for out-of-process document imports.
    fn configure_sandbox_loader(&self, _loader: &mut SandboxedDocumentLoader) {}

    /// Applies edition-specific runtime policies or proofing extensions to the [`EditorSession`].
    fn configure_session(&self, _session: &mut EditorSession) {}

    /// Returns interactive desktop actions exposed by this edition (empty for default builds).
    fn ui_actions(
        &self,
        _session: &EditorSession,
        _profile: &ProfilePaths,
    ) -> Vec<EditionActionDescriptor> {
        Vec::new()
    }

    /// Returns compact status bar badges for the active document/session (empty for default builds).
    fn status_badges(
        &self,
        _session: &EditorSession,
        _profile: &ProfilePaths,
    ) -> Vec<EditionStatusBadge> {
        Vec::new()
    }

    /// Executes an interactive action previously returned by [`Self::ui_actions`].
    fn execute_ui_action(
        &self,
        _action_id: &str,
        _ctx: EditionActionContext<'_>,
    ) -> Result<EditionActionOutcome, String> {
        Err("edition action is not supported in this build".to_owned())
    }
}

/// Default no-op [`EditionHooks`] implementation used by the MIT Community edition.
#[derive(Debug, Default, Clone, Copy)]
pub struct CommunityHooks;

impl EditionHooks for CommunityHooks {}

/// Launch configuration passed to [`run_desktop_app`].
pub struct DesktopAppConfig {
    /// Semantic version string reported to the crash reporter and diagnostics.
    pub app_version: &'static str,
    /// Edition hook implementation governing branding and extension registration.
    pub hooks: Arc<dyn EditionHooks>,
}

impl DesktopAppConfig {
    /// Builds a Community (`Rocx`) desktop configuration using [`CommunityHooks`].
    #[must_use]
    pub fn community(app_version: &'static str) -> Self {
        Self {
            app_version,
            hooks: Arc::new(CommunityHooks),
        }
    }

    /// Builds a desktop configuration driven by custom [`EditionHooks`].
    #[must_use]
    pub fn with_hooks(app_version: &'static str, hooks: Arc<dyn EditionHooks>) -> Self {
        Self { app_version, hooks }
    }

    /// Returns the [`EditionInfo`] provided by the active [`EditionHooks`].
    #[must_use]
    pub fn edition(&self) -> EditionInfo {
        self.hooks.edition()
    }
}

fn is_autorecover_allowed(cli: &CliArgs, profile: &ProfilePaths) -> bool {
    match build_startup_sandbox(cli) {
        Ok((sandbox, true)) => recovery_dir_allowed_by_sandbox(&sandbox, &profile.recovery_dir()),
        _ => true,
    }
}

fn init_recovery_runtime(cli: &CliArgs, profile: &ProfilePaths) -> Option<RecoveryCoordinator> {
    if !is_autorecover_allowed(cli, profile) {
        return None;
    }
    match RecoveryCoordinator::spawn(profile.recovery_dir()) {
        Ok(worker) => Some(worker),
        Err(err) => {
            eprintln!("rocx: AutoRecover disabled: {err}");
            None
        }
    }
}

fn start_control_bridge(
    cli: &CliArgs,
    profile: &ProfilePaths,
) -> Result<Option<ControlBridge>, String> {
    let Some(port) = cli.control_port else {
        return Ok(None);
    };
    let instance_id = resolve_control_instance_id(cli.control_instance.as_deref())
        .map_err(|err| err.to_string())?;
    let bridge = ControlBridge::start(profile.root().to_path_buf(), port, instance_id)
        .map_err(|err| format!("failed to start control server: {err}"))?;
    Ok(Some(bridge))
}

pub(crate) fn build_format_registry_with_hooks(hooks: &dyn EditionHooks) -> Arc<FormatRegistry> {
    let mut registry = FormatRegistry::with_builtin_codecs();
    hooks.configure_formats(&mut registry);
    Arc::new(registry)
}

pub(crate) fn build_sandbox_loader_with_hooks(
    hooks: &dyn EditionHooks,
) -> Arc<SandboxedDocumentLoader> {
    let mut loader = SandboxedDocumentLoader::new();
    hooks.configure_sandbox_loader(&mut loader);
    Arc::new(loader)
}

/// Initializes startup session, recovery coordinator, and control bridge using [`CommunityHooks`].
pub fn prepare_startup_with_runtime(
    cli: &CliArgs,
    profile: &ProfilePaths,
    settings: &DesktopSettings,
    startup_fonts: Arc<FontRegistry>,
) -> Result<(StartupLoadResult, WorkspaceRuntime), String> {
    prepare_startup_with_arc_fonts(cli, profile, settings, startup_fonts, &CommunityHooks)
}

/// Runs [`EditionHooks`] startup, font registration, session loading, and runtime initialization.
pub fn prepare_startup_with_hooks(
    cli: &CliArgs,
    profile: &ProfilePaths,
    settings: &DesktopSettings,
    mut font_registry: FontRegistry,
    hooks: &dyn EditionHooks,
) -> Result<(StartupLoadResult, WorkspaceRuntime), String> {
    hooks.on_startup(profile)?;
    hooks.register_fonts(&mut font_registry);
    let startup_fonts = Arc::new(font_registry);
    if cli.open_path.is_none() && cli.new_from_template.is_none() {
        let _ = startup_fonts.spawn_background_system_registration(Vec::new());
    }
    prepare_startup_with_loaded_fonts(cli, profile, settings, startup_fonts, hooks)
}

fn prepare_startup_with_arc_fonts(
    cli: &CliArgs,
    profile: &ProfilePaths,
    settings: &DesktopSettings,
    startup_fonts: Arc<FontRegistry>,
    hooks: &dyn EditionHooks,
) -> Result<(StartupLoadResult, WorkspaceRuntime), String> {
    hooks.on_startup(profile)?;
    prepare_startup_with_loaded_fonts(cli, profile, settings, startup_fonts, hooks)
}

fn prepare_startup_with_loaded_fonts(
    cli: &CliArgs,
    profile: &ProfilePaths,
    settings: &DesktopSettings,
    startup_fonts: Arc<FontRegistry>,
    hooks: &dyn EditionHooks,
) -> Result<(StartupLoadResult, WorkspaceRuntime), String> {
    let format_registry = build_format_registry_with_hooks(hooks);
    let sandbox_loader = build_sandbox_loader_with_hooks(hooks);
    let recovery = init_recovery_runtime(cli, profile);
    let mut startup = match load_startup_session_with_registries(
        cli,
        profile,
        settings,
        recovery.as_ref().map(RecoveryCoordinator::handle),
        startup_fonts,
        Some(format_registry),
        Some(sandbox_loader),
    ) {
        Ok(res) => res,
        Err(err) => {
            if let Some(worker) = recovery {
                worker.shutdown();
            }
            return Err(format!("failed to open startup session: {err}"));
        }
    };

    hooks.configure_session(&mut startup.session);

    let control = match start_control_bridge(cli, profile) {
        Ok(ctrl) => ctrl,
        Err(err) => {
            drop(startup);
            if let Some(worker) = recovery {
                worker.shutdown();
            }
            return Err(err);
        }
    };

    Ok((startup, WorkspaceRuntime { recovery, control }))
}

fn open_main_window(
    state: DocumentWindowState,
    runtime: WorkspaceRuntime,
    initial_title: String,
    smoke_exit_ms: Option<u64>,
    cx: &mut App,
) {
    let bounds = Bounds::centered(
        None,
        size(px(DEFAULT_WINDOW_WIDTH_PX), px(DEFAULT_WINDOW_HEIGHT_PX)),
        cx,
    );
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(initial_title.into()),
            ..Default::default()
        }),
        ..Default::default()
    };

    if let Err(err) = gpui_kit::open_window(options, cx, |_, cx| {
        cx.new(|cx| AppWorkspaceView::new_with_runtime(state, runtime, smoke_exit_ms, cx))
    }) {
        eprintln!("rocx: failed to open Rocx SDI window: {err}");
        cx.quit();
        return;
    }

    cx.activate(true);
}

fn launch_startup_window(
    show_splash: bool,
    state_slot: &Rc<RefCell<Option<(DocumentWindowState, WorkspaceRuntime)>>>,
    initial_title: String,
    smoke_exit_ms: Option<u64>,
    cx: &mut App,
) {
    if show_splash {
        let handoff_slot = Rc::clone(state_slot);
        let handoff_title = initial_title.clone();
        match open_splash_and_handoff(cx, move |cx| {
            if let Some((state, runtime)) = handoff_slot.borrow_mut().take() {
                open_main_window(state, runtime, handoff_title, smoke_exit_ms, cx);
            }
        }) {
            Ok(_) => {
                cx.activate(true);
                return;
            }
            Err(err) => {
                eprintln!("rocx: failed to open splashscreen, opening main window: {err}");
            }
        }
    }

    if let Some((state, runtime)) = state_slot.borrow_mut().take() {
        open_main_window(state, runtime, initial_title, smoke_exit_ms, cx);
    }
}

fn run_headless_probe(
    cli: &CliArgs,
    profile: ProfilePaths,
    settings: DesktopSettings,
    hooks: Arc<dyn EditionHooks>,
    edition: EditionInfo,
) -> Result<(), String> {
    hooks.on_startup(&profile)?;
    let mut fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
    hooks.register_fonts(&mut fonts);
    let format_registry = build_format_registry_with_hooks(hooks.as_ref());
    let sandbox_loader = build_sandbox_loader_with_hooks(hooks.as_ref());
    let mut startup = load_startup_session_with_registries(
        cli,
        &profile,
        &settings,
        None,
        Arc::new(fonts),
        Some(format_registry),
        Some(sandbox_loader),
    )
    .map_err(|err| format!("failed to open startup session: {err}"))?;
    hooks.configure_session(&mut startup.session);
    let window_state = DocumentWindowState::from_startup(
        startup.session,
        profile,
        settings,
        startup.template_update,
        startup.sandbox_active,
    )
    .with_edition(edition)
    .with_edition_hooks(hooks);
    println!(
        "rocx probe: format={} dirty={} requires_save_as={} edition={}",
        window_state.session.lifecycle().opened_format.as_str(),
        window_state.is_dirty(),
        window_state.session.requires_save_as(),
        edition.id
    );
    Ok(())
}

/// Runs the native Windows and macOS SDI desktop entrypoint with the supplied [`DesktopAppConfig`].
pub fn run_desktop_app(config: DesktopAppConfig) {
    let edition = config.edition();
    let cli = match parse_cli_args(std::env::args()) {
        Ok(args) => args,
        Err(err) => {
            eprintln!("{}: {err}", edition.binary_name);
            std::process::exit(1);
        }
    };

    let profile = match ProfilePaths::from_cli_or_default_for_app(
        cli.profile_dir.as_deref(),
        edition.profile_dir_name,
    ) {
        Ok(profile) => profile,
        Err(err) => {
            eprintln!(
                "{}: failed to resolve profile dir: {err}",
                edition.binary_name
            );
            std::process::exit(1);
        }
    };

    let settings = match profile.ensure_initialized() {
        Ok(settings) => settings,
        Err(err) => {
            eprintln!(
                "{}: failed to initialize profile: {err}",
                edition.binary_name
            );
            std::process::exit(1);
        }
    };

    let crash_notifier = crate::crash_notice::build_desktop_crash_notifier(
        crate::crash_notice::DesktopCrashNoticeConfig {
            edition_display_name: edition.display_name.to_owned(),
            recovery_dir: profile.recovery_dir(),
            autorecover_enabled: is_autorecover_allowed(&cli, &profile),
            autorecover_interval_secs: rocx_recovery::DEFAULT_AUTORECOVER_INTERVAL_SECS,
            show_native_dialog: crate::crash_notice::should_show_crash_dialog(&cli),
        },
    );
    rocx_recovery::install_panic_hook_with_notifier(
        rocx_recovery::CrashReporterConfig {
            crash_dir: profile.crashes_dir(),
            app_name: edition.binary_name.to_owned(),
            app_version: config.app_version.to_owned(),
        },
        Some(crash_notifier),
    );

    if cli.headless_probe {
        if let Err(err) = run_headless_probe(
            &cli,
            profile,
            settings,
            Arc::clone(&config.hooks),
            edition,
        ) {
            eprintln!("{}: {err}", edition.binary_name);
            std::process::exit(1);
        }
        return;
    }

    let startup_fonts = FontRegistry::new(DiscoveryMode::BundledAndSystem);
    let (startup, runtime) = match prepare_startup_with_hooks(
        &cli,
        &profile,
        &settings,
        startup_fonts,
        config.hooks.as_ref(),
    ) {
        Ok(res) => res,
        Err(err) => {
            eprintln!("{}: {err}", edition.binary_name);
            std::process::exit(1);
        }
    };

    let mut window_state = DocumentWindowState::from_startup(
        startup.session,
        profile,
        settings,
        startup.template_update,
        startup.sandbox_active,
    )
    .with_edition(edition)
    .with_edition_hooks(Arc::clone(&config.hooks));
    window_state.chrome.start_screen.visible =
        crate::ui::start_screen::should_open_start_screen_on_launch(&cli, &window_state.settings);
    if crate::ui::dialogs::onboarding_dialog::should_open_onboarding_on_launch(
        &cli,
        &window_state.settings,
    ) {
        window_state.chrome.active_dialog = crate::state::ActiveDialog::OnboardingWizard;
    }

    let show_splash = cli.should_show_splash();
    let smoke_exit_ms = cli.smoke_exit_ms;
    let initial_dir = match window_state.session.direction() {
        rocx_i18n::TextDirection::Ltr => LayoutDirection::Ltr,
        rocx_i18n::TextDirection::Rtl => LayoutDirection::Rtl,
    };
    let initial_theme_pref = window_state.session.ui_theme_preference();
    let initial_title = window_state.window_title();
    let base_sdi_spec = sdi_spec_from_state(&window_state);
    spawn_sdi_windows_for_paths(&base_sdi_spec, &cli.extra_open_paths);

    let state_slot = Rc::new(RefCell::new(Some((window_state, runtime))));
    let app = gpui_kit::application().with_assets(RocxAssets);
    let url_sdi_spec = base_sdi_spec;
    app.on_open_urls(move |urls| {
        let paths = decode_open_urls_batch(&urls);
        spawn_sdi_windows_for_paths(&url_sdi_spec, &paths);
    });
    app.run(move |cx: &mut App| {
        gpui_kit::init(cx);
        crate::ui::theme::install_euro_office_theme(cx);
        crate::ui::theme::apply_ui_theme_preference(initial_theme_pref, cx);
        initial_dir.set_global(cx);
        cx.bind_keys([
            KeyBinding::new("ctrl-q", Quit, None),
            KeyBinding::new("cmd-q", Quit, None),
        ]);
        cx.on_action(|_: &Quit, cx| {
            request_close_all_windows_or_quit(cx);
        });
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        launch_startup_window(show_splash, &state_slot, initial_title, smoke_exit_ms, cx);
    });
}

fn decode_open_urls_batch(urls: &[String]) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for raw in urls.iter().take(MAX_CLI_ARGS) {
        let path = decode_file_uri(raw).or_else(|| {
            if raw.is_empty() || raw.contains('\0') || raw.contains("://") {
                None
            } else {
                Some(PathBuf::from(raw))
            }
        });
        if let Some(p) = path
            && !paths.contains(&p)
        {
            paths.push(p);
        }
    }
    paths
}

fn sdi_specs_for_paths(base: &SdiLaunchSpec, paths: &[PathBuf]) -> Vec<SdiLaunchSpec> {
    paths
        .iter()
        .take(MAX_CLI_ARGS)
        .map(|path| SdiLaunchSpec {
            open_path: Some(path.clone()),
            new_from_template: None,
            edit_template: false,
            ..base.clone()
        })
        .collect()
}

fn spawn_sdi_windows_for_paths(base: &SdiLaunchSpec, paths: &[PathBuf]) {
    for spec in sdi_specs_for_paths(base, paths) {
        if let Err(err) = spawn_sdi_window(&spec) {
            eprintln!("rocx: failed to open SDI window: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::{SystemTime, UNIX_EPOCH};

    use rocx_commands::{CommandRequest, EditorSession};
    use rocx_contracts::{CommandId, EditionInfo};
    use rocx_fonts::{DiscoveryMode, FontRegistry};
    use rocx_io::FormatRegistry;

    use super::{
        CommunityHooks, DesktopAppConfig, EditionHooks, prepare_startup_with_hooks,
        prepare_startup_with_runtime, run_headless_probe,
    };
    use crate::cli::CliArgs;
    use crate::profile::ProfilePaths;
    use crate::state::{ActiveDialog, DocumentWindowState, PendingLifecycleAction};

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

        fn configure_sandbox_loader(
            &self,
            loader: &mut rocx_sandbox::SandboxedDocumentLoader,
        ) {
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
                "configure_sandbox_loader",
                "configure_session",
            ]
        );
        assert!(
            format!("{:?}", startup.session.sandbox_loader()).contains("hooked-worker.exe")
        );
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
            open_path: None,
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
            specs[0].open_path,
            Some(std::path::PathBuf::from("/tmp/Letter One.docx"))
        );
        assert_eq!(specs[0].new_from_template, None);
        assert!(!specs[0].edit_template);
        assert_eq!(specs[0].locale, Some(rocx_i18n::Locale::De));
        assert!(specs[0].confined);
    }
}
