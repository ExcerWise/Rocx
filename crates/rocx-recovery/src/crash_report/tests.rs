use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use super::{
    CrashBreadcrumb, CrashNotification, CrashNotifier, CrashReporterConfig, PiiScrubber,
    build_crash_report_from_parts, clear_crash_breadcrumbs, dispatch_crash_notification,
    format_cli_crash_notice, format_epoch_iso8601_utc, is_crash_notice_suppressed,
    record_crash_breadcrumb, snapshot_crash_breadcrumbs, with_suppressed_crash_notice,
    write_crash_report,
};
use crate::error::RecoveryError;
use crate::limits::{MAX_CRASH_BREADCRUMBS, MAX_CRASH_REPORT_BYTES, MAX_CRASH_REPORTS};

static CRASH_TEST_SEQ: AtomicU64 = AtomicU64::new(0);

struct CrashTempDir(PathBuf);

impl CrashTempDir {
    fn new(tag: &str) -> Self {
        let seq = CRASH_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!(
            "rocx-crash-test-{tag}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).expect("mkdir");
        Self(p)
    }
}

impl Drop for CrashTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn scrubber_redacts_all_pii_while_preserving_crate_paths() {
    let scrubber = PiiScrubber::from_values(
        &[r"C:\Users\Alice", "/home/alice"],
        &["Alice", "bob"],
        &["WORKSTATION-07"],
    );
    let raw = r#"thread 'alice-worker' panicked at C:\Users\Alice\source\Rocx\crates\rocx-io\src\rtf.rs:42:9:
failed for Alice on WORKSTATION-07: cannot open "C:\Users\Alice\Documents\secret.docx" or /Users/alice/notes.md or \\corp\share\payroll.docx or file:///C:/Users/Alice/x.docx, contact alice.smith@example.com via https://internal.corp/doc?token=abc on 192.168.1.45 (bob_helper untouched)"#;

    let scrubbed = scrubber.scrub_pii(raw);

    assert!(scrubbed.contains("crates/rocx-io/src/rtf.rs:42:9"));
    assert!(!scrubbed.contains("Alice"));
    assert!(!scrubbed.contains("alice"));
    assert!(!scrubbed.contains("WORKSTATION-07"));
    assert!(!scrubbed.contains("secret.docx"));
    assert!(!scrubbed.contains("notes.md"));
    assert!(!scrubbed.contains("payroll.docx"));
    assert!(!scrubbed.contains("example.com"));
    assert!(!scrubbed.contains("internal.corp"));
    assert!(!scrubbed.contains("192.168.1.45"));
    assert!(scrubbed.contains("<EMAIL>"));
    assert!(scrubbed.contains("<URL>"));
    assert!(scrubbed.contains("<IP>"));
    assert!(scrubbed.contains("<PATH>"));
    assert!(scrubbed.contains("<HOST>"));
    assert!(scrubbed.contains("bob_helper"));
}

#[test]
fn scrubber_redacts_android_app_and_emulated_storage_paths() {
    let scrubber = PiiScrubber::from_values(&[], &[], &[]);
    let raw = concat!(
        "failed opening /data/user/0/dev.rocx.app/files/secret.docx, ",
        "cache=\"/data/data/pro.rocx.app/cache/tmp.docx\", ",
        "and /storage/emulated/0/Documents/confidential.docx"
    );

    let scrubbed = scrubber.scrub_pii(raw);

    assert!(!scrubbed.contains("/data/user/"));
    assert!(!scrubbed.contains("dev.rocx.app"));
    assert!(!scrubbed.contains("secret.docx"));
    assert!(!scrubbed.contains("/data/data/"));
    assert!(!scrubbed.contains("pro.rocx.app"));
    assert!(!scrubbed.contains("tmp.docx"));
    assert!(!scrubbed.contains("/storage/emulated/"));
    assert!(!scrubbed.contains("confidential.docx"));
    assert_eq!(scrubbed.matches("<PATH>").count(), 3);
}

#[test]
fn breadcrumbs_ring_is_bounded_and_sanitizes_control_chars() {
    clear_crash_breadcrumbs();
    for idx in 0..(MAX_CRASH_BREADCRUMBS + 4) {
        record_crash_breadcrumb(&format!("cmd.{idx}\nline2"), Some("docx"), Some(idx as u64));
    }
    let snap = snapshot_crash_breadcrumbs();
    assert_eq!(snap.len(), MAX_CRASH_BREADCRUMBS);
    assert_eq!(snap.first().map(|b| b.action.as_str()), Some("cmd.4"));
    assert_eq!(snap.last().map(|b| b.action.as_str()), Some("cmd.19"));
}

#[test]
fn write_crash_report_truncates_oversized_backtrace_and_prunes_oldest() {
    let tmp = CrashTempDir::new("prune");
    let crash_dir = tmp.0.join("crashes");
    let scrubber = PiiScrubber::from_values(&[r"C:\Users\Jdoe"], &["jdoe"], &["HOST-X"]);
    let cfg = CrashReporterConfig {
        crash_dir: crash_dir.clone(),
        app_name: "rocx".to_owned(),
        app_version: "0.1.0".to_owned(),
    };

    let huge_bt = "at frame C:\\Users\\Jdoe\\secret.txt\n".repeat(40_000);
    let big_report = build_crash_report_from_parts(
        &cfg,
        &scrubber,
        Some("main"),
        Some(r"C:\Users\Jdoe\repo\apps\rocx\src\main.rs:10:5"),
        "panic on jdoe@example.org",
        &huge_bt,
        vec![CrashBreadcrumb {
            action: "file.save".to_owned(),
            format: Some("docx".to_owned()),
            revision: Some(3),
            timestamp_epoch_secs: 1_700_000_000,
        }],
    );
    assert!(!big_report.message.contains("jdoe"));
    assert_eq!(
        big_report.location.as_deref(),
        Some("apps/rocx/src/main.rs:10:5")
    );

    let first_path = write_crash_report(&crash_dir, &big_report).expect("write oversized report");
    let raw = fs::read(&first_path).expect("read written report");
    assert!(raw.len() <= MAX_CRASH_REPORT_BYTES);
    let text = String::from_utf8(raw).expect("valid utf-8");
    assert!(text.contains("backtrace truncated"));
    assert!(!text.contains("Jdoe"));

    for _ in 0..(MAX_CRASH_REPORTS + 5) {
        let small = build_crash_report_from_parts(
            &cfg,
            &scrubber,
            Some("worker"),
            None,
            "boom",
            "stack",
            Vec::new(),
        );
        write_crash_report(&crash_dir, &small).expect("write small report");
    }

    let kept = fs::read_dir(&crash_dir)
        .expect("read dir")
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("crash-"))
        .count();
    assert_eq!(kept, MAX_CRASH_REPORTS);
    assert_eq!(format_epoch_iso8601_utc(0), "1970-01-01T00:00:00Z");

    let blocker = tmp.0.join("not_a_dir");
    fs::write(&blocker, b"x").expect("write blocker");
    assert!(matches!(
        write_crash_report(&blocker, &big_report),
        Err(RecoveryError::UnsafePath(_, _))
    ));
}

fn sample_notification(
    report_path: Option<PathBuf>,
    write_error: Option<&str>,
) -> CrashNotification {
    CrashNotification {
        app_name: "rocx".to_owned(),
        app_version: "0.1.0".to_owned(),
        crash_dir: PathBuf::from(r"C:\Users\Test\AppData\Roaming\Rocx\crashes"),
        report_path,
        write_error: write_error.map(str::to_owned),
        message: "boom".to_owned(),
        location: Some("apps/rocx/src/ui/mod.rs:1:1".to_owned()),
        timestamp_utc: "2026-12-02T14:46:59Z".to_owned(),
    }
}

#[test]
fn dispatch_crash_notification_notifies_at_most_once() {
    let notified = AtomicBool::new(false);
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_cb = Arc::clone(&calls);
    let notifier: CrashNotifier = Arc::new(move |_| {
        calls_cb.fetch_add(1, Ordering::Relaxed);
    });
    let note = sample_notification(Some(PathBuf::from(r"C:\crashes\crash-1.json")), None);

    assert!(dispatch_crash_notification(
        &note,
        &notified,
        Some(&notifier)
    ));
    assert!(!dispatch_crash_notification(
        &note,
        &notified,
        Some(&notifier)
    ));
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn suppressed_crash_notice_restores_after_nested_and_unwinding_scopes() {
    let notified = AtomicBool::new(false);
    let calls = Arc::new(AtomicUsize::new(0));
    let calls_cb = Arc::clone(&calls);
    let notifier: CrashNotifier = Arc::new(move |_| {
        calls_cb.fetch_add(1, Ordering::Relaxed);
    });
    let note = sample_notification(None, Some("disk full"));

    assert!(!is_crash_notice_suppressed());
    let unwind_res = catch_unwind(AssertUnwindSafe(|| {
        with_suppressed_crash_notice(|| {
            assert!(is_crash_notice_suppressed());
            with_suppressed_crash_notice(|| {
                assert!(!dispatch_crash_notification(
                    &note,
                    &notified,
                    Some(&notifier)
                ));
            });
            assert!(is_crash_notice_suppressed());
            panic!("simulated caught transaction panic");
        });
    }));
    assert!(unwind_res.is_err());
    assert!(!is_crash_notice_suppressed());
    assert!(!notified.load(Ordering::Acquire));

    assert!(dispatch_crash_notification(
        &note,
        &notified,
        Some(&notifier)
    ));
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn panicking_notifier_is_caught_safely() {
    let notified = AtomicBool::new(false);
    let notifier: CrashNotifier = Arc::new(|_| {
        panic!("notifier failure");
    });
    let note = sample_notification(None, None);
    assert!(dispatch_crash_notification(
        &note,
        &notified,
        Some(&notifier)
    ));
}

#[test]
fn format_cli_crash_notice_includes_report_path_or_error_fallback() {
    let with_path = format_cli_crash_notice(&sample_notification(
        Some(PathBuf::from("/tmp/rocx-crashes/crash-1.json")),
        None,
    ));
    assert!(with_path.contains("crash-1.json"));
    assert!(with_path.contains("scrubbed"));

    let with_err = format_cli_crash_notice(&sample_notification(None, Some("permission denied")));
    assert!(with_err.contains("permission denied"));
    assert!(with_err.contains("crashes"));
}
