//! Linux `rlimit` + `PR_SET_NO_NEW_PRIVS` + Landlock + `seccomp-bpf` confinement.

use std::ffi::CString;
use std::fs::File;
use std::mem::zeroed;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::io::{FromRawFd, RawFd};
use std::path::Path;

use crate::{OsSandboxError, OsSandboxLimits, WorkerExitStatus};

const SECCOMP_SET_MODE_FILTER: libc::c_int = 1;
const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
const SECCOMP_RET_ALLOW: u32 = 0x7FFF_0000;
const BPF_LD: u16 = 0x00;
const BPF_W: u16 = 0x00;
const BPF_ABS: u16 = 0x20;
const BPF_JMP: u16 = 0x05;
const BPF_JEQ: u16 = 0x10;
const BPF_JSET: u16 = 0x40;
const BPF_K: u16 = 0x00;
const BPF_RET: u16 = 0x06;

#[cfg(target_arch = "x86_64")]
const AUDIT_ARCH_CURRENT: u32 = 0xC000_003E; // AUDIT_ARCH_X86_64
#[cfg(target_arch = "aarch64")]
const AUDIT_ARCH_CURRENT: u32 = 0xC000_00B7; // AUDIT_ARCH_AARCH64

#[repr(C)]
#[derive(Clone, Copy)]
struct SockFilter {
    code: u16,
    jt: u8,
    jf: u8,
    k: u32,
}

#[repr(C)]
struct SockFprog {
    len: u16,
    filter: *const SockFilter,
}

#[repr(C)]
struct LandlockRulesetAttr {
    handled_access_fs: u64,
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
            // SAFETY: `self.0` is a valid exclusively owned FD.
            unsafe {
                libc::close(self.0);
            }
        }
    }
}

pub(crate) struct LinuxChild {
    pid: libc::pid_t,
    stdin_write: Option<File>,
    stdout_read: Option<File>,
    reaped: Option<WorkerExitStatus>,
    killed_by_supervisor: bool,
    max_memory_bytes: u64,
}

impl LinuxChild {
    pub(crate) fn take_stdin(&mut self) -> Option<File> {
        self.stdin_write.take()
    }

    pub(crate) fn take_stdout(&mut self) -> Option<File> {
        self.stdout_read.take()
    }

    #[allow(unsafe_code)]
    pub(crate) fn current_rss_bytes(&self) -> Option<u64> {
        let path = format!("/proc/{}/statm", self.pid);
        let text = std::fs::read_to_string(path).ok()?;
        let resident_pages: u64 = text.split_whitespace().nth(1)?.parse().ok()?;
        // SAFETY: `sysconf(_SC_PAGESIZE)` returns positive page size on Linux.
        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
        if page_size <= 0 {
            return None;
        }
        Some(resident_pages.saturating_mul(page_size as u64))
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
        // SAFETY: Sending SIGKILL to the child's own process group `-pid`.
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
pub(crate) fn spawn_confined_linux(
    exe: &Path,
    args: &[&str],
    limits: &OsSandboxLimits,
) -> Result<LinuxChild, OsSandboxError> {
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
        // SAFETY: Child branch immediately sets pgid, stdio FDs, rlimits, and execve.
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

    Ok(LinuxChild {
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
    // SAFETY: Best-effort close of inherited FDs above stderr before execve.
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
    let mem = limits.max_memory_bytes as libc::rlim_t;
    let cpu = limits.max_cpu_seconds as libc::rlim_t;
    let fds = limits.max_open_files as libc::rlim_t;
    let pairs = [
        (libc::RLIMIT_AS, mem),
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
    // SAFETY: `pipe2` initializes both descriptors atomically with `O_CLOEXEC`.
    let rc = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
    if rc != 0 {
        return Err(OsSandboxError::SpawnFailed(
            std::io::Error::last_os_error().to_string(),
        ));
    }
    Ok((OwnedFd(fds[0]), OwnedFd(fds[1])))
}

#[allow(unsafe_code)]
pub(crate) fn enter_worker_sandbox_linux(_limits: &OsSandboxLimits) -> Result<(), OsSandboxError> {
    // SAFETY: Disable core dumps / ptrace attach and prevent privilege escalation.
    unsafe {
        if libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) != 0 {
            return Err(OsSandboxError::ConfinementFailed(format!(
                "PR_SET_DUMPABLE failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
            return Err(OsSandboxError::ConfinementFailed(format!(
                "PR_SET_NO_NEW_PRIVS failed: {}",
                std::io::Error::last_os_error()
            )));
        }
    }
    apply_empty_landlock_if_supported()?;
    install_seccomp_allowlist()?;
    Ok(())
}

#[allow(unsafe_code)]
fn apply_empty_landlock_if_supported() -> Result<(), OsSandboxError> {
    // Landlock is defense-in-depth; `install_seccomp_allowlist` is the mandatory boundary that
    // omits all path-based syscalls so both file contents and metadata stay inaccessible when
    // Landlock is unavailable on older kernels.
    const SYS_LANDLOCK_CREATE_RULESET: libc::c_long = 444;
    const SYS_LANDLOCK_RESTRICT_SELF: libc::c_long = 446;
    const ALL_FS_ACCESS_V1: u64 = (1u64 << 13) - 1;

    let attr = LandlockRulesetAttr {
        handled_access_fs: ALL_FS_ACCESS_V1,
    };
    // SAFETY: Creating an empty Landlock filesystem ruleset (denying all FS access).
    let ruleset_fd = unsafe {
        libc::syscall(
            SYS_LANDLOCK_CREATE_RULESET,
            &attr as *const LandlockRulesetAttr,
            std::mem::size_of::<LandlockRulesetAttr>(),
            0usize,
        )
    };
    if ruleset_fd < 0 {
        let err = std::io::Error::last_os_error();
        if matches!(err.raw_os_error(), Some(libc::ENOSYS | libc::EOPNOTSUPP)) {
            return Ok(());
        }
        return Err(OsSandboxError::ConfinementFailed(format!(
            "landlock_create_ruleset failed: {err}"
        )));
    }
    let fd_guard = OwnedFd(ruleset_fd as RawFd);
    // SAFETY: Enforcing the empty ruleset on the current worker thread/process.
    let res = unsafe { libc::syscall(SYS_LANDLOCK_RESTRICT_SELF, fd_guard.0, 0usize) };
    if res < 0 {
        return Err(OsSandboxError::ConfinementFailed(format!(
            "landlock_restrict_self failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(())
}

#[allow(unsafe_code)]
fn install_seccomp_allowlist() -> Result<(), OsSandboxError> {
    let mut prog = build_seccomp_bpf();
    let fprog = SockFprog {
        len: u16::try_from(prog.len()).map_err(|_| {
            OsSandboxError::ConfinementFailed("seccomp program too large".to_owned())
        })?,
        filter: prog.as_mut_ptr(),
    };
    // SAFETY: Installing irreversible seccomp-bpf allowlist after `PR_SET_NO_NEW_PRIVS`.
    let rc = unsafe {
        libc::prctl(
            libc::PR_SET_SECCOMP,
            SECCOMP_SET_MODE_FILTER,
            &fprog as *const SockFprog,
        )
    };
    if rc != 0 {
        return Err(OsSandboxError::ConfinementFailed(format!(
            "PR_SET_SECCOMP failed: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(())
}

fn bpf_stmt(code: u16, k: u32) -> SockFilter {
    SockFilter {
        code,
        jt: 0,
        jf: 0,
        k,
    }
}

fn bpf_jump(code: u16, k: u32, jt: u8, jf: u8) -> SockFilter {
    SockFilter { code, jt, jf, k }
}

fn build_seccomp_bpf() -> Vec<SockFilter> {
    const OFFSET_NR: u32 = 0;
    const OFFSET_ARCH: u32 = 4;
    const OFFSET_ARG2_LO: u32 = 32; // prot in mmap(addr, len, prot, ...) & mprotect(addr, len, prot)
    const PROT_EXEC_MASK: u32 = 0x4;

    let mut f = Vec::with_capacity(64);
    // 1. Validate architecture.
    f.push(bpf_stmt(BPF_LD | BPF_W | BPF_ABS, OFFSET_ARCH));
    f.push(bpf_jump(
        BPF_JMP | BPF_JEQ | BPF_K,
        AUDIT_ARCH_CURRENT,
        1,
        0,
    ));
    f.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_KILL_PROCESS));

    // 2. Load syscall number.
    f.push(bpf_stmt(BPF_LD | BPF_W | BPF_ABS, OFFSET_NR));

    // 3. Reject PROT_EXEC on mmap and mprotect before allowing them.
    let exec_guarded = [libc::SYS_mmap as u32, libc::SYS_mprotect as u32];
    for nr in exec_guarded {
        f.push(bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, nr, 0, 4));
        f.push(bpf_stmt(BPF_LD | BPF_W | BPF_ABS, OFFSET_ARG2_LO));
        f.push(bpf_jump(BPF_JMP | BPF_JSET | BPF_K, PROT_EXEC_MASK, 0, 1));
        f.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_KILL_PROCESS));
        f.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW));
    }

    // 4. Minimal allowlist for Rust std + pure computation over stdin/stdout pipes.
    // Path-based stat/open syscalls (including `newfstatat` and `statx`) are intentionally omitted
    // so filesystem metadata/existence disclosure stays blocked even if Landlock is unavailable.
    let allowed: &[libc::c_long] = &[
        libc::SYS_read,
        libc::SYS_write,
        libc::SYS_close,
        libc::SYS_fstat,
        libc::SYS_brk,
        libc::SYS_munmap,
        libc::SYS_mremap,
        libc::SYS_madvise,
        libc::SYS_futex,
        libc::SYS_clock_gettime,
        libc::SYS_gettimeofday,
        libc::SYS_getrandom,
        libc::SYS_rt_sigreturn,
        libc::SYS_rt_sigprocmask,
        libc::SYS_rt_sigaction,
        libc::SYS_sigaltstack,
        libc::SYS_tgkill,
        libc::SYS_getpid,
        libc::SYS_gettid,
        libc::SYS_sched_yield,
        libc::SYS_exit,
        libc::SYS_exit_group,
    ];
    for &nr in allowed {
        f.push(bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, nr as u32, 0, 1));
        f.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW));
    }
    f.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_KILL_PROCESS));
    f
}

const _: fn() = || {
    let _ = zeroed::<SockFilter>;
};

#[cfg(test)]
mod tests {
    use super::{
        AUDIT_ARCH_CURRENT, BPF_JEQ, BPF_JMP, BPF_K, SECCOMP_RET_ALLOW, SECCOMP_RET_KILL_PROCESS,
        SockFilter, build_seccomp_bpf,
    };

    fn allows_syscall(prog: &[SockFilter], syscall_nr: libc::c_long) -> bool {
        let nr = syscall_nr as u32;
        prog.windows(2).any(|pair| {
            pair[0].code == (BPF_JMP | BPF_JEQ | BPF_K)
                && pair[0].k == nr
                && pair[0].jt == 0
                && pair[0].jf == 1
                && pair[1].k == SECCOMP_RET_ALLOW
        })
    }

    #[test]
    fn seccomp_allowlist_validates_arch_and_blocks_path_metadata_syscalls() {
        let prog = build_seccomp_bpf();
        assert!(prog.iter().any(|insn| insn.k == AUDIT_ARCH_CURRENT));
        assert_eq!(prog.last().map(|insn| insn.k), Some(SECCOMP_RET_KILL_PROCESS));

        assert!(allows_syscall(&prog, libc::SYS_read));
        assert!(allows_syscall(&prog, libc::SYS_write));
        assert!(allows_syscall(&prog, libc::SYS_fstat));
        assert!(allows_syscall(&prog, libc::SYS_exit_group));

        assert!(!allows_syscall(&prog, libc::SYS_newfstatat));
        assert!(!allows_syscall(&prog, libc::SYS_openat));
        assert!(!allows_syscall(&prog, libc::SYS_statx));
        assert!(!allows_syscall(&prog, libc::SYS_socket));
        assert!(!allows_syscall(&prog, libc::SYS_execve));
        #[cfg(target_arch = "x86_64")]
        {
            assert!(!allows_syscall(&prog, libc::SYS_stat));
            assert!(!allows_syscall(&prog, libc::SYS_lstat));
            assert!(!allows_syscall(&prog, libc::SYS_open));
        }
    }
}
