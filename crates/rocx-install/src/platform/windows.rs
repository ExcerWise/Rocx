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

/// Attaches to a parent console on Windows if launched from a terminal (`cmd`/`PowerShell`)
/// when the binary uses `windows_subsystem = "windows"`.
pub fn attach_parent_console_if_present() {
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn from_wide_slice(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn root_hkey(scope: InstallScope) -> HKEY {
    match scope {
        InstallScope::User => HKEY_CURRENT_USER,
        InstallScope::System => HKEY_LOCAL_MACHINE,
    }
}

fn reg_open_read(root: HKEY, subkey: &str) -> Option<HKEY> {
    let wide_sub = to_wide(subkey);
    let mut handle: HKEY = std::ptr::null_mut();
    let status = unsafe { RegOpenKeyExW(root, wide_sub.as_ptr(), 0, KEY_READ, &mut handle) };
    if status == ERROR_SUCCESS {
        Some(handle)
    } else {
        None
    }
}

fn reg_create_write(root: HKEY, subkey: &str) -> Result<HKEY, InstallError> {
    let wide_sub = to_wide(subkey);
    let mut handle: HKEY = std::ptr::null_mut();
    let status = unsafe {
        RegCreateKeyExW(
            root,
            wide_sub.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            std::ptr::null(),
            &mut handle,
            std::ptr::null_mut(),
        )
    };
    if status == ERROR_SUCCESS {
        Ok(handle)
    } else if status == 5 {
        Err(InstallError::PermissionDenied(format!(
            "access denied creating registry key `{subkey}`"
        )))
    } else {
        Err(InstallError::Platform(format!(
            "RegCreateKeyExW(`{subkey}`) failed with Win32 error {status}"
        )))
    }
}

fn reg_set_string_typed(
    root: HKEY,
    subkey: &str,
    name: Option<&str>,
    value: &str,
    reg_type: u32,
) -> Result<(), InstallError> {
    let key = reg_create_write(root, subkey)?;
    let wide_val = to_wide(value);
    let wide_name = name.map(to_wide);
    let name_ptr = wide_name.as_ref().map_or(std::ptr::null(), |w| w.as_ptr());
    let byte_len = u32::try_from(wide_val.len() * 2)
        .map_err(|_| InstallError::InvalidInput("registry value too long".to_owned()))?;
    let status = unsafe {
        RegSetValueExW(
            key,
            name_ptr,
            0,
            reg_type,
            wide_val.as_ptr().cast::<u8>(),
            byte_len,
        )
    };
    unsafe {
        RegCloseKey(key);
    }
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(InstallError::Platform(format!(
            "RegSetValueExW(`{subkey}`) failed with Win32 error {status}"
        )))
    }
}

fn reg_set_sz(
    root: HKEY,
    subkey: &str,
    name: Option<&str>,
    value: &str,
) -> Result<(), InstallError> {
    reg_set_string_typed(root, subkey, name, value, REG_SZ)
}

fn reg_set_empty_none(root: HKEY, subkey: &str, name: &str) -> Result<(), InstallError> {
    let key = reg_create_write(root, subkey)?;
    let wide_name = to_wide(name);
    let status =
        unsafe { RegSetValueExW(key, wide_name.as_ptr(), 0, REG_NONE, std::ptr::null(), 0) };
    unsafe {
        RegCloseKey(key);
    }
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(InstallError::Platform(format!(
            "RegSetValueExW(`{subkey}\\{name}`) failed with Win32 error {status}"
        )))
    }
}

fn reg_set_dword(root: HKEY, subkey: &str, name: &str, value: u32) -> Result<(), InstallError> {
    let key = reg_create_write(root, subkey)?;
    let wide_name = to_wide(name);
    let bytes = value.to_le_bytes();
    let status =
        unsafe { RegSetValueExW(key, wide_name.as_ptr(), 0, REG_DWORD, bytes.as_ptr(), 4) };
    unsafe {
        RegCloseKey(key);
    }
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(InstallError::Platform(format!(
            "RegSetValueExW(`{subkey}\\{name}`) failed with Win32 error {status}"
        )))
    }
}

fn reg_query_string(root: HKEY, subkey: &str, name: Option<&str>) -> Option<String> {
    let key = reg_open_read(root, subkey)?;
    let wide_name = name.map(to_wide);
    let name_ptr = wide_name.as_ref().map_or(std::ptr::null(), |w| w.as_ptr());
    let mut ty: u32 = 0;
    let mut byte_len: u32 = 0;
    let probe = unsafe {
        RegQueryValueExW(
            key,
            name_ptr,
            std::ptr::null_mut(),
            &mut ty,
            std::ptr::null_mut(),
            &mut byte_len,
        )
    };
    if probe != ERROR_SUCCESS || byte_len == 0 || (ty != REG_SZ && ty != REG_EXPAND_SZ) {
        unsafe {
            RegCloseKey(key);
        }
        return None;
    }
    let word_len = (byte_len as usize).div_ceil(2);
    let mut buf = vec![0u16; word_len];
    let status = unsafe {
        RegQueryValueExW(
            key,
            name_ptr,
            std::ptr::null_mut(),
            &mut ty,
            buf.as_mut_ptr().cast::<u8>(),
            &mut byte_len,
        )
    };
    unsafe {
        RegCloseKey(key);
    }
    if status == ERROR_SUCCESS {
        Some(from_wide_slice(&buf))
    } else {
        None
    }
}

fn reg_delete_tree(root: HKEY, subkey: &str) -> Result<(), InstallError> {
    let wide = to_wide(subkey);
    let status = unsafe { RegDeleteTreeW(root, wide.as_ptr()) };
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
        Ok(())
    } else if status == 5 {
        Err(InstallError::PermissionDenied(format!(
            "access denied deleting registry key `{subkey}`"
        )))
    } else {
        Err(InstallError::Platform(format!(
            "RegDeleteTreeW(`{subkey}`) failed with Win32 error {status}"
        )))
    }
}

fn reg_delete_value(root: HKEY, subkey: &str, name: &str) {
    let wide_sub = to_wide(subkey);
    let mut key: HKEY = std::ptr::null_mut();
    let status = unsafe { RegOpenKeyExW(root, wide_sub.as_ptr(), 0, KEY_WRITE, &mut key) };
    if status == ERROR_SUCCESS {
        let wide_name = to_wide(name);
        unsafe {
            let _ = RegDeleteValueW(key, wide_name.as_ptr());
            RegCloseKey(key);
        }
    }
}

fn notify_shell_associations_changed() {
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED as i32,
            SHCNF_IDLIST,
            std::ptr::null(),
            std::ptr::null(),
        );
    }
}

fn broadcast_environment_change() {
    let env_wide = to_wide("Environment");
    unsafe {
        let mut result = 0usize;
        let _ = SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            env_wide.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            2_000,
            &mut result,
        );
    }
}

fn register_prog_id(
    root: HKEY,
    identity: &InstallIdentity,
    spec: &DocumentAssociationSpec,
    desktop_exe: &Path,
) -> Result<(), InstallError> {
    let prog_id = identity.windows_prog_id(spec);
    let base = format!("Software\\Classes\\{prog_id}");
    let exe_str = desktop_exe.to_string_lossy();
    let icon_val = format!("{exe_str},0");

    reg_set_sz(root, &base, None, spec.display_name)?;
    reg_set_sz(root, &base, Some("FriendlyTypeName"), spec.display_name)?;
    reg_set_sz(root, &format!("{base}\\DefaultIcon"), None, &icon_val)?;

    if spec.is_template {
        reg_set_sz(root, &format!("{base}\\shell"), None, "new")?;
        reg_set_sz(root, &format!("{base}\\shell\\new"), None, "&New")?;
        reg_set_sz(
            root,
            &format!("{base}\\shell\\new\\command"),
            None,
            &format!("\"{exe_str}\" --new-from-template \"%1\""),
        )?;
        reg_set_sz(root, &format!("{base}\\shell\\open"), None, "&Edit")?;
        reg_set_sz(
            root,
            &format!("{base}\\shell\\open\\command"),
            None,
            &format!("\"{exe_str}\" --edit-template -- \"%1\""),
        )?;
    } else {
        reg_set_sz(
            root,
            &format!("{base}\\shell\\open\\command"),
            None,
            &format!("\"{exe_str}\" -- \"%1\""),
        )?;
    }
    Ok(())
}

fn unregister_prog_id_and_exts(
    root: HKEY,
    identity: &InstallIdentity,
    spec: &DocumentAssociationSpec,
    cap_assoc_key: &str,
    supported_types_key: &str,
) -> Result<(), InstallError> {
    let prog_id = identity.windows_prog_id(spec);
    reg_delete_tree(root, &format!("Software\\Classes\\{prog_id}"))?;
    for ext in spec.extensions {
        let dotted = format!(".{ext}");
        reg_delete_value(root, cap_assoc_key, &dotted);
        reg_delete_value(root, supported_types_key, &dotted);
        reg_delete_value(
            root,
            &format!("Software\\Classes\\{dotted}\\OpenWithProgids"),
            &prog_id,
        );
    }
    Ok(())
}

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

unsafe fn com_query_interface(obj: *mut ComObject, iid: &GUID, out: *mut *mut c_void) -> HRESULT {
    let func: unsafe extern "system" fn(*mut ComObject, *const GUID, *mut *mut c_void) -> HRESULT =
        unsafe { std::mem::transmute(*(*obj).vtbl) };
    unsafe { func(obj, iid, out) }
}

unsafe fn com_release(obj: *mut ComObject) {
    if obj.is_null() {
        return;
    }
    let func: unsafe extern "system" fn(*mut ComObject) -> u32 =
        unsafe { std::mem::transmute(*(*obj).vtbl.add(2)) };
    unsafe {
        let _ = func(obj);
    }
}

unsafe fn shell_link_call_str(obj: *mut ComObject, slot: usize, val: PCWSTR) -> HRESULT {
    let func: unsafe extern "system" fn(*mut ComObject, PCWSTR) -> HRESULT =
        unsafe { std::mem::transmute(*(*obj).vtbl.add(slot)) };
    unsafe { func(obj, val) }
}

unsafe fn shell_link_set_icon(obj: *mut ComObject, icon_path: PCWSTR, index: i32) -> HRESULT {
    let func: unsafe extern "system" fn(*mut ComObject, PCWSTR, i32) -> HRESULT =
        unsafe { std::mem::transmute(*(*obj).vtbl.add(17)) };
    unsafe { func(obj, icon_path, index) }
}

unsafe fn persist_file_save(obj: *mut ComObject, path: PCWSTR) -> HRESULT {
    let func: unsafe extern "system" fn(*mut ComObject, PCWSTR, i32) -> HRESULT =
        unsafe { std::mem::transmute(*(*obj).vtbl.add(6)) };
    unsafe { func(obj, path, 1) }
}

unsafe fn property_store_set_value(
    obj: *mut ComObject,
    key: *const PropertyKey,
    val: *const PROPVARIANT,
) -> HRESULT {
    let func: unsafe extern "system" fn(
        *mut ComObject,
        *const PropertyKey,
        *const PROPVARIANT,
    ) -> HRESULT = unsafe { std::mem::transmute(*(*obj).vtbl.add(6)) };
    unsafe { func(obj, key, val) }
}

unsafe fn property_store_commit(obj: *mut ComObject) -> HRESULT {
    let func: unsafe extern "system" fn(*mut ComObject) -> HRESULT =
        unsafe { std::mem::transmute(*(*obj).vtbl.add(7)) };
    unsafe { func(obj) }
}

fn create_windows_lnk(
    lnk_path: &Path,
    target_exe: &Path,
    working_dir: &Path,
    description: &str,
    app_user_model_id: &str,
) -> Result<(), InstallError> {
    if let Some(parent) = lnk_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let co_hr = unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
    let need_uninit = co_hr == S_OK || co_hr == S_FALSE;
    if co_hr != S_OK && co_hr != S_FALSE && co_hr != RPC_E_CHANGED_MODE {
        return Err(InstallError::Platform(format!(
            "CoInitializeEx failed with HRESULT {co_hr:#x}"
        )));
    }

    let res = create_windows_lnk_inner(
        lnk_path,
        target_exe,
        working_dir,
        description,
        app_user_model_id,
    );
    if need_uninit {
        unsafe { CoUninitialize() };
    }
    res
}

fn create_windows_lnk_inner(
    lnk_path: &Path,
    target_exe: &Path,
    working_dir: &Path,
    description: &str,
    app_user_model_id: &str,
) -> Result<(), InstallError> {
    let mut shell_link_raw: *mut c_void = std::ptr::null_mut();
    let hr = unsafe {
        CoCreateInstance(
            &CLSID_SHELL_LINK,
            std::ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_ISHELL_LINK_W,
            &mut shell_link_raw,
        )
    };
    if hr < 0 || shell_link_raw.is_null() {
        return Err(InstallError::Platform(format!(
            "CoCreateInstance(ShellLink) failed with HRESULT {hr:#x}"
        )));
    }

    let shell_link = shell_link_raw.cast::<ComObject>();
    let target_w = to_wide(&target_exe.to_string_lossy());
    let work_w = to_wide(&working_dir.to_string_lossy());
    let desc_w = to_wide(description);
    let lnk_w = to_wide(&lnk_path.to_string_lossy());
    let mut aumid_w = to_wide(app_user_model_id);

    let outcome = (|| -> Result<(), InstallError> {
        let mut h = unsafe { shell_link_call_str(shell_link, 20, target_w.as_ptr()) };
        if h >= 0 {
            h = unsafe { shell_link_call_str(shell_link, 9, work_w.as_ptr()) };
        }
        if h >= 0 {
            h = unsafe { shell_link_call_str(shell_link, 7, desc_w.as_ptr()) };
        }
        if h >= 0 {
            h = unsafe { shell_link_set_icon(shell_link, target_w.as_ptr(), 0) };
        }
        if h < 0 {
            return Err(InstallError::Platform(format!(
                "IShellLinkW configuration failed with HRESULT {h:#x}"
            )));
        }

        let mut prop_raw: *mut c_void = std::ptr::null_mut();
        if unsafe { com_query_interface(shell_link, &IID_IPROPERTY_STORE, &mut prop_raw) } >= 0
            && !prop_raw.is_null()
        {
            let prop_store = prop_raw.cast::<ComObject>();
            let mut pv: PROPVARIANT = unsafe { zeroed() };
            unsafe {
                pv.Anonymous.Anonymous.vt = VT_LPWSTR;
                pv.Anonymous.Anonymous.Anonymous.pwszVal = aumid_w.as_mut_ptr();
                let _ = property_store_set_value(prop_store, &PKEY_APP_USER_MODEL_ID, &pv);
                let _ = property_store_commit(prop_store);
                com_release(prop_store);
            }
        }

        let mut pf_raw: *mut c_void = std::ptr::null_mut();
        let pf_hr = unsafe { com_query_interface(shell_link, &IID_IPERSIST_FILE, &mut pf_raw) };
        if pf_hr < 0 || pf_raw.is_null() {
            return Err(InstallError::Platform(format!(
                "QueryInterface(IPersistFile) failed with HRESULT {pf_hr:#x}"
            )));
        }
        let persist_file = pf_raw.cast::<ComObject>();
        let save_hr = unsafe { persist_file_save(persist_file, lnk_w.as_ptr()) };
        unsafe { com_release(persist_file) };
        if save_hr < 0 {
            return Err(InstallError::Platform(format!(
                "IPersistFile::Save failed with HRESULT {save_hr:#x}"
            )));
        }
        Ok(())
    })();

    unsafe { com_release(shell_link) };
    outcome
}

fn process_image_path(pid: u32) -> Option<PathBuf> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }
    let mut buf = [0u16; MAX_PATH as usize * 4];
    let mut len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) };
    unsafe {
        let _ = CloseHandle(handle);
    }
    if ok == 0 || len == 0 {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(
        &buf[..len as usize],
    )))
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
        let mut created = Vec::new();
        let lnk_name = format!("{}.lnk", identity.edition.display_name);

        if let Some(start_menu) = paths.applications_dir {
            let lnk = start_menu.join(&lnk_name);
            create_windows_lnk(
                &lnk,
                &target_exe,
                install_dir,
                &identity.description,
                &identity.bundle_id,
            )?;
            created.push(lnk);
        }
        if desktop_shortcut && let Some(desktop) = paths.desktop_dir {
            let lnk = desktop.join(&lnk_name);
            create_windows_lnk(
                &lnk,
                &target_exe,
                install_dir,
                &identity.description,
                &identity.bundle_id,
            )?;
            created.push(lnk);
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
            if p.exists() {
                let _ = fs::remove_file(p);
            }
        }
        let paths = self.default_paths(identity, scope)?;
        let lnk_name = format!("{}.lnk", identity.edition.display_name);
        if let Some(start_menu) = paths.applications_dir {
            let _ = fs::remove_file(start_menu.join(&lnk_name));
        }
        if let Some(desktop) = paths.desktop_dir {
            let _ = fs::remove_file(desktop.join(&lnk_name));
        }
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
        let existing = reg_query_string(root, subkey, Some("Path")).unwrap_or_default();
        let dir_str = cli_dir.to_string_lossy();
        let updated = update_path_env_string(&existing, &dir_str, ';', add, true);
        if updated != existing {
            reg_set_string_typed(root, subkey, Some("Path"), &updated, REG_EXPAND_SZ)?;
            broadcast_environment_change();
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
        let root = root_hkey(scope);
        let exe_filename = desktop_exe
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(identity.edition.binary_name);
        let cap_key = format!("Software\\{}\\Capabilities", identity.app_folder_name);
        let cap_assoc_key = format!("{cap_key}\\FileAssociations");
        let supported_types_key =
            format!("Software\\Classes\\Applications\\{exe_filename}\\SupportedTypes");

        for spec in ASSOCIATION_CATALOG {
            if !selection.contains(&spec.format) {
                unregister_prog_id_and_exts(
                    root,
                    identity,
                    spec,
                    &cap_assoc_key,
                    &supported_types_key,
                )?;
            }
        }

        if selection.is_empty() {
            reg_delete_value(
                root,
                "Software\\RegisteredApplications",
                &identity.registered_app_name,
            );
            reg_delete_tree(root, &cap_key)?;
            reg_delete_tree(
                root,
                &format!("Software\\Classes\\Applications\\{exe_filename}"),
            )?;
            notify_shell_associations_changed();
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
            "Software\\RegisteredApplications",
            Some(&identity.registered_app_name),
            &cap_key,
        )?;
        reg_set_sz(
            root,
            &format!("Software\\Classes\\Applications\\{exe_filename}\\shell\\open\\command"),
            None,
            &format!("\"{}\" -- \"%1\"", desktop_exe.to_string_lossy()),
        )?;

        for spec in selection.specs() {
            let prog_id = identity.windows_prog_id(spec);
            register_prog_id(root, identity, spec, desktop_exe)?;
            for ext in spec.extensions {
                let dotted = format!(".{ext}");
                reg_set_sz(root, &cap_assoc_key, Some(&dotted), &prog_id)?;
                reg_set_sz(root, &supported_types_key, Some(&dotted), "")?;
                reg_set_empty_none(
                    root,
                    &format!("Software\\Classes\\{dotted}\\OpenWithProgids"),
                    &prog_id,
                )?;
            }
        }

        notify_shell_associations_changed();
        Ok(AssociationApplyOutcome {
            previous_handlers: previous_handlers.clone(),
            notes: vec![
                "Registered ProgIDs, OpenWithProgids, and RegisteredApplications. Windows 10/11 protects UserChoice defaults; use Settings -> Default Apps to confirm defaults if another app currently owns a type.".to_owned(),
            ],
            requires_os_default_apps_confirmation: true,
        })
    }

    fn remove_associations(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        _install_dir: &Path,
        _previous_handlers: &BTreeMap<String, Option<String>>,
    ) -> Result<(), InstallError> {
        let root = root_hkey(scope);
        let exe_filename = identity.desktop_exe_name(true);
        let cap_key = format!("Software\\{}\\Capabilities", identity.app_folder_name);
        let cap_assoc_key = format!("{cap_key}\\FileAssociations");
        let supported_types_key =
            format!("Software\\Classes\\Applications\\{exe_filename}\\SupportedTypes");

        for spec in ASSOCIATION_CATALOG {
            unregister_prog_id_and_exts(
                root,
                identity,
                spec,
                &cap_assoc_key,
                &supported_types_key,
            )?;
        }
        reg_delete_value(
            root,
            "Software\\RegisteredApplications",
            &identity.registered_app_name,
        );
        reg_delete_tree(root, &format!("Software\\{}", identity.app_folder_name))?;
        reg_delete_tree(
            root,
            &format!("Software\\Classes\\Applications\\{exe_filename}"),
        )?;
        notify_shell_associations_changed();
        Ok(())
    }

    fn query_registered_associations(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        _desktop_exe: &Path,
    ) -> Result<AssociationSelection, InstallError> {
        let root = root_hkey(scope);
        let cap_assoc_key = format!(
            "Software\\{}\\Capabilities\\FileAssociations",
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

    fn register_uninstall_entry(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
        install_dir: &Path,
        estimated_kb: u64,
    ) -> Result<(), InstallError> {
        let root = root_hkey(scope);
        let key = format!(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{}",
            identity.bundle_id
        );
        let desktop_exe = self.desktop_executable_path(identity, install_dir);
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

    fn remove_uninstall_entry(
        &self,
        identity: &InstallIdentity,
        scope: InstallScope,
    ) -> Result<(), InstallError> {
        let root = root_hkey(scope);
        let key = format!(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{}",
            identity.bundle_id
        );
        reg_delete_tree(root, &key)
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
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::create_windows_lnk;

    #[test]
    fn create_windows_lnk_emits_valid_shell_link_header() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-win-lnk-{nanos}"));
        std::fs::create_dir_all(&root).unwrap();
        let target = root.join("rocx.exe");
        let lnk = root.join("Rocx.lnk");
        std::fs::write(&target, b"MZ").unwrap();

        create_windows_lnk(
            &lnk,
            &target,
            &root,
            "Rocx Document Editor",
            "dev.hefaistos68.rocx",
        )
        .expect("create COM shell link");
        let bytes = std::fs::read(&lnk).expect("read generated .lnk");
        assert!(bytes.len() > 76);
        assert_eq!(&bytes[0..4], &[0x4C, 0x00, 0x00, 0x00]);

        let _ = std::fs::remove_dir_all(&root);
    }
}
