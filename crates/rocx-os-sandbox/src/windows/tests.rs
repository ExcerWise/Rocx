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

use super::grant_all_app::{
    attach_job_and_resume, ensure_slot_profile, grant_all_app_packages_rx_on_exe,
    resolve_system_root, set_or_verify_mitigation, slot_mutex_name, to_wide_null,
};
use super::{
    APPCONTAINER_POOL_SLOTS, MITIGATION_EXTENSION_POINT_DISABLE_ALWAYS_ON,
    MITIGATION_IMAGE_LOAD_NO_LOW_LABEL_ALWAYS_ON, MITIGATION_IMAGE_LOAD_NO_REMOTE_ALWAYS_ON,
    MITIGATION_PROHIBIT_DYNAMIC_CODE_ALWAYS_ON, MITIGATION_STRICT_HANDLE_CHECKS_ALWAYS_ON,
    MITIGATION_WIN32K_DISABLE_ALWAYS_ON, OwnedHandle, PooledAppContainerSlot, ProcAttrList,
    base_mitigation_flags, build_command_line, build_minimal_unicode_env, cpu_seconds_to_job_ticks,
    create_confined_job, create_pipe_pair, is_resource_limit_exit_code, last_win32_err,
    slot_profile_name, spawn_confined_windows,
};
use crate::{
    OsSandboxError, OsSandboxLimits, WorkerExitStatus, enter_worker_sandbox, spawn_confined,
};

#[test]
fn command_line_quoting_handles_spaces_quotes_and_backslashes() {
    let wide = build_command_line(
        Path::new(r"C:\Program Files\Rocx\worker.exe"),
        &["--max-memory", "536870912", r#"arg with "quotes"\"#],
    );
    assert_eq!(wide.last().copied(), Some(0));
    let rendered = String::from_utf16_lossy(&wide[..wide.len() - 1]);
    assert!(rendered.starts_with(r#""C:\Program Files\Rocx\worker.exe" --max-memory 536870912"#));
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
                let slot =
                    PooledAppContainerSlot::acquire().expect("concurrent pooled AppContainer slot");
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
    assert_eq!(
        ext.BasicLimitInformation.PerProcessUserTimeLimit,
        30_000_000
    );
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

#[test]
fn proc_attr_list_storage_is_pointer_aligned() {
    let mut list = ProcAttrList::new(3).expect("initialize attribute list for 3 attributes");
    let ptr = list.as_ptr() as usize;
    assert_eq!(ptr % std::mem::align_of::<usize>(), 0);
    assert!(list.buf.len() * size_of::<usize>() >= size_of::<usize>());
}

#[test]
fn command_line_handles_empty_arg_and_helpers_handle_invalid_handles() {
    let wide = build_command_line(Path::new("worker.exe"), &["", r"a\\b", r#"x\"y"#]);
    let rendered = String::from_utf16_lossy(&wide[..wide.len() - 1]);
    assert!(rendered.contains(r#""""#));
    assert!(rendered.contains(r#"a\\b"#));

    assert!(OwnedHandle::new(null_mut()).is_none());
    assert!(OwnedHandle::new(windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE).is_none());
    assert_eq!(slot_mutex_name(3), r"Local\Rocx.Worker.Slot.03");
    assert!(!resolve_system_root().is_empty());

    let err = last_win32_err(OsSandboxError::KillFailed, "synthetic context");
    assert!(err.to_string().contains("synthetic context"));
}

#[test]
fn grant_all_app_packages_rx_updates_temp_file_and_rejects_missing_path() {
    let unique = format!(
        "rocx-os-sandbox-acl-{}-{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let file_path = std::env::temp_dir().join(unique);
    std::fs::write(&file_path, b"test").expect("create temp file");
    let res = grant_all_app_packages_rx_on_exe(&to_wide_null(file_path.as_os_str()));
    let _ = std::fs::remove_file(&file_path);
    res.expect("grant RX ACL on temp file");

    let missing = std::env::temp_dir().join("rocx-definitely-missing-acl-target-xyz.exe");
    let err = grant_all_app_packages_rx_on_exe(&to_wide_null(missing.as_os_str()))
        .expect_err("missing path must fail ACL lookup");
    assert!(matches!(err, OsSandboxError::ConfinementFailed(_)));
}

#[test]
fn spawn_confined_windows_runs_exit_codes_and_hard_kills_blocked_child() {
    let cmd_exe = std::path::PathBuf::from(resolve_system_root())
        .join("System32")
        .join("cmd.exe");
    assert!(
        cmd_exe.is_file(),
        "expected cmd.exe at {}",
        cmd_exe.display()
    );
    let limits = OsSandboxLimits::default();

    // 1. Clean zero exit + pipe take + try_wait + idempotent terminate_hard.
    let mut child_ok = spawn_confined(&cmd_exe, &["/C", "exit", "0"], &limits)
        .expect("spawn confined cmd /C exit 0");
    assert!(child_ok.take_stdin().is_some());
    assert!(child_ok.take_stdin().is_none());
    assert!(child_ok.take_stdout().is_some());
    assert!(child_ok.take_stdout().is_none());
    assert_eq!(
        child_ok.wait().expect("wait exit 0"),
        WorkerExitStatus::Exited(0)
    );
    assert_eq!(
        child_ok.try_wait().expect("try_wait after exit"),
        Some(WorkerExitStatus::Exited(0))
    );
    child_ok
        .terminate_hard()
        .expect("terminate_hard after exit is a no-op");
    drop(child_ok);

    // 2. Non-zero exit exercises job user-time and RSS checks in classify_exit.
    let mut child_err = spawn_confined(&cmd_exe, &["/C", "exit", "7"], &limits)
        .expect("spawn confined cmd /C exit 7");
    let _ = child_err.take_stdin();
    let _ = child_err.take_stdout();
    assert_eq!(
        child_err.wait().expect("wait exit 7"),
        WorkerExitStatus::Exited(7)
    );
    drop(child_err);

    // 3. NTSTATUS OOM and fatal crash exit codes classify as KilledByLimit / TerminatedBySignal.
    let mut child_oom = spawn_confined(&cmd_exe, &["/C", "exit", "-1073741801"], &limits)
        .expect("spawn confined cmd /C exit STATUS_NO_MEMORY");
    assert_eq!(
        child_oom.wait().expect("wait oom exit"),
        WorkerExitStatus::KilledByLimit
    );
    drop(child_oom);

    let mut child_crash = spawn_confined(&cmd_exe, &["/C", "exit", "-1073741819"], &limits)
        .expect("spawn confined cmd /C exit STATUS_ACCESS_VIOLATION");
    assert_eq!(
        child_crash.wait().expect("wait crash exit"),
        WorkerExitStatus::TerminatedBySignal(0xC000_0005u32 as i32)
    );
    drop(child_crash);

    // 4. Child blocked on open stdin pipe is polled as running, queried for RSS, then hard-killed.
    let mut child_blocked =
        spawn_confined(&cmd_exe, &["/C", "more"], &limits).expect("spawn confined cmd /C more");
    let _keep_stdin_open = child_blocked.take_stdin();
    let _keep_stdout_open = child_blocked.take_stdout();
    assert!(child_blocked.current_rss_bytes().is_some());
    assert_eq!(child_blocked.try_wait().expect("try_wait running"), None);
    child_blocked
        .terminate_hard()
        .expect("hard kill blocked child");
    assert_eq!(
        child_blocked.wait().expect("wait killed child"),
        WorkerExitStatus::KilledBySupervisor
    );
    drop(child_blocked);

    // 5. Invalid (non-PE) existing file fails CreateProcessW cleanly.
    let fake_exe = std::env::temp_dir().join(format!("rocx-invalid-pe-{}.exe", std::process::id()));
    std::fs::write(&fake_exe, b"not a PE executable").expect("write fake exe");
    let spawn_err = spawn_confined(&fake_exe, &[], &limits)
        .err()
        .expect("invalid PE must fail spawn");
    let _ = std::fs::remove_file(&fake_exe);
    assert!(matches!(spawn_err, OsSandboxError::SpawnFailed(_)));
}

#[test]
fn windows_edge_error_paths_and_blocking_slot_timeout() {
    use std::time::Duration;

    // Invalid SystemRoot with '=' and relative SystemRoot fall back safely.
    let bad_env = build_minimal_unicode_env(OsStr::new("bad=root"));
    let bad_str = String::from_utf16_lossy(&bad_env);
    assert!(bad_str.contains(r"SystemRoot=C:\Windows"));

    let rel_env = build_minimal_unicode_env(OsStr::new("relative_root"));
    let rel_str = String::from_utf16_lossy(&rel_env);
    assert!(rel_str.contains("SystemDrive=C:"));

    // ProcAttrList::update rejects an invalid attribute id.
    let mut attrs = ProcAttrList::new(1).expect("init attr list");
    let dummy: u64 = 0;
    let attr_err = attrs.update(
        0x7FFF_FFFF,
        (&dummy as *const u64) as *const c_void,
        size_of::<u64>(),
    );
    assert!(matches!(
        attr_err,
        Err(OsSandboxError::ConfinementFailed(_))
    ));

    // attach_job_and_resume rejects a null process handle (never pass -1, which is GetCurrentProcess!).
    let limits = OsSandboxLimits::default();
    let job_err = attach_job_and_resume(null_mut(), null_mut(), &limits);
    assert!(matches!(
        job_err,
        Err(OsSandboxError::ResourceLimitFailed(_))
    ));

    // set_or_verify_mitigation rejects an invalid policy identifier.
    let zero_flags: u32 = 0;
    let mit_err = set_or_verify_mitigation(
        9999,
        (&zero_flags as *const u32) as *const c_void,
        size_of::<u32>(),
        1,
        "UnknownPolicy",
    );
    assert!(matches!(mit_err, Err(OsSandboxError::ConfinementFailed(_))));

    // acquire_slot_blocking succeeds on an unused slot and times out if already held in-process.
    let high_slot = APPCONTAINER_POOL_SLOTS - 1;
    let held = PooledAppContainerSlot::acquire_slot_blocking(high_slot, Duration::from_secs(2))
        .expect("acquire high slot blocking");
    let timeout_err =
        PooledAppContainerSlot::acquire_slot_blocking(high_slot, Duration::from_millis(25))
            .err()
            .expect("second blocking acquire of held slot must time out");
    assert!(matches!(timeout_err, OsSandboxError::ConfinementFailed(_)));
    drop(held);

    // ensure_slot_profile rejects an invalid empty AppContainer profile name.
    assert!(matches!(
        ensure_slot_profile(""),
        Err(OsSandboxError::ConfinementFailed(_))
    ));

    // Direct WindowsChild classify_exit covers STILL_ACTIVE, CPU-limit, and RSS-limit branches.
    let cmd_exe = std::path::PathBuf::from(resolve_system_root())
        .join("System32")
        .join("cmd.exe");
    let mut running =
        spawn_confined_windows(&cmd_exe, &["/C", "more"], &limits).expect("spawn raw WindowsChild");
    let _stdin = running.take_stdin();
    assert_eq!(running.classify_exit().expect("active classify"), None);
    running.terminate_hard().expect("terminate raw child");
    drop(running);

    let mut exited =
        spawn_confined_windows(&cmd_exe, &["/C", "exit", "3"], &limits).expect("spawn raw exit 3");
    assert_eq!(
        exited.wait().expect("wait exit 3"),
        WorkerExitStatus::Exited(3)
    );
    exited.max_cpu_ticks = 0;
    assert_eq!(
        exited.classify_exit().expect("cpu limit classify"),
        Some(WorkerExitStatus::KilledByLimit)
    );
    exited.max_cpu_ticks = i64::MAX;
    exited.max_memory_bytes = 0;
    assert_eq!(
        exited.classify_exit().expect("rss limit classify"),
        Some(WorkerExitStatus::KilledByLimit)
    );
}

#[test]
fn enter_worker_sandbox_applies_mitigations_in_child_process() {
    const CHILD_ENV: &str = "ROCX_OS_SANDBOX_SELF_CONFINEMENT_CHILD";
    if std::env::var_os(CHILD_ENV).is_some() {
        let limits = OsSandboxLimits::default();
        enter_worker_sandbox(&limits).expect("initial worker sandbox entry");
        // Second call exercises GetProcessMitigationPolicy verification for already-active policies.
        enter_worker_sandbox(&limits).expect("idempotent worker sandbox verification");
        return;
    }

    // Invalid limits must fail before mutating process mitigations.
    let bad = OsSandboxLimits {
        max_cpu_seconds: 0,
        ..OsSandboxLimits::default()
    };
    assert!(matches!(
        enter_worker_sandbox(&bad),
        Err(OsSandboxError::InvalidLimits(_))
    ));

    let exe = std::env::current_exe().expect("current test binary");
    let status = std::process::Command::new(exe)
        .args([
            "--exact",
            "windows::tests::enter_worker_sandbox_applies_mitigations_in_child_process",
            "--nocapture",
        ])
        .env(CHILD_ENV, "1")
        .status()
        .expect("spawn isolated self-confinement test child");
    assert!(
        status.success(),
        "child self-confinement test failed: {status:?}"
    );
}

#[test]
fn classify_windows_exit_status_distinguishes_oom_abort_from_crash() {
    const CAP: u64 = 1024 * 1024 * 1024;
    const ABORT: u32 = 0xC000_0409;

    // Low peak memory with 0xC0000409 stays classified as a signal crash.
    assert_eq!(
        super::classify_windows_exit_status(
            ABORT,
            false,
            false,
            Some(0),
            Some(32 * 1024 * 1024),
            CAP
        ),
        WorkerExitStatus::TerminatedBySignal(ABORT as i32)
    );
    // High peak memory (>= cap / 2) with 0xC0000409 classifies as KilledByLimit (OOM fast-fail).
    assert_eq!(
        super::classify_windows_exit_status(ABORT, false, false, Some(0), Some(CAP / 2), CAP),
        WorkerExitStatus::KilledByLimit
    );
    // Peak memory at/above cap after process exit (rss == 0) classifies as KilledByLimit.
    assert_eq!(
        super::classify_windows_exit_status(1, false, false, Some(0), Some(CAP), CAP),
        WorkerExitStatus::KilledByLimit
    );
    // Supervisor kill wins over all other signals.
    assert_eq!(
        super::classify_windows_exit_status(ABORT, true, true, Some(CAP), Some(CAP), CAP),
        WorkerExitStatus::KilledBySupervisor
    );
}
