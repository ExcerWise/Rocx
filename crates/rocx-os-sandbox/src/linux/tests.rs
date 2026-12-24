use super::{
    AUDIT_ARCH_CURRENT, BPF_JEQ, BPF_JMP, BPF_K, PR_SET_SECCOMP_MODE_FILTER, SECCOMP_RET_ALLOW,
    SECCOMP_RET_KILL_PROCESS, SockFilter, build_seccomp_bpf,
};

#[test]
fn rss_sampling_waits_for_the_close_on_exec_writer() {
    let (reader, writer) = super::make_cloexec_pipe().unwrap();
    assert!(!reader.writer_closed());
    drop(writer);
    assert!(reader.writer_closed());
}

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
    assert_eq!(
        prog.last().map(|insn| insn.k),
        Some(SECCOMP_RET_KILL_PROCESS)
    );

    assert!(allows_syscall(&prog, libc::SYS_read));
    assert!(allows_syscall(&prog, libc::SYS_readv));
    assert!(allows_syscall(&prog, libc::SYS_write));
    assert!(allows_syscall(&prog, libc::SYS_writev));
    assert!(allows_syscall(&prog, libc::SYS_restart_syscall));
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

#[test]
fn pr_set_seccomp_uses_filter_mode_not_strict_mode() {
    assert_eq!(PR_SET_SECCOMP_MODE_FILTER, libc::SECCOMP_MODE_FILTER);
    assert_eq!(PR_SET_SECCOMP_MODE_FILTER, 2);
    assert_ne!(PR_SET_SECCOMP_MODE_FILTER, libc::SECCOMP_MODE_STRICT);
}
