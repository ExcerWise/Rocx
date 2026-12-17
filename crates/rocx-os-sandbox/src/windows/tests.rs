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
    build_command_line, build_minimal_unicode_env, cpu_seconds_to_job_ticks, create_confined_job,
    create_pipe_pair, is_resource_limit_exit_code, slot_profile_name,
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
