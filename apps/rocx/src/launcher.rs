#![forbid(unsafe_code)]

//! Configurable desktop application launcher and open-core edition extension hooks.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::LayoutDirection;
use gpui_kit::{
    App, AppContext as _, Bounds, KeyBinding, TitlebarOptions, Window, WindowBounds, WindowOptions,
    actions, px, size,
};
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
    DesktopSettings, ProfilePaths, ProfilePathsDesktopExt as _, StartupLoadResult,
    build_startup_sandbox, load_startup_session_with_registries,
};
use crate::recovery_bridge::{RecoveryCoordinator, recovery_dir_allowed_by_sandbox};
use crate::state::DocumentWindowState;
use crate::ui::splash::open_splash_and_handoff;
use crate::ui::{AppWorkspaceView, WorkspaceRuntime, request_close_all_windows_or_quit};

pub use rocx_app_core::edition::{
    CommunityHooks, EditionActionCategory, EditionActionChrome, EditionActionCommand,
    EditionActionContext, EditionActionDescriptor, EditionActionField, EditionActionMenu,
    EditionActionOutcome, EditionActionResult, EditionActionResultItem,
    EditionDocumentPropertyField, EditionFieldDragPayload, EditionFieldKind, EditionFieldRegexHelp,
    EditionFieldVisibilityRule, EditionHighlightRange, EditionHooks, EditionHostDialog,
    EditionHostPanel, EditionHostTarget, EditionLicensePrompt, EditionRadioOption,
    EditionResultAction, EditionSelectOption, EditionSidePanelDescriptor, EditionSidePanelDragItem,
    EditionSidePanelEffect, EditionSidePanelItemAction, EditionSidePanelListItem,
    EditionSidePanelOutcome, EditionSidePanelSection, EditionSidePanelSectionKind,
    EditionSidePanelToolbarItem, EditionStatusBadge, EditionWorkspaceContext,
};

actions!(rocx_app, [Quit]);

/// Callback invoked when clicking an edition-supplied UI action button or status badge.
pub type EditionActionDispatcher = Rc<dyn Fn(String, &mut Window, &mut App)>;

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
    hooks.configure_security_providers(registry.security_providers_mut());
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

fn resolve_workspace_for_launch(
    cli: &CliArgs,
    profile: &ProfilePaths,
    global_settings: &DesktopSettings,
    hooks: &dyn EditionHooks,
) -> (
    DesktopSettings,
    Option<crate::state::ActiveWorkspaceState>,
    Option<(crate::state::StatusBannerKind, String)>,
) {
    let Some(ws_path) = cli.workspace.as_deref() else {
        return (global_settings.clone(), None, None);
    };
    match hooks.resolve_workspace_startup(profile, ws_path) {
        Ok(Some(ctx)) => {
            let effective = crate::profile::merge_workspace_settings(
                global_settings,
                &ctx.settings_overrides,
                ctx.document_library.as_ref(),
            );
            let active = crate::state::ActiveWorkspaceState {
                path: ctx.workspace_path,
                id: ctx.workspace_id,
                display_name: ctx.display_name,
                thumbnails_dir: ctx.thumbnails_dir,
                global_baseline: global_settings.clone(),
                current_overrides: ctx.settings_overrides,
            };
            (effective, Some(active), None)
        }
        Ok(None) => (
            global_settings.clone(),
            None,
            Some((
                crate::state::StatusBannerKind::Warning,
                format!(
                    "Workspace `{}` is not supported in this edition; using global settings.",
                    ws_path.display()
                ),
            )),
        ),
        Err(err) => (
            global_settings.clone(),
            None,
            Some((
                crate::state::StatusBannerKind::Error,
                format!(
                    "Unable to open workspace `{}`: {err}. Using global settings.",
                    ws_path.display()
                ),
            )),
        ),
    }
}

/// Runs [`EditionHooks`] startup, font registration, session loading, and runtime initialization.
pub fn prepare_startup_with_hooks(
    cli: &CliArgs,
    profile: &ProfilePaths,
    settings: &DesktopSettings,
    font_registry: FontRegistry,
    hooks: &dyn EditionHooks,
) -> Result<(StartupLoadResult, WorkspaceRuntime), String> {
    hooks.on_startup(profile)?;
    prepare_startup_with_hooks_after_init(cli, profile, settings, font_registry, hooks)
}

fn prepare_startup_with_hooks_after_init(
    cli: &CliArgs,
    profile: &ProfilePaths,
    settings: &DesktopSettings,
    mut font_registry: FontRegistry,
    hooks: &dyn EditionHooks,
) -> Result<(StartupLoadResult, WorkspaceRuntime), String> {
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
    let mut effective = cli.clone();
    if cli.open_path.is_none()
        && let Some(path) = hooks.mandatory_template()
    {
        effective.new_from_template = Some(path);
    }
    let cli = &effective;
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

    if cli.open_path.is_none()
        && let Err(err) = hooks.prepare_new_document(&mut startup.session)
    {
        if let Some(worker) = recovery {
            worker.shutdown();
        }
        return Err(err);
    }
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
) -> gpui_kit::Task<()> {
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

    let open_task = gpui_kit::open_window(options, cx, move |_, cx| {
        cx.new(|cx| AppWorkspaceView::new_with_runtime(state, runtime, smoke_exit_ms, cx))
    });
    cx.spawn(async move |cx| match open_task.await {
        Ok(_) => {
            cx.update(|app| app.activate(true));
        }
        Err(err) => {
            eprintln!("rocx: failed to open Rocx SDI window: {err}");
            cx.update(|app| app.quit());
        }
    })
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
        let fallback_slot = Rc::clone(state_slot);
        let handoff_title = initial_title.clone();
        let fallback_title = initial_title.clone();
        let splash_task = open_splash_and_handoff(cx, move |cx| {
            if let Some((state, runtime)) = handoff_slot.borrow_mut().take() {
                open_main_window(state, runtime, handoff_title, smoke_exit_ms, cx)
            } else {
                gpui_kit::Task::ready(())
            }
        });
        cx.spawn(async move |cx| match splash_task.await {
            Ok(_) => {
                cx.update(|app| app.activate(true));
            }
            Err(err) => {
                eprintln!("rocx: failed to open splashscreen, opening main window: {err}");
                let fallback = cx.update(|app| {
                    fallback_slot.borrow_mut().take().map(|(state, runtime)| {
                        open_main_window(state, runtime, fallback_title, smoke_exit_ms, app)
                    })
                });
                if let Some(task) = fallback {
                    task.await;
                }
            }
        })
        .detach();
        return;
    }

    if let Some((state, runtime)) = state_slot.borrow_mut().take() {
        open_main_window(state, runtime, initial_title, smoke_exit_ms, cx).detach();
    }
}

fn run_headless_probe(
    cli: &CliArgs,
    profile: ProfilePaths,
    global_settings: DesktopSettings,
    hooks: Arc<dyn EditionHooks>,
    edition: EditionInfo,
) -> Result<(), String> {
    hooks.on_startup(&profile)?;
    let (settings, active_ws, _ws_notice) =
        resolve_workspace_for_launch(cli, &profile, &global_settings, hooks.as_ref());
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
    let mut window_state = DocumentWindowState::from_startup(
        startup.session,
        profile,
        settings,
        startup.template_update,
        startup.sandbox_active,
    )
    .with_edition(edition)
    .with_edition_hooks(hooks);
    if let Some(ws) = active_ws {
        window_state = window_state.with_active_workspace(ws);
    }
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
        if let Err(err) =
            run_headless_probe(&cli, profile, settings, Arc::clone(&config.hooks), edition)
        {
            eprintln!("{}: {err}", edition.binary_name);
            std::process::exit(1);
        }
        return;
    }

    if let Err(err) = config.hooks.on_startup(&profile) {
        eprintln!("{}: {err}", edition.binary_name);
        std::process::exit(1);
    }
    let (settings, active_ws, ws_notice) =
        resolve_workspace_for_launch(&cli, &profile, &settings, config.hooks.as_ref());
    let startup_fonts = FontRegistry::new(DiscoveryMode::BundledAndSystem);
    let (startup, runtime) = match prepare_startup_with_hooks_after_init(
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
    if let Some(ws) = active_ws {
        window_state = window_state.with_active_workspace(ws);
    }
    if let Some((kind, notice)) = ws_notice {
        window_state.chrome.set_status_banner(kind, notice);
    }
    window_state.check_updates_on_startup =
        window_state.chrome.updates_enabled && cli.should_check_updates_on_startup();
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
            open_as_copy: None,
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
mod tests;
