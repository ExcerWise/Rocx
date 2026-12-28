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
    // Pointer-aligned storage required by Win32 `PROC_THREAD_ATTRIBUTE_LIST`.
    buf: Vec<usize>,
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
        let words = size.div_ceil(size_of::<usize>());
        let mut buf = vec![0usize; words];
        // SAFETY: `buf` is pointer-aligned and holds at least `size` bytes reported by `InitializeProcThreadAttributeList`.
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

    fn peak_memory_bytes(&self) -> Option<u64> {
        let mut peak = 0u64;
        let mut ext: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { zeroed() };
        // SAFETY: `self.job` is a valid Win32 job handle and `ext` matches `JobObjectExtendedLimitInformation`.
        let ok_job = unsafe {
            QueryInformationJobObject(
                self.job.as_raw(),
                JobObjectExtendedLimitInformation,
                (&mut ext as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION) as *mut c_void,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                null_mut(),
            )
        };
        if ok_job != 0 {
            peak = peak.max(ext.PeakJobMemoryUsed as u64);
            peak = peak.max(ext.PeakProcessMemoryUsed as u64);
        }

        let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { zeroed() };
        counters.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        // SAFETY: `self.process` is a valid process handle and `counters` is sized via `cb`.
        let ok_proc =
            unsafe { K32GetProcessMemoryInfo(self.process.as_raw(), &mut counters, counters.cb) };
        if ok_proc != 0 {
            peak = peak.max(counters.PeakPagefileUsage as u64);
            peak = peak.max(counters.PeakWorkingSetSize as u64);
        }

        (peak > 0).then_some(peak)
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
        let cpu_exceeded = self
            .job_user_time_ticks()
            .is_some_and(|ticks| ticks >= self.max_cpu_ticks);
        let rss_bytes = self.current_rss_bytes();
        let peak_bytes = self.peak_memory_bytes();
        Ok(Some(classify_windows_exit_status(
            code,
            self.killed_by_supervisor,
            cpu_exceeded,
            rss_bytes,
            peak_bytes,
            self.max_memory_bytes,
        )))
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

fn classify_windows_exit_status(
    code: u32,
    killed_by_supervisor: bool,
    cpu_exceeded: bool,
    rss_bytes: Option<u64>,
    peak_bytes: Option<u64>,
    max_memory_bytes: u64,
) -> WorkerExitStatus {
    if killed_by_supervisor {
        return WorkerExitStatus::KilledBySupervisor;
    }
    if is_resource_limit_exit_code(code) {
        return WorkerExitStatus::KilledByLimit;
    }
    if code != 0 && cpu_exceeded {
        return WorkerExitStatus::KilledByLimit;
    }
    if rss_bytes.is_some_and(|r| r >= max_memory_bytes)
        || peak_bytes.is_some_and(|p| p >= max_memory_bytes)
    {
        return WorkerExitStatus::KilledByLimit;
    }
    const RUST_OOM_EXIT: u32 = 0xC000_0409; // STATUS_STACK_BUFFER_OVERRUN / abort
    if code == RUST_OOM_EXIT && peak_bytes.is_some_and(|p| p >= max_memory_bytes / 2) {
        return WorkerExitStatus::KilledByLimit;
    }
    if code >= 0xC000_0000 {
        return WorkerExitStatus::TerminatedBySignal(code as i32);
    }
    WorkerExitStatus::Exited(code as i32)
}

mod grant_all_app;
#[cfg(test)]
use self::grant_all_app::{
    base_mitigation_flags, build_command_line, build_minimal_unicode_env, cpu_seconds_to_job_ticks,
    create_confined_job, create_pipe_pair,
};
use self::grant_all_app::{
    ensure_slot_profile, is_resource_limit_exit_code, last_win32_err, open_slot_mutex,
    slot_profile_name,
};
pub(crate) use self::grant_all_app::{enter_worker_sandbox_windows, spawn_confined_windows};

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

struct PooledAppContainerSlot {
    slot_idx: usize,
    mutex: OwnedHandle,
    sid: OwnedAppContainerSid,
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

#[cfg(test)]
mod tests;
