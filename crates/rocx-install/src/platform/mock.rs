#![forbid(unsafe_code)]

//! Deterministic in-memory OS backend for testing Windows, Linux, and macOS flows on any host OS.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::backend::{AssociationApplyOutcome, InstallPaths, PlatformKind, SystemBackend};
use crate::catalog::{ASSOCIATION_CATALOG, AssociationSelection, InstallIdentity, spec_for_format};
use crate::error::InstallError;
use crate::manifest::InstallScope;

/// Simulated OS state tracked by [`MockBackend`].
#[derive(Debug, Default)]
pub struct MockOsState {
    /// Simulated running process names inside install dirs.
    pub running_processes: Vec<String>,
    /// Simulated registered document formats per scope.
    pub registered_formats: BTreeMap<String, BTreeSet<String>>,
    /// Simulated prior default handlers before Rocx claimed them.
    pub prior_handlers: BTreeMap<String, Option<String>>,
    /// Simulated `PATH` entries per scope.
    pub path_entries: BTreeSet<PathBuf>,
    /// Simulated shortcuts/symlinks created.
    pub shortcuts: BTreeSet<PathBuf>,
    /// Simulated Add/Remove Programs entries.
    pub uninstall_entries: BTreeMap<String, PathBuf>,
    /// Whether `open_os_default_apps_settings` was triggered.
    pub default_apps_opened: bool,
    /// Self-delete scheduled paths.
    pub scheduled_self_deletes: Vec<PathBuf>,
    /// Fault injection: fail `apply_associations` when `true`.
    pub fail_apply_associations: bool,
    /// Fault injection: fail `create_shortcuts_and_links` when `true`.
    pub fail_shortcuts: bool,
}

/// Cross-platform mock [`SystemBackend`] sharing inspectable [`MockOsState`].
#[derive(Debug, Clone)]
pub struct MockBackend {
    platform: PlatformKind,
    root: PathBuf,
    /// Inspectable simulated OS state.
    pub state: Arc<Mutex<MockOsState>>,
}

impl MockBackend {
    /// Creates a mock backend simulating `platform` rooted under `root`.
    #[must_use]
    pub fn new(platform: PlatformKind, root: PathBuf) -> Self {
        Self {
            platform,
            root,
            state: Arc::new(Mutex::new(MockOsState::default())),
        }
    }
}

impl SystemBackend for MockBackend {
    fn platform(&self) -> PlatformKind {
        self.platform
    }

    fn default_paths(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
    ) -> Result<InstallPaths, InstallError> {
        let scope_dir = self.root.join(scope.as_str());
        let install_dir = match self.platform {
            PlatformKind::Windows => scope_dir.join("Programs").join(&identity.app_folder_name),
            PlatformKind::Linux => scope_dir.join("lib").join(identity.edition.binary_name),
            PlatformKind::Macos => scope_dir
                .join("Applications")
                .join(identity.macos_bundle_dir_name()),
        };
        let cli_link_dir = match self.platform {
            PlatformKind::Windows => install_dir.clone(),
            PlatformKind::Linux | PlatformKind::Macos => scope_dir.join("bin"),
        };
        Ok(InstallPaths {
            install_dir,
            cli_link_dir,
            desktop_dir: Some(scope_dir.join("Desktop")),
            applications_dir: Some(scope_dir.join("ApplicationsMenu")),
            profile_dir: Some(
                self.root
                    .join("profile")
                    .join(identity.edition.profile_dir_name),
            ),
        })
    }

    fn running_processes_in_dir(
        &self,
        _identity: &InstallIdentity,
        _install_dir: &Path,
    ) -> Result<Vec<String>, InstallError> {
        Ok(self.state.lock().unwrap().running_processes.clone())
    }

    fn desktop_executable_path(&self, identity: &InstallIdentity, install_dir: &Path) -> PathBuf {
        match self.platform {
            PlatformKind::Windows => install_dir.join(identity.desktop_exe_name(true)),
            PlatformKind::Linux => install_dir.join(identity.desktop_exe_name(false)),
            PlatformKind::Macos => install_dir
                .join("Contents")
                .join("MacOS")
                .join(identity.desktop_exe_name(false)),
        }
    }

    fn cli_executable_path(&self, identity: &InstallIdentity, install_dir: &Path) -> PathBuf {
        match self.platform {
            PlatformKind::Windows => install_dir.join(identity.cli_exe_name(true)),
            PlatformKind::Linux => install_dir.join(identity.cli_exe_name(false)),
            PlatformKind::Macos => install_dir
                .join("Contents")
                .join("MacOS")
                .join(identity.cli_exe_name(false)),
        }
    }

    fn create_shortcuts_and_links(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        install_dir: &Path,
        desktop_shortcut: bool,
    ) -> Result<Vec<PathBuf>, InstallError> {
        let mut st = self.state.lock().unwrap();
        if st.fail_shortcuts {
            return Err(InstallError::Platform("injected shortcut error".to_owned()));
        }
        let scope_dir = self.root.join(scope.as_str());
        let mut created = Vec::new();
        let primary = match self.platform {
            PlatformKind::Windows => scope_dir
                .join("ApplicationsMenu")
                .join(format!("{}.lnk", identity.edition.display_name)),
            PlatformKind::Linux => scope_dir
                .join("ApplicationsMenu")
                .join(identity.linux_desktop_filename()),
            PlatformKind::Macos => scope_dir.join("bin").join(identity.cli_exe_name(false)),
        };
        st.shortcuts.insert(primary.clone());
        created.push(primary);
        if desktop_shortcut {
            let desktop = scope_dir
                .join("Desktop")
                .join(format!("{}.lnk", identity.edition.display_name));
            st.shortcuts.insert(desktop.clone());
            created.push(desktop);
        }
        let _ = install_dir;
        Ok(created)
    }

    fn remove_shortcuts_and_links(
        &self,
        _identity: &InstallIdentity,
        _scope: InstallScope,
        _install_dir: &Path,
        recorded: &[PathBuf],
    ) -> Result<(), InstallError> {
        let mut st = self.state.lock().unwrap();
        for p in recorded {
            st.shortcuts.remove(p);
        }
        Ok(())
    }

    fn update_path(
        &self,
        _scope: InstallScope,
        cli_dir: &Path,
        add: bool,
    ) -> Result<bool, InstallError> {
        let mut st = self.state.lock().unwrap();
        if add {
            st.path_entries.insert(cli_dir.to_path_buf());
            Ok(true)
        } else {
            st.path_entries.remove(cli_dir);
            Ok(false)
        }
    }

    fn apply_associations(
        &self,
        _identity: &InstallIdentity,
        scope: InstallScope,
        _install_dir: &Path,
        _desktop_exe: &Path,
        selection: &AssociationSelection,
        previous_handlers: &BTreeMap<String, Option<String>>,
    ) -> Result<AssociationApplyOutcome, InstallError> {
        let mut st = self.state.lock().unwrap();
        if st.fail_apply_associations {
            return Err(InstallError::Platform(
                "injected association failure".to_owned(),
            ));
        }
        let ids: BTreeSet<String> = selection.format_ids().into_iter().collect();
        st.registered_formats.insert(scope.as_str().to_owned(), ids);
        let mut prev = previous_handlers.clone();
        for spec in selection.specs() {
            prev.entry(spec.id.to_owned())
                .or_insert_with(|| st.prior_handlers.get(spec.id).cloned().flatten());
        }
        Ok(AssociationApplyOutcome {
            previous_handlers: prev,
            notes: Vec::new(),
            requires_os_default_apps_confirmation: self.platform == PlatformKind::Windows
                && !selection.is_empty(),
        })
    }

    fn remove_associations(
        &self,
        _identity: &InstallIdentity,
        scope: InstallScope,
        _install_dir: &Path,
        _previous_handlers: &BTreeMap<String, Option<String>>,
    ) -> Result<(), InstallError> {
        self.state
            .lock()
            .unwrap()
            .registered_formats
            .remove(scope.as_str());
        Ok(())
    }

    fn query_registered_associations(
        &self,
        _identity: &InstallIdentity,
        scope: InstallScope,
        _desktop_exe: &Path,
    ) -> Result<AssociationSelection, InstallError> {
        let st = self.state.lock().unwrap();
        let Some(ids) = st.registered_formats.get(scope.as_str()) else {
            return Ok(AssociationSelection::empty());
        };
        let formats = ASSOCIATION_CATALOG
            .iter()
            .filter(|spec| ids.contains(spec.id))
            .filter_map(|spec| spec_for_format(&spec.format).map(|s| s.format.clone()));
        Ok(AssociationSelection::from_formats(formats))
    }

    fn register_uninstall_entry(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        install_dir: &Path,
        _estimated_kb: u64,
    ) -> Result<(), InstallError> {
        self.state.lock().unwrap().uninstall_entries.insert(
            format!("{}:{}", scope.as_str(), identity.bundle_id),
            install_dir.to_path_buf(),
        );
        Ok(())
    }

    fn remove_uninstall_entry(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
    ) -> Result<(), InstallError> {
        self.state
            .lock()
            .unwrap()
            .uninstall_entries
            .remove(&format!("{}:{}", scope.as_str(), identity.bundle_id));
        Ok(())
    }

    fn open_os_default_apps_settings(
        &self,
        _identity: &InstallIdentity,
        _scope: InstallScope,
    ) -> Result<(), InstallError> {
        self.state.lock().unwrap().default_apps_opened = true;
        Ok(())
    }

    fn schedule_self_delete(&self, path: &Path) -> Result<(), InstallError> {
        self.state
            .lock()
            .unwrap()
            .scheduled_self_deletes
            .push(path.to_path_buf());
        Ok(())
    }
}
