#![forbid(unsafe_code)]

//! Abstract OS backend trait and install/uninstall option/status data models.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::catalog::{AssociationSelection, InstallIdentity};
use crate::error::InstallError;
use crate::manifest::InstallScope;
use crate::payload::PayloadSource;

/// Target desktop operating system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlatformKind {
    Windows,
    Linux,
    Macos,
}

impl PlatformKind {
    /// Returns the compiled host [`PlatformKind`].
    #[must_use]
    pub const fn current() -> Self {
        if cfg!(windows) {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::Macos
        } else {
            Self::Linux
        }
    }

    /// Returns lowercase OS name (`"windows"`, `"linux"`, `"macos"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::Macos => "macos",
        }
    }
}

/// Resolved OS-standard paths for a given [`InstallScope`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallPaths {
    /// Root application installation directory (for example `%LOCALAPPDATA%\Programs\Rocx` or `~/Applications/Rocx.app`).
    pub install_dir: PathBuf,
    /// Directory where CLI symlinks/executables are exposed on `PATH` (for example `~/.local/bin`).
    pub cli_link_dir: PathBuf,
    /// User/system Desktop directory for optional Desktop shortcuts.
    pub desktop_dir: Option<PathBuf>,
    /// Start Menu / Applications launcher directory.
    pub applications_dir: Option<PathBuf>,
    /// Per-user Rocx profile directory (`%APPDATA%\Rocx`, `~/Library/Application Support/Rocx`, `~/.local/share/Rocx`).
    pub profile_dir: Option<PathBuf>,
}

/// Options passed to [`crate::InstallEngine::install`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallOptions {
    /// Per-user or system-wide scope.
    pub scope: InstallScope,
    /// Optional explicit installation directory overriding the platform default.
    pub install_dir: Option<PathBuf>,
    /// Optional document-type associations to register (empty registers none).
    pub associations: AssociationSelection,
    /// Whether to add the CLI directory to `PATH` (or create CLI symlinks on POSIX).
    pub add_to_path: bool,
    /// Whether to create a Desktop shortcut (in addition to Start Menu / `.desktop`).
    pub desktop_shortcut: bool,
    /// Where to read binaries and assets from.
    pub payload: PayloadSource,
    /// Simulate validation and report planned actions without mutating the OS.
    pub dry_run: bool,
}

/// Options passed to [`crate::InstallEngine::modify_associations`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModifyAssociationsOptions {
    /// Target scope (`User` or `System`).
    pub scope: InstallScope,
    /// Optional explicit installation directory.
    pub install_dir: Option<PathBuf>,
    /// Optional explicit path to the running `rocx` binary (used by in-app Settings).
    pub desktop_exe_override: Option<PathBuf>,
    /// Desired set of registered document formats.
    pub associations: AssociationSelection,
    /// Simulate validation without mutating the OS.
    pub dry_run: bool,
}

/// Options passed to [`crate::InstallEngine::uninstall`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallOptions {
    /// Target scope (`User` or `System`).
    pub scope: InstallScope,
    /// Optional explicit installation directory.
    pub install_dir: Option<PathBuf>,
    /// Remove user profile settings/templates/recovery (`false` by default).
    pub purge_profile: bool,
    /// Simulate validation without mutating the OS.
    pub dry_run: bool,
}

/// Structured progress event emitted during installation or uninstallation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallProgressEvent {
    /// One-based step index.
    pub step: u8,
    /// Total number of steps.
    pub total_steps: u8,
    /// Human-readable phase summary.
    pub message: String,
    /// Optional active item detail (for example a relative file path).
    #[serde(default)]
    pub detail: Option<String>,
    /// Optional number of items completed in the current step.
    #[serde(default)]
    pub items_done: Option<u64>,
    /// Optional total number of items in the current step.
    #[serde(default)]
    pub items_total: Option<u64>,
}

impl InstallProgressEvent {
    /// Creates a phase-level progress event with no item breakdown.
    #[must_use]
    pub fn phase(step: u8, total_steps: u8, message: impl Into<String>) -> Self {
        Self {
            step,
            total_steps,
            message: message.into(),
            detail: None,
            items_done: None,
            items_total: None,
        }
    }

    /// Attaches intra-phase item progress and detail text to this event.
    #[must_use]
    pub fn with_item_progress(mut self, done: u64, total: u64, detail: impl Into<String>) -> Self {
        self.items_done = Some(done);
        self.items_total = Some(total);
        self.detail = Some(detail.into());
        self
    }

    /// Computes combined phase and intra-phase progress clamped to `0.0..=1.0`.
    #[must_use]
    pub fn fraction(&self) -> f32 {
        if self.total_steps == 0 {
            return 0.0;
        }
        let total_steps = f32::from(self.total_steps);
        let phase_base = f32::from(self.step.saturating_sub(1)) / total_steps;
        let intra = match (self.items_done, self.items_total) {
            (Some(done), Some(total)) if total > 0 => {
                (done.min(total) as f32 / total as f32) / total_steps
            }
            _ => 0.0,
        };
        (phase_base + intra).clamp(0.0, 1.0)
    }
}

/// Outcome returned by [`SystemBackend::apply_associations`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AssociationApplyOutcome {
    /// Updated map of prior OS handlers saved for rollback/uninstall.
    pub previous_handlers: BTreeMap<String, Option<String>>,
    /// Non-fatal OS notes (for example Windows Default Apps confirmation guidance).
    pub notes: Vec<String>,
    /// `true` on Windows when existing `UserChoice` defaults require user confirmation in Settings.
    pub requires_os_default_apps_confirmation: bool,
}

/// Current installation and association status reported by [`crate::InstallEngine::query_status`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallStatus {
    /// Host or backend platform.
    pub platform: PlatformKind,
    /// Queried scope.
    pub scope: InstallScope,
    /// Whether an existing installation (manifest or desktop binary) is present.
    pub installed: bool,
    /// Installed version if recorded in `install-manifest.json`.
    pub installed_version: Option<String>,
    /// Resolved installation directory.
    pub install_dir: PathBuf,
    /// Resolved desktop executable path.
    pub desktop_exe: PathBuf,
    /// Whether `install-manifest.json` was found.
    pub manifest_present: bool,
    /// Currently registered format IDs (`"docx"`, `"dotx"`, ...).
    pub registered_formats: Vec<String>,
    /// Whether PATH integration is currently enabled in manifest.
    pub path_added: bool,
}

/// Execution report returned by install, modify-associations, and uninstall operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallReport {
    /// Platform targeted.
    pub platform: PlatformKind,
    /// Scope targeted.
    pub scope: InstallScope,
    /// Whether this was a dry-run simulation.
    pub dry_run: bool,
    /// Installation directory targeted.
    pub install_dir: PathBuf,
    /// Number of payload files installed or removed.
    pub files_affected: usize,
    /// Document format IDs currently registered after the operation.
    pub registered_formats: Vec<String>,
    /// `true` if Windows Default Apps Settings should be offered to confirm defaults.
    pub requires_os_default_apps_confirmation: bool,
    /// Informational notes or dry-run summaries.
    pub notes: Vec<String>,
}

/// OS abstraction layer enabling deterministic testing across Windows, Linux, and macOS.
pub trait SystemBackend: Send + Sync {
    /// Returns the OS platform handled by this backend.
    fn platform(&self) -> PlatformKind;

    /// Resolves OS-standard install, CLI link, shortcut, and profile directories for `scope`.
    fn default_paths(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
    ) -> Result<InstallPaths, InstallError>;

    /// Returns descriptions of any running Rocx processes locking `install_dir`.
    fn running_processes_in_dir(
        &self,
        identity: &InstallIdentity,
        install_dir: &Path,
    ) -> Result<Vec<String>, InstallError>;

    /// Returns the installed desktop executable path inside `install_dir`.
    fn desktop_executable_path(&self, identity: &InstallIdentity, install_dir: &Path) -> PathBuf;

    /// Returns the installed CLI executable path inside `install_dir`.
    fn cli_executable_path(&self, identity: &InstallIdentity, install_dir: &Path) -> PathBuf;

    /// Creates OS shortcuts (Start Menu / Desktop `.lnk` on Windows, CLI symlinks on POSIX).
    fn create_shortcuts_and_links(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        install_dir: &Path,
        desktop_shortcut: bool,
    ) -> Result<Vec<PathBuf>, InstallError>;

    /// Removes previously created OS shortcuts and CLI symlinks.
    fn remove_shortcuts_and_links(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        install_dir: &Path,
        recorded: &[PathBuf],
    ) -> Result<(), InstallError>;

    /// Adds or removes `cli_dir` in the user/system `PATH` environment configuration.
    fn update_path(
        &self,
        scope: InstallScope,
        cli_dir: &Path,
        add: bool,
    ) -> Result<bool, InstallError>;

    /// Registers `selection` document types with the OS for `desktop_exe`.
    fn apply_associations(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        install_dir: &Path,
        desktop_exe: &Path,
        selection: &AssociationSelection,
        previous_handlers: &BTreeMap<String, Option<String>>,
    ) -> Result<AssociationApplyOutcome, InstallError>;

    /// Unregisters Rocx document types and restores `previous_handlers` where possible.
    fn remove_associations(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        install_dir: &Path,
        previous_handlers: &BTreeMap<String, Option<String>>,
    ) -> Result<(), InstallError>;

    /// Queries currently registered Rocx document formats from the OS.
    fn query_registered_associations(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        desktop_exe: &Path,
    ) -> Result<AssociationSelection, InstallError>;

    /// Registers OS Add/Remove Programs uninstall metadata (no-op on POSIX).
    fn register_uninstall_entry(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        install_dir: &Path,
        estimated_kb: u64,
    ) -> Result<(), InstallError>;

    /// Removes OS Add/Remove Programs uninstall metadata (no-op on POSIX).
    fn remove_uninstall_entry(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
    ) -> Result<(), InstallError>;

    /// Opens the OS Default Apps / File Associations settings page if supported.
    fn open_os_default_apps_settings(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
    ) -> Result<(), InstallError>;

    /// Schedules deletion of the currently running installer binary after process exit.
    fn schedule_self_delete(&self, path: &Path) -> Result<(), InstallError>;
}

#[cfg(test)]
mod tests {
    use super::InstallProgressEvent;

    #[test]
    fn progress_event_phase_and_item_helpers_set_fields() {
        let ev = InstallProgressEvent::phase(2, 5, "Installing files").with_item_progress(
            3,
            6,
            "bin/rocx.exe",
        );
        assert_eq!(ev.step, 2);
        assert_eq!(ev.total_steps, 5);
        assert_eq!(ev.message, "Installing files");
        assert_eq!(ev.items_done, Some(3));
        assert_eq!(ev.items_total, Some(6));
        assert_eq!(ev.detail.as_deref(), Some("bin/rocx.exe"));
    }

    #[test]
    fn progress_event_fraction_combines_phase_and_intra_phase_progress() {
        let start = InstallProgressEvent::phase(1, 5, "Preparing");
        assert!((start.fraction() - 0.0).abs() < 1e-6);

        let mid_step_one =
            InstallProgressEvent::phase(1, 5, "Extracting").with_item_progress(2, 4, "a.exe");
        assert!((mid_step_one.fraction() - 0.1).abs() < 1e-6);

        let mid_step_two =
            InstallProgressEvent::phase(2, 5, "Installing").with_item_progress(1, 2, "b.exe");
        assert!((mid_step_two.fraction() - 0.3).abs() < 1e-6);

        let complete =
            InstallProgressEvent::phase(5, 5, "Done").with_item_progress(1, 1, "manifest.json");
        assert!((complete.fraction() - 1.0).abs() < 1e-6);
    }

    #[test]
    fn progress_event_fraction_handles_edge_cases() {
        let zero_steps = InstallProgressEvent::phase(1, 0, "Unknown").with_item_progress(1, 1, "x");
        assert_eq!(zero_steps.fraction(), 0.0);

        let zero_step = InstallProgressEvent::phase(0, 4, "Init");
        assert_eq!(zero_step.fraction(), 0.0);

        let zero_total = InstallProgressEvent::phase(2, 4, "Copy").with_item_progress(5, 0, "x");
        assert!((zero_total.fraction() - 0.25).abs() < 1e-6);

        let overflow_done =
            InstallProgressEvent::phase(2, 4, "Copy").with_item_progress(99, 10, "x");
        assert!((overflow_done.fraction() - 0.5).abs() < 1e-6);

        let past_last_step = InstallProgressEvent::phase(9, 4, "Done");
        assert_eq!(past_last_step.fraction(), 1.0);
    }

    #[test]
    fn progress_event_serde_defaults_optional_fields() {
        let legacy_json = r#"{"step":2,"total_steps":4,"message":"Working"}"#;
        let parsed: InstallProgressEvent =
            serde_json::from_str(legacy_json).expect("deserialize legacy progress event");
        assert_eq!(parsed.step, 2);
        assert_eq!(parsed.total_steps, 4);
        assert_eq!(parsed.message, "Working");
        assert_eq!(parsed.detail, None);
        assert_eq!(parsed.items_done, None);
        assert_eq!(parsed.items_total, None);
    }
}
