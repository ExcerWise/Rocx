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
use crate::payload::{extract_payload_verified_with_progress, validate_relative_payload_path};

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
        let mut files = extract_payload_verified_with_progress(
            &opts.payload,
            staging_dir,
            self.self_exe_path.as_deref(),
            1,
            5,
            progress,
        )?;
        self.ensure_installer_in_staging(staging_dir, &mut files)?;

        emit_progress(progress, 2, 5, "Installing application files");
        let replaced = commit_staged_files(staging_dir, install_dir, backup_dir, &files, progress)?;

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
            sha256_hex: const_hex::encode(Sha256::digest(&bytes)),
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
        self.modify_associations_with_progress(opts, &mut |_| {})
    }

    /// Updates document-type registrations without reinstalling binaries, emitting progress events.
    pub fn modify_associations_with_progress(
        &self,
        opts: &ModifyAssociationsOptions,
        progress: &mut dyn FnMut(InstallProgressEvent),
    ) -> Result<InstallReport, InstallError> {
        let total_steps = 3u8;
        emit_progress(progress, 1, total_steps, "Checking installation");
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

        if format_ids.is_empty() {
            emit_progress(
                progress,
                2,
                total_steps,
                "Clearing document type associations",
            );
        } else {
            progress(
                InstallProgressEvent::phase(2, total_steps, "Updating document type associations")
                    .with_item_progress(
                        format_ids.len() as u64,
                        format_ids.len() as u64,
                        format_ids.join(", "),
                    ),
            );
        }

        let outcome = self.backend.apply_associations(
            &self.identity,
            opts.scope,
            install_dir,
            &desktop_exe,
            &opts.associations,
            prev_handlers,
        )?;

        emit_progress(progress, 3, total_steps, "Writing installation manifest");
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
            self.delete_installed_files(install_dir, manifest.as_ref(), &manifest_path, progress)?;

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
        progress: &mut dyn FnMut(InstallProgressEvent),
    ) -> Result<usize, InstallError> {
        let mut removed = 0usize;
        let canonical_self = self
            .self_exe_path
            .as_deref()
            .and_then(|p| fs::canonicalize(p).ok());

        if let Some(m) = manifest {
            let total = m.installed_files.len() as u64;
            for (idx, rec) in m.installed_files.iter().enumerate() {
                progress(
                    InstallProgressEvent::phase(3, 4, "Deleting installed files")
                        .with_item_progress((idx + 1) as u64, total, rec.relative_path.clone()),
                );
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
                progress,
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
    cb(InstallProgressEvent::phase(step, total_steps, message));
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
    progress: &mut dyn FnMut(InstallProgressEvent),
) -> Result<Vec<PathBuf>, InstallError> {
    fs::create_dir_all(install_dir)?;
    let total = files.len() as u64;
    let mut replaced = Vec::new();
    for (idx, rec) in files.iter().enumerate() {
        progress(
            InstallProgressEvent::phase(2, 5, "Installing application files").with_item_progress(
                (idx + 1) as u64,
                total,
                rec.relative_path.clone(),
            ),
        );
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
    progress: &mut dyn FnMut(InstallProgressEvent),
) -> Result<usize, InstallError> {
    let win = backend.platform() == PlatformKind::Windows;
    let names = [
        identity.desktop_exe_name(win),
        identity.cli_exe_name(win),
        identity.worker_exe_name(win),
        identity.installer_exe_name(win),
    ];
    let total = names.len() as u64;
    let mut count = 0usize;
    for (idx, name) in names.into_iter().enumerate() {
        progress(
            InstallProgressEvent::phase(3, 4, "Deleting installed files").with_item_progress(
                (idx + 1) as u64,
                total,
                name.clone(),
            ),
        );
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

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::catalog::{AssociationPreset, AssociationSelection};
    use crate::payload::{
        PayloadPackEntry, PayloadSource, append_embedded_payload, pack_payload_zip,
    };
    use crate::platform::mock::MockBackend;

    fn temp_root(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rocx-engine-progress-{label}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn assert_monotonic_fractions(events: &[InstallProgressEvent]) {
        assert!(!events.is_empty());
        let mut prev = 0.0f32;
        for ev in events {
            let f = ev.fraction();
            assert!(
                (0.0..=1.0).contains(&f),
                "fraction out of range: {f} for {ev:?}"
            );
            assert!(
                f + 1e-6 >= prev,
                "fraction regressed from {prev} to {f} at {ev:?}"
            );
            prev = f;
        }
    }

    #[test]
    fn install_from_directory_emits_per_file_progress_for_copy_and_commit() {
        let root = temp_root("dir");
        let payload_dir = root.join("payload");
        fs::create_dir_all(payload_dir.join("sub")).unwrap();
        fs::write(payload_dir.join("rocx.exe"), b"rocx").unwrap();
        fs::write(payload_dir.join("rocx-cli.exe"), b"cli").unwrap();
        fs::write(payload_dir.join("sub").join("readme.txt"), b"hi").unwrap();

        let backend = MockBackend::new(PlatformKind::Windows, root.join("os"));
        let engine = InstallEngine::new(InstallIdentity::community("0.1.0"), backend);

        let mut events = Vec::new();
        engine
            .install(
                &InstallOptions {
                    scope: InstallScope::User,
                    install_dir: None,
                    associations: AssociationSelection::from_preset(AssociationPreset::Recommended),
                    add_to_path: false,
                    desktop_shortcut: false,
                    payload: PayloadSource::Directory(payload_dir),
                    dry_run: false,
                },
                &mut |ev| events.push(ev),
            )
            .expect("install succeeds");

        assert_monotonic_fractions(&events);

        let step1_files: Vec<_> = events
            .iter()
            .filter(|e| e.step == 1 && e.items_total == Some(3))
            .filter_map(|e| e.detail.as_deref())
            .collect();
        assert_eq!(
            step1_files,
            vec!["rocx-cli.exe", "rocx.exe", "sub/readme.txt"]
        );

        let step2_files: Vec<_> = events
            .iter()
            .filter(|e| e.step == 2 && e.items_total.is_some())
            .filter_map(|e| e.detail.as_deref())
            .collect();
        for expected in ["rocx-cli.exe", "rocx.exe", "sub/readme.txt"] {
            assert!(
                step2_files.contains(&expected),
                "expected {expected} in step2_files: {step2_files:?}"
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn install_from_embedded_zip_emits_per_file_extraction_progress() {
        let root = temp_root("embedded");
        let src_a = root.join("rocx.exe");
        let src_b = root.join("LICENSE");
        fs::write(&src_a, b"bin").unwrap();
        fs::write(&src_b, b"lic").unwrap();
        let zip_path = root.join("payload.zip");
        pack_payload_zip(
            &[
                PayloadPackEntry {
                    relative_path: "rocx.exe".to_owned(),
                    source_path: src_a,
                    executable: true,
                },
                PayloadPackEntry {
                    relative_path: "docs/LICENSE".to_owned(),
                    source_path: src_b,
                    executable: false,
                },
            ],
            &zip_path,
        )
        .unwrap();

        let stub = root.join("stub.exe");
        let bundled = root.join("setup.exe");
        fs::write(&stub, b"stub").unwrap();
        append_embedded_payload(&stub, &zip_path, &bundled).unwrap();

        let backend = MockBackend::new(PlatformKind::Windows, root.join("os"));
        let engine = InstallEngine::new(InstallIdentity::community("0.1.0"), backend)
            .with_self_exe(Some(bundled));

        let mut events = Vec::new();
        engine
            .install(
                &InstallOptions {
                    scope: InstallScope::User,
                    install_dir: None,
                    associations: AssociationSelection::empty(),
                    add_to_path: false,
                    desktop_shortcut: false,
                    payload: PayloadSource::EmbeddedSelf,
                    dry_run: false,
                },
                &mut |ev| events.push(ev),
            )
            .expect("embedded install succeeds");

        assert_monotonic_fractions(&events);
        assert!(
            events
                .iter()
                .any(|e| e.step == 1 && e.message.contains("Verifying"))
        );
        let extracted: Vec<_> = events
            .iter()
            .filter(|e| e.step == 1 && e.items_total == Some(2))
            .filter_map(|e| e.detail.as_deref())
            .collect();
        assert_eq!(extracted, vec!["rocx.exe", "docs/LICENSE"]);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn modify_associations_with_progress_emits_steps_for_set_and_clear() {
        let root = temp_root("assoc");
        let payload_dir = root.join("payload");
        fs::create_dir_all(&payload_dir).unwrap();
        fs::write(payload_dir.join("rocx.exe"), b"rocx").unwrap();

        let backend = MockBackend::new(PlatformKind::Windows, root.join("os"));
        let engine = InstallEngine::new(InstallIdentity::community("0.1.0"), backend);
        engine
            .install(
                &InstallOptions {
                    scope: InstallScope::User,
                    install_dir: None,
                    associations: AssociationSelection::empty(),
                    add_to_path: false,
                    desktop_shortcut: false,
                    payload: PayloadSource::Directory(payload_dir),
                    dry_run: false,
                },
                &mut |_| {},
            )
            .unwrap();

        let mut set_events = Vec::new();
        engine
            .modify_associations_with_progress(
                &ModifyAssociationsOptions {
                    scope: InstallScope::User,
                    install_dir: None,
                    desktop_exe_override: None,
                    associations: AssociationSelection::parse_cli_spec("docx,pdf").unwrap(),
                    dry_run: false,
                },
                &mut |ev| set_events.push(ev),
            )
            .unwrap();
        assert_monotonic_fractions(&set_events);
        let mut set_steps: Vec<u8> = set_events.iter().map(|e| e.step).collect();
        set_steps.dedup();
        assert_eq!(set_steps, vec![1, 2, 3]);
        assert!(set_events.iter().any(|e| {
            e.step == 2
                && e.items_done == Some(2)
                && e.items_total == Some(2)
                && e.detail.as_deref() == Some("docx, pdf")
        }));

        let mut clear_events = Vec::new();
        engine
            .modify_associations_with_progress(
                &ModifyAssociationsOptions {
                    scope: InstallScope::User,
                    install_dir: None,
                    desktop_exe_override: None,
                    associations: AssociationSelection::empty(),
                    dry_run: false,
                },
                &mut |ev| clear_events.push(ev),
            )
            .unwrap();
        assert_monotonic_fractions(&clear_events);
        assert!(
            clear_events
                .iter()
                .any(|e| e.step == 2 && e.message.contains("Clearing"))
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn uninstall_emits_per_file_progress_with_and_without_manifest() {
        let root = temp_root("uninstall");
        let payload_dir = root.join("payload");
        fs::create_dir_all(&payload_dir).unwrap();
        fs::write(payload_dir.join("rocx.exe"), b"rocx").unwrap();
        fs::write(payload_dir.join("rocx-cli.exe"), b"cli").unwrap();

        let backend = MockBackend::new(PlatformKind::Windows, root.join("os"));
        let engine = InstallEngine::new(InstallIdentity::community("0.1.0"), backend);
        engine
            .install(
                &InstallOptions {
                    scope: InstallScope::User,
                    install_dir: None,
                    associations: AssociationSelection::empty(),
                    add_to_path: false,
                    desktop_shortcut: false,
                    payload: PayloadSource::Directory(payload_dir),
                    dry_run: false,
                },
                &mut |_| {},
            )
            .unwrap();

        let mut events = Vec::new();
        engine
            .uninstall(
                &UninstallOptions {
                    scope: InstallScope::User,
                    install_dir: None,
                    purge_profile: false,
                    dry_run: false,
                },
                &mut |ev| events.push(ev),
            )
            .unwrap();

        assert_monotonic_fractions(&events);
        let deleted: Vec<_> = events
            .iter()
            .filter(|e| e.step == 3 && e.items_total.is_some())
            .filter_map(|e| e.detail.as_deref())
            .collect();
        for expected in ["rocx-cli.exe", "rocx.exe"] {
            assert!(
                deleted.contains(&expected),
                "expected {expected} in deleted: {deleted:?}"
            );
        }

        // Fallback branch without manifest.
        let paths = engine.resolve_paths(InstallScope::User, None).unwrap();
        fs::create_dir_all(&paths.install_dir).unwrap();
        fs::write(paths.install_dir.join("rocx.exe"), b"rocx").unwrap();

        let mut fallback_events = Vec::new();
        engine
            .uninstall(
                &UninstallOptions {
                    scope: InstallScope::User,
                    install_dir: None,
                    purge_profile: false,
                    dry_run: false,
                },
                &mut |ev| fallback_events.push(ev),
            )
            .unwrap();

        assert_monotonic_fractions(&fallback_events);
        assert!(fallback_events.iter().any(|e| e.step == 3
            && e.items_total == Some(4)
            && e.detail.as_deref() == Some("rocx.exe")));

        let _ = fs::remove_dir_all(&root);
    }
}
