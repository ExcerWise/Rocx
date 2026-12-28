use super::*;

#[allow(unsafe_code)]
pub(crate) fn spawn_confined_windows(
    exe: &Path,
    args: &[&str],
    limits: &OsSandboxLimits,
) -> Result<WindowsChild, OsSandboxError> {
    let mut slot = PooledAppContainerSlot::acquire()?;
    let (mut parent_stdin, mut child_stdin) = create_pipe_pair(true)?;
    let (mut parent_stdout, mut child_stdout) = create_pipe_pair(false)?;
    let mut cmdline = build_command_line(exe, args);
    let exe_wide = to_wide_null(exe.as_os_str());
    let proc_info = match spawn_appcontainer(
        &exe_wide,
        &mut cmdline,
        slot.sid.0,
        child_stdin.as_raw(),
        child_stdout.as_raw(),
    ) {
        Ok(pi) => pi,
        Err((Some(ERROR_NO_SYSTEM_RESOURCES), _)) if slot.slot_idx != 0 => {
            // Drop inheritable pipe handles before blocking on slot 0 so concurrent
            // child spawns (`dotnet`, `soffice`, etc.) cannot inherit them and stall EOF.
            drop(child_stdin);
            drop(child_stdout);
            drop(parent_stdin);
            drop(parent_stdout);
            drop(slot);
            slot = PooledAppContainerSlot::acquire_slot_blocking(0, Duration::from_secs(30))?;
            let (ps_in, cs_in) = create_pipe_pair(true)?;
            let (ps_out, cs_out) = create_pipe_pair(false)?;
            parent_stdin = ps_in;
            child_stdin = cs_in;
            parent_stdout = ps_out;
            child_stdout = cs_out;
            let mut fallback_cmdline = build_command_line(exe, args);
            spawn_appcontainer(
                &exe_wide,
                &mut fallback_cmdline,
                slot.sid.0,
                child_stdin.as_raw(),
                child_stdout.as_raw(),
            )
            .map_err(|(_, err)| err)?
        }
        Err((_, err)) => return Err(err),
    };

    drop(child_stdin);
    drop(child_stdout);

    let process = OwnedHandle::new(proc_info.hProcess)
        .ok_or_else(|| OsSandboxError::SpawnFailed("null process handle".to_owned()))?;
    let thread = OwnedHandle::new(proc_info.hThread)
        .ok_or_else(|| OsSandboxError::SpawnFailed("null thread handle".to_owned()))?;

    let job = match attach_job_and_resume(process.as_raw(), thread.as_raw(), limits) {
        Ok(job) => job,
        Err(err) => {
            // SAFETY: Terminate the suspended worker before `slot` drops and releases its mutex.
            unsafe {
                TerminateProcess(process.as_raw(), 1);
                WaitForSingleObject(process.as_raw(), 1_000);
            }
            return Err(err);
        }
    };

    Ok(WindowsChild {
        job,
        process,
        stdin_write: Some(parent_stdin.into_file()),
        stdout_read: Some(parent_stdout.into_file()),
        killed_by_supervisor: false,
        max_memory_bytes: limits.max_memory_bytes,
        max_cpu_ticks: cpu_seconds_to_job_ticks(limits.max_cpu_seconds),
        _appcontainer_slot: slot,
    })
}

#[allow(unsafe_code)]
pub(super) fn spawn_appcontainer(
    exe_wide: &[u16],
    cmdline: &mut [u16],
    ac_sid: PSID,
    child_stdin: HANDLE,
    child_stdout: HANDLE,
) -> Result<PROCESS_INFORMATION, (Option<u32>, OsSandboxError)> {
    let system_root = resolve_system_root();
    let current_dir = to_wide_null(&system_root);
    let env_block = build_minimal_unicode_env(&system_root);
    let launch = AppContainerLaunch {
        exe_wide,
        current_dir: &current_dir,
        env_block: &env_block,
        ac_sid,
        child_stdin,
        child_stdout,
    };

    let mut retry_cmdline = cmdline.to_vec();
    match create_appcontainer_process(&launch, cmdline) {
        Ok(pi) => Ok(pi),
        Err(ERROR_ACCESS_DENIED) => {
            {
                let _acl_guard = EXE_ACL_LOCK.lock().unwrap_or_else(|e| e.into_inner());
                grant_all_app_packages_rx_on_exe(exe_wide).map_err(|err| (None, err))?;
            }
            create_appcontainer_process(&launch, &mut retry_cmdline).map_err(|code| {
                (
                    Some(code),
                    OsSandboxError::SpawnFailed(format!(
                        "CreateProcessW (AppContainer) failed after RX ACL grant with win32 error {code}"
                    )),
                )
            })
        }
        Err(code) => Err((
            Some(code),
            OsSandboxError::SpawnFailed(format!(
                "CreateProcessW (AppContainer) failed with win32 error {code}"
            )),
        )),
    }
}

#[allow(unsafe_code)]
pub(super) fn create_appcontainer_process(
    launch: &AppContainerLaunch<'_>,
    cmdline: &mut [u16],
) -> Result<PROCESS_INFORMATION, u32> {
    let mut sec_caps = SECURITY_CAPABILITIES {
        AppContainerSid: launch.ac_sid,
        Capabilities: null_mut(),
        CapabilityCount: 0,
        Reserved: 0,
    };
    let handle_list: [HANDLE; 2] = [launch.child_stdin, launch.child_stdout];
    let mitigation_flags = base_mitigation_flags();

    let mut attrs = ProcAttrList::new(3).map_err(|_| ERROR_ACCESS_DENIED)?;
    attrs
        .update(
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            handle_list.as_ptr() as *const c_void,
            size_of::<[HANDLE; 2]>(),
        )
        .map_err(|_| unsafe { GetLastError() })?;
    attrs
        .update(
            PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY,
            (&mitigation_flags as *const u64) as *const c_void,
            size_of::<u64>(),
        )
        .map_err(|_| unsafe { GetLastError() })?;
    attrs
        .update(
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
            (&sec_caps as *const SECURITY_CAPABILITIES) as *const c_void,
            size_of::<SECURITY_CAPABILITIES>(),
        )
        .map_err(|_| unsafe { GetLastError() })?;

    let si = build_startup_info(launch.child_stdin, launch.child_stdout, attrs.as_ptr());
    let mut pi: PROCESS_INFORMATION = unsafe { zeroed() };
    let flags = CREATE_SUSPENDED
        | CREATE_NO_WINDOW
        | CREATE_UNICODE_ENVIRONMENT
        | EXTENDED_STARTUPINFO_PRESENT;

    // SAFETY: `launch` fields, `cmdline`, `launch.env_block`, and `si` remain valid for `CreateProcessW`.
    let ok = unsafe {
        CreateProcessW(
            launch.exe_wide.as_ptr(),
            cmdline.as_mut_ptr(),
            null(),
            null(),
            1,
            flags,
            launch.env_block.as_ptr() as *const c_void,
            launch.current_dir.as_ptr(),
            &si.StartupInfo,
            &mut pi,
        )
    };
    let _ = &mut sec_caps;
    if ok != 0 {
        Ok(pi)
    } else {
        Err(unsafe { GetLastError() })
    }
}

#[allow(unsafe_code)]
pub(super) fn grant_all_app_packages_rx_on_exe(exe_wide: &[u16]) -> Result<(), OsSandboxError> {
    let mut all_app_packages_sid = [0u8; SECURITY_MAX_SID_SIZE as usize];
    let mut sid_len = all_app_packages_sid.len() as u32;
    // SAFETY: Creating well-known `ALL APPLICATION PACKAGES` SID (`S-1-15-2-1`) into sized buffer.
    let sid_ok = unsafe {
        CreateWellKnownSid(
            WinBuiltinAnyPackageSid,
            null_mut(),
            all_app_packages_sid.as_mut_ptr() as PSID,
            &mut sid_len,
        )
    };
    if sid_ok == 0 {
        return Err(last_win32_err(
            OsSandboxError::ConfinementFailed,
            "CreateWellKnownSid(WinBuiltinAnyPackageSid) failed",
        ));
    }

    let mut old_dacl: *mut ACL = null_mut();
    let mut sd: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: Querying existing DACL on the single worker executable file.
    let rc_get = unsafe {
        GetNamedSecurityInfoW(
            exe_wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut old_dacl,
            null_mut(),
            &mut sd,
        )
    };
    if rc_get != ERROR_SUCCESS {
        return Err(OsSandboxError::ConfinementFailed(format!(
            "GetNamedSecurityInfoW on worker binary failed (win32 error {rc_get})"
        )));
    }

    let ea = EXPLICIT_ACCESS_W {
        grfAccessPermissions: FILE_GENERIC_READ | FILE_GENERIC_EXECUTE,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: NO_INHERITANCE,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: 0,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: 0,
            ptstrName: all_app_packages_sid.as_mut_ptr() as *mut u16,
        },
    };
    let mut new_dacl: *mut ACL = null_mut();
    // SAFETY: Adding single-file RX ACE for `ALL APPLICATION PACKAGES` into a newly allocated ACL.
    let rc_acl = unsafe { SetEntriesInAclW(1, &ea, old_dacl, &mut new_dacl) };
    if rc_acl != ERROR_SUCCESS {
        // SAFETY: Free `sd` allocated by `GetNamedSecurityInfoW`.
        unsafe {
            LocalFree(sd);
        }
        return Err(OsSandboxError::ConfinementFailed(format!(
            "SetEntriesInAclW on worker binary failed (win32 error {rc_acl})"
        )));
    }

    // SAFETY: Applying updated DACL to ONLY the worker executable file (`exe_wide`).
    let rc_set = unsafe {
        SetNamedSecurityInfoW(
            exe_wide.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            new_dacl,
            null(),
        )
    };
    // SAFETY: Free Win32 allocations from `SetEntriesInAclW` and `GetNamedSecurityInfoW`.
    unsafe {
        LocalFree(new_dacl as *mut c_void);
        LocalFree(sd);
    }
    if rc_set != ERROR_SUCCESS {
        return Err(OsSandboxError::ConfinementFailed(format!(
            "SetNamedSecurityInfoW on worker binary failed (win32 error {rc_set})"
        )));
    }
    Ok(())
}

pub(super) fn base_mitigation_flags() -> u64 {
    MITIGATION_STRICT_HANDLE_CHECKS_ALWAYS_ON
        | MITIGATION_WIN32K_DISABLE_ALWAYS_ON
        | MITIGATION_EXTENSION_POINT_DISABLE_ALWAYS_ON
        | MITIGATION_PROHIBIT_DYNAMIC_CODE_ALWAYS_ON
        | MITIGATION_IMAGE_LOAD_NO_REMOTE_ALWAYS_ON
        | MITIGATION_IMAGE_LOAD_NO_LOW_LABEL_ALWAYS_ON
}

#[allow(unsafe_code)]
pub(super) fn build_startup_info(
    child_stdin: HANDLE,
    child_stdout: HANDLE,
    attr_list: LPPROC_THREAD_ATTRIBUTE_LIST,
) -> STARTUPINFOEXW {
    let mut si: STARTUPINFOEXW = unsafe { zeroed() };
    si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.StartupInfo.hStdInput = child_stdin;
    si.StartupInfo.hStdOutput = child_stdout;
    si.StartupInfo.hStdError = INVALID_HANDLE_VALUE;
    si.lpAttributeList = attr_list;
    si
}

pub(super) fn slot_profile_name(slot: usize) -> String {
    if slot == 0 {
        "Rocx.DocumentSandbox.Worker".to_owned()
    } else {
        format!("Rocx.Worker.Slot.{slot:02}")
    }
}

pub(super) fn slot_mutex_name(slot: usize) -> String {
    format!("Local\\Rocx.Worker.Slot.{slot:02}")
}

#[allow(unsafe_code)]
pub(super) fn open_slot_mutex(slot: usize) -> Result<OwnedHandle, OsSandboxError> {
    let mutex_wide = to_wide_null(OsStr::new(&slot_mutex_name(slot)));
    // SAFETY: `mutex_wide` is a null-terminated UTF-16 named mutex string.
    let handle = unsafe { CreateMutexW(null(), 0, mutex_wide.as_ptr()) };
    OwnedHandle::new(handle).ok_or_else(|| {
        last_win32_err(
            OsSandboxError::ConfinementFailed,
            "CreateMutexW for AppContainer slot failed",
        )
    })
}

#[allow(unsafe_code)]
pub(super) fn ensure_slot_profile(name: &str) -> Result<OwnedAppContainerSid, OsSandboxError> {
    const HRESULT_ALREADY_EXISTS: i32 = 0x8007_00B7u32 as i32;
    const HRESULT_SHARING_VIOLATION: i32 = 0x8007_0020u32 as i32;
    const HRESULT_E_UNEXPECTED: i32 = 0x8000_FFFFu32 as i32;

    let name_wide = to_wide_null(OsStr::new(name));
    let display = to_wide_null(OsStr::new("Rocx Document Sandbox Worker"));
    let desc = to_wide_null(OsStr::new("Pooled zero-privilege document parser worker"));
    let _profile_guard = APPCONTAINER_PROFILE_LOCK
        .lock()
        .unwrap_or_else(|e| e.into_inner());

    for attempt in 1..=10u64 {
        let mut sid: PSID = null_mut();
        // SAFETY: All strings are null-terminated UTF-16 slices and `sid` receives the allocated PSID.
        let hr = unsafe {
            CreateAppContainerProfile(
                name_wide.as_ptr(),
                display.as_ptr(),
                desc.as_ptr(),
                null(),
                0,
                &mut sid,
            )
        };
        if hr >= 0 && !sid.is_null() {
            return Ok(OwnedAppContainerSid(sid));
        }
        if hr == HRESULT_ALREADY_EXISTS {
            let mut existing_sid: PSID = null_mut();
            // SAFETY: `name_wide` is a null-terminated UTF-16 AppContainer name.
            let derive_hr = unsafe {
                DeriveAppContainerSidFromAppContainerName(name_wide.as_ptr(), &mut existing_sid)
            };
            if derive_hr >= 0 && !existing_sid.is_null() {
                return Ok(OwnedAppContainerSid(existing_sid));
            }
            return Err(OsSandboxError::ConfinementFailed(format!(
                "DeriveAppContainerSidFromAppContainerName failed: 0x{:08X}",
                derive_hr as u32
            )));
        }
        if matches!(hr, HRESULT_SHARING_VIOLATION | HRESULT_E_UNEXPECTED) && attempt < 10 {
            std::thread::sleep(Duration::from_millis(20 * attempt));
            continue;
        }
        return Err(OsSandboxError::ConfinementFailed(format!(
            "CreateAppContainerProfile failed: 0x{:08X}",
            hr as u32
        )));
    }

    Err(OsSandboxError::ConfinementFailed(
        "CreateAppContainerProfile exhausted retries".to_owned(),
    ))
}

pub(super) fn is_valid_system_root(val: &OsStr) -> bool {
    !val.is_empty() && val.encode_wide().all(|u| u != 0 && u != u16::from(b'='))
}

pub(super) fn resolve_system_root() -> OsString {
    match std::env::var_os("SystemRoot") {
        Some(val) if is_valid_system_root(&val) => val,
        _ => OsString::from(r"C:\Windows"),
    }
}

pub(super) fn build_minimal_unicode_env(system_root: &OsStr) -> Vec<u16> {
    let effective_root = if is_valid_system_root(system_root) {
        system_root
    } else {
        OsStr::new(r"C:\Windows")
    };
    let root_wide: Vec<u16> = effective_root.encode_wide().collect();
    let trimmed_root = root_wide
        .strip_suffix(&[u16::from(b'\\')])
        .unwrap_or(&root_wide);
    let drive_wide: [u16; 2] = if trimmed_root.len() >= 2
        && ((u16::from(b'A')..=u16::from(b'Z')).contains(&trimmed_root[0])
            || (u16::from(b'a')..=u16::from(b'z')).contains(&trimmed_root[0]))
        && trimmed_root[1] == u16::from(b':')
    {
        [trimmed_root[0], trimmed_root[1]]
    } else {
        [u16::from(b'C'), u16::from(b':')]
    };
    let mut system32_wide = trimmed_root.to_vec();
    system32_wide.extend(OsStr::new(r"\System32").encode_wide());
    let mut temp_wide = trimmed_root.to_vec();
    temp_wide.extend(OsStr::new(r"\Temp").encode_wide());

    let mut env = Vec::new();
    let entries: [(&str, &[u16]); 8] = [
        ("LOCALAPPDATA", &temp_wide),
        ("Path", &system32_wide),
        ("SystemDrive", &drive_wide),
        ("SystemRoot", &root_wide),
        ("TEMP", &temp_wide),
        ("TMP", &temp_wide),
        ("USERPROFILE", &temp_wide),
        ("windir", &root_wide),
    ];
    for (key, val) in entries {
        env.extend(OsStr::new(key).encode_wide());
        env.push(u16::from(b'='));
        env.extend_from_slice(val);
        env.push(0);
    }
    env.push(0);
    env
}

pub(super) const fn cpu_seconds_to_job_ticks(seconds: u32) -> i64 {
    const TICKS_PER_SECOND: i64 = 10_000_000;
    (seconds as i64).saturating_mul(TICKS_PER_SECOND)
}

pub(super) const fn is_resource_limit_exit_code(code: u32) -> bool {
    const STATUS_NO_MEMORY: u32 = 0xC000_0017;
    const STATUS_COMMITMENT_LIMIT: u32 = 0xC000_012D;
    code == STATUS_NO_MEMORY
        || code == STATUS_COMMITMENT_LIMIT
        || code == ERROR_NOT_ENOUGH_QUOTA
        || code == (STATUS_QUOTA_EXCEEDED as u32)
}

#[allow(unsafe_code)]
pub(super) fn create_pipe_pair(
    child_reads: bool,
) -> Result<(OwnedHandle, OwnedHandle), OsSandboxError> {
    let sa = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    };
    let mut read_raw: HANDLE = null_mut();
    let mut write_raw: HANDLE = null_mut();
    // SAFETY: `CreatePipe` populates `read_raw` and `write_raw` using `sa`.
    let ok = unsafe { CreatePipe(&mut read_raw, &mut write_raw, &sa, 0) };
    if ok == 0 {
        return Err(last_win32_err(
            OsSandboxError::SpawnFailed,
            "CreatePipe failed",
        ));
    }
    let read_h = OwnedHandle::new(read_raw)
        .ok_or_else(|| OsSandboxError::SpawnFailed("null pipe read handle".to_owned()))?;
    let write_h = OwnedHandle::new(write_raw)
        .ok_or_else(|| OsSandboxError::SpawnFailed("null pipe write handle".to_owned()))?;

    let (parent_h, child_h) = if child_reads {
        (write_h, read_h)
    } else {
        (read_h, write_h)
    };

    // SAFETY: Clear `HANDLE_FLAG_INHERIT` on parent's end so only the child end is inherited.
    let ok_inherit = unsafe { SetHandleInformation(parent_h.as_raw(), HANDLE_FLAG_INHERIT, 0) };
    if ok_inherit == 0 {
        return Err(last_win32_err(
            OsSandboxError::SpawnFailed,
            "SetHandleInformation failed",
        ));
    }
    Ok((parent_h, child_h))
}

#[allow(unsafe_code)]
pub(super) fn create_confined_job(limits: &OsSandboxLimits) -> Result<OwnedHandle, OsSandboxError> {
    // SAFETY: Creating an anonymous Job Object.
    let job_raw = unsafe { CreateJobObjectW(null(), null()) };
    let job = OwnedHandle::new(job_raw).ok_or_else(|| {
        last_win32_err(
            OsSandboxError::ResourceLimitFailed,
            "CreateJobObjectW failed",
        )
    })?;

    let mut ext: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
    ext.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | JOB_OBJECT_LIMIT_ACTIVE_PROCESS
        | JOB_OBJECT_LIMIT_PROCESS_MEMORY
        | JOB_OBJECT_LIMIT_JOB_MEMORY
        | JOB_OBJECT_LIMIT_PROCESS_TIME
        | JOB_OBJECT_LIMIT_JOB_TIME
        | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
    ext.BasicLimitInformation.ActiveProcessLimit = 1;
    let cpu_ticks = cpu_seconds_to_job_ticks(limits.max_cpu_seconds);
    ext.BasicLimitInformation.PerProcessUserTimeLimit = cpu_ticks;
    ext.BasicLimitInformation.PerJobUserTimeLimit = cpu_ticks;
    let mem_cap = usize::try_from(limits.max_memory_bytes).unwrap_or(usize::MAX);
    ext.ProcessMemoryLimit = mem_cap;
    ext.JobMemoryLimit = mem_cap;

    // SAFETY: Applying extended memory/CPU/process limits to the newly created job.
    let ok_ext = unsafe {
        SetInformationJobObject(
            job.as_raw(),
            JobObjectExtendedLimitInformation,
            (&ext as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION) as *const c_void,
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    };
    if ok_ext == 0 {
        return Err(last_win32_err(
            OsSandboxError::ResourceLimitFailed,
            "SetInformationJobObject(ExtendedLimitInformation) failed",
        ));
    }

    let end_of_job = JOBOBJECT_END_OF_JOB_TIME_INFORMATION {
        EndOfJobTimeAction: JOB_OBJECT_TERMINATE_AT_END_OF_JOB,
    };
    // SAFETY: Explicitly terminate the job immediately when CPU user-time limit is exhausted.
    let ok_eoj = unsafe {
        SetInformationJobObject(
            job.as_raw(),
            JobObjectEndOfJobTimeInformation,
            (&end_of_job as *const JOBOBJECT_END_OF_JOB_TIME_INFORMATION) as *const c_void,
            size_of::<JOBOBJECT_END_OF_JOB_TIME_INFORMATION>() as u32,
        )
    };
    if ok_eoj == 0 {
        return Err(last_win32_err(
            OsSandboxError::ResourceLimitFailed,
            "SetInformationJobObject(EndOfJobTimeInformation) failed",
        ));
    }

    let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
        UIRestrictionsClass: JOB_OBJECT_UILIMIT_HANDLES
            | JOB_OBJECT_UILIMIT_READCLIPBOARD
            | JOB_OBJECT_UILIMIT_WRITECLIPBOARD
            | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
            | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
            | JOB_OBJECT_UILIMIT_GLOBALATOMS
            | JOB_OBJECT_UILIMIT_DESKTOP
            | JOB_OBJECT_UILIMIT_EXITWINDOWS,
    };
    // SAFETY: Restricting all Win32 UI interactions for the job.
    let ok_ui = unsafe {
        SetInformationJobObject(
            job.as_raw(),
            JobObjectBasicUIRestrictions,
            (&ui as *const JOBOBJECT_BASIC_UI_RESTRICTIONS) as *const c_void,
            size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>() as u32,
        )
    };
    if ok_ui == 0 {
        return Err(last_win32_err(
            OsSandboxError::ResourceLimitFailed,
            "SetInformationJobObject(BasicUIRestrictions) failed",
        ));
    }
    Ok(job)
}

#[allow(unsafe_code)]
pub(super) fn attach_job_and_resume(
    proc_handle: HANDLE,
    thread_handle: HANDLE,
    limits: &OsSandboxLimits,
) -> Result<OwnedHandle, OsSandboxError> {
    let job = create_confined_job(limits)?;

    // SAFETY: Assigning the suspended worker process to the confined Job Object before resuming.
    let ok_assign = unsafe { AssignProcessToJobObject(job.as_raw(), proc_handle) };
    if ok_assign == 0 {
        return Err(last_win32_err(
            OsSandboxError::ResourceLimitFailed,
            "AssignProcessToJobObject failed",
        ));
    }

    // SAFETY: Resuming the suspended worker thread now that job limits are active.
    let prev_suspend = unsafe { ResumeThread(thread_handle) };
    if prev_suspend == u32::MAX {
        return Err(last_win32_err(
            OsSandboxError::SpawnFailed,
            "ResumeThread failed",
        ));
    }
    Ok(job)
}

#[allow(unsafe_code)]
pub(crate) fn enter_worker_sandbox_windows(
    _limits: &OsSandboxLimits,
) -> Result<(), OsSandboxError> {
    // Memory and CPU time limits are enforced kernel-side on the parent-owned Job Object before
    // `ResumeThread` so the confined worker cannot inspect or relax them.
    // Suppress Windows crash/error dialogs so stack overflows and fatal faults terminate cleanly.
    // SAFETY: Setting process-wide error mode flags in the worker before reading untrusted input.
    unsafe {
        SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX);
    }

    // Block child process creation inside the worker.
    let mut child_pol: PROCESS_MITIGATION_CHILD_PROCESS_POLICY = unsafe { zeroed() };
    child_pol.Anonymous.Flags = 0x1; // NoChildProcessCreation
    set_or_verify_mitigation(
        ProcessChildProcessPolicy,
        (&child_pol as *const PROCESS_MITIGATION_CHILD_PROCESS_POLICY) as *const c_void,
        size_of::<PROCESS_MITIGATION_CHILD_PROCESS_POLICY>(),
        0x1,
        "ProcessChildProcessPolicy",
    )?;

    let mut dyn_pol: PROCESS_MITIGATION_DYNAMIC_CODE_POLICY = unsafe { zeroed() };
    dyn_pol.Anonymous.Flags = 0x1; // ProhibitDynamicCode
    set_or_verify_mitigation(
        ProcessDynamicCodePolicy,
        (&dyn_pol as *const PROCESS_MITIGATION_DYNAMIC_CODE_POLICY) as *const c_void,
        size_of::<PROCESS_MITIGATION_DYNAMIC_CODE_POLICY>(),
        0x1,
        "ProcessDynamicCodePolicy",
    )?;

    let mut handle_pol: PROCESS_MITIGATION_STRICT_HANDLE_CHECK_POLICY = unsafe { zeroed() };
    handle_pol.Anonymous.Flags = 0x3; // RaiseExceptionOnInvalidHandleReference | HandleExceptionsPermanentlyEnabled
    set_or_verify_mitigation(
        ProcessStrictHandleCheckPolicy,
        (&handle_pol as *const PROCESS_MITIGATION_STRICT_HANDLE_CHECK_POLICY) as *const c_void,
        size_of::<PROCESS_MITIGATION_STRICT_HANDLE_CHECK_POLICY>(),
        0x3,
        "ProcessStrictHandleCheckPolicy",
    )?;

    let mut sys_pol: PROCESS_MITIGATION_SYSTEM_CALL_DISABLE_POLICY = unsafe { zeroed() };
    sys_pol.Anonymous.Flags = 0x1; // DisallowWin32kSystemCalls
    set_or_verify_mitigation(
        ProcessSystemCallDisablePolicy,
        (&sys_pol as *const PROCESS_MITIGATION_SYSTEM_CALL_DISABLE_POLICY) as *const c_void,
        size_of::<PROCESS_MITIGATION_SYSTEM_CALL_DISABLE_POLICY>(),
        0x1,
        "ProcessSystemCallDisablePolicy",
    )?;

    let mut img_pol: PROCESS_MITIGATION_IMAGE_LOAD_POLICY = unsafe { zeroed() };
    img_pol.Anonymous.Flags = 0x3; // NoRemoteImages | NoLowMandatoryLabelImages
    set_or_verify_mitigation(
        ProcessImageLoadPolicy,
        (&img_pol as *const PROCESS_MITIGATION_IMAGE_LOAD_POLICY) as *const c_void,
        size_of::<PROCESS_MITIGATION_IMAGE_LOAD_POLICY>(),
        0x3,
        "ProcessImageLoadPolicy",
    )?;

    Ok(())
}

#[allow(unsafe_code)]
pub(super) fn set_or_verify_mitigation(
    policy: i32,
    buf: *const c_void,
    len: usize,
    expected_mask: u32,
    label: &str,
) -> Result<(), OsSandboxError> {
    // SAFETY: Caller passes a properly sized `PROCESS_MITIGATION_*_POLICY` struct pointer.
    let ok = unsafe { SetProcessMitigationPolicy(policy, buf, len) };
    if ok != 0 {
        return Ok(());
    }
    let mut current_flags: u32 = 0;
    // SAFETY: All checked mitigation policy structs begin with a 4-byte `u32` flags word.
    let got = unsafe {
        GetProcessMitigationPolicy(
            GetCurrentProcess(),
            policy,
            (&mut current_flags as *mut u32) as *mut c_void,
            size_of::<u32>(),
        )
    };
    if got != 0 && (current_flags & expected_mask) == expected_mask {
        return Ok(());
    }
    Err(last_win32_err(
        OsSandboxError::ConfinementFailed,
        &format!("SetProcessMitigationPolicy({label}) failed"),
    ))
}

pub(super) fn to_wide_null(s: &std::ffi::OsStr) -> Vec<u16> {
    let mut out: Vec<u16> = s.encode_wide().collect();
    out.push(0);
    out
}

pub(super) fn build_command_line(exe: &Path, args: &[&str]) -> Vec<u16> {
    let mut line = String::new();
    push_quoted_arg(&mut line, &exe.to_string_lossy());
    for arg in args {
        line.push(' ');
        push_quoted_arg(&mut line, arg);
    }
    let mut wide: Vec<u16> = line.encode_utf16().collect();
    wide.push(0);
    wide
}

pub(super) fn push_quoted_arg(out: &mut String, arg: &str) {
    let needs_quotes = arg.is_empty() || arg.contains([' ', '\t', '"']);
    if !needs_quotes {
        out.push_str(arg);
        return;
    }
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..(backslashes * 2 + 1) {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            out.push(ch);
            backslashes = 0;
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
}

#[allow(unsafe_code)]
pub(super) fn last_win32_err(ctor: fn(String) -> OsSandboxError, context: &str) -> OsSandboxError {
    // SAFETY: Reading Win32 thread-local last error.
    let code = unsafe { GetLastError() };
    ctor(format!("{context} (win32 error {code})"))
}
