#![forbid(unsafe_code)]

//! Transactional cross-platform installation, upgrade, association management, and uninstall engine.

use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

use crate::backend::{
    InstallOptions, InstallPaths, InstallProgressEvent, InstallReport, InstallStatus,
    ModifyAssociationsOptions, PlatformKind, SystemBackend, UninstallOptions,
};
use crate::catalog::InstallIdentity;
use crate::error::InstallError;
use crate::manifest::{
    INSTALL_MANIFEST_FILENAME, InstallManifest, InstallScope, InstalledFileRecord,
    MANIFEST_SCHEMA_VERSION,
};
use crate::payload::{extract_payload_verified, validate_relative_payload_path};

static STAGING_SEQ: AtomicU64 = AtomicU64::new(1);

/// High-level installation orchestrator parameterized by [`InstallIdentity`] and [`SystemBackend`].
pub struct InstallEngine<B: SystemBackend> {
    identity: InstallIdentity,
    backend: B,
    self_exe_path: Option<PathBuf>,
}

impl<B: SystemBackend> InstallEngine<B> {
    /// Creates a new [`InstallEngine`] using `identity` and `backend`.
    #[must_use]
    pub fn new(identity: InstallIdentity, backend: B) -> Self {
        Self {
            identity,
            backend,
            self_exe_path: std::env::current_exe().ok(),
        }
    }

    /// Overrides the path reported as the currently running installer binary (for tests).
    #[must_use]
    pub fn with_self_exe(mut self, path: Option<PathBuf>) -> Self {
        self.self_exe_path = path;
        self
    }

    /// Returns a reference to the active [`InstallIdentity`].
    #[must_use]
    pub const fn identity(&self) -> &InstallIdentity {
        &self.identity
    }

    /// Returns a reference to the underlying [`SystemBackend`].
    #[must_use]
    pub const fn backend(&self) -> &B {
        &self.backend
    }

    /// Resolves the target [`InstallPaths`] for `scope` and optional `install_dir_override`.
    pub fn resolve_paths(
        &self,
        scope: InstallScope,
        install_dir_override: Option<&Path>,
    ) -> Result<InstallPaths, InstallError> {
        let mut paths = self.backend.default_paths(&self.identity, scope)?;
        if let Some(custom) = install_dir_override {
            validate_install_dir(custom)?;
            paths.install_dir = custom.to_path_buf();
            if self.backend.platform() == PlatformKind::Windows {
                paths.cli_link_dir = custom.to_path_buf();
            }
        } else {
            validate_install_dir(&paths.install_dir)?;
        }
        Ok(paths)
    }

    /// Queries installation and OS association status for `scope`.
    pub fn query_status(
        &self,
        scope: InstallScope,
        install_dir_override: Option<&Path>,
        desktop_exe_override: Option<&Path>,
    ) -> Result<InstallStatus, InstallError> {
        let paths = self.resolve_paths(scope, install_dir_override)?;
        let manifest_path = paths.install_dir.join(INSTALL_MANIFEST_FILENAME);
        let manifest = InstallManifest::load_optional(&manifest_path)?;
        let desktop_exe = match desktop_exe_override {
            Some(p) => p.to_path_buf(),
            None => self
                .backend
                .desktop_executable_path(&self.identity, &paths.install_dir),
        };
        let os_selection =
            self.backend
                .query_registered_associations(&self.identity, scope, &desktop_exe)?;
        let registered_formats = if !os_selection.is_empty() {
            os_selection.format_ids()
        } else if let Some(ref m) = manifest {
            m.registered_formats.clone()
        } else {
            Vec::new()
        };

        let installed = manifest.is_some() || desktop_exe.is_file();
        Ok(InstallStatus {
            platform: self.backend.platform(),
            scope,
            installed,
            installed_version: manifest.as_ref().map(|m| m.version.clone()),
            install_dir: paths.install_dir,
            desktop_exe,
            manifest_present: manifest.is_some(),
            registered_formats,
            path_added: manifest.as_ref().is_some_and(|m| m.path_added),
        })
    }

    /// Installs or upgrades Rocx into the target directory and optionally registers document types.
    pub fn install(
        &self,
        opts: &InstallOptions,
        progress: &mut dyn FnMut(InstallProgressEvent),
    ) -> Result<InstallReport, InstallError> {
        let paths = self.resolve_paths(opts.scope, opts.install_dir.as_deref())?;
        let install_dir = &paths.install_dir;
        ensure_no_running_processes(&self.backend, &self.identity, install_dir)?;

        let total_steps = 5u8;
        emit_progress(progress, 1, total_steps, "Preparing installation directory");
        if opts.dry_run {
            return self.dry_run_install(opts, install_dir);
        }

        let manifest_path = install_dir.join(INSTALL_MANIFEST_FILENAME);
        let prev_manifest = InstallManifest::load_optional(&manifest_path)?;
        let (staging_dir, backup_dir) = create_staging_and_backup_dirs(install_dir)?;

        let result = self.execute_install_transaction(
            opts,
            &paths,
            prev_manifest.as_ref(),
            &staging_dir,
            &backup_dir,
            progress,
        );
        let _ = fs::remove_dir_all(&staging_dir);
        if result.is_ok() {
            let _ = fs::remove_dir_all(&backup_dir);
        }
        result
    }

    fn dry_run_install(
        &self,
        opts: &InstallOptions,
        install_dir: &Path,
    ) -> Result<InstallReport, InstallError> {
        let format_ids = opts.associations.format_ids();
        let mut notes = vec![format!(
            "Dry run: would install Rocx {} ({}) to {}",
            self.identity.version,
            opts.scope.as_str(),
            install_dir.display()
        )];
        if !format_ids.is_empty() {
            notes.push(format!(
                "Dry run: would register formats: {}",
                format_ids.join(", ")
            ));
        }
        if opts.add_to_path {
            notes.push("Dry run: would configure PATH / CLI link".to_owned());
        }
        Ok(InstallReport {
            platform: self.backend.platform(),
            scope: opts.scope,
            dry_run: true,
            install_dir: install_dir.to_path_buf(),
            files_affected: 0,
            registered_formats: format_ids,
            requires_os_default_apps_confirmation: self.backend.platform() == PlatformKind::Windows
                && !opts.associations.is_empty(),
            notes,
        })
    }

    fn execute_install_transaction(
        &self,
        opts: &InstallOptions,
        paths: &InstallPaths,
        prev_manifest: Option<&InstallManifest>,
        staging_dir: &Path,
        backup_dir: &Path,
        progress: &mut dyn FnMut(InstallProgressEvent),
    ) -> Result<InstallReport, InstallError> {
        let install_dir = &paths.install_dir;
        let mut files =
            extract_payload_verified(&opts.payload, staging_dir, self.self_exe_path.as_deref())?;
        self.ensure_installer_in_staging(staging_dir, &mut files)?;

        emit_progress(progress, 2, 5, "Installing application files");
        let replaced = commit_staged_files(staging_dir, install_dir, backup_dir, &files)?;

        let apply_result = (|| -> Result<InstallReport, InstallError> {
            emit_progress(progress, 3, 5, "Creating shortcuts and CLI links");
            let shortcuts = self.backend.create_shortcuts_and_links(
                &self.identity,
                opts.scope,
                install_dir,
                opts.desktop_shortcut,
            )?;

            let path_added =
                self.backend
                    .update_path(opts.scope, &paths.cli_link_dir, opts.add_to_path)?;

            let estimated_kb = files.iter().map(|f| f.size_bytes).sum::<u64>() / 1024;
            self.backend.register_uninstall_entry(
                &self.identity,
                opts.scope,
                install_dir,
                estimated_kb.max(1),
            )?;

            emit_progress(progress, 4, 5, "Registering selected document types");
            let desktop_exe = self
                .backend
                .desktop_executable_path(&self.identity, install_dir);
            let empty_prev = BTreeMap::new();
            let prev_handlers = prev_manifest
                .map(|m| &m.previous_handlers)
                .unwrap_or(&empty_prev);
            let assoc_outcome = self.backend.apply_associations(
                &self.identity,
                opts.scope,
                install_dir,
                &desktop_exe,
                &opts.associations,
                prev_handlers,
            )?;

            emit_progress(progress, 5, 5, "Writing installation manifest");
            let registered_formats = opts.associations.format_ids();
            let manifest = InstallManifest {
                schema_version: MANIFEST_SCHEMA_VERSION,
                edition_id: self.identity.edition.id.to_owned(),
                version: self.identity.version.clone(),
                scope: opts.scope,
                install_dir: install_dir.clone(),
                installed_files: files.clone(),
                registered_formats: registered_formats.clone(),
                previous_handlers: assoc_outcome.previous_handlers,
                path_added,
                shortcuts,
            };
            manifest.save_atomic(&install_dir.join(INSTALL_MANIFEST_FILENAME))?;

            Ok(InstallReport {
                platform: self.backend.platform(),
                scope: opts.scope,
                dry_run: false,
                install_dir: install_dir.clone(),
                files_affected: files.len(),
                registered_formats,
                requires_os_default_apps_confirmation: assoc_outcome
                    .requires_os_default_apps_confirmation,
                notes: assoc_outcome.notes,
            })
        })();

        match apply_result {
            Ok(report) => Ok(report),
            Err(err) => {
                rollback_staged_files(install_dir, backup_dir, &files, &replaced);
                let _ = fs::remove_dir_all(backup_dir);
                Err(err)
            }
        }
    }

    fn ensure_installer_in_staging(
        &self,
        staging_dir: &Path,
        files: &mut Vec<InstalledFileRecord>,
    ) -> Result<(), InstallError> {
        let is_windows = self.backend.platform() == PlatformKind::Windows;
        let is_macos = self.backend.platform() == PlatformKind::Macos;
        let installer_name = self.identity.installer_exe_name(is_windows);
        let rel = if is_macos {
            format!("Contents/MacOS/{installer_name}")
        } else {
            installer_name
        };

        if files.iter().any(|f| f.relative_path == rel) {
            return Ok(());
        }
        let Some(ref self_exe) = self.self_exe_path else {
            return Ok(());
        };
        if !self_exe.is_file() {
            return Ok(());
        }
        let clean_rel = validate_relative_payload_path(&rel)?;
        let dest = staging_dir.join(&clean_rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let bytes = fs::read(self_exe)?;
        fs::write(&dest, &bytes)?;
        set_exec_perm(&dest)?;
        files.push(InstalledFileRecord {
            relative_path: rel,
            size_bytes: bytes.len() as u64,
            sha256_hex: hex::encode(Sha256::digest(&bytes)),
            executable: true,
        });
        files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        Ok(())
    }

    /// Updates document-type registrations without reinstalling application binaries.
    pub fn modify_associations(
        &self,
        opts: &ModifyAssociationsOptions,
    ) -> Result<InstallReport, InstallError> {
        let paths = self.resolve_paths(opts.scope, opts.install_dir.as_deref())?;
        let install_dir = &paths.install_dir;
        let desktop_exe = match opts.desktop_exe_override {
            Some(ref p) => p.clone(),
            None => self
                .backend
                .desktop_executable_path(&self.identity, install_dir),
        };
        if !desktop_exe.is_file() && !opts.dry_run {
            return Err(InstallError::InvalidInput(format!(
                "Rocx executable `{}` not found; install Rocx first",
                desktop_exe.display()
            )));
        }

        let format_ids = opts.associations.format_ids();
        if opts.dry_run {
            return Ok(InstallReport {
                platform: self.backend.platform(),
                scope: opts.scope,
                dry_run: true,
                install_dir: install_dir.clone(),
                files_affected: 0,
                registered_formats: format_ids.clone(),
                requires_os_default_apps_confirmation: self.backend.platform()
                    == PlatformKind::Windows
                    && !opts.associations.is_empty(),
                notes: vec![format!(
                    "Dry run: would set registered formats to [{}]",
                    format_ids.join(", ")
                )],
            });
        }

        let manifest_path = install_dir.join(INSTALL_MANIFEST_FILENAME);
        let mut manifest = InstallManifest::load_optional(&manifest_path)?;
        let empty_prev = BTreeMap::new();
        let prev_handlers = manifest
            .as_ref()
            .map(|m| &m.previous_handlers)
            .unwrap_or(&empty_prev);

        let outcome = self.backend.apply_associations(
            &self.identity,
            opts.scope,
            install_dir,
            &desktop_exe,
            &opts.associations,
            prev_handlers,
        )?;

        if let Some(ref mut m) = manifest {
            m.registered_formats = format_ids.clone();
            m.previous_handlers = outcome.previous_handlers;
            m.save_atomic(&manifest_path)?;
        }

        Ok(InstallReport {
            platform: self.backend.platform(),
            scope: opts.scope,
            dry_run: false,
            install_dir: install_dir.clone(),
            files_affected: 0,
            registered_formats: format_ids,
            requires_os_default_apps_confirmation: outcome.requires_os_default_apps_confirmation,
            notes: outcome.notes,
        })
    }

    /// Removes Rocx binaries, shortcuts, PATH entry, and Rocx-owned file associations.
    pub fn uninstall(
        &self,
        opts: &UninstallOptions,
        progress: &mut dyn FnMut(InstallProgressEvent),
    ) -> Result<InstallReport, InstallError> {
        let paths = self.resolve_paths(opts.scope, opts.install_dir.as_deref())?;
        let install_dir = &paths.install_dir;
        ensure_no_running_processes(&self.backend, &self.identity, install_dir)?;

        let manifest_path = install_dir.join(INSTALL_MANIFEST_FILENAME);
        let manifest = InstallManifest::load_optional(&manifest_path)?;
        if opts.dry_run {
            let count = manifest.as_ref().map_or(0, |m| m.installed_files.len());
            return Ok(InstallReport {
                platform: self.backend.platform(),
                scope: opts.scope,
                dry_run: true,
                install_dir: install_dir.clone(),
                files_affected: count,
                registered_formats: Vec::new(),
                requires_os_default_apps_confirmation: false,
                notes: vec![format!(
                    "Dry run: would uninstall Rocx from {}",
                    install_dir.display()
                )],
            });
        }

        emit_progress(progress, 1, 4, "Removing document type associations");
        let empty_prev = BTreeMap::new();
        let prev_handlers = manifest
            .as_ref()
            .map(|m| &m.previous_handlers)
            .unwrap_or(&empty_prev);
        self.backend
            .remove_associations(&self.identity, opts.scope, install_dir, prev_handlers)?;

        emit_progress(progress, 2, 4, "Removing shortcuts and PATH registration");
        let recorded_shortcuts = manifest
            .as_ref()
            .map(|m| m.shortcuts.as_slice())
            .unwrap_or(&[]);
        self.backend.remove_shortcuts_and_links(
            &self.identity,
            opts.scope,
            install_dir,
            recorded_shortcuts,
        )?;
        if manifest.as_ref().is_none_or(|m| m.path_added) {
            let _ = self
                .backend
                .update_path(opts.scope, &paths.cli_link_dir, false)?;
        }
        self.backend
            .remove_uninstall_entry(&self.identity, opts.scope)?;

        emit_progress(progress, 3, 4, "Deleting installed files");
        let files_removed =
            self.delete_installed_files(install_dir, manifest.as_ref(), &manifest_path)?;

        emit_progress(progress, 4, 4, "Finalizing uninstall");
        let mut notes = Vec::new();
        if opts.purge_profile
            && let Some(ref profile_dir) = paths.profile_dir
            && profile_dir.exists()
        {
            validate_install_dir(profile_dir)?;
            fs::remove_dir_all(profile_dir)?;
            notes.push(format!(
                "Removed user profile directory {}",
                profile_dir.display()
            ));
        }

        Ok(InstallReport {
            platform: self.backend.platform(),
            scope: opts.scope,
            dry_run: false,
            install_dir: install_dir.clone(),
            files_affected: files_removed,
            registered_formats: Vec::new(),
            requires_os_default_apps_confirmation: false,
            notes,
        })
    }

    fn delete_installed_files(
        &self,
        install_dir: &Path,
        manifest: Option<&InstallManifest>,
        manifest_path: &Path,
    ) -> Result<usize, InstallError> {
        let mut removed = 0usize;
        let canonical_self = self
            .self_exe_path
            .as_deref()
            .and_then(|p| fs::canonicalize(p).ok());

        if let Some(m) = manifest {
            for rec in &m.installed_files {
                let rel = validate_relative_payload_path(&rec.relative_path)?;
                let target = install_dir.join(&rel);
                if remove_file_or_schedule_self(&self.backend, &target, canonical_self.as_deref())?
                {
                    removed += 1;
                }
            }
        } else if install_dir.is_dir() {
            removed += remove_known_binaries(
                &self.backend,
                &self.identity,
                install_dir,
                canonical_self.as_deref(),
            )?;
        }

        if manifest_path.exists() {
            let _ = fs::remove_file(manifest_path);
        }
        prune_empty_dirs(install_dir);
        Ok(removed)
    }

    /// Opens the OS Default Apps / File Associations settings UI when supported.
    pub fn open_os_default_apps_settings(&self, scope: InstallScope) -> Result<(), InstallError> {
        self.backend
            .open_os_default_apps_settings(&self.identity, scope)
    }
}

fn emit_progress(
    cb: &mut dyn FnMut(InstallProgressEvent),
    step: u8,
    total_steps: u8,
    message: impl Into<String>,
) {
    cb(InstallProgressEvent {
        step,
        total_steps,
        message: message.into(),
    });
}

fn ensure_no_running_processes<B: SystemBackend>(
    backend: &B,
    identity: &InstallIdentity,
    install_dir: &Path,
) -> Result<(), InstallError> {
    let running = backend.running_processes_in_dir(identity, install_dir)?;
    if !running.is_empty() {
        return Err(InstallError::RunningProcess(running.join(", ")));
    }
    Ok(())
}

/// Validates that `dir` is non-empty, not a filesystem root, contains no `..`, and is not a symlink.
pub fn validate_install_dir(dir: &Path) -> Result<(), InstallError> {
    if dir.as_os_str().is_empty() {
        return Err(InstallError::InvalidInput(
            "installation directory must not be empty".to_owned(),
        ));
    }
    if dir.parent().is_none() {
        return Err(InstallError::UnsafePath(format!(
            "refusing filesystem root `{}` as install directory",
            dir.display()
        )));
    }
    for comp in dir.components() {
        if matches!(comp, std::path::Component::ParentDir) {
            return Err(InstallError::UnsafePath(format!(
                "path traversal `..` forbidden in `{}`",
                dir.display()
            )));
        }
    }
    if let Ok(meta) = fs::symlink_metadata(dir)
        && meta.file_type().is_symlink()
    {
        return Err(InstallError::UnsafePath(format!(
            "installation directory `{}` must not be a symlink",
            dir.display()
        )));
    }
    Ok(())
}

fn create_staging_and_backup_dirs(install_dir: &Path) -> Result<(PathBuf, PathBuf), InstallError> {
    let parent = install_dir
        .parent()
        .ok_or_else(|| InstallError::UnsafePath("install directory has no parent".to_owned()))?;
    fs::create_dir_all(parent)?;
    let seq = STAGING_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let staging = parent.join(format!(".rocx-stage-{pid}-{seq}"));
    let backup = parent.join(format!(".rocx-backup-{pid}-{seq}"));
    fs::create_dir_all(&staging)?;
    fs::create_dir_all(&backup)?;
    Ok((staging, backup))
}

fn commit_staged_files(
    staging_dir: &Path,
    install_dir: &Path,
    backup_dir: &Path,
    files: &[InstalledFileRecord],
) -> Result<Vec<PathBuf>, InstallError> {
    fs::create_dir_all(install_dir)?;
    let mut replaced = Vec::new();
    for rec in files {
        let rel = validate_relative_payload_path(&rec.relative_path)?;
        let src = staging_dir.join(&rel);
        let dst = install_dir.join(&rel);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        if dst.exists() {
            let bak = backup_dir.join(&rel);
            if let Some(parent) = bak.parent() {
                fs::create_dir_all(parent)?;
            }
            if let Err(err) = fs::rename(&dst, &bak) {
                rollback_staged_files(install_dir, backup_dir, files, &replaced);
                return Err(InstallError::Io(err));
            }
            replaced.push(rel.clone());
        }
        if let Err(err) = move_or_copy_file(&src, &dst, rec.executable) {
            rollback_staged_files(install_dir, backup_dir, files, &replaced);
            return Err(err);
        }
    }
    Ok(replaced)
}

fn rollback_staged_files(
    install_dir: &Path,
    backup_dir: &Path,
    files: &[InstalledFileRecord],
    replaced: &[PathBuf],
) {
    for rec in files {
        if let Ok(rel) = validate_relative_payload_path(&rec.relative_path) {
            let dst = install_dir.join(&rel);
            if dst.exists() {
                let _ = fs::remove_file(&dst);
            }
        }
    }
    for rel in replaced {
        let bak = backup_dir.join(rel);
        let dst = install_dir.join(rel);
        if bak.exists() {
            if let Some(parent) = dst.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::rename(&bak, &dst);
        }
    }
}

fn move_or_copy_file(src: &Path, dst: &Path, executable: bool) -> Result<(), InstallError> {
    if fs::rename(src, dst).is_err() {
        fs::copy(src, dst)?;
        let _ = fs::remove_file(src);
    }
    if executable {
        set_exec_perm(dst)?;
    }
    Ok(())
}

fn remove_file_or_schedule_self<B: SystemBackend>(
    backend: &B,
    target: &Path,
    canonical_self: Option<&Path>,
) -> Result<bool, InstallError> {
    match fs::symlink_metadata(target) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(InstallError::Io(err)),
        Ok(_) => {}
    }
    let is_self = canonical_self
        .is_some_and(|self_p| fs::canonicalize(target).ok().is_some_and(|t| t == self_p));
    if is_self && backend.platform() == PlatformKind::Windows {
        backend.schedule_self_delete(target)?;
        return Ok(true);
    }
    fs::remove_file(target)?;
    Ok(true)
}

fn remove_known_binaries<B: SystemBackend>(
    backend: &B,
    identity: &InstallIdentity,
    install_dir: &Path,
    canonical_self: Option<&Path>,
) -> Result<usize, InstallError> {
    let win = backend.platform() == PlatformKind::Windows;
    let names = [
        identity.desktop_exe_name(win),
        identity.cli_exe_name(win),
        identity.worker_exe_name(win),
        identity.installer_exe_name(win),
    ];
    let mut count = 0usize;
    for name in names {
        let candidate = install_dir.join(name);
        if remove_file_or_schedule_self(backend, &candidate, canonical_self)? {
            count += 1;
        }
    }
    Ok(count)
}

fn prune_empty_dirs(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            prune_empty_dirs(&p);
        }
    }
    let _ = fs::remove_dir(dir);
}

#[cfg(unix)]
fn set_exec_perm(path: &Path) -> Result<(), InstallError> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

#[cfg(not(unix))]
fn set_exec_perm(_path: &Path) -> Result<(), InstallError> {
    Ok(())
}
