use super::{
    ATTACH_PARENT_PROCESS, AttachConsole, CLSCTX_INPROC_SERVER, CLSID_SHELL_LINK,
    COINIT_APARTMENTTHREADED, CloseHandle, CoCreateInstance, CoInitializeEx, CoUninitialize,
    ComObject, DocumentAssociationSpec, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
    GUID, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, HRESULT, HWND_BROADCAST, IID_IPERSIST_FILE,
    IID_IPROPERTY_STORE, IID_ISHELL_LINK_W, InstallError, InstallIdentity, InstallScope, KEY_READ,
    KEY_WRITE, MAX_PATH, OpenProcess, PCWSTR, PKEY_APP_USER_MODEL_ID,
    PROCESS_QUERY_LIMITED_INFORMATION, PROPVARIANT, Path, PathBuf, PropertyKey,
    QueryFullProcessImageNameW, REG_DWORD, REG_EXPAND_SZ, REG_NONE, REG_OPTION_NON_VOLATILE,
    REG_SZ, RPC_E_CHANGED_MODE, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, S_FALSE, S_OK, SHCNE_ASSOCCHANGED,
    SHCNF_IDLIST, SHChangeNotify, SMTO_ABORTIFHUNG, SendMessageTimeoutW, VT_LPWSTR,
    WM_SETTINGCHANGE, c_void, fs, zeroed,
};

/// Attaches to a parent console on Windows if launched from a terminal (`cmd`/`PowerShell`)
/// when the binary uses `windows_subsystem = "windows"`.
pub fn attach_parent_console_if_present() {
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

/// Resolves a per-user Windows Known Folder (e.g. `FOLDERID_Desktop`, `FOLDERID_Programs`)
/// via `SHGetKnownFolderPath` so OneDrive Known Folder Move redirects are respected.
pub(crate) fn resolve_user_known_folder(folder_id: &GUID) -> Option<PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::SHGetKnownFolderPath;
    let mut raw: *mut u16 = std::ptr::null_mut();
    let hr = unsafe { SHGetKnownFolderPath(folder_id, 0, std::ptr::null_mut(), &mut raw) };
    if hr < 0 || raw.is_null() {
        if !raw.is_null() {
            unsafe { CoTaskMemFree(raw.cast()) };
        }
        return None;
    }
    let mut len = 0usize;
    let path = unsafe {
        while *raw.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(raw, len);
        let out = PathBuf::from(String::from_utf16_lossy(slice));
        CoTaskMemFree(raw.cast());
        out
    };
    Some(path)
}

pub(super) fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(super) fn from_wide_slice(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub(super) fn root_hkey(scope: InstallScope) -> HKEY {
    match scope {
        InstallScope::User => HKEY_CURRENT_USER,
        InstallScope::System => HKEY_LOCAL_MACHINE,
    }
}

pub(super) fn reg_open_read(root: HKEY, subkey: &str) -> Option<HKEY> {
    let wide_sub = to_wide(subkey);
    let mut handle: HKEY = std::ptr::null_mut();
    let status = unsafe { RegOpenKeyExW(root, wide_sub.as_ptr(), 0, KEY_READ, &mut handle) };
    if status == ERROR_SUCCESS {
        Some(handle)
    } else {
        None
    }
}

pub(super) fn reg_create_write(root: HKEY, subkey: &str) -> Result<HKEY, InstallError> {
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

pub(super) fn reg_set_string_typed(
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

pub(super) fn reg_set_sz(
    root: HKEY,
    subkey: &str,
    name: Option<&str>,
    value: &str,
) -> Result<(), InstallError> {
    reg_set_string_typed(root, subkey, name, value, REG_SZ)
}

pub(super) fn reg_set_empty_none(root: HKEY, subkey: &str, name: &str) -> Result<(), InstallError> {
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

pub(super) fn reg_set_dword(
    root: HKEY,
    subkey: &str,
    name: &str,
    value: u32,
) -> Result<(), InstallError> {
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

pub(super) fn reg_query_string(root: HKEY, subkey: &str, name: Option<&str>) -> Option<String> {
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
    const MAX_REG_STRING_BYTES: u32 = 64 * 1024;
    if probe != ERROR_SUCCESS
        || byte_len == 0
        || byte_len > MAX_REG_STRING_BYTES
        || (ty != REG_SZ && ty != REG_EXPAND_SZ)
    {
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
        let actual_words = (byte_len as usize / 2).min(buf.len());
        Some(from_wide_slice(&buf[..actual_words]))
    } else {
        None
    }
}

pub(super) fn reg_delete_tree(root: HKEY, subkey: &str) -> Result<(), InstallError> {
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

pub(super) fn reg_delete_value(root: HKEY, subkey: &str, name: &str) {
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

pub(super) fn notify_shell_associations_changed() {
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED as i32,
            SHCNF_IDLIST,
            std::ptr::null(),
            std::ptr::null(),
        );
    }
}

pub(super) fn broadcast_environment_change() {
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

pub(super) fn register_prog_id(
    root: HKEY,
    classes_prefix: &str,
    identity: &InstallIdentity,
    spec: &DocumentAssociationSpec,
    desktop_exe: &Path,
) -> Result<(), InstallError> {
    let prog_id = identity.windows_prog_id(spec);
    let base = format!("{classes_prefix}\\{prog_id}");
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

pub(super) fn unregister_prog_id_and_exts(
    root: HKEY,
    classes_prefix: &str,
    identity: &InstallIdentity,
    spec: &DocumentAssociationSpec,
    cap_assoc_key: &str,
    supported_types_key: &str,
) -> Result<(), InstallError> {
    let prog_id = identity.windows_prog_id(spec);
    reg_delete_tree(root, &format!("{classes_prefix}\\{prog_id}"))?;
    for ext in spec.extensions {
        let dotted = format!(".{ext}");
        reg_delete_value(root, cap_assoc_key, &dotted);
        reg_delete_value(root, supported_types_key, &dotted);
        reg_delete_value(
            root,
            &format!("{classes_prefix}\\{dotted}\\OpenWithProgids"),
            &prog_id,
        );
    }
    Ok(())
}

pub(super) unsafe fn com_query_interface(
    obj: *mut ComObject,
    iid: &GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    let func: unsafe extern "system" fn(*mut ComObject, *const GUID, *mut *mut c_void) -> HRESULT =
        unsafe { std::mem::transmute(*(*obj).vtbl) };
    unsafe { func(obj, iid, out) }
}

pub(super) unsafe fn com_release(obj: *mut ComObject) {
    if obj.is_null() {
        return;
    }
    let func: unsafe extern "system" fn(*mut ComObject) -> u32 =
        unsafe { std::mem::transmute(*(*obj).vtbl.add(2)) };
    unsafe {
        let _ = func(obj);
    }
}

pub(super) unsafe fn shell_link_call_str(obj: *mut ComObject, slot: usize, val: PCWSTR) -> HRESULT {
    let func: unsafe extern "system" fn(*mut ComObject, PCWSTR) -> HRESULT =
        unsafe { std::mem::transmute(*(*obj).vtbl.add(slot)) };
    unsafe { func(obj, val) }
}

pub(super) unsafe fn shell_link_set_icon(
    obj: *mut ComObject,
    icon_path: PCWSTR,
    index: i32,
) -> HRESULT {
    let func: unsafe extern "system" fn(*mut ComObject, PCWSTR, i32) -> HRESULT =
        unsafe { std::mem::transmute(*(*obj).vtbl.add(17)) };
    unsafe { func(obj, icon_path, index) }
}

pub(super) unsafe fn persist_file_save(obj: *mut ComObject, path: PCWSTR) -> HRESULT {
    let func: unsafe extern "system" fn(*mut ComObject, PCWSTR, i32) -> HRESULT =
        unsafe { std::mem::transmute(*(*obj).vtbl.add(6)) };
    unsafe { func(obj, path, 1) }
}

pub(super) unsafe fn property_store_set_value(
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

pub(super) unsafe fn property_store_commit(obj: *mut ComObject) -> HRESULT {
    let func: unsafe extern "system" fn(*mut ComObject) -> HRESULT =
        unsafe { std::mem::transmute(*(*obj).vtbl.add(7)) };
    unsafe { func(obj) }
}

pub(super) fn register_extra_association(
    root: HKEY,
    classes_prefix: &str,
    identity: &InstallIdentity,
    extra: &crate::catalog::ExtraFileAssociation,
    desktop_exe: &Path,
) -> Result<(), InstallError> {
    let prog_id = format!("{}.{}", identity.prog_id_prefix, extra.prog_id_suffix);
    let base = format!("{classes_prefix}\\{prog_id}");
    let exe_str = desktop_exe.to_string_lossy();
    let icon_val = format!("{exe_str},0");
    let cmd = if extra.open_arg_prefix.is_empty() {
        format!("\"{exe_str}\" -- \"%1\"")
    } else {
        format!("\"{exe_str}\" {} \"%1\"", extra.open_arg_prefix)
    };
    reg_set_sz(root, &base, None, extra.display_name)?;
    reg_set_sz(root, &base, Some("FriendlyTypeName"), extra.display_name)?;
    reg_set_sz(root, &format!("{base}\\DefaultIcon"), None, &icon_val)?;
    reg_set_sz(root, &format!("{base}\\shell\\open\\command"), None, &cmd)?;

    let dotted = format!(".{}", extra.extension);
    reg_set_sz(root, &format!("{classes_prefix}\\{dotted}"), None, &prog_id)?;
    reg_set_empty_none(
        root,
        &format!("{classes_prefix}\\{dotted}\\OpenWithProgids"),
        &prog_id,
    )?;
    Ok(())
}

pub(super) fn unregister_extra_association(
    root: HKEY,
    classes_prefix: &str,
    identity: &InstallIdentity,
    extra: &crate::catalog::ExtraFileAssociation,
) -> Result<(), InstallError> {
    let prog_id = format!("{}.{}", identity.prog_id_prefix, extra.prog_id_suffix);
    let dotted = format!(".{}", extra.extension);
    reg_delete_value(
        root,
        &format!("{classes_prefix}\\{dotted}\\OpenWithProgids"),
        &prog_id,
    );
    reg_delete_tree(root, &format!("{classes_prefix}\\{prog_id}"))?;
    Ok(())
}

pub(crate) fn create_windows_lnk(
    lnk_path: &Path,
    target_exe: &Path,
    arguments: Option<&str>,
    working_dir: &Path,
    description: &str,
    app_user_model_id: &str,
) -> Result<(), InstallError> {
    if let Some(parent) = lnk_path.parent()
        && !parent.as_os_str().is_empty()
    {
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
        arguments,
        working_dir,
        description,
        app_user_model_id,
    );
    if need_uninit {
        unsafe { CoUninitialize() };
    }
    res
}

pub(super) fn create_windows_lnk_inner(
    lnk_path: &Path,
    target_exe: &Path,
    arguments: Option<&str>,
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
    let args_w = arguments.map(to_wide);
    let work_w = to_wide(&working_dir.to_string_lossy());
    let desc_w = to_wide(description);
    let lnk_w = to_wide(&lnk_path.to_string_lossy());
    let mut aumid_w = to_wide(app_user_model_id);

    let outcome = (|| -> Result<(), InstallError> {
        let mut h = unsafe { shell_link_call_str(shell_link, 20, target_w.as_ptr()) };
        if h >= 0
            && let Some(args_buf) = args_w.as_deref()
        {
            // IShellLinkW::SetArguments is vtable slot 11.
            h = unsafe { shell_link_call_str(shell_link, 11, args_buf.as_ptr()) };
        }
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

pub(super) fn process_image_path(pid: u32) -> Option<PathBuf> {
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
