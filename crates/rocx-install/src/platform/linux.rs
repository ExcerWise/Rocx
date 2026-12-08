#![forbid(unsafe_code)]

//! Linux Freedesktop installation backend: `.desktop`, Shared MIME XML, hicolor icons,
//! `mimeapps.list` default handlers, and CLI symlinks.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::backend::{AssociationApplyOutcome, InstallPaths, PlatformKind, SystemBackend};
use crate::catalog::{ASSOCIATION_CATALOG, AssociationSelection, InstallIdentity};
use crate::error::InstallError;
use crate::manifest::InstallScope;
use crate::templates::{
    render_linux_desktop_entry, render_linux_shared_mime_xml, update_mimeapps_list,
};

const PROFILE_BLOCK_START: &str = "# >>> rocx installer path >>>";
const PROFILE_BLOCK_END: &str = "# <<< rocx installer path <<<";

#[derive(Debug, Clone)]
struct LinuxLayout {
    install_dir: PathBuf,
    cli_link_dir: PathBuf,
    data_dir: PathBuf,
    config_dir: PathBuf,
    desktop_dir: Option<PathBuf>,
    profile_dir: Option<PathBuf>,
}

/// Linux Freedesktop implementation of [`SystemBackend`].
#[derive(Debug, Default, Clone)]
pub struct LinuxBackend {
    /// Optional test root overriding `$HOME`, XDG dirs, and `/usr` system paths.
    test_root: Option<PathBuf>,
}

impl LinuxBackend {
    /// Creates a [`LinuxBackend`] isolated under `test_root` for cross-platform unit testing.
    #[must_use]
    pub fn with_test_root(test_root: PathBuf) -> Self {
        Self {
            test_root: Some(test_root),
        }
    }

    fn resolve_layout(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
    ) -> Result<LinuxLayout, InstallError> {
        if let Some(ref root) = self.test_root {
            let base = root.join(scope.as_str());
            return Ok(LinuxLayout {
                install_dir: base.join("lib").join(identity.edition.binary_name),
                cli_link_dir: base.join("bin"),
                data_dir: base.join("share"),
                config_dir: base.join("config"),
                desktop_dir: Some(base.join("Desktop")),
                profile_dir: Some(root.join("profile").join(identity.edition.profile_dir_name)),
            });
        }

        match scope {
            InstallScope::User => {
                let home = std::env::var_os("HOME")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .ok_or_else(|| InstallError::InvalidInput("HOME is not set".to_owned()))?;
                let data_dir = std::env::var_os("XDG_DATA_HOME")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join(".local").join("share"));
                let config_dir = std::env::var_os("XDG_CONFIG_HOME")
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
                    .unwrap_or_else(|| home.join(".config"));
                Ok(LinuxLayout {
                    install_dir: home
                        .join(".local")
                        .join("lib")
                        .join(identity.edition.binary_name),
                    cli_link_dir: home.join(".local").join("bin"),
                    profile_dir: Some(data_dir.join(identity.edition.profile_dir_name)),
                    data_dir,
                    config_dir,
                    desktop_dir: Some(home.join("Desktop")),
                })
            }
            InstallScope::System => Ok(LinuxLayout {
                install_dir: PathBuf::from("/usr/lib").join(identity.edition.binary_name),
                cli_link_dir: PathBuf::from("/usr/bin"),
                data_dir: PathBuf::from("/usr/share"),
                config_dir: PathBuf::from("/etc/xdg"),
                desktop_dir: None,
                profile_dir: None,
            }),
        }
    }

    fn refresh_xdg_caches(&self, data_dir: &Path) {
        if self.test_root.is_some() || cfg!(windows) {
            return;
        }
        let mime_dir = data_dir.join("mime");
        let apps_dir = data_dir.join("applications");
        let icons_dir = data_dir.join("icons").join("hicolor");
        let _ = Command::new("update-mime-database").arg(&mime_dir).status();
        let _ = Command::new("update-desktop-database")
            .arg(&apps_dir)
            .status();
        let _ = Command::new("gtk-update-icon-cache")
            .args(["-q", "-t", "-f"])
            .arg(&icons_dir)
            .status();
    }
}

impl SystemBackend for LinuxBackend {
    fn platform(&self) -> PlatformKind {
        PlatformKind::Linux
    }

    fn default_paths(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
    ) -> Result<InstallPaths, InstallError> {
        let layout = self.resolve_layout(identity, scope)?;
        Ok(InstallPaths {
            install_dir: layout.install_dir,
            cli_link_dir: layout.cli_link_dir,
            desktop_dir: layout.desktop_dir,
            applications_dir: Some(layout.data_dir.join("applications")),
            profile_dir: layout.profile_dir,
        })
    }

    fn running_processes_in_dir(
        &self,
        identity: &InstallIdentity,
        install_dir: &Path,
    ) -> Result<Vec<String>, InstallError> {
        if self.test_root.is_some() || !cfg!(target_os = "linux") {
            return Ok(Vec::new());
        }
        let Ok(entries) = fs::read_dir("/proc") else {
            return Ok(Vec::new());
        };
        let self_pid = std::process::id();
        let norm_dir = fs::canonicalize(install_dir).unwrap_or_else(|_| install_dir.to_path_buf());
        let desktop_name = identity.desktop_exe_name(false);
        let worker_name = identity.worker_exe_name(false);
        let mut found = Vec::new();
        for entry in entries.flatten() {
            let fname = entry.file_name();
            let Ok(pid) = fname.to_string_lossy().parse::<u32>() else {
                continue;
            };
            if pid == self_pid {
                continue;
            }
            if let Ok(exe) = fs::read_link(entry.path().join("exe"))
                && exe.starts_with(&norm_dir)
                && exe
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n == desktop_name || n == worker_name)
            {
                found.push(format!("{} (PID {pid})", exe.display()));
            }
        }
        Ok(found)
    }

    fn desktop_executable_path(&self, identity: &InstallIdentity, install_dir: &Path) -> PathBuf {
        install_dir.join(identity.desktop_exe_name(false))
    }

    fn cli_executable_path(&self, identity: &InstallIdentity, install_dir: &Path) -> PathBuf {
        install_dir.join(identity.cli_exe_name(false))
    }

    fn create_shortcuts_and_links(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        install_dir: &Path,
        desktop_shortcut: bool,
    ) -> Result<Vec<PathBuf>, InstallError> {
        let layout = self.resolve_layout(identity, scope)?;
        let mut created = Vec::new();

        fs::create_dir_all(&layout.cli_link_dir)?;
        for name in [
            identity.desktop_exe_name(false),
            identity.cli_exe_name(false),
        ] {
            let src = install_dir.join(&name);
            let dst = layout.cli_link_dir.join(&name);
            if src.exists() {
                create_symlink_or_copy(&src, &dst)?;
                created.push(dst);
            }
        }

        install_hicolor_icons(identity, install_dir, &layout.data_dir, &mut created)?;

        let apps_dir = layout.data_dir.join("applications");
        fs::create_dir_all(&apps_dir)?;
        let desktop_file = apps_dir.join(identity.linux_desktop_filename());
        let exec_target = self.desktop_executable_path(identity, install_dir);
        let desktop_body = render_linux_desktop_entry(
            identity,
            &exec_target,
            &identity.bundle_id,
            &AssociationSelection::empty(),
        );
        fs::write(&desktop_file, &desktop_body)?;
        created.push(desktop_file.clone());

        if desktop_shortcut && let Some(ref desk_dir) = layout.desktop_dir {
            fs::create_dir_all(desk_dir)?;
            let desk_link = desk_dir.join(identity.linux_desktop_filename());
            fs::write(&desk_link, desktop_body)?;
            created.push(desk_link);
        }

        self.refresh_xdg_caches(&layout.data_dir);
        Ok(created)
    }

    fn remove_shortcuts_and_links(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        _install_dir: &Path,
        recorded: &[PathBuf],
    ) -> Result<(), InstallError> {
        for p in recorded {
            if fs::symlink_metadata(p).is_ok() {
                let _ = fs::remove_file(p);
            }
        }
        let layout = self.resolve_layout(identity, scope)?;
        for name in [
            identity.desktop_exe_name(false),
            identity.cli_exe_name(false),
        ] {
            let link = layout.cli_link_dir.join(name);
            if fs::symlink_metadata(&link).is_ok() {
                let _ = fs::remove_file(link);
            }
        }
        let desktop_file = layout
            .data_dir
            .join("applications")
            .join(identity.linux_desktop_filename());
        let _ = fs::remove_file(desktop_file);
        if let Some(ref desk_dir) = layout.desktop_dir {
            let _ = fs::remove_file(desk_dir.join(identity.linux_desktop_filename()));
        }
        self.refresh_xdg_caches(&layout.data_dir);
        Ok(())
    }

    fn update_path(
        &self,
        scope: InstallScope,
        cli_dir: &Path,
        add: bool,
    ) -> Result<bool, InstallError> {
        if scope == InstallScope::System {
            return Ok(false);
        }
        let home = if let Some(ref root) = self.test_root {
            root.join(scope.as_str()).join("home")
        } else {
            let Some(h) = std::env::var_os("HOME").map(PathBuf::from) else {
                return Ok(false);
            };
            h
        };
        fs::create_dir_all(&home)?;
        let profile = home.join(".profile");
        let existing = fs::read_to_string(&profile).unwrap_or_default();
        let updated = update_shell_profile_path(&existing, cli_dir, add);
        if updated != existing {
            fs::write(&profile, updated)?;
        }
        Ok(add)
    }

    fn apply_associations(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        _install_dir: &Path,
        desktop_exe: &Path,
        selection: &AssociationSelection,
        previous_handlers: &BTreeMap<String, Option<String>>,
    ) -> Result<AssociationApplyOutcome, InstallError> {
        let layout = self.resolve_layout(identity, scope)?;
        let desktop_id = identity.linux_desktop_filename();

        let apps_dir = layout.data_dir.join("applications");
        fs::create_dir_all(&apps_dir)?;
        let desktop_path = apps_dir.join(&desktop_id);
        let desktop_text =
            render_linux_desktop_entry(identity, desktop_exe, &identity.bundle_id, selection);
        fs::write(&desktop_path, desktop_text)?;

        let mime_pkg_dir = layout.data_dir.join("mime").join("packages");
        fs::create_dir_all(&mime_pkg_dir)?;
        let mime_xml_path = mime_pkg_dir.join(identity.linux_mime_xml_filename());
        fs::write(&mime_xml_path, render_linux_shared_mime_xml(identity))?;

        fs::create_dir_all(&layout.config_dir)?;
        let mimeapps_path = layout.config_dir.join("mimeapps.list");
        let existing_mimeapps = fs::read_to_string(&mimeapps_path).unwrap_or_default();
        let mimes = selection.mime_types();
        let (updated_mimeapps, new_prev) =
            update_mimeapps_list(&existing_mimeapps, &desktop_id, &mimes, previous_handlers);
        fs::write(&mimeapps_path, updated_mimeapps)?;

        self.refresh_xdg_caches(&layout.data_dir);
        Ok(AssociationApplyOutcome {
            previous_handlers: new_prev,
            notes: Vec::new(),
            requires_os_default_apps_confirmation: false,
        })
    }

    fn remove_associations(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        _install_dir: &Path,
        previous_handlers: &BTreeMap<String, Option<String>>,
    ) -> Result<(), InstallError> {
        let layout = self.resolve_layout(identity, scope)?;
        let desktop_id = identity.linux_desktop_filename();

        let mime_xml_path = layout
            .data_dir
            .join("mime")
            .join("packages")
            .join(identity.linux_mime_xml_filename());
        let _ = fs::remove_file(mime_xml_path);

        let mimeapps_path = layout.config_dir.join("mimeapps.list");
        if let Ok(existing) = fs::read_to_string(&mimeapps_path) {
            let (restored, _) =
                update_mimeapps_list(&existing, &desktop_id, &[], previous_handlers);
            fs::write(&mimeapps_path, restored)?;
        }

        self.refresh_xdg_caches(&layout.data_dir);
        Ok(())
    }

    fn query_registered_associations(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        _desktop_exe: &Path,
    ) -> Result<AssociationSelection, InstallError> {
        let layout = self.resolve_layout(identity, scope)?;
        let desktop_id = identity.linux_desktop_filename();
        let mimeapps_path = layout.config_dir.join("mimeapps.list");
        let Ok(content) = fs::read_to_string(&mimeapps_path) else {
            return Ok(AssociationSelection::empty());
        };

        let mut claimed_mimes = BTreeSet::new();
        let mut in_defaults = false;
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                in_defaults = trimmed == "[Default Applications]";
                continue;
            }
            if in_defaults
                && let Some((mime, handler)) = trimmed.split_once('=')
                && handler.trim() == desktop_id
            {
                claimed_mimes.insert(mime.trim().to_owned());
            }
        }

        let formats = ASSOCIATION_CATALOG
            .iter()
            .filter(|spec| claimed_mimes.contains(spec.mime_types[0]))
            .map(|spec| spec.format.clone());
        Ok(AssociationSelection::from_formats(formats))
    }

    fn register_uninstall_entry(
        &self,
        _identity: &InstallIdentity,
        _scope: InstallScope,
        _install_dir: &Path,
        _estimated_kb: u64,
    ) -> Result<(), InstallError> {
        Ok(())
    }

    fn remove_uninstall_entry(
        &self,
        _identity: &InstallIdentity,
        _scope: InstallScope,
    ) -> Result<(), InstallError> {
        Ok(())
    }

    fn open_os_default_apps_settings(
        &self,
        _identity: &InstallIdentity,
        _scope: InstallScope,
    ) -> Result<(), InstallError> {
        Err(InstallError::Platform(
            "system Default Apps settings handoff is only supported on Windows".to_owned(),
        ))
    }

    fn schedule_self_delete(&self, path: &Path) -> Result<(), InstallError> {
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }
}

fn install_hicolor_icons(
    identity: &InstallIdentity,
    install_dir: &Path,
    data_dir: &Path,
    created: &mut Vec<PathBuf>,
) -> Result<(), InstallError> {
    let staged_icons = install_dir.join("icons");
    if !staged_icons.is_dir() {
        return Ok(());
    }
    let hicolor = data_dir.join("icons").join("hicolor");
    for size in [16u32, 32, 48, 64, 128, 256, 512] {
        let src = staged_icons.join(format!("rocx-{size}.png"));
        if src.is_file() {
            let dst_dir = hicolor.join(format!("{size}x{size}")).join("apps");
            fs::create_dir_all(&dst_dir)?;
            let dst = dst_dir.join(format!("{}.png", identity.bundle_id));
            fs::copy(&src, &dst)?;
            created.push(dst);
        }
    }
    let svg_src = staged_icons.join("rocx.svg");
    if svg_src.is_file() {
        let dst_dir = hicolor.join("scalable").join("apps");
        fs::create_dir_all(&dst_dir)?;
        let dst = dst_dir.join(format!("{}.svg", identity.bundle_id));
        fs::copy(&svg_src, &dst)?;
        created.push(dst);
    }
    Ok(())
}

fn update_shell_profile_path(existing: &str, cli_dir: &Path, add: bool) -> String {
    let mut kept = Vec::new();
    let mut in_block = false;
    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed == PROFILE_BLOCK_START {
            in_block = true;
            continue;
        }
        if trimmed == PROFILE_BLOCK_END {
            in_block = false;
            continue;
        }
        if !in_block {
            kept.push(line);
        }
    }
    let mut out = kept.join("\n");
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    if add {
        out.push_str(&format!(
            "{PROFILE_BLOCK_START}\nexport PATH=\"{}:$PATH\"\n{PROFILE_BLOCK_END}\n",
            cli_dir.to_string_lossy()
        ));
    }
    out
}

#[cfg(unix)]
fn create_symlink_or_copy(src: &Path, dst: &Path) -> Result<(), InstallError> {
    if fs::symlink_metadata(dst).is_ok() {
        fs::remove_file(dst)?;
    }
    std::os::unix::fs::symlink(src, dst)?;
    Ok(())
}

#[cfg(not(unix))]
fn create_symlink_or_copy(src: &Path, dst: &Path) -> Result<(), InstallError> {
    fs::copy(src, dst)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::time::{SystemTime, UNIX_EPOCH};

    use crate::backend::SystemBackend as _;
    use crate::catalog::{AssociationPreset, AssociationSelection, InstallIdentity};
    use crate::manifest::InstallScope;

    use super::LinuxBackend;

    #[test]
    fn linux_backend_applies_queries_and_restores_xdg_registrations() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-linux-backend-{nanos}"));
        let backend = LinuxBackend::with_test_root(root.clone());
        let id = InstallIdentity::community("0.1.0");
        let paths = backend.default_paths(&id, InstallScope::User).unwrap();
        std::fs::create_dir_all(&paths.install_dir).unwrap();
        let exe = backend.desktop_executable_path(&id, &paths.install_dir);
        std::fs::write(&exe, b"elf").unwrap();
        std::fs::write(backend.cli_executable_path(&id, &paths.install_dir), b"cli").unwrap();

        let icons_src = paths.install_dir.join("icons");
        std::fs::create_dir_all(&icons_src).unwrap();
        std::fs::write(icons_src.join("rocx-32.png"), b"png32").unwrap();
        std::fs::write(icons_src.join("rocx.svg"), b"<svg/>").unwrap();

        let shortcuts = backend
            .create_shortcuts_and_links(&id, InstallScope::User, &paths.install_dir, true)
            .unwrap();
        assert!(
            shortcuts
                .iter()
                .any(|p| p.ends_with("dev.hefaistos68.rocx.desktop"))
        );

        assert!(
            backend
                .update_path(InstallScope::User, &paths.cli_link_dir, true)
                .unwrap()
        );
        let profile_txt =
            std::fs::read_to_string(root.join("user").join("home").join(".profile")).unwrap();
        assert!(profile_txt.contains(&paths.cli_link_dir.to_string_lossy().to_string()));

        // Seed an existing default handler for PDF to test preservation & restore.
        let mimeapps_path = root.join("user").join("config").join("mimeapps.list");
        std::fs::create_dir_all(mimeapps_path.parent().unwrap()).unwrap();
        std::fs::write(
            &mimeapps_path,
            "[Default Applications]\napplication/pdf=org.gnome.Evince.desktop\n",
        )
        .unwrap();

        let sel = AssociationSelection::parse_cli_spec("docx,pdf").unwrap();
        let outcome = backend
            .apply_associations(
                &id,
                InstallScope::User,
                &paths.install_dir,
                &exe,
                &sel,
                &BTreeMap::new(),
            )
            .unwrap();
        let queried = backend
            .query_registered_associations(&id, InstallScope::User, &exe)
            .unwrap();
        assert_eq!(queried, sel);

        backend
            .remove_associations(
                &id,
                InstallScope::User,
                &paths.install_dir,
                &outcome.previous_handlers,
            )
            .unwrap();
        let restored = std::fs::read_to_string(&mimeapps_path).unwrap();
        assert!(restored.contains("application/pdf=org.gnome.Evince.desktop"));
        assert!(!restored.contains("dev.hefaistos68.rocx.desktop"));

        let after_remove = backend
            .query_registered_associations(&id, InstallScope::User, &exe)
            .unwrap();
        assert_eq!(
            after_remove,
            AssociationSelection::from_preset(AssociationPreset::None)
        );

        backend
            .remove_shortcuts_and_links(&id, InstallScope::User, &paths.install_dir, &shortcuts)
            .unwrap();
        assert!(
            !backend
                .update_path(InstallScope::User, &paths.cli_link_dir, false)
                .unwrap()
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
