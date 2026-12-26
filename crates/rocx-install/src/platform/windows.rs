#![allow(unsafe_code)]

//! Windows installation backend: registry ProgIDs/Capabilities, COM `.lnk` shortcuts,
//! `PATH` + `WM_SETTINGCHANGE` broadcast, Add/Remove Programs, and Default Apps handoff.

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::fs;
use std::mem::zeroed;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, HWND, MAX_PATH,
    RPC_E_CHANGED_MODE, S_FALSE, S_OK,
};
use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW};
use windows_sys::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows_sys::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_DWORD, REG_EXPAND_SZ,
    REG_NONE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::System::Variant::VT_LPWSTR;
use windows_sys::Win32::UI::Shell::{
    SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SW_SHOWNORMAL, SendMessageTimeoutW, WM_SETTINGCHANGE,
};
use windows_sys::core::{GUID, HRESULT, PCWSTR};

use crate::backend::{AssociationApplyOutcome, InstallPaths, PlatformKind, SystemBackend};
use crate::catalog::{
    ASSOCIATION_CATALOG, AssociationSelection, DocumentAssociationSpec, InstallIdentity,
};
use crate::error::InstallError;
use crate::manifest::InstallScope;
use crate::templates::update_path_env_string;

/// Windows implementation of [`SystemBackend`].
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsBackend;

pub(crate) mod windows_lnk;
pub use self::windows_lnk::attach_parent_console_if_present;
use self::windows_lnk::{
    broadcast_environment_change, create_windows_lnk, from_wide_slice,
    notify_shell_associations_changed, process_image_path, reg_delete_tree, reg_delete_value,
    reg_query_string, reg_set_dword, reg_set_empty_none, reg_set_string_typed, reg_set_sz,
    register_extra_association, register_prog_id, root_hkey, to_wide, unregister_extra_association,
    unregister_prog_id_and_exts,
};

// --- Minimal COM ABI vtable bindings for Shell Link (.lnk) with AppUserModelID ---

#[repr(C)]
struct PropertyKey {
    fmtid: GUID,
    pid: u32,
}

const CLSID_SHELL_LINK: GUID = GUID::from_u128(0x0002_1401_0000_0000_C000_0000_0000_0046);
const IID_ISHELL_LINK_W: GUID = GUID::from_u128(0x0002_14F9_0000_0000_C000_0000_0000_0046);
const IID_IPERSIST_FILE: GUID = GUID::from_u128(0x0000_010B_0000_0000_C000_0000_0000_0046);
const IID_IPROPERTY_STORE: GUID = GUID::from_u128(0x886d_8eeb_8cf2_4446_8d02_cdba_1dbd_cf99);
const PKEY_APP_USER_MODEL_ID: PropertyKey = PropertyKey {
    fmtid: GUID::from_u128(0x9F4C_2855_9F79_4B39_A8D0_E1D4_2DE1_D5F3),
    pid: 5,
};

#[repr(C)]
struct ComObject {
    vtbl: *const *const usize,
}

impl SystemBackend for WindowsBackend {
    fn platform(&self) -> PlatformKind {
        PlatformKind::Windows
    }

    fn default_paths(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
    ) -> Result<InstallPaths, InstallError> {
        let install_dir = match scope {
            InstallScope::User => {
                let local = std::env::var_os("LOCALAPPDATA")
                    .map(PathBuf::from)
                    .or_else(|| {
                        std::env::var_os("USERPROFILE")
                            .map(|h| PathBuf::from(h).join("AppData").join("Local"))
                    })
                    .ok_or_else(|| {
                        InstallError::InvalidInput("LOCALAPPDATA is not set".to_owned())
                    })?;
                local.join("Programs").join(&identity.app_folder_name)
            }
            InstallScope::System => {
                let pf = std::env::var_os("ProgramFiles")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
                pf.join(&identity.app_folder_name)
            }
        };

        let applications_dir = match scope {
            InstallScope::User => std::env::var_os("APPDATA")
                .map(|a| PathBuf::from(a).join(r"Microsoft\Windows\Start Menu\Programs")),
            InstallScope::System => std::env::var_os("ProgramData")
                .map(|d| PathBuf::from(d).join(r"Microsoft\Windows\Start Menu\Programs")),
        };

        let desktop_dir = match scope {
            InstallScope::User => {
                std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("Desktop"))
            }
            InstallScope::System => {
                std::env::var_os("PUBLIC").map(|p| PathBuf::from(p).join("Desktop"))
            }
        };

        let profile_dir = std::env::var_os("APPDATA")
            .map(|a| PathBuf::from(a).join(identity.edition.profile_dir_name));

        Ok(InstallPaths {
            cli_link_dir: install_dir.clone(),
            install_dir,
            desktop_dir,
            applications_dir,
            profile_dir,
        })
    }

    fn running_processes_in_dir(
        &self,
        identity: &InstallIdentity,
        install_dir: &Path,
    ) -> Result<Vec<String>, InstallError> {
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap.is_null() || snap == (-1isize as *mut c_void) {
            return Ok(Vec::new());
        }

        let current_pid = unsafe { GetCurrentProcessId() };
        let norm_dir = install_dir.to_string_lossy().to_ascii_lowercase();
        let desktop_name = identity.desktop_exe_name(true).to_ascii_lowercase();
        let worker_name = identity.worker_exe_name(true).to_ascii_lowercase();

        let mut entry: PROCESSENTRY32W = unsafe { zeroed() };
        entry.dwSize = u32::try_from(std::mem::size_of::<PROCESSENTRY32W>()).unwrap_or(0);
        let mut matches = Vec::new();
        let mut ok = unsafe { Process32FirstW(snap, &mut entry) };
        while ok != 0 {
            if entry.th32ProcessID != current_pid && entry.th32ProcessID != 0 {
                let exe_name = from_wide_slice(&entry.szExeFile).to_ascii_lowercase();
                if (exe_name == desktop_name || exe_name == worker_name)
                    && let Some(img) = process_image_path(entry.th32ProcessID)
                    && img
                        .to_string_lossy()
                        .to_ascii_lowercase()
                        .starts_with(&norm_dir)
                {
                    matches.push(format!("{exe_name} (PID {})", entry.th32ProcessID));
                }
            }
            ok = unsafe { Process32NextW(snap, &mut entry) };
        }
        unsafe {
            let _ = CloseHandle(snap);
        }
        Ok(matches)
    }

    fn desktop_executable_path(&self, identity: &InstallIdentity, install_dir: &Path) -> PathBuf {
        install_dir.join(identity.desktop_exe_name(true))
    }

    fn cli_executable_path(&self, identity: &InstallIdentity, install_dir: &Path) -> PathBuf {
        install_dir.join(identity.cli_exe_name(true))
    }

    fn create_shortcuts_and_links(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        install_dir: &Path,
        desktop_shortcut: bool,
    ) -> Result<Vec<PathBuf>, InstallError> {
        let paths = self.default_paths(identity, scope)?;
        let target_exe = self.desktop_executable_path(identity, install_dir);
        create_shortcuts_in_dirs(
            identity,
            install_dir,
            &target_exe,
            paths.applications_dir.as_deref(),
            paths.desktop_dir.as_deref(),
            desktop_shortcut,
        )
    }

    fn remove_shortcuts_and_links(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        _install_dir: &Path,
        recorded: &[PathBuf],
    ) -> Result<(), InstallError> {
        let paths = self.default_paths(identity, scope)?;
        remove_shortcuts_in_dirs(
            identity,
            paths.applications_dir.as_deref(),
            paths.desktop_dir.as_deref(),
            recorded,
        );
        Ok(())
    }

    fn update_path(
        &self,
        scope: InstallScope,
        cli_dir: &Path,
        add: bool,
    ) -> Result<bool, InstallError> {
        let root = root_hkey(scope);
        let subkey = match scope {
            InstallScope::User => "Environment",
            InstallScope::System => r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        };
        update_path_under(root, subkey, cli_dir, add, true)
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
        apply_associations_under(
            root_hkey(scope),
            "Software",
            identity,
            desktop_exe,
            selection,
            previous_handlers,
            true,
        )
    }

    fn remove_associations(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        _install_dir: &Path,
        _previous_handlers: &BTreeMap<String, Option<String>>,
    ) -> Result<(), InstallError> {
        remove_associations_under(root_hkey(scope), "Software", identity, true)
    }

    fn query_registered_associations(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        _desktop_exe: &Path,
    ) -> Result<AssociationSelection, InstallError> {
        query_registered_associations_under(root_hkey(scope), "Software", identity)
    }

    fn register_uninstall_entry(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        install_dir: &Path,
        estimated_kb: u64,
    ) -> Result<(), InstallError> {
        register_uninstall_entry_under(
            root_hkey(scope),
            "Software",
            identity,
            scope,
            install_dir,
            &self.desktop_executable_path(identity, install_dir),
            estimated_kb,
        )
    }

    fn remove_uninstall_entry(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
    ) -> Result<(), InstallError> {
        remove_uninstall_entry_under(root_hkey(scope), "Software", identity)
    }

    fn open_os_default_apps_settings(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
    ) -> Result<(), InstallError> {
        let param = match scope {
            InstallScope::User => format!(
                "ms-settings:defaultapps?registeredAppUser={}",
                identity.registered_app_name
            ),
            InstallScope::System => format!(
                "ms-settings:defaultapps?registeredAppMachine={}",
                identity.registered_app_name
            ),
        };
        let verb = to_wide("open");
        let uri = to_wide(&param);
        let res = unsafe {
            ShellExecuteW(
                std::ptr::null_mut() as HWND,
                verb.as_ptr(),
                uri.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if (res as isize) <= 32 {
            return Err(InstallError::Platform(
                "failed to open Windows Default Apps settings".to_owned(),
            ));
        }
        Ok(())
    }

    fn schedule_self_delete(&self, path: &Path) -> Result<(), InstallError> {
        let wide = to_wide(&path.to_string_lossy());
        let ok =
            unsafe { MoveFileExW(wide.as_ptr(), std::ptr::null(), MOVEFILE_DELAY_UNTIL_REBOOT) };
        if ok == 0 {
            return Err(InstallError::Platform(format!(
                "MoveFileExW failed scheduling removal of `{}`",
                path.display()
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

fn create_shortcuts_in_dirs(
    identity: &InstallIdentity,
    install_dir: &Path,
    target_exe: &Path,
    applications_dir: Option<&Path>,
    desktop_dir: Option<&Path>,
    desktop_shortcut: bool,
) -> Result<Vec<PathBuf>, InstallError> {
    let mut created = Vec::new();
    let lnk_name = format!("{}.lnk", identity.edition.display_name);

    if let Some(start_menu) = applications_dir {
        let lnk = start_menu.join(&lnk_name);
        create_windows_lnk(
            &lnk,
            target_exe,
            None,
            install_dir,
            &identity.description,
            &identity.bundle_id,
        )?;
        created.push(lnk);
    }
    if desktop_shortcut && let Some(desktop) = desktop_dir {
        let lnk = desktop.join(&lnk_name);
        create_windows_lnk(
            &lnk,
            target_exe,
            None,
            install_dir,
            &identity.description,
            &identity.bundle_id,
        )?;
        created.push(lnk);
    }
    Ok(created)
}

fn remove_shortcuts_in_dirs(
    identity: &InstallIdentity,
    applications_dir: Option<&Path>,
    desktop_dir: Option<&Path>,
    recorded: &[PathBuf],
) {
    for p in recorded {
        if p.exists() {
            let _ = fs::remove_file(p);
        }
    }
    let lnk_name = format!("{}.lnk", identity.edition.display_name);
    if let Some(start_menu) = applications_dir {
        let _ = fs::remove_file(start_menu.join(&lnk_name));
    }
    if let Some(desktop) = desktop_dir {
        let _ = fs::remove_file(desktop.join(&lnk_name));
    }
}

fn update_path_under(
    root: HKEY,
    subkey: &str,
    cli_dir: &Path,
    add: bool,
    broadcast: bool,
) -> Result<bool, InstallError> {
    let existing = reg_query_string(root, subkey, Some("Path")).unwrap_or_default();
    let dir_str = cli_dir.to_string_lossy();
    let updated = update_path_env_string(&existing, &dir_str, ';', add, true);
    if updated != existing {
        reg_set_string_typed(root, subkey, Some("Path"), &updated, REG_EXPAND_SZ)?;
        if broadcast {
            broadcast_environment_change();
        }
    }
    Ok(add)
}

fn apply_associations_under(
    root: HKEY,
    software_prefix: &str,
    identity: &InstallIdentity,
    desktop_exe: &Path,
    selection: &AssociationSelection,
    previous_handlers: &BTreeMap<String, Option<String>>,
    notify_shell: bool,
) -> Result<AssociationApplyOutcome, InstallError> {
    let exe_filename = desktop_exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(identity.edition.binary_name);
    let cap_key = format!(
        "{software_prefix}\\{}\\Capabilities",
        identity.app_folder_name
    );
    let cap_assoc_key = format!("{cap_key}\\FileAssociations");
    let classes_prefix = format!("{software_prefix}\\Classes");
    let supported_types_key =
        format!("{classes_prefix}\\Applications\\{exe_filename}\\SupportedTypes");
    let reg_apps_key = format!("{software_prefix}\\RegisteredApplications");

    for spec in ASSOCIATION_CATALOG {
        if !selection.contains(&spec.format) {
            unregister_prog_id_and_exts(
                root,
                &classes_prefix,
                identity,
                spec,
                &cap_assoc_key,
                &supported_types_key,
            )?;
        }
    }

    if selection.is_empty() {
        reg_delete_value(root, &reg_apps_key, &identity.registered_app_name);
        reg_delete_tree(root, &cap_key)?;
        reg_delete_tree(
            root,
            &format!("{classes_prefix}\\Applications\\{exe_filename}"),
        )?;
        if notify_shell {
            notify_shell_associations_changed();
        }
        return Ok(AssociationApplyOutcome {
            previous_handlers: previous_handlers.clone(),
            notes: Vec::new(),
            requires_os_default_apps_confirmation: false,
        });
    }

    reg_set_sz(
        root,
        &cap_key,
        Some("ApplicationName"),
        identity.edition.display_name,
    )?;
    reg_set_sz(
        root,
        &cap_key,
        Some("ApplicationDescription"),
        &identity.description,
    )?;
    reg_set_sz(
        root,
        &reg_apps_key,
        Some(&identity.registered_app_name),
        &cap_key,
    )?;
    reg_set_sz(
        root,
        &format!("{classes_prefix}\\Applications\\{exe_filename}\\shell\\open\\command"),
        None,
        &format!("\"{}\" -- \"%1\"", desktop_exe.to_string_lossy()),
    )?;

    for spec in selection.specs() {
        let prog_id = identity.windows_prog_id(spec);
        register_prog_id(root, &classes_prefix, identity, spec, desktop_exe)?;
        for ext in spec.extensions {
            let dotted = format!(".{ext}");
            reg_set_sz(root, &cap_assoc_key, Some(&dotted), &prog_id)?;
            reg_set_sz(root, &supported_types_key, Some(&dotted), "")?;
            reg_set_empty_none(
                root,
                &format!("{classes_prefix}\\{dotted}\\OpenWithProgids"),
                &prog_id,
            )?;
        }
    }
    for extra in &identity.extra_associations {
        register_extra_association(root, &classes_prefix, identity, extra, desktop_exe)?;
    }

    if notify_shell {
        notify_shell_associations_changed();
    }
    Ok(AssociationApplyOutcome {
        previous_handlers: previous_handlers.clone(),
        notes: vec![
            "Registered ProgIDs, OpenWithProgids, and RegisteredApplications. Windows 10/11 protects UserChoice defaults; use Settings -> Default Apps to confirm defaults if another app currently owns a type.".to_owned(),
        ],
        requires_os_default_apps_confirmation: true,
    })
}

fn remove_associations_under(
    root: HKEY,
    software_prefix: &str,
    identity: &InstallIdentity,
    notify_shell: bool,
) -> Result<(), InstallError> {
    let exe_filename = identity.desktop_exe_name(true);
    let cap_key = format!(
        "{software_prefix}\\{}\\Capabilities",
        identity.app_folder_name
    );
    let cap_assoc_key = format!("{cap_key}\\FileAssociations");
    let classes_prefix = format!("{software_prefix}\\Classes");
    let supported_types_key =
        format!("{classes_prefix}\\Applications\\{exe_filename}\\SupportedTypes");
    let reg_apps_key = format!("{software_prefix}\\RegisteredApplications");

    for spec in ASSOCIATION_CATALOG {
        unregister_prog_id_and_exts(
            root,
            &classes_prefix,
            identity,
            spec,
            &cap_assoc_key,
            &supported_types_key,
        )?;
    }
    for extra in &identity.extra_associations {
        unregister_extra_association(root, &classes_prefix, identity, extra)?;
    }
    reg_delete_value(root, &reg_apps_key, &identity.registered_app_name);
    reg_delete_tree(
        root,
        &format!("{software_prefix}\\{}", identity.app_folder_name),
    )?;
    reg_delete_tree(
        root,
        &format!("{classes_prefix}\\Applications\\{exe_filename}"),
    )?;
    if notify_shell {
        notify_shell_associations_changed();
    }
    Ok(())
}

fn query_registered_associations_under(
    root: HKEY,
    software_prefix: &str,
    identity: &InstallIdentity,
) -> Result<AssociationSelection, InstallError> {
    let cap_assoc_key = format!(
        "{software_prefix}\\{}\\Capabilities\\FileAssociations",
        identity.app_folder_name
    );
    let mut formats = Vec::new();
    for spec in ASSOCIATION_CATALOG {
        let prog_id = identity.windows_prog_id(spec);
        let dotted = format!(".{}", spec.extensions[0]);
        if reg_query_string(root, &cap_assoc_key, Some(&dotted)).is_some_and(|v| v == prog_id) {
            formats.push(spec.format.clone());
        }
    }
    Ok(AssociationSelection::from_formats(formats))
}

fn register_uninstall_entry_under(
    root: HKEY,
    software_prefix: &str,
    identity: &InstallIdentity,
    scope: InstallScope,
    install_dir: &Path,
    desktop_exe: &Path,
    estimated_kb: u64,
) -> Result<(), InstallError> {
    let key = format!(
        "{software_prefix}\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{}",
        identity.bundle_id
    );
    let installer_exe = install_dir.join(identity.installer_exe_name(true));
    let scope_flag = scope.as_str();
    let uninstall_cmd = format!(
        "\"{}\" uninstall --scope {scope_flag}",
        installer_exe.to_string_lossy()
    );
    let modify_cmd = format!("\"{}\"", installer_exe.to_string_lossy());

    reg_set_sz(
        root,
        &key,
        Some("DisplayName"),
        identity.edition.display_name,
    )?;
    reg_set_sz(root, &key, Some("DisplayVersion"), &identity.version)?;
    reg_set_sz(root, &key, Some("Publisher"), &identity.publisher)?;
    reg_set_sz(root, &key, Some("URLInfoAbout"), &identity.homepage)?;
    reg_set_sz(
        root,
        &key,
        Some("DisplayIcon"),
        &format!("{},0", desktop_exe.to_string_lossy()),
    )?;
    reg_set_sz(
        root,
        &key,
        Some("InstallLocation"),
        &install_dir.to_string_lossy(),
    )?;
    reg_set_sz(root, &key, Some("UninstallString"), &uninstall_cmd)?;
    reg_set_sz(root, &key, Some("ModifyPath"), &modify_cmd)?;
    reg_set_dword(
        root,
        &key,
        "EstimatedSize",
        u32::try_from(estimated_kb).unwrap_or(u32::MAX),
    )?;
    reg_set_dword(root, &key, "NoRepair", 1)?;
    Ok(())
}

fn remove_uninstall_entry_under(
    root: HKEY,
    software_prefix: &str,
    identity: &InstallIdentity,
) -> Result<(), InstallError> {
    let key = format!(
        "{software_prefix}\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{}",
        identity.bundle_id
    );
    reg_delete_tree(root, &key)
}
