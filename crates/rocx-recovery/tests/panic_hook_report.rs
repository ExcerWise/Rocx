#![forbid(unsafe_code)]

use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_recovery::{
    CrashReport, CrashReporterConfig, install_panic_hook, record_crash_breadcrumb,
};

static HOOK_TEST_SEQ: AtomicU64 = AtomicU64::new(0);

struct HookTempDir(PathBuf);

impl HookTempDir {
    fn new(tag: &str) -> Self {
        let seq = HOOK_TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!(
            "rocx-panic-hook-test-{tag}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).expect("mkdir");
        Self(p)
    }
}

impl Drop for HookTempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn installed_panic_hook_writes_pii_free_report_with_backtrace_and_breadcrumbs() {
    let tmp = HookTempDir::new("hook");
    let crash_dir = tmp.0.join("crashes");
    install_panic_hook(CrashReporterConfig {
        crash_dir: crash_dir.clone(),
        app_name: "rocx-test".to_owned(),
        app_version: "0.1.0".to_owned(),
    });
    record_crash_breadcrumb("edit.insertText", Some("docx"), Some(7));

    let res = std::thread::Builder::new()
        .name("panic-capture-worker".to_owned())
        .spawn(move || {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                panic!(
                    r"crash at C:\Users\JaneDoe\secret\doc.docx for jane@example.com on 10.0.0.42"
                );
            }));
        })
        .expect("spawn")
        .join();
    assert!(res.is_ok());

    let files: Vec<PathBuf> = fs::read_dir(&crash_dir)
        .expect("crash dir created")
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("crash-") && n.ends_with(".json"))
        })
        .collect();
    assert_eq!(files.len(), 1, "expected exactly one crash report");

    let raw = fs::read_to_string(&files[0]).expect("read report json");
    let report: CrashReport = serde_json::from_str(&raw).expect("parse CrashReport json");

    assert_eq!(report.schema_version, 1);
    assert_eq!(report.app_name, "rocx-test");
    assert_eq!(report.thread_name.as_deref(), Some("panic-capture-worker"));
    assert!(
        report
            .location
            .as_deref()
            .is_some_and(|loc| loc.contains("panic_hook_report.rs")),
        "unexpected location: {:?}",
        report.location
    );
    assert!(!report.backtrace.is_empty());
    assert!(
        report
            .breadcrumbs
            .iter()
            .any(|b| b.action == "edit.insertText" && b.revision == Some(7))
    );

    assert!(!raw.contains("JaneDoe"));
    assert!(!raw.contains("secret"));
    assert!(!raw.contains("jane@example.com"));
    assert!(!raw.contains("10.0.0.42"));
    assert!(raw.contains("<PATH>"));
    assert!(raw.contains("<EMAIL>"));
    assert!(raw.contains("<IP>"));
}
