//! Windows AppContainer / Untrusted Restricted Token + Job Object + Process Mitigation confinement.

use std::ffi::{OsStr, OsString, c_void};
use std::fs::File;
use std::mem::{size_of, zeroed};
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::FromRawHandle as _;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_NOT_ENOUGH_QUOTA, ERROR_SUCCESS, GetLastError, HANDLE,
    HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, LocalFree, STATUS_QUOTA_EXCEEDED,
    SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW, SE_FILE_OBJECT, SetEntriesInAclW,
    SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_W,
};
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
};
use windows_sys::Win32::Security::{
    ACL, CreateWellKnownSid, DACL_SECURITY_INFORMATION, FreeSid, NO_INHERITANCE,
    PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES, SECURITY_CAPABILITIES, SECURITY_MAX_SID_SIZE,
    WinBuiltinAnyPackageSid,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_GENERIC_EXECUTE, FILE_GENERIC_READ};
use windows_sys::Win32::System::Diagnostics::Debug::{
    SEM_FAILCRITICALERRORS, SEM_NOGPFAULTERRORBOX, SEM_NOOPENFILEERRORBOX, SetErrorMode,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
    JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_JOB_MEMORY,
    JOB_OBJECT_LIMIT_JOB_TIME, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    JOB_OBJECT_LIMIT_PROCESS_TIME, JOB_OBJECT_TERMINATE_AT_END_OF_JOB, JOB_OBJECT_UILIMIT_DESKTOP,
    JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS,
    JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES, JOB_OBJECT_UILIMIT_READCLIPBOARD,
    JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS, JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_BASIC_UI_RESTRICTIONS,
    JOBOBJECT_END_OF_JOB_TIME_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicAccountingInformation, JobObjectBasicUIRestrictions,
    JobObjectEndOfJobTimeInformation, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::SystemServices::{
    PROCESS_MITIGATION_CHILD_PROCESS_POLICY, PROCESS_MITIGATION_DYNAMIC_CODE_POLICY,
    PROCESS_MITIGATION_IMAGE_LOAD_POLICY, PROCESS_MITIGATION_STRICT_HANDLE_CHECK_POLICY,
    PROCESS_MITIGATION_SYSTEM_CALL_DISABLE_POLICY,
};
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateMutexW, CreateProcessW,
    DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
    GetExitCodeProcess, GetProcessMitigationPolicy, InitializeProcThreadAttributeList,
    LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
    PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
    PROCESS_INFORMATION, ProcessChildProcessPolicy, ProcessDynamicCodePolicy,
    ProcessImageLoadPolicy, ProcessStrictHandleCheckPolicy, ProcessSystemCallDisablePolicy,
    ReleaseMutex, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, SetProcessMitigationPolicy,
    TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};

use crate::{OsSandboxError, OsSandboxLimits, WorkerExitStatus};

const STILL_ACTIVE_CODE: u32 = 259;

const MITIGATION_STRICT_HANDLE_CHECKS_ALWAYS_ON: u64 = 1u64 << 24;
const MITIGATION_WIN32K_DISABLE_ALWAYS_ON: u64 = 1u64 << 28;
const MITIGATION_EXTENSION_POINT_DISABLE_ALWAYS_ON: u64 = 1u64 << 32;
const MITIGATION_PROHIBIT_DYNAMIC_CODE_ALWAYS_ON: u64 = 1u64 << 36;
const MITIGATION_IMAGE_LOAD_NO_REMOTE_ALWAYS_ON: u64 = 1u64 << 52;
const MITIGATION_IMAGE_LOAD_NO_LOW_LABEL_ALWAYS_ON: u64 = 1u64 << 56;

struct OwnedHandle(HANDLE);

#[allow(unsafe_code)]
impl OwnedHandle {
    fn new(raw: HANDLE) -> Option<Self> {
        if raw.is_null() || raw == INVALID_HANDLE_VALUE {
            None
        } else {
            Some(Self(raw))
        }
    }

    fn as_raw(&self) -> HANDLE {
        self.0
    }

    fn into_file(self) -> File {
        let raw = self.0;
        std::mem::forget(self);
        // SAFETY: `raw` is a valid, exclusively owned Win32 pipe handle.
        unsafe { File::from_raw_handle(raw) }
    }
}

#[allow(unsafe_code)]
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_null() && self.0 != INVALID_HANDLE_VALUE {
            // SAFETY: `self.0` is an exclusively owned valid Win32 handle.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

struct OwnedAppContainerSid(PSID);

#[allow(unsafe_code)]
impl Drop for OwnedAppContainerSid {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was allocated by `CreateAppContainerProfile` or `DeriveAppContainerSidFromAppContainerName`.
            unsafe {
                FreeSid(self.0);
            }
        }
    }
}

struct ProcAttrList {
    buf: Vec<u8>,
}

#[allow(unsafe_code)]
impl ProcAttrList {
    fn new(attribute_count: u32) -> Result<Self, OsSandboxError> {
        let mut size: usize = 0;
        // SAFETY: Querying required byte size with null list buffer is standard Win32 protocol.
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), attribute_count, 0, &mut size);
        }
        if size == 0 {
            return Err(last_win32_err(
                OsSandboxError::ConfinementFailed,
                "InitializeProcThreadAttributeList size query failed",
            ));
        }
        let mut buf = vec![0u8; size];
        // SAFETY: `buf` has exact `size` bytes reported by `InitializeProcThreadAttributeList`.
        let ok = unsafe {
            InitializeProcThreadAttributeList(
                buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST,
                attribute_count,
                0,
                &mut size,
            )
        };
        if ok == 0 {
            return Err(last_win32_err(
                OsSandboxError::ConfinementFailed,
                "InitializeProcThreadAttributeList failed",
            ));
        }
        Ok(Self { buf })
    }

    fn as_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.buf.as_mut_ptr() as LPPROC_THREAD_ATTRIBUTE_LIST
    }

    fn update(
        &mut self,
        attribute: u32,
        value: *const c_void,
        size: usize,
    ) -> Result<(), OsSandboxError> {
        // SAFETY: `self.buf` is initialized and caller keeps pointed data alive across `CreateProcess`.
        let ok = unsafe {
            UpdateProcThreadAttribute(
                self.as_ptr(),
                0,
                attribute as usize,
                value,
                size,
                null_mut(),
                null(),
            )
        };
        if ok == 0 {
            return Err(last_win32_err(
                OsSandboxError::ConfinementFailed,
                "UpdateProcThreadAttribute failed",
            ));
        }
        Ok(())
    }
}

#[allow(unsafe_code)]
impl Drop for ProcAttrList {
    fn drop(&mut self) {
        // SAFETY: `self.buf` was initialized by `InitializeProcThreadAttributeList`.
        unsafe {
            DeleteProcThreadAttributeList(self.as_ptr());
        }
    }
}

pub(crate) struct WindowsChild {
    job: OwnedHandle,
    process: OwnedHandle,
    stdin_write: Option<File>,
    stdout_read: Option<File>,
    killed_by_supervisor: bool,
    max_memory_bytes: u64,
    max_cpu_ticks: i64,
    // Dropped last after job/process handles are closed so the slot mutex stays held until exit.
    _appcontainer_slot: PooledAppContainerSlot,
}

#[allow(unsafe_code)]
impl WindowsChild {
    pub(crate) fn take_stdin(&mut self) -> Option<File> {
        self.stdin_write.take()
    }

    pub(crate) fn take_stdout(&mut self) -> Option<File> {
        self.stdout_read.take()
    }

    pub(crate) fn current_rss_bytes(&self) -> Option<u64> {
        let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { zeroed() };
        counters.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        // SAFETY: `self.process` is a valid process handle and `counters` is sized via `cb`.
        let ok =
            unsafe { K32GetProcessMemoryInfo(self.process.as_raw(), &mut counters, counters.cb) };
        if ok == 0 {
            None
        } else {
            Some(counters.WorkingSetSize as u64)
        }
    }

    fn job_user_time_ticks(&self) -> Option<i64> {
        let mut info: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = unsafe { zeroed() };
        // SAFETY: `self.job` is a valid Win32 job handle and `info` matches `JobObjectBasicAccountingInformation`.
        let ok = unsafe {
            QueryInformationJobObject(
                self.job.as_raw(),
                JobObjectBasicAccountingInformation,
                (&mut info as *mut JOBOBJECT_BASIC_ACCOUNTING_INFORMATION) as *mut c_void,
                size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                null_mut(),
            )
        };
        if ok == 0 {
            None
        } else {
            Some(info.TotalUserTime)
        }
    }

    pub(crate) fn try_wait(&mut self) -> Result<Option<WorkerExitStatus>, OsSandboxError> {
        // SAFETY: `self.process` is a valid Win32 process handle.
        let wait_res = unsafe { WaitForSingleObject(self.process.as_raw(), 0) };
        if wait_res == WAIT_TIMEOUT {
            return Ok(None);
        }
        if wait_res != WAIT_OBJECT_0 {
            return Err(OsSandboxError::Io(std::io::Error::last_os_error()));
        }
        self.classify_exit()
    }

    pub(crate) fn wait(&mut self) -> Result<WorkerExitStatus, OsSandboxError> {
        // SAFETY: `self.process` is a valid Win32 process handle.
        let wait_res = unsafe { WaitForSingleObject(self.process.as_raw(), u32::MAX) };
        if wait_res != WAIT_OBJECT_0 {
            return Err(OsSandboxError::Io(std::io::Error::last_os_error()));
        }
        match self.classify_exit()? {
            Some(status) => Ok(status),
            None => Ok(WorkerExitStatus::Exited(0)),
        }
    }

    fn classify_exit(&self) -> Result<Option<WorkerExitStatus>, OsSandboxError> {
        let mut code: u32 = 0;
        // SAFETY: `self.process` is a valid Win32 process handle.
        let ok = unsafe { GetExitCodeProcess(self.process.as_raw(), &mut code) };
        if ok == 0 {
            return Err(OsSandboxError::Io(std::io::Error::last_os_error()));
        }
        if code == STILL_ACTIVE_CODE {
            return Ok(None);
        }
        if self.killed_by_supervisor {
            return Ok(Some(WorkerExitStatus::KilledBySupervisor));
        }
        if is_resource_limit_exit_code(code) {
            return Ok(Some(WorkerExitStatus::KilledByLimit));
        }
        if code != 0
            && self
                .job_user_time_ticks()
                .is_some_and(|ticks| ticks >= self.max_cpu_ticks)
        {
            return Ok(Some(WorkerExitStatus::KilledByLimit));
        }
        if let Some(rss) = self.current_rss_bytes()
            && rss >= self.max_memory_bytes
        {
            return Ok(Some(WorkerExitStatus::KilledByLimit));
        }
        const RUST_OOM_EXIT: u32 = 0xC000_0409; // STATUS_STACK_BUFFER_OVERRUN / abort
        if code >= 0xC000_0000 || code == RUST_OOM_EXIT {
            return Ok(Some(WorkerExitStatus::TerminatedBySignal(code as i32)));
        }
        Ok(Some(WorkerExitStatus::Exited(code as i32)))
    }

    pub(crate) fn terminate_hard(&mut self) -> Result<(), OsSandboxError> {
        let mut code: u32 = 0;
        // SAFETY: `self.process` is valid; check whether process is still active before killing.
        let active = unsafe { GetExitCodeProcess(self.process.as_raw(), &mut code) } != 0
            && code == STILL_ACTIVE_CODE;
        if !active {
            return Ok(());
        }
        self.killed_by_supervisor = true;
        // SAFETY: `self.job` is a valid job object containing the worker process.
        let job_ok = unsafe { TerminateJobObject(self.job.as_raw(), 1) };
        if job_ok != 0 {
            // SAFETY: wait briefly for OS teardown after TerminateJobObject.
            unsafe {
                WaitForSingleObject(self.process.as_raw(), 1_000);
            }
            return Ok(());
        }
        // SAFETY: fallback direct process termination when job termination fails.
        let proc_ok = unsafe { TerminateProcess(self.process.as_raw(), 1) };
        if proc_ok == 0 {
            return Err(last_win32_err(
                OsSandboxError::KillFailed,
                "TerminateJobObject and TerminateProcess failed",
            ));
        }
        Ok(())
    }
}

#[allow(unsafe_code)]
pub(crate) fn spawn_confined_windows(
    exe: &Path,
    args: &[&str],
    limits: &OsSandboxLimits,
) -> Result<WindowsChild, OsSandboxError> {
    let (parent_stdin, child_stdin) = create_pipe_pair(true)?;
    let (parent_stdout, child_stdout) = create_pipe_pair(false)?;

    let mut slot = PooledAppContainerSlot::acquire()?;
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
            drop(slot);
            slot = PooledAppContainerSlot::acquire_slot_blocking(0, Duration::from_secs(30))?;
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

static APPCONTAINER_PROFILE_LOCK: Mutex<()> = Mutex::new(());
static EXE_ACL_LOCK: Mutex<()> = Mutex::new(());

const APPCONTAINER_POOL_SLOTS: usize = 64;
const ERROR_NO_SYSTEM_RESOURCES: u32 = 1450;
const WAIT_ABANDONED_CODE: u32 = 0x0000_0080;
static IN_PROCESS_SLOT_MASK: AtomicU64 = AtomicU64::new(0);

struct AppContainerLaunch<'a> {
    exe_wide: &'a [u16],
    current_dir: &'a [u16],
    env_block: &'a [u16],
    ac_sid: PSID,
    child_stdin: HANDLE,
    child_stdout: HANDLE,
}

#[allow(unsafe_code)]
fn spawn_appcontainer(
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
fn create_appcontainer_process(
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
    let flags =
        CREATE_SUSPENDED | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT;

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
fn grant_all_app_packages_rx_on_exe(exe_wide: &[u16]) -> Result<(), OsSandboxError> {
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

fn base_mitigation_flags() -> u64 {
    MITIGATION_STRICT_HANDLE_CHECKS_ALWAYS_ON
        | MITIGATION_WIN32K_DISABLE_ALWAYS_ON
        | MITIGATION_EXTENSION_POINT_DISABLE_ALWAYS_ON
        | MITIGATION_PROHIBIT_DYNAMIC_CODE_ALWAYS_ON
        | MITIGATION_IMAGE_LOAD_NO_REMOTE_ALWAYS_ON
        | MITIGATION_IMAGE_LOAD_NO_LOW_LABEL_ALWAYS_ON
}

#[allow(unsafe_code)]
fn build_startup_info(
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

struct PooledAppContainerSlot {
    slot_idx: usize,
    mutex: OwnedHandle,
    sid: OwnedAppContainerSid,
}

fn slot_profile_name(slot: usize) -> String {
    if slot == 0 {
        "Rocx.DocumentSandbox.Worker".to_owned()
    } else {
        format!("Rocx.Worker.Slot.{slot:02}")
    }
}

fn slot_mutex_name(slot: usize) -> String {
    format!("Local\\Rocx.Worker.Slot.{slot:02}")
}

#[allow(unsafe_code)]
fn open_slot_mutex(slot: usize) -> Result<OwnedHandle, OsSandboxError> {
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
fn ensure_slot_profile(name: &str) -> Result<OwnedAppContainerSid, OsSandboxError> {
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
            let derive_hr =
                unsafe { DeriveAppContainerSidFromAppContainerName(name_wide.as_ptr(), &mut existing_sid) };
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

#[allow(unsafe_code)]
impl PooledAppContainerSlot {
    fn acquire() -> Result<Self, OsSandboxError> {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            for slot in 0..APPCONTAINER_POOL_SLOTS {
                if let Some(acquired) = Self::try_acquire_slot(slot)? {
                    return Ok(acquired);
                }
            }
            if Instant::now() >= deadline {
                return Err(OsSandboxError::ConfinementFailed(
                    "timed out waiting for a free AppContainer worker slot".to_owned(),
                ));
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn try_acquire_slot(slot: usize) -> Result<Option<Self>, OsSandboxError> {
        let bit = 1u64 << slot;
        // Same-thread `CreateMutexW` wait succeeds re-entrantly; bitmask prevents same-process collisions.
        if (IN_PROCESS_SLOT_MASK.fetch_or(bit, Ordering::Acquire) & bit) != 0 {
            return Ok(None);
        }

        let mutex = match open_slot_mutex(slot) {
            Ok(m) => m,
            Err(err) => {
                IN_PROCESS_SLOT_MASK.fetch_and(!bit, Ordering::Release);
                return Err(err);
            }
        };

        // SAFETY: `mutex` is a valid Win32 mutex handle owned exclusively via bitmask within this process.
        let wait_rc = unsafe { WaitForSingleObject(mutex.as_raw(), 0) };
        if wait_rc != WAIT_OBJECT_0 && wait_rc != WAIT_ABANDONED_CODE {
            drop(mutex);
            IN_PROCESS_SLOT_MASK.fetch_and(!bit, Ordering::Release);
            return Ok(None);
        }

        Self::finish_acquire(slot, bit, mutex).map(Some)
    }

    fn acquire_slot_blocking(slot: usize, max_wait: Duration) -> Result<Self, OsSandboxError> {
        let bit = 1u64 << slot;
        let start = Instant::now();
        while (IN_PROCESS_SLOT_MASK.fetch_or(bit, Ordering::Acquire) & bit) != 0 {
            if start.elapsed() >= max_wait {
                return Err(OsSandboxError::ConfinementFailed(format!(
                    "timed out waiting for in-process AppContainer slot {slot}"
                )));
            }
            std::thread::sleep(Duration::from_millis(10));
        }

        let mutex = match open_slot_mutex(slot) {
            Ok(m) => m,
            Err(err) => {
                IN_PROCESS_SLOT_MASK.fetch_and(!bit, Ordering::Release);
                return Err(err);
            }
        };

        let remaining_ms = max_wait
            .saturating_sub(start.elapsed())
            .as_millis()
            .min(u32::MAX as u128) as u32;
        // SAFETY: `mutex` is a valid Win32 mutex handle and `remaining_ms` bounds the wait.
        let wait_rc = unsafe { WaitForSingleObject(mutex.as_raw(), remaining_ms) };
        if wait_rc != WAIT_OBJECT_0 && wait_rc != WAIT_ABANDONED_CODE {
            drop(mutex);
            IN_PROCESS_SLOT_MASK.fetch_and(!bit, Ordering::Release);
            return Err(OsSandboxError::ConfinementFailed(format!(
                "timed out waiting for AppContainer mutex slot {slot} (wait result 0x{wait_rc:08X})"
            )));
        }

        Self::finish_acquire(slot, bit, mutex)
    }

    fn finish_acquire(slot: usize, bit: u64, mutex: OwnedHandle) -> Result<Self, OsSandboxError> {
        match ensure_slot_profile(&slot_profile_name(slot)) {
            Ok(sid) => Ok(Self {
                slot_idx: slot,
                mutex,
                sid,
            }),
            Err(err) => {
                // SAFETY: Release acquired mutex before dropping handle and clearing bitmask.
                unsafe {
                    ReleaseMutex(mutex.as_raw());
                }
                drop(mutex);
                IN_PROCESS_SLOT_MASK.fetch_and(!bit, Ordering::Release);
                Err(err)
            }
        }
    }
}

#[allow(unsafe_code)]
impl Drop for PooledAppContainerSlot {
    fn drop(&mut self) {
        // SAFETY: Current thread holds `self.mutex` via `WaitForSingleObject`; release before closing handle.
        unsafe {
            ReleaseMutex(self.mutex.as_raw());
        }
        IN_PROCESS_SLOT_MASK.fetch_and(!(1u64 << self.slot_idx), Ordering::Release);
    }
}

fn is_valid_system_root(val: &OsStr) -> bool {
    !val.is_empty()
        && val
            .encode_wide()
            .all(|u| u != 0 && u != u16::from(b'='))
}

fn resolve_system_root() -> OsString {
    match std::env::var_os("SystemRoot") {
        Some(val) if is_valid_system_root(&val) => val,
        _ => OsString::from(r"C:\Windows"),
    }
}

fn build_minimal_unicode_env(system_root: &OsStr) -> Vec<u16> {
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

const fn cpu_seconds_to_job_ticks(seconds: u32) -> i64 {
    const TICKS_PER_SECOND: i64 = 10_000_000;
    (seconds as i64).saturating_mul(TICKS_PER_SECOND)
}

const fn is_resource_limit_exit_code(code: u32) -> bool {
    const STATUS_NO_MEMORY: u32 = 0xC000_0017;
    const STATUS_COMMITMENT_LIMIT: u32 = 0xC000_012D;
    code == STATUS_NO_MEMORY
        || code == STATUS_COMMITMENT_LIMIT
        || code == ERROR_NOT_ENOUGH_QUOTA
        || code == (STATUS_QUOTA_EXCEEDED as u32)
}

#[allow(unsafe_code)]
fn create_pipe_pair(child_reads: bool) -> Result<(OwnedHandle, OwnedHandle), OsSandboxError> {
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
fn create_confined_job(limits: &OsSandboxLimits) -> Result<OwnedHandle, OsSandboxError> {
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
fn attach_job_and_resume(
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
fn set_or_verify_mitigation(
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

fn to_wide_null(s: &std::ffi::OsStr) -> Vec<u16> {
    let mut out: Vec<u16> = s.encode_wide().collect();
    out.push(0);
    out
}

fn build_command_line(exe: &Path, args: &[&str]) -> Vec<u16> {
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

fn push_quoted_arg(out: &mut String, arg: &str) {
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
fn last_win32_err(ctor: fn(String) -> OsSandboxError, context: &str) -> OsSandboxError {
    // SAFETY: Reading Win32 thread-local last error.
    let code = unsafe { GetLastError() };
    ctor(format!("{context} (win32 error {code})"))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::ffi::{OsStr, c_void};
    use std::mem::{size_of, zeroed};
    use std::path::Path;
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::{ERROR_NOT_ENOUGH_QUOTA, STATUS_QUOTA_EXCEEDED};
    use windows_sys::Win32::Security::EqualSid;
    use windows_sys::Win32::System::JobObjects::{
        JOB_OBJECT_LIMIT_JOB_TIME, JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOB_OBJECT_LIMIT_PROCESS_TIME,
        JOB_OBJECT_TERMINATE_AT_END_OF_JOB, JOBOBJECT_END_OF_JOB_TIME_INFORMATION,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectEndOfJobTimeInformation,
        JobObjectExtendedLimitInformation, QueryInformationJobObject,
    };

    use super::{
        APPCONTAINER_POOL_SLOTS, MITIGATION_EXTENSION_POINT_DISABLE_ALWAYS_ON,
        MITIGATION_IMAGE_LOAD_NO_LOW_LABEL_ALWAYS_ON, MITIGATION_IMAGE_LOAD_NO_REMOTE_ALWAYS_ON,
        MITIGATION_PROHIBIT_DYNAMIC_CODE_ALWAYS_ON, MITIGATION_STRICT_HANDLE_CHECKS_ALWAYS_ON,
        MITIGATION_WIN32K_DISABLE_ALWAYS_ON, PooledAppContainerSlot, base_mitigation_flags,
        build_command_line, build_minimal_unicode_env, cpu_seconds_to_job_ticks,
        create_confined_job, create_pipe_pair, is_resource_limit_exit_code, slot_profile_name,
    };
    use crate::OsSandboxLimits;

    #[test]
    fn command_line_quoting_handles_spaces_quotes_and_backslashes() {
        let wide = build_command_line(
            Path::new(r"C:\Program Files\Rocx\worker.exe"),
            &["--max-memory", "536870912", r#"arg with "quotes"\"#],
        );
        assert_eq!(wide.last().copied(), Some(0));
        let rendered = String::from_utf16_lossy(&wide[..wide.len() - 1]);
        assert!(
            rendered.starts_with(r#""C:\Program Files\Rocx\worker.exe" --max-memory 536870912"#)
        );
        assert!(rendered.ends_with(r#""arg with \"quotes\"\\""#));
    }

    #[test]
    fn minimal_unicode_env_contains_only_sorted_os_defaults_and_double_nul() {
        let block = build_minimal_unicode_env(OsStr::new(r"D:\Win"));
        assert_eq!(&block[block.len() - 2..], &[0, 0]);
        let entries: Vec<String> = block[..block.len() - 2]
            .split(|&u| u == 0)
            .map(String::from_utf16_lossy)
            .collect();
        assert_eq!(
            entries,
            vec![
                r"LOCALAPPDATA=D:\Win\Temp",
                r"Path=D:\Win\System32",
                r"SystemDrive=D:",
                r"SystemRoot=D:\Win",
                r"TEMP=D:\Win\Temp",
                r"TMP=D:\Win\Temp",
                r"USERPROFILE=D:\Win\Temp",
                r"windir=D:\Win",
            ]
        );

        for bad in [
            OsStr::new(""),
            OsStr::new("bad=value"),
            OsStr::new("bad\0value"),
        ] {
            let fallback = build_minimal_unicode_env(bad);
            assert_eq!(&fallback[fallback.len() - 2..], &[0, 0]);
            let fallback_entries: Vec<String> = fallback[..fallback.len() - 2]
                .split(|&u| u == 0)
                .map(String::from_utf16_lossy)
                .collect();
            assert_eq!(
                fallback_entries,
                vec![
                    r"LOCALAPPDATA=C:\Windows\Temp",
                    r"Path=C:\Windows\System32",
                    r"SystemDrive=C:",
                    r"SystemRoot=C:\Windows",
                    r"TEMP=C:\Windows\Temp",
                    r"TMP=C:\Windows\Temp",
                    r"USERPROFILE=C:\Windows\Temp",
                    r"windir=C:\Windows",
                ]
            );
        }

        let unc_entries: Vec<String> = {
            let unc = build_minimal_unicode_env(OsStr::new(r"WinRoot"));
            unc[..unc.len() - 2]
                .split(|&u| u == 0)
                .map(String::from_utf16_lossy)
                .collect()
        };
        assert!(unc_entries.contains(&"SystemDrive=C:".to_owned()));
    }

    #[test]
    #[allow(unsafe_code)]
    fn base_mitigations_and_pipe_and_ephemeral_sid_setup_succeed() {
        let flags = base_mitigation_flags();
        assert_ne!(flags & MITIGATION_STRICT_HANDLE_CHECKS_ALWAYS_ON, 0);
        assert_ne!(flags & MITIGATION_WIN32K_DISABLE_ALWAYS_ON, 0);
        assert_ne!(flags & MITIGATION_EXTENSION_POINT_DISABLE_ALWAYS_ON, 0);
        assert_ne!(flags & MITIGATION_PROHIBIT_DYNAMIC_CODE_ALWAYS_ON, 0);
        assert_ne!(flags & MITIGATION_IMAGE_LOAD_NO_REMOTE_ALWAYS_ON, 0);
        assert_ne!(flags & MITIGATION_IMAGE_LOAD_NO_LOW_LABEL_ALWAYS_ON, 0);

        let (_parent_in, _child_in) = create_pipe_pair(true).expect("stdin pipe pair");
        let (_parent_out, _child_out) = create_pipe_pair(false).expect("stdout pipe pair");
        let slot_a = PooledAppContainerSlot::acquire().expect("pooled AppContainer A");
        let slot_b = PooledAppContainerSlot::acquire().expect("pooled AppContainer B");
        assert_ne!(slot_a.slot_idx, slot_b.slot_idx);
        assert_eq!(unsafe { EqualSid(slot_a.sid.0, slot_b.sid.0) }, 0);
    }

    #[test]
    fn pooled_appcontainer_slots_reuse_bounded_profiles() {
        assert_eq!(slot_profile_name(0), "Rocx.DocumentSandbox.Worker");
        assert_eq!(slot_profile_name(1), "Rocx.Worker.Slot.01");

        let mut seen_slots = HashSet::new();
        for _ in 0..8 {
            let slot = PooledAppContainerSlot::acquire().expect("acquire pooled slot");
            assert!(slot.slot_idx < APPCONTAINER_POOL_SLOTS);
            seen_slots.insert(slot.slot_idx);
        }
        assert!(
            seen_slots.len() <= APPCONTAINER_POOL_SLOTS,
            "acquired slots must stay bounded"
        );
    }

    #[test]
    fn concurrent_appcontainer_profile_lifecycle_is_thread_safe() {
        let (tx, rx) = std::sync::mpsc::channel();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(8));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let tx = tx.clone();
                let barrier = std::sync::Arc::clone(&barrier);
                std::thread::spawn(move || {
                    let slot = PooledAppContainerSlot::acquire()
                        .expect("concurrent pooled AppContainer slot");
                    tx.send(slot.slot_idx).expect("send slot index");
                    barrier.wait();
                })
            })
            .collect();
        drop(tx);
        for handle in handles {
            handle.join().expect("worker thread join");
        }
        let held_together: HashSet<usize> = rx.iter().collect();
        assert_eq!(held_together.len(), 8);
    }

    #[test]
    fn cpu_ticks_and_resource_limit_exit_codes_map_correctly() {
        assert_eq!(cpu_seconds_to_job_ticks(1), 10_000_000);
        assert_eq!(cpu_seconds_to_job_ticks(15), 150_000_000);
        assert_eq!(
            cpu_seconds_to_job_ticks(u32::MAX),
            i64::from(u32::MAX) * 10_000_000
        );

        assert!(is_resource_limit_exit_code(0xC000_0017));
        assert!(is_resource_limit_exit_code(0xC000_012D));
        assert!(is_resource_limit_exit_code(ERROR_NOT_ENOUGH_QUOTA));
        assert!(is_resource_limit_exit_code(STATUS_QUOTA_EXCEEDED as u32));
        assert!(!is_resource_limit_exit_code(0));
        assert!(!is_resource_limit_exit_code(0xC000_00FD));
    }

    #[test]
    #[allow(unsafe_code)]
    fn confined_job_configures_cpu_memory_and_end_of_job_termination() {
        let limits = OsSandboxLimits {
            max_memory_bytes: 64 * 1024 * 1024,
            max_cpu_seconds: 3,
            max_open_files: 16,
        };
        let job = create_confined_job(&limits).expect("create confined job");

        let mut ext: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        let ok_ext = unsafe {
            QueryInformationJobObject(
                job.as_raw(),
                JobObjectExtendedLimitInformation,
                (&mut ext as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION) as *mut c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                null_mut(),
            )
        };
        assert_ne!(ok_ext, 0);
        assert_ne!(
            ext.BasicLimitInformation.LimitFlags & JOB_OBJECT_LIMIT_PROCESS_TIME,
            0
        );
        assert_ne!(
            ext.BasicLimitInformation.LimitFlags & JOB_OBJECT_LIMIT_JOB_TIME,
            0
        );
        assert_ne!(
            ext.BasicLimitInformation.LimitFlags & JOB_OBJECT_LIMIT_PROCESS_MEMORY,
            0
        );
        assert_eq!(ext.BasicLimitInformation.PerProcessUserTimeLimit, 30_000_000);
        assert_eq!(ext.BasicLimitInformation.PerJobUserTimeLimit, 30_000_000);
        assert_eq!(ext.ProcessMemoryLimit, 64 * 1024 * 1024);

        let mut eoj: JOBOBJECT_END_OF_JOB_TIME_INFORMATION = unsafe { zeroed() };
        let ok_eoj = unsafe {
            QueryInformationJobObject(
                job.as_raw(),
                JobObjectEndOfJobTimeInformation,
                (&mut eoj as *mut JOBOBJECT_END_OF_JOB_TIME_INFORMATION) as *mut c_void,
                size_of::<JOBOBJECT_END_OF_JOB_TIME_INFORMATION>() as u32,
                null_mut(),
            )
        };
        assert_ne!(ok_eoj, 0);
        assert_eq!(eoj.EndOfJobTimeAction, JOB_OBJECT_TERMINATE_AT_END_OF_JOB);
    }
}
