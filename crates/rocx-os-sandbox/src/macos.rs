//! macOS `setrlimit` + Seatbelt (`sandbox_init`) + RSS polling confinement.

use std::ffi::{CStr, CString};
use std::fs::File;
use std::mem::zeroed;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::io::{FromRawFd, RawFd};
use std::path::Path;

use crate::{OsSandboxError, OsSandboxLimits, WorkerExitStatus};

const RUSAGE_INFO_V2: libc::c_int = 2;

#[allow(unsafe_code)]
unsafe extern "C" {
    fn sandbox_init(
        profile: *const libc::c_char,
        flags: u64,
        errorbuf: *mut *mut libc::c_char,
    ) -> libc::c_int;
    fn sandbox_free_error(errorbuf: *mut libc::c_char);
    fn proc_pid_rusage(
        pid: libc::c_int,
        flavor: libc::c_int,
        buffer: *mut libc::rusage_info_v2,
    ) -> libc::c_int;
}

struct OwnedFd(RawFd);

impl OwnedFd {
    #[allow(unsafe_code)]
    fn into_file(self) -> File {
        let fd = self.0;
        std::mem::forget(self);
        // SAFETY: `fd` is an exclusively owned valid pipe file descriptor.
        unsafe { File::from_raw_fd(fd) }
    }
}

impl Drop for OwnedFd {
    #[allow(unsafe_code)]
    fn drop(&mut self) {
        if self.0 >= 0 {
            // SAFETY: `self.0` is an exclusively owned valid file descriptor.
            unsafe {
                libc::close(self.0);
            }
        }
    }
}

pub(crate) struct MacosChild {
    pid: libc::pid_t,
    stdin_write: Option<File>,
    stdout_read: Option<File>,
    reaped: Option<WorkerExitStatus>,
    killed_by_supervisor: bool,
    max_memory_bytes: u64,
}

impl MacosChild {
    pub(crate) fn take_stdin(&mut self) -> Option<File> {
        self.stdin_write.take()
    }

    pub(crate) fn take_stdout(&mut self) -> Option<File> {
        self.stdout_read.take()
    }

    #[allow(unsafe_code)]
    pub(crate) fn current_rss_bytes(&self) -> Option<u64> {
        let mut info: libc::rusage_info_v2 = unsafe { zeroed() };
        // SAFETY: Querying resident footprint via macOS `proc_pid_rusage`.
        let rc = unsafe { proc_pid_rusage(self.pid, RUSAGE_INFO_V2, &mut info) };
        if rc != 0 {
            None
        } else {
            Some(info.ri_phys_footprint)
        }
    }

    pub(crate) fn try_wait(&mut self) -> Result<Option<WorkerExitStatus>, OsSandboxError> {
        if let Some(status) = self.reaped {
            return Ok(Some(status));
        }
        self.waitpid_flags(libc::WNOHANG)
    }

    pub(crate) fn wait(&mut self) -> Result<WorkerExitStatus, OsSandboxError> {
        if let Some(status) = self.reaped {
            return Ok(status);
        }
        Ok(self
            .waitpid_flags(0)?
            .unwrap_or(WorkerExitStatus::Exited(0)))
    }

    #[allow(unsafe_code)]
    fn waitpid_flags(
        &mut self,
        flags: libc::c_int,
    ) -> Result<Option<WorkerExitStatus>, OsSandboxError> {
        let mut raw_status: libc::c_int = 0;
        loop {
            // SAFETY: Waiting on valid child PID owned by this struct.
            let res = unsafe { libc::waitpid(self.pid, &mut raw_status, flags) };
            if res == 0 {
                return Ok(None);
            }
            if res < 0 {
                let err = std::io::Error::last_os_error();
                if err.raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return Err(OsSandboxError::Io(err));
            }
            let status = self.classify_wait_status(raw_status);
            self.reaped = Some(status);
            return Ok(Some(status));
        }
    }

    fn classify_wait_status(&self, raw_status: libc::c_int) -> WorkerExitStatus {
        if self.killed_by_supervisor {
            return WorkerExitStatus::KilledBySupervisor;
        }
        if libc::WIFEXITED(raw_status) {
            return WorkerExitStatus::Exited(libc::WEXITSTATUS(raw_status));
        }
        if libc::WIFSIGNALED(raw_status) {
            let sig = libc::WTERMSIG(raw_status);
            if sig == libc::SIGXCPU {
                return WorkerExitStatus::KilledByLimit;
            }
            if sig == libc::SIGKILL
                && self
                    .current_rss_bytes()
                    .is_some_and(|rss| rss >= self.max_memory_bytes)
            {
                return WorkerExitStatus::KilledByLimit;
            }
            return WorkerExitStatus::TerminatedBySignal(sig);
        }
        WorkerExitStatus::Exited(1)
    }

    #[allow(unsafe_code)]
    pub(crate) fn terminate_hard(&mut self) -> Result<(), OsSandboxError> {
        if self.reaped.is_some() {
            return Ok(());
        }
        self.killed_by_supervisor = true;
        // SAFETY: Sending SIGKILL to the child's process group `-pid`.
        let res = unsafe { libc::kill(-self.pid, libc::SIGKILL) };
        if res != 0 {
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::ESRCH) {
                return Err(OsSandboxError::KillFailed(err.to_string()));
            }
        }
        let _ = self.wait();
        Ok(())
    }
}

#[allow(unsafe_code)]
pub(crate) fn spawn_confined_macos(
    exe: &Path,
    args: &[&str],
    limits: &OsSandboxLimits,
) -> Result<MacosChild, OsSandboxError> {
    let (in_read, in_write) = make_cloexec_pipe()?;
    let (out_read, out_write) = make_cloexec_pipe()?;

    let exe_c = CString::new(exe.as_os_str().as_bytes())
        .map_err(|_| OsSandboxError::SpawnFailed("worker path contains interior NUL".to_owned()))?;
    let mut arg_cstrings = Vec::with_capacity(args.len() + 1);
    arg_cstrings.push(exe_c.clone());
    for a in args {
        let cs = CString::new(*a).map_err(|_| {
            OsSandboxError::SpawnFailed("worker argument contains interior NUL".to_owned())
        })?;
        arg_cstrings.push(cs);
    }
    let mut argv: Vec<*const libc::c_char> = arg_cstrings.iter().map(|s| s.as_ptr()).collect();
    argv.push(std::ptr::null());
    let empty_env: [*const libc::c_char; 1] = [std::ptr::null()];

    // SAFETY: Forking child process; child performs only async-signal-safe FD/rlimit/execve calls.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(OsSandboxError::SpawnFailed(
            std::io::Error::last_os_error().to_string(),
        ));
    }
    if pid == 0 {
        // SAFETY: Child sets process group, stdio pipes, rlimits, and execs with empty env.
        unsafe {
            libc::setpgid(0, 0);
            if libc::dup2(in_read.0, libc::STDIN_FILENO) < 0
                || libc::dup2(out_write.0, libc::STDOUT_FILENO) < 0
            {
                libc::_exit(78);
            }
            let null_fd = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY);
            if null_fd >= 0 {
                libc::dup2(null_fd, libc::STDERR_FILENO);
                if null_fd > 2 {
                    libc::close(null_fd);
                }
            }
            close_fds_from(3);
            if apply_rlimits_child(limits) != 0 {
                libc::_exit(78);
            }
            libc::execve(exe_c.as_ptr(), argv.as_ptr(), empty_env.as_ptr());
            libc::_exit(127);
        }
    }

    drop(in_read);
    drop(out_write);

    Ok(MacosChild {
        pid,
        stdin_write: Some(in_write.into_file()),
        stdout_read: Some(out_read.into_file()),
        reaped: None,
        killed_by_supervisor: false,
        max_memory_bytes: limits.max_memory_bytes,
    })
}

#[allow(unsafe_code)]
unsafe fn close_fds_from(start_fd: libc::c_int) {
    let max_fd = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) };
    let limit = if max_fd > 0 && max_fd < 65536 {
        max_fd as libc::c_int
    } else {
        1024
    };
    let mut fd = start_fd;
    while fd < limit {
        unsafe {
            libc::close(fd);
        }
        fd += 1;
    }
}

#[allow(unsafe_code)]
unsafe fn apply_rlimits_child(limits: &OsSandboxLimits) -> libc::c_int {
    let cpu = limits.max_cpu_seconds as libc::rlim_t;
    let fds = limits.max_open_files as libc::rlim_t;
    let pairs = [
        (libc::RLIMIT_CPU, cpu),
        (libc::RLIMIT_FSIZE, 0),
        (libc::RLIMIT_NOFILE, fds),
        (libc::RLIMIT_NPROC, 0),
        (libc::RLIMIT_CORE, 0),
    ];
    for (res, val) in pairs {
        let rl = libc::rlimit {
            rlim_cur: val,
            rlim_max: val,
        };
        if unsafe { libc::setrlimit(res, &rl) } != 0 {
            return -1;
        }
    }
    0
}

#[allow(unsafe_code)]
fn make_cloexec_pipe() -> Result<(OwnedFd, OwnedFd), OsSandboxError> {
    let mut fds = [0 as libc::c_int; 2];
    // SAFETY: Creating pipe and setting `FD_CLOEXEC` on both ends.
    unsafe {
        if libc::pipe(fds.as_mut_ptr()) != 0 {
            return Err(OsSandboxError::SpawnFailed(
                std::io::Error::last_os_error().to_string(),
            ));
        }
        for fd in fds {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) < 0 {
                libc::close(fds[0]);
                libc::close(fds[1]);
                return Err(OsSandboxError::SpawnFailed(
                    std::io::Error::last_os_error().to_string(),
                ));
            }
        }
    }
    Ok((OwnedFd(fds[0]), OwnedFd(fds[1])))
}

#[allow(unsafe_code)]
pub(crate) fn enter_worker_sandbox_macos(_limits: &OsSandboxLimits) -> Result<(), OsSandboxError> {
    let profile = CString::new(
        "(version 1)\
         (deny default)\
         (allow process-exec-interpreter)\
         (allow sysctl-read)",
    )
    .expect("static seatbelt profile has no NUL");
    let mut errbuf: *mut libc::c_char = std::ptr::null_mut();
    // SAFETY: Installing deny-default Seatbelt profile before processing untrusted input.
    let rc = unsafe { sandbox_init(profile.as_ptr(), 0, &mut errbuf) };
    if rc != 0 {
        let detail = if errbuf.is_null() {
            format!("sandbox_init failed with code {rc}")
        } else {
            // SAFETY: `errbuf` is a NUL-terminated error string allocated by `sandbox_init`.
            let msg = unsafe { CStr::from_ptr(errbuf) }
                .to_string_lossy()
                .into_owned();
            // SAFETY: Freeing `errbuf` via `sandbox_free_error`.
            unsafe {
                sandbox_free_error(errbuf);
            }
            msg
        };
        return Err(OsSandboxError::ConfinementFailed(detail));
    }
    Ok(())
}
