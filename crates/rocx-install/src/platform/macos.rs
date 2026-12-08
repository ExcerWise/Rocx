#![allow(unsafe_code)]

//! macOS `.app` bundle, LaunchServices (`lsregister`), and CoreServices UTI default handler backend.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CStr, CString, c_char, c_void};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::backend::{AssociationApplyOutcome, InstallPaths, PlatformKind, SystemBackend};
use crate::catalog::{ASSOCIATION_CATALOG, AssociationSelection, InstallIdentity, MacosTypeRole};
use crate::error::InstallError;
use crate::manifest::InstallScope;
use crate::templates::render_macos_info_plist;

const LSREGISTER_PATH: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";

const K_LS_ROLES_VIEWER: u32 = 0x0000_0002;
const K_LS_ROLES_EDITOR: u32 = 0x0000_0004;
const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: *const c_void);
    fn CFStringCreateWithCString(
        alloc: *const c_void,
        c_str: *const c_char,
        encoding: u32,
    ) -> *const c_void;
    fn CFStringGetCString(
        the_string: *const c_void,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> u8;
}

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn LSCopyDefaultRoleHandlerForContentType(
        in_content_type: *const c_void,
        in_role: u32,
    ) -> *const c_void;
    fn LSSetDefaultRoleHandlerForContentType(
        in_content_type: *const c_void,
        in_role: u32,
        in_handler_bundle_id: *const c_void,
    ) -> i32;
}

fn cf_str(s: &str) -> Result<*const c_void, InstallError> {
    let c = CString::new(s)
        .map_err(|_| InstallError::InvalidInput("string contains NUL byte".to_owned()))?;
    let ptr = unsafe {
        CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), K_CF_STRING_ENCODING_UTF8)
    };
    if ptr.is_null() {
        return Err(InstallError::Platform(format!(
            "CFStringCreateWithCString failed for `{s}`"
        )));
    }
    Ok(ptr)
}

fn cf_string_to_rust(ptr: *const c_void) -> Option<String> {
    if ptr.is_null() {
        return None;
    }
    let mut buf = [0i8; 512];
    let ok = unsafe {
        CFStringGetCString(
            ptr,
            buf.as_mut_ptr(),
            isize::try_from(buf.len()).unwrap_or(512),
            K_CF_STRING_ENCODING_UTF8,
        )
    };
    if ok == 0 {
        return None;
    }
    let cstr = unsafe { CStr::from_ptr(buf.as_ptr()) };
    cstr.to_str().ok().map(ToOwned::to_owned)
}

fn get_default_uti_handler(uti: &str, role: u32) -> Option<String> {
    let uti_cf = cf_str(uti).ok()?;
    let handler_cf = unsafe { LSCopyDefaultRoleHandlerForContentType(uti_cf, role) };
    unsafe { CFRelease(uti_cf) };
    if handler_cf.is_null() {
        return None;
    }
    let out = cf_string_to_rust(handler_cf);
    unsafe { CFRelease(handler_cf) };
    out
}

fn set_default_uti_handler(uti: &str, role: u32, bundle_id: &str) -> Result<(), InstallError> {
    let uti_cf = cf_str(uti)?;
    let bundle_cf = match cf_str(bundle_id) {
        Ok(b) => b,
        Err(err) => {
            unsafe { CFRelease(uti_cf) };
            return Err(err);
        }
    };
    let status = unsafe { LSSetDefaultRoleHandlerForContentType(uti_cf, role, bundle_cf) };
    unsafe {
        CFRelease(bundle_cf);
        CFRelease(uti_cf);
    }
    if status != 0 {
        return Err(InstallError::Platform(format!(
            "LSSetDefaultRoleHandlerForContentType(`{uti}`, `{bundle_id}`) failed with OSStatus {status}"
        )));
    }
    Ok(())
}

const fn ls_role_for(role: MacosTypeRole) -> u32 {
    match role {
        MacosTypeRole::Editor => K_LS_ROLES_EDITOR,
        MacosTypeRole::Viewer => K_LS_ROLES_VIEWER,
    }
}

/// macOS `.app` bundle & LaunchServices implementation of [`SystemBackend`].
#[derive(Debug, Default, Clone, Copy)]
pub struct MacosBackend;

fn lsregister_bundle(app_dir: &Path) {
    if Path::new(LSREGISTER_PATH).is_file() {
        let _ = Command::new(LSREGISTER_PATH)
            .args(["-f"])
            .arg(app_dir)
            .status();
    }
}

impl SystemBackend for MacosBackend {
    fn platform(&self) -> PlatformKind {
        PlatformKind::Macos
    }

    fn default_paths(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
    ) -> Result<InstallPaths, InstallError> {
        let home = std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| InstallError::InvalidInput("HOME is not set".to_owned()))?;
        let bundle_name = identity.macos_bundle_dir_name();
        let (install_dir, cli_link_dir, applications_dir) = match scope {
            InstallScope::User => (
                home.join("Applications").join(&bundle_name),
                home.join(".local").join("bin"),
                Some(home.join("Applications")),
            ),
            InstallScope::System => (
                PathBuf::from("/Applications").join(&bundle_name),
                PathBuf::from("/usr/local/bin"),
                Some(PathBuf::from("/Applications")),
            ),
        };
        Ok(InstallPaths {
            install_dir,
            cli_link_dir,
            desktop_dir: Some(home.join("Desktop")),
            applications_dir,
            profile_dir: Some(
                home.join("Library")
                    .join("Application Support")
                    .join(identity.edition.profile_dir_name),
            ),
        })
    }

    fn running_processes_in_dir(
        &self,
        identity: &InstallIdentity,
        install_dir: &Path,
    ) -> Result<Vec<String>, InstallError> {
        let exe = self.desktop_executable_path(identity, install_dir);
        let Ok(out) = Command::new("pgrep").args(["-f"]).arg(&exe).output() else {
            return Ok(Vec::new());
        };
        if !out.status.success() {
            return Ok(Vec::new());
        }
        let self_pid = std::process::id().to_string();
        let pids: Vec<String> = String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && *l != self_pid)
            .map(|pid| format!("{} (PID {pid})", identity.edition.binary_name))
            .collect();
        Ok(pids)
    }

    fn desktop_executable_path(&self, identity: &InstallIdentity, install_dir: &Path) -> PathBuf {
        install_dir
            .join("Contents")
            .join("MacOS")
            .join(identity.desktop_exe_name(false))
    }

    fn cli_executable_path(&self, identity: &InstallIdentity, install_dir: &Path) -> PathBuf {
        install_dir
            .join("Contents")
            .join("MacOS")
            .join(identity.cli_exe_name(false))
    }

    fn create_shortcuts_and_links(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        install_dir: &Path,
        _desktop_shortcut: bool,
    ) -> Result<Vec<PathBuf>, InstallError> {
        let contents = install_dir.join("Contents");
        fs::create_dir_all(&contents)?;
        fs::write(
            contents.join("Info.plist"),
            render_macos_info_plist(identity),
        )?;
        lsregister_bundle(install_dir);

        let paths = self.default_paths(identity, scope)?;
        fs::create_dir_all(&paths.cli_link_dir)?;
        let cli_src = self.cli_executable_path(identity, install_dir);
        let cli_dst = paths.cli_link_dir.join(identity.cli_exe_name(false));
        let mut created = Vec::new();
        if cli_src.exists() {
            if fs::symlink_metadata(&cli_dst).is_ok() {
                fs::remove_file(&cli_dst)?;
            }
            std::os::unix::fs::symlink(&cli_src, &cli_dst)?;
            created.push(cli_dst);
        }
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
        let paths = self.default_paths(identity, scope)?;
        let cli_dst = paths.cli_link_dir.join(identity.cli_exe_name(false));
        if fs::symlink_metadata(&cli_dst).is_ok() {
            let _ = fs::remove_file(cli_dst);
        }
        Ok(())
    }

    fn update_path(
        &self,
        _scope: InstallScope,
        _cli_dir: &Path,
        add: bool,
    ) -> Result<bool, InstallError> {
        Ok(add)
    }

    fn apply_associations(
        &self,
        identity: &InstallIdentity,
        _scope: InstallScope,
        install_dir: &Path,
        _desktop_exe: &Path,
        selection: &AssociationSelection,
        previous_handlers: &BTreeMap<String, Option<String>>,
    ) -> Result<AssociationApplyOutcome, InstallError> {
        if install_dir.is_dir() {
            lsregister_bundle(install_dir);
        }
        let mut new_prev = previous_handlers.clone();
        let selected_utis: BTreeSet<&str> = selection
            .specs()
            .into_iter()
            .flat_map(|s| s.macos_utis.iter().copied())
            .collect();

        for spec in ASSOCIATION_CATALOG {
            let role = ls_role_for(spec.macos_role);
            for uti in spec.macos_utis {
                if selection.contains(&spec.format) {
                    if !new_prev.contains_key(*uti) {
                        let current =
                            get_default_uti_handler(uti, role).filter(|h| h != &identity.bundle_id);
                        new_prev.insert((*uti).to_owned(), current);
                    }
                    set_default_uti_handler(uti, role, &identity.bundle_id)?;
                } else if !selected_utis.contains(*uti)
                    && get_default_uti_handler(uti, role)
                        .as_deref()
                        .is_some_and(|h| h == identity.bundle_id)
                    && let Some(Some(prior_bundle)) = new_prev.remove(*uti)
                {
                    let _ = set_default_uti_handler(uti, role, &prior_bundle);
                }
            }
        }

        Ok(AssociationApplyOutcome {
            previous_handlers: new_prev,
            notes: Vec::new(),
            requires_os_default_apps_confirmation: false,
        })
    }

    fn remove_associations(
        &self,
        identity: &InstallIdentity,
        _scope: InstallScope,
        _install_dir: &Path,
        previous_handlers: &BTreeMap<String, Option<String>>,
    ) -> Result<(), InstallError> {
        for spec in ASSOCIATION_CATALOG {
            let role = ls_role_for(spec.macos_role);
            for uti in spec.macos_utis {
                if get_default_uti_handler(uti, role)
                    .as_deref()
                    .is_some_and(|h| h == identity.bundle_id)
                    && let Some(Some(prior)) = previous_handlers.get(*uti)
                {
                    let _ = set_default_uti_handler(uti, role, prior);
                }
            }
        }
        Ok(())
    }

    fn query_registered_associations(
        &self,
        identity: &InstallIdentity,
        _scope: InstallScope,
        _desktop_exe: &Path,
    ) -> Result<AssociationSelection, InstallError> {
        let formats = ASSOCIATION_CATALOG
            .iter()
            .filter(|spec| {
                let role = ls_role_for(spec.macos_role);
                spec.macos_utis.iter().any(|uti| {
                    get_default_uti_handler(uti, role)
                        .as_deref()
                        .is_some_and(|h| h == identity.bundle_id)
                })
            })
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
            "Default Apps settings handoff is only supported on Windows".to_owned(),
        ))
    }

    fn schedule_self_delete(&self, path: &Path) -> Result<(), InstallError> {
        if path.exists() {
            fs::remove_file(path)?;
        }
        Ok(())
    }
}
